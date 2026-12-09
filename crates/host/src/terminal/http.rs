use super::{
    Attachment, Config, ConfigureError, Disconnect, Error, Terminal, actions::Action, pty::Size,
};
use crate::{
    API,
    remote_access::{self, direct_local, funnel},
    server::{App, problem},
    web_identity::{self, RequestAuthority},
};
use axum::{
    Extension, Json, Router,
    extract::{
        ConnectInfo, Path, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use futures_util::{Sink, SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use std::{net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::watch;
use uuid::Uuid;

type Peer = Option<Extension<ConnectInfo<SocketAddr>>>;
const FRAME: usize = 16 * 1024;

#[derive(Deserialize)]
#[serde(try_from = "String")]
struct TerminalId(Uuid);

impl TryFrom<String> for TerminalId {
    type Error = uuid::Error;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Uuid::parse_str(&value).map(Self)
    }
}

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/api/terminals/config", get(config).put(set_config))
        .route("/api/terminals", get(list).post(create))
        .route("/api/terminals/actions", get(actions).post(save_action))
        .route("/api/terminals/actions/{id}", delete(delete_action))
        .route("/api/terminals/{id}", delete(close))
        .route("/api/terminals/{id}/clear", post(clear))
        .route("/api/terminals/{id}/ws", get(upgrade))
}

fn reject(error: Error) -> Response {
    let (status, code, message) = match error {
        Error::Disabled => (
            StatusCode::FORBIDDEN,
            "terminals-disabled",
            "Enable terminals in Settings on the Deck host.",
        ),
        Error::Stopping => (
            StatusCode::CONFLICT,
            "shutting_down",
            "Deck is shutting down.",
        ),
        Error::Denied => (
            StatusCode::FORBIDDEN,
            "terminal-access-required",
            "Open Deck locally or use a paired Tailscale Serve connection.",
        ),
        Error::Missing => (
            StatusCode::NOT_FOUND,
            "terminal-missing",
            "This terminal has closed.",
        ),
        Error::Occupied => (
            StatusCode::CONFLICT,
            "terminal-occupied",
            "Another connection is using this terminal.",
        ),
        Error::Capacity => (
            StatusCode::TOO_MANY_REQUESTS,
            "terminal-capacity",
            "Deck has reached its terminal limit.",
        ),
        Error::Spawn => (
            StatusCode::BAD_REQUEST,
            "terminal-spawn",
            "Could not open a shell in this directory.",
        ),
    };
    problem(status, code, message)
}

#[derive(Clone)]
pub(crate) struct Caller {
    authority: Option<RequestAuthority>,
    device: Option<String>,
    remote: bool,
    changes: watch::Receiver<()>,
}

impl Caller {
    pub(crate) fn remote_device(&self) -> Option<&str> {
        self.device.as_deref().filter(|_| self.remote)
    }

    pub(crate) fn current(&self) -> bool {
        self.authority
            .as_ref()
            .is_none_or(RequestAuthority::current)
    }
}

pub(crate) fn caller(app: &App, headers: HeaderMap, method: &Method, peer: Peer) -> Result<Caller, Response> {
    if funnel(&headers) {
        return Err(reject(Error::Denied));
    }
    let peer = peer.map(|p| p.0.0);
    let identity = app.web_identity.lock().unwrap().identity.clone();
    let changes = identity.remote.subscribe();
    let local = direct_local(&headers, method, &app.host, peer.map(|p| p.ip())).is_some();
    let access = if local {
        if app.browser_session(&headers) && web_identity::cookie(&headers).is_none() {
            return Ok(Caller {
                authority: None,
                device: None,
                remote: false,
                changes,
            });
        }
        identity.access(&headers, peer)
    } else {
        identity.terminal_serve_access(&headers, method, peer)
    }
    .map_err(|_| reject(Error::Denied))?;
    let device = Some(access.id.clone());
    let authority = Some(RequestAuthority::new(identity, headers, peer, access));
    Ok(Caller {
        authority,
        device,
        remote: !local,
        changes,
    })
}

fn allow_config(app: &App, headers: &HeaderMap, method: &Method, peer: Peer) -> Option<PathBuf> {
    let identity = app.web_identity.lock().unwrap().identity.clone();
    remote_access::http::can_manage(app, &identity, headers, method, peer.map(|p| p.0.0))
        .then(|| identity.local_state)
        .flatten()
}

fn config_local_only() -> Response {
    problem(
        StatusCode::FORBIDDEN,
        "terminal-config-local",
        "Open Settings on the Deck host to change terminal access.",
    )
}

async fn config(State(app): State<App>, headers: HeaderMap, peer: Peer) -> Response {
    if allow_config(&app, &headers, &Method::GET, peer).is_none() {
        return config_local_only();
    }
    let state = app.terminals.0.state.lock().unwrap();
    if state.config_error {
        return problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "terminal-config",
            "Terminal settings could not be read.",
        );
    }
    Json(state.config).into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetConfig {
    enabled: bool,
    #[serde(default)]
    force: bool,
}

async fn set_config(
    State(app): State<App>,
    headers: HeaderMap,
    peer: Peer,
    Json(body): Json<SetConfig>,
) -> Response {
    let Some(dir) = allow_config(&app, &headers, &Method::PUT, peer) else {
        return config_local_only();
    };
    if let Some(response) = web_identity::effect_denied() {
        return response;
    }
    let config = Config {
        enabled: body.enabled,
    };
    match app.terminals.configure(&dir, config, body.force) {
        Ok(closing) => {
            for terminal in closing {
                terminal.wait().await;
            }
            Json(config).into_response()
        }
        Err(ConfigureError::Busy(count)) => (StatusCode::CONFLICT, Json(json!({
            "api": API, "code": "terminals_busy",
            "message": "Terminals have work in progress. Turning off web terminals will end that work.",
            "busyTerminals": count,
        }))).into_response(),
        Err(ConfigureError::Save) => problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "terminal-config",
            "Terminal settings could not be saved.",
        ),
    }
}

async fn list(State(app): State<App>, headers: HeaderMap, peer: Peer) -> Response {
    if let Err(response) = caller(&app, headers, &Method::GET, peer) {
        return response;
    }
    match app.terminals.list() {
        Ok(items) => Json(json!({ "terminals": items })).into_response(),
        Err(error) => reject(error),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Create {
    cwd: Option<PathBuf>,
    project_id: Option<String>,
    cols: Option<u16>,
    rows: Option<u16>,
    action_id: Option<TerminalId>,
}

async fn create(
    State(app): State<App>,
    headers: HeaderMap,
    peer: Peer,
    Json(body): Json<Create>,
) -> Response {
    let caller = match caller(&app, headers, &Method::POST, peer) {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    if let Err(error) = super::Manager::available(&app.terminals.0.state.lock().unwrap()) {
        return reject(error);
    }
    let project = match body
        .project_id
        .as_deref()
        .map(|id| app.project_context(id))
        .transpose()
    {
        Ok(project) => project,
        Err(_) => {
            return problem(
                StatusCode::NOT_FOUND,
                "terminal-project",
                "Select an available project.",
            );
        }
    };
    let cwd = body
        .cwd
        .filter(|_| body.action_id.is_none() || project.is_none())
        .unwrap_or_else(|| match project {
            Some(project) => PathBuf::from(project.project),
            None => std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/")),
        });
    // Accept typed absolute directories, with lookup and permission checks
    // performed by the host as the shell's user.
    let Ok(cwd) = (|| {
        if !cwd.is_absolute() {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        // Require read/search access without normalizing away non-UTF-8
        // components of the canonical directory's path.
        let path = std::fs::canonicalize(&cwd)?;
        std::fs::read_dir(&path)?;
        Ok::<_, std::io::Error>(path)
    })() else {
        return problem(
            StatusCode::BAD_REQUEST,
            "terminal-directory",
            "Enter an absolute path to a readable directory on the Deck host.",
        );
    };
    let size = Size {
        cols: body.cols.unwrap_or(Size::DEFAULT.cols),
        rows: body.rows.unwrap_or(Size::DEFAULT.rows),
    };
    if !size.valid() {
        return problem(
            StatusCode::BAD_REQUEST,
            "terminal-size",
            "Terminal dimensions must be between 1 and 500.",
        );
    }
    let authorize = || caller.current() && web_identity::admit().is_ok();
    let result = match body.action_id {
        Some(TerminalId(id)) => app.terminals.spawn(
            cwd,
            body.project_id,
            size,
            caller.device.clone(),
            Some(id),
            authorize,
        ),
        None => app
            .terminals
            .create(cwd, body.project_id, size, caller.device.clone(), authorize),
    };
    match result {
        Ok(metadata) => (StatusCode::CREATED, Json(metadata)).into_response(),
        Err(error) => reject(error),
    }
}

fn actions_unavailable() -> Response {
    problem(
        StatusCode::SERVICE_UNAVAILABLE,
        "terminal-actions",
        "Saved actions could not be read or saved.",
    )
}

async fn actions(State(app): State<App>, headers: HeaderMap, peer: Peer) -> Response {
    let caller = match caller(&app, headers, &Method::GET, peer) {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    let state = app.terminals.0.state.lock().unwrap();
    if let Err(error) = super::Manager::available(&state) {
        return reject(error);
    }
    if !caller.current() {
        return reject(Error::Denied);
    }
    if state.actions_error {
        return actions_unavailable();
    }
    Json(json!({"actions": state.actions})).into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SaveAction {
    id: Option<TerminalId>,
    name: String,
    command: String,
    project_id: Option<String>,
}

async fn save_action(
    State(app): State<App>,
    headers: HeaderMap,
    peer: Peer,
    Json(body): Json<SaveAction>,
) -> Response {
    let caller = match caller(&app, headers, &Method::POST, peer) {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    let name = body.name.trim();
    if name.is_empty()
        || name.len() > 80
        || name.chars().any(char::is_control)
        || body.command.trim().is_empty()
        || body.command.len() > 4096
        || body.command.contains('\0')
        || body
            .project_id
            .as_deref()
            .is_some_and(|id| app.project_context(id).is_err())
    {
        return problem(
            StatusCode::BAD_REQUEST,
            "terminal-action-invalid",
            "Enter a name and command for an available project or choose Global.",
        );
    }
    let action = Action {
        id: body.id.as_ref().map_or_else(Uuid::new_v4, |id| id.0),
        name: name.into(),
        command: body.command,
        project_id: body.project_id,
    };
    change_actions(&app, &caller, |items| {
        if body.id.is_some() {
            let current = items.iter_mut().find(|current| current.id == action.id)?;
            *current = action.clone();
        } else {
            items.push(action.clone());
        }
        Some(Json(action).into_response())
    })
}

async fn delete_action(
    State(app): State<App>,
    headers: HeaderMap,
    peer: Peer,
    Path(TerminalId(id)): Path<TerminalId>,
) -> Response {
    let caller = match caller(&app, headers, &Method::DELETE, peer) {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    change_actions(&app, &caller, |items| {
        let index = items.iter().position(|action| action.id == id)?;
        items.remove(index);
        Some(Json(json!({"ok": true})).into_response())
    })
}

fn change_actions(
    app: &App,
    caller: &Caller,
    change: impl FnOnce(&mut Vec<Action>) -> Option<Response>,
) -> Response {
    let dir = app
        .web_identity
        .lock()
        .unwrap()
        .identity
        .local_state
        .clone();
    let Some(dir) = dir else {
        return actions_unavailable();
    };
    let mut state = app.terminals.0.state.lock().unwrap();
    if let Err(error) = super::Manager::available(&state) {
        return reject(error);
    }
    if !caller.current() || web_identity::admit().is_err() {
        return reject(Error::Denied);
    }
    if state.actions_error {
        return actions_unavailable();
    }
    let mut items = state.actions.clone();
    let Some(response) = change(&mut items) else {
        return reject(Error::Missing);
    };
    if Action::save(&dir, &items).is_err() {
        return actions_unavailable();
    }
    state.actions = items;
    response
}

async fn close(
    State(app): State<App>,
    headers: HeaderMap,
    peer: Peer,
    Path(TerminalId(id)): Path<TerminalId>,
) -> Response {
    let caller = match caller(&app, headers, &Method::DELETE, peer) {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    match app
        .terminals
        .dismiss(id, || caller.current() && web_identity::admit().is_ok())
    {
        Ok(terminal) => {
            if let Some(terminal) = terminal {
                terminal.wait().await;
            }
            Json(json!({"ok": true})).into_response()
        }
        Err(error) => reject(error),
    }
}

async fn clear(
    State(app): State<App>,
    headers: HeaderMap,
    peer: Peer,
    Path(TerminalId(id)): Path<TerminalId>,
) -> Response {
    let caller = match caller(&app, headers, &Method::POST, peer) {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    match app
        .terminals
        .clear(id, || caller.current() && web_identity::admit().is_ok())
    {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(error) => reject(error),
    }
}

async fn upgrade(
    State(app): State<App>,
    headers: HeaderMap,
    peer: Peer,
    Path(TerminalId(id)): Path<TerminalId>,
    ws: WebSocketUpgrade,
) -> Response {
    let caller = match caller(&app, headers, &Method::GET, peer) {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    // Subscribe before checking availability so an in-flight upgrade also
    // observes a disable, even if terminals have already been re-enabled.
    let mut disabled = app.terminals.0.disabled.subscribe();
    let authorize = || caller.current() && web_identity::admit().is_ok();
    if let Err(error) = app.terminals.get(id, authorize)
        && app.terminals.replay(id, authorize).is_err()
    {
        return reject(error);
    }
    let Ok(permit) = app.terminals.0.connections.clone().try_acquire_owned() else {
        return reject(Error::Capacity);
    };
    ws.max_message_size(FRAME)
        .max_frame_size(FRAME)
        .write_buffer_size(16 * 1024)
        .max_write_buffer_size(64 * 1024)
        .on_upgrade(move |socket| async move {
            let _permit = permit;
            tokio::select! {
                biased;
                _ = disabled.changed() => (),
                _ = connected(app, id, caller, socket) => (),
            }
        })
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum Control {
    Resize { cols: u16, rows: u16 },
    Takeover,
    Attach,
}

fn control(msg: &Message) -> Option<Control> {
    match msg {
        Message::Text(text) => serde_json::from_str(text.as_str()).ok(),
        _ => None,
    }
}

fn event(value: serde_json::Value) -> Message {
    Message::Text(value.to_string().into())
}

async fn send(
    socket: &mut (impl Sink<Message, Error = axum::Error> + Unpin),
    message: Message,
) -> Result<(), ()> {
    tokio::time::timeout(Duration::from_secs(10), socket.send(message))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())
}

async fn send_disconnect(
    socket: &mut (impl Sink<Message, Error = axum::Error> + Unpin),
    reason: Disconnect,
) {
    let state = match reason {
        Disconnect::TakenOver => "taken_over",
        Disconnect::Closed => "closed",
        Disconnect::Silent => return,
    };
    let _ = tokio::time::timeout(
        Duration::from_secs(1),
        socket.send(event(json!({ "type": "status", "state": state }))),
    )
    .await;
}

async fn replay(app: &App, id: Uuid, caller: &Caller, socket: &mut WebSocket) {
    if let Ok((output, exit)) = app.terminals.replay(id, || caller.current()) {
        for bytes in output.chunks(super::CHUNK) {
            if !caller.current()
                || send(
                    socket,
                    Message::Binary(axum::body::Bytes::copy_from_slice(bytes)),
                )
                .await
                .is_err()
            {
                return;
            }
        }
        if caller.current() {
            let _ = send(socket, event(json!({"type": "exit", "status": exit}))).await;
        }
    }
}

async fn connected(app: App, id: Uuid, mut caller: Caller, mut socket: WebSocket) {
    let attach = |caller: &Caller, takeover| {
        app.terminals
            .attach(id, caller.device.clone(), takeover, || caller.current())
    };
    let (terminal, attachment) = match attach(&caller, false) {
        Ok(attachment) => attachment,
        Err(Error::Occupied) => {
            let Ok(terminal) = app.terminals.get(id, || caller.current()) else {
                replay(&app, id, &caller, &mut socket).await;
                return;
            };
            if send(
                &mut socket,
                event(json!({ "type": "status", "state": "occupied" })),
            )
            .await
            .is_err()
            {
                return;
            }
            let mut tick = tokio::time::interval(Duration::from_secs(2));
            let wait = async {
                loop {
                    tokio::select! {
                        biased;
                        _ = terminal.wait() => {
                            let reason = terminal.state.lock().unwrap().closing;
                            if reason == Some(Disconnect::Silent) {
                                replay(&app, id, &caller, &mut socket).await;
                            } else if caller.current() && reason == Some(Disconnect::Closed) {
                                send_disconnect(&mut socket, Disconnect::Closed).await;
                            }
                            return None;
                        },
                        message = socket.recv() => match message {
                            Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return None,
                            Some(Ok(message)) => match control(&message) {
                                Some(Control::Takeover) => return attach(&caller, true).ok(),
                                Some(Control::Attach) => if let Ok(next) = attach(&caller, false) { return Some(next); },
                                _ => (),
                            },
                        },
                        _ = tick.tick() => if app.terminals.get(id, || caller.current()).is_err() { return None; },
                        _ = caller.changes.changed() => if app.terminals.get(id, || caller.current()).is_err() { return None; },
                    }
                }
            };
            match tokio::time::timeout(Duration::from_secs(60), wait).await {
                Ok(Some(attachment)) => attachment,
                _ => return,
            }
        }
        Err(Error::Missing) => {
            replay(&app, id, &caller, &mut socket).await;
            return;
        }
        Err(_) => return,
    };
    attached(terminal, attachment, caller, socket).await;
}

struct Lease(Arc<Terminal>, Uuid);

impl Drop for Lease {
    fn drop(&mut self) {
        self.0.detach_lease(self.1);
    }
}

async fn attached(
    terminal: Arc<Terminal>,
    Attachment {
        id,
        mut cancelled,
        snapshot,
        mut output,
    }: Attachment,
    mut caller: Caller,
    socket: WebSocket,
) {
    let _lease = Lease(terminal.clone(), id);
    let (mut tx, mut rx) = socket.split();
    let outgoing = async {
        send(
            &mut tx,
            event(json!({ "type": "status", "state": "attached",
            "busy": terminal.metadata().is_some_and(|term| term.busy) })),
        )
        .await?;
        for bytes in snapshot.chunks(super::CHUNK) {
            send(
                &mut tx,
                Message::Binary(axum::body::Bytes::copy_from_slice(bytes)),
            )
            .await?;
        }
        while let Some(bytes) = output.recv().await {
            send(&mut tx, Message::Binary(bytes)).await?;
        }
        let exit = terminal.wait().await;
        send(&mut tx, event(json!({ "type": "exit", "status": exit }))).await
    };
    let incoming = async {
        while let Some(Ok(message)) = rx.next().await {
            match message {
                Message::Binary(bytes) => terminal.input(id, &bytes).await?,
                Message::Text(_) => {
                    if let Some(Control::Resize { cols, rows }) = control(&message) {
                        terminal.resize(id, Size { cols, rows })?;
                    }
                }
                Message::Close(_) => break,
                _ => (),
            }
        }
        Ok::<_, std::io::Error>(())
    };
    let authorization = async {
        let mut tick = tokio::time::interval(Duration::from_secs(2));
        while caller.current() {
            tokio::select! {
                _ = tick.tick() => (),
                result = caller.changes.changed() => if result.is_err() { break; },
            }
        }
    };
    let disconnected = async {
        // Let outgoing drain on natural process exit.
        if let Ok(reason) = cancelled.wait_for(Option::is_some).await {
            return reason.unwrap();
        }
        std::future::pending().await
    };
    let reason = tokio::select! {
        biased;
        reason = disconnected => Some(reason),
        _ = authorization => None,
        _ = outgoing => None,
        _ = incoming => None,
    };
    if let Some(reason) = reason.filter(|_| caller.current()) {
        send_disconnect(&mut tx, reason).await;
    }
}
