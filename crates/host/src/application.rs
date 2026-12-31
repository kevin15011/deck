//! Browser-initiated restart of the installed host, serialized with work admission.
use crate::server::{App, problem};
use axum::{
    Json,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use deck2_shared::API;
use serde_json::json;
use std::{
    collections::HashMap,
    fs::File,
    path::PathBuf,
    sync::{Mutex, OnceLock, atomic::Ordering},
};

pub enum RestartPlan {
    Installed(File),
    Forced { candidate: File, interrupted: Vec<String> },
    Update(crate::updater::UpdatePlan),
}

#[derive(Default)]
pub struct Restart {
    launcher: OnceLock<PathBuf>,
    managed: OnceLock<()>,
    pub parent_lost: std::sync::atomic::AtomicBool,
    generation: uuid::Uuid,
    candidate: Mutex<Option<RestartPlan>>,
    pub(crate) admission: tokio::sync::RwLock<()>,
}

impl Restart {
    pub fn new() -> Self {
        Self {
            generation: uuid::Uuid::new_v4(),
            ..Self::default()
        }
    }
    pub fn enable(&self, launcher: PathBuf) {
        let _ = self.launcher.set(launcher);
    }
    pub fn enable_managed(&self) {
        let _ = self.managed.set(());
    }

    pub fn pending(&self) -> bool {
        self.candidate.lock().unwrap().is_some()
    }
    pub(crate) fn forces_work(&self) -> bool {
        matches!(*self.candidate.lock().unwrap(), Some(RestartPlan::Forced { .. }))
    }
    pub(crate) fn generation(&self) -> uuid::Uuid {
        self.generation
    }

    pub(crate) fn request(&self, app: &App, plan: RestartPlan) {
        app.shutdown_requested.store(true, Ordering::SeqCst);
        app.terminals.shutdown();
        *self.candidate.lock().unwrap() = Some(plan);
        app.stop_request.notify_one();
    }

    pub fn take(&self) -> Option<RestartPlan> {
        self.candidate.lock().unwrap().take()
    }
}

impl crate::Store {
    pub(crate) fn settle_interruption(&mut self, mut receipt: deck2_shared::Receipt) -> Result<bool, String> {
        use deck2_shared::{DecisionState, Phase};
        let stopped = receipt.native_pid
            .and_then(|pid| i32::try_from(pid).ok()).filter(|pid| *pid > 1)
            .is_some_and(crate::claude::process_group_stopped);
        if !stopped {
            return Ok(false);
        }
        receipt.phase = Phase::Failed;
        crate::decisions::invalidate(&mut receipt, "Deck restart interrupted the owning attempt");
        for decision in &mut receipt.decisions {
            if matches!(decision.state, DecisionState::Dispatching | DecisionState::Delivered) {
                decision.state = DecisionState::Uncertain;
                decision.detail = "Deck stopped the process before confirming the outcome.".into();
            }
        }
        receipt.detail = "Deck stopped the native process. Its outcome is uncertain. Partial output was retained and the input will not replay.".into();
        self.save(&mut receipt)?;
        Ok(true)
    }

    pub(crate) fn interrupt_for_restart(&mut self) -> Result<Vec<String>, String> {
        let receipts = self.pending_receipts()?;
        self.conn.execute_batch("SAVEPOINT forced_restart")
            .map_err(|_| "Cannot record the interrupted attempts")?;
        let result = (|| {
            let mut interrupted = Vec::new();
            for mut receipt in receipts.into_iter().filter(|r| r.phase.active()) {
                // Keep queued continuations. Claude startup uses the durable
                // cancellation flag to stop before dispatch without retrying.
                let source = (!receipt.cancel_requested).then_some("shutdown");
                receipt.cancel_requested = true;
                crate::decisions::invalidate(&mut receipt, "Deck restart interrupted the owning attempt");
                self.save_with_stop_source(&mut receipt, source)?;
                interrupted.push(receipt.id);
            }
            self.conn.execute_batch("RELEASE forced_restart")
                .map_err(|_| "Cannot commit the interrupted attempts")?;
            Ok(interrupted)
        })();
        if result.is_err() {
            let _ = self.conn.execute_batch("ROLLBACK TO forced_restart; RELEASE forced_restart");
        }
        result
    }
}

impl App {
    pub fn reconcile_forced_restart(&self, interrupted: &[String]) -> Result<(), String> {
        use deck2_shared::Phase;
        let active = self.active.lock().unwrap();
        let mut store = self.store.lock().unwrap();
        for id in interrupted {
            let Some(receipt) = store.get(id)? else { continue };
            if active.contains_key(id) || !(receipt.phase.active() || receipt.phase == Phase::Uncertain) {
                continue;
            }
            store.settle_interruption(receipt)?;
        }
        Ok(())
    }
}

pub(crate) struct WorkStatus {
    pub busy: bool,
    pub sessions: Vec<String>,
    pub busy_terminals: usize,
}

pub(crate) fn work_status(app: &App, include_queued: bool) -> Result<WorkStatus, String> {
    let active = app.active.lock().unwrap();
    let store = app.store.lock().unwrap();
    inspect_work(app, &store, &active, include_queued)
}

pub(crate) fn inspect_work(
    app: &App,
    store: &crate::Store,
    active: &HashMap<String, tokio::sync::watch::Sender<bool>>,
    include_queued: bool,
) -> Result<WorkStatus, String> {
    let storage_error = |_| "Cannot inspect work before restart".to_owned();
    let mut statement = store
        .conn
        .prepare(
            "WITH work(session, phase) AS (
            SELECT json_extract(body,'$.session'), json_extract(body,'$.phase') FROM receipts
             WHERE (json_extract(body, '$.phase') IN ('completed', 'cancelled', 'failed')) IS NOT TRUE
            UNION ALL SELECT json_extract(tasks.body,'$.session'), json_extract(a.value,'$.phase')
              FROM tasks, json_each(tasks.body,'$.attempts') a
         )
         SELECT DISTINCT session FROM work
          WHERE phase IN ('accepted','preparing','dispatching','running','cancelling')
             OR (?1 AND phase='queued')
             OR (NOT ?1 AND phase='uncertain')",
        )
        .map_err(storage_error)?;
    let rows = statement
        .query_map([include_queued], |row| row.get::<_, Option<String>>(0))
        .map_err(storage_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage_error)?;
    let sessions = rows
        .iter()
        .flatten()
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    let auxiliary: bool = store.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM changes, json_each(changes.body,'$.reviews') r WHERE json_extract(r.value,'$.phase')='checking')
             OR EXISTS(SELECT 1 FROM cbm_operations WHERE json_extract(body,'$.phase')='accepted')
             OR EXISTS(SELECT 1 FROM management_operations WHERE json_extract(body,'$.phase') IN ('accepted','downloading','validating','published_not_selected'))",
        [], |row| row.get(0),
    ).map_err(storage_error)?;
    let busy = !active.is_empty()
        || !rows.is_empty()
        || auxiliary
        || store.ordinary_preparing()?
        || store.runner_operations()?.iter().any(|o| {
            (!include_queued || o.phase != "uncertain")
                && !crate::runner_management::terminal(&o.phase)
        });
    Ok(WorkStatus {
        busy,
        sessions: sessions.into_iter().collect(),
        busy_terminals: app.terminals.busy_count(),
    })
}

pub(crate) async fn status(State(app): State<App>) -> Response {
    let work = match work_status(&app, true) {
        Ok(work) => work,
        Err(e) => return problem(StatusCode::SERVICE_UNAVAILABLE, "restart_status", e),
    };
    Json(json!({
        "generation": app.restart.generation.to_string(),
        "available": app.restart.launcher.get().is_some(),
        "restarting": app.restart.pending(),
        "busy": work.busy,
        "busySessions": work.sessions.len(),
        "busyTerminals": work.busy_terminals,
    })).into_response()
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    api: u32,
    generation: String,
    #[serde(default)]
    force: bool,
}

/// v2 requires installation-scoped recovery and a parent decision before dispatch.
pub const MANAGED_PROTOCOL: &str = "deck-managed-v2";

pub async fn supports_managed(path: &std::path::Path) -> bool {
    let probe = tokio::process::Command::new(path)
        .arg("managed-protocol")
        .kill_on_drop(true)
        .output();
    tokio::time::timeout(std::time::Duration::from_secs(5), probe)
        .await
        .is_ok_and(|r| {
            r.is_ok_and(|o| {
                o.status.success() && o.stdout == format!("{MANAGED_PROTOCOL}\n").as_bytes()
            })
        })
}

fn restartable_version(output: &[u8]) -> bool {
    let Ok(output) = std::str::from_utf8(output) else {
        return false;
    };
    let Some((command, version)) = output.trim_end().split_once(' ') else {
        return false;
    };
    semver::Version::parse(version).is_ok_and(|version| {
        // deck2 is the predecessor. deck 0.x denotes the original Deck 1.
        command == "deck2" || (command == "deck" && version.major >= 2)
    })
}

#[cfg(test)]
mod tests {
    use super::restartable_version;

    #[test]
    fn restart_only_accepts_the_deck_two_release_line_or_predecessor() {
        assert!(restartable_version(b"deck 2.0.0\n"));
        assert!(restartable_version(b"deck2 0.1.0\n"));
        assert!(!restartable_version(b"deck 0.1.0\n"));
        assert!(!restartable_version(b"deck invalid\n"));
    }
}

pub(crate) async fn restart(State(app): State<App>, Json(body): Json<Request>) -> Response {
    if let Some(r) = crate::web_identity::effect_denied() {
        return r;
    }
    if body.api != API || body.generation != app.restart.generation.to_string() {
        return problem(
            StatusCode::CONFLICT,
            "restart_stale",
            "Deck has changed. Refresh settings.",
        );
    }
    let Some(path) = app.restart.launcher.get() else {
        return problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "restart_unavailable",
            "Restart unavailable for this host.",
        );
    };
    let candidate = match File::open(path) {
        Ok(file) => file,
        Err(e) => {
            return problem(
                StatusCode::CONFLICT,
                "restart_binary",
                format!("Cannot open installed Deck binary: {e}"),
            );
        }
    };
    let executable = match crate::platform::fs::exec_path(&candidate, path) {
        Ok(executable) => executable,
        Err(e) => {
            return problem(
                StatusCode::CONFLICT,
                "restart_binary",
                format!("Cannot verify installed Deck binary: {e}"),
            );
        }
    };
    if app.restart.managed.get().is_some() && !supports_managed(&executable).await {
        return problem(
            StatusCode::CONFLICT,
            "restart_binary",
            "Installed Deck does not support managed restart.",
        );
    }
    let probe = tokio::process::Command::new(executable)
        .arg("--version")
        .kill_on_drop(true)
        .output();
    if !tokio::time::timeout(std::time::Duration::from_secs(5), probe)
        .await
        .is_ok_and(|r| r.is_ok_and(|o| o.status.success() && restartable_version(&o.stdout)))
    {
        return problem(
            StatusCode::CONFLICT,
            "restart_binary",
            "The installed Deck binary could not start.",
        );
    }
    let Ok(_admission) = app.restart.admission.try_write() else {
        return problem(
            StatusCode::CONFLICT,
            "restart_busy",
            "Another Deck operation is in progress. Try again when it finishes.",
        );
    };
    if let Some(r) = crate::web_identity::effect_denied() {
        return r;
    }
    let active = app.active.lock().unwrap();
    let mut store = app.store.lock().unwrap();
    let work = match inspect_work(&app, &store, &active, true) {
        Ok(work) => work,
        Err(e) => return problem(StatusCode::SERVICE_UNAVAILABLE, "restart_status", e),
    };
    if work.busy && !body.force {
        return (StatusCode::CONFLICT, Json(json!({
            "api": API, "code": "restart_busy",
            "message": "Deck has running or queued work. Confirm a forced restart to interrupt active work.",
            "busy": true,
            "busySessions": work.sessions.len(),
            "busyTerminals": work.busy_terminals,
        }))).into_response();
    }
    if let Some(response) = terminal_restart_warning(&work, body.force) {
        return response;
    }
    if app.shutdown_requested.load(Ordering::SeqCst) {
        return problem(
            StatusCode::CONFLICT,
            "shutting_down",
            "Deck is already shutting down.",
        );
    }
    let plan = if work.busy {
        let interrupted = match store.interrupt_for_restart() {
            Ok(interrupted) => interrupted,
            Err(e) => return problem(StatusCode::SERVICE_UNAVAILABLE, "restart_status", e),
        };
        RestartPlan::Forced { candidate, interrupted }
    } else {
        RestartPlan::Installed(candidate)
    };
    app.restart.request(&app, plan);
    (StatusCode::ACCEPTED, Json(json!({"restarting":true}))).into_response()
}

/// Update activation also uses this check after verifying that other work is idle.
pub(crate) fn terminal_restart_warning(work: &WorkStatus, force: bool) -> Option<Response> {
    (!force && work.busy_terminals > 0).then(|| {
        (StatusCode::CONFLICT, Json(json!({
            "api": API, "code": "terminals_busy",
            "message": "Terminals have work in progress. Confirm a forced restart to end that work.",
            "busyTerminals": work.busy_terminals,
        }))).into_response()
    })
}
