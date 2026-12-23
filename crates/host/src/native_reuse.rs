//! Bounded retained Codex threads. Process sharing never shares attempt authority.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) const MAX_THREADS: usize = 8;
pub(crate) const MAX_GROUPS: usize = 4;
pub(crate) const IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);

#[derive(Default)]
pub(crate) struct Slot {
    pub epoch: AtomicU64,
    pub(super) registry: std::sync::Arc<registry::Registry>,
    common_key: std::sync::Mutex<Option<String>>,
    idle: std::sync::Mutex<Vec<Idle>>,
    // Held from removal through observed settlement. The worker owns this
    // guard independently of the awaiting HTTP/expiry/replacement future.
    retirement: std::sync::Arc<tokio::sync::Mutex<Option<String>>>,
    #[cfg(test)]
    expiry_barrier:
        std::sync::Mutex<Option<std::sync::Arc<(tokio::sync::Notify, tokio::sync::Notify)>>>,
    #[cfg(test)]
    retire_entered: tokio::sync::Notify,
    #[cfg(test)]
    pub(super) preparation_timeout: std::sync::Mutex<Option<Duration>>,
}
impl Slot {
    pub(crate) fn recover(&self, store: &crate::Store) -> Result<(),String> { self.registry.recover(store) }
    pub(crate) fn settle_waiting_roots(
        &self, store: &mut crate::Store, live: &std::collections::HashSet<String>,
    ) -> Result<bool, String> {
        let mut retry = false;
        for mut r in store.pending_receipts()?.into_iter()
            .filter(|r| r.mode == Mode::SessionV1 && matches!(r.phase, Phase::Uncertain | Phase::Cancelling))
        {
            if r.phase == Phase::Cancelling {
                if live.contains(&r.id) || !crate::tasks::undispatched_codex_input(&r) { continue; }
                let Some(pid) = r.native_pid.and_then(|p| i32::try_from(p).ok()).filter(|p| *p > 1) else { continue };
                if !crate::claude::process_group_stopped(pid)
                    || !self.registry.release_stopped(&r.session, pid) {
                    retry = true;
                    continue;
                }
                r.phase = Phase::Queued;
                r.native_pid = None;
                r.detail = "Startup stopped before dispatch. Original input retained in the queue.".into();
                store.save(&mut r)?;
                continue;
            }
            // OpenCode has a dedicated server per connected execution.
            // Never apply the retained Codex registry or its thread key to it.
            if crate::member_integration::Integration::for_receipt(&r)
                == Ok(crate::member_integration::Integration::OpenCode) {
                if live.contains(&r.id) { continue; }
                let Some(pid) = r.native_pid.and_then(|p| i32::try_from(p).ok()).filter(|p| *p > 1) else { continue };
                if !crate::claude::process_group_stopped(pid) {
                    retry = true;
                    continue;
                }
                crate::decisions::invalidate_native_attempt(&mut r, "OpenCode process stopped before response release");
                r.phase = Phase::Failed;
                r.detail.push_str(" OpenCode process stopped. Outcome unknown. Input will not replay.");
                store.save(&mut r)?;
                continue;
            }
            // The intent names the process and thread before turn/start. A
            // missing reply leaves the result unknown but cannot keep owning
            // the queue once the recorded process group is gone.
            if live.contains(&r.id)
                || r.dispatch_ms.is_none()
                // Delivery uncertainty survives settlement as evidence.
                // It cannot keep a confirmed-dead process in the queue.
                || crate::member_integration::Integration::for_receipt(&r)
                    != Ok(crate::member_integration::Integration::Codex)
            { continue; }
            let Some(pid) = r.native_pid.and_then(|p| i32::try_from(p).ok()).filter(|p| *p > 1) else { continue };
            let Some(context) = store.session_by_id(&r.session)?.native else { continue };
            if context.runner != Some(deck2_shared::NativeRunner::Codex)
                || context.mode != r.mode || context.thread.is_empty()
                || r.thread.as_ref() != Some(&context.thread)
            { continue; }
            if !crate::claude::process_group_stopped(pid)
                || !self.registry.release_stopped(&r.session, pid)
            {
                retry = true;
                continue;
            }
            crate::decisions::invalidate_native_attempt(&mut r, "Native process stopped before response release");
            r.phase = Phase::Failed;
            r.detail = format!("{} · Native process stopped before reporting the outcome. Context retained for the next message.", r.detail);
            store.save(&mut r)?;
        }
        Ok(retry)
    }
    pub(crate) fn resource_view(&self, session: &str) -> Value {
        let (threads,groups)=self.registry.counts();
        json!({"state":self.registry.session_state(session),"threads":threads,"processes":groups,"thread_limit":MAX_THREADS,"process_limit":MAX_GROUPS})
    }
    pub(crate) fn loaded_session(&self, session: &str) -> bool {
        self.idle.lock().unwrap().iter_mut().any(|i| {
            i.native.runtime_session.as_deref() == Some(session)
                && i.expires > Instant::now()
                && i.native.alive()
        })
    }
    pub(crate) fn owned_pids(&self) -> std::collections::HashSet<i32> {
        self.idle
            .lock()
            .unwrap()
            .iter()
            .filter_map(|i| i.native.group.and_then(|p| i32::try_from(p).ok()))
            .collect()
    }
}
struct Idle {
    native: Native,
    key: String,
    epoch: u64,
    expires: Instant,
}

// Bind launch inputs and disk configuration independently of native's in-memory
// config cache. Account material is never read: inode/change metadata invalidates
// a process, and account/read remains mandatory on every attempt.
pub(crate) fn key(
    app: &App,
    binary: &Path,
    receipt: &deck2_shared::Receipt,
    project_trusted: bool,
) -> Result<String, String> {
    use std::os::unix::fs::MetadataExt;
    let home = app.native_role_root.lock().unwrap().clone();
    let user_config = home.join("config.toml");
    let mut paths = vec![
        home.join("auth.json"),
        home.join("managed_config.toml"),
        home.join("requirements.toml"),
        PathBuf::from("/etc/codex/managed_config.toml"),
        PathBuf::from("/etc/codex/requirements.toml"),
    ];
    for parent in Path::new(&app.project).ancestors() {
        let project_config = parent.join(".codex/config.toml");
        if project_config != user_config {
            paths.push(project_config);
        }
        paths.push(parent.join(crate::session_codebase::PROJECT_INTENT));
    }
    // A loaded Codex thread keeps its previous permissions on resume.
    // Retire that load on a trust change before reopening the same history.
    let mut inputs = format!(
        "{:?}|{}|{}|{project_trusted}|{:?}|{:?}",
        executable_identity(binary)?,
        app.project,
        receipt.session,
        receipt.configuration,
        crate::runner_compaction::codex_override(crate::runner_compaction::codex_enabled())
    );
    inputs.push_str(&crate::lead_personality::instructions());
    inputs.push_str(&format!("{user_config:?}:{}", user_config_key(&user_config)?));
    inputs.push_str(&crate::external_tools::context_mode::lifecycle::codex_runtime(&home));
    inputs.push_str(if crate::external_tools::context_mode::lifecycle::enabled("codex") {
        "|context-mode-enabled"
    } else {
        "|context-mode-disabled"
    });
    for path in paths {
        inputs.push_str(&format!("{path:?}"));
        match std::fs::metadata(&path) {
            Ok(m) => inputs.push_str(&format!(
                "{:?}",
                [
                    m.dev(),
                    m.ino(),
                    m.len(),
                    m.mtime() as u64,
                    m.mtime_nsec() as u64,
                    m.ctime() as u64,
                    m.ctime_nsec() as u64
                ]
            )),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => inputs.push_str("absent"),
            Err(_) => return Err("Cannot verify native launch inputs".into()),
        }
    }
    let mut env: Vec<_> = std::env::vars_os().collect();
    env.sort();
    inputs.push_str(&format!("{env:?}"));
    Ok(crate::tasks::digest(inputs.as_bytes()))
}

fn user_config_key(path: &Path) -> Result<String, String> {
    let body = match std::fs::symlink_metadata(path) {
        Ok(_) => crate::session_roles::read(path, 1024 * 1024)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok("absent".into()),
        Err(_) => return Err("Cannot inspect native config".into()),
    };
    // Native can atomically rewrite this file for UI bookkeeping. Preserve
    // project and hook trust, the plugin catalog, and every execution setting.
    let inputs = match toml::from_str::<toml::Table>(&body) {
        Ok(mut config) => {
            config.remove("notice");
            config.remove("tui");
            format!("toml:{config:?}")
        }
        Err(_) => format!("raw:{body}"),
    };
    Ok(crate::tasks::digest(inputs.as_bytes()))
}

pub(super) fn common_key(app: &App, binary: &Path) -> Result<String, String> {
    use std::os::unix::fs::MetadataExt;
    let home = app.native_role_root.lock().unwrap().clone();
    let mut inputs = format!("{:?}|{:?}|{:?}", executable_identity(binary)?, home, std::env::current_dir().map_err(|_| "Native spawn cwd unavailable")?);
    inputs.push_str(&crate::session_roles::codex_policy_key(&home.join("config.toml"))?);
    inputs.push_str(&format!("{:?}", crate::runner_compaction::codex_override(crate::runner_compaction::codex_enabled())));
    for path in [home.join("auth.json"), home.join("managed_config.toml"), home.join("requirements.toml"), PathBuf::from("/etc/codex/managed_config.toml"), PathBuf::from("/etc/codex/requirements.toml")] {
        inputs.push_str(&format!("{path:?}"));
        match std::fs::metadata(path) {
            Ok(m) => inputs.push_str(&format!("{:?}", [m.dev(),m.ino(),m.len(),m.mtime() as u64,m.mtime_nsec() as u64,m.ctime() as u64,m.ctime_nsec() as u64])),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => inputs.push_str("absent"),
            Err(_) => return Err("Cannot verify shared process inputs".into()),
        }
    }
    let mut env: Vec<_> = std::env::vars_os().collect(); env.sort();
    inputs.push_str(&format!("{env:?}"));
    Ok(crate::tasks::digest(inputs.as_bytes()))
}
pub(super) fn process_key(app: &App, common: &str) -> Result<String, String> {
    let home = app.native_role_root.lock().unwrap().clone();
    let mut inputs = common.to_owned();
    // A running process keeps its startup catalog. New sessions after catalog
    // registration get an up-to-date process without retiring an active sibling.
    let config = home.join("config.toml");
    inputs.push_str(&user_config_key(&config)?);
    inputs.push_str(&crate::external_tools::context_mode::lifecycle::codex_runtime(&home));
    for parent in Path::new(&app.project).ancestors() {
        for path in [parent.join(".codex/config.toml"), parent.join(crate::session_codebase::PROJECT_INTENT)] {
            if path == config { continue; }
            if !path.try_exists().map_err(|_| "Cannot verify project override")? { continue; }
            let bytes = std::fs::read(&path).map_err(|_| "Cannot read project override")?;
            // This exact Deck-owned switch is thread-local and qualified. All
            // other project/native overrides conservatively isolate a group.
            let qualified = if path.ends_with(crate::session_codebase::PROJECT_INTENT) {
                serde_json::from_slice::<Value>(&bytes).ok().is_some_and(|v| {
                    let Some(root) = v.as_object() else { return false; };
                    if root.is_empty() { return true; }
                    if root.len()!=1 { return false; }
                    let Some(cap) = v["capabilities"].as_object() else { return false; };
                    if cap.len()!=1 { return false; }
                    let Some(cbm) = cap.get("codebase-memory").and_then(Value::as_object) else { return false; };
                    cbm.len()==1 && cbm.get("enabled").is_some_and(Value::is_boolean)
                })
            } else { false };
            if !qualified { inputs.push_str(&format!("unqualified-project:{}:{}", app.project, crate::tasks::digest(&bytes))); }
        }
    }
    Ok(crate::tasks::digest(inputs.as_bytes()))
}

impl App {
    pub(crate) fn native_retiring(&self) -> bool {
        self.native_reuse.registry.retiring()
            || self.claude_reuse.is_retiring()
            || self.opencode_reuse.is_retiring()
    }

    pub(crate) fn interrupt_stalled_shutdown(&self) {
        if self.shutdown_requested.load(Ordering::SeqCst) {
            self.native_reuse.registry.interrupt_for_shutdown();
        }
    }

    pub(crate) fn shutdown_native(&self) {
        self.native_reuse.epoch.fetch_add(1, Ordering::SeqCst);
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let app = self.clone();
            runtime.spawn(async move {
                let _ = app.retire_native().await;
            });
        } else {
            // No executor can observe settlement. Native::drop kills and
            // retains its reservation; a later restart must also fail closed.
            let idle = std::mem::take(&mut *self.native_reuse.idle.lock().unwrap());
            if !idle.is_empty() && let Ok(mut state) = self.native_reuse.retirement.try_lock() {
                *state = Some("Native shutdown settlement was not observed".into());
            }
            drop(idle);
            self.claude_reuse.shutdown_sync();
            self.opencode_reuse.shutdown_sync();
        }
    }
    // Idle Codex processes hold shared scope locks until their last thread
    // settles. Retire parked entries under the checkout lock, without changing
    // the epoch or touching an active lease.
    pub(crate) async fn retire_context_idle(&self, current: Option<&str>) -> Result<(), String> {
        let state = self.native_reuse.retirement.clone().lock_owned().await;
        if let Some(error) = state.as_ref() { return Err(error.clone()); }
        let victims = {
            let mut entries = self.native_reuse.idle.lock().unwrap();
            let mut victims = Vec::new();
            let mut index = 0;
            while index < entries.len() {
                let generation = entries[index].native.context_mode.as_ref()
                    .and_then(|mode| mode.runtime_generation.as_deref());
                if current.is_none() || generation.is_some_and(|key| Some(key) != current) {
                    victims.push(entries.remove(index));
                } else {
                    index += 1;
                }
            }
            victims
        };
        if victims.is_empty() { return Ok(()); }
        settle(self, victims, state).await
    }

    pub(crate) async fn retire_codex_installation(
        &self,
        affected: impl Fn(&Path) -> bool,
    ) -> Result<(), String> {
        let state = self.native_reuse.retirement.clone().lock_owned().await;
        if let Some(error) = state.as_ref() {
            return Err(error.clone());
        }
        // The persisted update reservation guards new claims and its active
        // work check has drained this installation. Keep other idle leases.
        let idle: Vec<_> = self.native_reuse.idle.lock().unwrap()
            .extract_if(.., |entry| affected(&entry.native.binary))
            .collect();
        if idle.is_empty() {
            return Ok(());
        }
        settle(self, idle, state).await
    }

    pub async fn retire_native(&self) -> Result<(), String> {
        #[cfg(test)]
        self.native_reuse.retire_entered.notify_one();
        self.native_reuse.epoch.fetch_add(1, Ordering::SeqCst);
        let state = self.native_reuse.retirement.clone().lock_owned().await;
        if let Some(error) = state.as_ref() {
            return Err(error.clone());
        }
        let idle = std::mem::take(&mut *self.native_reuse.idle.lock().unwrap());
        let codex = settle(self, idle, state).await;
        let claude = self.claude_reuse.retire_all().await;
        let opencode = self.opencode_reuse.retire_all().await;
        codex.and(claude).and(opencode)
    }
    pub(crate) async fn retire_native_session(&self, session: &str) -> Result<(), String> {
        self.retire_native_session_checked(session, || Ok(())).await
    }
    pub(crate) async fn retire_native_session_checked(
        &self,
        session: &str,
        ready: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        #[cfg(test)]
        self.native_reuse.retire_entered.notify_one();
        let state = self.native_reuse.retirement.clone().lock_owned().await;
        ready()?;
        if let Some(error) = state.as_ref() {
            return Err(error.clone());
        }
        let idle = {
            let mut entries = self.native_reuse.idle.lock().unwrap();
            entries
                .iter()
                .position(|i| i.native.runtime_session.as_deref() == Some(session))
                .map(|i| entries.remove(i))
        };
        if let Some(idle) = idle {
            settle(self, vec![idle], state).await?;
        }
        self.claude_reuse.retire_session(session).await?;
        self.opencode_reuse.retire_session(session).await?;
        Ok(())
    }

    pub(crate) fn native_removal_ready(&self, session: &str) -> Result<(), String> {
        match self.native_reuse.registry.session_state(session) {
            Some("uncertain") => Err(
                "Resolve uncertain native process ownership before removing this session.".into(),
            ),
            None | Some("idle") => Ok(()),
            Some(_) => Err(
                "Wait for this session's native process to settle before removing local history."
                    .into(),
            ),
        }
    }


}

pub(super) struct Checkout {
    pub native: Option<Native>,
    pub reservation: Option<registry::Lease>,
}

/// Retained-capacity refusals that a single unretained process can serve
/// safely. Same-session ownership (loading/leased/retiring/uncertain) and
/// unsettled retirement are never bypassed: they protect one native writer.
pub(super) fn degradable(app: &App, error: &str, session: &str) -> bool {
    (error.contains("capacity is occupied")
        || error.starts_with("Shared launch inputs changed while retained ownership is active"))
        && !app.native_reuse.registry.occupied(session)
}

pub(super) async fn take(app: &App, key: &str, group_key: &str, common: &str, session: &str, fresh: bool) -> Result<Checkout, String> {
    app.native_reuse.registry.wait_retiring(session).await?;
    let mut state = app.native_reuse.retirement.clone().lock_owned().await;
    if let Some(error) = state.as_ref() { return Err(error.clone()); }
    if app.native_reuse.registry.occupied(session) {
        return Err("Retained session has loading, leased, retiring or uncertain ownership".into());
    }
    let changed = {
        let mut current = app.native_reuse.common_key.lock().unwrap();
        let changed = current.as_ref().is_some_and(|old| old != common);
        if changed && app.native_reuse.registry.counts().0 > app.native_reuse.idle.lock().unwrap().len() {
            return Err("Shared launch inputs changed while retained ownership is active; wait for settlement".into());
        }
        *current = Some(common.to_owned());
        changed
    };
    if changed {
        let idle = std::mem::take(&mut *app.native_reuse.idle.lock().unwrap());
        if !idle.is_empty() {
            eprintln!("Codex Lead retention invalidated: shared launch inputs changed");
        }
        settle(app, idle, state).await?;
        state = app.native_reuse.retirement.clone().lock_owned().await;
    }
    loop {
        let stale = {
            let mut entries = app.native_reuse.idle.lock().unwrap();
            entries.iter_mut().position(|i| {
                let same_session = i.native.runtime_session.as_deref() == Some(session);
                let reason = if !i.native.alive() {
                    "parked process or thread closed"
                } else if i.expires <= Instant::now() {
                    "parked thread expired"
                } else if same_session && fresh {
                    "new execution requested"
                } else if same_session && i.key != key {
                    "session launch inputs changed"
                } else if same_session && i.native.role.as_ref().is_some_and(|r| r.verify().is_err()) {
                    "role configuration could not be revalidated"
                } else {
                    return false;
                };
                if same_session {
                    eprintln!("Codex Lead retention miss: {reason}");
                }
                true
            }).map(|i| entries.remove(i))
        };
        let Some(stale) = stale else { break; };
        settle(app, vec![stale], state).await?;
        state = app.native_reuse.retirement.clone().lock_owned().await;
    }
    let victims = {
    let mut entries = app.native_reuse.idle.lock().unwrap();
    if let Some(i) = entries.iter().position(|i| i.key == key) {
        let mut idle = entries.remove(i);
        let n = &mut idle.native;
        n.timing = deck2_shared::StartupTiming { process_reused: true, thread_reused: true, ..Default::default() };
        n.reasoning = None; n.capability_note.clear();
        if let Some(images) = n.image_files.take() { n.retired_paths.push(images.keep()); }
        if let Some(mut backend) = n.codebase.take() && let Some(path) = backend.retain() { n.retired_paths.push(path); }
        idle.native.retained_lease.as_mut().ok_or("Retained ownership missing")?.started();
        return Ok(Checkout { native: Some(idle.native), reservation: None });
    }
    let available = |i: &Idle| i.native.retained_lease.as_ref().is_some_and(|l| app.native_reuse.registry.group_available(&l.group));
    let has_group = app.native_reuse.registry.compatible(group_key).is_some();
    let (threads, groups) = app.native_reuse.registry.counts();
    let mut victims = vec![];
    if !has_group && groups >= MAX_GROUPS {
        if let Some(oldest) = entries.iter().filter(|i| available(i)).min_by_key(|i| i.expires).and_then(|i| i.native.retained_lease.as_ref()).map(|l| l.group.clone()) {
            let mut i = 0;
            while i < entries.len() {
                if entries[i].native.retained_lease.as_ref().is_some_and(|l| l.group == oldest) { victims.push(entries.remove(i)); } else { i += 1; }
            }
        }
    } else if threads >= MAX_THREADS
        && let Some(i) = entries.iter().enumerate().min_by_key(|(_, i)| i.expires).map(|(i, _)| i) {
        victims.push(entries.remove(i));
    }
    victims
    };
    if !victims.is_empty() {
        eprintln!("Retiring {} settled native thread(s): retained runtime capacity", victims.len());
        settle(app, victims, state).await?;
    }
    // Loading is reserved only after retiring ownership has actually settled.
    // An eviction may have removed the last thread in the matching group.
    let compatible = app.native_reuse.registry.compatible(group_key);
    let mut reservation = app.native_reuse.registry.reserve(session, compatible.as_ref().map(|(group, _)| group.as_str()))?;
    if let Some((_, template)) = compatible {
        let mut selected = template.sibling()?;
        reservation.started();
        selected.retained_lease = Some(reservation);
        return Ok(Checkout { native: Some(selected), reservation: None });
    }
    Ok(Checkout { native: None, reservation: Some(reservation) })
}

pub(super) fn park(app: &App, mut native: Native, key: String, epoch: u64) {
    if let Some(t) = &native.transport { t.deactivate(); }
    if let Some(p) = &native.shared { p.park(&native.route); }
    native.events = None;
    native.process_owner = None; native.session_mcp = None;
    native.session_authorization = None; native.codebase_slot = None; native.queued.clear();
    let mut entries = app.native_reuse.idle.lock().unwrap();
    if app.shutdown_requested.load(Ordering::SeqCst) || epoch != app.native_reuse.epoch.load(Ordering::SeqCst) {
        eprintln!("Codex Lead retention skipped: retention invalidated before parking");
        return;
    }
    let expires = Instant::now() + IDLE_TIMEOUT;
    if let Some(lease) = &native.retained_lease { lease.state(registry::State::Idle); }
    entries.push(Idle { native, key, epoch, expires });
    let weak = std::sync::Arc::downgrade(&app.inner);
    tokio::spawn(async move {
        tokio::time::sleep(IDLE_TIMEOUT).await;
        if let Some(inner) = weak.upgrade() { expire(&App::from_inner(inner), epoch).await; }
    });
}

// Spawn before awaiting: cancellation cannot orphan an empty slot or release
// the retirement guard while Native::drop is still settling the process group.
async fn settle(
    app: &App,
    idle: Vec<Idle>,
    mut state: tokio::sync::OwnedMutexGuard<Option<String>>,
) -> Result<(), String> {
    *state = Some("Native retirement did not settle; inspect before recovery".into());
    #[cfg(test)]
    let barrier = app.native_reuse.expiry_barrier.lock().unwrap().clone();
    #[cfg(not(test))]
    let _ = app;
    tokio::spawn(async move {
        #[cfg(test)]
        if let Some(barrier) = barrier {
            barrier.0.notify_one();
            barrier.1.notified().await;
        }
        let mut result = Ok(());
        for mut entry in idle {
            if let Err(error) = entry.native.retire_thread().await { result = Err(error); break; }
        }
        *state = result.as_ref().err().cloned();
        result
    })
    .await
    .map_err(|_| "Native retirement worker did not settle".to_string())?
}

async fn expire(app: &App, epoch: u64) {
    let state = app.native_reuse.retirement.clone().lock_owned().await;
    if state.is_some() {
        return;
    }
    let idle = {
        let mut entries = app.native_reuse.idle.lock().unwrap();
        let mut expired = vec![];
        let mut i = 0;
        while i < entries.len() {
            if entries[i].epoch == epoch && entries[i].expires <= Instant::now() { expired.push(entries.remove(i)); } else { i += 1; }
        }
        expired
    };
    if !idle.is_empty() { let _ = settle(app, idle, state).await; }
}

#[cfg(test)]
#[path = "native_reuse_test.rs"]
mod tests;
