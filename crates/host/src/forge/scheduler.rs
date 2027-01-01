//! Scheduling uses wall-clock deadlines. Recompute from completion, including
//! after suspension. No missed-tick queue and no timer when the roster is empty.
use super::*;
use std::sync::{Mutex as Lock, atomic::Ordering};
use tokio::{sync::Notify, task::JoinSet};

#[derive(Default)]
pub(super) struct Timer {
    pub changed: Notify,
    #[cfg(test)]
    pub panic_next: std::sync::atomic::AtomicBool,
    prompts: Lock<HashSet<String>>,
    pub warm: Lock<HashMap<String, (i64, forge_profiles::Profile)>>,
    children: Lock<HashMap<String, u32>>,
    pub status: Lock<HashMap<String, Status>>,
}

#[derive(Default, Debug)]
pub(super) struct Status {
    pub last_run: Option<u64>,
    pub error: Option<Error>,
    pub pending: usize,
    pub attention: Option<String>,
    pub scan: Option<(i64, Value)>,
}

impl Timer {
    pub fn prompt(&self, id: &str) {
        self.prompts.lock().unwrap().insert(id.to_owned());
        self.changed.notify_one();
    }

    // Called inside the revocation transaction. The registration cannot race
    // the store lock and is removed before the owned child can be reaped.
    pub fn cancel(&self, id: &str) -> Result<bool> {
        self.warm.lock().unwrap().remove(id);
        let children = self.children.lock().unwrap();
        let Some(pid) = children.get(id) else {
            return Ok(false);
        };
        if unsafe { libc::kill(-(*pid as i32), libc::SIGKILL) } != 0
            && std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
        {
            return Err(Error::Crashed);
        }
        Ok(true)
    }
}

pub(super) struct Running<'a>(&'a Timer, String);
impl<'a> Running<'a> {
    pub fn register(app: &'a App, scope: &Scope<'_>, pid: u32) -> Result<Self> {
        let store = app.store.lock().unwrap();
        let (p, h, r) = coordinator::enabled(&store, &app.project)?;
        if p.id != scope.project
            || h != scope.host
            || r != scope.revision
            || app.shutdown_requested.load(Ordering::SeqCst)
        {
            return Err(Error::Unauthorized);
        }
        let timer = &app.forge.timer;
        let mut children = timer.children.lock().unwrap();
        if children.contains_key(&p.id) {
            return Err(Error::Busy);
        }
        children.insert(p.id.clone(), pid);
        Ok(Self(timer, p.id))
    }
}
impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.children.lock().unwrap().remove(&self.1);
    }
}

#[derive(Default)]
struct Schedule {
    scan: u64,
    due: u64,
    retry: u64,
    busy: Option<tokio::task::Id>,
    again: bool,
}
impl Schedule {
    fn finish(&mut self, now: u64, scan: bool, result: Result<Option<u64>>) -> Option<Error> {
        self.busy = None;
        match result {
            Ok(next) => {
                self.retry = 0;
                if scan {
                    self.scan = now + 300_000;
                }
                self.due = next
                    .unwrap_or(u64::MAX)
                    .clamp(now + 1_000, now + 30_000)
                    .min(self.scan);
                None
            }
            Err(e) => {
                self.retry = (2 * self.retry).clamp(5_000, 300_000);
                let delay = match e {
                    Error::Retry(ms) => ms.max(self.retry),
                    _ => self.retry,
                };
                self.due = now.saturating_add(delay);
                Some(e)
            }
        }
    }
}

pub(super) fn roster(app: &App) -> Result<Vec<(String, bool)>> {
    let store = app.store.lock().unwrap();
    let marker = storage::Marker::current(&store.conn).map_err(|_| Error::Storage)?;
    if marker.uncertain {
        return Ok(vec![]);
    }
    let mut stmt = store.conn.prepare(
        "SELECT project,enabled FROM forge_authorizations
      WHERE host=?1 AND (enabled=1 OR EXISTS(SELECT 1 FROM meta WHERE key='forge-off:'||project AND value=host))",
    )?;
    Ok(stmt
        .query_map([marker.host], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

impl App {
    pub(crate) fn forge_settled(&self) {
        if self.forge.development.get().is_none() {
            return;
        }
        let store = self.store.lock().unwrap();
        let execution = projects::id(&self.project);
        if let Ok(parent)=store.conn.query_row("SELECT parent FROM forge_sessions JOIN forge_authorizations ON parent=project WHERE execution=?1 AND enabled=1",[execution],|r|r.get::<_,String>(0)){
            self.forge.timer.prompt(&parent);
        }
    }

    pub async fn forge_loop(self, stop: tokio::sync::oneshot::Receiver<()>) {
        if self.forge.development.get().is_none() {
            return;
        }
        let timer = &self.forge.timer;
        tokio::pin!(stop);
        let mut jobs = JoinSet::new();
        let mut schedules = HashMap::<String, Schedule>::new();
        while !self.shutdown_requested.load(Ordering::SeqCst) {
            let now = crate::now();
            let mut wake = u64::MAX;
            if let Ok(rows) = roster(&self) {
                let mut prompts = std::mem::take(&mut *timer.prompts.lock().unwrap());
                schedules.retain(|id, s| s.busy.is_some() || rows.iter().any(|(p, _)| p == id));
                for (id, enabled) in rows {
                    let s = schedules.entry(id.clone()).or_default();
                    if prompts.remove(&id) {
                        if s.busy.is_some() {
                            s.again = true
                        } else {
                            s.due = now;
                        }
                    }
                    if s.busy.is_some() {
                        continue;
                    }
                    if s.due > now {
                        wake = wake.min(s.due);
                        continue;
                    }
                    let scan = s.scan <= now;
                    let host = self.clone();
                    let job = jobs.spawn(async move {
                        #[cfg(test)]
                        if host.forge.timer.panic_next.swap(false, Ordering::SeqCst) {
                            panic!("test job panic")
                        }
                        let result = match host.project_context(&id) {
                            Ok(app) if enabled => tick(&app, &id, scan).await,
                            Ok(app) => settings::handle(&app, None).await.map(|_| None),
                            Err(_) => Err(Error::Restricted),
                        };
                        (scan, result)
                    });
                    s.busy = Some(job.id());
                }
            } else {
                wake = now + 30_000;
            }
            tokio::select! {
                _=timer.changed.notified()=>{},
                _=&mut stop=>break,
                _=tokio::time::sleep(Duration::from_millis(wake.saturating_sub(now).min(5000))),if wake!=u64::MAX=>{},
                done=jobs.join_next_with_id(),if !jobs.is_empty()=>{
                    let done=done.unwrap();
                    let failed=done.is_err();
                    let (job,(scan,result))=match done{
                        Ok(done)=>done,
                        Err(e)=>(e.id(),(false,Err(Error::Crashed))),
                    };
                    if let Some((id,s))=schedules.iter_mut().find(|(_,s)|s.busy==Some(job)) {
                        let again=std::mem::take(&mut s.again);
                        let now=crate::now();
                        let error=s.finish(now,scan,result);
                        if again && !failed {s.due=0;}
                        timer.status.lock().unwrap().entry(id.clone()).or_default().error=error;
                    }
                }
            }
        }
        jobs.shutdown().await;
    }
}

// Recheck on every reconciliation. A process that outlives the old host
// may still be running when the new one opens the store.
fn settle_interrupted(app: &App, project: &str) -> Result<Option<String>> {
    let active = app.active.lock().unwrap();
    let mut store = app.store.lock().unwrap();
    let mut attention = None;
    for receipt in store.pending_receipts().map_err(|_| Error::Storage)? {
        if receipt.phase != deck2_shared::Phase::Uncertain || active.contains_key(&receipt.id) {
            continue;
        }
        let coordinator = store.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM meta WHERE key=?1 AND value=?2)",
            rusqlite::params![format!("forge-coordinator:{project}"), receipt.session],
            |row| row.get::<_, bool>(0),
        )?;
        if !coordinator
            && !(settings::table(&store, "forge_sessions")?
                && store.conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM forge_sessions WHERE parent=?1 AND session=?2)",
                    [project, &receipt.session],
                    |row| row.get::<_, bool>(0),
                )?)
        {
            continue;
        }
        let command = receipt.id.clone();
        if !store
            .settle_interruption(receipt)
            .map_err(|_| Error::Storage)?
        {
            attention = Some(format!(
                "Interrupted command {command}. Inspect the previous native process. Run deck2 recover only after confirming previous processes have stopped."
            ));
        }
    }
    Ok(attention)
}

// Restore a previous observation only for the same Deck host and policy.
// A fresh scan (even one that failed) supersedes the saved observation.
pub(super) fn add_summary(
    app: &App,
    id: &str,
    host: &str,
    revision: i64,
    page: &mut Value,
) -> Result<()> {
    use rusqlite::OptionalExtension;
    let store = app.store.lock().unwrap();
    let statuses = app.forge.timer.status.lock().unwrap();
    if let Some(status) = statuses.get(id) {
        page["attention"] = json!(status.attention);
        page["scanFailed"] = json!(status.error.is_some());
        if let Some((policy, scan)) = &status.scan
            && *policy == revision
        {
            page["scan"] = scan.clone();
        }
    } else {
        let saved: Option<String> = store
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key=?1",
                [format!("forge-scan:{id}")],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(value) = saved.and_then(|v| serde_json::from_str::<Value>(&v).ok())
            && value["host"] == host
            && value["revision"] == revision
        {
            page["scan"] = value["scan"].clone();
            page["previous"] = json!(true);
        }
    }
    Ok(())
}

pub(super) async fn tick(app: &App, id: &str, scan: bool) -> Result<Option<u64>> {
    let (binding, host, revision) = coordinator::enabled(&app.store.lock().unwrap(), &app.project)?;
    projects::validate(&binding).map_err(|_| Error::Restricted)?;
    if scan {
        app.forge
            .timer
            .status
            .lock()
            .unwrap()
            .entry(id.to_owned())
            .or_default()
            .scan = None;
    }
    let interrupted = settle_interrupted(app, &binding.id)?;
    let call = |op: &'static str, args: Value| {
        rpc(
            app,
            Scope {
                project: id,
                host: host.clone(),
                revision,
                work: op == "run",
            },
            op,
            args,
            Arc::new(()),
        )
    };
    let mut next = None;
    let mut failure = None;
    let mut summary = None;
    let mut account_changed = false;
    for trigger in ["scheduled", "reconcile"] {
        if !scan && trigger == "scheduled" {
            continue;
        }
        if trigger == "reconcile" {
            let warm = app.forge.timer.warm.lock().unwrap().remove(id);
            if let Some((policy, profile)) = warm
                && policy == revision
            {
                forge_profiles::warm(app, &profile).await;
            }
        }
        let args = json!({"projectId":id,"trigger":trigger,"dryRun":false,"key":uuid::Uuid::new_v4().to_string()});
        match call("run", args).await {
            Err(e) if trigger == "scheduled" => failure = Some(e),
            Err(e) => return Err(e),
            Ok(v) => {
                account_changed |= v["reason"] == "account_changed"
                    || v["actions"].as_array().is_some_and(|actions| {
                        actions
                            .iter()
                            .any(|action| action["reason"] == "account_changed")
                    });
                if trigger == "scheduled" && v.get("reason").is_none() && v["coalesced"] == false {
                    let mut snapshot = json!({
                        "viewerLogin":v["viewerLogin"], "approved":v["approved"],
                        "assignedToViewer":v["assignedToViewer"], "partial":v["partial"]
                    });
                    let actions: Vec<_> = v["actions"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter(|a| {
                            a.get("workId").is_none()
                                && !matches!(
                                    a["reason"].as_str(),
                                    Some("not_assigned" | "eligible" | "existing_work" | "queued")
                                )
                        })
                        .map(|a| json!({"number":a["number"],"reason":a["reason"]}))
                        .collect();
                    if !actions.is_empty() {
                        snapshot["actions"] = json!(actions);
                    }
                    summary = Some((revision, snapshot));
                }
                if let Some(t) = v["nextWakeAt"].as_u64() {
                    next = Some(t.min(next.unwrap_or(t)))
                }
                if v.get("reason").is_some() {
                    failure = Some(Error::Unavailable)
                }
            }
        }
    }
    let mut items = Vec::new();
    let mut cursor = 0u64;
    let mut fingerprint = Value::Null;
    loop {
        let page = call(
            "work.list",
            json!({"projectId":id,"view":"pending","limit":100,"cursor":cursor.to_string()}),
        )
        .await?;
        if cursor != 0 && fingerprint != page["fingerprint"] {
            return Err(Error::Busy);
        }
        fingerprint = page["fingerprint"].clone();
        items.extend(page["items"].as_array().unwrap().iter().cloned());
        let Some(c) = page["nextCursor"].as_str() else {
            break;
        };
        cursor = c
            .parse::<u64>()
            .ok()
            .filter(|n| *n > cursor && *n <= 10000)
            .ok_or(Error::Invalid)?;
    }
    let outcome = coordinator::wake(app, &items, &host, revision).await;
    if scan {
        let store = app.store.lock().unwrap();
        let key = format!("forge-scan:{id}");
        // Skip identical scans, and keep idle projects with no observations write-free.
        let saved = if let Some((_, value)) = &summary
            && (value["viewerLogin"].is_string() || value.get("actions").is_some())
        {
            let data = json!({"host":host,"revision":revision,"scan":value});
            store.conn.execute(
                "INSERT INTO meta(key,value) VALUES(?1,?2)
                ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE value<>excluded.value",
                [key, data.to_string()],
            )
        } else {
            store.conn.execute("DELETE FROM meta WHERE key=?1", [key])
        };
        if saved.is_err() {
            eprintln!("Forge could not save the last scan for {id}");
        }
    }
    let mut status = app.forge.timer.status.lock().unwrap();
    let status = status.entry(id.to_owned()).or_default();
    status.last_run = Some(crate::now());
    status.pending = items.len();
    if scan {
        status.scan = summary;
    }
    let attention = interrupted.or(outcome?).or_else(|| {
        account_changed.then(|| "Paused because the GitHub account changed.".to_owned())
    });
    if attention != status.attention
        && let Some(reason) = &attention
    {
        eprintln!("Forge project {id}: {reason}");
    }
    status.attention = attention;
    failure.map_or(Ok(next), Err)
}

#[cfg(test)]
#[test]
fn long_suspend_and_backoff_schedule_from_completion() {
    let mut schedule = Schedule::default();
    schedule.finish(100, true, Ok(None));
    let resumed = 86_400_000;
    assert!(schedule.scan < resumed);
    schedule.finish(resumed, true, Ok(Some(700)));
    assert!(schedule.scan > resumed && schedule.due > resumed);
    let mut now = schedule.due;
    for _ in 0..12 {
        let before = schedule.retry;
        schedule.finish(now, false, Err(Error::Busy));
        assert!(schedule.retry >= before && schedule.due > now && schedule.due <= now + 300_000);
        now = schedule.due;
    }
    schedule.finish(now, true, Ok(None));
    assert_eq!(schedule.retry, 0);
    assert!(schedule.due > now);
}
