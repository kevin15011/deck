//! Permission relay admission, revocation, and native response delivery.
use super::{Scope, live};
use crate::server::App;
use deck2_shared::Phase;
use serde_json::{Value, json};

struct PendingRelay {
    app: App,
    root: String,
    id: String,
}
impl Drop for PendingRelay {
    fn drop(&mut self) {
        let _ = self.app.change(&self.root, |r| {
            if let Some(d) = r.decisions.iter_mut().find(|d| d.id == self.id)
                && matches!(
                    d.state,
                    deck2_shared::DecisionState::Pending | deck2_shared::DecisionState::Responded
                )
            {
                d.state = deck2_shared::DecisionState::Invalidated;
                d.detail = "Permission relay closed before release".into();
            }
        });
    }
}
pub(super) async fn approve(s: &Scope, app: &App, args: &Value) -> Result<Value, String> {
    relay_approval(s, app, args, ClaudeRelay::General).await
}

pub(super) enum ClaudeRelay<'a> {
    General,
    Bash(&'a deck2_shared::ProjectBinding),
    BashOnce(&'a deck2_shared::ProjectBinding),
    Mcp(Option<&'a deck2_shared::ProjectBinding>),
}

pub(super) async fn relay_approval(
    s: &Scope,
    app: &App,
    args: &Value,
    adapter: ClaudeRelay<'_>,
) -> Result<Value, String> {
    let bash_project = validate_relay_request(args, &adapter)?;
    let trusted_project = match adapter {
        ClaudeRelay::Bash(project) | ClaudeRelay::BashOnce(project) => Some(project),
        ClaudeRelay::Mcp(project) if s.member_task.is_none() => project,
        _ => None,
    };
    let authority = RelayAuthority {
        scope: s,
        trusted_project,
        once: matches!(adapter, ClaudeRelay::BashOnce(_)),
        claude_lead: !matches!(adapter, ClaudeRelay::General) && s.member_task.is_none(),
    };
    let id = match admit_relay_decision(&authority, app, args, bash_project)? {
        AdmittedRelay::Immediate(response) => return Ok(response),
        AdmittedRelay::Pending(id) => id,
    };
    // Install the cancellation guard as soon as the admission lock is released.
    let _pending = PendingRelay {
        app: app.clone(),
        root: s.root.clone(),
        id: id.clone(),
    };
    poll_relay_decision(&authority, app, args, &id).await
}

enum AdmittedRelay {
    Immediate(Value),
    Pending(String),
}

struct RelayAuthority<'a> {
    scope: &'a Scope,
    trusted_project: Option<&'a deck2_shared::ProjectBinding>,
    claude_lead: bool,
    once: bool,
}

impl RelayAuthority<'_> {
    fn available(&self, app: &App, store: &crate::Store) -> bool {
        self.live(store)
            && app.persistence_available()
            && !app
                .shutdown_requested
                .load(std::sync::atomic::Ordering::SeqCst)
    }

    fn lead_permission_current(
        &self,
        store: &crate::Store,
        root: &deck2_shared::Receipt,
    ) -> Result<bool, String> {
        if self.claude_lead {
            crate::claude::approval::lead_permission_current(store, root)
        } else {
            Ok(true)
        }
    }

    fn live(&self, store: &crate::Store) -> bool {
        live(self.scope, store)
            && self.trusted_project.is_none_or(|project| {
                store
                    .execution_project(&self.scope.session)
                    .is_ok_and(|current| current == *project)
                    && store.trusted_project(&project.root).unwrap_or(false)
            })
    }
}

fn validate_relay_request<'a>(
    args: &Value,
    adapter: &ClaudeRelay<'a>,
) -> Result<Option<&'a deck2_shared::ProjectBinding>, String> {
    let bash_project = match adapter {
        ClaudeRelay::Bash(project) | ClaudeRelay::BashOnce(project) => Some(*project),
        _ => None,
    };
    // ACP tool IDs must survive the native Bash relay intact for replay checks.
    let item_limit = if bash_project.is_some() && args["tool_name"] == "Bash" {
        crate::agy::TOOL_CALL_ID_LIMIT
    } else {
        128
    };
    validate_relay_input(args, item_limit)?;
    if args["tool_name"] == "Bash" && bash_project.is_none() {
        return Err("Bash requires the native Claude permission adapter".into());
    }
    Ok(bash_project)
}

fn validate_relay_input(args: &Value, item_limit: usize) -> Result<(), String> {
    if !crate::session_decisions::keys(args, &["tool_name", "input", "tool_use_id"])
        || !crate::session_decisions::text(&args["tool_name"], 128)
        || !args["input"].is_object()
        || args["input"].to_string().len() > 16384
        || args
            .get("tool_use_id")
            .is_some_and(|v| !crate::session_decisions::text(v, item_limit))
    {
        return Err("Invalid permission relay request".into());
    }
    Ok(())
}

fn resolve_relay_caller(
    store: &crate::Store,
    s: &Scope,
    root: &deck2_shared::Receipt,
) -> Result<deck2_shared::Receipt, String> {
    let mut caller = root.clone();
    if let Some(task) = &s.member_task {
        let t = store.task(task)?;
        let a = t
            .attempts
            .iter()
            .find(|a| a.id == s.attempt && a.phase == Phase::Running && !a.cancel_requested)
            .ok_or("Member inactive")?;
        caller.attempt = a.id.clone();
        caller.generation = a.generation.clone();
        caller.thread = a.native_session.clone();
        caller.turn = a.native_message.clone();
        caller.phase = Phase::Running;
    }
    Ok(caller)
}

fn parse_relay_questions(input: &Value) -> Result<Vec<deck2_shared::Question>, String> {
    let questions = input["questions"]
        .as_array()
        .filter(|v| !v.is_empty() && v.len() <= 8)
        .ok_or("Invalid question request")?;
    let mut parsed_questions = Vec::with_capacity(questions.len());
    for (i, q) in questions.iter().enumerate() {
        if !crate::session_decisions::text(&q["question"], 2000)
            || q.get("header")
                .is_some_and(|v| v.as_str().is_none_or(|s| s.len() > 120))
            || q.get("multiSelect").is_some_and(|v| !v.is_boolean())
        {
            return Err("Invalid question".into());
        }
        parsed_questions.push(deck2_shared::Question {
            id: format!("q{}", i + 1),
            question: q["question"].as_str().unwrap().into(),
            header: q["header"].as_str().unwrap_or("").into(),
            options: parse_relay_options(q)?,
            multiple: q["multiSelect"] == true,
        });
    }
    Ok(parsed_questions)
}

fn parse_relay_options(q: &Value) -> Result<Vec<deck2_shared::QuestionOption>, String> {
    let options = q["options"]
        .as_array()
        .filter(|v| v.len() <= 12)
        .ok_or("Invalid question options")?;
    let mut parsed = vec![];
    for o in options {
        if !crate::session_decisions::text(&o["label"], 200)
            || o.get("description")
                .is_some_and(|v| v.as_str().is_none_or(|s| s.len() > 1000))
        {
            return Err("Invalid question option".into());
        }
        parsed.push(deck2_shared::QuestionOption {
            label: o["label"].as_str().unwrap().into(),
            description: o["description"].as_str().unwrap_or("").into(),
        });
    }
    Ok(parsed)
}

fn admit_relay_decision(
    authority: &RelayAuthority<'_>,
    app: &App,
    args: &Value,
    bash_project: Option<&deck2_shared::ProjectBinding>,
) -> Result<AdmittedRelay, String> {
    let s = authority.scope;
    let mut store = app.store.lock().map_err(|_| "State lock failed")?;
    if !authority.available(app, &store) {
        return Err("Relay authority revoked".into());
    }
    let mut root = store.get(&s.root)?.ok_or("Origin missing")?;
    if !authority.lead_permission_current(&store, &root)? {
        return Err("Claude Lead permission authority revoked".into());
    }
    let caller = resolve_relay_caller(&store, s, &root)?;
    let thread = caller.thread.as_deref().ok_or("Native thread missing")?;
    let turn = caller.turn.as_deref().ok_or("Native turn missing")?;
    let request = uuid::Uuid::new_v4().to_string();
    let item = args["tool_use_id"].as_str().unwrap_or_default();
    if let Some(project) = bash_project
        && bash_reusable(&caller, project, item, &args["input"])?
        && !authority.once
    {
        return Ok(AdmittedRelay::Immediate(json!({"behavior":"allow"})));
    }
    if crate::native_approval::at_capacity(&root) {
        return Ok(AdmittedRelay::Immediate(
            json!({"behavior":"deny","message":crate::native_approval::CAPACITY_DENIAL}),
        ));
    }
    let mut d = relay_decision(
        s,
        &caller,
        args,
        &request,
        thread,
        turn,
        bash_project.map(|_| item),
    )?;
    if authority.once {
        d.native.as_mut().unwrap().identity = None;
    }
    bind_relay_permission(&mut store, &mut d)?;
    let id = d.id.clone();
    root.decisions.push(d);
    store.save(&mut root)?;
    Ok(AdmittedRelay::Pending(id))
}

fn bind_relay_permission(
    store: &mut crate::Store,
    d: &mut deck2_shared::Decision,
) -> Result<(), String> {
    use deck2_shared::{DecisionResponse, DecisionState};
    store.bind_permission(d)?;
    if d.questions.is_empty() && store.reuse_permission(d)? {
        d.state = DecisionState::Responded;
        d.resolution = Some(deck2_shared::Resolve {
            api: deck2_shared::API,
            command_id: uuid::Uuid::new_v4().to_string(),
            expected_revision: d.revision,
            response: DecisionResponse::AllowOnce,
        });
    }
    Ok(())
}

fn bash_reusable(
    caller: &deck2_shared::Receipt,
    project: &deck2_shared::ProjectBinding,
    item: &str,
    input: &Value,
) -> Result<bool, String> {
    if caller
        .decisions
        .iter()
        .any(|d| d.attempt == caller.attempt && d.generation == caller.generation && d.item == item)
    {
        return Err("Duplicate Claude Bash request".into());
    }
    let root = std::path::Path::new(&project.root);
    if caller.phase != Phase::Running {
        return Err("Claude Bash attempt inactive".into());
    }
    if ["BypassSandbox", "IsDaemon"]
        .iter()
        .any(|flag| input.get(*flag).is_some())
    {
        return Ok(false);
    }
    Ok(input["command"].as_str().is_some_and(|command| {
        !crate::permission_bounds::claude_bash_requires_fresh_review(command, root)
            && crate::permission_bounds::bash_reusable(command, root, root)
    }))
}

fn relay_decision(
    s: &Scope,
    caller: &deck2_shared::Receipt,
    args: &Value,
    request: &str,
    thread: &str,
    turn: &str,
    bash_item: Option<&str>,
) -> Result<deck2_shared::Decision, String> {
    let mut value = json!({"id":request,"method":"mcpServer/elicitation/request","params":{"threadId":thread,"turnId":turn,"serverName":"deck-relay","toolName":args["tool_name"],"mode":"form","requestedSchema":{"type":"object","properties":{}},"_meta":{"codex_approval_kind":"mcp_tool_call","tool_params":args["input"]},"toolUseId":args["tool_use_id"]}});
    if let Some(item) = bash_item {
        value["params"]["itemId"] = json!(item);
    }
    let mut d =
        crate::session_contract::native_decision(caller, &caller.generation, thread, turn, &value)?;
    d.task = s.member_task.clone();
    let native = d.native.as_mut().unwrap();
    native.method = "deck/approve".into();
    native.transport = Some(deck2_shared::NativeTransport::DeckMcp);
    native.summary = format!(
        "Permission request: {}",
        args["tool_name"].as_str().unwrap()
    );
    // Every relay keeps the material its session scope is built from. Bash
    // with visible protected Git gets no scope (fresh_command_required) and
    // therefore needs a fresh decision.
    native.identity = if args["tool_name"] == "AskUserQuestion" {
        d.questions = parse_relay_questions(&args["input"])?;
        None
    } else {
        Some(json!({"relay":args["tool_name"],"input":args["input"]}).to_string())
    };
    Ok(d)
}

async fn poll_relay_decision(
    authority: &RelayAuthority<'_>,
    app: &App,
    args: &Value,
    id: &str,
) -> Result<Value, String> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15 * 60);
    loop {
        if let Some(response) = check_relay_decision(authority, app, args, id, deadline)? {
            return Ok(response);
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

fn check_relay_decision(
    authority: &RelayAuthority<'_>,
    app: &App,
    args: &Value,
    id: &str,
    deadline: tokio::time::Instant,
) -> Result<Option<Value>, String> {
    use deck2_shared::DecisionState;
    let s = authority.scope;
    let mut store = app.store.lock().map_err(|_| "State lock failed")?;
    if !authority.available(app, &store) {
        return Ok(Some(
            json!({"behavior":"deny","message":"Attempt authority revoked"}),
        ));
    }
    store.reconsider_permission(&s.root, id)?;
    let r = store.get(&s.root)?.ok_or("Origin missing")?;
    if !authority.lead_permission_current(&store, &r)? {
        return Ok(Some(
            json!({"behavior":"deny","message":"Attempt authority revoked"}),
        ));
    }
    let d = r
        .decisions
        .iter()
        .find(|d| d.id == id)
        .ok_or("Request missing")?;
    if d.state == DecisionState::Invalidated
        || (args["tool_name"] != "AskUserQuestion" && tokio::time::Instant::now() >= deadline)
    {
        return Ok(Some(
            json!({"behavior":"deny","message":"Request revoked or timed out"}),
        ));
    }
    if d.state != DecisionState::Responded {
        return Ok(None);
    }
    let result = if let Some(task) = &s.member_task {
        store.authorize_member_response(&s.root, id, task, &s.attempt)?
    } else {
        store.authorize_response(&s.root, id, &r.generation)?
    };
    let Some(d) = result else {
        return Ok(None);
    };
    deliver_relay_response(&mut store, &s.root, id, &d, &args["input"]).map(Some)
}

fn deliver_relay_response(
    store: &mut crate::Store,
    root: &str,
    id: &str,
    decision: &deck2_shared::Decision,
    input: &Value,
) -> Result<Value, String> {
    use deck2_shared::{DecisionResponse, DecisionState};
    let response = &decision
        .resolution
        .as_ref()
        .ok_or("Response missing")?
        .response;
    let allow = matches!(
        response,
        DecisionResponse::AllowOnce | DecisionResponse::AllowSession
    );
    let mut receipt = store.get(root)?.ok_or("Origin missing")?;
    let record = receipt
        .decisions
        .iter_mut()
        .find(|decision| decision.id == id)
        .ok_or("Request missing")?;
    record.state = DecisionState::Delivered;
    record.delivered_ms = Some(crate::now());
    record.grant_consumed = allow;
    record.detail =
        "Permission reply returned to the exact requester; effect outcome is not certified".into();
    store.save(&mut receipt)?;
    Ok(match response {
        DecisionResponse::Answers(answers) => {
            format_question_answers(input, &decision.questions, answers)
        }
        _ if allow => json!({"behavior":"allow","updatedInput":input}),
        _ => json!({"behavior":"deny","message":"User denied permission"}),
    })
}

fn format_question_answers(
    input: &Value,
    questions: &[deck2_shared::Question],
    answers: &std::collections::BTreeMap<String, Vec<String>>,
) -> Value {
    let mut input = input.clone();
    let mut result = serde_json::Map::new();
    let mut reserved = questions
        .iter()
        .map(|q| q.question.clone())
        .collect::<std::collections::BTreeSet<_>>();
    for (i, q) in questions.iter().enumerate() {
        let mut key = q.question.clone();
        let mut suffix = 2;
        while result.contains_key(&key) {
            key = format!("{} ({suffix})", q.question);
            suffix += 1;
            if reserved.contains(&key) {
                key = q.question.clone();
            }
        }
        reserved.insert(key.clone());
        input["questions"][i]["question"] = json!(key);
        result.insert(key, json!(answers[&q.id].join(", ")));
    }
    input["answers"] = json!(result);
    json!({"behavior":"allow","updatedInput":input})
}

pub(crate) fn action_view(parameters: &str) -> Option<(&'static str, Value)> {
    let p: Value = serde_json::from_str(parameters).ok()?;
    let tool = crate::codex_protocol::native_tool_name(&p);
    let input = &p["_meta"]["tool_params"];
    if tool == Some("Bash") {
        let command = input["command"].as_str()?;
        if input.to_string().len() > 16_384 || crate::execution_view::sensitive_bash(command) {
            return None;
        }
        let timeout = input["timeout"].as_u64();
        let mut lines = Vec::new();
        if let Some(cwd) = input["cwd"].as_str() {
            if crate::execution_view::sensitive_bash(cwd) {
                return None;
            }
            lines.push(format!("Working directory {cwd:?}"));
        }
        let mut options = Vec::new();
        for flag in ["BypassSandbox", "IsDaemon"] {
            match input.get(flag) {
                None | Some(Value::Bool(false)) => {}
                Some(Value::Bool(true)) => options.push(flag),
                Some(_) => return None,
            }
        }
        if !options.is_empty() {
            lines.push(format!("Execution options: {}", options.join(", ")));
        }
        let display = if lines.is_empty() {
            crate::execution_view::bash_display(command)
        } else {
            format!(
                "{}\nCommand {}",
                lines.join("\n"),
                crate::execution_view::bash_display(command)
            )
        };
        return Some((
            "bash",
            json!({"tool":"Bash","command":display,"timeout":timeout}),
        ));
    }
    Some((
        "tool",
        json!({"tool":crate::codex_protocol::native_tool_name(&p),"input":p["_meta"]["tool_params"]}),
    ))
}

// Protects native Bash identities without widening the public permission relay.
#[test]
fn native_bash_tool_id_limit_is_scoped_to_the_adapter() {
    let project = deck2_shared::ProjectBinding {
        root: "/fixture".into(),
        id: "fixture".into(),
        identity: None,
    };
    let request = |tool: &str, len: usize| {
        json!({"tool_name":tool,"input":{"command":"pwd"},"tool_use_id":"t".repeat(len)})
    };
    for adapter in [ClaudeRelay::Bash(&project), ClaudeRelay::BashOnce(&project)] {
        assert!(validate_relay_request(&request("Bash", 200), &adapter).is_ok());
        assert!(validate_relay_request(&request("Bash", 201), &adapter).is_err());
        assert!(validate_relay_request(&request("other", 129), &adapter).is_err());
    }
    assert!(validate_relay_request(&request("other", 128), &ClaudeRelay::General).is_ok());
    assert!(validate_relay_request(&request("other", 129), &ClaudeRelay::General).is_err());
    assert!(validate_relay_request(&request("Bash", 128), &ClaudeRelay::General).is_err());
}

// Protects one-shot review visibility for ACP execution scope options without
// altering unflagged Bash display or accepting malformed option types.
#[test]
fn bash_action_view_displays_acp_scope_options() {
    let view = |input: Value| {
        let params = json!({"toolName":"Bash","_meta":{"tool_params":input}});
        action_view(&params.to_string())
    };
    assert_eq!(
        view(json!({"command":"pwd","timeout":1000})),
        Some(("bash", json!({"tool":"Bash","command":"\"pwd\"","timeout":1000})))
    );
    assert_eq!(
        view(json!({"command":"pwd","BypassSandbox":false,"IsDaemon":false})),
        Some(("bash", json!({"tool":"Bash","command":"\"pwd\"","timeout":Value::Null})))
    );
    assert_eq!(
        view(json!({"command":"pwd","cwd":"/project/src"})),
        Some((
            "bash",
            json!({"tool":"Bash","command":"Working directory \"/project/src\"\nCommand \"pwd\"","timeout":Value::Null})
        ))
    );
    assert_eq!(
        view(json!({"command":"pwd","BypassSandbox":true})),
        Some((
            "bash",
            json!({"tool":"Bash","command":"Execution options: BypassSandbox\nCommand \"pwd\"","timeout":Value::Null})
        ))
    );
    assert_eq!(
        view(json!({"command":"pwd","IsDaemon":true})),
        Some((
            "bash",
            json!({"tool":"Bash","command":"Execution options: IsDaemon\nCommand \"pwd\"","timeout":Value::Null})
        ))
    );
    assert_eq!(
        view(json!({"command":"pwd","cwd":"/project/src","BypassSandbox":true,"IsDaemon":true})),
        Some((
            "bash",
            json!({"tool":"Bash","command":"Working directory \"/project/src\"\nExecution options: BypassSandbox, IsDaemon\nCommand \"pwd\"","timeout":Value::Null})
        ))
    );
    for bad in [json!("true"), json!(1), Value::Null] {
        for flag in ["BypassSandbox", "IsDaemon"] {
            let mut input = json!({"command":"pwd"});
            input[flag] = bad.clone();
            assert!(view(input).is_none());
        }
    }
    assert!(view(json!({"command":"echo secret=value","BypassSandbox":true})).is_none());
}
