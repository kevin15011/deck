use super::problem;
use crate::Store;
use axum::{
    Json, Router,
    http::{StatusCode, header},
    response::Response,
    routing::{get, post},
};
use deck2_shared::{API, Receipt};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::watch;

#[derive(Clone)]
pub struct App { pub(crate) inner: Arc<Inner>, pub project: String }
pub struct ProjectState<T>(pub T);
// Explicit project targeting for the existing management APIs.
// Stored revisions bind plans to roots, so legacy durable JSON needs no migration.
impl axum::extract::FromRequestParts<App> for ProjectState<App> {
    type Rejection = Response;
    async fn from_request_parts(parts: &mut axum::http::request::Parts, app: &App) -> Result<Self, Response> {
        let q = axum::extract::Query::<HashMap<String, String>>::try_from_uri(&parts.uri)
            .map_err(|_| problem(StatusCode::BAD_REQUEST, "project_invalid", "Invalid project context"))?;
        let Some(id) = q.get("projectId") else { return Ok(Self(app.clone())); };
        let s = app.store.lock().unwrap();
        let p = s.project_by_id(id)
            .map_err(|e| problem(StatusCode::NOT_FOUND, "project_unknown", e))?;
        let management = ["/api/configuration", "/api/cbm", "/api/helpers", "/api/operations/"]
            .iter().any(|prefix| parts.uri.path().starts_with(prefix));
        if !management {
            return Ok(Self(App { inner: app.inner.clone(), project: p.root }));
        }
        crate::projects::validate(&p)
            .map_err(|e| problem(StatusCode::CONFLICT, "project_unavailable", e))?;
        if !s.trusted_project(&p.root)
            .map_err(|e| problem(StatusCode::CONFLICT, "project_unavailable", e))? {
            return Err(problem(StatusCode::FORBIDDEN, "project_untrusted", "Trust this project before managing its configuration or code map"));
        }
        // Check ownership before admitting a response, retry, receipt read or cancellation.
        // Immutable plan ownership remains authoritative even after newer selections.
        let path: Vec<_> = parts.uri.path().trim_matches('/').split('/').collect();
        let owner = match path.as_slice() {
            ["api", "configuration", "plans", plan, "apply"] => Some(s.helper_plan(plan).map(|p| p.before.project)),
            ["api", "operations", op] | ["api", "helpers", "operations", op, "cancel"] =>
                Some(s.operation(op).and_then(|o| s.helper_plan(&o.plan)).map(|p| p.before.project)),
            ["api", "cbm", "plans", plan, "apply"] => Some(s.cbm_plan_project(plan)),
            ["api", "cbm", "operations", op] => Some(s.cbm_operation_project(op)),
            _ => None,
        };
        if let Some(owner) = owner {
            let owner = owner.map_err(|e| {
                if parts.uri.path().starts_with("/api/cbm/") && e.starts_with("Unknown CBM ") {
                    crate::cbm_management::evidence_expired()
                } else {problem(StatusCode::NOT_FOUND, "project_resource_unavailable", e)}
            })?;
            if owner != p.root {
                return Err(problem(StatusCode::CONFLICT, "project_mismatch", "This plan or operation belongs to another project. Return to its Project settings to continue."));
            }
        }
        Ok(Self(App { inner: app.inner.clone(), project: p.root }))
    }
}
pub struct Inner {
    initial_project: String,
    pub(crate) web_push: Mutex<crate::web_push::Runtime>,
    pub(crate) web_identity: Mutex<crate::web_identity::Runtime>,
    pub(crate) migration: crate::migration::http::Runtime,
    pub(crate) storage: crate::storage::Runtime,
    pub(crate) remote_engine: std::sync::OnceLock<Arc<crate::remote_access::engine::Engine>>,
    pub(crate) history: Mutex<crate::history::Reader>,
    #[cfg(test)]
    pub(crate) assignment_probe: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    pub(crate) device_history_probe: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    pub(crate) dictation: tokio::sync::OnceCell<Arc<crate::dictation::Service>>,
    pub(crate) quota_runtime: Mutex<crate::quota::Runtime>,
    pub(crate) claude_quota_runtime: Mutex<crate::quota::Runtime>,
    pub(crate) agy_quota_runtime: Mutex<crate::quota::Runtime>,
    #[cfg(test)]
    pub(crate) agy_binary: Mutex<Option<PathBuf>>,
    pub(crate) git_review: crate::git_review::Runtime,
    pub(crate) review_panel: crate::review_panel::Runtime,
    pub store: Mutex<Store>,
    pub(crate) forge: crate::forge::Runtime,
    pub(crate) forge_inventory: Mutex<crate::forge_profiles::Inventory>,
    pub(crate) workspace_updates: crate::workspace_events::Updates,
    pub artifact_store: Arc<Mutex<Option<PathBuf>>>,
    pub host: String,
    pub binary: PathBuf,
    pub native_role_root: Mutex<PathBuf>,
    pub(super) cookie: String,
    pub(super) cookie_name: String,
    pub(super) admin: String,
    pub(super) recovery: String,
    pub(super) launch: Mutex<Option<String>>,
    pub(crate) active: Mutex<HashMap<String, watch::Sender<bool>>>,
    pub(super) session_removals: Mutex<HashSet<String>>,
    pub(crate) delegated_cursor: Mutex<String>,
    pub(crate) native_reuse: crate::native::reuse::Slot,
    pub(crate) claude_reuse: crate::claude::reuse::Slot,
    pub(crate) opencode_reuse: crate::connected_opencode::reuse::Slot,
    #[cfg(test)]
    pub(crate) claude_transport: Mutex<Option<crate::claude_fixture::Transport>>,
    pub(crate) session_credentials: Mutex<HashMap<String, String>>,
    #[cfg(test)]
    pub(crate) continuity_bound: Mutex<Option<serde_json::Value>>,
    pub(super) broken: AtomicBool,
    pub(crate) activity_recording_warning: AtomicBool,
    pub restart: crate::application::Restart,
    pub(crate) terminals: crate::terminal::Manager,
    pub update: std::sync::OnceLock<Result<Arc<crate::updater::Update>, String>>,
    pub stop_request: tokio::sync::Notify,
    queue_retry_pending: AtomicBool,
    pub shutdown_requested: AtomicBool,
    pub availability: Option<String>,
    pub(crate) auth_scope: Mutex<Option<crate::managed_tools::OwnedLock>>,
    #[cfg(test)]
    pub(crate) scope_root: Mutex<Option<PathBuf>>,
    #[cfg(test)]
    pub(super) release_probe: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    pub(crate) runner_runtime: Mutex<crate::runner_management::Runtime>,
    pub(crate) context_mode: Arc<crate::external_tools::context_mode::lifecycle::Runtime>,
    pub team: Mutex<Option<Arc<crate::opencode::Runner>>>,
    pub team_unavailable: Mutex<String>,
}
impl std::ops::Deref for App {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.inner
    }
}
impl App {
    pub fn new(store: Store, host: String, binary: PathBuf, availability: Option<String>, admin: String, recovery: String) -> Self {
        Self::with_browser_cookie(store, host, binary, availability, admin, recovery, secret())
    }
    pub fn with_browser_cookie(
        mut store: Store,
        host: String,
        binary: PathBuf,
        mut availability: Option<String>,
        admin: String,
        recovery: String,
        cookie: String,
    ) -> Self {
        let selected = store.configuration().ok().and_then(|c| c.runner);
        store.default_codex = Some(binary.clone());
        let maintenance = store.runner_update_blocks_launcher(&binary);
        if selected.is_none() && matches!(maintenance, Ok(false)) {
            let resolved = if binary.is_absolute() {
                Some(binary.clone())
            } else {
                std::env::var_os("PATH").and_then(|paths| {
                    std::env::split_paths(&paths)
                        .map(|p| p.join(&binary))
                        .find(|p| p.is_file())
                })
            };
            if let Some(path) = resolved.filter(|p| p.is_absolute())
                && let Ok(bytes) = std::fs::read(&path)
            {
                let digest = crate::tasks::digest(&bytes);
                let result = (|| -> Result<(), String> {
                    store.register_codex(digest.clone())?;
                    let mut c = store.configuration()?;
                    c.revision = store.next_configuration_revision()?;
                    c.runner = Some(deck2_shared::RunnerBinding {
                        path: path.to_string_lossy().into_owned(),
                        executable: digest,
                        ownership: "external_unknown".into(),
                        model: None,
                        qualification: crate::runner_management::QUALIFICATION.into(),
                        catalog: None,
                    });
                    store.save_configuration(&c)
                })();
                if let Err(e) = result {
                    availability = Some(e);
                }
            }
        } else if let Err(error) = maintenance {
            availability = Some(error);
        } else if selected.is_some() {
            // The persisted browser selection is authoritative. Startup overrides
            // are inspection candidates, never permission to replace it.
            availability = None;
        }
        let native_reuse=crate::native::reuse::Slot::default();
        let broken=native_reuse.recover(&store).is_err();
        let project = store.project.clone();
        let workspace_updates = store.workspace_updates.clone();
        workspace_updates.observe(&store.conn);
        let app=Self { project: project.clone(), inner: Arc::new(Inner {
            initial_project: project,
            storage: crate::storage::Runtime::new(&store),
            artifact_store: store.artifact_store.clone(),
            store: Mutex::new(store),
            forge: Default::default(),
            forge_inventory: Default::default(),
            workspace_updates,
            web_push: Mutex::new(Default::default()),
            web_identity: Mutex::new(Default::default()),
            migration: Default::default(),
            remote_engine: std::sync::OnceLock::new(),
            history: Mutex::new(Default::default()),
            #[cfg(test)]
            assignment_probe: Mutex::new(None),
            #[cfg(test)]
            device_history_probe: Mutex::new(None),
            dictation:tokio::sync::OnceCell::new(),
            quota_runtime: Mutex::new(Default::default()),
            claude_quota_runtime: Mutex::new(Default::default()),
            agy_quota_runtime: Mutex::new(Default::default()),
            #[cfg(test)]
            agy_binary: Mutex::new(None),
            git_review: Default::default(),
            review_panel: Default::default(),
            cookie_name: format!("deck2_{}", host.rsplit(':').next().unwrap_or("local")),
            host,
            native_role_root: Mutex::new(std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".codex"))),
            binary,
            auth_scope:Mutex::new(None),
            #[cfg(test)]
            scope_root:Mutex::new(None),
            #[cfg(test)]
            release_probe:Mutex::new(None),
            runner_runtime:Mutex::new(Default::default()),
            context_mode: Arc::default(),
            cookie,
            admin,
            recovery,
            launch: Mutex::new(None),
            active: Mutex::new(HashMap::new()),
            session_removals: Mutex::default(),
            delegated_cursor: Mutex::new(String::new()),
            native_reuse,
            claude_reuse: crate::claude::reuse::Slot::default(),
            opencode_reuse: crate::connected_opencode::reuse::Slot::default(),
            #[cfg(test)]
            claude_transport: Mutex::new(None),
            session_credentials: Mutex::new(HashMap::new()),
            #[cfg(test)]
            continuity_bound: Mutex::new(None),
            broken: AtomicBool::new(broken),
            activity_recording_warning: AtomicBool::new(false),
            restart: crate::application::Restart::new(),
            terminals: Default::default(),
            update: std::sync::OnceLock::new(),
            stop_request: Default::default(),
            queue_retry_pending: AtomicBool::new(false),
            shutdown_requested: AtomicBool::new(false),
            availability,
            team:Mutex::new(None),
            team_unavailable:Mutex::new("Team execution requires explicit --opencode and --investigator-model at host startup".into()),
        })};
        let reserved = {
            let s = app.store.lock().unwrap();
            s.affected_work().unwrap_or(true) || s.ordinary_preparing().unwrap_or(true)
        };
        if reserved {
            let _ = app.retain_auth_scope();
        }
        app
    }
    pub(crate) fn from_inner(inner:Arc<Inner>)->Self {Self {project:inner.initial_project.clone(),inner}}
    pub fn project_context(&self,id:&str)->Result<Self,String>{
        let project=self.store.lock().unwrap().project_by_id(id)?;
        Ok(Self{inner:self.inner.clone(),project:project.root})
    }
    pub(crate) fn for_session(&self, id: &str) -> Result<Self,String> {
        let project=self.store.lock().unwrap().execution_project(id)?;
        Ok(Self {inner:self.inner.clone(), project:project.root})
    }
    pub(crate) fn for_command(&self, id:&str)->Result<Self,String>{ self.for_session(&self.receipt(id)?.session) }
    pub(crate) fn native_admin(&self, value: &str) -> bool { value == self.admin }
    pub(crate) fn expire_browser_session(&self, headers: &mut axum::http::HeaderMap) {
        crate::web_identity::expire_cookie(headers, &self.cookie_name);
    }
    pub(crate) fn browser_session(&self, headers: &axum::http::HeaderMap) -> bool {
        crate::remote_access::unique_cookie(headers, &self.cookie_name) == Some(self.cookie.as_str())
    }
    pub fn remote_engine(&self, engine: Arc<crate::remote_access::engine::Engine>) {
        engine.bind_preview_updates(self.workspace_updates.clone());
        assert!(self.remote_engine.set(engine).is_ok());
    }
    pub fn browser_identity(&self, identity: crate::web_identity::Identity) {
        self.terminals.load(identity.local_state.as_deref());
        identity.remote.bind_terminals(self.terminals.weak());
        self.web_identity.lock().unwrap().identity = identity;
    }
    pub(crate) fn check_original_context(&self, id: &str) -> Result<(), String> {
        // Shared with workspace/notification projections: history before Store.
        let history = self.history.lock().map_err(|_| "Original history unavailable")?;
        let store = self.store.lock().map_err(|_| "State lock failed")?;
        store.execution_project(id)?;
        history.check_context(&store.session_by_id(id)?)
    }
    pub async fn adopt_history(&self, path: PathBuf) {
        let app = self.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let mut reader = app.history.lock().unwrap();
            if reader.root.as_ref().is_some_and(|p| p.is_dir())
                && let Err(e) = reader.adopt(&path)
            {
                reader.adoption_issue(e);
            }
            if let Ok(catalog)=reader.catalog() {
                let mut store=app.store.lock().unwrap();
                for project in catalog["projects"].as_array().into_iter().flatten() {
                    if let Some(root)=project["path"].as_str() {let _=store.register_project(root);}
                }
            }
        })
        .await;
    }
    pub fn history_root(&self, root: Option<PathBuf>) {
        self.history.lock().unwrap().root = root;
    }
    pub fn artifact_root(&self) -> Result<PathBuf, String> {
        self.artifact_store
            .lock()
            .unwrap()
            .clone()
            .map(Ok)
            .unwrap_or_else(crate::managed_tools::default_root)
    }
    pub(super) fn qualification(&self) -> Option<String> {
        self.team.lock().unwrap().as_ref().filter(|r|r.matches_project(&self.project)).map(|r| {
            crate::tasks::digest(
                serde_json::to_string(&crate::configuration::assignment_from_runner(r))
                    .unwrap()
                    .as_bytes(),
            )
        })
    }
    pub fn start_context_mode_lifecycle(&self) {
        crate::external_tools::context_mode::lifecycle::start(self);
    }
    pub fn persistence_available(&self) -> bool {
        !self.broken.load(Ordering::SeqCst)
    }
    pub fn storage_failed(&self) {
        self.mark_broken();
        if let Ok(active) = self.active.try_lock() {
            for c in active.values() {
                let _ = c.send(true);
            }
        }
    }
    pub fn start_task(&self, task: &str, attempt: &str) -> Result<(), String> {
        if self.broken.load(Ordering::SeqCst) {
            return Err("Persistence unavailable; child dispatch blocked".into());
        }
        let normal = {
            let s = self.store.lock().unwrap();
            let t = s.task(task)?;
            s.get(&t.root)?
                .is_some_and(|r| r.mode == deck2_shared::Mode::SessionV1)
        };
        if normal {
            return self.pump_members();
        }
        let runner = self
            .team
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| self.team_unavailable.lock().unwrap().clone())?;
        let key = format!("child:{attempt}");
        let mut active = self.active.lock().unwrap();
        if self.shutdown_requested.load(Ordering::SeqCst) {return Err("Host is shutting down; launch blocked".into());}
        if active.keys().any(|k| k.starts_with("child:")) {
            return Ok(());
        }
        let s = self.store.lock().unwrap();
        if !s.task_dispatch_ready(task, attempt)? {
            return Ok(());
        }
        let t = s.task(task)?;
        let root = s.get(&t.root)?.ok_or("Root missing")?;
        let snapshot = root
            .configuration
            .as_ref()
            .ok_or("Historical assignment was not recorded; child dispatch blocked")?;
        let project=s.execution_project(&t.session)?;
        if !runner.matches_project(&project.root){return Err("Prepared resource belongs to another project".into());}
        let tools = s.execution_tools(snapshot)?;
        if root.mode.ordinary() && !runner.matches_selection(&tools, snapshot.helper.as_ref()) {
            return Err("Prepared Investigator tools differ from admission; save Session configuration again".into());
        }
        if snapshot.investigator.as_ref()
            != Some(&crate::configuration::assignment_from_runner(&runner))
        {
            return Err("Prepared resource differs from admitted assignment; no fallback".into());
        }
        if t.attempts
            .iter()
            .find(|a| a.id == attempt)
            .is_none_or(|a| a.phase != deck2_shared::Phase::Accepted)
        {
            return Ok(());
        }
        drop(s);
        let (sender, _receiver) = watch::channel(false);
        active.insert(key, sender);
        tokio::spawn(runner.run(App{inner:self.inner.clone(),project:project.root}, task.into(), attempt.into()));
        Ok(())
    }
    pub(crate) fn save_lifecycle(
        &self,
        c: &mut crate::lifecycle::Change,
        expected: &mut crate::lifecycle::Change,
    ) -> Result<(), String> {
        let result = self
            .store
            .lock()
            .map_err(|_| "State lock failed")?
            .update_lifecycle(c, expected);
        if result.is_err() {
            self.storage_failed();
        }
        result
    }
    pub fn change(&self, id: &str, f: impl FnOnce(&mut Receipt)) -> Result<(), String> {
        self.change_receipt(id, None, f)
    }
    pub(crate) fn append_claude_delta(&self, id: &str, text: &str, sdk_received_ms: Option<u64>, new_segment: bool) -> Result<(), String> {
        self.change_receipt(id, sdk_received_ms, |r| {
            r.first_output_ms.get_or_insert_with(crate::now);
            if new_segment && !text.is_empty() {
                if !r.text.is_empty() { r.text.push_str("\n\n"); }
                r.message_times.push(deck2_shared::MessageTime { start: r.text.encode_utf16().count(), at_ms: crate::now(), kind: Some(deck2_shared::MessageKind::Progress) });
            }
            r.text.push_str(text);
        })
    }
    fn change_receipt(&self, id: &str, sdk_received_ms: Option<u64>, f: impl FnOnce(&mut Receipt)) -> Result<(), String> {
        let result = (|| {
            let mut s = crate::latency::locked_checked(&self.store).map_err(|_| "State lock failed")?;
            let mut r = s.get(id)?.ok_or("Receipt missing")?;
            let previous_text_bytes = r.text.len();
            f(&mut r);
            if !r.phase.active() {
                r.context.compacting = None;
            }
            if r.phase != deck2_shared::Phase::Running {
                r.context.provider_retry = None;
            }
            s.save(&mut r)?;
            if let Some(received) = sdk_received_ms {
                self.workspace_updates.record_claude_append(
                    id, r.revision, received, previous_text_bytes, &r.text[previous_text_bytes..],
                );
            }
            Ok(())
        })();
        if result.is_err() {
            self.mark_broken();
            for c in self.active.lock().unwrap().values() {
                let _ = c.send(true);
            }
        }
        result
    }
    pub fn receipt(&self, id: &str) -> Result<Receipt, String> {
        crate::latency::locked_checked(&self.store)
            .map_err(|_| "State lock failed")?
            .get(id)?
            .ok_or("Unknown command identity".into())
    }
    pub(super) fn release_settled_auth_scope(&self) {
        let active = self.active.lock().unwrap();
        let store = self.store.lock().unwrap();
        self.release_auth_if_settled(&active, &store);
    }
    pub(crate) fn release_auth_if_settled(
        &self,
        active: &HashMap<String, watch::Sender<bool>>,
        store: &Store,
    ) {
        // Admission uses the same active -> Store -> auth_scope order. Keep both
        // guards through release; terminal receipts alone do not settle processes.
        // Failed reads and uncertain login ownership conservatively retain scope.
        if active.is_empty()
            && store.affected_work().is_ok_and(|busy| !busy)
            && store.runner_busy().is_ok_and(|busy| !busy)
        {
            #[cfg(test)]
            self.probe_release();
            // flock belongs to the open file description. Concurrent subprocess
            // creation can inherit a CLOEXEC copy until exec; dropping our copy
            // alone would temporarily leave a settled reservation locked.
            let mut scope = self.auth_scope.lock().unwrap();
            if scope
                .as_ref()
                .is_some_and(|file| fs2::FileExt::unlock(&file.0).is_ok())
            {
                scope.take();
            }
        }
    }
    #[cfg(test)]
    fn probe_release(&self) {
        let probe = self.release_probe.lock().unwrap().take();
        if let Some(probe) = probe {
            probe();
        }
    }
    pub(super) fn signal_cancelled_roots(&self)->Result<(),String> {
        let active=self.active.lock().map_err(|_|"Admission lock failed")?;
        let store=self.store.lock().map_err(|_|"State lock failed")?;
        for r in store.all()?.into_iter().filter(|r|r.cancel_requested) {if let Some(sender)=active.get(&r.id) {let _=sender.send(true);}}
        Ok(())
    }
    pub(super) fn mark_broken(&self) {
        self.broken.store(true, Ordering::SeqCst);
        self.workspace_updates.notify();
    }
    pub fn clear_active(&self, id: &str) {
        if self.active.lock().unwrap().remove(id).is_some() {
            self.workspace_updates.notify();
        }
        // Legacy settlement can be observed before its worker key is removed.
        // Retry only the exclusive legacy lane; connected admission retains its
        // own fair pump. start_task rechecks live keys and durable uncertainty.
        let pending = (|| -> Result<_, String> {
            let store = self.store.lock().map_err(|_| "State lock failed")?;
            for task in store.tasks()? {
                if store.get(&task.root)?.is_some_and(|r| r.mode != deck2_shared::Mode::SessionV1)
                    && let Some(attempt) = task.attempts.iter().find(|a| a.phase == deck2_shared::Phase::Accepted)
                {
                    return Ok(Some((task.id, attempt.id.clone())));
                }
            }
            Ok(None)
        })();
        match pending {
            Ok(Some((task, attempt))) => {
                if self.start_task(&task, &attempt).is_err() { self.storage_failed(); }
            }
            Err(_) => self.storage_failed(),
            Ok(None) => {}
        }
        if self.pump_members().is_err() { self.storage_failed(); }
        self.release_settled_auth_scope();
        self.pump_queue();
    }
    pub fn pump_queue(&self) {
        if self.pump_members().is_err() { self.storage_failed();return; }
        if self.broken.load(Ordering::SeqCst) {
            return;
        }
        let mut active = self.active.lock().unwrap();
        if self.shutdown_requested.load(Ordering::SeqCst) { return; }
        let mut s = self.store.lock().unwrap();
        let cap = match s.lead_limit() { Ok(cap) => cap, Err(_) => return };
        let live = match self.live_roots(&active, &s, "") { Ok(live) => live, Err(_) => return };
        #[cfg(test)]
        if let Some(transport) = self.claude_transport.lock().unwrap().as_ref()
            && transport.settle_waiting_roots(&mut s, &live).is_err()
        {
            self.mark_broken();
            return;
        }
        let live_members = active.keys().filter_map(|key| key.strip_prefix("child:").map(str::to_owned)).collect();
        let recovered = crate::agy::settle_recovered(&mut s, &live)
            .and_then(|agy| crate::agy::member::settle_recovered(&mut s, &live_members).map(|member| agy || member))
            .and_then(|agy| crate::claude::settle_recovered(&mut s, &live).map(|claude| agy || claude))
            .and_then(|claude| crate::claude::member::settle_recovered(&mut s, &live_members).map(|member| claude || member))
            .and_then(|claude| crate::codex_member::settle_recovered(&mut s, &live_members).map(|member| claude || member))
            .and_then(|claude| self.native_reuse.settle_waiting_roots(&mut s, &live).map(|codex| claude || codex));
        let recovering = match recovered {
            Ok(recovering) => recovering,
            Err(_) => { self.mark_broken(); return; }
        };
        // Explanation only; a failure here must not hold the queue.
        let _ = s.explain_member_wait();
        let affected = s.affected_work().unwrap_or(true);
        if affected && self.retain_auth_scope().is_err() { return; }
        let mut retry_at = None;
        let next = s.claim_next_with_limit(&live, cap, &mut retry_at);
        if affected && matches!(&next, Ok(None)) {
            // A redundant outcome can drain the queue without starting a worker.
            self.release_auth_if_settled(&active, &s);
        }
        if matches!(next, Ok(None)) {
            let now = crate::now();
            let retry_delay = retry_at.map(|at| at.saturating_sub(now));
            if let Some(delay) = retry_delay.into_iter().chain(recovering.then_some(3_000)).min()
                && !self.queue_retry_pending.swap(true, Ordering::SeqCst)
            {
                let weak = Arc::downgrade(&self.inner);
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(delay.min(3_000))).await;
                    if let Some(inner) = weak.upgrade() {
                        let app = App::from_inner(inner);
                        app.queue_retry_pending.store(false, Ordering::SeqCst);
                        app.pump_queue();
                    }
                });
            }
        }
        drop(s);
        if next.is_err() {
            self.mark_broken();
            return;
        }
        if let Ok(Some(r)) = next {
            // The claim fixes the receipt owner. Native admission resolves and
            // validates that owner's captured executable, never this App view.
            let (sender, receiver) = watch::channel(false);
            active.insert(r.id.clone(), sender);
            tokio::spawn(crate::native::run(
                self.clone(),
                r.id,
                self.binary.clone(),
                receiver,
            ));
            drop(active);
            self.pump_queue();
        }
    }
    pub fn close_workspace_updates(&self) {
        self.workspace_updates.close();
    }
    pub async fn close_terminals(&self) {
        self.terminals.shutdown();
        self.terminals.drain().await;
    }
    pub fn shutdown(&self) {
        let forced = {
            let _admission = self.active.lock().unwrap();
            let forced = self.restart.forces_work();
            if !forced && self.restart.pending() { return; }
            self.shutdown_requested.store(true, Ordering::SeqCst);
            forced
        };
        self.terminals.shutdown();
        self.shutdown_native();
        {
            let mut store = self.store.lock().unwrap();
            // The force request already recorded exact receipt cancellation
            // under the admission lock, without touching queued continuations.
            if !forced {
                match store.all() {
                    Ok(rows) => {
                        for r in rows.into_iter().filter(|r| r.phase.active() &&
                            !(crate::claude::is_receipt(r) && r.dispatch_ms.is_none())) {
                            if store.request_receipt_cancel(&r.id).is_err() {
                                self.mark_broken();
                            }
                        }
                    }
                    Err(_) => self.mark_broken(),
                }
            }
            if store.cancel_tasks_for_shutdown(forced).is_err() {
                self.mark_broken();
            }
        }
        for c in self.active.lock().unwrap().values() {
            let _ = c.send(true);
        }
    }
    pub async fn drain_shutdown(&self) {
        let drain = async {
            self.terminals.drain().await;
            self.retire_native().await.ok();
            // A worker can exit while its detached native cleanup still owns
            // the child. Keep the runtime alive to reap it before exiting.
            while !self.active.lock().unwrap().is_empty() || self.native_retiring() {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        };
        // A thread's normal retirement can take the whole shutdown budget.
        // Keep the same drain future alive through escalation so its workers
        // can collect exit status and release the actual reservations.
        tokio::pin!(drain);
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
        let grace = deadline - std::time::Duration::from_secs(5);
        if tokio::time::timeout_at(grace, &mut drain).await.is_err() {
            self.interrupt_stalled_shutdown();
            if tokio::time::timeout_at(deadline, drain).await.is_err() {
                eprintln!("Deck shutdown: native settlement is still unconfirmed");
            }
        }
    }
    pub fn write_restart_cookie(&self, stream: &mut impl std::io::Write) -> std::io::Result<()> {
        stream.write_all(self.cookie.as_bytes())
    }
    pub fn issue_launch(&self) -> String {
        let token = secret();
        *self.launch.lock().unwrap() = Some(token.clone());
        token
    }
}
pub fn secret() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .merge(crate::storage::routes())
        .merge(crate::terminal::http::routes())
        .merge(crate::previews::http::routes())
        .route(
            "/api/application/restart",
            get(crate::application::status).post(crate::application::restart),
        )
        .route("/api/update", get(crate::updater::status))
        .route("/api/update/check", post(crate::updater::check))
        .route("/api/update/stage", post(crate::updater::stage))
        .route("/api/update/defer", post(crate::updater::defer))
        .route("/api/update/activate", post(crate::updater::activate))
        .route(
            "/api/health",
            get(|| async {
                (
                    [(header::CACHE_CONTROL, "no-store")],
                    Json(json!({"api": API})),
                )
            }),
        )
}
