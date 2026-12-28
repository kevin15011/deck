use super::{App, problem};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use deck2_shared::{API, SessionCommand};
use serde_json::json;
use std::{collections::HashMap, sync::atomic::Ordering};
use tokio::sync::watch;

/// Name the condition that blocks a change, so each one can say how to continue.
fn change_blocked(app: &App, api: u32) -> Option<&'static str> {
    if api != API {
        Some("This page is from another Deck version. Reload it and try again.")
    } else if app.broken.load(Ordering::SeqCst) {
        Some("Deck could not save its state, so changes are blocked. Restart Deck and try again.")
    } else {
        None
    }
}

pub(super) async fn create_session(State(app): State<App>, Json(c): Json<SessionCommand>) -> Response {
    create_session_command(app,c,None).await
}
pub(crate) async fn create_session_command(app: App, mut c: SessionCommand, transition: Option<(String,String)>) -> Response {
    if crate::web_identity::authorize().is_err() { return problem(StatusCode::FORBIDDEN,"device-required","Device access ended"); }
    if let Some((source, expected)) = &transition {
        let checked=(|| {
            let store=app.store.lock().map_err(|_| "State lock failed")?;
            if &store.transition_source(source)? != expected { return Err("Historical source changed; refresh before transition".to_string()); }
            let old=store.session_by_id(source)?;
            if c.project_id.as_ref().is_some_and(|id|id!=&old.project.id) { return Err("Transition project must match its historical source".into()); }
            c.project_id=Some(old.project.id);
            if c.members.is_none() || c.approvals.as_deref().is_some_and(|a|a!="relay") { return Err("Transition requires explicit canonical assignments with Ask first permissions".into()); }
            Ok(())
        })();
        if let Err(e)=checked { return problem(StatusCode::CONFLICT,"session_transition",e); }
    }
    let project_id = c.project_id.get_or_insert_with(|| crate::projects::id(&app.project));
    let root = app.store.lock().unwrap().project_by_id(project_id);
    let app=match root {Ok(p)=>{if let Err(e)=crate::projects::validate(&p){return problem(StatusCode::CONFLICT,"project",e);}App {inner:app.inner.clone(),project:p.root}},Err(e)=>return problem(StatusCode::CONFLICT,"project",e)};
    crate::cbm_automatic::used(&app);
    let selected_runners=c.members.as_ref().map(|m|m.values().map(|a|a.runner_id.clone()).collect::<Vec<_>>()).unwrap_or_default();
    let runners=selected_runners.iter().map(String::as_str).collect::<Vec<_>>();
    let selection = if c.members.is_some() {
        match crate::session_contract::selection_snapshot(&app,&app.store.lock().unwrap(),&runners) {Ok(v)=>Some(v),Err(e)=>return problem(StatusCode::CONFLICT,"session_rejected",e)}
    } else {None};
    if let Some(members) = &c.members {
        match crate::session_contract::creation_members(&app, members).await {
            Ok(members) => c.members = Some(members),
            Err(e) => return problem(StatusCode::CONFLICT, "session_rejected", e),
        }
    }

    if let Some(r) = crate::web_identity::effect_denied() { return r; }
    let result=(|| {
        let active=app.active.lock().unwrap();
        let mut store=app.store.lock().unwrap();
        if let Some((source,_))=&transition {
            for key in active.keys() {
                if let Some(attempt)=key.strip_prefix("child:") {
                    if store.tasks()?.iter().any(|t| t.session==*source && t.attempts.iter().any(|a|a.id==attempt)) { return Err("Historical native ownership is still settling".into()); }
                } else if key==&format!("session-restart:{source}") || store.get(key)?.is_some_and(|r|r.session==*source) { return Err("Historical native ownership is still settling".into()); }
            }
        }
        if let Some(before)=selection
            && crate::session_contract::selection_snapshot(&app,&store,&runners)? != before {
            return Err("Session configuration or executable changed during discovery".into());
        }
        crate::projects::validate(&store.project_by_id(c.project_id.as_ref().unwrap())?)?;
        crate::web_identity::admit().map_err(str::to_owned)?;
        if let Some((source,expected))=&transition { store.create_transition(&c,source,expected) } else { store.create_session(&c) }
    })();
    match result {
        Ok(s) => Json(s).into_response(),
        Err(e) => problem(StatusCode::CONFLICT, "session_rejected", e),
    }
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RegisterProject {
    api: u32,
    root: String,
    #[serde(default)]
    trusted: bool,
    reconnection: Option<crate::projects::Decision>,
}
async fn register_project(State(app): State<App>, Json(c): Json<RegisterProject>) -> Response {
    if let Some(r) = crate::web_identity::effect_denied() {
        return r;
    }
    if let Some(reason) = change_blocked(&app, c.api) {
        return problem(StatusCode::CONFLICT, "project_rejected", reason);
    }
    let result = (|| -> Result<_, String> {
        let mut store = app.store.lock().unwrap();
        let home = std::env::var_os("HOME").unwrap_or_default();
        let input = crate::directories::expand(&c.root, std::path::Path::new(&home));
        if !input.is_absolute() {
            return Err("Enter an absolute project directory".into());
        }
        let root = input.canonicalize().map_err(|_| {
            if c.reconnection.is_some() {
                crate::projects::STALE
            } else {
                "Project directory is unavailable"
            }
        })?;
        let root = root.to_str().ok_or("Project path must be UTF-8")?;
        let previous = store.project_by_id(&crate::projects::id(root)).ok();
        let p = match store.select_with_decision(root, c.trusted, c.reconnection)? {
            Ok(p) => p,
            Err(prompt) => return Ok(Err(prompt)),
        };
        if previous.is_some_and(|old| old != p) {
            crate::cbm_automatic::stop(&app, root);
        }
        Ok(Ok(p))
    })();
    match result {
        Ok(Err(prompt)) => (
            StatusCode::CONFLICT,
            Json(json!({
                "code": "project_reconnection_required",
                "message": crate::projects::RECONNECT,
                "correlation": uuid::Uuid::new_v4().to_string(),
                "reconnection": prompt
            })),
        )
            .into_response(),
        Err(e) if e == crate::projects::STALE => {
            problem(StatusCode::CONFLICT, "project_reconnection_stale", e)
        }
        Ok(Ok(p)) => {
            app.workspace_updates.notify();
            app.pump_queue();
            if c.trusted {
                crate::cbm_automatic::used(&App {
                    inner: app.inner.clone(),
                    project: p.root.clone(),
                });
            }
            Json(p).into_response()
        }
        Err(e) => problem(StatusCode::CONFLICT, "project_rejected", e),
    }
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoryNavigationAction {
    api: u32,
    title: Option<String>,
}
async fn history_navigation_action(
    State(app): State<App>,
    Path((project, id, action)): Path<(String, String, String)>,
    Json(c): Json<HistoryNavigationAction>,
) -> Response {
    if let Some(r) = crate::web_identity::effect_denied() {
        return r;
    }
    // Same lock order as history activation/workspace. No original writer is opened.
    let history = app.history.lock().unwrap();
    let mut store = app.store.lock().unwrap();
    let result = (|| -> Result<_, String> {
        if let Some(reason) = change_blocked(&app, c.api) {
            return Err(reason.into());
        }
        if history.navigation_project(&id)? != project {
            return Err("Session does not belong to this project".into());
        }
        let local = store.session_by_id(&id).ok();
        if let Some(local) = &local {
            history.navigation_identity(local)?;
        }
        let key = history.navigation_key(&project, &id)?;
        let mut n = store.navigation()?;
        match action.as_str() {
            "rename" => {
                let title = crate::sidebar::title(c.title.as_deref().unwrap_or(""))?;
                if local.is_some() {
                    store.rename_navigation_session(&id, &title)?;
                }
                n.sessions.entry(key).or_default().title = Some(title);
            }
            "remove" => {
                if local.is_some() {
                    store.navigation_settled(std::slice::from_ref(&id))?;
                }
                n.sessions.entry(key).or_default().hidden = true;
            }
            _ => return Err("Unknown session operation".into()),
        }
        store.save_navigation(&n)?;
        Ok(n)
    })();
    match result {
        Ok(n) => Json(n).into_response(),
        Err(e) => problem(StatusCode::CONFLICT, "session_rejected", e),
    }
}
async fn sidebar_navigation(State(app): State<App>) -> Response {
    let history = app.history.lock().unwrap();
    let store = app.store.lock().unwrap();
    let result = (|| -> Result<serde_json::Value, String> {
        let mut n =
            serde_json::to_value(store.navigation()?).map_err(|_| "Navigation unavailable")?;
        let mut counts = std::collections::BTreeMap::new();
        let mut adopted_order_keys = std::collections::BTreeMap::new();
        for session in store.sessions()? {
            if let Some(key) = history.adopted_navigation_key(&session) {
                adopted_order_keys.insert(session.id.clone(), key);
            }
            let list = crate::session_decisions::list(&store, &session.id)?;
            let count = list["decisions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|d| matches!(d["state"].as_str(), Some("pending" | "deferred")))
                .count();
            counts.insert(session.id, count);
        }
        n["decisions"] = json!(counts);
        n["adopted_order_keys"] = json!(adopted_order_keys);
        Ok(n)
    })();
    match result {
        Ok(n) => Json(n).into_response(),
        Err(e) => problem(StatusCode::SERVICE_UNAVAILABLE, "navigation_unavailable", e),
    }
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SidebarOrder {
    api: u32,
    project: Option<String>,
    keys: Vec<String>,
}
async fn reorder_sidebar(State(app): State<App>, Json(c): Json<SidebarOrder>) -> Response {
    if let Some(r) = crate::web_identity::effect_denied() {
        return r;
    }
    let history = app.history.lock().unwrap();
    let store = app.store.lock().unwrap();
    let result = (|| -> Result<_, String> {
        if let Some(reason) = change_blocked(&app, c.api) {
            return Err(reason.into());
        }
        let unique: std::collections::BTreeSet<_> = c.keys.iter().collect();
        if unique.len() != c.keys.len() || unique.is_empty() {
            return Err("Expected distinct navigation items".into());
        }
        let mut navigation = store.navigation()?;
        let order = if let Some(project) = c.project {
            let workspace_keys: std::collections::BTreeSet<_> = store
                .sessions()?
                .into_iter()
                .filter(|s| s.project.id == project)
                .map(|s| {
                    history
                        .adopted_navigation_key(&s)
                        .unwrap_or_else(|| json!(["local", project, s.id]).to_string())
                })
                .collect();
            for key in &c.keys {
                if workspace_keys.contains(key) {
                    continue;
                }
                let parts: Vec<String> = serde_json::from_str(key)
                    .map_err(|_| "Invalid session order key")?;
                let valid = match parts.as_slice() {
                    [kind, _, owner, id] if kind == "history" && owner == &project => {
                        *key == history.navigation_key(&project, id)?
                            && history.navigation_project(id)? == project
                    }
                    _ => false,
                };
                if !valid {
                    return Err("Session does not belong to this project and source".into());
                }
            }
            navigation.session_order.entry(project).or_default()
        } else {
            let projects = navigation_project_ids(&store, &history)?;
            if c.keys.iter().any(|id| !projects.contains(id)) {
                return Err("Unknown project".into());
            }
            &mut navigation.project_order
        };
        crate::sidebar::merge_order(order, c.keys);
        navigation.order_revision = navigation.order_revision.saturating_add(1);
        store.save_navigation(&navigation)?;
        Ok(navigation)
    })();
    match result {
        Ok(navigation) => Json(navigation).into_response(),
        Err(e) => problem(StatusCode::CONFLICT, "order_rejected", e),
    }
}

fn navigation_project_ids(
    store: &crate::Store,
    history: &crate::history::Reader,
) -> Result<std::collections::BTreeSet<String>, String> {
    let mut ids: std::collections::BTreeSet<_> =
        store.projects()?.into_iter().map(|p| p.id).collect();
    if let Ok(catalog) = history.catalog() {
        for project in catalog["projects"].as_array().into_iter().flatten() {
            if let Some(id) = project["projectId"].as_str() {
                ids.insert(id.to_owned());
            }
        }
    }
    Ok(ids)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectNavigationAction {
    api: u32,
    title: Option<String>,
}
async fn project_navigation_action(
    State(app): State<App>,
    Path((id, action)): Path<(String, String)>,
    Json(c): Json<ProjectNavigationAction>,
) -> Response {
    if let Some(r) = crate::web_identity::effect_denied() {
        return r;
    }
    let history = app.history.lock().unwrap();
    let store = app.store.lock().unwrap();
    let result = (|| -> Result<_, String> {
        if let Some(reason) = change_blocked(&app, c.api) {
            return Err(reason.into());
        }
        let project_ids = navigation_project_ids(&store, &history)?;
        if !project_ids.contains(&id) {
            return Err("Unknown project".into());
        }
        let mut n = store.navigation()?;
        match action.as_str() {
            "rename" => {
                n.projects.entry(id.clone()).or_default().title =
                    Some(crate::sidebar::title(c.title.as_deref().unwrap_or(""))?)
            }
            "remove" => {
                let ids = store
                    .sessions()?
                    .into_iter()
                    .filter(|s| s.project.id == id)
                    .map(|s| s.id)
                    .collect::<Vec<_>>();
                store.navigation_settled(&ids)?;
                if project_ids
                    .iter()
                    .filter(|p| *p != &id && !n.projects.get(*p).is_some_and(|v| v.hidden))
                    .count()
                    == 0
                {
                    return Err(
                        "Keep at least one project; add another before removing this one".into(),
                    );
                }
                if let Ok(p)=store.project_by_id(&id){crate::cbm_automatic::stop(&app,&p.root);}
                n.projects.entry(id).or_default().hidden = true;
            }
            _ => return Err("Unknown project operation".into()),
        }
        store.save_navigation(&n)?;
        Ok(n)
    })();
    match result {
        Ok(n) => Json(n).into_response(),
        Err(e) => problem(StatusCode::CONFLICT, "project_rejected", e),
    }
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct QueueControl {
    api: u32,
    paused: bool,
}
async fn queue_control(State(app): State<App>, Json(c): Json<QueueControl>) -> Response {
    if let Some(r) = crate::web_identity::effect_denied() { return r; }

    if let Some(reason) = change_blocked(&app, c.api) {
        return problem(StatusCode::CONFLICT, "queue_rejected", reason);
    }
    if let Err(e) = app.store.lock().unwrap().pause_queue(c.paused) {
        return problem(StatusCode::SERVICE_UNAVAILABLE, "storage", e);
    }
    app.pump_queue();
    Json(json!({"paused":app.store.lock().unwrap().queue_paused().unwrap_or(true)})).into_response()
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionAction {
    api: u32,
}
async fn cancel_child(
    State(app): State<App>,
    Path((task, attempt)): Path<(String, String)>,
    Json(c): Json<SessionAction>,
) -> Response {
    if let Some(r) = crate::web_identity::effect_denied() { return r; }

    if c.api != API {
        return problem(
            StatusCode::CONFLICT,
            "incompatible",
            "Reload a compatible client",
        );
    }
    let mut s = app.store.lock().unwrap();
    let mut t = match s.task(&task) {
        Ok(t) => t,
        Err(e) => return problem(StatusCode::CONFLICT, "unknown_task", e),
    };
    let Some(a) = t.attempts.iter_mut().find(|a| a.id == attempt) else {
        return problem(
            StatusCode::CONFLICT,
            "unknown_attempt",
            "Unknown exact attempt",
        );
    };
    crate::tasks::cancel_from(a, "user");
    let normal=match s.get(&t.root) {Ok(Some(r))=>r.mode==deck2_shared::Mode::SessionV1,Ok(None)=>return problem(StatusCode::CONFLICT,"root_missing","Task origin missing"),Err(e)=>{app.storage_failed();return problem(StatusCode::SERVICE_UNAVAILABLE,"storage",e);}};
    let saved=if normal {s.save_normal_task(&t)}else{s.save_task(&t)};
    if let Err(e) = saved {
        app.storage_failed();
        return problem(StatusCode::SERVICE_UNAVAILABLE, "storage", e);
    }
    if normal && t.attempts.iter().any(|a|a.id==attempt && a.phase==deck2_shared::Phase::Cancelled) && s.enqueue_task_outcome(&task,&attempt).is_err() {app.storage_failed();return problem(StatusCode::SERVICE_UNAVAILABLE,"storage","Cancellation outcome unavailable");}
    drop(s);
    app.pump_queue();
    Json(t).into_response()
}

async fn release_session(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(c): Json<SessionAction>,
) -> Response {
    if let Some(r) = crate::web_identity::effect_denied() { return r; }

    if c.api != API {
        return problem(StatusCode::CONFLICT, "session_rejected", "Incompatible API");
    }
    if let Err(e)=app.retire_native_session(&id).await {return problem(StatusCode::CONFLICT,"session_rejected",e);}
    match app.store.lock().unwrap().release_session(&id) {
        Ok(s) => Json(s).into_response(),
        Err(e) => problem(StatusCode::CONFLICT, "session_rejected", e),
    }
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameSession {
    api: u32,
    title: String,
}
async fn rename_session(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(c): Json<RenameSession>,
) -> Response {
    if let Some(r) = crate::web_identity::effect_denied() {
        return r;
    }
    let title = match crate::sidebar::title(&c.title) {
        Ok(v) => v,
        Err(e) => return problem(StatusCode::CONFLICT, "session_rejected", e),
    };
    if c.api != API || title.is_empty() || title.len() > 160 {
        return problem(
            StatusCode::CONFLICT,
            "session_rejected",
            "Invalid title or incompatible API",
        );
    }
    let mut store = app.store.lock().unwrap();
    let result = (|| {
        let mut session = store.session_by_id(&id)?;
        session.title = title.clone();
        store.save_session(&session)?;
        Ok::<_, String>(session)
    })();
    match result {
        Ok(s) => Json(s).into_response(),
        Err(e) => problem(StatusCode::CONFLICT, "session_rejected", e),
    }
}
async fn remove_session(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(c): Json<SessionAction>,
) -> Response {
    if let Some(r) = crate::web_identity::effect_denied() { return r; }

    if c.api != API {
        return problem(StatusCode::CONFLICT, "session_rejected", "Incompatible API");
    }
    match remove_local_session(&app, &id).await {
        Ok(()) => Json(json!({"removed":id})).into_response(),
        Err(e) => problem(StatusCode::CONFLICT, "session_rejected", e),
    }
}

async fn remove_local_session(app: &App, id: &str) -> Result<(), String> {
    // Keep an older removal request from deleting a newly created session
    // with the same ID. Input admission still proceeds during native shutdown.
    if !app.session_removals.lock().unwrap().insert(id.to_owned()) {
        return Err("Removal is already in progress for this session.".into());
    }
    struct Removal<'a>(&'a App, &'a str);
    impl Drop for Removal<'_> {
        fn drop(&mut self) {
            self.0.session_removals.lock().unwrap().remove(self.1);
        }
    }
    let _removal = Removal(app, id);
    let restart = format!("session-restart:{id}");
    let ensure_idle = |active: &HashMap<String, watch::Sender<bool>>,
                       preview: &crate::sessions::RemovalPreview| {
        if active
            .keys()
            .any(|key| key == &restart || preview.owns_worker(key))
        {
            return Err(
                "Wait for this session's native process to settle before removing local history."
                    .into(),
            );
        }
        app.native_removal_ready(id)
    };
    let preview = || {
        let active = app.active.lock().unwrap();
        let store = app.store.lock().unwrap();
        let preview = store.removal_preview(id)?;
        ensure_idle(&active, &preview)?;
        Ok::<_, String>(preview)
    };
    let before = preview()?;
    app.retire_native_session_checked(id, || before.ensure_unchanged(&preview()?))
        .await?;

    // Hold the same locks as admission for the final worker and durable checks.
    let active = app.active.lock().unwrap();
    let history = app.history.lock().unwrap();
    let mut store = app.store.lock().unwrap();
    ensure_idle(&active, &before)?;
    let history_key = history.adopted_navigation_key(&store.session_by_id(id)?);
    drop(history);
    store.remove_session_checked(id, Some(&before), history_key.as_deref())
}

async fn review_replaced() -> Response {
    problem(
        StatusCode::GONE,
        "review_replaced",
        "Git snapshots were replaced by Review. Reload Deck to open Review.",
    )
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .merge(crate::history::routes())
        .merge(crate::session_contract::routes())
        .route(
            "/api/sessions/{session}/activity",
            get(crate::activity::page),
        )
        .route(
            "/api/sessions/{session}/activity/{seq}/output",
            get(crate::activity::output),
        )
        .route(
            "/api/sessions/{session}/tasks/{task}/attempts/{attempt}/transcript",
            get(crate::observations::transcript),
        )
        .route(
            "/api/sessions/{session}/tasks/{task}/attempts/{attempt}/dismiss-failure",
            post(crate::task_panel::dismiss),
        )
        .route(
            "/api/sessions/{session}/tasks/{task}/attempts/{attempt}/exchanges",
            get(crate::task_panel::exchanges),
        )
        .route("/api/sessions/{session}/git", get(review_replaced))
        .route(
            "/api/sessions/{session}/git/{revision}/{file}",
            get(review_replaced),
        )
        .route(
            "/api/sessions/{session}/review/tree",
            get(crate::review_panel::tree),
        )
        .route(
            "/api/sessions/{session}/review/file",
            get(crate::review_panel::file),
        )
        .route(
            "/api/sessions/{session}/review/stats",
            get(crate::review_panel::stats),
        )
        .route(
            "/api/sessions/{session}/review/save",
            post(crate::review_panel::save).layer(axum::extract::DefaultBodyLimit::max(
                crate::review_panel::BODY_LIMIT,
            )),
        )
        .route("/api/sidebar", get(sidebar_navigation))
        .route("/api/sidebar/order", post(reorder_sidebar))
        .route(
            "/api/sidebar/projects/{project}/sessions/{id}/{action}",
            post(history_navigation_action),
        )
        .route(
            "/api/projects/{id}/{action}",
            post(project_navigation_action),
        )
        .route("/api/directories", get(crate::directories::suggestions))
        .route("/api/projects", post(register_project))
        .route("/api/sessions", post(create_session))
        .route(
            "/api/tasks/{task}/attempts/{attempt}/cancel",
            post(cancel_child),
        )
        .route("/api/sessions/{id}/release", post(release_session))
        .merge(crate::session_epoch::routes())
        .merge(crate::session_transition::routes())
        .route("/api/sessions/{id}/remove", post(remove_session))
        .route("/api/sessions/{id}/rename", post(rename_session))
        .route("/api/queue", post(queue_control))
        .route(
            "/api/sessions/{session}/git-identity",
            get(crate::git_review::identity),
        )
}
