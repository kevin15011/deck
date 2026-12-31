use super::{App, problem};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use deck2_shared::{API, ScopedSubmit};
use serde_json::json;
use std::{path::PathBuf, sync::atomic::Ordering};
use tokio::sync::watch;

// Each input byte can expand to a six-byte JSON escape. Allow room for command metadata.
const MESSAGE_BODY_BYTES: usize = 6 * crate::MAX_USER_MESSAGE_BYTES + 8192;

async fn changes(State(app): State<App>) -> Response {
    let s = app.store.lock().unwrap();
    match s.changes() {
        Ok(list) => {
            let mut projected = vec![];
            for mut c in list {
                let binding = c
                    .roots
                    .last()
                    .and_then(|id| s.get(id).ok().flatten())
                    .and_then(|r| r.configuration)
                    .and_then(|c| c.runner);
                let path = binding
                    .map(|b| PathBuf::from(b.path))
                    .unwrap_or_else(|| app.binary.clone());
                let native = std::fs::read(path)
                    .map(|b| crate::tasks::digest(&b))
                    .unwrap_or_default();
                let gaps = s.completion_gaps(&c, &native);
                if c.completion == "completed" && !gaps.is_empty() {
                    if let Some(r) = crate::web_identity::effect_denied() { return r; }
                    c.completion = "incomplete".into();
                    if let Err(e) = s.save_change(&c) {
                        return problem(StatusCode::SERVICE_UNAVAILABLE, "storage", e);
                    }
                }
                let mut value = serde_json::to_value(&c).unwrap();
                value["gaps"] = json!(gaps);
                projected.push(value);
            }
            Json(json!({"api":API,"changes":projected})).into_response()
        }
        Err(e) => problem(StatusCode::SERVICE_UNAVAILABLE, "storage", e),
    }
}
async fn create_change(
    State(app): State<App>,
    Json(command): Json<crate::lifecycle::CreateChange>,
) -> Response {
    if let Some(r) = crate::web_identity::effect_denied() { return r; }

    if !app.persistence_available() {
        return problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage",
            "Persistence unavailable",
        );
    }
    let active = app.active.lock().unwrap();
    if !active.is_empty() {
        return problem(
            StatusCode::CONFLICT,
            "ownership",
            "Settle project execution before recording scoped intent",
        );
    }
    match app.store.lock().unwrap().create_change(&command) {
        Ok(c) => Json(c).into_response(),
        Err(e) => problem(StatusCode::CONFLICT, "change_rejected", e),
    }
}
async fn upload_image(
    State(app): State<App>,
    Path((session, upload)): Path<(String, String)>,
    bytes: axum::body::Bytes,
) -> Response {
    if !app.persistence_available() {
        return problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage",
            "Persistence unavailable",
        );
    }
    let decoded = crate::images::decode_image(move || crate::images::browser_image(bytes)).await;
    let (metadata, bytes) = match decoded {
        Ok(decoded) => decoded,
        Err(error) => {
            let message = if error == crate::images::PNG_TOO_LARGE {
                crate::images::PNG_TOO_LARGE
            } else {
                "Malformed, unsupported or oversized image (PNG/JPEG/WebP/TIFF, 5 MiB, 16384px/40MP maximum)"
            };
            return problem(StatusCode::UNPROCESSABLE_ENTITY, "image_rejected", message);
        }
    };
    if let Some(r) = crate::web_identity::effect_denied() { return r; }
    let store = app.store.lock().unwrap();
    match store.upload_image(&session, &upload, metadata, &bytes) {
        Ok(a) => Json(a).into_response(),
        Err(e) => problem(StatusCode::CONFLICT, "image_rejected", e),
    }
}
async fn cancel_upload(
    State(app): State<App>,
    Path((session, upload)): Path<(String, String)>,
) -> Response {
    if let Some(r) = crate::web_identity::effect_denied() { return r; }

    match app.store.lock().unwrap().cancel_upload(&session, &upload) {
        Ok(()) => Json(json!({"removed":true})).into_response(),
        Err(e) => problem(StatusCode::CONFLICT, "upload_retained", e),
    }
}
async fn upload_status(
    State(app): State<App>,
    Path((session, upload)): Path<(String, String)>,
) -> Response {
    match app.store.lock().unwrap().uploaded_image(&session, &upload) {
        Ok(a) => Json(a).into_response(),
        Err(e) => problem(StatusCode::NOT_FOUND, "upload_unavailable", e),
    }
}
async fn read_image(
    State(app): State<App>,
    Path((session, id)): Path<(String, String)>,
) -> Response {
    match app.store.lock().unwrap().image(&session, &id) {
        Ok((a, bytes)) => (
            [
                (header::CONTENT_TYPE, a.mime),
                (header::CONTENT_DISPOSITION, "inline".into()),
            ],
            bytes,
        )
            .into_response(),
        Err(e) => problem(StatusCode::NOT_FOUND, "image_unavailable", e),
    }
}
async fn remove_image(
    State(app): State<App>,
    Path((session, id)): Path<(String, String)>,
) -> Response {
    if let Some(r) = crate::web_identity::effect_denied() { return r; }

    match app.store.lock().unwrap().remove_image(&session, &id) {
        Ok(()) => Json(json!({"removed":true})).into_response(),
        Err(e) => problem(StatusCode::CONFLICT, "image_retained", e),
    }
}
async fn browser_submit(
 State(app):State<App>,
 axum::extract::Query(target):axum::extract::Query<crate::session_decisions::ReplyTarget>,
 headers:axum::http::HeaderMap,
 peer:Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
 Json(command):Json<crate::web_push::BrowserCommand>,
)->Response {
 match command {
  crate::web_push::BrowserCommand::Submit(command)=>submit(State(app),axum::extract::Query(target),Json(command)).await,
  crate::web_push::BrowserCommand::Notification(body)=>crate::web_push::notification_command(&app,&headers,peer.map(|p|p.0.0),body),
 }
}
impl App {
    pub(crate) fn runner_unavailable(&self, store: &crate::Store, session: &str) -> Option<String> {
        let selected = store.session_by_id(session).ok().and_then(|s|s.contract)
            .and_then(|c|c.members.get("lead").cloned());
        match selected.as_ref().map(|a| a.runner_id.as_str()) {
            Some("opencode") => crate::connected_opencode::source::executable().err(),
            Some(crate::agy::RUNNER) => crate::agy::executable().err(),
            Some(crate::claude::RUNNER) => crate::claude::executable().and_then(|_| crate::claude::node_runtime()).err(),
            _ => self.runner_available_for(store, &self.project),
        }
    }

    pub(crate) fn check_session_context(
        store: &crate::Store,
        history: &crate::history::Reader,
        session: &str,
    ) -> Result<(), String> {
        let session = store.session_by_id(session)?;
        store.execution_project(&session.id)?;
        history.check_context(&session)
    }

    // Register under the admission lock. Poll the worker only after releasing it.
    pub(crate) fn register_worker(
        &self,
        active: &mut std::collections::HashMap<String, watch::Sender<bool>>,
        id: String,
    ) -> impl Future<Output = ()> + use<> {
        let (sender, receiver) = watch::channel(false);
        active.insert(id.clone(), sender);
        crate::native::run(self.clone(), id, self.binary.clone(), receiver)
    }
}

pub(super) async fn submit(
 State(app):State<App>,
 axum::extract::Query(target):axum::extract::Query<crate::session_decisions::ReplyTarget>,
 Json(mut command):Json<ScopedSubmit>,
)->Response {
    let received = std::time::Instant::now();
    if let Some(r) = crate::web_identity::effect_denied() { return r; }

    if app.broken.load(Ordering::SeqCst) {
        return problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage",
            "Receipt persistence failed; dispatch blocked",
        );
    }
    // Active registration and durable acceptance are serialized to prevent a
    // concurrent retry from launching a second native process.
    let mut trace = crate::latency::Trace::new("submit");
    let owner=trace.transient(&app.store).session_project(&command.session);
    let app=match owner {Ok(p)=>App{inner:app.inner.clone(),project:p.root},Err(e)=>return problem(StatusCode::CONFLICT,"session",e)};
    let mut active = trace.lock(&app.active, crate::latency::Lock::Active);
    let history = trace.lock(&app.history, crate::latency::Lock::History);
    let mut store = trace.lock(&app.store, crate::latency::Lock::Store);
    trace.acquired();
    let existing = match store.get(&command.id) {
        Ok(r) => r.is_some(),
        Err(e) => return problem(StatusCode::SERVICE_UNAVAILABLE, "storage", e),
    };
    if !existing && app.shutdown_requested.load(Ordering::SeqCst) {return problem(StatusCode::CONFLICT,"shutting_down","Host is shutting down; new input was not accepted");}
    let capacity = app.live_roots(&active, &store).and_then(|live| {
        if live.exclusive.is_some() || live.fenced_sessions.contains_key(&command.session) { return Ok(false); }
        let cap = store.lead_limit()?;
        store.root_available(&command.mode, &command.session, &live.workers, cap)
    });
    // A normal canonical send is a durable next turn, never live steering.
    // Decide under the same admission lock as worker reservations and retries.
    // Do not let an idle-looking session jump ahead of its older queued input.
    if !existing && command.mode == deck2_shared::Mode::SessionV1 && !command.queue {
        command.queue = match app.session_must_queue(&store, &command.session, matches!(capacity, Ok(true))) {
            Ok(queue) => queue,
            Err(e) => return problem(StatusCode::SERVICE_UNAVAILABLE, "storage", e),
        };
    }
    if !existing && !command.queue && !matches!(capacity, Ok(true)) {
        return (StatusCode::CONFLICT, Json(json!({"api":API,"code":"command_not_accepted","id":command.id,"session":command.session,"message":"Project process ownership is still active; queue the next input"}))).into_response();
    }
    if !existing && command.mode == deck2_shared::Mode::Team && app.team.lock().unwrap().as_ref().is_none_or(|r|!r.matches_project(&app.project)) {
        return (StatusCode::CONFLICT,Json(json!({"api":API,"code":"command_not_accepted","id":command.id,"session":command.session,"message":app.team_unavailable.lock().unwrap().clone()}))).into_response();
    }
    if !existing && !command.queue {
        if let Some(reason) = app.runner_unavailable(&store, &command.session) {
            return problem(StatusCode::SERVICE_UNAVAILABLE, "native_unavailable", reason);
        }
    }
    if !existing
        && command.mode == deck2_shared::Mode::Team
        && store
            .configuration_for(&app.project)
            .is_ok_and(|c| c.qualification() != app.qualification())
    {
        return problem(
            StatusCode::CONFLICT,
            "preparation_changed",
            "Prepared assignment does not match selected configuration; no fallback",
        );
    }
    if !existing && let Err(e) = app.retain_auth_scope() {
        return (StatusCode::CONFLICT,Json(json!({"api":API,"code":"command_not_accepted","id":command.id,"session":command.session,"message":e}))).into_response();
    }
    if !existing && let Err(e) = App::check_session_context(&store, &history, &command.session) {
        app.release_auth_if_settled(&active, &store);
        return (StatusCode::CONFLICT,Json(json!({"api":API,"code":"command_not_accepted","id":command.id,"session":command.session,"message":e}))).into_response();
    }
    let mut receipt = match crate::session_decisions::admit(&mut store, &command, &target) {
        Ok(r) => r,
        Err(e) => {
            app.release_auth_if_settled(&active, &store);
            if e.storage {
                app.mark_broken();
                return problem(StatusCode::SERVICE_UNAVAILABLE, "storage", e.message);
            }
            if !existing {
                return (StatusCode::CONFLICT,Json(json!({"api":API,"code":"command_not_accepted","id":command.id,"session":command.session,"message":e.message}))).into_response();
            }
            return problem(StatusCode::CONFLICT, "command_rejected", e.message);
        }
    };
    if existing {
        match store.lead_image_projection(Some(&receipt.id)) {
            Ok(mut shares) => receipt.lead_images = shares.remove(&receipt.id).unwrap_or_default(),
            Err(e) => return problem(StatusCode::SERVICE_UNAVAILABLE, "storage", e),
        }
    }
    let commit_ms = received.elapsed().as_secs_f64() * 1000.0;
    if !existing {
        crate::latency::remember_submit(&command.id, trace.waits().clone());
    }
    let worker = (!existing && !command.queue)
        .then(|| app.register_worker(&mut active, command.id));
    let waits = trace.release();
    drop(store);
    drop(history);
    drop(active);
    if let Some(worker) = worker { tokio::spawn(worker); }
    // Let the browser receive the committed receipt independently of the
    // scheduler and optional automatic index maintenance.
    let needs_pump = !existing || receipt.phase == deck2_shared::Phase::Queued;
    let mut value = json!(&receipt);
    if receipt.decisions.iter().any(crate::execution_view::agy_approval) {
        crate::execution_view::project_receipt(&receipt, &mut value);
    }
    if receipt.lead_images.is_empty() {
        value["leadImages"] = json!([]);
    }
    let mut response = Json(value).into_response();
    let response_ms = received.elapsed().as_secs_f64() * 1000.0;
    let timing = if existing {
        format!("deck_receipt;dur={response_ms:.2}")
    } else {
        format!(
            "deck_commit;dur={commit_ms:.2}, deck_receipt;dur={response_ms:.2}, \
             deck_lock_active;dur={:.2}, deck_lock_history;dur={:.2}, deck_lock_store;dur={:.2}, \
             deck_lock_pre;dur={:.2}, deck_lock_blocker;dur={:.2};desc=\"{}\"",
            waits.active_us as f64 / 1000.0,
            waits.history_us as f64 / 1000.0,
            waits.store_us as f64 / 1000.0,
            waits.pre_us as f64 / 1000.0,
            waits.blocker_us as f64 / 1000.0,
            if waits.blocker.is_empty() { "none" } else { waits.blocker },
        )
    };
    response.headers_mut().insert("server-timing", timing.parse().unwrap());
    if needs_pump {
        tokio::task::spawn_blocking(move || {
            app.pump_queue();
            if !existing {
                crate::cbm_automatic::used(&app);
            }
        });
    }
    response
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RecallInput {
    api: u32,
    session: String,
    attempt: String,
}
async fn recall_input(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(body): Json<RecallInput>,
) -> Response {
    if let Some(r) = crate::web_identity::effect_denied() { return r; }

    if body.api != API || app.broken.load(Ordering::SeqCst) {
        return problem(
            StatusCode::CONFLICT,
            "recall_unconfirmed",
            "Incompatible API or unavailable store",
        );
    }
    let result = app
        .store
        .lock()
        .unwrap()
        .recall_input(&body.session, &id, &body.attempt);
    match result {
        Ok(r) => {
            if let Some(sender) = app.active.lock().unwrap().get(&id) {
                let _ = sender.send(true);
            }
            app.release_settled_auth_scope();
            Json(json!({"id":r.id,"session":r.session,"attempt":r.attempt,"state":"cancelled"}))
                .into_response()
        }
        Err(e) => problem(StatusCode::CONFLICT, "recall_unconfirmed", e),
    }
}
pub(super) async fn cancel(State(app): State<App>, Path(id): Path<String>) -> Response {
    if let Some(r) = crate::web_identity::effect_denied() { return r; }

    let receipt = {
        let mut store = app.store.lock().unwrap();
        match store.get(&id) {
            Ok(None) => {
                return problem(
                    StatusCode::CONFLICT,
                    "unknown_command",
                    "Unknown command identity",
                );
            }
            Err(e) => {
                app.storage_failed();
                return problem(StatusCode::SERVICE_UNAVAILABLE, "storage", e);
            }
            Ok(Some(r)) if r.steered_to.is_some() => {
                return problem(StatusCode::CONFLICT, "queue_moved", "This queued message already belongs to live delivery");
            }
            Ok(Some(_)) => {}
        }
        match store.request_cancel(&id) {
            Ok(r) => r,
            Err(e) => {
                app.storage_failed();
                return problem(StatusCode::SERVICE_UNAVAILABLE, "storage", e);
            }
        }
    };
    if app.signal_cancelled_roots().is_err() {app.storage_failed();return problem(StatusCode::SERVICE_UNAVAILABLE,"storage","Cancellation ownership unavailable");}
    if receipt.phase.active() {
        if let Some(sender) = app.active.lock().unwrap().get(&id) {
            let _ = sender.send(true);
        } else {
            return problem(
                StatusCode::CONFLICT,
                "unknown_owner",
                "Process ownership is unavailable; inspect state before recovery",
            );
        }
    }
    app.release_settled_auth_scope();
    Json(json!({"id":id,"cancellation_requested":receipt.phase.active()})).into_response()
}

async fn resolve(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(value): Json<serde_json::Value>,
) -> Response {
    if let Some(r) = crate::web_identity::effect_denied() { return r; }

    if app.broken.load(Ordering::SeqCst) {
        return problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage",
            "Persistence unavailable; release blocked",
        );
    }
    let mut store = app.store.lock().unwrap();
    match store.resolve_submission(&id, &value) {
        Ok(d) => {
            let project = crate::execution_view::agy_approval(&d)
                .then(|| store.get(&d.command).ok().flatten())
                .flatten()
                .and_then(|receipt| receipt.configuration)
                .map(|snapshot| snapshot.project);
            Json(crate::execution_view::approval_response(&d, project.as_ref())).into_response()
        }
        Err(crate::decisions::ResolveError::InvalidAnswers) => (
            StatusCode::CONFLICT,
            Json(json!({"api":API,"code":"answers_not_accepted","decision_id":id,
                "command_id":value["command_id"],"expected_revision":value["expected_revision"],
                "message":"Answer each question with one nonempty answer of at most 4096 UTF-8 bytes"})),
        ).into_response(),
        Err(crate::decisions::ResolveError::TerminalRejection) => match store.reconcile_permission(&id, &value) {
            Ok(proof) => (StatusCode::CONFLICT, Json(proof)).into_response(),
            Err(e) => problem(StatusCode::CONFLICT, "decision_rejected", e),
        },
        Err(crate::decisions::ResolveError::Other(e)) => problem(StatusCode::CONFLICT, "decision_rejected", e),
        Err(crate::decisions::ResolveError::InvalidScope) => problem(StatusCode::CONFLICT, "decision_rejected", "Stale or unsupported scope selection"),
    }
}
async fn reconcile_permission(
    State(app): State<App>, Path(id): Path<String>, Json(value): Json<serde_json::Value>,
) -> Response {
    if let Some(r) = crate::web_identity::effect_denied() { return r; }
    if app.broken.load(Ordering::SeqCst) {
        return problem(StatusCode::SERVICE_UNAVAILABLE, "storage", "Persistence unavailable");
    }
    match app.store.lock().unwrap().reconcile_permission(&id, &value) {
        Ok(proof) => (StatusCode::CONFLICT, Json(proof)).into_response(),
        Err(e) => problem(StatusCode::CONFLICT, "decision_rejected", e),
    }
}

async fn content(State(app): State<App>, Path(id): Path<String>) -> Response {
    match app.store.lock().unwrap().definition(&id) {
        Ok(d) => Json(d).into_response(),
        Err(e) => problem(StatusCode::NOT_FOUND, "content_unavailable", e),
    }
}

async fn root_snapshots(State(app): State<App>, Path(id): Path<String>) -> Response {
    match app.store.lock().unwrap().root_snapshots(&id) {
        Ok(s) => Json(json!({"snapshots":s})).into_response(),
        Err(e) => problem(StatusCode::SERVICE_UNAVAILABLE, "snapshots_unavailable", e),
    }
}
async fn snapshot(State(app): State<App>, Path(id): Path<String>) -> Response {
    match app.store.lock().unwrap().read_snapshot(&id, None) {
        Ok(s) => Json(s).into_response(),
        Err(e) => problem(StatusCode::NOT_FOUND, "snapshot_unavailable", e),
    }
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .merge(crate::ordinary::routes())
        .route("/api/changes", get(changes).post(create_change))
        .route("/api/snapshots/{id}", get(snapshot))
        .route("/api/commands/{id}/snapshots", get(root_snapshots))
        .route("/api/content/{id}", get(content))
        .route(
            "/api/sessions/{session}/uploads/{upload}",
            get(upload_status)
                .delete(cancel_upload)
                .post(upload_image)
                .layer(DefaultBodyLimit::max(crate::images::MAX_IMAGE)),
        )
        .route(
            "/api/sessions/{session}/images/{image}",
            get(read_image).delete(remove_image),
        )
        .route(
            "/api/commands",
            post(browser_submit).layer(DefaultBodyLimit::max(MESSAGE_BODY_BYTES)),
        )
        .route("/api/decisions/{id}/responses", post(resolve))
        .route(
            "/api/decisions/{id}/responses/reconcile",
            post(reconcile_permission),
        )
        .route("/api/commands/{id}/cancel", post(cancel))
        .route(
            "/api/commands/{id}/steering",
            post(crate::steering::submit).layer(DefaultBodyLimit::max(MESSAGE_BODY_BYTES)),
        )
        .route(
            "/api/commands/{id}/steering/queued",
            post(crate::steering::submit_queued),
        )
        .route(
            "/api/commands/{root}/steering/{id}/resend",
            post(crate::steering::resend_queued),
        )
        .route("/api/commands/{id}/recall", post(recall_input))
}
