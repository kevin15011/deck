use super::{Actor, Error, Options};
use crate::{
    remote_access::http::no_store,
    server::{App, problem},
    terminal::http::{Caller, caller},
    web_identity,
};
use axum::{
    Extension, Json, Router,
    extract::{ConnectInfo, DefaultBodyLimit, Path, Query, Request, State},
    http::{HeaderMap, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get},
};
use serde::Deserialize;
use serde_json::json;
use std::{net::SocketAddr, sync::atomic::Ordering};

type Peer = Option<Extension<ConnectInfo<SocketAddr>>>;

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/api/previews", get(list).post(create))
        .route("/api/previews/{id}", delete(stop))
        .layer(DefaultBodyLimit::max(4096))
        .layer(middleware::from_fn(async |req: Request, next: Next| {
            no_store(next.run(req).await)
        }))
}

fn reject(error: Error) -> Response {
    let status = match error {
        Error::Invalid => StatusCode::BAD_REQUEST,
        Error::Transport | Error::Ports => StatusCode::CONFLICT,
        Error::Capacity => StatusCode::TOO_MANY_REQUESTS,
        Error::Missing => StatusCode::NOT_FOUND,
        Error::Denied => StatusCode::FORBIDDEN,
        Error::Start | Error::Cleanup => StatusCode::SERVICE_UNAVAILABLE,
    };
    problem(status, error.code(), error.message())
}

fn actor(caller: &Caller) -> Actor {
    caller
        .remote_device()
        .map_or(Actor::Local, |id| Actor::Device(id.to_owned()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct List {
    project_id: Option<String>,
}

async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    peer: Peer,
    Query(query): Query<List>,
) -> Response {
    let Ok(caller) = caller(&app, headers, &Method::GET, peer) else {
        return reject(Error::Denied);
    };
    let Some(engine) = app.remote_engine.get() else {
        return Json(json!({ "previews": [], "transportReady": false })).into_response();
    };
    match engine
        .list_previews(query.project_id.as_deref(), || caller.current())
        .await
    {
        Ok((ready, records)) => {
            Json(json!({ "previews": records, "transportReady": ready })).into_response()
        }
        Err(error) => reject(error),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Create {
    project_id: Option<String>,
    target_port: u16,
    label: Option<String>,
    path: Option<String>,
    rewrite_host: Option<bool>,
}

async fn create(
    State(app): State<App>,
    headers: HeaderMap,
    peer: Peer,
    Json(body): Json<Create>,
) -> Response {
    let Ok(caller) = caller(&app, headers, &Method::POST, peer) else {
        return reject(Error::Denied);
    };
    if let Some(response) = web_identity::effect_denied() {
        return response;
    }
    if body
        .project_id
        .as_deref()
        .is_some_and(|id| app.project_context(id).is_err())
    {
        return problem(
            StatusCode::NOT_FOUND,
            "preview-project",
            "Select an available project.",
        );
    }
    let Some(engine) = app.remote_engine.get().cloned() else {
        return reject(Error::Transport);
    };
    let actor = actor(&caller);
    let options = Options {
        target_port: body.target_port,
        label: body.label,
        path: body.path,
        rewrite_host: body.rewrite_host,
    };
    match engine
        .expose_preview(body.project_id, options, actor, move || {
            !app.shutdown_requested.load(Ordering::Acquire) && caller.current()
        })
        .await
    {
        Ok(record) => (StatusCode::CREATED, Json(record)).into_response(),
        Err(error) => reject(error),
    }
}

async fn stop(
    State(app): State<App>,
    headers: HeaderMap,
    peer: Peer,
    Path(id): Path<String>,
) -> Response {
    let Ok(caller) = caller(&app, headers, &Method::DELETE, peer) else {
        return reject(Error::Denied);
    };
    if let Some(response) = web_identity::effect_denied() {
        return response;
    }
    let Some(engine) = app.remote_engine.get() else {
        return reject(Error::Missing);
    };
    match engine
        .stop_preview(id, None, actor(&caller), move || caller.current())
        .await
    {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(error) => reject(error),
    }
}
