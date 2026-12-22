//! Cross-runner skill-delivery conformance harness (#40).
//!
//! Exercises two real member adapter entrypoints (`codex_member::run` and
//! `agy::member::run`) across two canonical roles (`quality` read-only and
//! `apply-fast` writable) using scripted controlled peers for named, discovered,
//! and routine tasks. These fixtures verify startup delivery, MCP exposure,
//! attempt-scoped tool responses vs workspace projection, and zero forced
//! loading; they do NOT measure autonomous model skill selection.

use crate::{Store, server::App, tasks::digest};
use deck2_shared::{API, Phase, RunnerBinding};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::process::Command;

const AGY_SUBPROCESS_TEST: &str = "skill_conformance_tests::agy_member_skill_delivery_conformance";
const ROLES: [&str; 2] = ["quality", "apply-fast"];
const NAMED_SKILL: &str = "deck-verification";
const DISCOVERED_QUERY: &str = "systematic debugging";
const DISCOVERED_SKILL: &str = "debugging-and-error-recovery";

#[derive(Clone, Copy)]
enum Case {
    Named,
    Discovered,
    Routine,
}

impl Case {
    const ALL: [Case; 3] = [Case::Named, Case::Discovered, Case::Routine];

    fn label(self) -> &'static str {
        match self {
            Case::Named => "named",
            Case::Discovered => "discovered",
            Case::Routine => "routine",
        }
    }

    fn expected_loaded(self) -> Option<&'static str> {
        match self {
            Case::Named => Some(NAMED_SKILL),
            Case::Discovered => Some(DISCOVERED_SKILL),
            Case::Routine => None,
        }
    }

    fn prompt(self, role: &str, key: &str) -> String {
        match self {
            Case::Named => format!(
                "CONFORMANCE case=named key={key} role={role} skill={NAMED_SKILL}. Load {NAMED_SKILL} and report its sha256."
            ),
            Case::Discovered => format!(
                "CONFORMANCE case=discovered key={key} role={role} query={DISCOVERED_QUERY}. Search the catalog for relevant guidance, load it, and report its name and sha256."
            ),
            Case::Routine => format!(
                "CONFORMANCE case=routine key={key} role={role}. Return a short completion note without loading extra skills."
            ),
        }
    }
}

struct Cell {
    role: &'static str,
    case: Case,
    key: String,
    task_id: String,
    attempt_id: String,
}

const CODEX_PEER: &str = r#"#!/usr/bin/env python3
"""Scripted Codex member peer for skill-delivery conformance (not an autonomous model)."""
import json, os, pathlib, re, sys, time, urllib.request

root = pathlib.Path(__file__).parent
wire = root / "peer-wire.jsonl"

if "--version" in sys.argv:
    print("codex-cli 0.166.0")
    sys.exit(0)

def out(message):
    print(json.dumps(message), flush=True)

def result(request, payload):
    out({"id": request["id"], "result": payload})

def record(entry):
    with wire.open("a", encoding="utf-8") as fh:
        fh.write(json.dumps(entry) + "\n")

def mcp(spec, method, params=None, req_id=1):
    headers = {"Content-Type": "application/json", **spec.get("http_headers", {})}
    for key, var in spec.get("env_http_headers", {}).items():
        headers[key] = os.environ[var]
    body = json.dumps({"jsonrpc": "2.0", "id": req_id, "method": method, "params": params or {}}).encode()
    req = urllib.request.Request(spec["url"], data=body, headers=headers)
    with urllib.request.urlopen(req, timeout=5) as resp:
        return json.load(resp)

def call_tool(spec, name, args, req_id):
    reply = mcp(spec, "tools/call", {"name": name, "arguments": args}, req_id)
    assert "error" not in reply, reply
    res = reply["result"]
    text = res["content"][0]["text"]
    return res["isError"], text

def wait_for(path, timeout=15.0):
    deadline = time.monotonic() + timeout
    while not path.exists():
        assert time.monotonic() < deadline, f"timed out waiting for {path}"
        time.sleep(0.01)

features = {
    sys.argv[i + 1]: flag == "--enable"
    for i, flag in enumerate(sys.argv[:-1])
    if flag in ("--disable", "--enable")
}
thread = "codex-conformance-thread"
spec = None
initialized = False
serial = 0
turn_serial = 0

for line in sys.stdin:
    v = json.loads(line)
    m = v.get("method")
    p = v.get("params", {})
    if m == "initialize":
        initialized = True
        result(v, {"userAgent": "deck2/0.166.0 (skill-conformance)"})
    elif m == "initialized":
        pass
    elif m == "account/read":
        result(v, {"account": {"type": "chatgpt"}})
    elif m == "environment/status":
        result(v, {"status": "ready"})
    elif m == "config/read":
        result(v, {"config": {"agents": {"enabled": "agents.enabled=false" not in sys.argv}, "features": features, "mcp_servers": {}, "notify": []}})
    elif m == "hooks/list":
        result(v, {"data": [{"cwd": p["cwds"][0], "hooks": [], "errors": []}]})
    elif m == "model/list":
        result(v, {"data": [{"model": "gpt-6.1-sol", "supportedReasoningEfforts": [{"reasoningEffort": "high"}]}], "nextCursor": None})
    elif m == "thread/start":
        spec = p["config"]["mcp_servers"]["deck-session"]
        tools = [t["name"] for t in mcp(spec, "tools/list", req_id=1)["result"]["tools"]]
        record({
            "kind": "startup",
            "instructions": p["developerInstructions"],
            "toolNames": tools,
            "permissions": p["permissions"],
            "approvalPolicy": p["approvalPolicy"],
        })
        result(v, {
            "thread": {"id": thread},
            "activePermissionProfile": {"id": p["permissions"]},
            "sandbox": {"type": "readOnly" if p["permissions"] == ":read-only" else "workspaceWrite", "networkAccess": False},
            "approvalPolicy": p["approvalPolicy"],
            "approvalsReviewer": "user",
            "cwd": p["cwd"],
            "model": p["model"],
            "reasoningEffort": "high",
        })
    elif m == "turn/start":
        turn_serial += 1
        turn = f"turn-{turn_serial}"
        out({"method": "turn/started", "params": {"threadId": thread, "turn": {"id": turn}}})
        result(v, {"turn": {"id": turn}})
        prompt = "\n".join(x.get("text", "") for x in p["input"])
        match = re.search(r"CONFORMANCE case=(named|discovered|routine) key=([a-z0-9-]+) role=([a-z-]+)", prompt)
        assert match, prompt
        case, key, role = match.group(1), match.group(2), match.group(3)
        calls = []
        if case == "named":
            skill = re.search(r"skill=([a-z0-9-]+)", prompt).group(1)
            serial += 1
            is_err, text = call_tool(spec, "deck_skill_load", {"skill": skill}, serial)
            assert not is_err, text
            loaded = json.loads(text)
            calls.append({"tool": "deck_skill_load", "args": {"skill": skill}, "isError": is_err, "sha256": loaded["sha256"], "delivery": loaded["delivery"]})
            report = f"CONFORMANCE_OK case=named role={role} skill={loaded['skill']} sha256={loaded['sha256']}"
        elif case == "discovered":
            query = re.search(r"query=([^\.]+)", prompt).group(1).strip()
            serial += 1
            is_err, text = call_tool(spec, "deck_skill_search", {"query": query}, serial)
            assert not is_err, text
            found = json.loads(text)
            assert found["authority"] == "candidate metadata only"
            assert all("content" not in c for c in found["candidates"]), found
            calls.append({"tool": "deck_skill_search", "isError": is_err, "candidates": [c["name"] for c in found["candidates"]]})
            (root / f"searched-{key}").write_text("ready")
            wait_for(root / f"proceed-{key}")
            # Negative boundary checks: invalid traversal resource and unknown skill ID.
            for bad_args in (
                {"skill": found["candidates"][0]["name"], "resource": "../config.toml"},
                {"skill": "nonexistent-fixture-skill"},
            ):
                serial += 1
                bad_err, bad_text = call_tool(spec, "deck_skill_load", bad_args, serial)
                assert bad_err, f"expected rejection for {bad_args}: {bad_text}"
                calls.append({"tool": "deck_skill_load", "args": bad_args, "isError": True})
            chosen = found["candidates"][0]["name"]
            serial += 1
            is_err, text = call_tool(spec, "deck_skill_load", {"skill": chosen}, serial)
            assert not is_err, text
            loaded = json.loads(text)
            calls.append({"tool": "deck_skill_load", "args": {"skill": chosen}, "isError": is_err, "sha256": loaded["sha256"], "delivery": loaded["delivery"]})
            report = f"CONFORMANCE_OK case=discovered role={role} skill={loaded['skill']} sha256={loaded['sha256']}"
        else:
            report = f"CONFORMANCE_OK case=routine role={role}"
        record({"kind": "turn", "key": key, "role": role, "case": case, "calls": calls})
        out({"method": "item/agentMessage/delta", "params": {"threadId": thread, "turnId": turn, "delta": report}})
        out({"method": "turn/completed", "params": {"threadId": thread, "turn": {"id": turn, "status": "completed"}}})
"#;

const AGY_PEER: &str = r#"#!/usr/bin/env python3
"""Scripted Agy ACP member peer for skill-delivery conformance (not an autonomous model)."""
import json, os, pathlib, re, sys, time, urllib.request

root = pathlib.Path(os.environ["HOME"])
wire = root / "peer-wire.jsonl"

if sys.argv[1:] == ["--version"]:
    print("agy 1.5.16")
    sys.exit(0)

def send(**message):
    print(json.dumps({"jsonrpc": "2.0", **message}), flush=True)

def record(entry):
    with wire.open("a", encoding="utf-8") as fh:
        fh.write(json.dumps(entry) + "\n")

def mcp(server, method, params=None, req_id=1):
    headers = {"content-type": "application/json", **{h["name"]: h["value"] for h in server["headers"]}}
    body = json.dumps({"jsonrpc": "2.0", "id": req_id, "method": method, "params": params or {}}).encode()
    req = urllib.request.Request(server["url"], data=body, headers=headers)
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with opener.open(req, timeout=5) as resp:
        return json.load(resp)

def call_tool(server, name, args, req_id):
    reply = mcp(server, "tools/call", {"name": name, "arguments": args}, req_id)
    assert "error" not in reply, reply
    res = reply["result"]
    return res["isError"], res["content"][0]["text"]

def wait_for(path, timeout=15.0):
    deadline = time.monotonic() + timeout
    while not path.exists():
        assert time.monotonic() < deadline, f"timed out waiting for {path}"
        time.sleep(0.01)

session = "agy-conformance-session"
model = "gemini-3.8-flash"
options = [
    {"id": "model", "currentValue": model, "options": [{"value": model, "name": "Gemini Flash"}]},
    {"id": "thought_level", "currentValue": "low"},
    {"id": "mode", "currentValue": "default"},
]
server = None
serial = 0

for line in sys.stdin:
    req = json.loads(line)
    m = req.get("method")
    p = req.get("params", {})
    rid = req.get("id")
    if m == "initialize":
        send(id=rid, result={
            "protocolVersion": 1,
            "agentInfo": {"version": "1.5.16"},
            "agentCapabilities": {"sessionCapabilities": {"close": {}}, "promptCapabilities": {"image": True}},
        })
    elif m == "session/new":
        server = p["mcpServers"][0]
        assert server["type"] == "http"
        assert re.fullmatch(r"deck[0-9a-f]{32}", server["name"]), server["name"]
        tools = [t["name"] for t in mcp(server, "tools/list", req_id=1)["result"]["tools"]]
        record({
            "kind": "startup",
            "instructions": p["_meta"]["antigravity"]["systemPrompt"]["append"],
            "toolNames": tools,
            "serverName": server["name"],
            "serverType": server["type"],
            "cwd": p["cwd"],
        })
        send(id=rid, result={
            "sessionId": session,
            "configOptions": options,
            "models": {"availableModels": [{"modelId": model}]},
        })
    elif m == "session/set_config_option":
        for opt in options:
            if opt["id"] == p["configId"]:
                opt["currentValue"] = p["value"]
        send(id=rid, result={"configOptions": options})
    elif m == "session/prompt":
        prompt = p["prompt"][0]["text"]
        match = re.search(r"CONFORMANCE case=(named|discovered|routine) key=([a-z0-9-]+) role=([a-z-]+)", prompt)
        assert match, prompt
        case, key, role = match.group(1), match.group(2), match.group(3)
        calls = []
        if case == "named":
            skill = re.search(r"skill=([a-z0-9-]+)", prompt).group(1)
            serial += 1
            is_err, text = call_tool(server, "deck_skill_load", {"skill": skill}, serial)
            assert not is_err, text
            loaded = json.loads(text)
            calls.append({"tool": "deck_skill_load", "args": {"skill": skill}, "isError": is_err, "sha256": loaded["sha256"], "delivery": loaded["delivery"]})
            report = f"CONFORMANCE_OK case=named role={role} skill={loaded['skill']} sha256={loaded['sha256']}"
        elif case == "discovered":
            query = re.search(r"query=([^\.]+)", prompt).group(1).strip()
            serial += 1
            is_err, text = call_tool(server, "deck_skill_search", {"query": query}, serial)
            assert not is_err, text
            found = json.loads(text)
            assert found["authority"] == "candidate metadata only"
            assert all("content" not in c for c in found["candidates"]), found
            calls.append({"tool": "deck_skill_search", "isError": is_err, "candidates": [c["name"] for c in found["candidates"]]})
            (root / f"searched-{key}").write_text("ready")
            wait_for(root / f"proceed-{key}")
            for bad_args in (
                {"skill": found["candidates"][0]["name"], "resource": "../config.toml"},
                {"skill": "nonexistent-fixture-skill"},
            ):
                serial += 1
                bad_err, bad_text = call_tool(server, "deck_skill_load", bad_args, serial)
                assert bad_err, f"expected rejection for {bad_args}: {bad_text}"
                calls.append({"tool": "deck_skill_load", "args": bad_args, "isError": True})
            chosen = found["candidates"][0]["name"]
            serial += 1
            is_err, text = call_tool(server, "deck_skill_load", {"skill": chosen}, serial)
            assert not is_err, text
            loaded = json.loads(text)
            calls.append({"tool": "deck_skill_load", "args": {"skill": chosen}, "isError": is_err, "sha256": loaded["sha256"], "delivery": loaded["delivery"]})
            report = f"CONFORMANCE_OK case=discovered role={role} skill={loaded['skill']} sha256={loaded['sha256']}"
        else:
            report = f"CONFORMANCE_OK case=routine role={role}"
        record({"kind": "turn", "key": key, "role": role, "case": case, "calls": calls})
        send(method="session/update", params={
            "sessionId": session,
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": report}},
        })
        send(id=rid, result={"stopReason": "end_turn"})
    elif m == "session/close":
        send(id=rid, result={})
"#;

/// Returns a distinctive body line from a packaged skill that does not appear
/// in the startup index, proving the skill body was not preloaded.
fn body_sentinel(skill: &str) -> String {
    let loaded = crate::session_skills::call("deck_skill_load", &json!({"skill": skill})).unwrap();
    let content = loaded["content"].as_str().unwrap();
    let index = crate::session_skills::index();
    let after_frontmatter = content
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
        .map(|(_, body)| body)
        .unwrap_or(content);
    after_frontmatter
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("## ") && line.len() >= 18 && !index.contains(line))
        .expect("packaged skill must contain a body heading absent from the index")
        .to_owned()
}

fn skill_sha(skill: &str) -> String {
    let loaded = crate::session_skills::call("deck_skill_load", &json!({"skill": skill})).unwrap();
    loaded["sha256"].as_str().unwrap().to_owned()
}

fn read_wire(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn skill_events(store: &Store, session: &str, task: &str, attempt: &str, prefix: &str) -> Vec<(String, String)> {
    let mut stmt = store
        .conn
        .prepare(
            "SELECT kind, body FROM session_events
             WHERE session=?1 AND task=?2 AND attempt=?3 AND kind LIKE ?4
             ORDER BY seq",
        )
        .unwrap();
    stmt.query_map(rusqlite::params![session, task, attempt, format!("{prefix}%")], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

fn projected_attempt(workspace: &Value, task_id: &str, attempt_id: &str) -> Value {
    workspace["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == task_id)
        .and_then(|t| t["attempts"].as_array())
        .and_then(|attempts| attempts.iter().find(|a| a["id"] == attempt_id))
        .unwrap_or_else(|| panic!("missing projected attempt {task_id}/{attempt_id}"))
        .clone()
}

async fn wait_for_marker(path: &Path) {
    tokio::time::timeout(Duration::from_secs(15), async {
        while !path.exists() {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for marker {}", path.display()));
}

fn init_session_and_root(store: &mut Store, session: &str, root_id: &str, runner: &str, model: &str, thinking: Option<&str>) {
    let mut member = json!({"runnerId": runner, "modelId": model});
    if let Some(level) = thinking {
        member["thinking"] = json!(level);
    }
    let cmd = serde_json::from_value(json!({
        "api": API,
        "id": session,
        "title": format!("{runner} skill conformance"),
        "members": {
            "lead": member,
            "quality": member,
            "apply-fast": member,
        }
    }))
    .unwrap();
    store.create_session(&cmd).unwrap();
    let submit = serde_json::from_value(json!({
        "api": API,
        "id": root_id,
        "session": session,
        "prompt": "Coordinate skill delivery conformance fixture",
        "mode": "session_v1"
    }))
    .unwrap();
    let mut receipt = store.admit(&submit).unwrap();
    receipt.phase = Phase::Running;
    receipt.generation = "conformance-gen".into();
    receipt.thread = Some("conformance-thread".into());
    receipt.turn = Some("conformance-turn".into());
    receipt.dispatch_ms = Some(crate::now());
    store.save(&mut receipt).unwrap();
}

fn verify_startup_record(runner: &str, role: &str, startup: &Value, sentinels: &[String]) {
    let instructions = startup["instructions"].as_str().unwrap();
    let packaged = crate::session_roles::Role::packaged_instructions(role).unwrap();
    let shared_base = format!("{packaged}\n\n{}", crate::member_guidance::MEMBER_POLICY);
    match runner {
        "codex" => assert!(
            instructions.starts_with(&format!("{shared_base}\n\n")),
            "{runner}/{role} startup instructions did not begin with packaged role + MEMBER_POLICY"
        ),
        "agy" => assert_eq!(
            instructions, shared_base,
            "{runner}/{role} startup instructions diverged from adapter contract"
        ),
        other => unreachable!("{other}"),
    }
    crate::session_skills::assert_single_index(instructions);
    assert!(
        instructions.contains(crate::session_skills::GUIDANCE),
        "{runner}/{role} missing skill guidance"
    );
    for sentinel in sentinels {
        assert!(
            !instructions.lines().any(|line| line.trim() == sentinel),
            "{runner}/{role} preloaded skill body sentinel {sentinel:?} at startup"
        );
    }
    let tools: Vec<&str> = startup["toolNames"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(tools.contains(&"deck_skill_search"), "{runner}/{role}: {tools:?}");
    assert!(tools.contains(&"deck_skill_load"), "{runner}/{role}: {tools:?}");
    assert!(!tools.contains(&"deck_delegate"), "{runner}/{role} must not expose deck_delegate");
    match runner {
        "codex" => {
            let expected_permissions = if role == "quality" { ":read-only" } else { ":workspace" };
            assert_eq!(startup["permissions"], expected_permissions);
        }
        "agy" => {
            assert_eq!(startup["serverType"], "http");
            let name = startup["serverName"].as_str().unwrap();
            assert!(name.starts_with("deck") && name.len() == 36, "unexpected agy alias: {name}");
        }
        other => unreachable!("{other}"),
    }
}

fn verify_cell_evidence(
    store: &Store,
    workspace: &Value,
    runner: &str,
    session: &str,
    cell: &Cell,
    turn: &Value,
    expected_shas: &HashMap<&'static str, String>,
) {
    let task = store.task(&cell.task_id).unwrap();
    let attempt = task.attempts.iter().find(|a| a.id == cell.attempt_id).unwrap();
    assert_eq!(
        attempt.phase,
        Phase::Completed,
        "{runner}/{}/{}: {}",
        cell.role,
        cell.case.label(),
        attempt.detail
    );
    let report = attempt.report.as_ref().expect("completed attempt report").text.as_str();
    let searches = skill_events(store, session, &cell.task_id, &cell.attempt_id, "instruction:search:");
    let deliveries = skill_events(store, session, &cell.task_id, &cell.attempt_id, "instruction:delivery:");
    let projected = projected_attempt(workspace, &cell.task_id, &cell.attempt_id);
    match cell.case {
        Case::Named => {
            let sha = &expected_shas[NAMED_SKILL];
            assert!(report.contains(NAMED_SKILL) && report.contains(sha), "{report}");
            assert!(searches.is_empty(), "{runner}/{} named case should not record searches", cell.role);
            assert_eq!(deliveries.len(), 1);
            assert_eq!(
                deliveries[0].0,
                crate::session_skills::delivery_key(NAMED_SKILL, "SKILL.md", sha)
            );
            assert_eq!(
                projected["skillsLoaded"],
                json!([{"name": NAMED_SKILL, "references": []}])
            );
            assert_eq!(turn["calls"].as_array().unwrap().len(), 1);
            assert_eq!(turn["calls"][0]["sha256"], sha.as_str());
        }
        Case::Discovered => {
            let sha = &expected_shas[DISCOVERED_SKILL];
            assert!(report.contains(DISCOVERED_SKILL) && report.contains(sha), "{report}");
            assert_eq!(searches.len(), 1);
            assert!(!searches[0].1.contains(DISCOVERED_QUERY));
            let search_body: Value = serde_json::from_str(&searches[0].1).unwrap();
            assert!(
                search_body["candidates"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|id| id == DISCOVERED_SKILL)
            );
            assert_eq!(deliveries.len(), 1, "rejected loads must not create deliveries");
            assert_eq!(
                deliveries[0].0,
                crate::session_skills::delivery_key(DISCOVERED_SKILL, "SKILL.md", sha)
            );
            assert_eq!(
                projected["skillsLoaded"],
                json!([{"name": DISCOVERED_SKILL, "references": []}])
            );
            let calls = turn["calls"].as_array().unwrap();
            assert_eq!(calls.len(), 4, "search + 2 rejected loads + 1 accepted load");
            assert_eq!(calls[1]["isError"], true);
            assert_eq!(calls[2]["isError"], true);
            assert_eq!(calls[3]["sha256"], sha.as_str());
        }
        Case::Routine => {
            assert!(report.contains("CONFORMANCE_OK case=routine"), "{report}");
            assert!(searches.is_empty());
            assert!(deliveries.is_empty());
            assert!(projected["skillsLoaded"].is_null(), "routine attempt must have no skillsLoaded");
            assert!(turn["calls"].as_array().unwrap().is_empty());
        }
    }
}

async fn assert_search_only_does_not_project(
    app: &App,
    dir: &Path,
    session: &str,
    cell: &Cell,
) {
    let marker = dir.join(format!("searched-{}", cell.key));
    wait_for_marker(&marker).await;
    {
        let store = app.store.lock().unwrap();
        let searches = skill_events(&store, session, &cell.task_id, &cell.attempt_id, "instruction:search:");
        let deliveries = skill_events(&store, session, &cell.task_id, &cell.attempt_id, "instruction:delivery:");
        assert_eq!(searches.len(), 1, "search must be recorded before load");
        assert!(!searches[0].1.contains(DISCOVERED_QUERY), "raw query must not be stored");
        assert!(deliveries.is_empty(), "search alone must not record delivery");
    }
    let live = crate::server::project_workspace(app).ok().unwrap();
    let projected = projected_attempt(&live, &cell.task_id, &cell.attempt_id);
    assert!(
        projected["skillsLoaded"].is_null(),
        "search alone must never project into skillsLoaded"
    );
    std::fs::write(dir.join(format!("proceed-{}", cell.key)), "go").unwrap();
}

fn verify_reopened_projection(
    db: &Path,
    project: &str,
    root_id: &str,
    session: &str,
    cells: &[Cell],
    expected_shas: &HashMap<&'static str, String>,
) {
    let store = Store::open(db, project).unwrap();
    crate::session_tasks::inspect_events(&store.conn).unwrap();
    let app = App::new(
        store,
        "127.0.0.1:32123".into(),
        "/missing".into(),
        None,
        "admin".into(),
        "recover".into(),
    );
    let reopened = crate::server::project_workspace(&app).ok().unwrap();
    let lead = reopened["receipts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == root_id)
        .unwrap();
    assert!(lead["skillsLoaded"].is_null(), "Lead receipt must stay clean");
    for cell in cells {
        let projected = projected_attempt(&reopened, &cell.task_id, &cell.attempt_id);
        match cell.case.expected_loaded() {
            Some(skill) => assert_eq!(
                projected["skillsLoaded"],
                json!([{"name": skill, "references": []}]),
                "reopened projection mismatch for {}/{}",
                cell.role,
                cell.case.label()
            ),
            None => assert!(projected["skillsLoaded"].is_null()),
        }
    }
    let store = app.store.lock().unwrap();
    for cell in cells {
        let deliveries = skill_events(&store, session, &cell.task_id, &cell.attempt_id, "instruction:delivery:");
        match cell.case.expected_loaded() {
            Some(skill) => {
                assert_eq!(deliveries.len(), 1);
                assert_eq!(
                    deliveries[0].0,
                    crate::session_skills::delivery_key(skill, "SKILL.md", &expected_shas[skill])
                );
            }
            None => assert!(deliveries.is_empty()),
        }
    }
}

fn expected_shas() -> HashMap<&'static str, String> {
    HashMap::from([
        (NAMED_SKILL, skill_sha(NAMED_SKILL)),
        (DISCOVERED_SKILL, skill_sha(DISCOVERED_SKILL)),
    ])
}

#[tokio::test]
async fn codex_member_skill_delivery_conformance() {
    let dir = tempfile::tempdir().unwrap();
    let project_dir = dir.path().canonicalize().unwrap();
    let project = project_dir.to_str().unwrap().to_owned();
    let binary = project_dir.join("codex");
    crate::test_python::write_script(&binary, CODEX_PEER);
    let hash = digest(&std::fs::read(&binary).unwrap());
    let db = project_dir.join("state.db");
    let mut store = Store::open(&db, &project).unwrap();
    store.set_trust(&project, true).unwrap();
    store.register_codex(hash.clone()).unwrap();
    let session = "codex-skill-conformance";
    let root_id = "codex-skill-root";
    init_session_and_root(&mut store, session, root_id, "codex", "gpt-6.1-sol", None);
    let mut cells = Vec::new();
    for role in ROLES {
        for case in Case::ALL {
            let key = format!("codex-{role}-{}", case.label());
            let delegated = crate::session_tasks::tool(
                &mut store,
                root_id,
                "deck_delegate",
                &json!({"agent": role, "task": case.prompt(role, &key), "continuity": "fresh"}),
                &key,
            )
            .unwrap();
            let task_id = delegated["taskId"].as_str().unwrap().to_owned();
            let mut task = store.task(&task_id).unwrap();
            task.attempts[0].configuration.as_mut().unwrap().runner = Some(RunnerBinding {
                path: binary.to_str().unwrap().into(),
                executable: hash.clone(),
                ownership: "external".into(),
                model: None,
                qualification: "fixture-qualified".into(),
                catalog: None,
            });
            let attempt_id = task.attempts[0].id.clone();
            store.save_task(&task).unwrap();
            cells.push(Cell { role, case, key, task_id, attempt_id });
        }
    }
    let app = App::new(
        store,
        "127.0.0.1:32123".into(),
        binary,
        None,
        "admin".into(),
        "recover".into(),
    );
    *app.native_role_root.lock().unwrap() = project_dir.join("roles");
    let sentinels = [body_sentinel(NAMED_SKILL), body_sentinel(DISCOVERED_SKILL)];
    let shas = expected_shas();
    for cell in &cells {
        {
            let store = app.store.lock().unwrap();
            let mut task = store.task(&cell.task_id).unwrap();
            task.attempts[0].phase = Phase::Preparing;
            store.save_task(&task).unwrap();
        }
        let run_app = app.clone();
        let task_id = cell.task_id.clone();
        let attempt_id = cell.attempt_id.clone();
        let handle = tokio::spawn(async move {
            crate::codex_member::run(&run_app, &task_id, &attempt_id).await
        });
        if matches!(cell.case, Case::Discovered) {
            assert_search_only_does_not_project(&app, &project_dir, session, cell).await;
        }
        handle.await.unwrap().unwrap_or_else(|e| panic!("codex/{}/{} failed: {e}", cell.role, cell.case.label()));
    }
    let wire = read_wire(&project_dir.join("peer-wire.jsonl"));
    let startups: Vec<&Value> = wire.iter().filter(|v| v["kind"] == "startup").collect();
    let turns: Vec<&Value> = wire.iter().filter(|v| v["kind"] == "turn").collect();
    assert_eq!(startups.len(), cells.len());
    assert_eq!(turns.len(), cells.len());
    let live = crate::server::project_workspace(&app).ok().unwrap();
    let lead = live["receipts"].as_array().unwrap().iter().find(|r| r["id"] == root_id).unwrap();
    assert!(lead["skillsLoaded"].is_null());
    {
        let store = app.store.lock().unwrap();
        for (cell, startup) in cells.iter().zip(&startups) {
            verify_startup_record("codex", cell.role, startup, &sentinels);
            let turn = turns.iter().find(|t| t["key"] == cell.key).unwrap();
            verify_cell_evidence(&store, &live, "codex", session, cell, turn, &shas);
        }
        crate::session_tasks::inspect_events(&store.conn).unwrap();
    }
    drop(app);
    verify_reopened_projection(&db, &project, root_id, session, &cells, &shas);
}

fn agy_subprocess(dir: &Path) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", AGY_SUBPROCESS_TEST, "--nocapture"])
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", dir.display()))
        .env("HOME", dir)
        .env("TMPDIR", std::env::temp_dir())
        .env("DECK2_SKILL_CONFORMANCE_DIR", dir)
        .kill_on_drop(true);
    command
}

#[tokio::test]
async fn agy_member_skill_delivery_conformance() {
    let Some(dir) = std::env::var_os("DECK2_SKILL_CONFORMANCE_DIR").map(PathBuf::from) else {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        crate::test_python::write_script(&root.join("agy"), AGY_PEER);
        let output = agy_subprocess(&root).output().await.unwrap();
        assert!(
            output.status.success(),
            "agy conformance subprocess failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    };
    let project_dir = dir.canonicalize().unwrap();
    let project = project_dir.to_str().unwrap().to_owned();
    let binary = project_dir.join("agy");
    let db = project_dir.join("state.db");
    let mut store = Store::open(&db, &project).unwrap();
    store.set_trust(&project, true).unwrap();
    let session = "agy-skill-conformance";
    let root_id = "agy-skill-root";
    init_session_and_root(&mut store, session, root_id, "agy", "gemini-3.8-flash", Some("low"));
    let mut cells = Vec::new();
    for role in ROLES {
        for case in Case::ALL {
            let key = format!("agy-{role}-{}", case.label());
            let delegated = crate::session_tasks::tool(
                &mut store,
                root_id,
                "deck_delegate",
                &json!({"agent": role, "task": case.prompt(role, &key), "continuity": "fresh"}),
                &key,
            )
            .unwrap();
            let task_id = delegated["taskId"].as_str().unwrap().to_owned();
            let task = store.task(&task_id).unwrap();
            let attempt_id = task.attempts[0].id.clone();
            cells.push(Cell { role, case, key, task_id, attempt_id });
        }
    }
    let app = App::new(
        store,
        "127.0.0.1:32123".into(),
        binary,
        None,
        "admin".into(),
        "recover".into(),
    );
    let sentinels = [body_sentinel(NAMED_SKILL), body_sentinel(DISCOVERED_SKILL)];
    let shas = expected_shas();
    for cell in &cells {
        {
            let store = app.store.lock().unwrap();
            let mut task = store.task(&cell.task_id).unwrap();
            task.attempts[0].phase = Phase::Preparing;
            store.save_task(&task).unwrap();
        }
        let run_app = app.clone();
        let task_id = cell.task_id.clone();
        let attempt_id = cell.attempt_id.clone();
        let handle = tokio::spawn(async move {
            crate::agy::member::run(&run_app, &task_id, &attempt_id).await
        });
        if matches!(cell.case, Case::Discovered) {
            assert_search_only_does_not_project(&app, &project_dir, session, cell).await;
        }
        handle.await.unwrap().unwrap_or_else(|e| panic!("agy/{}/{} failed: {e}", cell.role, cell.case.label()));
    }
    let wire = read_wire(&project_dir.join("peer-wire.jsonl"));
    let startups: Vec<&Value> = wire.iter().filter(|v| v["kind"] == "startup").collect();
    let turns: Vec<&Value> = wire.iter().filter(|v| v["kind"] == "turn").collect();
    assert_eq!(startups.len(), cells.len());
    assert_eq!(turns.len(), cells.len());
    let live = crate::server::project_workspace(&app).ok().unwrap();
    let lead = live["receipts"].as_array().unwrap().iter().find(|r| r["id"] == root_id).unwrap();
    assert!(lead["skillsLoaded"].is_null());
    {
        let store = app.store.lock().unwrap();
        for (cell, startup) in cells.iter().zip(&startups) {
            verify_startup_record("agy", cell.role, startup, &sentinels);
            let turn = turns.iter().find(|t| t["key"] == cell.key).unwrap();
            verify_cell_evidence(&store, &live, "agy", session, cell, turn, &shas);
        }
        crate::session_tasks::inspect_events(&store.conn).unwrap();
    }
    drop(app);
    verify_reopened_projection(&db, &project, root_id, session, &cells, &shas);
}
