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
    os::fd::AsRawFd,
    path::PathBuf,
    sync::{Mutex, OnceLock, atomic::Ordering},
};

pub enum RestartPlan {
    Installed(File),
    Update(crate::updater::UpdatePlan),
}

#[derive(Default)]
pub struct Restart {
    launcher: OnceLock<PathBuf>,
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
    pub fn pending(&self) -> bool {
        self.candidate.lock().unwrap().is_some()
    }
    pub(crate) fn generation(&self) -> uuid::Uuid {
        self.generation
    }

    pub(crate) fn request(&self, app: &App, plan: RestartPlan) {
        app.shutdown_requested.store(true, Ordering::SeqCst);
        *self.candidate.lock().unwrap() = Some(plan);
        app.stop_request.notify_one();
    }

    pub fn take(&self) -> Option<RestartPlan> {
        self.candidate.lock().unwrap().take()
    }
}

pub(crate) struct WorkStatus {
    pub busy: bool,
    pub sessions: Vec<String>,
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
             OR (?1 AND phase='queued')",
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
        || app.dictation.get().is_some_and(|s| s.downloading())
        || store.ordinary_preparing()?
        || store
            .runner_operations()?
            .iter()
            .any(|o| o.phase != "uncertain" && !crate::runner_management::terminal(&o.phase));
    Ok(WorkStatus {
        busy,
        sessions: sessions.into_iter().collect(),
    })
}

pub(crate) async fn status(State(app): State<App>) -> Response {
    let busy = match work_status(&app, true) {
        Ok(work) => work.busy,
        Err(e) => return problem(StatusCode::SERVICE_UNAVAILABLE, "restart_status", e),
    };
    Json(json!({"generation":app.restart.generation.to_string(),"available":app.restart.launcher.get().is_some(),"busy":busy})).into_response()
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    api: u32,
    generation: String,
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
    // Pin the tested inode even if another update replaces its pathname before exec.
    let probe = tokio::process::Command::new(format!("/proc/self/fd/{}", candidate.as_raw_fd()))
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
    let store = app.store.lock().unwrap();
    match inspect_work(&app, &store, &active, true) {
        Ok(work) if !work.busy => (),
        Ok(_) => {
            return problem(
                StatusCode::CONFLICT,
                "restart_busy",
                "Deck is working. Restart after all running and queued work finishes.",
            );
        }
        Err(e) => return problem(StatusCode::SERVICE_UNAVAILABLE, "restart_status", e),
    }
    if app.shutdown_requested.load(Ordering::SeqCst) {
        return problem(
            StatusCode::CONFLICT,
            "shutting_down",
            "Deck is already shutting down.",
        );
    }
    app.restart.request(&app, RestartPlan::Installed(candidate));
    (StatusCode::ACCEPTED, Json(json!({"restarting":true}))).into_response()
}
