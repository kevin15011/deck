use super::{cleanup, preview};
use crate::{
    remote_access::http::no_store,
    server::{App, problem},
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Query, State, rejection::JsonRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

const PATH_PAGE_SIZE: usize = 100;

struct PreviewPaths {
    revision: String,
    deletions: Vec<PathBuf>,
    retained: Vec<preview::Retained>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum PathKind {
    Deletions,
    Retained,
}

#[derive(serde::Deserialize)]
struct PathPage {
    revision: String,
    kind: PathKind,
    page: usize,
}

#[derive(Default)]
pub(crate) struct Runtime {
    admission: Arc<tokio::sync::Mutex<()>>,
    running: Mutex<Option<String>>,
    preview_paths: Mutex<Option<PreviewPaths>>,
    #[cfg(test)]
    pub(super) environment: Mutex<Option<preview::Environment>>,
}

struct Permit(App);
impl Drop for Permit {
    fn drop(&mut self) {
        *self.0.migration.running.lock().unwrap() = None;
    }
}

pub(crate) fn control_path(path: &str) -> bool {
    path.starts_with("/api/migration")
}

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/api/migration/preview", get(preview))
        .route("/api/migration/details", get(details))
        .route("/api/migration/status", get(status))
        .route("/api/migration/run", post(run))
        .layer(DefaultBodyLimit::max(64 * 1024))
}

fn reply(status: StatusCode, value: impl serde::Serialize) -> Response {
    no_store((status, Json(value)).into_response())
}

fn error(status: StatusCode, code: &'static str, message: &'static str) -> Response {
    no_store(problem(status, code, message))
}

fn unavailable() -> Response {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "migration-unavailable",
        "Deck 2 cannot inspect or update migration state",
    )
}

fn environment(app: &App, store: &crate::Store) -> Result<preview::Environment, String> {
    let binary = store
        .configuration_for(&app.project)
        .ok()
        .and_then(|configuration| configuration.runner)
        .map(|runner| std::path::PathBuf::from(runner.path))
        .unwrap_or_else(|| app.binary.clone());
    #[cfg(test)]
    if let Some(environment) = app.migration.environment.lock().unwrap().clone() {
        return Ok(environment);
    }
    preview::Environment::discover(store.state_directory()?, app.artifact_root()?, &binary)
}

async fn preview(State(app): State<App>) -> Response {
    let result = tokio::task::spawn_blocking(move || {
        let (env, protected) = {
            let store = app.store.lock().unwrap();
            (
                environment(&app, &store)?,
                preview::protected_from_store(&store)?,
            )
        };
        let preview = preview::scan(&env, protected)?;
        let summary = preview_summary(&preview);
        *app.migration.preview_paths.lock().unwrap() = Some(PreviewPaths {
            revision: preview.revision,
            deletions: preview
                .deletions
                .into_iter()
                .map(|item| item.path)
                .collect(),
            retained: preview.retained,
        });
        Ok::<_, String>(summary)
    })
    .await;
    match result {
        Ok(Ok(summary)) => reply(StatusCode::OK, summary),
        _ => unavailable(),
    }
}

pub(super) fn preview_summary(preview: &preview::Preview) -> serde_json::Value {
    json!({
        "revision": preview.revision,
        "detected": preview.detected,
        "summary": preview.summary,
        "runnerEdits": preview.runner_edits,
        "frontendDesignSkillsToRemove": preview.design_removals.iter().map(|item| &item.path).collect::<Vec<_>>(),
        "deletionCount": preview.deletions.len(),
        "retainedCount": preview.retained.len(),
        "reclaimableBytes": preview.reclaimable_bytes,
        "warnings": preview.warnings,
        "blockers": preview.blockers,
        "unreadableSessions": preview.unreadable_sessions,
    })
}

async fn details(State(app): State<App>, Query(query): Query<PathPage>) -> Response {
    let snapshot = app.migration.preview_paths.lock().unwrap();
    let Some(snapshot) = snapshot
        .as_ref()
        .filter(|paths| paths.revision == query.revision)
    else {
        return conflict("migration-stale");
    };
    let offset = query.page.saturating_mul(PATH_PAGE_SIZE);
    let paths = match query.kind {
        PathKind::Deletions => snapshot
            .deletions
            .iter()
            .skip(offset)
            .take(PATH_PAGE_SIZE)
            .map(|path| json!({"path": path}))
            .collect(),
        PathKind::Retained => snapshot
            .retained
            .iter()
            .skip(offset)
            .take(PATH_PAGE_SIZE)
            .map(|item| json!(item))
            .collect::<Vec<_>>(),
    };
    reply(StatusCode::OK, json!({"paths": paths}))
}

fn snapshot(app: &App) -> Result<Option<cleanup::Status>, String> {
    cleanup::status(&app.store.lock().unwrap())
}

async fn status(State(app): State<App>) -> Response {
    match snapshot(&app) {
        Ok(job) => reply(StatusCode::OK, json!({"job": job})),
        Err(_) => unavailable(),
    }
}

async fn run(
    State(app): State<App>,
    request: Result<Json<cleanup::Request>, JsonRejection>,
) -> Response {
    let Ok(Json(request)) = request else {
        return error(
            StatusCode::BAD_REQUEST,
            "migration-invalid",
            "Invalid or oversized migration request",
        );
    };
    if !request.confirm_delete && !request.abandon_cleanup {
        return conflict("migration-confirmation-required");
    }
    if !crate::web_identity::hex(&request.expected_revision)
        || request
            .skip_runner_edit_ids
            .iter()
            .any(|id| !crate::web_identity::hex(id))
    {
        return conflict("migration-stale");
    }
    let admission = app.migration.admission.clone().lock_owned().await;
    let permit = {
        let mut running = app.migration.running.lock().unwrap();
        if let Some(revision) = running.as_deref() {
            if request.abandon_cleanup {
                return conflict("migration-running");
            }
            if revision != request.expected_revision {
                return conflict("migration-stale");
            }
            return match snapshot(&app) {
                Ok(Some(job)) if job.revision == request.expected_revision => {
                    reply(StatusCode::ACCEPTED, json!({"job": job}))
                }
                _ => unavailable(),
            };
        }
        *running = Some(request.expected_revision.clone());
        Permit(app.clone())
    };
    let (sender, receiver) = tokio::sync::oneshot::channel();
    tokio::task::spawn_blocking(move || {
        let store = app.store.lock().unwrap().migration_connection();
        let mut store = match store {
            Ok(store) => store,
            Err(error) => {
                drop(permit);
                drop(admission);
                let _ = sender.send(Err(cleanup::AdmissionError::Storage(error)));
                return;
            }
        };
        let discovered = environment(&app, &store);
        match cleanup::admit(&mut store, request, || discovered) {
            Ok((job, Some(work))) => {
                drop(admission);
                let _ = sender.send(Ok(job));
                if let Err(error) = cleanup::execute(&mut store, work) {
                    eprintln!("Migration worker: {error}");
                }
                app.workspace_updates.notify();
                drop(permit);
            }
            Ok((job, None)) => {
                drop(permit);
                drop(admission);
                let _ = sender.send(Ok(job));
                app.workspace_updates.notify();
            }
            Err(error) => {
                drop(permit);
                drop(admission);
                let _ = sender.send(Err(error));
            }
        }
    });
    match receiver.await {
        Ok(Ok(job)) => reply(StatusCode::ACCEPTED, json!({"job": job})),
        Ok(Err(cleanup::AdmissionError::Conflict(code))) => conflict(code),
        Ok(Err(cleanup::AdmissionError::Storage(reason))) => {
            eprintln!("Migration admission: {reason}");
            unavailable()
        }
        Err(_) => unavailable(),
    }
}

fn conflict(code: &'static str) -> Response {
    let message = match code {
        "migration-confirmation-required" => "Confirm deletion before running migration",
        "migration-skip-unreadable-required" => {
            "Confirm that unreadable Deck 1 sessions will be skipped and their listed files deleted"
        }
        "migration-blocked" => "Resolve the blockers in the Deck 1 preview before migrating",
        "migration-running" => "Cleanup is still running. Wait for it to finish or pause.",
        "migration-unknown-runner-edit" => {
            "A selected runner edit is absent from the current preview"
        }
        _ => "The migration preview changed. Refresh and review the current plan.",
    };
    error(StatusCode::CONFLICT, code, message)
}

pub(crate) fn resume(app: &App) {
    let Ok(Some(last)) = snapshot(app) else {
        return;
    };
    if !matches!(last.stage.as_str(), "importing" | "patching" | "cleanup") {
        return;
    }
    let permit = {
        let mut running = app.migration.running.lock().unwrap();
        if running.is_some() {
            return;
        }
        *running = Some(last.revision);
        Permit(app.clone())
    };
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let store = app.store.lock().unwrap().migration_connection();
        if let Ok(mut store) = store
            && let Err(error) = cleanup::execute(&mut store, cleanup::Work::Resume)
        {
            eprintln!("Migration recovery: {error}");
        }
        app.workspace_updates.notify();
    });
}
