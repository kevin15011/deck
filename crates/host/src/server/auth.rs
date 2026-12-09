use super::{App, problem};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::json;

async fn launch(State(app): State<App>, body: String) -> Response {
    if body != app.admin {
        return problem(
            StatusCode::FORBIDDEN,
            "access_denied",
            "Invalid launcher credential",
        );
    }
    Json(json!({"url":format!("http://{}/#{}",app.host,app.issue_launch())})).into_response()
}
async fn auth(
    State(app): State<App>,
    headers: axum::http::HeaderMap,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    body: String,
) -> Response {
    let mut token = app.launch.lock().unwrap();
    if token.as_deref() != Some(&body) {
        return problem(
            StatusCode::FORBIDDEN,
            "expired_launch",
            format!(
                "Launch link expired. Run {} for this host, or {} --print-url for a private manual link. Draft and unresolved command identity are retained.",
                app.recovery, app.recovery
            ),
        );
    }
    *token = None;
    drop(token);
    let mut response = StatusCode::NO_CONTENT.into_response();
    let identity = app.web_identity.lock().unwrap().identity.clone();
    let peer = peer.map(|p| p.0.0);
    if identity.remembered(&headers, peer) {
        app.expire_browser_session(response.headers_mut());
        if identity.remembered_paired(&headers, peer)
            && let Some(host) = crate::remote_access::direct_local(
                &headers, &axum::http::Method::POST, &app.host, peer.map(|p| p.ip()),
            )
            && let Some(token) = crate::remote_access::unique_cookie(&headers, crate::web_identity::PAIRED_COOKIE)
        {
            let grant = identity.remote.issue_management(host, token);
            response.headers_mut().append(header::SET_COOKIE, grant.parse().unwrap());
        }
    } else {
        // Keep the legacy session cookie for a valid, single-use launcher.
        response.headers_mut().insert(
            header::SET_COOKIE,
            format!(
                "{}={}; HttpOnly; SameSite=Strict; Path=/",
                app.cookie_name, app.cookie
            )
            .parse()
            .unwrap(),
        );
        crate::web_identity::clear_stale_device(&identity, &headers, peer, &mut response);
    }
    response
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .merge(crate::web_push::routes())
        .merge(crate::remote_access::http::routes())
        .merge(crate::migration::http::routes())
        .route("/api/local-access", post(crate::web_identity::local_access))
        .route(
            "/api/browser-device",
            get(crate::web_identity::browser_device_status)
                .post(crate::web_identity::change_browser_device)
                .layer(DefaultBodyLimit::max(1024)),
        )
        .route("/pair", post(crate::web_identity::pair))
        .route("/web-control", post(crate::web_identity::control))
        .route("/launch", post(launch))
        .route("/auth", post(auth))
}
