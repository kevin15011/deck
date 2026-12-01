use super::{Mode, PairSecret, direct_local};
use crate::{
    server::{App, problem},
    web_identity::Identity,
};
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{
        ConnectInfo, DefaultBodyLimit, FromRequest, Path, Request, State, rejection::JsonRejection,
    },
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use serde::Deserialize;
use serde_json::json;
use std::net::SocketAddr;

type Peer = Option<axum::Extension<ConnectInfo<SocketAddr>>>;

pub(crate) fn control_path(path: &str) -> bool {
    path.starts_with("/api/remote-access")
}

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/api/remote-access", get(status).put(update))
        .route("/api/remote-access/pairings", post(create_pairing))
        .route("/api/remote-access/devices", get(devices))
        .route("/api/remote-access/devices/{id}", delete(revoke))
        .layer(DefaultBodyLimit::max(1024))
}

pub(crate) fn no_store(mut response: Response) -> Response {
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

pub(crate) fn error(code: &'static str) -> Response {
    let (status, message) = match code {
        "request-forbidden" => (StatusCode::FORBIDDEN, "Unexpected host, origin or proxy"),
        "remote-control-required" => (
            StatusCode::FORBIDDEN,
            "Open Deck on this computer to manage remote access",
        ),
        "pairing-required" => (
            StatusCode::FORBIDDEN,
            "Pair this device from Deck on your computer",
        ),
        "pairing-invalid" => (StatusCode::UNAUTHORIZED, "Pairing is invalid or expired"),
        "remote-stale" => (
            StatusCode::CONFLICT,
            "Remote access settings changed. Refresh and try again.",
        ),
        "remote-unavailable" => (
            StatusCode::CONFLICT,
            "Remote access is waiting for a verified HTTPS transport",
        ),
        "device-unknown" => (StatusCode::NOT_FOUND, "Unknown remote device"),
        "remote-invalid" => (StatusCode::BAD_REQUEST, "Invalid remote access settings"),
        "remote-transport-unavailable" => (
            StatusCode::SERVICE_UNAVAILABLE,
            "Remote transport is unavailable",
        ),
        _ => (
            StatusCode::SERVICE_UNAVAILABLE,
            "Check that the Deck 2 state directory and remote access files are private, readable, and valid.",
        ),
    };
    no_store(problem(status, code, message))
}

pub(crate) fn can_manage(
    app: &App,
    identity: &Identity,
    headers: &HeaderMap,
    method: &Method,
    peer: Option<SocketAddr>,
) -> bool {
    let Some(host) = direct_local(headers, method, &app.host, peer.map(|p| p.ip())) else {
        return false;
    };
    app.browser_session(headers)
        || identity.remembered_loopback(headers, peer)
        || (identity.remote.has_management_grant(host, headers)
            && identity.remembered_paired(headers, peer))
}

fn control(app: &App, headers: &HeaderMap, method: &Method, peer: Peer) -> super::Result<Identity> {
    let identity = app.web_identity.lock().unwrap().identity.clone();
    if !can_manage(app, &identity, headers, method, peer.map(|p| p.0.0)) {
        return Err("remote-control-required");
    }
    Ok(identity)
}

async fn status(State(app): State<App>, headers: HeaderMap, peer: Peer) -> Response {
    let identity = match control(&app, &headers, &Method::GET, peer) {
        Ok(identity) => identity,
        Err(code) => return error(code),
    };
    if let Some(engine) = app.remote_engine.get() {
        engine.recheck().await;
    }
    respond(identity.remote.status(identity.local_state.as_deref()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Update {
    enabled: bool,
    expected_revision: u64,
    mode: Option<Mode>,
    public_port: Option<u16>,
    #[serde(default)]
    confirm_identity: bool,
}

async fn update(
    State(app): State<App>,
    headers: HeaderMap,
    peer: Peer,
    body: Result<Json<Update>, JsonRejection>,
) -> Response {
    let result = (|| {
        let identity = control(&app, &headers, &Method::PUT, peer)?;
        let Json(body) = body.map_err(|_| "remote-invalid")?;
        let path = identity.local_state.as_deref();
        identity.remote.update_confirming(
            path,
            body.expected_revision,
            body.enabled,
            body.mode,
            body.public_port,
            body.confirm_identity,
        )?;
        if let Some(engine) = app.remote_engine.get() {
            engine.refresh();
        }
        identity.remote.status(path)
    })();
    respond(result)
}

pub(crate) async fn probe(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    peer: Peer,
) -> Response {
    let proof = app
        .remote_engine
        .get()
        .and_then(|engine| engine.probe_response(&id, &headers, peer.map(|p| p.0.0)));
    no_store(match proof {
        Some(proof) => proof.into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    })
}

async fn create_pairing(State(app): State<App>, headers: HeaderMap, peer: Peer) -> Response {
    let result = control(&app, &headers, &Method::POST, peer).and_then(|identity| {
        identity
            .remote
            .create_pairing(identity.local_state.as_deref())
    });
    respond(result)
}

async fn devices(State(app): State<App>, headers: HeaderMap, peer: Peer) -> Response {
    let result = control(&app, &headers, &Method::GET, peer)
        .and_then(|identity| identity.remote.devices(identity.local_state.as_deref()))
        .map(|devices| json!({"devices": devices}));
    respond(result)
}

async fn revoke(
    State(app): State<App>,
    headers: HeaderMap,
    peer: Peer,
    Path(id): Path<String>,
) -> Response {
    let result = (|| {
        let identity = control(&app, &headers, &Method::DELETE, peer)?;
        if !super::device_id(&id) {
            return Err("device-unknown");
        }
        identity
            .remote
            .revoke(identity.local_state.as_deref(), &id)?;
        Ok(json!({"ok": true}))
    })();
    respond(result)
}

fn respond(result: super::Result<impl serde::Serialize>) -> Response {
    match result {
        Ok(value) => no_store(Json(value).into_response()),
        Err(code) => error(code),
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Redemption {
    Token(TokenRedemption),
    Code(CodeRedemption),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TokenRedemption {
    token: String,
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CodeRedemption {
    code: String,
    name: Option<String>,
}

pub(crate) async fn redeem(
    identity: &Identity,
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
    request: Request,
    app: &App,
) -> Response {
    let (parts, body) = request.into_parts();
    let Ok(body) = to_bytes(body, 1024).await else {
        return error("pairing-invalid");
    };
    let body =
        Json::<Redemption>::from_request(Request::from_parts(parts, Body::from(body)), app).await;
    let result = (|| {
        let Json(body) = body.map_err(|_| "pairing-invalid")?;
        let (secret, name) = match &body {
            Redemption::Token(body) if crate::web_identity::valid_token(&body.token) => {
                (PairSecret::Token(&body.token), body.name.as_deref())
            }
            Redemption::Code(body)
                if body.code.len() == 8 && body.code.bytes().all(|b| b.is_ascii_digit()) =>
            {
                (PairSecret::Code(&body.code), body.name.as_deref())
            }
            _ => return Err("pairing-invalid"),
        };
        let (device, cookie) = identity.remote.redeem(
            identity.local_state.as_deref(),
            headers,
            peer.map(|p| p.ip()),
            secret,
            name.unwrap_or("Browser"),
        )?;
        let mut response = Json(json!({
            "ok": true,
            "device": {"id": device.id, "name": device.name, "createdAt": device.created_at}
        }))
        .into_response();
        response
            .headers_mut()
            .insert(header::SET_COOKIE, cookie.parse().unwrap());
        Ok(response)
    })();
    match result {
        Ok(response) => no_store(response),
        Err(code) => error(code),
    }
}
