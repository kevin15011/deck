//! Per-attempt MCP transport. A fresh secret and listener are owned by one live
//! native attempt; history can neither mint nor reactivate its authority.
use crate::server::App;
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::post,
};
use deck2_shared::Mode;
use serde_json::{Value, json};
use std::sync::{Arc, Weak};

mod coordination;
mod inventory;
mod forge;
mod project_tools;
mod inspection;
mod relay;

use coordination::{call_store_tool, guide_task, start_delegate, wait};
use inventory::scoped_tools;
// Native policy covers the exact operations the authenticated server may publish.
pub(crate) fn tools(member: bool) -> Value {
    let mut tools = inventory::tools(member);
    if !member {
        tools.as_array_mut().unwrap().extend(forge::inventory());
    }
    tools
}
use project_tools::{inspect_git, preview_call, share_image};
pub(crate) use relay::action_view;
use relay::{ClaudeRelay, approve, relay_approval};

struct Scope {
    app: Weak<crate::server::Inner>,
    token: String,
    root: String,
    attempt: String,
    session: String,
    member_task: Option<String>,
    delegate_roles: Option<Vec<String>>,
    agy: bool,
    member_project: Option<deck2_shared::ProjectBinding>,
    role: std::sync::Mutex<Option<crate::session_roles::Role>>,
    codebase: crate::session_freshness::Slot,
}
pub struct Bridge {
    pub config: Value,
    scope: Arc<Scope>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Bridge {
    fn drop(&mut self) {
        if let Some(app) = self.scope.app.upgrade() {
            let mut credentials = app.session_credentials.lock().unwrap();
            let key = self.scope.key();
            if credentials.get(&key) == Some(&self.scope.token) {
                credentials.remove(&key);
            }
        }
        self.task.abort();
    }
}
impl Scope {
    fn key(&self) -> String {
        match &self.member_task {
            Some(task) => format!("member:{task}:{}", self.attempt),
            None => format!("lead:{}", self.root),
        }
    }
}
impl Bridge {
    pub(crate) fn codebase(&self) -> crate::session_freshness::Slot {
        self.scope.codebase.clone()
    }
    /// Only the live host-owned bridge can qualify a redundant native prompt.
    /// This does not authorize an operation: handlers recheck authority and
    /// validate targets, dependencies, limits and idempotency at the effect.
    pub(crate) fn coordination_permitted(&self, name: &str, args: &Value) -> bool {
        if !coordination_tool(self.scope.member_task.is_some(), name) {
            return false;
        }
        let Some(inner) = self.scope.app.upgrade() else {
            return false;
        };
        let app = App::from_inner(inner);
        let store = app.store.lock().unwrap();
        if !app.persistence_available()
            || app
                .shutdown_requested
                .load(std::sync::atomic::Ordering::SeqCst)
            || !live(&self.scope, &store)
        {
            return false;
        }
        if forge::NAMES.contains(&name) {
            drop(store);
            return forge::offered(&self.scope);
        }
        if name != "deck_delegate" {
            return true;
        }
        let Some(role) = args["agent"].as_str() else {
            return false;
        };
        let role = role.trim_start_matches("deck-");
        role != "lead"
            && crate::session_contract::MEMBERS.contains(&role)
            && store
                .get(&self.scope.root)
                .ok()
                .flatten()
                .and_then(|receipt| receipt.configuration)
                .and_then(|config| config.session_contract)
                .is_some_and(|contract| contract.members.contains_key(role))
    }
    pub(crate) fn inventory(&self) -> Value {
        scoped_tools(&self.scope)
    }
    pub(crate) async fn approve_claude_bash(
        &self,
        app: &App,
        project: &deck2_shared::ProjectBinding,
        args: &Value,
    ) -> Result<(), String> {
        self.approve_bash(app, args, ClaudeRelay::Bash(project)).await
    }
    pub(crate) async fn approve_bash_once(
        &self,
        app: &App,
        project: &deck2_shared::ProjectBinding,
        args: &Value,
    ) -> Result<(), String> {
        self.approve_bash(app, args, ClaudeRelay::BashOnce(project)).await
    }
    async fn approve_bash(&self, app: &App, args: &Value, relay: ClaudeRelay<'_>) -> Result<(), String> {
        let reply = relay_approval(&self.scope, app, args, relay).await
            .map_err(|_| "Deck could not record or deliver the Bash permission for this project and attempt")?;
        if reply["behavior"] == "allow" {
            return Ok(());
        }
        Err(reply["message"]
            .as_str()
            .unwrap_or("Bash permission was denied")
            .into())
    }
    pub(crate) async fn approve_claude_mcp(
        &self,
        app: &App,
        args: &Value,
        project: Option<&deck2_shared::ProjectBinding>,
    ) -> Result<(), String> {
        if !args["tool_name"]
            .as_str()
            .is_some_and(crate::permission_bounds::claude_mcp_tool)
        {
            return Err("Invalid user MCP tool name".into());
        }
        let reply = relay_approval(&self.scope, app, args, ClaudeRelay::Mcp(project)).await?;
        if reply["behavior"] == "allow" {
            return Ok(());
        }
        Err(reply["message"]
            .as_str()
            .unwrap_or("MCP permission was denied")
            .into())
    }
    pub fn set_role(&self, role: crate::session_roles::Role) {
        *self.scope.role.lock().unwrap() = Some(role);
    }
    pub async fn start(app: &App, root: &str) -> Result<Self, String> {
        let receipt = app.receipt(root)?;
        if receipt.mode != Mode::SessionV1 {
            return Err("Session MCP requires connected admission".into());
        }
        let delegate_roles = receipt
            .configuration
            .as_ref()
            .and_then(|snapshot| snapshot.session_contract.as_ref())
            .filter(|contract| {
                contract.members.get("lead").is_some_and(|lead| {
                    matches!(
                        lead.runner_id.as_str(),
                        "codex" | crate::claude::RUNNER | crate::agy::RUNNER
                    )
                })
            })
            .map(|contract| {
                crate::session_contract::configured_member_ids(contract)
                    .map(str::to_owned)
                    .collect()
            });
        let agy = receipt
            .configuration
            .as_ref()
            .and_then(|snapshot| snapshot.native.as_ref())
            .is_some_and(|native| native.runner == deck2_shared::NativeRunner::Agy);
        let scope = Arc::new(Scope {
            app: Arc::downgrade(&app.inner),
            token: crate::server::secret(),
            root: root.into(),
            attempt: receipt.attempt,
            session: receipt.session,
            member_task: None,
            delegate_roles,
            agy,
            member_project: None,
            role: std::sync::Mutex::new(None),
            codebase: Default::default(),
        });
        Self::bind(scope).await
    }
    pub async fn start_member(app: &App, task: &str, attempt: &str) -> Result<Self, String> {
        let (t, root, member_project, agy) = {
            let store = app.store.lock().unwrap();
            let t = store.task(task)?;
            let a = t
                .attempts
                .iter()
                .find(|a| a.id == attempt)
                .ok_or("Member attempt missing")?;
            let runner = a
                .configuration
                .as_ref()
                .and_then(|s| s.native.as_ref())
                .map(|n| n.runner);
            let agy = runner == Some(deck2_shared::NativeRunner::Agy);
            let project = a
                .configuration
                .as_ref()
                .map(|snapshot| &snapshot.project)
                .filter(|project| store.trusted_project(&project.root).unwrap_or(false))
                .map(|_| store.live_project(&t.session))
                .transpose()?;
            let root = t.authority_root(a).to_owned();
            (t, root, project, agy)
        };
        let scope = Arc::new(Scope {
            app: Arc::downgrade(&app.inner),
            token: crate::server::secret(),
            root,
            attempt: attempt.into(),
            session: t.session,
            member_task: Some(task.into()),
            delegate_roles: None,
            agy,
            member_project,
            role: std::sync::Mutex::new(None),
            codebase: Default::default(),
        });
        Self::bind(scope).await
    }
    async fn bind(scope: Arc<Scope>) -> Result<Self, String> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|_| "Cannot bind attempt MCP")?;
        let url = format!(
            "http://{}/mcp",
            listener
                .local_addr()
                .map_err(|_| "MCP address unavailable")?
        );
        let config = json!({"enabled":true,"url":url,"http_headers":{"Authorization":format!("Bearer {}",scope.token)}});
        if let Some(app) = scope.app.upgrade() {
            app.session_credentials
                .lock()
                .unwrap()
                .insert(scope.key(), scope.token.clone());
        }
        let router = Router::new()
            .route("/mcp", post(handle))
            .route("/codebase", post(handle))
            .layer(axum::extract::DefaultBodyLimit::max(65536))
            .with_state(scope.clone());
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Ok(Self {
            config,
            scope,
            task,
        })
    }
}
/// Intrinsic coordination, never a server-name/prefix trust rule. Result
/// integration records report treatment only; it cannot merge or execute code.
/// The relay only asks the user: approving its invocation grants no effect.
pub(crate) fn coordination_tool(member: bool, name: &str) -> bool {
    if !member && forge::NAMES.contains(&name) {
        return true;
    }
    matches!(
        name,
        "deck_session_history" | "deck_task_result" | "deck_approve"
    ) || !member
        && matches!(
            name,
            "deck_delegate"
                | "deck_task_list"
                | "deck_share_image"
                | "deck_task_wait"
                | "deck_task_cancel"
                | "deck_task_integrate"
                | "deck_task_guide"
        )
}
fn live(scope: &Scope, store: &crate::Store) -> bool {
    if store.execution_project(&scope.session).is_err() {
        return false;
    }
    if scope
        .role
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|role| role.verify().is_err())
    {
        return false;
    }
    if scope.app.upgrade().is_none_or(|app| {
        app.session_credentials.lock().unwrap().get(&scope.key()) != Some(&scope.token)
    }) {
        return false;
    }
    let Some(receipt) = store.get(&scope.root).ok().flatten() else {
        return false;
    };
    if !current_authority(scope, store, &receipt) {
        return false;
    }
    match &scope.member_task {
        Some(task) => member_is_active(scope, store, task),
        None => receipt.attempt == scope.attempt && receipt.phase.active(),
    }
}

fn member_is_active(scope: &Scope, store: &crate::Store, task: &str) -> bool {
    store.task(task).is_ok_and(|task| {
        task.session == scope.session
            && task.attempts.iter().any(|attempt| {
                #[cfg(target_os = "macos")]
                if scope.agy && !store.execution_project(&task.session).is_ok_and(|project| {
                    crate::agy::member::binding_current(store, &project, attempt)
                }) {
                    return false;
                }
                attempt.id == scope.attempt
                    && attempt.phase.active()
                    && !attempt.cancel_requested
                    && task.authority_root(attempt) == scope.root
            })
    })
}

fn current_authority(scope: &Scope, store: &crate::Store, receipt: &deck2_shared::Receipt) -> bool {
    let current = store
        .session_by_id(&scope.session)
        .ok()
        .and_then(|session| session.contract);
    let admitted = receipt
        .configuration
        .as_ref()
        .and_then(|config| config.session_contract.as_ref());
    receipt.session == scope.session
        && !receipt.cancel_requested
        && current.as_ref().zip(admitted).is_some_and(|(now, then)| {
            (!scope.agy || now.revision == then.revision)
                && now.lead_task == then.lead_task
                && now.generation == then.generation
                && now.grants_revoked_at <= then.grants_revoked_at
        })
}

async fn handle(
    State(scope): State<Arc<Scope>>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    Json(request): Json<Value>,
) -> (StatusCode, Json<Value>) {
    if headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        != Some(format!("Bearer {}", scope.token).as_str())
    {
        return (StatusCode::UNAUTHORIZED, Json(json!({})));
    }
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let Some(inner) = scope.app.upgrade() else {
        return (StatusCode::FORBIDDEN, Json(json!({})));
    };
    let app = App::from_inner(inner);
    if !request_authority(&scope, &app) {
        return revoked();
    }
    if id.is_null() {
        return (StatusCode::ACCEPTED, Json(json!({})));
    }
    if uri.path() == "/codebase" {
        return codebase_request(&scope, &app, &request, id).await;
    }
    let result = session_request(&scope, &app, &request, &id).await;
    (StatusCode::OK, Json(rpc_response(id, result, -32601)))
}

fn request_authority(scope: &Scope, app: &App) -> bool {
    app.persistence_available()
        && !app
            .shutdown_requested
            .load(std::sync::atomic::Ordering::SeqCst)
        && live(scope, &app.store.lock().unwrap())
}

fn revoked() -> (StatusCode, Json<Value>) {
    (
        StatusCode::FORBIDDEN,
        Json(json!({"error":"Attempt authority revoked"})),
    )
}

fn rpc_response(id: Value, result: Result<Value, String>, error_code: i64) -> Value {
    match result {
        Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
        Err(message) => {
            json!({"jsonrpc":"2.0","id":id,"error":{"code":error_code,"message":message}})
        }
    }
}

async fn codebase_request(
    scope: &Arc<Scope>,
    app: &App,
    request: &Value,
    id: Value,
) -> (StatusCode, Json<Value>) {
    let binding = scope.codebase.lock().unwrap().clone();
    let result = match binding {
        Some(binding) => {
            let scope = Arc::clone(scope);
            binding
                .request_authorized(
                    request,
                    Some(Arc::new(move || {
                        scope
                            .app
                            .upgrade()
                            .is_some_and(|inner| request_authority(&scope, &App::from_inner(inner)))
                    })),
                )
                .await
        }
        None => Err("Managed codebase binding unavailable".into()),
    };
    if !live(scope, &app.store.lock().unwrap()) {
        return revoked();
    }
    let result =
        result.map_err(|_| "Managed codebase unavailable; use exact source fallback".into());
    (StatusCode::OK, Json(rpc_response(id, result, -32000)))
}

async fn session_request(
    scope: &Arc<Scope>,
    app: &App,
    request: &Value,
    id: &Value,
) -> Result<Value, String> {
    let params = &request["params"];
    match request["method"].as_str() {
        Some("server/discover" | "ping") => Ok(json!({})),
        Some("initialize") => {
            let protocol = match params["protocolVersion"].as_str() {
                Some("2025-11-25") => "2025-11-25",
                _ => "2025-03-26",
            };
            Ok(
                json!({"protocolVersion":protocol,"capabilities":{"tools":{}},"serverInfo":{"name":"deck-session","version":"1"}}),
            )
        }
        Some("tools/list") => Ok(json!({"tools":scoped_tools(scope)})),
        Some("tools/call") => call_tool(scope, app, params, id).await,
        _ => Err("Unsupported MCP method".into()),
    }
}

async fn call_tool(
    scope: &Arc<Scope>,
    app: &App,
    params: &Value,
    id: &Value,
) -> Result<Value, String> {
    let name = params["name"].as_str().unwrap_or_default();
    if !scoped_tools(scope)
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| tool["name"] == name)
    {
        return Err("Unknown or unadvertised session tool".into());
    }
    let args = &params["arguments"];
    let result = match name {
        name if forge::NAMES.contains(&name) => forge::call(scope, name, args).await,
        "deck_task_wait" => wait(scope, app, args).await,
        "deck_share_image" => share_image(scope, app, args).await,
        "deck_git_inspect" => inspect_git(scope, app, args).await,
        "deck_project_inspect" => inspection::run(scope, app, args).await,
        "deck_preview_expose" | "deck_preview_list" | "deck_preview_stop" => {
            preview_call(Arc::clone(scope), app, name, args).await
        }
        "deck_task_guide" => guide_task(scope, app, args).await,
        "deck_approve" => approve(scope, app, args).await,
        _ => call_store_tool(scope, app, name, args, id),
    };
    if name == "deck_delegate"
        && let Ok(value) = &result
    {
        start_delegate(app, value);
    }
    if name == "deck_task_cancel" {
        app.pump_queue();
    }
    let (text, is_error) = match result {
        Ok(value) => (value.to_string(), false),
        Err(error) => (error, true),
    };
    Ok(json!({"content":[{"type":"text","text":text}],"isError":is_error}))
}

fn load_skill(s: &Scope, app: &App, store: &crate::Store, args: &Value) -> Result<Value, String> {
    let value = crate::session_skills::call("deck_skill_load", args)?;
    record_skill_delivery(s, app, store, &value)?;
    Ok(value)
}

fn record_skill_delivery(
    s: &Scope,
    app: &App,
    store: &crate::Store,
    value: &Value,
) -> Result<(), String> {
    let task = s.member_task.as_ref().unwrap_or(&s.root);
    let kind = crate::session_skills::delivery_key(
        value["skill"].as_str().unwrap(),
        value["resource"].as_str().unwrap(),
        value["sha256"].as_str().unwrap(),
    );
    let evidence = json!({"skill":value["skill"],"resource":value["resource"],"source":value["source"],"sha256":value["sha256"],"bytes":value["bytes"],"version":value["version"],"delivery":"live scoped tool result; compliance unproven"});
    let inserted = store.conn.execute(
        "INSERT INTO session_events(session,task,attempt,kind,body) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(task,attempt,kind) DO NOTHING",
        rusqlite::params![s.session, task, s.attempt, kind, evidence.to_string()],
    ).map_err(|_| "Cannot persist instruction delivery")?;
    if inserted != 0 {
        app.workspace_updates.notify();
    }
    Ok(())
}

pub async fn close_codebase() {
    crate::session_freshness::close().await;
}
#[cfg(test)]
pub(crate) mod tests;
