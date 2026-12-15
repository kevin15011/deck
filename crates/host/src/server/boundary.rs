use super::{App, assets::content_security_policy};
use crate::{
    remote_access::{engine::PROBE_PREFIX, http as remote_http},
    web_identity::{Access, Identity, RequestAuthority},
};
use axum::{
    Json, Router,
    body::Body,
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::get,
};
use deck2_shared::Problem;
use std::net::SocketAddr;
use tokio::sync::watch;

#[derive(Clone)]
struct Diagnostic {
    id: String,
    code: String,
    status: u16,
}
pub(crate) fn problem(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    let id = uuid::Uuid::new_v4().to_string();
    let mut response = (
        status,
        Json(Problem {
            code: code.into(),
            message: message.into(),
            correlation: id.clone(),
        }),
    )
        .into_response();
    response.extensions_mut().insert(Diagnostic {
        id,
        code: code.into(),
        status: status.as_u16(),
    });
    response
}
fn record_problem(app: &App, response: &Response) {
    if let Some(d) = response.extensions().get::<Diagnostic>()
        && let Ok(s) = app.store.lock()
    {
        s.diagnostic(&d.id, &d.code, d.status);
    }
}

struct BoundaryContext<'a> {
    headers: &'a HeaderMap,
    method: &'a Method,
    path: &'a str,
    cookie: bool,
    origin: Option<&'a str>,
    host: Option<&'a str>,
    launch: bool,
    native_control: bool,
    cross_site_document_navigation: bool,
    recovery: String,
    identity: Identity,
    peer: Option<SocketAddr>,
    remote_control: bool,
    local_access: bool,
    response: ResponsePolicy,
}

struct ResponsePolicy {
    storage_request: bool,
    public: bool,
    path_is_immutable_asset: bool,
    workspace_stream: bool,
    managed: bool,
    migration_control: bool,
    remote_contract: bool,
}

impl<'a> BoundaryContext<'a> {
    fn from_request(app: &App, req: &'a Request) -> Self {
        let h = req.headers();
        let path = req.uri().path();
        let storage_request = path == "/api/storage" || path.starts_with("/api/storage/");
        let cookie = app.browser_session(h);
        let public = !path.starts_with("/api/");
        let path_is_immutable_asset = path.starts_with("/chunks/");
        let origin = h.get(header::ORIGIN).and_then(|v| v.to_str().ok());
        let host = h.get(header::HOST).and_then(|v| v.to_str().ok());
        let launch = path == "/launch";
        let cross_site_document_navigation = public
            && req.method() == axum::http::Method::GET
            && path != "/auth"
            && path != "/launch"
            && path != "/pair"
            && path != "/web-control"
            && h.get("sec-fetch-mode").is_some_and(|v| v == "navigate")
            && h.get("sec-fetch-dest").is_some_and(|v| v == "document");
        let workspace_stream = path == "/api/workspace/events";
        // Keep each admission requirement independent; diagnostics contain only the
        // failed boundary, never headers, cookies, capabilities or request bodies.
        let recovery = format!(
            "Browser authentication required. Draft and unresolved command identity are retained. Run {}. If the opener fails, use {} --print-url and open the private link here. The bare host address does not authenticate. If this host has stopped, restart it with this same state directory. Reload after authentication.",
            app.recovery, app.recovery
        );
        let identity = app.web_identity.lock().unwrap().identity.clone();
        let peer = req
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|p| p.0);
        let managed = identity.managed(h);
        let migration_control = crate::migration::http::control_path(path);
        let remote_control = remote_http::control_path(path) || migration_control;
        let local_access = path == "/api/local-access";
        let remote_contract = remote_control || managed && (path == "/pair" || local_access);
        let native_control = path == "/web-control";
        Self {
            headers: h,
            method: req.method(),
            path,
            cookie,
            origin,
            host,
            launch,
            native_control,
            cross_site_document_navigation,
            recovery,
            identity,
            peer,
            remote_control,
            local_access,
            response: ResponsePolicy {
                storage_request,
                public,
                path_is_immutable_asset,
                workspace_stream,
                managed,
                migration_control,
                remote_contract,
            },
        }
    }

    fn needs_restart_admission(&self) -> bool {
        !self.response.public
            && self.method != Method::GET
            && !matches!(
                self.path,
                "/api/application/restart" | "/api/update/activate"
            )
    }
}

enum AdmissionOutcome {
    Admitted(Option<Access>),
    Denied(&'static str, &'static str),
    SessionRequired,
    RemoteError(&'static str),
}

pub(crate) async fn boundary(State(app): State<App>, req: Request, next: Next) -> Response {
    if req.uri().path().starts_with(PROBE_PREFIX) {
        return handle_probe(req, next).await;
    }

    let ctx = BoundaryContext::from_request(&app, &req);
    let mut changes = ctx.identity.remote.subscribe();
    let admission = if crate::dictation::setup::control_path(ctx.path) {
        admit_remote_control(&app, &ctx)
    } else if ctx.response.managed {
        admit_managed(&ctx)
    } else if ctx.remote_control {
        admit_remote_control(&app, &ctx)
    } else if ctx.launch || ctx.native_control {
        admit_local_launcher(&app, &ctx)
    } else {
        admit_standard_local(&app, &ctx)
    };
    let device = match admission {
        AdmissionOutcome::Admitted(device) => device,
        outcome => return admission_rejection(&app, &ctx, outcome),
    };
    let _restart_admission = if ctx.needs_restart_admission() {
        let guard = app.restart.admission.read().await;
        if app.restart.pending() {
            return remote_http::no_store(problem(
                StatusCode::CONFLICT,
                "shutting_down",
                "Deck is restarting.",
            ));
        }
        Some(guard)
    } else {
        None
    };
    let authority = device
        .map(|device| RequestAuthority::new(ctx.identity, ctx.headers.clone(), ctx.peer, device));
    let policy = ctx.response;
    let response = match run_with_authority(req, next, authority.as_ref(), &mut changes).await {
        Ok(response) => response,
        Err(response) => return response,
    };
    let response = if let Some(authority) = authority.filter(|a| !a.accepted()) {
        guard_response_stream(response, authority, changes, policy.workspace_stream)
    } else {
        response
    };
    finalize_response(&app, response, policy)
}

async fn handle_probe(req: Request, next: Next) -> Response {
    // Only the exact probe route skips browser admission. Keep sibling
    // paths out of the static asset fallback.
    let probe_id = req.uri().path().strip_prefix(PROBE_PREFIX).unwrap();
    if req.method() != axum::http::Method::GET || !crate::web_identity::valid_token(probe_id) {
        return remote_http::no_store(StatusCode::NOT_FOUND.into_response());
    }
    next.run(req).await
}

fn admit_managed(ctx: &BoundaryContext<'_>) -> AdmissionOutcome {
    use AdmissionOutcome::{Admitted, Denied, RemoteError};

    let scope = ctx
        .identity
        .remote
        .boundary(ctx.headers, ctx.method, ctx.peer.map(|p| p.ip()));
    if ctx.launch
        || ctx.native_control
        || ctx.path == "/auth"
        || ctx.remote_control
        || scope.is_err()
    {
        return Denied("request-forbidden", "Unexpected host, origin or proxy");
    }
    if let Some(denied) = deny_cross_site(ctx) {
        return denied;
    }
    if ctx.response.public || ctx.local_access {
        return Admitted(None);
    }
    match ctx.identity.remote_access(ctx.headers, ctx.peer) {
        Ok(access) => Admitted(Some(access)),
        Err("device-required") => Denied(
            "pairing-required",
            "Pair this device from Deck on your computer",
        ),
        Err("request-forbidden") => Denied("request-forbidden", "Unexpected host, origin or proxy"),
        Err(code) => RemoteError(code),
    }
}

fn admit_remote_control(app: &App, ctx: &BoundaryContext<'_>) -> AdmissionOutcome {
    if !remote_http::can_manage(app, &ctx.identity, ctx.headers, ctx.method, ctx.peer) {
        let message = if crate::dictation::setup::control_path(ctx.path) {
            "Open Deck on this computer to set up Handy"
        } else if ctx.response.migration_control {
            "Open Deck on this computer to manage migration"
        } else {
            "Open Deck on this computer to manage remote access"
        };
        return AdmissionOutcome::Denied("remote-control-required", message);
    }
    if let Some(denied) = deny_cross_site(ctx) {
        return denied;
    }
    if crate::dictation::setup::control_path(ctx.path) && !app.browser_session(ctx.headers) {
        return match ctx.identity.access(ctx.headers, ctx.peer) {
            Ok(device) => AdmissionOutcome::Admitted(Some(device)),
            Err(_) => AdmissionOutcome::Denied("device-required", "Device access ended"),
        };
    }
    AdmissionOutcome::Admitted(None)
}

fn admit_local_launcher(app: &App, ctx: &BoundaryContext<'_>) -> AdmissionOutcome {
    if ctx.host != Some(app.host.as_str())
        || ctx
            .origin
            .is_some_and(|o| o != format!("http://{}", app.host))
        || ctx.headers.keys().any(|k| {
            k == "forwarded"
                || k.as_str().starts_with("x-forwarded-")
                || k.as_str().contains("funnel")
        })
    {
        return AdmissionOutcome::Denied("host_denied", "Native launcher requires the local host");
    }
    AdmissionOutcome::Admitted(None)
}

fn admit_standard_local(app: &App, ctx: &BoundaryContext<'_>) -> AdmissionOutcome {
    use AdmissionOutcome::{Admitted, Denied, SessionRequired};

    if !ctx.identity.host_allowed(ctx.host, &app.host) {
        return Denied("host_denied", "Unexpected host address");
    }
    if (ctx.method != Method::GET && ctx.origin.is_none())
        || ctx.origin.is_some_and(|o| {
            reqwest::Url::parse(o)
                .ok()
                .map(|u| u.origin().ascii_serialization())
                != Some(o.to_string())
                || o.split_once("://").map(|(_, h)| h) != ctx.host
        })
    {
        return Denied("origin_denied", "Unexpected browser origin");
    }
    if !ctx
        .identity
        .boundary(ctx.headers, ctx.method, &app.host, ctx.peer)
    {
        return Denied("request-forbidden", "Unexpected host, origin or proxy");
    }
    if let Some(denied) = deny_cross_site(ctx) {
        return denied;
    }
    if ctx.response.public || ctx.local_access {
        return Admitted(None);
    }
    if crate::web_identity::cookie(ctx.headers).is_some() {
        return match ctx.identity.access(ctx.headers, ctx.peer) {
            Ok(device) => Admitted(Some(device)),
            Err(_) => SessionRequired,
        };
    }
    if ctx.cookie {
        Admitted(None)
    } else {
        SessionRequired
    }
}

fn deny_cross_site(ctx: &BoundaryContext<'_>) -> Option<AdmissionOutcome> {
    (ctx.headers
        .get("sec-fetch-site")
        .is_some_and(|v| v == "cross-site")
        && !ctx.cross_site_document_navigation)
        .then_some(AdmissionOutcome::Denied(
            "fetch_site_denied",
            "Cross-site access denied",
        ))
}

fn admission_rejection(
    app: &App,
    ctx: &BoundaryContext<'_>,
    outcome: AdmissionOutcome,
) -> Response {
    let passive_denial = ctx.method == Method::GET
        && ctx.path == crate::dictation::setup::SETUP
        && matches!(
            outcome,
            AdmissionOutcome::Denied("remote-control-required", _)
        );
    let response = match outcome {
        AdmissionOutcome::Admitted(_) => {
            unreachable!("admitted requests have no rejection response")
        }
        AdmissionOutcome::Denied(code, message) => {
            remote_http::no_store(problem(StatusCode::FORBIDDEN, code, message))
        }
        AdmissionOutcome::SessionRequired => remote_http::no_store(problem(
            StatusCode::FORBIDDEN,
            "session_required",
            ctx.recovery.as_str(),
        )),
        AdmissionOutcome::RemoteError(code) => remote_http::error(code),
    };
    if !ctx.response.storage_request && !passive_denial {
        record_problem(app, &response);
    }
    response
}

async fn run_with_authority(
    req: Request,
    next: Next,
    authority: Option<&RequestAuthority>,
    changes: &mut watch::Receiver<()>,
) -> Result<Response, Response> {
    let Some(authority) = authority else {
        return Ok(next.run(req).await);
    };
    // Dropping an in-flight handler cancels its owned work through existing drop
    // guards. Watch notifications wake idle phone streams, while polling keeps
    // expiry and changes to the Deck 2 device store authoritative.
    let run = crate::web_identity::request_scope(Some(authority.clone()), next.run(req));
    tokio::pin!(run);
    let mut timer = tokio::time::interval(std::time::Duration::from_millis(100));
    loop {
        let result = tokio::select! {
            result = &mut run => Some(result),
            _ = timer.tick() => None,
            _ = changes.changed() => None,
        };
        if !authority.accepted() && !authority.current() {
            return Err(remote_http::no_store(problem(
                StatusCode::FORBIDDEN,
                "device-required",
                "Device access ended",
            )));
        }
        if let Some(response) = result {
            return Ok(response);
        }
    }
}

fn guard_response_stream(
    response: Response,
    authority: RequestAuthority,
    changes: watch::Receiver<()>,
    workspace_stream: bool,
) -> Response {
    use futures_util::StreamExt;
    let (parts, body) = response.into_parts();
    let stream = futures_util::stream::try_unfold(
        (body.into_data_stream(), authority, changes),
        move |(mut body, authority, mut changes)| async move {
            let mut timer =
                tokio::time::interval(std::time::Duration::from_millis(if workspace_stream {
                    5000
                } else {
                    100
                }));
            let ended =
                || std::io::Error::new(std::io::ErrorKind::PermissionDenied, "Device access ended");
            loop {
                if !authority.current() {
                    return Err(ended());
                }
                tokio::select! {
                    chunk = body.next() => return match chunk {
                        Some(Ok(bytes)) if authority.current() => Ok(Some((bytes, (body, authority, changes)))),
                        Some(Ok(_)) => Err(ended()),
                        Some(Err(_)) => Err(std::io::Error::other("Response stream ended")),
                        None => Ok(None),
                    },
                    _ = timer.tick() => {},
                    _ = changes.changed() => {},
                }
            }
        },
    );
    Response::from_parts(parts, Body::from_stream(stream))
}

fn finalize_response(app: &App, mut response: Response, policy: ResponsePolicy) -> Response {
    if policy.remote_contract
        && response.status().is_client_error()
        && response.extensions().get::<Diagnostic>().is_none()
    {
        let status = response.status();
        let allow = response.headers().get(header::ALLOW).cloned();
        response = if policy.migration_control {
            problem(status, "migration-invalid", "Unsupported migration request")
        } else {
            problem(
                status,
                "remote-invalid",
                "Unsupported remote access request",
            )
        };
        if let Some(allow) = allow {
            response.headers_mut().insert(header::ALLOW, allow);
        }
    }
    if !policy.storage_request {
        record_problem(app, &response);
    }
    let h = response.headers_mut();
    if policy.managed || !policy.public || !policy.path_is_immutable_asset {
        h.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    } else {
        h.entry(header::CACHE_CONTROL)
            .or_insert("no-store".parse().unwrap());
    }
    h.insert("x-content-type-options", "nosniff".parse().unwrap());
    h.insert("referrer-policy", "no-referrer".parse().unwrap());
    h.insert("x-frame-options", "DENY".parse().unwrap());
    h.entry("content-security-policy")
        .or_insert(content_security_policy(None, None));
    response
}

pub(super) fn routes() -> Router<App> {
    Router::new().route(
        "/_deck2/remote-probe/{id}",
        get(crate::remote_access::http::probe),
    )
}
