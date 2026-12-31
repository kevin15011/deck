use super::*;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use deck2_shared::{API, DecisionState, SteeringState};
use http_body_util::BodyExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::time::Instant;
use tower::ServiceExt;

const HOST: &str = "127.0.0.1:32126";
const SESSION: &str = "claude-sdk-test-session";

// A bridge that reports but exits badly must never look like clean settlement.
#[tokio::test]
async fn sdk_settlement_distinguishes_failed_exit_and_timeout() {
    for (script, expected) in [("exit 23", "exit status: 23"), ("exec sleep 30", "timed out")] {
        let mut child = tokio::process::Command::new("sh")
            .args(["-c", script])
            .process_group(0)
            .spawn()
            .unwrap();
        let pid = child.id().unwrap();
        let diagnostic = drain_sdk(&mut child, pid).await.unwrap().unwrap();
        assert!(diagnostic.contains(expected), "{diagnostic}");
        assert!(process_group_stopped(pid as i32));
    }
}

#[test]
fn claude_launch_settings_disable_commit_and_pr_attribution() {
    let settings: Value =
        serde_json::from_str(&crate::runner_compaction::claude_launch_settings()).unwrap();
    assert_eq!(settings["attribution"]["commit"], "");
    assert_eq!(settings["attribution"]["pr"], "");
}

fn answer_text(receipt: &Receipt) -> String {
    if receipt.message_times.is_empty() || receipt.message_times.iter().any(|m| m.kind.is_none()) {
        return receipt.text.clone();
    }
    let utf16: Vec<u16> = receipt.text.encode_utf16().collect();
    receipt.message_times.iter().enumerate().filter(|(_, m)| m.kind == Some(deck2_shared::MessageKind::Answer)).map(|(i, m)| {
        let end = receipt.message_times.get(i + 1).map_or(utf16.len(), |next| next.start);
        let part = String::from_utf16_lossy(&utf16[m.start..end]);
        if i + 1 < receipt.message_times.len() { part.strip_suffix("\n\n").unwrap_or(&part).to_owned() } else { part }
    }).collect::<Vec<_>>().join("\n\n")
}

struct Browser {
    router: Router,
    cookie: String,
}

impl Browser {
    async fn open(app: &App) -> Self {
        let router = crate::server::router(app.clone());
        let res = router
            .clone()
            .oneshot(
                Request::post("/auth")
                    .header(header::HOST, HOST)
                    .header(header::ORIGIN, format!("http://{HOST}"))
                    .body(Body::from(app.issue_launch()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let cookie = res.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        Self { router, cookie }
    }

    async fn open_workspace_events(&self) -> Body {
        let get = |uri: &str| Request::get(uri).header(header::HOST, HOST)
            .header(header::COOKIE, &self.cookie).body(Body::empty()).unwrap();
        let response = self.router.clone().oneshot(get("/api/workspace?transport=events")).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let cursor = response.headers()["x-deck-workspace-cursor"].to_str().unwrap();
        let response = self.router.clone().oneshot(get(&format!("/api/workspace/events?after={cursor}"))).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        response.into_body()
    }

    async fn request(&self, method: &str, uri: &str, body: Value) -> Value {
        let (status, body) = self.response(method, uri, body).await;
        assert!(
            status == StatusCode::OK || status == StatusCode::CREATED || status == StatusCode::ACCEPTED,
            "{status}: {body}",
        );
        body
    }

    async fn response(&self, method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
        let response = self
            .router
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header(header::HOST, HOST)
                    .header(header::ORIGIN, format!("http://{HOST}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &self.cookie)
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), MAX_FRAME).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }
}

fn app(dir: &Path) -> App {
    let project = dir.join("project");
    let codex = dir.join("codex");
    std::fs::create_dir_all(dir.join("runtime")).unwrap();
    let mut store = Store::open(&dir.join("runtime/state.db"), project.to_str().unwrap()).unwrap();
    let unavailable = if codex.is_file() {
        store.register_codex(file_digest(&codex).unwrap()).unwrap();
        None
    } else {
        Some("Codex absent".into())
    };
    let app = App::new(
        store,
        HOST.into(),
        codex,
        unavailable,
        "admin".into(),
        "recover".into(),
    );
    *app.scope_root.lock().unwrap() = Some(dir.join("scopes"));
    app
}

async fn wait_for(app: &App, id: &str, until: impl Fn(&Receipt) -> bool) -> Receipt {
    timeout(Duration::from_secs(8), async {
        loop {
            let receipt = app.receipt(id).unwrap();
            if until(&receipt) {
                return receipt;
            }
            assert!(
                receipt.phase.active() || receipt.phase == Phase::Queued,
                "Unexpected settlement: {:?}, {}",
                receipt.phase,
                receipt.detail
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "Claude SDK receipt {id} did not reach the requested state: {:?}",
            app.receipt(id).map(|r| (r.phase, r.detail))
        )
    })
}

fn send_command(id: &str, prompt: &str) -> Value {
    json!({"api":API,"id":id,"session":SESSION,"prompt":prompt,"mode":"session_v1","fresh":false})
}

// The SDK surfaces native MCP asks using the authenticated Deck relay. A grant
// covers new arguments to the same tool, and a different tool still needs consent.
async fn wait_for_mcp_decisions(host: &App, id: &str, count: usize) -> Receipt {
    timeout(Duration::from_secs(5), async {
        loop {
            let receipt = host.receipt(id).unwrap();
            if receipt.decisions.len() >= count {
                return receipt;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap_or_else(|_| panic!("Claude MCP decisions did not reach count {count} for {id}"))
}

async fn verify_user_mcp_permission(host: &App, browser: &Browser, id: &str, member: bool) {
    let first = wait_for_mcp_decisions(host, id, 1).await;
    let decision = &first.decisions[0];
    assert_eq!(decision.state, DecisionState::Pending);
    assert_eq!(decision.task.is_some(), member);
    let action = crate::execution_view::decision(decision);
    assert_eq!(action["responses"], json!(["allow_once", "allow_session", "deny"]));
    let policy = crate::permission_policy::view(decision).unwrap();
    let any = policy["options"].as_array().unwrap().iter()
        .find(|option| option["label"] == "Any for this tool").expect("MCP tool scope");
    browser.request("POST", &format!("/api/decisions/{}/responses", decision.id),
        json!({"api":API,"command_id":Uuid::new_v4().to_string(),
            "expected_revision":decision.revision,"response":{"type":"allow_session"},
            "scope_option_id":any["id"]})).await;

    let third = wait_for_mcp_decisions(host, id, 3).await;
    let reused = &third.decisions[1];
    assert_eq!(reused.state, DecisionState::Delivered);
    assert_eq!(reused.native.as_ref().unwrap().resolution_provenance,
        Some(deck2_shared::PermissionProvenance::ReusedGrant{source_decision:decision.id.clone()}));
    let other = &third.decisions[2];
    assert_eq!(other.state, DecisionState::Pending);
    browser.request("POST", &format!("/api/decisions/{}/responses", other.id),
        json!({"api":API,"command_id":Uuid::new_v4().to_string(),
            "expected_revision":other.revision,"response":{"type":"deny"}})).await;
}

async fn verify_coordination(host: &App, dir: &Path) {
    {
        let mut store = host.store.lock().unwrap();
        store
            .select_project_folder_with_trust(host.project.as_str(), true)
            .unwrap();
    }
    for settings in [
        dir.join(".claude/settings.json"),
        dir.join(".claude/remote-settings.json"),
        dir.join("project/.claude/settings.json"),
        dir.join("project/.claude/settings.local.json"),
    ] {
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(settings, r#"{"enabledPlugins":{"example@fixture":true}}"#).unwrap();
    }
    let browser = Browser::open(host).await;
    browser
        .request(
            "POST",
            "/api/sessions",
            json!({
                "api": API, "id": SESSION, "title": "Claude delegation fixture",
                "members": {
                    "lead": {"runnerId":"claude","modelId":"default"},
                    "investigate": {"runnerId":"codex","modelId":"gpt-6.1-sol"}
                }
            }),
        )
        .await;
    let marker = |name: &str| std::fs::write(dir.join(name), "").unwrap();
    let mut duplicate_outcomes = Vec::new();
    for mode in ["duplicate-deck-registration", "duplicate-deck-init"] {
        marker(mode);
        let mut command = send_command(mode, "Check configured roles");
        command["fresh"] = json!(true);
        browser.request("POST", "/api/commands", command).await;
        let result = wait_for(host, mode, |r| !r.phase.active() && r.phase != Phase::Queued).await;
        std::fs::remove_file(dir.join(mode)).unwrap();
        duplicate_outcomes.push((
            result.phase,
            result.handshake_ms.is_some(),
            result.acknowledgment_ms.is_some(),
        ));
    }
    assert_eq!(
        duplicate_outcomes,
        [(Phase::Failed, false, false), (Phase::Failed, true, false)],
        "a duplicate reserved server must fail at registration or before acknowledgment in init"
    );
    let codex_session = "codex-concurrent-lead";
    browser
        .request(
            "POST",
            "/api/sessions",
            json!({
                "api": API, "id": codex_session, "title": "Independent Codex turn",
                "members": {"lead": {"runnerId":"codex","modelId":"gpt-6.1-sol"}}
            }),
        )
        .await;
    let mut codex = send_command("held-codex-lead", "Waiting-policy hold codex-lead");
    codex["session"] = json!(codex_session);
    browser.request("POST", "/api/commands", codex).await;
    wait_for(host, "held-codex-lead", |r| r.phase == Phase::Running).await;
    marker("unexpected-mcp");
    let mut claude = send_command("overlapping-claude-lead", "Check configured roles");
    claude["queue"] = json!(true);
    let queued = browser.request("POST", "/api/commands", claude).await;
    assert_eq!(queued["phase"], "queued");
    let overlap = wait_for(host, "overlapping-claude-lead", |r| {
        r.phase == Phase::Completed
    })
    .await;
    assert_eq!(
        host.receipt("held-codex-lead").unwrap().phase,
        Phase::Running
    );
    assert_eq!(answer_text(&overlap), "Configured roles received");
    assert!(overlap.handshake_ms.is_some());
    marker("release-codex-lead");
    wait_for(host, "held-codex-lead", |r| r.phase == Phase::Completed).await;

    let mcp = "user-mcp-permission";
    browser.request("POST", "/api/commands", send_command(mcp, mcp)).await;
    verify_user_mcp_permission(host, &browser, mcp, false).await;
    let completed = wait_for(host, mcp, |r| r.phase == Phase::Completed).await;
    assert_eq!(answer_text(&completed), "User MCP review completed");
    std::fs::remove_file(dir.join("unexpected-mcp")).unwrap();

    for (id, key) in [
        ("delegate-and-yield", "complete"),
        ("delegate-and-stop", "stop"),
    ] {
        browser
            .request("POST", "/api/commands", send_command(id, id))
            .await;
        let lead = wait_for(host, id, |r| r.phase == Phase::Running).await;
        marker(&format!("lead-running-{key}"));
        timeout(Duration::from_secs(5), async {
            while !dir.join(format!("ready-{key}")).is_file() {
                assert_eq!(host.receipt(id).unwrap().phase, Phase::Running);
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("Claude SDK did not delegate to the configured Codex member");
        let workspace = browser.request("GET", "/api/workspace", Value::Null).await;
        let tasks = workspace["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), if key == "complete" { 1 } else { 2 });
        assert!(tasks.iter().any(|task| task["session"] == SESSION
            && task["owner"] == "investigate"
            && task["attempts"][0]["phase"] == "running"));
        if key == "stop" {
            browser
                .request("POST", &format!("/api/commands/{id}/cancel"), Value::Null)
                .await;
            // The native fixture's in-flight tool call is released by this marker.
            marker("lead-release-stop");
            wait_for(host, id, |r| r.phase == Phase::Cancelled).await;
            assert!(dir.join("grant-revoked").is_file());
            timeout(Duration::from_secs(5), async {
                loop {
                    let workspace = browser.request("GET", "/api/workspace", Value::Null).await;
                    if workspace["tasks"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|t| t["attempts"][0]["phase"] == "cancelled")
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(
                host.store
                    .lock()
                    .unwrap()
                    .all()
                    .unwrap()
                    .iter()
                    .filter(|r| r.continuation.is_some())
                    .count(),
                1
            );
            break;
        }
        marker("release-complete");
        let outcome = timeout(Duration::from_secs(5), async {
            loop {
                if let Some(outcome) = host
                    .store
                    .lock()
                    .unwrap()
                    .all()
                    .unwrap()
                    .into_iter()
                    .find(|r| r.continuation.is_some())
                {
                    break outcome;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(outcome.phase, Phase::Queued);
        assert!(outcome.dispatch_ms.is_none());
        assert_eq!(host.receipt(id).unwrap().phase, Phase::Running);
        marker("lead-release-complete");
        wait_for(host, &outcome.id, |r| r.phase == Phase::Running).await;
        marker("continuation-running");
        let resumed = wait_for(host, &outcome.id, |r| r.phase == Phase::Completed).await;
        assert_eq!(resumed.thread, lead.thread);
        assert_eq!(answer_text(&resumed), "Integrated member report");
        assert_eq!(
            host.store
                .lock()
                .unwrap()
                .all()
                .unwrap()
                .iter()
                .filter(|r| r.continuation.is_some())
                .count(),
            1
        );
    }
}

fn png_bytes(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(width, height)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

fn upload_png(host: &App, upload: &str, width: u32) -> (deck2_shared::ImageAttachment, Vec<u8>) {
    let bytes = png_bytes(width, 9);
    let metadata = crate::images::validate(&bytes).unwrap();
    let stored = host
        .store
        .lock()
        .unwrap()
        .upload_image(SESSION, upload, metadata, &bytes)
        .unwrap();
    (stored, bytes)
}

fn fixture_blocks(dir: &Path, name: &str) -> Vec<Value> {
    serde_json::from_str(&std::fs::read_to_string(dir.join(name)).unwrap()).unwrap()
}

fn steer_files(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| entry.unwrap().file_name().into_string().ok())
        .filter(|name| name.starts_with("steer-"))
        .collect();
    names.sort();
    names
}

fn assert_png_block(block: &Value, bytes: &[u8]) {
    use base64::{Engine, engine::general_purpose::STANDARD};
    assert_eq!(block["type"], "image");
    assert_eq!(block["source"]["type"], "base64");
    assert_eq!(block["source"]["media_type"], "image/png");
    assert_eq!(STANDARD.decode(block["source"]["data"].as_str().unwrap()).unwrap(), bytes);
}

// Live Send now and image input through the real router, store and TypeScript
// bridge. Only the Claude CLI's wire is a fixture; the Claude process receives
// the same user messages the pinned SDK writes for it.
async fn verify_startup_retry(host: &App, dir: &Path) {
    let browser = Browser::open(host).await;
    browser.request("POST", "/api/sessions", json!({
        "api": API, "id": SESSION, "title": "Claude readiness",
        "members": {"lead": {"runnerId": "claude", "modelId": "default"}}
    })).await;

    std::fs::write(dir.join("fail-startup-once"), "").unwrap();
    std::fs::write(dir.join("pending-foreign-mcp"), "").unwrap();
    browser.request("POST", "/api/commands", send_command("startup-retry", "Readiness fixture")).await;
    let queued = wait_for(host, "startup-retry", |r| r.phase == Phase::Queued && r.detail.contains("retry")).await;
    assert!(queued.dispatch_ms.is_none() && queued.native_pid.is_none());
    let done = wait_for(host, "startup-retry", |r| r.phase == Phase::Completed).await;
    assert_eq!(done.attempt, queued.attempt);
    assert!(done.startup_timing.unwrap().claude_stages_ms.contains_key("deck_registration"));
    assert_eq!(wire_rows(dir).iter().filter(|row| row["message"]["type"] == "user").count(), 1);

    std::fs::write(dir.join("credits-enabled"), "").unwrap();
    browser.request("POST", "/api/commands", send_command("startup-blocked", "Do not dispatch")).await;
    let blocked = wait_for(host, "startup-blocked", |r| r.phase == Phase::Failed).await;
    assert!(blocked.detail.contains("usage credits are enabled"));
    assert!(blocked.dispatch_ms.is_none());
    let starts = || {
        std::fs::read_to_string(dir.join("wire")).unwrap().lines()
            .map(|row| serde_json::from_str::<Value>(row).unwrap())
            .filter(|row| row["catalog"] == false && row["message"]["request"]["subtype"] == "initialize")
            .count()
    };
    assert_eq!(starts(), 3);
    std::fs::remove_file(dir.join("credits-enabled")).unwrap();
    std::fs::write(dir.join("fail-startup-always"), "").unwrap();
    browser.request("POST", "/api/commands", send_command("startup-exhausted", "No native delivery")).await;
    // Allow a full wait for each launch and backoff under suite load. The retry
    // count persists after the queue claims the attempt, so polling can still
    // observe progress if the short queued phase has already ended.
    for retries in [1, 2] {
        let retry = wait_for(host, "startup-exhausted", |r| {
            r.claude_startup_retry.as_ref().is_some_and(|retry| retry.retries >= retries)
        }).await;
        assert!(retry.dispatch_ms.is_none());
    }
    let failed = wait_for(host, "startup-exhausted", |r| r.phase == Phase::Failed).await;
    assert!(failed.detail.contains("two retries") && failed.dispatch_ms.is_none());
    assert_eq!(starts(), 6);
    assert_eq!(wire_rows(dir).len(), 1);
}

async fn verify_auth_timeout(host: &App, dir: &Path) {
    let browser = Browser::open(host).await;
    browser.request("POST", "/api/sessions", json!({
        "api": API, "id": SESSION, "title": "Claude authorization readiness",
        "members": {"lead": {"runnerId": "claude", "modelId": "default"}}
    })).await;
    std::fs::write(dir.join("auth-timeout-once"), "").unwrap();
    browser.request("POST", "/api/commands", send_command("auth-retry", "Readiness fixture")).await;
    let queued = wait_for(host, "auth-retry", |r| r.phase == Phase::Queued && r.claude_startup_retry.is_some()).await;
    assert!(queued.native_pid.is_none() && queued.dispatch_ms.is_none());
    let done = wait_for(host, "auth-retry", |r| r.phase == Phase::Completed).await;
    assert_eq!(done.attempt, queued.attempt);
    assert_eq!(wire_rows(dir).len(), 1);
}

async fn verify_late_steering(host: App, dir: &Path) {
    let browser = Browser::open(&host).await;
    browser.request("POST", "/api/sessions", json!({
        "api": API, "id": SESSION, "title": "Delayed Claude steering",
        "members": {"lead": {"runnerId": "claude", "modelId": "default"}}
    })).await;
    for (root, prompt) in [("late-steer", "finish delayed-private"), ("stop-steer", "echo-withheld private-stop")] {
        browser.request("POST", "/api/commands", send_command(root, "Hold for live steering delayed")).await;
        let running = wait_for(&host, root, |r| r.can_steer).await;
        let id = Uuid::new_v4().to_string();
        browser.request("POST", &format!("/api/commands/{root}/steering"), json!({
            "id": id, "session": SESSION, "threadId": running.thread,
            "expectedTurnId": running.turn, "text": prompt
        })).await;
        wait_for(&host, root, |r| r.steering.first().is_some_and(|i| i.state == SteeringState::Uncertain)).await;
        if root == "late-steer" {
            std::fs::write(dir.join("release-delayed-echo"), "").unwrap();
            let done = wait_for(&host, root, |r| r.phase == Phase::Completed).await;
            assert_eq!(done.steering[0].state, SteeringState::Accepted);
        } else {
            browser.request("POST", "/api/commands/stop-steer/cancel", Value::Null).await;
            let done = wait_for(&host, root, |r| r.phase == Phase::Cancelled).await;
            assert_eq!(done.steering[0].state, SteeringState::Uncertain);
        }
    }
    host.shutdown();
    host.drain_shutdown().await;
    drop(browser);
    drop(host);
    let reopened = app(dir);
    let browser = Browser::open(&reopened).await;
    browser.request("POST", "/api/commands", send_command("after-stop", "Readiness after restart")).await;
    let next = wait_for(&reopened, "after-stop", |r| r.phase == Phase::Completed).await;
    assert_eq!(answer_text(&next), "Fixture completed");
    assert!(next.steering.is_empty());
    for (root, state) in [("late-steer", SteeringState::Accepted), ("stop-steer", SteeringState::Uncertain)] {
        let saved = reopened.receipt(root).unwrap();
        assert_eq!(saved.steering[0].state, state);
        assert_eq!(wire_rows(dir).iter().filter(|row| row["message"]["uuid"] == saved.steering[0].command.id).count(), 1);
    }
    assert_eq!(wire_rows(dir).len(), 5);
}

async fn verify_direct_resend(host: &App, dir: &Path) {
    let browser = Browser::open(host).await;
    browser.request("POST", "/api/sessions", json!({
        "api": API, "id": SESSION, "title": "Direct Claude steering",
        "members": {"lead": {"runnerId": "claude", "modelId": "default"}}
    })).await;
    browser.request("POST", "/api/commands", send_command("direct-root", "Hold for live steering direct")).await;
    let root = wait_for(host, "direct-root", |r| r.can_steer).await;
    let id = Uuid::new_v4().to_string();
    let prompt = "finish echo-withheld";
    let body = json!({"id": id, "session": SESSION, "threadId": root.thread, "expectedTurnId": root.turn, "text": prompt});
    browser.request("POST", "/api/commands/direct-root/steering", body.clone()).await;
    let done = wait_for(host, "direct-root", |r| r.phase == Phase::Completed).await;
    assert_eq!(done.steering[0].state, SteeringState::Uncertain);
    assert_eq!(browser.request("POST", "/api/commands/direct-root/steering", body).await["state"], "uncertain");
    let resend = format!("/api/commands/direct-root/steering/{id}/resend");
    for _ in 0..2 {
        assert_eq!(browser.request("POST", &resend, json!({})).await["resendRequested"], true);
    }
    wait_for(host, &format!("live-{id}"), |r| r.phase == Phase::Completed).await;
    assert_eq!(wire_rows(dir).iter().filter(|row| {
        let message = &row["message"];
        message["type"] == "user" && message["priority"] != "next" && message["message"]["content"] == prompt
    }).count(), 1);
}

async fn verify_startup_restart(host: App, dir: &Path) {
    let browser = Browser::open(&host).await;
    browser.request("POST", "/api/sessions", json!({
        "api": API, "id": SESSION, "title": "Claude readiness restart",
        "members": {"lead": {"runnerId": "claude", "modelId": "default"}}
    })).await;
    std::fs::write(dir.join("hold-startup"), "").unwrap();
    let first_prompt = "Readiness fixture";
    let next_prompt = "Readiness after restart";
    browser.request("POST", "/api/commands", send_command("restart-undelivered", first_prompt)).await;
    let starting = wait_for(&host, "restart-undelivered", |r| r.detail == "Registering Deck session tools…").await;
    assert!(starting.dispatch_ms.is_none() && starting.native_pid.is_some());
    assert!(starting.startup_timing.unwrap().claude_stages_ms.contains_key("usage"));
    browser.request("POST", "/api/commands", send_command("restart-follow-up", next_prompt)).await;
    wait_for(&host, "restart-follow-up", |r| r.phase == Phase::Queued).await;
    host.shutdown();
    host.drain_shutdown().await;
    assert!(wire_rows(dir).is_empty());
    let queued = host.receipt("restart-undelivered").unwrap();
    assert_eq!(queued.phase, Phase::Queued);
    assert!(queued.native_pid.is_none() && queued.dispatch_ms.is_none());
    // Exercise both a same-version startup retry and a queued row admitted
    // by a build with an older bridge.
    {
        let mut store = host.store.lock().unwrap();
        let mut follow_up = store.get("restart-follow-up").unwrap().unwrap();
        follow_up.configuration.as_mut().unwrap().native.as_mut().unwrap().configuration =
            digest(b"previous Deck build's Claude bridge");
        store.save(&mut follow_up).unwrap();
    }
    drop(browser);
    drop(host);

    std::fs::remove_file(dir.join("hold-startup")).unwrap();
    let reopened = app(dir);
    let admissions = ["restart-undelivered", "restart-follow-up"].map(|id| reopened.receipt(id).unwrap());
    reopened.pump_queue();
    for admitted in admissions {
        let completed = wait_for(&reopened, &admitted.id, |r| r.phase == Phase::Completed).await;
        assert_eq!(completed.attempt, admitted.attempt);
        let mut expected = admitted.configuration.unwrap();
        expected.native.as_mut().unwrap().configuration = digest(BRIDGE);
        assert_eq!(completed.configuration.unwrap(), expected);
    }
    let users = wire_rows(dir);
    assert_eq!(users.len(), 2);
    assert_eq!(users[0]["message"]["message"]["content"], first_prompt);
    assert_eq!(users[1]["message"]["message"]["content"], next_prompt);
    assert_eq!(users[0]["thread"], users[1]["thread"]);
    assert_eq!(reopened.receipt("restart-undelivered").unwrap().attempt, queued.attempt);
}

async fn verify_lead_activity(host: &App, dir: &Path) {
    let browser = Browser::open(host).await;
    browser.request("POST", "/api/sessions", json!({
        "api": API, "id": SESSION, "title": "Claude activity",
        "members": {"lead": {"runnerId": "claude", "modelId": "default"}}
    })).await;
    let mut events = browser.open_workspace_events().await;
    browser.request("POST", "/api/commands", send_command("lead-activity", "Lead activity fixture")).await;
    let uri = format!("/api/sessions/{SESSION}/activity");
    for (kind, gate) in [("reasoning", "lead-tool"), ("commandExecution", "lead-finish")] {
        timeout(Duration::from_secs(3), async {
            loop {
                let page = browser.request("GET", &uri, Value::Null).await;
                let live = page["live"].as_array().unwrap();
                if live.iter().any(|step| step["command"] == "lead-activity" && step["kind"] == kind && step["status"] == "running") {
                    assert!(!page.to_string().contains("fixture-private"));
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap_or_else(|_| panic!("Lead {kind} never appeared in live activity"));
        if kind == "reasoning" {
            timeout(Duration::from_secs(4), async {
                while let Some(frame) = events.frame().await {
                    let frame = frame.unwrap().into_data().unwrap();
                    if std::str::from_utf8(&frame).unwrap().contains("\"text\":\"Partial\"") {
                        return;
                    }
                }
                panic!("Lead partial text never reached workspace SSE");
            }).await.expect("workspace did not publish Lead partial text");
        }
        std::fs::write(dir.join(gate), "").unwrap();
    }
    wait_for(host, "lead-activity", |r| r.phase == Phase::Completed).await;
    let page = browser.request("GET", &uri, Value::Null).await;
    assert!(page["live"].as_array().unwrap().iter().all(|step| step["status"] != "running"));
    assert!(page["steps"].as_array().unwrap().iter().any(|step| step["kind"] == "commandExecution" && step["status"] == "done"));
}

async fn verify_steering(host: &App, dir: &Path) {
    host.store
        .lock()
        .unwrap()
        .select_project_folder_with_trust(host.project.as_str(), true)
        .unwrap();
    let browser = Browser::open(host).await;
    browser
        .request(
            "POST",
            "/api/sessions",
            json!({"api": API, "id": SESSION, "title": "Claude live input",
                   "members": {"lead": {"runnerId": "claude", "modelId": "default"}}}),
        )
        .await;
    let image_turn = |id: &str, prompt: &str, attachments: &[&deck2_shared::ImageAttachment], queue: bool| {
        let mut command = send_command(id, prompt);
        command["attachments"] = json!(attachments.iter().map(|a| &a.id).collect::<Vec<_>>());
        command["queue"] = json!(queue);
        command
    };
    let steer_target = |root: &Receipt| {
        json!({"session": SESSION, "threadId": root.thread, "expectedTurnId": root.turn})
    };
    let queued_body = |root: &Receipt, id: &str, source: &Receipt| {
        let mut body = steer_target(root);
        body["id"] = json!(id);
        body["queuedSource"] = json!({"id": source.id, "attempt": source.attempt});
        body
    };

    // 1. A first turn that starts with an image reaches the model as a text +
    // image user message, and the turn is live-steerable once initialized.
    let (first_image, first_bytes) = upload_png(host, "upload-first-image", 7);
    browser
        .request("POST", "/api/commands",
            image_turn("steer-root-1", "Hold for live steering one", &[&first_image], false))
        .await;
    let root = wait_for(host, "steer-root-1", |r| r.can_steer && r.text == "Partial").await;
    let blocks = fixture_blocks(dir, "initial-blocks");
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[0], json!({"type": "text", "text": "Hold for live steering one"}));
    assert_png_block(&blocks[1], &first_bytes);

    // 2. Normal live text: acknowledged by the CLI's own echo, it changes the
    // outcome of the working turn, and the same id is a retry, not a new write.
    let text_id = Uuid::new_v4().to_string();
    let mut direct = steer_target(&root);
    direct["id"] = json!(text_id);
    direct["text"] = json!("finish with the direct note");
    let admitted = browser.request("POST", "/api/commands/steer-root-1/steering", direct.clone()).await;
    assert_eq!(admitted["state"], "pending");
    let done = wait_for(host, "steer-root-1", |r| r.phase == Phase::Completed).await;
    assert_eq!(answer_text(&done), "Steered: finish with the direct note");
    assert_eq!(done.steering.len(), 1);
    assert_eq!(done.steering[0].state, SteeringState::Accepted);
    let retry = browser.request("POST", "/api/commands/steer-root-1/steering", direct).await;
    assert_eq!(retry["state"], "accepted");
    assert_eq!(steer_files(dir), vec![format!("steer-{text_id}")]);
    assert_eq!(fixture_blocks(dir, &format!("steer-{text_id}")),
        vec![json!({"type": "text", "text": "finish with the direct note"})]);

    // 3. A queued message with an image is sent live through the shared queue
    // path: its text and image reach the active turn, its slot is consumed once
    // and never becomes a next turn.
    let (live_image, live_bytes) = upload_png(host, "upload-live-image", 11);
    browser
        .request("POST", "/api/commands",
            image_turn("steer-root-2", "Hold for live steering two", &[], false))
        .await;
    let root2 = wait_for(host, "steer-root-2", |r| r.can_steer && r.text == "Partial").await;
    assert_eq!(root2.thread, root.thread, "live input stays on the same native thread");
    browser
        .request("POST", "/api/commands",
            image_turn("queued-live-image", "finish using this picture", &[&live_image], true))
        .await;
    let eligible = timeout(Duration::from_secs(5), async {
        loop {
            let workspace = browser.request("GET", "/api/workspace", Value::Null).await;
            if workspace["steerable_queued"] == json!(["queued-live-image"]) {
                return workspace;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("A queued message with images is eligible for live delivery on a Claude Lead");
    assert!(eligible["receipts"].as_array().unwrap().iter().any(|r| r["id"] == "queued-live-image"));
    let queued = host.receipt("queued-live-image").unwrap();
    host.store.lock().unwrap().set_approvals(SESSION, "yolo").unwrap();
    let workspace = browser.request("GET", "/api/workspace", Value::Null).await;
    assert_eq!(workspace["steerable_queued"], json!([]));
    let (status, _) = browser.response("POST", "/api/commands/steer-root-2/steering/queued",
        queued_body(&root2, &Uuid::new_v4().to_string(), &queued)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(host.receipt(&queued.id).unwrap().phase, Phase::Queued);
    host.store.lock().unwrap().set_approvals(SESSION, "relay").unwrap();

    for change in ["sdk", "executable digest", "executable path"] {
        let mut candidate = host.receipt(&queued.id).unwrap();
        let admission = candidate.configuration.as_mut().unwrap();
        let binding = admission.native.as_mut().unwrap();
        match change {
            "sdk" => binding.version = "older-sdk".into(),
            "executable digest" => binding.executable.executable = "a".repeat(64),
            "executable path" => binding.executable.path.push_str("-other"),
            _ => unreachable!(),
        }
        admission.runner = Some(binding.executable.clone());
        host.store.lock().unwrap().save(&mut candidate).unwrap();
        let workspace = browser.request("GET", "/api/workspace", Value::Null).await;
        let (status, _) = browser.response("POST", "/api/commands/steer-root-2/steering/queued",
            queued_body(&root2, &Uuid::new_v4().to_string(), &candidate)).await;
        assert_eq!((workspace["steerable_queued"].clone(), status),
            (json!([]), StatusCode::CONFLICT), "incompatible {change}");
        assert_eq!(host.receipt(&queued.id).unwrap().phase, Phase::Queued);

        candidate.configuration = queued.configuration.clone();
        host.store.lock().unwrap().save(&mut candidate).unwrap();
    }
    // Exercise the write fence with an incompatible reservation already in
    // storage. Keep the fixture under the store lock until both writes land.
    let rejected_id = Uuid::new_v4().to_string();
    {
        let mut store = host.store.lock().unwrap();
        let mut root = store.get(&root2.id).unwrap().unwrap();
        root.steering.push(deck2_shared::SteeringReceipt {
            command: deck2_shared::SteeringCommand {
                id: rejected_id.clone(),
                session: root.session.clone(),
                thread_id: root.thread.clone().unwrap(),
                expected_turn_id: root.turn.clone().unwrap(),
                text: queued.prompt.clone(),
            },
            state: SteeringState::Pending,
            admitted_ms: now(),
            queued_source: Some(deck2_shared::QueuedSteeringSource {
                id: queued.id.clone(),
                attempt: queued.attempt.clone(),
            }),
            resend_requested: false,
        });
        store.save(&mut root).unwrap();
        let mut source = store.get(&queued.id).unwrap().unwrap();
        source.configuration.as_mut().unwrap().native.as_mut().unwrap().version = "older-sdk".into();
        store.save(&mut source).unwrap();
    }
    wait_for(host, &root2.id, |r| r.steering[0].state == SteeringState::Rejected).await;
    assert_eq!(host.receipt(&queued.id).unwrap().phase, Phase::Queued);
    assert!(!steer_files(dir).contains(&format!("steer-{rejected_id}")));

    // Older Deck bridge code does not change the admitted Claude SDK or CLI.
    let mut candidate = host.receipt(&queued.id).unwrap();
    candidate.configuration = queued.configuration.clone();
    candidate.configuration.as_mut().unwrap().native.as_mut().unwrap().configuration = "a".repeat(64);
    host.store.lock().unwrap().save(&mut candidate).unwrap();
    let queued_steer = Uuid::new_v4().to_string();
    let body = queued_body(&root2, &queued_steer, &queued);
    browser.request("POST", "/api/commands/steer-root-2/steering/queued", body.clone()).await;
    let done = wait_for(host, "steer-root-2", |r| r.phase == Phase::Completed).await;
    assert_eq!(answer_text(&done), "Steered: finish using this picture");
    assert_eq!(done.steering[1].state, SteeringState::Accepted);
    let blocks = fixture_blocks(dir, &format!("steer-{queued_steer}"));
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[0], json!({"type": "text", "text": "finish using this picture"}));
    assert_png_block(&blocks[1], &live_bytes);
    let source = host.receipt("queued-live-image").unwrap();
    assert_eq!(source.phase, Phase::Cancelled);
    assert_eq!(source.steered_to.as_deref(), Some("steer-root-2"));
    assert!(source.dispatch_ms.is_none());
    host.pump_queue();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(host.receipt("queued-live-image").unwrap().phase, Phase::Cancelled);
    let before = steer_files(dir).len();
    let again = browser.request("POST", "/api/commands/steer-root-2/steering/queued", body).await;
    assert_eq!(again["state"], "accepted");
    assert_eq!(steer_files(dir).len(), before);

    // 4. Consumption proven by the turn's own reply list, without an echo,
    // counts as acknowledgment of a queued message carrying an image.
    let (only_image, only_bytes) = upload_png(host, "upload-only-image", 13);
    browser
        .request("POST", "/api/commands",
            image_turn("steer-root-3", "Hold for live steering three", &[], false))
        .await;
    let root3 = wait_for(host, "steer-root-3", |r| r.can_steer && r.text == "Partial").await;
    browser
        .request("POST", "/api/commands",
            image_turn("queued-consumed-only", "finish consumed-only echo-withheld", &[&only_image], true))
        .await;
    let source = wait_for(host, "queued-consumed-only", |r| r.phase == Phase::Queued).await;
    wait_steerable(&browser, "queued-consumed-only").await;
    let id = Uuid::new_v4().to_string();
    browser
        .request("POST", "/api/commands/steer-root-3/steering/queued", queued_body(&root3, &id, &source))
        .await;
    let done = wait_for(host, "steer-root-3", |r| r.phase == Phase::Completed).await;
    assert_eq!(done.steering[0].state, SteeringState::Accepted);
    assert_png_block(&fixture_blocks(dir, &format!("steer-{id}"))[1], &only_bytes);

    // 5. Without an echo or a consumption record the host will not claim
    // delivery, and will not send the message again.
    browser
        .request("POST", "/api/commands",
            image_turn("steer-root-4", "Hold for live steering four", &[], false))
        .await;
    let root4 = wait_for(host, "steer-root-4", |r| r.can_steer && r.text == "Partial").await;
    browser
        .request("POST", "/api/commands",
            image_turn("queued-unconfirmed", "finish echo-withheld", &[], true))
        .await;
    let source = wait_for(host, "queued-unconfirmed", |r| r.phase == Phase::Queued).await;
    wait_steerable(&browser, "queued-unconfirmed").await;
    let id = Uuid::new_v4().to_string();
    browser
        .request("POST", "/api/commands/steer-root-4/steering/queued", queued_body(&root4, &id, &source))
        .await;
    let done = wait_for(host, "steer-root-4", |r| r.phase == Phase::Completed).await;
    assert_eq!(done.steering[0].state, SteeringState::Uncertain);
    let source = host.receipt("queued-unconfirmed").unwrap();
    assert_eq!(source.phase, Phase::Cancelled);
    host.pump_queue();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(host.receipt("queued-unconfirmed").unwrap().phase, Phase::Cancelled);
    assert_eq!(steer_files(dir).iter().filter(|name| **name == format!("steer-{id}")).count(), 1);

    let view = browser.request("GET", "/api/workspace", Value::Null).await;
    let original = view["receipts"].as_array().unwrap().iter().find(|r| r["id"] == "steer-root-4").unwrap();
    assert_eq!(original["steering"][0]["state"], "uncertain");
    let resend = format!("/api/commands/steer-root-4/steering/{id}/resend");
    for _ in 0..2 {
        assert_eq!(browser.request("POST", &resend, json!({})).await["resendRequested"], true);
    }
    let resent = wait_for(host, "queued-unconfirmed", |r| r.phase == Phase::Completed).await;
    assert_eq!(resent.attempt, source.attempt);
    assert!(host.receipt("steer-root-4").unwrap().steering[0].resend_requested);
    assert_eq!(wire_rows(dir).iter().filter(|row| {
        let message = &row["message"];
        message["priority"] != "next" && message["message"]["content"] == "finish echo-withheld"
    }).count(), 1);

    // Simulate stopping after the durable live write fence and before writing to
    // the bridge. Its terminal inventory is the only evidence for this window.
    browser.request("POST", "/api/commands",
        image_turn("steer-root-unwritten", "Exit before live steer yield", &[], false)).await;
    let root = wait_for(host, "steer-root-unwritten", |r| r.can_steer).await;
    let prompt = "Never yielded follow-up";
    browser.request("POST", "/api/commands", image_turn("queued-unwritten", prompt, &[], true)).await;
    let source = wait_for(host, "queued-unwritten", |r| r.phase == Phase::Queued).await;
    let never_yielded = Uuid::new_v4().to_string();
    {
        let mut store = host.store.lock().unwrap();
        let mut root = store.get(&root.id).unwrap().unwrap();
        root.steering.push(deck2_shared::SteeringReceipt {
            command: deck2_shared::SteeringCommand {
                id: never_yielded.clone(), session: root.session.clone(),
                thread_id: root.thread.clone().unwrap(), expected_turn_id: root.turn.clone().unwrap(),
                text: prompt.into(),
            },
            state: SteeringState::Pending, admitted_ms: now(), resend_requested: false,
            queued_source: Some(deck2_shared::QueuedSteeringSource {
                id: source.id, attempt: source.attempt,
            }),
        });
        store.save(&mut root).unwrap();
        root.steering[0].state = SteeringState::Dispatching;
        store.save(&mut root).unwrap();
    }
    std::fs::write(dir.join("exit-before-yield"), "").unwrap();
    let stopped = wait_for(host, "steer-root-unwritten", |r| r.phase == Phase::Failed).await;
    assert_eq!(stopped.steering[0].state, SteeringState::Rejected);
    wait_for(host, "queued-unwritten", |r| r.phase == Phase::Completed).await;
    assert!(!steer_files(dir).contains(&format!("steer-{never_yielded}")));
    assert_eq!(wire_rows(dir).iter().filter(|row| {
        row["message"]["message"]["content"] == prompt
    }).count(), 1);

    // The first result covers its own turn. Claude can consume the yielded
    // steer in another turn before Deck shuts the CLI down.
    browser.request("POST", "/api/commands",
        image_turn("steer-root-next-turn", "Hold for live steering next-turn", &[], false)).await;
    let root = wait_for(host, "steer-root-next-turn", |r| r.can_steer).await;
    let prompt = "finish echo-withheld next-turn-consumed";
    browser.request("POST", "/api/commands", image_turn("queued-next-turn", prompt, &[], true)).await;
    let source = wait_for(host, "queued-next-turn", |r| r.phase == Phase::Queued).await;
    wait_steerable(&browser, "queued-next-turn").await;
    browser.request("POST", "/api/commands/steer-root-next-turn/steering/queued",
        queued_body(&root, &Uuid::new_v4().to_string(), &source)).await;
    let done = wait_for(host, "steer-root-next-turn", |r| r.phase == Phase::Completed).await;
    assert_eq!(answer_text(&done), format!("Steered: {prompt}"));
    assert_eq!(done.steering[0].state, SteeringState::Accepted);
    assert_eq!(wire_rows(dir).iter().filter(|row| row["message"]["uuid"] == done.steering[0].command.id).count(), 1);
    wait_for(host, "queued-next-turn", |r| matches!(r.phase, Phase::Completed | Phase::Cancelled)).await;
    assert_eq!(host.receipt("queued-next-turn").unwrap().phase, Phase::Cancelled);
    assert_eq!(wire_rows(dir).iter().filter(|row| {
        let message = &row["message"];
        message["type"] == "user" && message["priority"] != "next" && message["message"]["content"] == prompt
    }).count(), 0);

    // 6. Every turn above resumed the one native Claude thread.
    let thread = host.store.lock().unwrap().session_by_id(SESSION).unwrap().native.unwrap().thread;
    for id in ["steer-root-1", "steer-root-2", "steer-root-3", "steer-root-4"] {
        assert_eq!(host.receipt(id).unwrap().thread.as_deref(), Some(thread.as_str()));
    }

    // 7. Context telemetry lifecycle over the real bridge. Protects: telemetry never delays
    // settlement; an absent window is never guessed; a compaction boundary drops readings and
    // replies already in flight until a later response is measured. Oracle: SDK
    // getContextUsage and compact_boundary contract. The fixture's Nth read reports 12000+1000N.
    let reads = || std::fs::read_to_string(dir.join(format!("context-reads-{thread}")))
        .map(|v| v.trim().parse::<u64>().unwrap()).unwrap_or(0);
    let scenario = |name: &'static str| {
        let (browser, host) = (&browser, &host);
        async move {
            let id = format!("context-{name}");
            browser.request("POST", "/api/commands", send_command(&id, &format!("Context scenario {name}"))).await;
            let running = wait_for(host, &id, |r| r.phase == Phase::Running || r.phase == Phase::Completed).await;
            let started = Instant::now();
            let done = wait_for(host, &id, |r| r.phase == Phase::Completed).await;
            assert_eq!(answer_text(&done), format!("Context {name}"));
            (running.phase, started.elapsed(), done.context)
        }
    };
    let (_, elapsed, context) = scenario("slow").await;
    assert!(elapsed < Duration::from_millis(1500), "settlement waited for telemetry: {elapsed:?}");
    assert!(context.observation.is_none(), "unanswered telemetry must not invent a reading");
    let (_, _, context) = scenario("tokens-only").await;
    let reading = context.observation.expect("tokens-only reading");
    assert_eq!((reading.tokens, reading.capacity), (Some(12000 + 1000 * reads()), None));
    std::fs::remove_file(dir.join("context-tokens-only")).unwrap();
    let (_, _, context) = scenario("compact-stale").await;
    assert!(context.observation.is_none(), "a pre-boundary reply must not survive compaction");
    let (_, _, context) = scenario("compact-clears").await;
    assert!(context.observation.is_none(), "a reading before the boundary must be cleared");
    let (_, _, context) = scenario("compact-fresh").await;
    let reading = context.observation.expect("post-compaction reading");
    assert_eq!((reading.tokens, reading.capacity), (Some(12000 + 1000 * reads()), Some(200000)));
}

async fn wait_steerable(browser: &Browser, id: &str) {
    timeout(Duration::from_secs(5), async {
        loop {
            let workspace = browser.request("GET", "/api/workspace", Value::Null).await;
            if workspace["steerable_queued"].as_array().unwrap().iter().any(|v| v == id) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{id} never became eligible for live delivery"));
}

const SDK_ENTRYPOINT_TEST: &str =
    "claude::tests::claude_sdk_normal_entrypoint_streams_stops_and_resumes_once";

fn sdk_fixture() -> tempfile::TempDir {
    let dir = crate::external_path::external_tempdir();
    let node = node_runtime().expect("SDK contract test requires Node.js");
    symlink(node.canonicalize().unwrap(), dir.path().join("node")).unwrap();
    let executable = dir.path().join(RUNNER);
    std::fs::write(&executable, include_str!("../tests/fake_claude_sdk.py")).unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::create_dir(dir.path().join("project")).unwrap();
    std::fs::write(
        dir.path().join("project/CLAUDE.md"),
        "Fixture instructions only.",
    )
    .unwrap();
    dir
}

fn sdk_entrypoint_fixture() -> tempfile::TempDir {
    let dir = sdk_fixture();
    let project = dir.path().join("project");
    std::fs::create_dir(project.join("search")).unwrap();
    std::fs::create_dir(project.join(".git")).unwrap();
    std::fs::write(project.join(".git/config"), "before\n").unwrap();
    symlink(project.join("deny.txt"), project.join("link.txt")).unwrap();
    std::fs::write(project.join("deny.txt"), "First line\nbefore\n").unwrap();
    std::fs::hard_link(project.join("deny.txt"), project.join("hardlink.txt")).unwrap();
    symlink(dir.path(), project.join("outside-dir")).unwrap();
    dir
}

fn sdk_case(dir: &Path, action: &str) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", SDK_ENTRYPOINT_TEST, "--nocapture"])
        .env_clear()
        .env("DECK2_SDK_FIXTURE", dir)
        .env("DECK2_SDK_CASE", action)
        .env("HOME", dir)
        .env("PATH", dir)
        .kill_on_drop(true);
    command
}

async fn run_sdk_case(dir: &Path, action: &str) {
    let started = Instant::now();
    let mut command = sdk_case(dir, action);
    if action == "lead-activity" {
        command.env("DECK2_CLAUDE_STREAM_TIMING", "1");
    }
    let result = command.output().await.unwrap();
    let stdout = String::from_utf8_lossy(&result.stdout);
    let stderr = String::from_utf8_lossy(&result.stderr);
    eprintln!("Claude SDK fixture {action}: {:.2?}", started.elapsed());
    assert!(
        result.status.success() && stdout.contains("1 passed"),
        "Claude SDK fixture {action} failed:\n{stdout}\n{stderr}"
    );
    if action == "late-steering" {
        let diagnostics: Vec<_> = stderr.lines().filter_map(|line| line.strip_prefix("Claude steering ")).collect();
        assert!(diagnostics.iter().any(|line| line.contains("timeout")));
        assert!(diagnostics.iter().any(|line| line.contains("late_accepted")));
        for line in diagnostics {
            assert!(!line.contains("private") && line.len() < 100);
            let count = line.strip_prefix("timeout deadline_ms=")
                .or_else(|| line.strip_prefix("late_accepted elapsed_ms="))
                .or_else(|| line.strip_prefix("turn_boundary pending="));
            assert!(count.is_some_and(|n| n.parse::<u64>().is_ok()));
        }
    }
    if action == "lead-activity" {
        let sample = stderr
            .lines()
            .find_map(|line| line.strip_prefix("Claude Lead stream "))
            .expect("workspace SSE did not publish the timed Lead delta");
        let sample: Value = serde_json::from_str(sample).unwrap();
        assert_eq!(sample["receipt"], "lead-activity");
        let received = sample["sdk_received_ms"].as_u64().unwrap();
        let durable = sample["durable_append_ms"].as_u64().unwrap();
        let published = sample["sse_published_ms"].as_u64().unwrap();
        assert!(received <= durable && durable <= published);
        eprintln!(
            "Claude fixture SDK to durable {} ms, durable to SSE {} ms",
            durable - received,
            published - durable
        );
    }
}

#[tokio::test]
async fn claude_sdk_skips_mcp_discovery_and_retires_stale_reuse() {
    if BRIDGE.is_empty() {
        return;
    }
    let dir = sdk_fixture();
    context::fixture(&dir.path().join(".claude"), "2.2.7");
    std::fs::write(dir.path().join("context-mode-fixture"), "").unwrap();
    std::fs::write(dir.path().join("context-mode-failed"), "").unwrap();
    run_sdk_case(dir.path(), "context-mode").await;
}

async fn verify_context_mode(host: &App, dir: &Path) {
    host.store.lock().unwrap()
        .select_project_folder_with_trust(host.project.as_str(), true).unwrap();
    let browser = Browser::open(host).await;
    browser.request("POST", "/api/sessions", json!({
        "api": API, "id": SESSION, "title": "Claude Context Mode fixture",
        "members": {"lead": {"runnerId": "claude", "modelId": "default"}}
    })).await;
    browser.request("POST", "/api/commands",
        send_command("optional-broken", "persistent-batch:1")).await;
    let first = wait_for(host, "optional-broken", |r| r.phase == Phase::Completed).await;
    let rows = sdk_messages(dir);
    assert_eq!(rows.iter().filter(|row| row["message"]["type"] == "user").count(), 1);
    // The model catalog is separate. Ordinary messages never start a second
    // SDK process just because a Context Mode status would report failure.
    assert_eq!(rows.iter().filter(|row| row["catalog"] == false &&
        row["message"]["request"]["subtype"] == "initialize").count(), 1);
    assert_eq!(rows.iter().filter(|row| row["catalog"] == false &&
        row["message"]["request"]["subtype"] == "mcp_status").count(), 0);
    assert!(host.claude_reuse.loaded_session(SESSION));

    std::fs::remove_file(dir.join("context-mode-failed")).unwrap();
    // Replace the entry point without changing the selected version.
    let server = dir.join(".claude/plugins/cache/context-mode/context-mode/2.2.7/server.mjs");
    let replacement = server.with_extension("replacement");
    std::fs::write(&replacement, "// repaired fixture").unwrap();
    std::fs::rename(replacement, server).unwrap();
    browser.request("POST", "/api/commands",
        send_command("optional-repaired", "persistent-batch:1")).await;
    let second = wait_for(host, "optional-repaired", |r| r.phase == Phase::Completed).await;
    assert_eq!(first.thread, second.thread);
    assert!(!second.startup_timing.unwrap().process_reused);
    let rows = wire_rows(dir);
    assert_eq!(rows.iter().filter(|row| row["message"]["type"] == "user").count(), 2);
    let status = browser.request("GET", "/api/tools/context-mode/runners/claude", Value::Null).await;
    assert_ne!(status["effective"], "tools_observed");
    assert!(status["loaded_version"].is_null());
    assert!(!sdk_messages(dir).iter().any(|row| row["message"]["request"]["subtype"] == "mcp_status"));
}

#[tokio::test]
async fn claude_sdk_startup_usage_rechecks_before_cold_and_warm_dispatch() {
    if BRIDGE.is_empty() {
        return;
    }
    let dir = sdk_fixture();
    run_sdk_case(dir.path(), "usage-proof").await;
}

async fn verify_usage_proof(host: &App, dir: &Path) {
    let browser = Browser::open(host).await;
    browser.request("POST", "/api/sessions", json!({
        "api": API, "id": SESSION, "title": "Claude usage proof",
        "members": {"lead": {"runnerId": "claude", "modelId": "default"}}
    })).await;
    let count = |subtype: &str| {
        sdk_messages(dir).iter().filter(|row| {
            row["catalog"] == false && row["message"]["request"]["subtype"] == subtype
        }).count()
    };
    for (id, prompt, turns) in [("usage-cold", "persistent-batch:1", 1), ("usage-warm", "persistent-batch:2", 2)] {
        std::fs::write(dir.join("missing-credits-once"), "").unwrap();
        browser.request("POST", "/api/commands", send_command(id, prompt)).await;
        let done = wait_for(host, id, |r| {
            matches!(r.phase, Phase::Completed | Phase::Failed) || r.claude_startup_retry.is_some()
        }).await;
        assert_eq!(done.phase, Phase::Completed, "{}", done.detail);
        assert!(done.claude_startup_retry.is_none());
        assert_eq!(done.startup_timing.unwrap().process_reused, turns == 2);
        assert_eq!(count("initialize"), 1);
        assert_eq!(count("get_usage"), 2 * turns);
        assert_eq!(wire_rows(dir).len(), turns);
        assert!(host.claude_reuse.loaded_session(SESSION));
    }
    std::fs::write(dir.join("missing-credits"), "").unwrap();
    for (id, starts) in [("warm-blocked", 1), ("cold-blocked", 2)] {
        browser.request("POST", "/api/commands", send_command(id, "Do not dispatch")).await;
        let blocked = wait_for(host, id, |r| r.phase == Phase::Failed || r.claude_startup_retry.is_some()).await;
        assert_eq!(blocked.phase, Phase::Failed, "{}", blocked.detail);
        assert!(blocked.detail.contains("credits") && !blocked.detail.contains("sign-in"));
        assert!(blocked.dispatch_ms.is_none() && blocked.claude_startup_retry.is_none());
        assert_eq!(wire_rows(dir).len(), 2);
        assert_eq!(count("initialize"), starts);
        assert_eq!(count("get_usage"), 4 + 3 * starts);
    }
}

#[tokio::test]
async fn claude_sdk_startup_retries_and_recovers_undelivered_input() {
    if BRIDGE.is_empty() {
        return;
    }
    for action in ["startup", "auth-timeout", "startup-restart"] {
        let dir = sdk_fixture();
        run_sdk_case(dir.path(), action).await;
    }
}

#[tokio::test]
async fn claude_sdk_provider_retry_is_visible_until_output_resumes() {
    if !BRIDGE.is_empty() {
        let dir = sdk_fixture();
        run_sdk_case(dir.path(), "provider-retry").await;
    }
}

#[tokio::test]
async fn claude_sdk_lead_activity_streams() {
    if BRIDGE.is_empty() {
        return;
    }
    let dir = sdk_fixture();
    run_sdk_case(dir.path(), "lead-activity").await;
}

#[tokio::test]
async fn claude_sdk_live_steering_late_ack_and_restart() {
    if !BRIDGE.is_empty() {
        let dir = sdk_fixture();
        run_sdk_case(dir.path(), "late-steering").await;
    }
}

#[tokio::test]
async fn claude_sdk_live_steering_and_explicit_resend() {
    if BRIDGE.is_empty() {
        return;
    }
    for action in ["steering", "direct-resend"] {
        let dir = sdk_fixture();
        run_sdk_case(dir.path(), action).await;
    }
}

#[tokio::test]
async fn claude_sdk_batches_rapid_deltas_and_reuses_lead_process() {
    if BRIDGE.is_empty() {
        return;
    }
    let dir = sdk_fixture();
    run_sdk_case(dir.path(), "batch-reuse").await;
}

#[tokio::test]
async fn claude_interactive_reservation() {
    if BRIDGE.is_empty() {
        return;
    }
    let dir = sdk_fixture();
    crate::test_python::write_script(
        &dir.path().join("codex"),
        include_str!("../tests/fake_session_native.py"),
    );
    run_sdk_case(dir.path(), "interactive-reservation").await;
}

async fn verify_interactive_reservation(host: &App, dir: &Path) {
    host.store
        .lock()
        .unwrap()
        .select_project_folder_with_trust(host.project.as_str(), true)
        .unwrap();
    let browser = Browser::open(host).await;
    let marker = |name: &str| std::fs::write(dir.join(name), "").unwrap();
    marker("hold-outcomes");
    let mut outcomes = Vec::new();
    for key in ["alpha", "bravo", "charlie"] {
        let session = format!("automatic-{key}");
        browser
            .request(
                "POST",
                "/api/sessions",
                json!({
                    "api": API, "id": session, "title": key,
                    "members": {
                        "lead": {"runnerId":"codex","modelId":"gpt-6.1-sol"},
                        "apply-deep": {"runnerId":"codex","modelId":"gpt-6.1-sol"}
                    }
                }),
            )
            .await;
        let id = format!("seed-{key}");
        let mut seed = send_command(&id, &format!("Waiting-policy seed {key}"));
        seed["session"] = json!(session);
        browser.request("POST", "/api/commands", seed).await;
        wait_for(host, &id, |r| r.phase == Phase::Completed).await;
        let outcome = timeout(Duration::from_secs(8), async {
            loop {
                if let Some(r) = host
                    .store
                    .lock()
                    .unwrap()
                    .all()
                    .unwrap()
                    .into_iter()
                    .find(|r| r.session == session && r.continuation.is_some())
                {
                    break r.id;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("missing automatic continuation");
        if key != "charlie" {
            wait_for(host, &outcome, |r| r.phase == Phase::Running).await;
        }
        outcomes.push(outcome);
    }
    host.pump_queue();
    assert_eq!(host.receipt(&outcomes[2]).unwrap().phase, Phase::Queued);
    browser
        .request(
            "POST",
            "/api/sessions",
            json!({
                "api": API, "id": SESSION, "title": "Interactive Claude",
                "members": {"lead": {"runnerId":"claude","modelId":"default"}}
            }),
        )
        .await;
    let id = "interactive-claude";
    let admitted = browser
        .request(
            "POST",
            "/api/commands",
            send_command(id, "Provider retry fixture"),
        )
        .await;
    assert_eq!(admitted["phase"], "accepted");
    wait_for(host, id, |r| r.phase == Phase::Running).await;
    for outcome in &outcomes[..2] {
        assert_eq!(host.receipt(outcome).unwrap().phase, Phase::Running);
    }
    assert_eq!(host.receipt(&outcomes[2]).unwrap().phase, Phase::Queued);
    for release in [
        "provider-retry-resume",
        "provider-retry-answer",
        "provider-retry-finish",
        "release-outcomes",
    ] {
        marker(release);
    }
    wait_for(host, id, |r| r.phase == Phase::Completed).await;
    for outcome in outcomes {
        wait_for(host, &outcome, |r| r.phase == Phase::Completed).await;
    }
}

#[tokio::test]
async fn claude_sdk_lead_coordinates_with_codex() {
    if BRIDGE.is_empty() {
        return;
    }
    let dir = sdk_fixture();
    let codex = dir.path().join("codex");
    crate::test_python::write_script(&codex, include_str!("../tests/fake_session_native.py"));
    run_sdk_case(dir.path(), "coordination").await;
}

#[tokio::test]
async fn claude_sdk_lead_yolo_permissions_and_process_reuse() {
    if !BRIDGE.is_empty() {
        let dir = sdk_entrypoint_fixture();
        run_sdk_case(dir.path(), "yolo-permissions").await;
        let untrusted = sdk_entrypoint_fixture();
        run_sdk_case(untrusted.path(), "untrusted-yolo").await;
    }
}

// Protects the comparative Claude Lead permission matrix across fresh, reused
// and resumed launches, mode-switch boundaries (queued vs in-flight), and
// untrusted YOLO isolation. Oracle: fake SDK reply log + Deck Decision ledger.
#[tokio::test]
async fn claude_sdk_lead_permission_matrix() {
    if BRIDGE.is_empty() {
        return;
    }
    let dir = sdk_entrypoint_fixture();
    run_sdk_case(dir.path(), "lead-matrix").await;
    let untrusted = sdk_entrypoint_fixture();
    run_sdk_case(untrusted.path(), "lead-matrix-untrusted").await;
}

// Protects the comparative Claude member permission matrix across writable
// (apply-fast) and read-only (investigate) roles, fresh and resumed attempts,
// relay vs YOLO, untrusted isolation, and mandatory protections (protected Git,
// background/sandbox overrides, sensitive Bash, role write/MCP boundaries).
#[tokio::test]
async fn claude_sdk_member_permission_matrix() {
    if BRIDGE.is_empty() {
        return;
    }
    for action in [
        "member-matrix-apply",
        "member-matrix-investigate",
        "member-matrix-untrusted",
    ] {
        let dir = sdk_entrypoint_fixture();
        run_sdk_case(dir.path(), action).await;
    }
}

// The real router, SDK bundle and receipt/queue store run with a fake native
// process. Assert prompt separation across attempts and actual stream identity.
#[tokio::test]
async fn claude_sdk_normal_entrypoint_streams_stops_and_resumes_once() {
    let Some(dir) = std::env::var_os("DECK2_SDK_FIXTURE").map(PathBuf::from) else {
        if BRIDGE.is_empty() {
            eprintln!("Build the embedded SDK first with bun run build");
            return;
        }
        let normal = sdk_entrypoint_fixture();
        run_sdk_case(normal.path(), "normal").await;

        // Keep all SQLite files together. The normal case may leave committed
        // data in its WAL when the test subprocess exits.
        let dir = sdk_entrypoint_fixture();
        std::fs::write(dir.path().join("hold-group"), "").unwrap();
        let started = Instant::now();
        let mut crash = sdk_case(dir.path(), "crash")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(crash.stdout.take().unwrap()).lines();
        timeout(Duration::from_secs(15), async {
            while let Some(line) = lines.next_line().await.unwrap() {
                if line == "SDK ready to simulate host loss" {
                    return;
                }
            }
            panic!("Claude crash fixture exited before the queued turn was saved");
        })
        .await
        .expect("Claude crash fixture timed out");
        crash.kill().await.unwrap();
        eprintln!("Claude SDK fixture crash: {:.2?}", started.elapsed());
        run_sdk_case(dir.path(), "restart").await;
        return;
    };
    const FIRST: &str = "claude-sdk-first-command";
    const SECOND: &str = "claude-sdk-second-command";
    const REJECTED: &str = "claude-sdk-rejected-command";
    let action = std::env::var("DECK2_SDK_CASE").unwrap();
    let host = app(&dir);
    if action == "context-mode" {
        verify_context_mode(&host, &dir).await;
        return;
    }
    if action == "usage-proof" {
        verify_usage_proof(&host, &dir).await;
        return;
    }
    if action == "startup" {
        verify_startup_retry(&host, &dir).await;
        return;
    }
    if action == "auth-timeout" {
        verify_auth_timeout(&host, &dir).await;
        return;
    }
    if action == "late-steering" {
        verify_late_steering(host, &dir).await;
        return;
    }
    if action == "direct-resend" {
        verify_direct_resend(&host, &dir).await;
        return;
    }
    if action == "startup-restart" {
        verify_startup_restart(host, &dir).await;
        return;
    }
    if action == "provider-retry" {
        let browser = Browser::open(&host).await;
        browser.request("POST", "/api/sessions", json!({
            "api": API, "id": SESSION, "title": "Claude retry",
            "members": {"lead": {"runnerId": "claude", "modelId": "default"}}
        })).await;
        let id = "provider-retry";
        browser.request("POST", "/api/commands", send_command(id, "Provider retry fixture")).await;
        let waiting = wait_for(&host, id, |r| r.context.provider_retry.is_some()).await;
        assert_eq!(waiting.phase, Phase::Running);
        let retry = waiting.context.provider_retry.unwrap();
        assert_eq!(retry.http_status, Some(429));
        assert!(retry.retry_at_ms.is_some_and(|time| time > now()));
        std::fs::write(dir.join("provider-retry-resume"), "").unwrap();
        let active = wait_for(&host, id, |r| r.context.provider_retry.is_none()).await;
        assert_eq!(active.phase, Phase::Running);
        std::fs::write(dir.join("provider-retry-answer"), "").unwrap();
        let resumed = wait_for(&host, id, |r| r.text.contains("Resumed")).await;
        assert_eq!(resumed.phase, Phase::Running);
        assert!(resumed.context.provider_retry.is_none());
        std::fs::write(dir.join("provider-retry-finish"), "").unwrap();
        wait_for(&host, id, |r| r.phase == Phase::Completed).await;
        return;
    }
    if action == "lead-activity" {
        verify_lead_activity(&host, &dir).await;
        return;
    }
    if action == "interactive-reservation" {
        verify_interactive_reservation(&host, &dir).await;
        return;
    }
    if action == "coordination" {
        verify_coordination(&host, &dir).await;
        return;
    }
    if action == "batch-reuse" {
        verify_batch_and_reuse(&host, &dir).await;
        return;
    }
    if action == "steering" {
        verify_steering(&host, &dir).await;
        return;
    }
    if action == "lead-matrix" {
        verify_lead_matrix(&host, &dir).await;
        return;
    }
    if action == "lead-matrix-untrusted" {
        verify_lead_matrix_untrusted(&host, &dir).await;
        return;
    }
    if let Some(role) = action.strip_prefix("member-matrix-") {
        verify_member_matrix(&host, &dir, role).await;
        return;
    }
    if action == "restart" {
        let previous = host.receipt(FIRST).unwrap();
        assert_eq!(previous.phase, Phase::Uncertain);
        assert_eq!(previous.text, "Partial");
        assert_eq!(host.receipt(SECOND).unwrap().phase, Phase::Queued);
        host.pump_queue();
        assert_eq!(host.receipt(FIRST).unwrap().phase, Phase::Uncertain);
        assert_eq!(host.receipt(SECOND).unwrap().phase, Phase::Queued);
        std::fs::remove_file(dir.join("hold-group")).unwrap();
        let followup = wait_for(&host, SECOND, |r| r.phase == Phase::Completed).await;
        assert_eq!(followup.thread, previous.thread);
        assert_eq!(answer_text(&followup), "Follow-up finished");
        assert_reused_tool_grant(&previous, &followup);
        let retained = host.receipt(FIRST).unwrap();
        assert_eq!(retained.phase, Phase::Failed);
        assert!(retained.detail.contains("without a confirmed result"));
        assert_eq!(retained.decisions[3].state, DecisionState::Invalidated);
        assert_inputs(&dir, false);
        return;
    }
    host.store
        .lock()
        .unwrap()
        .select_project_folder_with_trust(host.project.as_str(), action != "untrusted-yolo")
        .unwrap();
    std::fs::write(dir.join("unexpected-mcp"), "").unwrap();
    let browser = Browser::open(&host).await;
    let inventory = browser.request("GET", "/api/models", Value::Null).await;
    assert_eq!(inventory["runners"][2]["available"], true, "{inventory}");
    let rows = inventory["runners"][2]["models"].as_array().unwrap();
    let sonnet = rows
        .iter()
        .find(|model| model["modelId"] == "sonnet")
        .expect("Missing native Sonnet alias");
    assert_eq!(sonnet["thinkingLevels"], json!(["low", "high"]));
    let assignment = if action == "normal" {
        json!({"runnerId": RUNNER, "modelId": "sonnet", "thinking": "high"})
    } else {
        json!({"runnerId": RUNNER, "modelId": "default"})
    };
    browser
        .request(
            "POST",
            "/api/sessions",
            json!({
                "api": API, "id": SESSION, "title": "Claude SDK fixture",
                "members":{"lead":assignment}
            }),
        )
        .await;
    if action == "untrusted-yolo" {
        host.store
            .lock()
            .unwrap()
            .set_approvals(SESSION, "yolo")
            .unwrap();
        assert_new_tool_review(
            &host,
            &browser,
            SESSION,
            "untrusted-mcp",
            "Repeat tool call",
        )
        .await;
        return;
    }
    host.store
        .lock()
        .unwrap()
        .set_approvals(SESSION, "relay")
        .unwrap();
    if action == "yolo-permissions" {
        let mut thread = None;
        for (mode, id, prompt, answer, process_reused) in [
            (
                "relay",
                "relay-read",
                "Read workspace",
                "Read allowed",
                false,
            ),
            (
                "relay",
                "relay-read-again",
                "Read workspace",
                "Read allowed",
                true,
            ),
            (
                "yolo",
                "yolo-tools",
                "Exercise YOLO permissions",
                "YOLO permissions verified",
                false,
            ),
            (
                "yolo",
                "yolo-read-again",
                "Read workspace",
                "Read allowed",
                true,
            ),
            (
                "relay",
                "relay-after-yolo",
                "Exercise relay replay",
                "Relay replay denied",
                false,
            ),
        ] {
            host.store
                .lock()
                .unwrap()
                .set_approvals(SESSION, mode)
                .unwrap();
            browser
                .request("POST", "/api/commands", send_command(id, prompt))
                .await;
            let receipt = wait_for(&host, id, |r| {
                matches!(r.phase, Phase::Completed | Phase::Failed) || !r.decisions.is_empty()
            })
            .await;
            assert!(receipt.decisions.is_empty(), "{id} created a Decision");
            assert_eq!(receipt.phase, Phase::Completed, "{id}: {}", receipt.detail);
            assert_eq!(answer_text(&receipt), answer);
            assert_eq!(
                receipt.startup_timing.unwrap().process_reused,
                process_reused,
                "{id}"
            );
            if let Some(initial_thread) = &thread {
                assert_eq!(receipt.thread.as_ref(), Some(initial_thread), "{id}");
            } else {
                thread = receipt.thread;
            }
        }
        host.store
            .lock()
            .unwrap()
            .set_approvals(SESSION, "yolo")
            .unwrap();
        browser
            .request(
                "POST",
                "/api/commands",
                send_command("revoked-yolo", "Check revoked YOLO"),
            )
            .await;
        wait_for(&host, "revoked-yolo", |r| r.phase == Phase::Running).await;
        browser
            .request(
                "POST",
                &format!("/api/sessions/{SESSION}/grants/revoke"),
                Value::Null,
            )
            .await;
        std::fs::write(dir.join("release-yolo-permission"), "").unwrap();
        let revoked = wait_for(&host, "revoked-yolo", |r| {
            matches!(r.phase, Phase::Completed | Phase::Failed) || !r.decisions.is_empty()
        })
        .await;
        assert!(revoked.decisions.is_empty());
        assert_eq!(revoked.phase, Phase::Completed, "{}", revoked.detail);
        assert_eq!(answer_text(&revoked), "Revoked permission denied");
        return;
    }
    browser
        .request("POST", "/api/commands", send_command(FIRST, "First turn"))
        .await;
    let settled_history = if action == "normal" { 63 } else { 0 };
    for (index, (tool, response)) in [
        ("Read", "allow_once"),
        ("Glob", "deny"),
        ("mcp__foreign__secret_status", "allow_session"),
    ]
    .into_iter()
    .enumerate()
    {
        let index = if index == 0 { index } else { index + settled_history };
        let receipt = wait_for(&host, FIRST, |r| r.decisions.len() > index).await;
        let decision = &receipt.decisions[index];
        assert_eq!(decision.state, DecisionState::Pending);
        if tool == "Glob" && settled_history > 0 {
            assert_eq!(index, 64);
            assert!(
                receipt.decisions[..index]
                    .iter()
                    .all(|d| d.state == DecisionState::Delivered)
            );
        }
        let workspace = browser.request("GET", "/api/workspace", Value::Null).await;
        let active = workspace["receipts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|value| value["id"] == FIRST)
            .unwrap();
        let presentation = &active["decisions"][index]["presentation"];
        assert_eq!(active["decisions"][index]["id"], decision.id);
        assert_eq!(presentation["validated"], true);
        assert_eq!(
            presentation["responses"],
            if response == "allow_session" {
                json!(["allow_once", "allow_session", "deny"])
            } else {
                json!(["allow_once", "deny"])
            }
        );
        assert_eq!(presentation["details"]["tool"], tool);
        if tool == "Read" {
            assert_eq!(
                presentation["details"]["input"]["file_path"],
                json!(dir.join("project/CLAUDE.md"))
            );
            // Hold the first native reply while seeding settled history. Once
            // Read is delivered, the SDK's next request sees 64 closed decisions.
            if settled_history > 0 {
                host.change(FIRST, |receipt| {
                    receipt.decisions.extend((0..settled_history).map(|i| {
                        let mut settled = decision.clone();
                        settled.id = format!("settled-fixture-{i}");
                        settled.item = settled.id.clone();
                        settled.request = settled.id.clone();
                        settled.native = None;
                        settled.state = DecisionState::Delivered;
                        settled.delivered_ms = Some(now());
                        settled
                    }));
                })
                .unwrap();
            }
        }
        let mut body = json!({"api":API, "command_id":Uuid::new_v4().to_string(),
            "expected_revision":decision.revision, "response":{"type":response}});
        if response == "allow_session" {
            let option = &presentation["permission_policy"]["options"][0];
            assert_eq!(option["kind"], "exact");
            assert_eq!(option["survives_host_restart"], true);
            body["scope_option_id"] = option["id"].clone();
        }
        browser
            .request(
                "POST",
                &format!("/api/decisions/{}/responses", decision.id),
                body,
            )
            .await;
    }
    let first = wait_for(&host, FIRST, |r| {
        r.text == "Partial" && r.decisions.len() == 4 + settled_history
    })
    .await;
    let live_decisions = first.decisions.iter().filter(|d| d.native.is_some());
    for (decision, allowed) in live_decisions.zip([true, false, true]) {
        assert_eq!(decision.state, DecisionState::Delivered);
        assert!(decision.delivered_ms.is_some());
        assert_eq!(decision.grant_consumed, allowed);
    }
    assert_eq!(first.decisions.last().unwrap().state, DecisionState::Pending);
    assert_eq!(
        std::fs::read_to_string(dir.join("project/.git/config")).unwrap(),
        "before\n"
    );
    assert!(!dir.join("new.txt").exists());
    assert!(!dir.join("project/missing.txt").exists());
    let queued = browser
        .request("POST", "/api/commands", send_command(SECOND, "Follow up"))
        .await;
    assert_eq!(queued["phase"], "queued");
    if action == "crash" {
        println!("SDK ready to simulate host loss");
        std::future::pending::<()>().await;
    }
    browser
        .request(
            "POST",
            &format!("/api/commands/{FIRST}/cancel"),
            json!({"api":API,"session":SESSION}),
        )
        .await;
    let stopped = wait_for(&host, FIRST, |r| r.phase == Phase::Cancelled).await;
    assert_eq!(stopped.text, "Partial");
    assert_eq!(stopped.decisions.last().unwrap().state, DecisionState::Invalidated);
    let second = wait_for(&host, SECOND, |r| r.phase == Phase::Completed).await;
    assert_eq!(answer_text(&second), "Follow-up finished");
    assert_reused_tool_grant(&first, &second);
    assert_eq!(second.thread, first.thread);
    assert_eq!(second.model.as_deref(), Some("fixture-model"));
    // Protects Lead context: the CLI's current-request reading (window 200000, not the
    // 167000 compaction threshold and not cumulative usage) is bound to this exact turn.
    // Oracle: SDK getContextUsage contract (totalTokens/rawMaxTokens).
    let usage = second.context.turn_usage.as_ref().expect("Lead result usage");
    assert_eq!(usage.cached_read_tokens, Some(900));
    assert_eq!(usage.attempt, second.attempt);
    let reading = second.context.observation.as_ref().expect("Lead context reading");
    assert_eq!(reading.basis, "claude-context-usage");
    assert_eq!(
        (reading.capacity, reading.model_id.as_deref()),
        (Some(200000), Some("fixture-model"))
    );
    assert!(reading.tokens.is_some_and(|t| (13000..200000).contains(&t) && t % 1000 == 0));
    assert_eq!(
        (Some(&reading.native_thread_id), Some(&reading.native_turn_id), &reading.attempt),
        (second.thread.as_ref(), second.turn.as_ref(), &second.attempt)
    );
    assert!(!second.context.compacted);
    assert_eq!(
        second
            .configuration
            .as_ref()
            .unwrap()
            .runner
            .as_ref()
            .unwrap()
            .model
            .as_deref(),
        Some("sonnet")
    );
    // A catalog change after assignment must stop before dispatch, with the same
    // fresh inventory visible when the dialog is opened again.
    std::fs::write(dir.join("remove-effort"), "").unwrap();
    let refreshed = browser.request("GET", "/api/models", Value::Null).await;
    let refreshed = refreshed["runners"][2]["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|model| model["modelId"] == "sonnet")
        .unwrap();
    assert_eq!(refreshed["thinkingLevels"], json!(["low"]));
    const REMOVED: &str = "claude-sdk-removed-effort";
    browser
        .request(
            "POST",
            "/api/commands",
            send_command(REMOVED, "Do not deliver stale selection"),
        )
        .await;
    let rejected = wait_for(&host, REMOVED, |r| r.phase == Phase::Failed).await;
    assert_eq!(rejected.dispatch_ms, None);
    assert!(
        rejected
            .detail
            .contains("no longer offers the selected model or effort")
    );
    std::fs::remove_file(dir.join("remove-effort")).unwrap();
    // Preflight must check actual SDK account metadata before releasing input.
    std::fs::write(dir.join("reject-billing"), "").unwrap();
    browser
        .request(
            "POST",
            "/api/commands",
            send_command(REJECTED, "Do not deliver"),
        )
        .await;
    let rejected = wait_for(&host, REJECTED, |r| r.phase == Phase::Failed).await;
    assert_eq!(rejected.dispatch_ms, None);
    std::fs::remove_file(dir.join("reject-billing")).unwrap();
    std::fs::write(dir.join("credits-enabled"), "").unwrap();
    const CREDITS: &str = "claude-sdk-credits-command";
    browser
        .request(
            "POST",
            "/api/commands",
            send_command(CREDITS, "Do not use credits"),
        )
        .await;
    let rejected = wait_for(&host, CREDITS, |r| r.phase == Phase::Failed).await;
    assert_eq!(rejected.dispatch_ms, None);
    assert!(rejected.detail.contains("usage credits are enabled"));
    std::fs::write(dir.join("reject-billing"), "").unwrap();
    assert_inputs(&dir, true);
    std::fs::remove_file(dir.join("reject-billing")).unwrap();
    std::fs::remove_file(dir.join("credits-enabled")).unwrap();
    assert_new_tool_review(&host, &browser, SESSION, "changed-mcp", "Changed arguments").await;

    const OTHER_SESSION: &str = "other-claude-session";
    browser
        .request(
            "POST",
            "/api/sessions",
            json!({
                "api": API, "id": OTHER_SESSION, "title": "Isolated Claude authority",
                "members": {"lead": assignment}
            }),
        )
        .await;
    host.store
        .lock()
        .unwrap()
        .set_approvals(OTHER_SESSION, "relay")
        .unwrap();
    assert_new_tool_review(
        &host,
        &browser,
        OTHER_SESSION,
        "other-session-mcp",
        "Repeat tool call",
    )
    .await;

    // A newly admitted turn can resume after the CLI changes. The exact
    // previous MCP grant stays bound to the executable that issued it.
    let executable = dir.join(RUNNER);
    let old_digest = file_digest(&executable).unwrap();
    let mut upgraded = std::fs::read(&executable).unwrap();
    upgraded.extend_from_slice(b"\n# Upgraded CLI fixture\n");
    std::fs::write(&executable, upgraded).unwrap();
    let new_digest = file_digest(&executable).unwrap();
    assert_ne!(old_digest, new_digest);
    const UPGRADED: &str = "claude-sdk-after-upgrade";
    assert_new_tool_review(&host, &browser, SESSION, UPGRADED, "Repeat tool call").await;
    assert_eq!(host.receipt(UPGRADED).unwrap().thread, first.thread);
    let native = host
        .store
        .lock()
        .unwrap()
        .session_by_id(SESSION)
        .unwrap()
        .native
        .unwrap();
    assert_eq!(native.provenance.unwrap().executable, new_digest);

    const PENDING_REVOKE: &str = "pending-revoke-mcp";
    browser
        .request(
            "POST",
            "/api/commands",
            send_command(PENDING_REVOKE, "Changed arguments"),
        )
        .await;
    let pending = wait_for(&host, PENDING_REVOKE, |r| !r.decisions.is_empty()).await;
    assert_eq!(pending.decisions[0].state, DecisionState::Pending);
    browser
        .request(
            "POST",
            &format!("/api/sessions/{SESSION}/grants/revoke"),
            Value::Null,
        )
        .await;
    let revoked = wait_for(&host, PENDING_REVOKE, |r| r.phase == Phase::Completed).await;
    assert_eq!(answer_text(&revoked), "Tool denied");
    assert_eq!(revoked.decisions[0].state, DecisionState::Invalidated);
    assert_new_tool_review(&host, &browser, SESSION, "revoked-mcp", "Repeat tool call").await;
    browser
        .request("POST", "/api/commands", send_command("choose-any", "Choose Any"))
        .await;
    let pending = wait_for(&host, "choose-any", |r| !r.decisions.is_empty()).await;
    let [decision] = pending.decisions.as_slice() else {
        panic!("Expected one pending MCP request");
    };
    assert_eq!(decision.state, DecisionState::Pending);
    let presentation = crate::permission_policy::view(decision).unwrap();
    let options = presentation["options"].as_array().unwrap();
    assert_eq!(options[0]["kind"], "exact");
    let any = options
        .iter()
        .find(|o| o["kind"] == "mcp_tool_any")
        .unwrap();
    browser
        .request(
            "POST",
            &format!("/api/decisions/{}/responses", decision.id),
            json!({"api":API, "command_id":Uuid::new_v4().to_string(),
                "expected_revision":decision.revision, "response":{"type":"allow_session"},
                "scope_option_id":any["id"]}),
        )
        .await;
    wait_for(&host, "choose-any", |r| r.phase == Phase::Completed).await;
    browser
        .request(
            "POST",
            "/api/commands",
            send_command(
                "any-mcp-reuse",
                "Use the same tool with different arguments",
            ),
        )
        .await;
    let reused = wait_for(&host, "any-mcp-reuse", |r| r.phase == Phase::Completed).await;
    assert_eq!(answer_text(&reused), "Follow-up finished");
    assert_eq!(
        reused.decisions[0].native.as_ref().unwrap().resolution_provenance,
        Some(deck2_shared::PermissionProvenance::ReusedGrant {
            source_decision: decision.id.clone(),
        })
    );
    assert_new_tool_review(
        &host,
        &browser,
        OTHER_SESSION,
        "any-other-session",
        "Repeat tool call",
    )
    .await;
    assert_new_tool_review(
        &host,
        &browser,
        SESSION,
        "any-other-tool",
        "Use a different tool",
    )
    .await;
    browser
        .request(
            "POST",
            "/api/commands",
            send_command("outside-grep", "Search outside the workspace"),
        )
        .await;
    let outside = wait_for(&host, "outside-grep", |r| r.phase == Phase::Completed).await;
    assert_eq!(answer_text(&outside), "Tool denied");
    assert!(outside.decisions.is_empty());
    // The CLI fixture checks permit and denial replies. Only rejected Bash
    // commands should produce permission cards in relay mode.
    host.store.lock().unwrap().set_approvals(SESSION, "relay").unwrap();
    browser
        .request("POST", &format!("/api/sessions/{SESSION}/grants/revoke"), Value::Null)
        .await;
    browser
        .request("POST", "/api/commands", send_command("ordinary-flow", "Ordinary flow"))
        .await;
    let mut prompted: Vec<String> = vec![];
    let flow = loop {
        let receipt = wait_for(&host, "ordinary-flow", |r| {
            r.phase == Phase::Completed
                || r.decisions.iter().any(|d| d.state == DecisionState::Pending)
        })
        .await;
        let Some(decision) = receipt
            .decisions
            .iter()
            .find(|d| d.state == DecisionState::Pending)
        else {
            break receipt;
        };
        let workspace = browser.request("GET", "/api/workspace", Value::Null).await;
        let shown = workspace["receipts"].as_array().unwrap().iter()
            .find(|v| v["id"] == "ordinary-flow").unwrap()["decisions"]
            .as_array().unwrap().iter().find(|v| v["id"] == decision.id).unwrap().clone();
        let options = shown["presentation"]["permission_policy"]["options"].as_array().cloned().unwrap_or_default();
        let tool = shown["presentation"]["details"]["tool"].as_str().unwrap_or("?").to_owned();
        // Visible protected Git carries no session scope and is denied here.
        let protected = tool == "Bash" && options.iter().all(|o| o["kind"] == "exact") && options.len() <= 1
            && decision.native.as_ref().unwrap().permission.is_none();
        let broad = options.last().filter(|o| o["kind"] != "exact");
        prompted.push(format!("{tool}:{}", broad.map_or("exact-only", |o| o["kind"].as_str().unwrap())));
        let mut body = json!({"api":API, "command_id":Uuid::new_v4().to_string(),
            "expected_revision":decision.revision,
            "response":{"type": if protected {"deny"} else {"allow_session"}}});
        if !protected && let Some(o) = broad.or(options.first()) {
            body["scope_option_id"] = o["id"].clone();
        }
        browser
            .request("POST", &format!("/api/decisions/{}/responses", decision.id), body)
            .await;
    };
    assert_eq!(
        prompted,
        // Any Bash use (user decision): only visible protected Git stays exact-only.
        ["Bash:exact-only", "Bash:exact-only", "Bash:exact-only", "Bash:exact-only",
         "Bash:exact-only", "Bash:bash_any", "Bash:exact-only"],
    );
    assert_eq!(answer_text(&flow), "Flow finished");
    assert_eq!(flow.decisions.len(), prompted.len());
    let commands: Vec<Value> = flow.decisions.iter().map(|d| {
        let parameters: Value = serde_json::from_str(&d.native.as_ref().unwrap().parameters).unwrap();
        parameters["_meta"]["tool_params"]["command"].clone()
    }).collect();
    assert_eq!(json!(commands), json!([
        "git checkout -- f", "printf ready; git clean -fd", "(git status && git stash drop)",
        "git reset --hard HEAD", "setsid git reset --hard", "rm -rf x", "git-reset --hard",
    ]));
    const DIRECT_RELAY: &str = "direct-claude-relay";
    browser
        .request(
            "POST",
            "/api/commands",
            send_command(DIRECT_RELAY, "Direct workspace edits"),
        )
        .await;
    let receipt = wait_for(&host, DIRECT_RELAY, |r| {
        r.phase == Phase::Completed || !r.decisions.is_empty()
    })
    .await;
    assert!(
        receipt.decisions.is_empty(),
        "Ordinary Claude writes must apply directly"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("project/nested/direct.txt")).unwrap(),
        "after\n".repeat(11000)
    );
    assert_eq!(std::fs::read_to_string(dir.join("escape.txt")).unwrap(), "escaped");
    host.store
        .lock()
        .unwrap()
        .set_trust(&host.project, false)
        .unwrap();
    // A changed trust boundary must not resume the old transcript, and it must
    // not block the user either: Deck starts a new transcript with its history.
    let previous_thread = host
        .store
        .lock()
        .unwrap()
        .session_by_id(SESSION)
        .unwrap()
        .native
        .unwrap()
        .thread;
    const INCOMPATIBLE: &str = "claude-sdk-changed-namespace";
    browser
        .request(
            "POST",
            "/api/commands",
            send_command(INCOMPATIBLE, "Continue across namespaces"),
        )
        .await;
    let replaced = wait_for(&host, INCOMPATIBLE, |r| !r.phase.active() && r.phase != Phase::Queued).await;
    assert_eq!(
        replaced.phase,
        Phase::Completed,
        "{}\n{}",
        replaced.detail,
        std::fs::read_to_string(dir.join("fixture-error")).unwrap_or_default()
    );
    assert!(
        replaced
            .native_reset
            .as_deref()
            .is_some_and(|notice| notice.contains("trust setting")),
        "{replaced:?}"
    );
    assert_ne!(replaced.thread.as_deref(), Some(previous_thread.as_str()));

    const UNTRUSTED: &str = "direct-claude-untrusted";
    let mut command = send_command(UNTRUSTED, "Untrusted workspace edit");
    command["fresh"] = json!(true);
    browser.request("POST", "/api/commands", command).await;
    let receipt = wait_for(&host, UNTRUSTED, |r| {
        r.phase == Phase::Completed || !r.decisions.is_empty()
    })
    .await;
    assert!(receipt.decisions.is_empty());
    assert!(!dir.join("project/untrusted.txt").exists());
}

fn assert_reused_tool_grant(source_turn: &Receipt, later_turn: &Receipt) {
    let [decision] = later_turn.decisions.as_slice() else {
        panic!("Expected one recorded MCP invocation");
    };
    assert_eq!(decision.state, DecisionState::Delivered);
    assert!(decision.grant_consumed);
    let source_tool = source_turn
        .decisions
        .iter()
        .find(|d| {
            d.resolution
                .as_ref()
                .is_some_and(|r| r.response == deck2_shared::DecisionResponse::AllowSession)
        })
        .unwrap();
    assert_eq!(
        decision.native.as_ref().unwrap().resolution_provenance,
        Some(deck2_shared::PermissionProvenance::ReusedGrant {
            source_decision: source_tool.id.clone(),
        })
    );
}

async fn assert_new_tool_review(
    host: &App,
    browser: &Browser,
    session: &str,
    id: &str,
    prompt: &str,
) {
    let mut command = send_command(id, prompt);
    command["session"] = json!(session);
    browser.request("POST", "/api/commands", command).await;
    let receipt = wait_for(host, id, |r| !r.decisions.is_empty()).await;
    let decision = &receipt.decisions[0];
    assert_eq!(decision.state, DecisionState::Pending);
    browser
        .request(
            "POST",
            &format!("/api/decisions/{}/responses", decision.id),
            json!({
                "api": API, "command_id": Uuid::new_v4().to_string(),
                "expected_revision": decision.revision, "response": {"type":"deny"}
            }),
        )
        .await;
    let completed = wait_for(host, id, |r| r.phase == Phase::Completed).await;
    assert_eq!(answer_text(&completed), "Tool denied");
    assert!(!completed.decisions[0].grant_consumed);
}

fn assert_inputs(dir: &Path, explicit_stop: bool) {
    let wire = std::fs::read_to_string(dir.join("wire")).unwrap();
    let frames = wire
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    // Host loss can close the SDK input pipe before the old process exits.
    // Both that interrupt and an explicit Stop belong to the original turn.
    let interrupts: Vec<_> = frames
        .iter()
        .filter(|frame| frame["message"]["request"]["subtype"] == "interrupt")
        .collect();
    assert!(interrupts.iter().all(|frame| frame["resume"] == false));
    if explicit_stop {
        assert!(!interrupts.is_empty());
    }
    let users: Vec<_> = frames
        .iter()
        .filter(|frame| frame["message"]["type"] == "user")
        .collect();
    assert_eq!(users.len(), 2);
    assert!(!frames.iter().any(|frame| {
        let reply = &frame["message"]["response"];
        reply["request_id"] == "permission-hold" && reply["response"]["behavior"] == "allow"
    }));
    assert_eq!(
        std::fs::read_to_string(dir.join("project/deny.txt")).unwrap(),
        "First line\nbefore\n"
    );
    assert_eq!(users[0]["message"]["message"]["content"], "First turn");
    assert_eq!(users[1]["message"]["message"]["content"], "Follow up");
    assert_eq!(users[0]["resume"], false);
    assert_eq!(users[1]["resume"], true);
    assert_eq!(users[0]["thread"], users[1]["thread"]);
    for user in users {
        assert_eq!(
            user["model"],
            if explicit_stop {
                json!("sonnet")
            } else {
                Value::Null
            }
        );
        assert_eq!(
            user["effort"],
            if explicit_stop {
                json!("high")
            } else {
                Value::Null
            }
        );
    }
}

// Oracle: independently admitted Claude and Codex members are separate native
// processes, so they must run together and leave the Lead free for the user.
async fn verify_parallel(host: &App, dir: &Path) {
    host.store.lock().unwrap().select_project_folder_with_trust(host.project.as_str(), true).unwrap();
    let browser = Browser::open(host).await;
    browser.request("POST", "/api/sessions", json!({
        "api":API,"id":SESSION,"title":"Parallel members","members":{
            "lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"},
            "investigate":{"runnerId":"codex","modelId":"gpt-6.1-sol"},
            "quality":{"runnerId":"codex","modelId":"gpt-6.1-sol"},
            "apply-deep":{"runnerId":"codex","modelId":"gpt-6.1-sol"},
        }
    })).await;
    for (revision, member) in [(1, "investigate"), (2, "quality")] {
        browser.request("POST", &format!("/api/sessions/{SESSION}/assignments"), json!({
            "api":API,"memberId":member,"expectedRevision":revision,
            "assignment":{"runnerId":"claude","modelId":"sonnet","thinking":"high"},
        })).await;
    }
    browser.request("POST", "/api/commands", send_command("delegates-three", "Delegate fixture parallel")).await;
    wait_for(host, "delegates-three", |r| r.phase == Phase::Completed).await;
    let ids: Vec<String> = std::fs::read_to_string(dir.join("parallel-tasks")).unwrap().lines().map(str::to_owned).collect();
    assert_eq!(ids.len(), 3);
    let pids = timeout(Duration::from_secs(8), async {
        loop {
            let store = host.store.lock().unwrap();
            let attempts: Vec<_> = ids.iter().map(|id| store.task(id).unwrap().attempts[0].clone()).collect();
            if attempts.iter().all(|a| a.phase == Phase::Running && a.native_pid.is_some()) {
                return attempts.iter().map(|a| a.native_pid.unwrap() as i32).collect::<Vec<_>>();
            }
            drop(store);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("two Claude members and one Codex member never ran at the same time");
    let distinct: HashSet<_> = pids.iter().collect();
    assert_eq!(distinct.len(), 3, "each member owns its own native process");
    assert!(pids.iter().all(|pid| !process_group_stopped(*pid)), "all three processes are alive together");
    let claude_running = || std::fs::read_dir(&dir).unwrap().filter_map(Result::ok).filter(|e| e.file_name().to_string_lossy().starts_with("member-running-")).count();
    timeout(Duration::from_secs(8), async {
        while claude_running() < 2 || !dir.join("codex-member-running").is_file() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("both Claude native sessions and the Codex turn must be live together");
    assert_eq!(claude_running(), 2, "two distinct Claude native sessions");
    assert!(dir.join("codex-member-running").is_file());
    // The Lead is free: a new user message dispatches while all members run.
    browser.request("POST", "/api/commands", send_command("lead-stays-free", "Answer while members run")).await;
    wait_for(host, "lead-stays-free", |r| r.phase == Phase::Completed).await;
    assert!(ids.iter().all(|id| host.store.lock().unwrap().task(id).unwrap().attempts[0].phase == Phase::Running));
    let project = dir.join("project");
    member_git(&project, &["-c", "core.fsmonitor=false", "commit", "--only", "--allow-empty", "-m", "after-start commit"]);
    std::fs::write(project.join("after-start.txt"), "new after dispatch\n").unwrap();
    std::fs::write(dir.join("release-member"), "").unwrap();
    std::fs::write(dir.join("release-parallel"), "").unwrap();
    timeout(Duration::from_secs(10), async {
        loop {
            if ids.iter().all(|id| host.store.lock().unwrap().task(id).unwrap().attempts[0].phase == Phase::Completed) { return; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("parallel members did not settle");
}

#[tokio::test]
async fn claude_and_codex_members_run_simultaneously_while_lead_stays_free() {
    if BRIDGE.is_empty() {
        eprintln!("Build the embedded SDK first with bun run build");
        return;
    }
    run_member_fixture("codex", "parallel").await;
}

async fn member_state(browser: &Browser, session: &str, matches: impl Fn(&Value) -> bool) -> Value {
    timeout(Duration::from_secs(10), async {
        loop {
            let workspace = browser.request("GET", "/api/workspace", Value::Null).await;
            if let Some(task) = workspace["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["session"] == session && matches(t))
            {
                return task.clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("Claude member state did not arrive")
}

async fn member_outcome(host: &App, task: &Value) -> Receipt {
    timeout(Duration::from_secs(10), async {
        loop {
            let outcomes = host
                .store
                .lock()
                .unwrap()
                .all()
                .unwrap()
                .into_iter()
                .filter(|r| {
                    r.continuation
                        .as_ref()
                        .is_some_and(|c| task["id"] == c.task)
                })
                .collect::<Vec<_>>();
            assert!(outcomes.len() <= 1);
            if let Some(outcome) = outcomes.into_iter().next() {
                let terminal = |r: &Receipt| !r.phase.active() && r.phase != Phase::Queued;
                let outcome = wait_for(host, &outcome.id, |r| {
                    r.phase == Phase::Running || terminal(r)
                })
                .await;
                if outcome.phase == Phase::Running && is_receipt(&outcome) {
                    let dir = Path::new(&host.project).parent().unwrap();
                    let task = task["id"].as_str().unwrap();
                    std::fs::write(dir.join(format!("claude-member-outcome-{task}")), "").unwrap();
                }
                return wait_for(host, &outcome.id, terminal).await;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("Exactly one Claude member outcome")
}

// Protects runner admission, member-scoped authority and its result lifecycle.
// Both Leads delegate through their native transports. Only native processes
// are fakes; the browser API, scheduler, MCP, store and Claude SDK are real.
#[tokio::test]
async fn claude_sdk_member_assignments_and_outcomes() {
    let Some(dir) = std::env::var_os("DECK2_MEMBER_FIXTURE").map(PathBuf::from) else {
        if BRIDGE.is_empty() {
            eprintln!("Build the embedded SDK first with bun run build");
            return;
        }
        if std::env::var_os("DECK2_BROWSER_FIXTURE").is_some() {
            run_member_fixture("claude", "browser").await;
            return;
        }
        for (runner, stage) in [("codex", "normal"), ("codex", "usage-blocked"), ("claude", "normal"), ("claude", "crash")] {
            run_member_fixture(runner, stage).await;
        }
        return;
    };
    let runner = std::env::var("DECK2_MEMBER_LEAD").unwrap();
    let host = app(&dir);
    let stage = std::env::var("DECK2_MEMBER_STAGE").unwrap_or_default();
    if stage == "parallel" {
        verify_parallel(&host, &dir).await;
        return;
    }
    if stage == "investigate-resume" {
        verify_investigate_resume(&host, &dir).await;
        return;
    }
    if stage == "guidance" {
        verify_guidance(&host, &dir, &runner).await;
        return;
    }
    if stage == "resume" {
        verify_member_resume(host, &dir, &runner).await;
        return;
    }
    if matches!(stage.as_str(), "apply" | "apply-yolo") {
        verify_bash(&host, &dir, &runner, stage == "apply-yolo").await;
        return;
    }
    if stage == "restart" {
        let task = std::fs::read_to_string(dir.join("claude-member-complete")).unwrap();
        let a = &host.store.lock().unwrap().task(&task).unwrap().attempts[0].clone();
        assert_eq!(a.phase, Phase::Uncertain);
        let pid = a.native_pid.unwrap() as i32;
        assert!(!process_group_stopped(pid));
        host.pump_queue();
        assert_eq!(
            host.store.lock().unwrap().task(&task).unwrap().attempts[0].phase,
            Phase::Uncertain
        );
        std::fs::write(dir.join("release-member-after-restart"), "").unwrap();
        let outcome = member_outcome(&host, &json!({"id":task})).await;
        assert_eq!(outcome.phase, Phase::Completed, "{}", outcome.detail);
        assert_eq!(answer_text(&outcome), "Observed interrupted Claude member");
        let mut store = host.store.lock().unwrap();
        let settled = &store.task(&task).unwrap().attempts[0].clone();
        assert_eq!(settled.phase, Phase::Failed);
        assert!(settled.report.is_none() && settled.settled_ms.is_some());
        assert!(process_group_stopped(pid));
        store.enqueue_task_outcome(&task, &a.id).unwrap();
        assert_eq!(
            store
                .all()
                .unwrap()
                .iter()
                .filter(|r| r.continuation.is_some())
                .count(),
            1
        );
        assert_eq!(
            member_dispatches(&dir, a.native_session.as_deref().unwrap()),
            1
        );
        return;
    }
    host.store
        .lock()
        .unwrap()
        .select_project_folder_with_trust(host.project.as_str(), true)
        .unwrap();
    let browser = Browser::open(&host).await;
    browser.request("POST", "/api/sessions", json!({
        "api":API,"id":SESSION,"title":"Claude member fixture","members":{
            "lead":{"runnerId":runner,"modelId":if runner == RUNNER {"default"} else {"gpt-6.1-sol"}},
            "investigate":{"runnerId":"codex","modelId":"gpt-6.1-sol"},
        }
    })).await;
    let assigned = browser
        .request(
            "POST",
            &format!("/api/sessions/{SESSION}/assignments"),
            json!({
                "api":API,"memberId":"investigate","expectedRevision":1,
                "assignment":{"runnerId":"claude","modelId":"sonnet","thinking":"high"},
            }),
        )
        .await;
    assert_eq!(
        assigned["contract"]["members"]["investigate"]["thinking"],
        "high"
    );

    if stage == "normal" {
        std::fs::write(dir.join("external.txt"), "fixture").unwrap();
        std::fs::write(dir.join("review-user-mcp"), "").unwrap();
        std::fs::write(dir.join("unexpected-mcp"), "").unwrap();
    }
    // A Codex Lead isolates the member's usage reads and user messages on the Claude wire.
    let recover_usage = runner == "codex" && stage == "normal";
    if recover_usage {
        std::fs::write(dir.join("missing-credits-once"), "").unwrap();
    } else if stage == "usage-blocked" {
        std::fs::write(dir.join("missing-credits"), "").unwrap();
    }
    let id = "delegates-claude-member";
    let prompt = if runner == RUNNER {
        "delegate-claude-member"
    } else {
        "Delegate fixture investigate member"
    };
    browser
        .request("POST", "/api/commands", send_command(id, prompt))
        .await;
    if runner == RUNNER {
        wait_for(&host, id, |r| r.phase == Phase::Running).await;
        std::fs::write(dir.join("claude-member-lead-complete"), "").unwrap();
    }
    let origin = wait_for(&host, id, |r| r.phase == Phase::Completed).await;
    let usage_reads = || sdk_messages(&dir).iter().filter(|row| {
        row["catalog"] == false && row["message"]["request"]["subtype"] == "get_usage"
    }).count();
    if stage == "usage-blocked" {
        let task = member_state(&browser, SESSION, |t| t["attempts"][0]["phase"] == "failed").await;
        let settled = host.store.lock().unwrap().task(task["id"].as_str().unwrap()).unwrap();
        assert!(settled.attempts[0].detail.contains("credits"));
        assert_eq!(usage_reads(), 3);
        assert!(wire_rows(&dir).is_empty());
        return;
    }
    if let Some(scenario) = stage.strip_prefix("protocol-") {
        let task = member_state(&browser, SESSION, |t| {
            matches!(t["attempts"][0]["phase"].as_str(), Some("completed" | "failed"))
        }).await;
        let settled = &host.store.lock().unwrap()
            .task(task["id"].as_str().unwrap()).unwrap().attempts[0];
        if scenario == "text-start" {
            assert_eq!(settled.phase, Phase::Completed, "{}", settled.detail);
            assert_eq!(settled.text, "Before tools. After tools.");
            assert_eq!(settled.report.as_ref().unwrap().text, "Fixture final report");
        } else {
            assert_eq!(settled.phase, Phase::Failed, "{}", settled.detail);
            assert!(settled.report.is_none());
            let expected = if scenario == "unknown" {
                "Unexpected Claude member bridge event (future_event-2)"
            } else {
                "Unexpected Claude member bridge event"
            };
            assert_eq!(settled.detail, expected);
        }
        return;
    }
    if stage == "browser" {
        // Serve the real router to an external Chromium driver and hold the member open.
        let listener = tokio::net::TcpListener::bind(HOST).await.unwrap();
        let router = crate::server::router(host.clone());
        tokio::spawn(async move {
            axum::serve(listener, router.into_make_service_with_connect_info::<std::net::SocketAddr>()).await.unwrap();
        });
        std::fs::write(dir.join("serve-ready"), &browser.cookie).unwrap();
        while !dir.join("browser-done").exists() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        return;
    }
    if stage == "normal" {
        verify_user_mcp_permission(&host, &browser, id, true).await;
        let review = wait_for_mcp_decisions(&host, id, 4).await;
        let bash = review.decisions.iter().find(|d| d.state == DecisionState::Pending).unwrap();
        let native = bash.native.as_ref().unwrap();
        assert!(bash.task.is_some() && native.identity.is_none() && native.permission.is_none());
        let params: Value = serde_json::from_str(&native.parameters).unwrap();
        assert_eq!(params["_meta"]["tool_params"]["command"], "touch read-only-bash");
        browser.request("POST", &format!("/api/decisions/{}/responses", bash.id), json!({
            "api":API, "command_id":Uuid::new_v4().to_string(), "expected_revision":bash.revision,
            "response":{"type":"deny"},
        })).await;
        if recover_usage {
            assert_eq!(usage_reads(), 2);
            assert_eq!(wire_rows(&dir).len(), 1);
        }
    }
    let running = member_state(&browser, SESSION, |t| {
        t["attempts"][0]["phase"] == "running"
            && t["attempts"][0]["first_output_ms"].is_number()
            && t["attempts"][0]["context"]["observation"].is_object()
            && dir.join("member-scoped").is_file()
    })
    .await;
    assert_eq!(running["attempts"][0]["phase"], "running");
    let a = &running["attempts"][0];
    // Member context is keyed to this attempt's native session/message and survives concurrency
    // because each member has its own bridge process.
    let reading = &a["context"]["observation"];
    assert_eq!(reading["basis"], "claude-context-usage");
    assert_eq!(reading["capacity"], 200000);
    assert_eq!(reading["attempt"], a["id"]);
    assert_eq!(reading["native_thread_id"], a["native_session"]);
    assert_eq!(reading["native_turn_id"], a["native_message"]);
    assert_eq!(a["provenance"]["runner"], RUNNER);
    assert_eq!(
        a["provenance"]["content"],
        digest(
            crate::session_roles::Role::packaged_instructions("investigate")
                .unwrap()
                .as_bytes()
        )
    );
    assert_eq!(a["configuration"]["native"]["runner"], RUNNER);
    assert_eq!(a["requested_model"], "sonnet");
    assert_eq!(a["observed_model"], "fixture-model");
    let native_session = std::fs::read_to_string(dir.join("member-scoped")).unwrap();
    assert_eq!(a["native_session"], native_session);
    assert_ne!(origin.thread.as_deref(), Some(native_session.as_str()));
    let task = running["id"].as_str().unwrap();
    let attempt = a["id"].as_str().unwrap();
    let exchanges = browser
        .request(
            "GET",
            &format!("/api/sessions/{SESSION}/tasks/{task}/attempts/{attempt}/exchanges?limit=32"),
            Value::Null,
        )
        .await;
    assert!(
        exchanges["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| message["role"] == "investigate" && message["text"] == "Partial")
    );

    // Auto-allowed tool calls surface as bounded live steps for this attempt only.
    let activity = browser
        .request("GET", &format!("/api/sessions/{SESSION}/activity"), Value::Null)
        .await;
    let steps = activity["steps"].as_array().unwrap();
    let all = activity.to_string();
    assert!(!all.contains("fixture-private") && !all.contains("fixture-secret-value") && !all.contains("fixture-script-secret") && !all.contains("nested-sibling"));
    let mine: Vec<&Value> = steps.iter().filter(|s| s["attempt"] == attempt).collect();
    assert!(mine.iter().any(|s| s["kind"] == "commandExecution" && s["args"].as_str().unwrap().starts_with("git status")));
    assert!(mine.iter().any(|s| s["tool"] == "Read" && s["status"] == "done"), "{all}");
    let live = activity["members"].as_array().unwrap().iter().find(|m| m["attempt"] == attempt).unwrap();
    assert_eq!(live["status"], "running");
    assert_eq!(live["kind"], "commandExecution");

    if stage == "crash" {
        println!("Ready for Claude member host loss");
        std::future::pending::<()>().await;
    }
    let project = dir.join("project");
    member_git(&project, &["-c", "core.fsmonitor=false", "commit", "--only", "--allow-empty", "-m", "after-start commit"]);
    std::fs::write(project.join("after-start.txt"), "new after dispatch\n").unwrap();
    std::fs::write(dir.join("release-member"), "").unwrap();
    let outcome = member_outcome(&host, &running).await;
    assert_eq!(outcome.phase, Phase::Completed, "{}", outcome.detail);
    assert_eq!(outcome.thread, origin.thread);
    {
        let mut store = host.store.lock().unwrap();
        let completed = store.task(task).unwrap();
        let a = &completed.attempts[0];
        let usage = a.context.turn_usage.as_ref().expect("member result usage");
        assert_eq!(usage.cached_write_tokens, Some(75));
        assert_eq!(usage.attempt, a.id);
        assert_eq!(a.report.as_ref().unwrap().text, "Claude member report");
        assert_eq!(a.treatments.len(), 1);
        assert!(a.settled_ms.is_some());
        assert!(process_group_stopped(a.native_pid.unwrap() as i32));
        store.enqueue_task_outcome(task, attempt).unwrap();
        store.enqueue_task_outcome(task, attempt).unwrap();
    }

    if runner == RUNNER {
        std::fs::remove_file(dir.join("member-scoped")).unwrap();
        browser
            .request(
                "POST",
                "/api/commands",
                send_command("lead-starts-member-stop", "delegate-claude-member-stop"),
            )
            .await;
        wait_for(&host, "lead-starts-member-stop", |r| {
            r.phase == Phase::Running
        })
        .await;
        std::fs::write(dir.join("claude-member-lead-stop"), "").unwrap();
        wait_for(&host, "lead-starts-member-stop", |r| {
            r.phase == Phase::Completed
        })
        .await;
        let running_stop = member_state(&browser, SESSION, |t| {
            t["id"] != task && dir.join("member-scoped").is_file()
        })
        .await;
        let cancelled_task = running_stop["id"].as_str().unwrap();
        let cancelled_attempt = running_stop["attempts"][0]["id"].as_str().unwrap();
        browser
            .request(
                "POST",
                &format!("/api/tasks/{cancelled_task}/attempts/{cancelled_attempt}/cancel"),
                json!({"api":API}),
            )
            .await;
        let cancelled = member_state(&browser, SESSION, |t| {
            t["id"] == cancelled_task && t["attempts"][0]["phase"] == "cancelled"
        })
        .await;
        assert!(dir.join("grant-revoked").is_file());
        assert!(cancelled["attempts"][0]["report"].is_null());
        assert!(process_group_stopped(
            cancelled["attempts"][0]["native_pid"].as_i64().unwrap() as i32
        ));
        let stop_outcome = member_outcome(&host, &cancelled).await;
        assert_eq!(stop_outcome.phase, Phase::Completed);
        assert_eq!(answer_text(&stop_outcome), "Observed stopped Claude member");
    }

    // Confirm durable provenance and that duplicate notification does not create
    // another native dispatch after reopening the state database.
    drop(browser);
    drop(host);
    let reopened = app(&dir);
    reopened.pump_queue();
    assert_eq!(member_outcome(&reopened, &running).await.id, outcome.id);
    assert_eq!(
        reopened.store.lock().unwrap().task(task).unwrap().attempts[0]
            .native_session
            .as_deref(),
        Some(native_session.as_str())
    );
    assert_eq!(member_dispatches(&dir, &native_session), 1);
}

#[tokio::test]
async fn claude_member_protocol_text_starts() {
    run_member_fixture("codex", "protocol-text-start").await;
}

#[tokio::test]
async fn claude_member_protocol_unknown_events() {
    for stage in ["protocol-unknown", "protocol-unsafe", "protocol-oversized"] {
        run_member_fixture("codex", stage).await;
    }
}

#[tokio::test]
async fn claude_sdk_bash_approvals_and_outcomes() {
    if BRIDGE.is_empty() {
        eprintln!("Build the embedded SDK first with bun run build");
        return;
    }
    for runner in ["codex", "claude"] {
        run_member_fixture(runner, "apply").await;
    }
}

#[tokio::test]
async fn claude_apply_uses_yolo_after_toggle_during_the_lead_turn() {
    if BRIDGE.is_empty() {
        return;
    }
    run_member_fixture("claude", "apply-yolo").await;
}

// The real SDK must use --resume with the previously acknowledged member
// session. The fixture's correction value exists only in that transcript.
#[tokio::test]
async fn codex_lead_resumes_claude_member() {
    if !BRIDGE.is_empty() {
        run_member_fixture("codex", "resume").await;
    }
}

// Protects live Lead guidance to a running Claude member through the real SDK
// bridge. Only the native processes are fixtures: no subscription is used.
#[tokio::test]
async fn codex_lead_guides_running_claude_member() {
    if !BRIDGE.is_empty() {
        run_member_fixture("codex", "guidance").await;
    }
}

#[tokio::test]
async fn claude_lead_guides_running_claude_member() {
    if !BRIDGE.is_empty() {
        run_member_fixture("claude", "guidance").await;
    }
}

#[tokio::test]
async fn claude_lead_resumes_claude_member() {
    if !BRIDGE.is_empty() {
        run_member_fixture("claude", "resume").await;
    }
}

#[tokio::test]
async fn claude_lead_resumes_adopted_investigation() {
    if BRIDGE.is_empty() {
        eprintln!("Build the embedded SDK first with bun run build");
        return;
    }
    run_member_fixture("claude", "investigate-resume").await;
}

async fn verify_investigate_resume(host: &App, dir: &Path) {
    host.store.lock().unwrap().select_project_folder_with_trust(&host.project, true).unwrap();
    let browser = Browser::open(host).await;
    browser.request("POST", "/api/sessions", json!({
        "api":API, "id":SESSION, "title":"Adopted investigation continuation",
        "members":{
            "lead":{"runnerId":"claude","modelId":"default"},
            "investigate":{"runnerId":"claude","modelId":"sonnet","thinking":"high"},
        },
    })).await;
    let first = resume_fixture_step(host, &browser, "seed", None, 1, Phase::Completed).await;
    assert_eq!(first.treatments.last().unwrap().disposition, "adopted");
    let task = std::fs::read_to_string(dir.join("resume-task")).unwrap();
    let thread = first.native_session.as_deref().unwrap();
    let key: String = host.project.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let transcript = dir.join(".claude/projects").join(key).join(format!("{thread}.jsonl"));
    let entry: Value = serde_json::from_str(&std::fs::read_to_string(&transcript).unwrap()).unwrap();
    let secret = entry["context"].as_str().unwrap();
    assert!(!first.report.as_ref().unwrap().text.contains(secret));

    for (step, number) in [("correct", 2), ("native", 3)] {
        let corrected = resume_fixture_step(host, &browser, step, Some(&task), number, Phase::Completed).await;
        assert_eq!(corrected.native_session.as_deref(), Some(thread));
        assert_ne!(corrected.authority, first.authority);
        assert_eq!(corrected.report.unwrap().text, secret);
        assert_eq!(member_dispatches(dir, thread), number);
    }

    std::fs::remove_file(transcript).unwrap();
    let missing = resume_fixture_step(host, &browser, "native", Some(&task), 4, Phase::Failed).await;
    assert!(missing.dispatch_ms.is_none());
    assert!(missing.report.is_none());
    assert_eq!(missing.treatments.len(), 1);
    assert_eq!(missing.treatments[0].disposition, "followup_required");
    assert!(missing.treatments[0].report.is_none());
    assert_eq!(member_dispatches(dir, thread), 3);
}

async fn verify_member_resume(host: App, dir: &Path, runner: &str) {
    host.store.lock().unwrap().select_project_folder_with_trust(&host.project, true).unwrap();
    let browser = Browser::open(&host).await;
    browser.request("POST", "/api/sessions", json!({
        "api":API, "id":SESSION, "title":"Claude member continuation fixture",
        "members":{
            "lead":{"runnerId":runner,"modelId":if runner == RUNNER {"default"} else {"gpt-6.1-sol"}},
            "apply-fast":{"runnerId":"claude","modelId":"sonnet","thinking":"high"},
        },
    })).await;
    let first = resume_fixture_step(&host, &browser, "seed", None, 1, Phase::Completed).await;
    let task = std::fs::read_to_string(dir.join("resume-task")).unwrap();
    let thread = first.native_session.as_ref().unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("project/continuity.txt")).unwrap(), "first");

    drop(browser);
    drop(host);
    let host = app(dir);
    let browser = Browser::open(&host).await;
    let corrected = resume_fixture_step(&host, &browser, "correct", Some(&task), 2, Phase::Completed).await;
    assert_eq!(corrected.native_session.as_ref(), Some(thread));
    assert_ne!(corrected.authority, first.authority);
    assert_eq!(std::fs::read_to_string(dir.join("project/continuity.txt")).unwrap(), "context-from-transcript");
    assert_eq!(member_dispatches(dir, thread), 2);
    assert_ne!(corrected.native_message, first.native_message);
    if runner != RUNNER {
        return;
    }

    let read_selection = |a: &deck2_shared::TaskAttempt| {
        serde_json::from_str::<Value>(a.structured.as_deref().unwrap()).unwrap()["selection"].clone()
    };
    let fresh = resume_fixture_step(&host, &browser, "fresh", Some(&task), 3, Phase::Completed).await;
    assert_ne!(fresh.native_session.as_ref(), Some(thread));
    assert_eq!(read_selection(&fresh)["reason"], "forced-fresh");

    let assigned = browser.request("POST", &format!("/api/sessions/{SESSION}/assignments"), json!({
        "api":API, "memberId":"apply-fast", "expectedRevision":1,
        "assignment":{"runnerId":"claude","modelId":"sonnet","thinking":"low"},
    })).await;
    assert_eq!(assigned["contract"]["members"]["apply-fast"]["thinking"], "low");
    // The active session assignment cannot replace the recorded task assignment.
    // Change the disposable executable to exercise a genuine binding mismatch.
    use std::io::Write as _;
    writeln!(std::fs::OpenOptions::new().append(true).open(dir.join(RUNNER)).unwrap(),
        "# fixture executable identity changed").unwrap();
    let changed = resume_fixture_step(&host, &browser, "mismatch", Some(&task), 4, Phase::Completed).await;
    assert_ne!(changed.native_session, fresh.native_session);
    assert_eq!(read_selection(&changed)["reason"], "native-binding-mismatch");
    assert_eq!(changed.configuration.as_ref().unwrap().session_contract.as_ref().unwrap()
        .members["apply-fast"].thinking.as_deref(), Some("high"));

    let project = dir.join("project");
    let key: String = project.to_str().unwrap().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let transcript = |a: &deck2_shared::TaskAttempt| {
        dir.join(".claude/projects").join(&key).join(format!("{}.jsonl", a.native_session.as_deref().unwrap()))
    };
    std::fs::remove_file(transcript(&changed)).unwrap();
    let missing = resume_fixture_step(&host, &browser, "missing", Some(&task), 5, Phase::Completed).await;
    assert_ne!(missing.native_session, changed.native_session);
    assert_eq!(read_selection(&missing)["reason"], "native-session-not-found");
    assert_eq!(member_dispatches(dir, missing.native_session.as_deref().unwrap()), 1);

    let unavailable = transcript(&missing);
    let contents = std::fs::read(&unavailable).unwrap();
    std::fs::write(&unavailable, "corrupt").unwrap();
    let corrupt = resume_fixture_step(&host, &browser, "corrupt", Some(&task), 6, Phase::Failed).await;
    assert!(corrupt.dispatch_ms.is_none());
    assert_eq!(read_selection(&corrupt)["reason"], "native-transcript-unavailable");
    assert_eq!(member_dispatches(dir, missing.native_session.as_deref().unwrap()), 1);
    std::fs::write(&unavailable, contents).unwrap();

    let seed = resume_fixture_step(&host, &browser, "fresh", Some(&task), 7, Phase::Completed).await;
    let foreign = resume_fixture_step(&host, &browser, "foreign", Some(&task), 8, Phase::Failed).await;
    assert!(foreign.dispatch_ms.is_some());
    assert!(foreign.native_session.is_none() && foreign.report.is_none());
    assert_eq!(member_dispatches(dir, seed.native_session.as_deref().unwrap()), 2);
    assert_eq!(std::fs::read_to_string(project.join("continuity.txt")).unwrap(), "fresh");
    let wire = std::fs::read_to_string(dir.join("wire")).unwrap();
    assert_eq!(wire.lines().filter(|line| {
        let row: Value = serde_json::from_str(line).unwrap();
        row["message"]["type"] == "user" && row["message"]["message"]["content"]
            .as_str().is_some_and(|prompt| prompt.ends_with("continuity-foreign"))
    }).count(), 1);
}

async fn resume_fixture_step(
    host: &App, browser: &Browser, step: &str, task: Option<&str>, number: usize, expected: Phase,
) -> deck2_shared::TaskAttempt {
    let prompt = format!("member-resume-{step}");
    let id = format!("{prompt}-{number}");
    browser.request("POST", "/api/commands", send_command(&id, &prompt)).await;
    let dir = Path::new(&host.project).parent().unwrap();
    let claude_lead = std::env::var("DECK2_MEMBER_LEAD").as_deref() == Ok(RUNNER);
    if claude_lead {
        wait_for(host, &id, |r| r.phase == Phase::Running).await;
        std::fs::write(dir.join(format!("resume-lead-{step}")), "").unwrap();
    }
    let lead = wait_for(host, &id, |r| !r.phase.active() && r.phase != Phase::Queued).await;
    assert_eq!(lead.phase, Phase::Completed, "{step}: {}", lead.detail);
    let row = member_state(browser, SESSION, |t| {
        task.is_none_or(|task| t["id"] == task)
            && t["attempts"][number - 1]["settled_ms"].is_number()
    }).await;
    let task = row["id"].as_str().unwrap();
    let a = host.store.lock().unwrap().task(task).unwrap().attempts[number - 1].clone();
    assert_eq!(a.phase, expected, "{step}: {}", a.detail);
    let outcome = timeout(Duration::from_secs(10), async {
        loop {
            if let Some(r) = host.store.lock().unwrap().all().unwrap().into_iter().find(
                |r| r.continuation.as_ref().is_some_and(|c| c.task == task && c.attempt == a.id)
            ) { break r.id; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();
    if claude_lead {
        wait_for(host, &outcome, |r| r.phase == Phase::Running).await;
        std::fs::write(dir.join(format!("resume-outcome-{number}")), "").unwrap();
    }
    let completed = wait_for(host, &outcome, |r| !r.phase.active() && r.phase != Phase::Queued).await;
    assert_eq!(completed.phase, Phase::Completed, "{}", completed.detail);
    assert_eq!(host.store.lock().unwrap().all().unwrap().iter().filter(|r|
        r.continuation.as_ref().is_some_and(|c| c.task == task && c.attempt == a.id)
    ).count(), 1);
    host.store.lock().unwrap().task(task).unwrap().attempts[number - 1].clone()
}

async fn run_member_fixture(runner: &str, stage: &str) {
    let dir = crate::external_path::external_tempdir();
    let node = node_runtime().unwrap().canonicalize().unwrap();
    let fixture_node = dir.path().join("node");
    if let Some(scenario) = stage.strip_prefix("protocol-") {
        std::fs::write(&fixture_node, format!(r#"#!/usr/bin/python3
import json, os, sys

if len(sys.argv) < 5 or sys.argv[4] != "member":
    os.execv({node}, [{node}, *sys.argv[1:]])

scenario = "{scenario}"
thread = sys.argv[3]

def emit(event_type, **fields):
    print(json.dumps(dict(type=event_type, session_id=thread, **fields)), flush=True)

json.loads(sys.stdin.readline())
emit("ready")
assert json.loads(sys.stdin.readline())["type"] == "send"
emit("init", model="fixture-model")
if scenario == "text-start":
    emit("text_start")
    emit("delta", text="Before tools. ")
    emit("activity", id="tool", phase="started", kind="tool", tool="Read")
    emit("activity", id="tool", phase="completed", kind="tool", tool="Read")
    emit("text_start")
    emit("delta", text="After tools.")
    emit("result", outcome="completed", text="Fixture final report")
else:
    kind = {{"unknown": "future_event-2", "unsafe": "private\nvalue", "oversized": "x" * 49}}[scenario]
    emit(kind, payload="private fixture payload")
    assert json.loads(sys.stdin.readline())["type"] == "stop"
"#, node = json!(node))).unwrap();
        std::fs::set_permissions(&fixture_node, std::fs::Permissions::from_mode(0o700)).unwrap();
    } else {
        symlink(node, fixture_node).unwrap();
    }
    let cli = dir.path().join(RUNNER);
    std::fs::write(&cli, include_str!("../tests/fake_claude_sdk.py")).unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
    let codex = dir.path().join("codex");
    crate::test_python::write_script(&codex, include_str!("../tests/fake_session_native.py"));
    let primary = dir.path().join("primary");
    std::fs::create_dir(&primary).unwrap();
    member_git(&primary, &["init", "-b", "main"]);
    std::fs::write(primary.join("CLAUDE.md"), "Fixture only.").unwrap();
    std::fs::write(primary.join("tracked.txt"), "base\n").unwrap();
    member_git(&primary, &["add", "."]);
    member_git(&primary, &["commit", "-m", "base commit"]);
    member_git(&primary, &["worktree", "add", "-b", "linked", "../project"]);
    let project = dir.path().join("project");
    if matches!(stage, "resume" | "investigate-resume") {
        std::fs::write(dir.path().join("resume-fixture"), "").unwrap();
    }
    if stage == "investigate-resume" {
        std::fs::write(dir.path().join("investigate-resume-fixture"), "").unwrap();
    }
    if stage == "browser" {
        std::fs::write(dir.path().join("browser-fixture"), "").unwrap();
        std::fs::write(std::env::var("DECK2_BROWSER_FIXTURE").unwrap(), dir.path().to_str().unwrap()).unwrap();
    }
    if stage == "parallel" {
        std::fs::write(dir.path().join("parallel-fixture"), "").unwrap();
    }
    if matches!(stage, "apply" | "apply-yolo") {
        std::fs::write(dir.path().join("apply-fixture"), "").unwrap();
        if stage == "apply-yolo" {
            std::fs::write(dir.path().join("apply-yolo"), "").unwrap();
        }
        std::fs::write(project.join("Makefile"),
            "test:\n\t@test \"$$(cat expected.txt)\" = edited\n\t@echo test-passed\n"
        ).unwrap();
    }
    member_git(&primary, &["commit", "--allow-empty", "-m", "main-only commit"]);
    member_git(&project, &["commit", "--allow-empty", "-m", "linked-only commit"]);
    std::fs::write(project.join("tracked.txt"), "updated\n").unwrap();
    std::fs::write(project.join("untracked.txt"), "new\n").unwrap();
    std::fs::write(primary.join("primary-only.txt"), "not assigned").unwrap();
    std::fs::write(project.join("staged.txt"), "staged\n").unwrap();
    member_git(&project, &["add", "staged.txt"]);
    let helper = dir.path().join("git-helper");
    std::fs::write(&helper, format!("#!/bin/sh\ntouch '{}'\n", dir.path().join("unexpected-git-helper").display())).unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
    member_git(&primary, &["config", "core.fsmonitor", helper.to_str().unwrap()]);
    let command = |stage: &str| {
        let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "claude::tests::claude_sdk_member_assignments_and_outcomes", "--nocapture"])
            .env_clear()
            .env("DECK2_MEMBER_FIXTURE", dir.path())
            .env("DECK2_MEMBER_LEAD", runner)
            .env("DECK2_MEMBER_STAGE", stage)
            .env("HOME", dir.path())
            .env("PATH", dir.path())
            .kill_on_drop(true);
        command
    };
    let stage = if stage == "crash" {
        std::fs::write(dir.path().join("member-crash"), "").unwrap();
        let mut child = command("crash").stdout(Stdio::piped()).spawn().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        timeout(Duration::from_secs(15), async {
            while let Some(line) = lines.next_line().await.unwrap() {
                if line == "Ready for Claude member host loss" {
                    return;
                }
            }
            panic!("Claude member fixture exited before the member was running");
        })
        .await
        .unwrap();
        child.kill().await.unwrap();
        "restart"
    } else {
        stage
    };
    let result = command(stage).output().await.unwrap();
    assert!(
        result.status.success(),
        "{runner}/{stage}: {}\n{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr),
        std::fs::read_to_string(dir.path().join("fixture-error")).unwrap_or_default(),
    );
}

async fn resolve_bash(
    host: &App, browser: &Browser, origin: &str, command: Option<&str>, allow: bool,
) {
    let receipt = timeout(Duration::from_secs(10), async {
        loop {
            let receipt = host.receipt(origin).unwrap();
            if receipt.decisions.iter().any(|d| d.state == DecisionState::Pending) {
                return receipt;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }).await.expect("Native Bash should enter Deck's review flow");
    let decision = receipt.decisions.iter().find(|d| d.state == DecisionState::Pending).unwrap();
    let issued: Value = serde_json::from_str(&decision.native.as_ref().unwrap().parameters).unwrap();
    let project = Path::new(&host.project);
    let reusable = issued["_meta"]["tool_params"]["command"].as_str().is_some_and(|command| crate::permission_bounds::bash_reusable(command, project, project));
    assert!(decision.native.as_ref().unwrap().identity.is_some(), "reviewed Bash keeps its scope material");
    let _ = reusable;
    if let Some(command) = command {
        let parameters: Value = serde_json::from_str(&decision.native.as_ref().unwrap().parameters).unwrap();
        assert_eq!(parameters["_meta"]["tool_params"]["command"], command);
    }
    browser.request("POST", &format!("/api/decisions/{}/responses", decision.id), json!({
        "api":API, "command_id":Uuid::new_v4().to_string(), "expected_revision":decision.revision,
        "response":{"type":if allow {"allow_once"} else {"deny"}},
    })).await;
}

// Protects single-use Bash consent, both delegation paths and owned teardown.
// The external CLI wire fixture starts real make and shell processes after SDK
// authorization. Installed Claude Code is exercised separately.
async fn verify_bash(host: &App, dir: &Path, runner: &str, yolo: bool) {
    host.store.lock().unwrap().select_project_folder_with_trust(&host.project, true).unwrap();
    let browser = Browser::open(host).await;
    browser.request("POST", "/api/sessions", json!({
        "api":API, "id":SESSION, "title":"Claude Bash fixture",
        "members":{
            "lead":{"runnerId":runner,"modelId":if runner == RUNNER {"default"} else {"gpt-6.1-sol"}},
            "apply-fast":{"runnerId":"claude","modelId":"sonnet","thinking":"high"},
        },
    })).await;
    let root = "apply-fixture-origin";
    let prompt = if runner == RUNNER { "delegate-claude-apply" } else { "Delegate fixture apply-fast member" };
    browser.request("POST", "/api/commands", send_command(root, prompt)).await;
    if runner == RUNNER {
        wait_for(host, root, |r| r.phase == Phase::Running).await;
        if yolo {
            host.store.lock().unwrap().set_approvals(SESSION, "yolo").unwrap();
        }
        std::fs::write(dir.join("claude-apply-lead-running"), "").unwrap();
    }
    let origin = wait_for(host, root, |r| r.phase == Phase::Completed).await;
    if !yolo {
        resolve_bash(host, &browser, root, Some("rm -rf should-not-exist"), false).await;
    }
    let delegated = member_state(&browser, SESSION, |task| task["owner"] == "apply-fast").await;
    let task = delegated["id"].as_str().unwrap().to_owned();
    let outcome = member_outcome(host, &json!({"id":task})).await;
    assert_eq!(outcome.phase, Phase::Completed, "{}", outcome.detail);
    assert_eq!(outcome.thread, origin.thread);
    assert_eq!(host.receipt(root).unwrap().decisions.len(), usize::from(!yolo));
    assert!(!dir.join("project/should-not-exist").exists());
    assert!(!dir.join("project/unsafe").exists());
    {
        let mut store = host.store.lock().unwrap();
        let attempt = store.task(&task).unwrap().attempts.remove(0);
        assert_eq!(attempt.configuration.as_ref().unwrap().session_contract.as_ref().unwrap().approvals,
            if yolo { "yolo" } else { "relay" });
        assert_eq!(attempt.report.unwrap().text, "make test exited 0: test-passed");
        assert!(process_group_stopped(attempt.native_pid.unwrap() as i32));
        store.enqueue_task_outcome(&task, &attempt.id).unwrap();
        store.enqueue_task_outcome(&task, &attempt.id).unwrap();
        assert_eq!(store.all().unwrap().iter().filter(|r| r.continuation.as_ref().is_some_and(|c| c.task == task)).count(), 1);
    }
    if runner != RUNNER || yolo {
        return;
    }
    browser.request("POST", "/api/commands", send_command("direct-claude-bash", "lead-make")).await;
    let built = wait_for(host, "direct-claude-bash", |r| r.phase == Phase::Completed).await;
    assert_eq!(answer_text(&built), "make test exited 0: test-passed");
    assert!(built.decisions.is_empty());

    let other = "bash-independent";
    browser.request("POST", "/api/sessions", json!({
        "api":API, "id":other, "title":"Independent session",
        "members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"}},
    })).await;
    let mut independent = send_command("other-session", "Waiting-policy hold bash-independent");
    independent["session"] = json!(other);
    browser.request("POST", "/api/commands", independent).await;
    wait_for(host, "other-session", |r| r.phase == Phase::Running).await;
    browser.request("POST", "/api/commands", send_command("stop-claude-bash", "lead-bash-hold")).await;
    resolve_bash(host, &browser, "stop-claude-bash", None, true).await;
    let descendant = timeout(Duration::from_secs(8), async {
        loop {
            if let Ok(pid) = std::fs::read_to_string(dir.join("bash-descendant"))
                && let Ok(pid) = pid.trim().parse::<i32>() {
                    return pid;
                }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    assert!(descendant > 1 && !absent(descendant));
    browser.request("POST", "/api/commands/stop-claude-bash/cancel", Value::Null).await;
    let stopped = wait_for(host, "stop-claude-bash", |r| r.phase == Phase::Cancelled).await;
    assert!(absent(descendant));
    assert!(process_group_stopped(stopped.native_pid.unwrap() as i32));
    assert_eq!(host.receipt("other-session").unwrap().phase, Phase::Running);
    std::fs::write(dir.join("release-bash-independent"), "").unwrap();
    wait_for(host, "other-session", |r| r.phase == Phase::Completed).await;
}

// The fixture Lead executes the tool calls this test writes, over its own
// authenticated session MCP transport.
async fn drive(dir: &Path, serial: &mut usize, name: &str, arguments: Value) -> Value {
    let request = dir.join(format!("drive-{serial}.json"));
    let output = dir.join(format!("drive-{serial}.out"));
    *serial += 1;
    let staged = request.with_extension("stage");
    std::fs::write(&staged, json!({"name":name,"arguments":arguments}).to_string()).unwrap();
    std::fs::rename(staged, &request).unwrap();
    timeout(Duration::from_secs(30), async {
        loop {
            if let Ok(text) = std::fs::read_to_string(&output) {
                return serde_json::from_str::<Value>(&text).unwrap();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("Lead fixture did not answer")
}

// A tool-level error is returned as such; success is the tool's JSON body.
fn driven(reply: &Value) -> Result<Value, String> {
    let result = reply.get("result").unwrap_or(reply);
    let text = result["content"][0]["text"].as_str().unwrap_or("").to_owned();
    if reply.get("error").is_some() || result["isError"] == true {
        return Err(text);
    }
    Ok(serde_json::from_str(&text).unwrap())
}

fn sdk_messages(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("wire")).unwrap().lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect()
}

fn wire_rows(dir: &Path) -> Vec<Value> {
    sdk_messages(dir).into_iter()
        .filter(|row| row["message"]["type"] == "user")
        .collect()
}

fn steers(dir: &Path, thread: &str) -> Vec<Value> {
    wire_rows(dir).into_iter()
        .filter(|row| row["thread"] == thread && row["message"]["priority"] == "next")
        .collect()
}

// Oracle: the member's own native session receives the Lead's correction once,
// the original dispatch is never repeated, and every other target is refused.
async fn verify_guidance(host: &App, dir: &Path, runner: &str) {
    host.store.lock().unwrap().select_project_folder_with_trust(host.project.as_str(), true).unwrap();
    let browser = Browser::open(host).await;
    browser.request("POST", "/api/sessions", json!({
        "api":API,"id":SESSION,"title":"Member guidance","members":{
            "lead":{"runnerId":runner,"modelId":if runner == RUNNER {"default"} else {"gpt-6.1-sol"}},
            "investigate":{"runnerId":"codex","modelId":"gpt-6.1-sol"},
            "quality":{"runnerId":"codex","modelId":"gpt-6.1-sol"},
        }
    })).await;
    crate::member_guidance::set_confirm_window_for_test(1500);
    for (revision, member) in [(1, "investigate"), (2, "quality")] {
        browser.request("POST", &format!("/api/sessions/{SESSION}/assignments"), json!({
            "api":API,"memberId":member,"expectedRevision":revision,
            "assignment":{"runnerId":"claude","modelId":"sonnet","thinking":"high"},
        })).await;
    }
    browser.request("POST", "/api/commands", send_command("drives-lead", "Drive Lead tools")).await;
    wait_for(host, "drives-lead", |r| r.phase == Phase::Running).await;
    timeout(Duration::from_secs(8), async { while !dir.join("drive-lead").is_file() { tokio::time::sleep(Duration::from_millis(10)).await; } })
        .await.expect("Lead fixture is not driving tools");
    let mut n = 0;
    let first = driven(&drive(dir, &mut n, "deck_delegate", json!({"agent":"investigate","task":"Hold Claude member for guidance"})).await).unwrap();
    let second = driven(&drive(dir, &mut n, "deck_delegate", json!({"agent":"quality","task":"Hold Claude member for withheld guidance"})).await).unwrap();
    let (first, second) = (first["taskId"].as_str().unwrap().to_owned(), second["taskId"].as_str().unwrap().to_owned());
    let attempt = |task: &str| host.store.lock().unwrap().task(task).unwrap().attempts[0].clone();
    timeout(Duration::from_secs(15), async {
        loop {
            let ready = |task: &str| { let a = attempt(task); a.phase == Phase::Running && a.guidance_open && dir.join(format!("member-running-{}", a.native_session.clone().unwrap_or_default())).is_file() };
            if ready(&first) && ready(&second) { return; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("both Claude members must be running and open to guidance");
    let (a, b) = (attempt(&first), attempt(&second));
    let (a_thread, b_thread) = (a.native_session.clone().unwrap(), b.native_session.clone().unwrap());
    assert_ne!(a_thread, b_thread);
    assert_eq!(a.native_message.as_deref(), Some(a.id.as_str()));
    let args = |task: &str, att: &str, thread: &str, turn: &str, text: &str| json!({
        "taskId":task,"attemptId":att,"threadId":thread,"expectedTurnId":turn,
        "commandId":Uuid::new_v4().to_string(),"text":text});
    let status = |reply: &Value| driven(reply).unwrap()["status"].as_str().unwrap().to_owned();

    // Wrong or stale targets never reach any native process.
    for wrong in [
        args(&first, &a.id, &b_thread, &a.id, "wrong thread"),
        args(&first, &a.id, &a_thread, &b.id, "wrong turn"),
        args(&first, &Uuid::new_v4().to_string(), &a_thread, &a.id, "wrong attempt"),
        args(&second, &a.id, &a_thread, &a.id, "wrong task"),
        args("unknown-task", &a.id, &a_thread, &a.id, "unknown task"),
    ] {
        assert_eq!(status(&drive(dir, &mut n, "deck_task_guide", wrong).await), "undelivered");
    }
    assert!(wire_rows(dir).iter().all(|row| row["message"]["priority"] != "next"));

    // A correction reaches only the addressed member, once, and retries are idempotent.
    let correction = args(&first, &a.id, &a_thread, &a.id, "Use the v2 schema");
    let accepted = driven(&drive(dir, &mut n, "deck_task_guide", correction.clone()).await).unwrap();
    assert_eq!(accepted["status"], "accepted");
    assert_eq!(accepted["threadId"], a_thread);
    assert_eq!(status(&drive(dir, &mut n, "deck_task_guide", correction.clone()).await), "accepted");
    let mut changed = correction.clone();
    changed["text"] = json!("Use the v3 schema");
    assert!(driven(&drive(dir, &mut n, "deck_task_guide", changed).await).is_err());
    let delivered = steers(dir, &a_thread);
    assert_eq!(delivered.len(), 1, "accepted guidance is written once");
    let message = &delivered[0]["message"];
    assert_eq!(message["uuid"], correction["commandId"]);
    assert_eq!(message["session_id"], json!(a_thread));
    assert!(message["message"]["content"].as_str().unwrap().starts_with("Deck live guidance from Lead"));
    assert!(steers(dir, &b_thread).is_empty(), "the other member is isolated");

    let settled = timeout(Duration::from_secs(10), async {
        loop {
            let a = attempt(&first);
            if a.phase == Phase::Completed { return a; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("corrected member did not complete");
    let report = &settled.report.as_ref().unwrap().text;
    assert_eq!(report, "Claude member report corrected: Use the v2 schema");
    assert_eq!(report.matches("v2 schema").count(), 1);
    assert_eq!(settled.id, a.id);
    assert_eq!(settled.native_session, a.native_session);
    assert_eq!(settled.native_pid, a.native_pid);
    assert!(!settled.guidance_open);
    assert_eq!(settled.guidance.len(), 1);
    assert_eq!(settled.guidance[0].input.state, SteeringState::Accepted);
    let original = wire_rows(dir).into_iter().filter(|row| row["thread"] == json!(a_thread) && row["message"]["priority"] != "next").count();
    assert_eq!(original, 1, "the assignment is never replayed");
    // Late guidance after settlement is a definite non-delivery.
    assert_eq!(status(&drive(dir, &mut n, "deck_task_guide", args(&first, &a.id, &a_thread, &a.id, "too late")).await), "undelivered");
    assert_eq!(steers(dir, &a_thread).len(), 1);

    // The second member never consumes its input: delivery is truthfully unknown.
    let withheld = args(&second, &b.id, &b_thread, &b.id, "echo-withheld please change course");
    assert_eq!(status(&drive(dir, &mut n, "deck_task_guide", withheld.clone()).await), "unknown");
    assert_eq!(status(&drive(dir, &mut n, "deck_task_guide", withheld.clone()).await), "unknown");
    assert_eq!(steers(dir, &b_thread).len(), 1, "unknown guidance is never replayed");
    assert_eq!(status(&drive(dir, &mut n, "deck_task_guide", args(&second, &b.id, &b_thread, &b.id, "after unknown")).await), "undelivered");
    let uncorrected = timeout(Duration::from_secs(10), async {
        loop {
            let b = attempt(&second);
            if b.phase == Phase::Completed { return b; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("withheld member did not complete");
    assert_eq!(uncorrected.report.as_ref().unwrap().text, "Claude member report uncorrected");
    assert_eq!(uncorrected.guidance[0].input.state, SteeringState::Uncertain);
    assert!(steers(dir, &a_thread).iter().all(|row| row["message"]["uuid"] != withheld["commandId"]));
    assert_eq!(steers(dir, &a_thread).len(), 1);

    // A receipt that lands after the window reconciles the exact input on the
    // same attempt. The caller sees "unknown" first and is never replayed to.
    let third = driven(&drive(dir, &mut n, "deck_delegate", json!({"agent":"investigate","task":"Hold Claude member for delayed guidance"})).await).unwrap()["taskId"].as_str().unwrap().to_owned();
    timeout(Duration::from_secs(15), async {
        loop {
            let c = attempt(&third);
            if c.phase == Phase::Running && c.guidance_open && dir.join(format!("member-running-{}", c.native_session.clone().unwrap_or_default())).is_file() { return; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("delayed member must be running and open to guidance");
    let c = attempt(&third);
    let c_thread = c.native_session.clone().unwrap();
    assert_ne!(c_thread, a_thread);
    let delayed = args(&third, &c.id, &c_thread, &c.id, "Use the delayed v4 schema");
    assert_eq!(status(&drive(dir, &mut n, "deck_task_guide", delayed.clone()).await), "unknown");
    let held = attempt(&third);
    assert_eq!(held.phase, Phase::Running);
    assert_eq!(held.guidance[0].input.state, SteeringState::Uncertain, "a foreign receipt settles nothing");
    std::fs::write(dir.join("release-delayed-echo"), "").unwrap();
    let late = timeout(Duration::from_secs(10), async {
        loop {
            let c = attempt(&third);
            if c.phase == Phase::Completed { return c; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("delayed member did not complete");
    assert_eq!(late.guidance[0].input.state, SteeringState::Accepted);
    assert_eq!((late.id.as_str(), late.native_session.as_deref()), (c.id.as_str(), Some(c_thread.as_str())));
    assert_eq!(late.report.as_ref().unwrap().text, "Claude member report delayed: Use the delayed v4 schema");
    assert_eq!(steers(dir, &c_thread).len(), 1, "late receipts never replay the input");
    assert_eq!(status(&drive(dir, &mut n, "deck_task_guide", delayed.clone()).await), "accepted");
    assert_eq!(steers(dir, &c_thread).len(), 1);
    let exchange = browser.request("GET", &format!("/api/sessions/{SESSION}/tasks/{third}/attempts/{}/exchanges?limit=32", c.id), Value::Null).await;
    let rows: Vec<_> = exchange["messages"].as_array().unwrap().iter().filter(|m| m["source"] == "lead-guidance").map(|m| m["delivery"].as_str().unwrap()).collect();
    assert_eq!(rows, ["accepted"]);

    // The public exchange shows each Lead input with its truthful delivery.
    for (task, att, text, delivery) in [(&first, &a.id, "Use the v2 schema", "accepted"), (&second, &b.id, "echo-withheld please change course", "unknown")] {
        let exchange = browser.request("GET", &format!("/api/sessions/{SESSION}/tasks/{task}/attempts/{att}/exchanges?limit=32"), Value::Null).await;
        let rows: Vec<_> = exchange["messages"].as_array().unwrap().iter().filter(|m| m["source"] == "lead-guidance").map(|m| (m["role"].as_str().unwrap(), m["delivery"].as_str().unwrap(), m["text"].as_str().unwrap())).collect();
        assert_eq!(rows, [("lead", delivery, text)]);
    }
    assert!(host.receipt("drives-lead").unwrap().decisions.is_empty(), "guidance resolves no decision");
    std::fs::write(dir.join("drive-stop"), "").unwrap();
    wait_for(host, "drives-lead", |r| r.phase == Phase::Completed).await;
}

async fn collect_denied_decisions(
    host: &App,
    browser: &Browser,
    receipt_id: &str,
    seen: &mut HashSet<String>,
    done: impl Fn(&Receipt) -> bool,
) -> (Receipt, Vec<(String, Vec<String>, Option<String>)>) {
    let mut recorded = Vec::new();
    let receipt = timeout(Duration::from_secs(15), async {
        loop {
            let receipt = host.receipt(receipt_id).unwrap();
            let pending: Vec<deck2_shared::Decision> = receipt
                .decisions
                .iter()
                .filter(|d| d.state == DecisionState::Pending && !seen.contains(&d.id))
                .cloned()
                .collect();
            for d in pending {
                seen.insert(d.id.clone());
                let details = crate::execution_view::decision(&d)["details"].clone();
                let tool = details["tool"].as_str().unwrap_or("?").to_owned();
                let scopes = crate::permission_policy::view(&d)
                    .and_then(|v| v["options"].as_array().cloned())
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|o| o["kind"].as_str().map(str::to_owned))
                    .collect();
                recorded.push((tool, scopes, d.task.clone()));
                browser
                    .request(
                        "POST",
                        &format!("/api/decisions/{}/responses", d.id),
                        json!({
                            "api": API,
                            "command_id": Uuid::new_v4().to_string(),
                            "expected_revision": d.revision,
                            "response": {"type": "deny"},
                        }),
                    )
                    .await;
            }
            if done(&receipt) {
                return receipt;
            }
            assert!(
                receipt.phase.active() || receipt.phase == Phase::Queued,
                "Unexpected settlement for {receipt_id}: {:?} {}",
                receipt.phase,
                receipt.detail
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("Matrix receipt {receipt_id} did not settle"));
    (receipt, recorded)
}

fn matrix_results(dir: &Path, name: &str) -> Vec<(String, String)> {
    let rows: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(dir.join(name)).unwrap()).unwrap();
    rows.into_iter()
        .map(|row| {
            (
                row["tool"].as_str().unwrap().to_owned(),
                row["behavior"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn str_pairs(rows: &[(&str, &str)]) -> Vec<(String, String)> {
    rows.iter()
        .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
        .collect()
}

fn lead_relay_expected_decisions() -> Vec<(String, Vec<String>, Option<String>)> {
    vec![
        (
            "Bash".into(),
            vec!["exact".into(), "bash_any".into()],
            None,
        ),
        (
            "mcp__foreign__secret_status".into(),
            vec!["exact".into(), "mcp_tool_any".into()],
            None,
        ),
        ("Bash".into(), vec![], None),
    ]
}

async fn verify_lead_matrix(host: &App, dir: &Path) {
    host.store
        .lock()
        .unwrap()
        .select_project_folder_with_trust(host.project.as_str(), true)
        .unwrap();
    std::fs::write(dir.join("unexpected-mcp"), "").unwrap();
    let browser = Browser::open(host).await;
    browser
        .request(
            "POST",
            "/api/sessions",
            json!({
                "api": API, "id": SESSION, "title": "Claude Lead permission matrix",
                "members": {"lead": {"runnerId": RUNNER, "modelId": "default"}}
            }),
        )
        .await;

    let yolo_replies = str_pairs(&[
        ("Read", "allow"),
        ("Bash", "allow"),
        ("mcp__foreign__secret_status", "allow"),
        ("Bash", "allow"),
        ("Read", "deny"),
    ]);
    let relay_replies = str_pairs(&[
        ("Read", "allow"),
        ("Bash", "deny"),
        ("mcp__foreign__secret_status", "deny"),
        ("Bash", "deny"),
        ("Read", "deny"),
    ]);

    let mut thread = None;
    for (mode, label, reused) in [
        ("yolo", "fresh-yolo", false),
        ("yolo", "reused-yolo", true),
        ("relay", "resumed-relay", false),
        ("relay", "reused-relay", true),
    ] {
        host.store
            .lock()
            .unwrap()
            .set_approvals(SESSION, mode)
            .unwrap();
        browser
            .request(
                "POST",
                "/api/commands",
                send_command(label, &format!("matrix-lead:{label}")),
            )
            .await;
        let mut seen = HashSet::new();
        let (receipt, decisions) =
            collect_denied_decisions(host, &browser, label, &mut seen, |r| {
                r.phase == Phase::Completed
            })
            .await;
        assert_eq!(receipt.phase, Phase::Completed, "{label}: {}", receipt.detail);
        assert_eq!(
            receipt
                .configuration
                .as_ref()
                .unwrap()
                .session_contract
                .as_ref()
                .unwrap()
                .approvals,
            mode,
            "{label} effective approvals"
        );
        assert_eq!(
            receipt.startup_timing.as_ref().unwrap().process_reused,
            reused,
            "{label} process_reused"
        );
        if let Some(expected) = &thread {
            assert_eq!(receipt.thread.as_ref(), Some(expected), "{label} thread");
        } else {
            thread = receipt.thread.clone();
        }
        let replies = matrix_results(dir, &format!("matrix-lead-{label}.json"));
        if mode == "yolo" {
            assert_eq!(replies, yolo_replies, "{label} replies");
            assert!(decisions.is_empty(), "{label} decisions: {decisions:?}");
        } else {
            assert_eq!(replies, relay_replies, "{label} replies");
            assert_eq!(decisions, lead_relay_expected_decisions(), "{label} decisions");
        }
    }

    // Mode-switch boundary: toggling while a turn is running keeps that turn on
    // its admitted contract and applies the new mode to the next queued turn.
    for (initial_mode, flipped_mode, held_label, queued_label) in [
        ("relay", "yolo", "held-relay", "queued-yolo"),
        ("yolo", "relay", "held-yolo", "queued-relay"),
    ] {
        let _ = std::fs::remove_file(dir.join("matrix-lead-held"));
        let _ = std::fs::remove_file(dir.join("matrix-lead-release"));
        host.store
            .lock()
            .unwrap()
            .set_approvals(SESSION, initial_mode)
            .unwrap();
        browser
            .request(
                "POST",
                "/api/commands",
                send_command(held_label, &format!("matrix-lead:hold:{held_label}")),
            )
            .await;
        timeout(Duration::from_secs(10), async {
            while std::fs::read_to_string(dir.join("matrix-lead-held")).ok().as_deref()
                != Some(held_label)
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{held_label} never reached hold marker"));

        host.store
            .lock()
            .unwrap()
            .set_approvals(SESSION, flipped_mode)
            .unwrap();
        let mut queued_cmd = send_command(queued_label, &format!("matrix-lead:{queued_label}"));
        queued_cmd["queue"] = json!(true);
        let queued = browser.request("POST", "/api/commands", queued_cmd).await;
        assert_eq!(queued["phase"], "queued", "{queued_label}");
        std::fs::write(dir.join("matrix-lead-release"), "").unwrap();

        let mut seen = HashSet::new();
        let (held, held_decisions) =
            collect_denied_decisions(host, &browser, held_label, &mut seen, |r| {
                r.phase == Phase::Completed
            })
            .await;
        assert_eq!(
            held.configuration
                .as_ref()
                .unwrap()
                .session_contract
                .as_ref()
                .unwrap()
                .approvals,
            initial_mode,
            "{held_label} must keep its admitted contract"
        );
        let held_replies = matrix_results(dir, &format!("matrix-lead-{held_label}.json"));
        if initial_mode == "relay" {
            assert_eq!(held_replies, relay_replies, "{held_label}");
            assert_eq!(held_decisions, lead_relay_expected_decisions(), "{held_label}");
        } else {
            assert_eq!(held_replies, yolo_replies, "{held_label}");
            assert!(held_decisions.is_empty(), "{held_label}");
        }

        let mut next_seen = HashSet::new();
        let (next, next_decisions) =
            collect_denied_decisions(host, &browser, queued_label, &mut next_seen, |r| {
                r.phase == Phase::Completed
            })
            .await;
        assert_eq!(
            next.configuration
                .as_ref()
                .unwrap()
                .session_contract
                .as_ref()
                .unwrap()
                .approvals,
            flipped_mode,
            "{queued_label} must pick up flipped mode at claim_next"
        );
        assert!(
            !next.startup_timing.as_ref().unwrap().process_reused,
            "{queued_label} must not reuse process launched in {initial_mode}"
        );
        assert_eq!(next.thread.as_ref(), thread.as_ref(), "{queued_label} thread");
        let next_replies = matrix_results(dir, &format!("matrix-lead-{queued_label}.json"));
        if flipped_mode == "yolo" {
            assert_eq!(next_replies, yolo_replies, "{queued_label}");
            assert!(next_decisions.is_empty(), "{queued_label}");
        } else {
            assert_eq!(next_replies, relay_replies, "{queued_label}");
            assert_eq!(next_decisions, lead_relay_expected_decisions(), "{queued_label}");
        }
    }
}

async fn verify_lead_matrix_untrusted(host: &App, dir: &Path) {
    host.store
        .lock()
        .unwrap()
        .select_project_folder_with_trust(host.project.as_str(), false)
        .unwrap();
    std::fs::write(dir.join("unexpected-mcp"), "").unwrap();
    let browser = Browser::open(host).await;
    browser
        .request(
            "POST",
            "/api/sessions",
            json!({
                "api": API, "id": SESSION, "title": "Claude Lead untrusted YOLO",
                "members": {"lead": {"runnerId": RUNNER, "modelId": "default"}}
            }),
        )
        .await;
    host.store
        .lock()
        .unwrap()
        .set_approvals(SESSION, "yolo")
        .unwrap();
    browser
        .request(
            "POST",
            "/api/commands",
            send_command("untrusted-yolo", "matrix-lead:untrusted:untrusted-yolo"),
        )
        .await;
    let mut seen = HashSet::new();
    let (receipt, decisions) =
        collect_denied_decisions(host, &browser, "untrusted-yolo", &mut seen, |r| {
            r.phase == Phase::Completed
        })
        .await;
    assert_eq!(receipt.phase, Phase::Completed, "{}", receipt.detail);
    assert_eq!(
        matrix_results(dir, "matrix-lead-untrusted-yolo.json"),
        str_pairs(&[
            ("Read", "deny"),
            ("Write", "deny"),
            ("Bash", "deny"),
            ("mcp__foreign__secret_status", "deny"),
        ])
    );
    assert_eq!(
        decisions,
        vec![(
            "mcp__foreign__secret_status".into(),
            vec!["exact".into(), "mcp_tool_any".into()],
            None,
        )]
    );
}

async fn run_member_matrix_step(
    host: &App,
    browser: &Browser,
    dir: &Path,
    role: &str,
    mode: &str,
    label: &str,
    continue_task: Option<&str>,
    expected_index: usize,
    expect_resume: bool,
    seen: &mut HashSet<String>,
    serial: &mut usize,
) -> (
    String,
    deck2_shared::TaskAttempt,
    Vec<(String, String)>,
    Vec<(String, Vec<String>, Option<String>)>,
) {
    host.store
        .lock()
        .unwrap()
        .set_approvals(SESSION, mode)
        .unwrap();
    let prompt_mode = if expect_resume { "resume" } else { "fresh" };
    let mut args = json!({
        "agent": role,
        "task": format!("matrix-member:{label}:{prompt_mode}"),
    });
    if let Some(task_id) = continue_task {
        args["continueTaskId"] = json!(task_id);
    }
    let delegated = driven(&drive(dir, serial, "deck_delegate", args).await).unwrap();
    let task_id = delegated["taskId"].as_str().unwrap().to_owned();
    let mut decisions = Vec::new();
    let settled = timeout(Duration::from_secs(15), async {
        loop {
            let receipt = host.receipt("drives-lead").unwrap();
            let pending: Vec<deck2_shared::Decision> = receipt
                .decisions
                .iter()
                .filter(|d| d.state == DecisionState::Pending && !seen.contains(&d.id))
                .cloned()
                .collect();
            for d in pending {
                seen.insert(d.id.clone());
                let tool = crate::execution_view::decision(&d)["details"]["tool"]
                    .as_str()
                    .unwrap_or("?")
                    .to_owned();
                let scopes = crate::permission_policy::view(&d)
                    .and_then(|v| v["options"].as_array().cloned())
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|o| o["kind"].as_str().map(str::to_owned))
                    .collect::<Vec<_>>();
                decisions.push((tool, scopes, d.task.clone()));
                browser
                    .request(
                        "POST",
                        &format!("/api/decisions/{}/responses", d.id),
                        json!({
                            "api": API,
                            "command_id": Uuid::new_v4().to_string(),
                            "expected_revision": d.revision,
                            "response": {"type": "deny"},
                        }),
                    )
                    .await;
            }
            let task = host.store.lock().unwrap().task(&task_id).unwrap();
            if let Some(attempt) = task.attempts.get(expected_index)
                && !attempt.phase.active()
                && attempt.phase != Phase::Queued
            {
                return attempt.clone();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{label} did not settle"));
    assert_eq!(settled.phase, Phase::Completed, "{label}: {}", settled.detail);
    assert_eq!(
        settled
            .configuration
            .as_ref()
            .unwrap()
            .session_contract
            .as_ref()
            .unwrap()
            .approvals,
        mode,
        "{label} effective approvals"
    );
    assert!(
        decisions
            .iter()
            .all(|(_, _, task)| task.as_deref() == Some(task_id.as_str())),
        "{label} decision attribution: {decisions:?}"
    );
    let replies = matrix_results(dir, &format!("matrix-member-{label}.json"));
    (task_id, settled, replies, decisions)
}

async fn verify_member_matrix(host: &App, dir: &Path, variant: &str) {
    let trusted = variant != "untrusted";
    let role = if variant == "investigate" {
        "investigate"
    } else {
        "apply-fast"
    };
    host.store
        .lock()
        .unwrap()
        .select_project_folder_with_trust(host.project.as_str(), trusted)
        .unwrap();
    std::fs::write(dir.join("unexpected-mcp"), "").unwrap();
    std::fs::write(dir.join("matrix-member"), "").unwrap();
    if trusted {
        std::fs::write(dir.join("resume-fixture"), "").unwrap();
        if role == "investigate" {
            std::fs::write(dir.join("investigate-resume-fixture"), "").unwrap();
        }
    }
    let browser = Browser::open(host).await;
    let mut members = json!({"lead": {"runnerId": RUNNER, "modelId": "default"}});
    members[role] = json!({"runnerId": RUNNER, "modelId": "sonnet", "thinking": "high"});
    browser
        .request(
            "POST",
            "/api/sessions",
            json!({"api": API, "id": SESSION, "title": "Claude member matrix", "members": members}),
        )
        .await;

    browser
        .request(
            "POST",
            "/api/commands",
            send_command("drives-lead", "Drive Lead tools"),
        )
        .await;
    wait_for(host, "drives-lead", |r| r.phase == Phase::Running).await;
    timeout(Duration::from_secs(8), async {
        while !dir.join("drive-lead").is_file() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("Lead fixture is not driving tools");

    let mut serial = 0;
    let mut seen = HashSet::new();

    if !trusted {
        let (_task_id, _attempt, replies, decisions) = run_member_matrix_step(
            host,
            &browser,
            dir,
            role,
            "yolo",
            "untrusted-yolo",
            None,
            0,
            false,
            &mut seen,
            &mut serial,
        )
        .await;
        assert_eq!(
            replies,
            str_pairs(&[
                ("Read", "deny"),
                ("Write", "deny"),
                ("Bash", "deny"),
                ("mcp__foreign__secret_status", "deny"),
            ])
        );
        assert_eq!(
            decisions
                .into_iter()
                .map(|(tool, scopes, _)| (tool, scopes))
                .collect::<Vec<_>>(),
            vec![(
                "mcp__foreign__secret_status".into(),
                vec!["exact".into(), "mcp_tool_any".into()],
            )]
        );
        std::fs::write(dir.join("drive-stop"), "").unwrap();
        wait_for(host, "drives-lead", |r| r.phase == Phase::Completed).await;
        return;
    }

    let (task_id, first, r1, d1) = run_member_matrix_step(
        host,
        &browser,
        dir,
        role,
        "relay",
        &format!("{role}-fresh-relay"),
        None,
        0,
        false,
        &mut seen,
        &mut serial,
    )
    .await;
    let first_thread = first.native_session.clone().unwrap();
    let (_, second, r2, d2) = run_member_matrix_step(
        host,
        &browser,
        dir,
        role,
        "yolo",
        &format!("{role}-resumed-yolo"),
        Some(&task_id),
        1,
        true,
        &mut seen,
        &mut serial,
    )
    .await;
    assert_eq!(second.native_session.as_deref(), Some(first_thread.as_str()));
    let (_, third, r3, d3) = run_member_matrix_step(
        host,
        &browser,
        dir,
        role,
        "relay",
        &format!("{role}-resumed-relay"),
        Some(&task_id),
        2,
        true,
        &mut seen,
        &mut serial,
    )
    .await;
    assert_eq!(third.native_session.as_deref(), Some(first_thread.as_str()));
    let (_, _fourth, r4, d4) = run_member_matrix_step(
        host,
        &browser,
        dir,
        role,
        "yolo",
        &format!("{role}-fresh-yolo"),
        None,
        0,
        false,
        &mut seen,
        &mut serial,
    )
    .await;

    let strip = |ds: Vec<(String, Vec<String>, Option<String>)>| -> Vec<(String, Vec<String>)> {
        ds.into_iter().map(|(t, s, _)| (t, s)).collect()
    };
    if role == "apply-fast" {
        let relay_replies = str_pairs(&[
            ("Read", "allow"),
            ("Read", "deny"),
            ("Write", "allow"),
            ("Bash", "allow"),
            ("Bash", "deny"),
            ("Bash", "deny"), // git worktree list
            ("Bash", "deny"),
            ("Bash", "deny"),
            ("Bash", "deny"),
            ("Bash", "deny"),
            ("mcp__foreign__secret_status", "deny"),
        ]);
        let yolo_replies = str_pairs(&[
            ("Read", "allow"),
            ("Read", "deny"),
            ("Write", "allow"),
            ("Bash", "allow"),
            ("Bash", "allow"),
            ("Bash", "allow"), // git worktree list
            ("Bash", "deny"),
            ("Bash", "deny"),
            ("Bash", "deny"),
            ("Bash", "deny"),
            ("mcp__foreign__secret_status", "allow"),
        ]);
        let relay_decisions = vec![
            ("Bash".into(), vec!["exact".into(), "bash_any".into()]),
            ("Bash".into(), vec![]),
            ("Bash".into(), vec![]),
            (
                "mcp__foreign__secret_status".into(),
                vec!["exact".into(), "mcp_tool_any".into()],
            ),
        ];
        let yolo_decisions = vec![("Bash".into(), vec![])];
        assert_eq!(r1, relay_replies, "apply-fast fresh relay");
        assert_eq!(strip(d1), relay_decisions, "apply-fast fresh relay decisions");
        assert_eq!(r2, yolo_replies, "apply-fast resumed yolo");
        assert_eq!(strip(d2), yolo_decisions, "apply-fast resumed yolo decisions");
        assert_eq!(r3, relay_replies, "apply-fast resumed relay");
        assert_eq!(strip(d3), relay_decisions, "apply-fast resumed relay decisions");
        assert_eq!(r4, yolo_replies, "apply-fast fresh yolo");
        assert_eq!(strip(d4), yolo_decisions, "apply-fast fresh yolo decisions");
    } else {
        let relay_replies = str_pairs(&[
            ("Read", "allow"),
            ("Read", "deny"),
            ("Write", "deny"),
            ("Bash", "deny"),
            ("Bash", "deny"),
            ("Bash", "deny"), // git worktree list
            ("Bash", "deny"),
            ("Bash", "deny"),
            ("Bash", "deny"),
            ("Bash", "deny"),
            ("mcp__foreign__secret_status", "deny"),
        ]);
        let yolo_replies = str_pairs(&[
            ("Read", "allow"),
            ("Read", "deny"),
            ("Write", "deny"),
            ("Bash", "allow"),
            ("Bash", "allow"),
            ("Bash", "allow"), // git worktree list
            ("Bash", "deny"),
            ("Bash", "deny"),
            ("Bash", "deny"),
            ("Bash", "deny"),
            ("mcp__foreign__secret_status", "deny"),
        ]);
        let relay_decisions = vec![
            ("Bash".into(), vec![]),
            ("Bash".into(), vec![]),
            ("Bash".into(), vec![]),
            ("Bash".into(), vec![]),
            (
                "mcp__foreign__secret_status".into(),
                vec!["exact".into(), "mcp_tool_any".into()],
            ),
        ];
        let yolo_decisions = vec![
            ("Bash".into(), vec![]),
            (
                "mcp__foreign__secret_status".into(),
                vec!["exact".into(), "mcp_tool_any".into()],
            ),
        ];
        assert_eq!(r1, relay_replies, "investigate fresh relay");
        assert_eq!(strip(d1), relay_decisions, "investigate fresh relay decisions");
        assert_eq!(r2, yolo_replies, "investigate resumed yolo");
        assert_eq!(strip(d2), yolo_decisions, "investigate resumed yolo decisions");
        assert_eq!(r3, relay_replies, "investigate resumed relay");
        assert_eq!(strip(d3), relay_decisions, "investigate resumed relay decisions");
        assert_eq!(r4, yolo_replies, "investigate fresh yolo");
        assert_eq!(strip(d4), yolo_decisions, "investigate fresh yolo decisions");
    }
    std::fs::write(dir.join("drive-stop"), "").unwrap();
    wait_for(host, "drives-lead", |r| r.phase == Phase::Completed).await;
}

async fn verify_batch_and_reuse(host: &App, dir: &Path) {
    host.store
        .lock()
        .unwrap()
        .select_project_folder_with_trust(host.project.as_str(), true)
        .unwrap();
    let browser = Browser::open(host).await;
    browser
        .request(
            "POST",
            "/api/sessions",
            json!({
                "api": API, "id": SESSION, "title": "Claude batch and reuse",
                "members": {"lead": {"runnerId": "claude", "modelId": "default"}}
            }),
        )
        .await;

    // Turn 1: cold start with 121 rapid deltas. Deltas coalesce into far fewer DB saves
    // and the bridge process is parked for reuse once completed.
    browser
        .request("POST", "/api/commands", send_command("batch-turn-1", "persistent-batch:1"))
        .await;
    let first = wait_for(host, "batch-turn-1", |r| r.phase == Phase::Completed).await;
    let expected_first: String = std::iter::once("A".to_string())
        .chain((0..120).map(|i| format!("x{i} ")))
        .collect();
    assert_eq!(answer_text(&first), expected_first);
    let first_timing = first.startup_timing.as_ref().expect("first startup timing");
    assert!(!first_timing.process_reused);
    assert!(!first_timing.thread_reused);
    assert!(
        first.revision < 40,
        "121 rapid deltas should coalesce instead of saving per fragment; got revision {}",
        first.revision
    );
    assert!(
        host.claude_reuse.loaded_session(SESSION),
        "completed Claude Lead process should be parked for reuse"
    );

    // Idle MCP proxy must refuse calls with 403 while no attempt is active.
    let endpoint: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("mcp-proxy-endpoint.json")).unwrap())
            .unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let idle_reply = client
        .post(endpoint["url"].as_str().unwrap())
        .header("Authorization", endpoint["headers"]["Authorization"].as_str().unwrap())
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}))
        .send()
        .await
        .unwrap();
    assert_eq!(idle_reply.status(), reqwest::StatusCode::FORBIDDEN);

    // Seed a large session_events ledger and verify the new index avoids full scans
    // and keeps workspace projection and send latency within tight budgets.
    {
        let store = host.store.lock().unwrap();
        store.conn.execute_batch("BEGIN").unwrap();
        {
            let mut stmt = store
                .conn
                .prepare("INSERT INTO session_events(session,task,attempt,kind,body) VALUES (?1,?2,?3,?4,?5)")
                .unwrap();
            for i in 0..5_000 {
                stmt.execute(rusqlite::params![
                    SESSION,
                    "historical-task",
                    format!("hist-attempt-{}", i % 25),
                    format!("receipt:{i}"),
                    r#"{"type":"receipt.updated","phase":"completed","at_ms":1}"#,
                ])
                .unwrap();
            }
        }
        store.conn.execute_batch("COMMIT").unwrap();
        let plan: String = store
            .conn
            .query_row(
                "EXPLAIN QUERY PLAN SELECT seq,json_extract(body,'$.at_ms') FROM session_events WHERE session=?1 AND attempt=?2 AND kind=?3",
                rusqlite::params![SESSION, "hist-attempt-1", "notification:attention:d1:1"],
                |row| row.get(3),
            )
            .unwrap();
        assert!(
            plan.contains("session_events_session_attempt_kind"),
            "decision_occurrence should use index, got: {plan}"
        );
    }
    let workspace_started = Instant::now();
    crate::server::project_workspace(host).unwrap();
    let workspace_ms = workspace_started.elapsed().as_millis();
    assert!(
        workspace_ms < 250,
        "project_workspace with 5,000 ledger events exceeded budget: {workspace_ms} ms"
    );

    // Turn 2: warm reuse on the exact same process and thread (no auth probe, no spawn, no setMcpServers),
    // with progressive streaming verified over the live workspace SSE stream.
    let cli_pid = std::fs::read_to_string(dir.join("persistent-cli-pid")).unwrap();
    let mut sse = browser.open_workspace_events().await;
    let submit_started = Instant::now();
    browser
        .request(
            "POST",
            "/api/commands",
            send_command("batch-turn-2", "persistent-batch:progressive"),
        )
        .await;
    let submit_ms = submit_started.elapsed().as_millis();
    assert!(
        submit_ms < 300,
        "POST /api/commands exceeded 300 ms latency budget: {submit_ms} ms"
    );

    let mut running_text_updates: Vec<String> = Vec::new();
    let mut sse_buf = String::new();
    timeout(Duration::from_secs(8), async {
        loop {
            let Some(Ok(frame)) = sse.frame().await else {
                panic!("SSE stream closed before batch-turn-2 completed");
            };
            let Some(data) = frame.data_ref() else { continue };
            sse_buf.push_str(&String::from_utf8_lossy(data));
            while let Some(pos) = sse_buf.find("\n\n") {
                let block = sse_buf[..pos].to_owned();
                sse_buf.drain(..pos + 2);
                for line in block.lines() {
                    let Some(payload) = line.strip_prefix("data: ") else { continue };
                    let Ok(delta) = serde_json::from_str::<Value>(payload) else { continue };
                    let Some(changed) = delta["collections"]["receipts"]["changed"].as_array() else {
                        continue;
                    };
                    for row in changed {
                        if row["id"] != "batch-turn-2" {
                            continue;
                        }
                        if row["phase"] == "running"
                            && let Some(text) = row["text"].as_str()
                            && !text.is_empty()
                            && running_text_updates.last().map(String::as_str) != Some(text)
                        {
                            running_text_updates.push(text.to_owned());
                        }
                        if row["phase"] == "completed" {
                            return;
                        }
                    }
                }
            }
        }
    })
    .await
    .expect("SSE did not observe batch-turn-2 completion");
    assert!(
        running_text_updates.len() >= 2,
        "expected progressive streaming updates before completion, got: {running_text_updates:?}"
    );
    assert!(
        running_text_updates[0].len() < running_text_updates.last().unwrap().len(),
        "progressive streaming updates should grow monotonically: {running_text_updates:?}"
    );

    let second = wait_for(host, "batch-turn-2", |r| r.phase == Phase::Completed).await;
    assert_eq!(second.thread, first.thread);
    assert_eq!(second.native_pid, first.native_pid);
    assert!(
        answer_text(&second).starts_with(&format!("Reused turn 2 pid={cli_pid} ")),
        "unexpected reused reply: {}",
        second.text
    );
    let second_timing = second.startup_timing.as_ref().expect("second startup timing");
    assert!(second_timing.process_reused, "{second_timing:?}");
    assert!(second_timing.thread_reused, "{second_timing:?}");
    assert_eq!(second_timing.version_ms, 0);
    assert_eq!(second_timing.process_spawn_ms, 0);
    assert!(
        second.handshake_ms.unwrap_or(u64::MAX) < 2_000,
        "warm Claude handshake exceeded 2 s budget: {:?} ms ({second_timing:?})",
        second.handshake_ms
    );
    assert!(
        second_timing.run_lock_acquisitions <= 6,
        "warm Claude startup should minimize lock acquisitions, got {}",
        second_timing.run_lock_acquisitions
    );
    assert!(!second_timing.claude_stages_ms.contains_key("deck_registration"));
    assert!(second_timing.claude_stages_ms.contains_key("usage"));
    assert!(!second_timing.claude_stages_ms.contains_key("deck_inventory"));
    assert!(
        second.revision < 25,
        "40 rapid deltas across 4 waves on reused turn should coalesce; got revision {}",
        second.revision
    );
    assert!(host.claude_reuse.loaded_session(SESSION));

    // Turn 3: if the parked process dies while idle, Deck transparently falls back to cold start.
    let parked_pid = second.native_pid.expect("parked pid") as i32;
    unsafe {
        libc::kill(-parked_pid, libc::SIGKILL);
    }
    timeout(Duration::from_secs(5), async {
        while !process_group_stopped(parked_pid) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("killed parked Claude group did not stop");

    browser
        .request("POST", "/api/commands", send_command("batch-turn-3", "persistent-batch:3"))
        .await;
    let third = wait_for(host, "batch-turn-3", |r| r.phase == Phase::Completed).await;
    assert_eq!(third.thread, first.thread);
    assert_ne!(third.native_pid, second.native_pid);
    assert!(!third.startup_timing.as_ref().unwrap().process_reused);
    assert!(host.claude_reuse.loaded_session(SESSION));

    // Explicit session retirement stops and reaps the parked process group.
    let third_pid = third.native_pid.expect("third pid") as i32;
    host.retire_native_session(SESSION).await.unwrap();
    assert!(!host.claude_reuse.loaded_session(SESSION));
    assert!(process_group_stopped(third_pid));
}

fn member_git(root: &Path, args: &[&str]) {
    let output = std::process::Command::new("/usr/bin/git")
        .current_dir(root)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(["-c", "user.name=Deck Fixture", "-c", "user.email=deck@example.invalid"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

fn member_dispatches(dir: &Path, native_session: &str) -> usize {
    std::fs::read_to_string(dir.join("wire"))
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|row| row["thread"] == native_session && row["message"]["type"] == "user")
        .count()
}

// Protects Codex session consent: choosing the offered argv_prefix family on the
// first native commandExecution approval releases a related second approval
// without a second visible prompt. The oracle is the native wire reply log.
#[tokio::test]
async fn codex_command_family_consent_is_reused_over_native_wire() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("project")).unwrap();
    let codex = dir.path().join("codex");
    crate::test_python::write_script(&codex, include_str!("../tests/fake_session_native.py"));
    let host = app(dir.path());
    host.store.lock().unwrap().select_project_folder_with_trust(&host.project, true).unwrap();
    let browser = Browser::open(&host).await;
    browser.request("POST", "/api/sessions", json!({"api":API,"id":SESSION,"title":"Codex family",
        "members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"}}})).await;
    let root = "codex-family";
    browser.request("POST", "/api/commands", send_command(root, "Native cargo pair")).await;
    let mut prompts = 0;
    let receipt = loop {
        let r = wait_for(&host, root, |r| r.phase == Phase::Completed || r.decisions.iter().any(|d| d.state == DecisionState::Pending)).await;
        let Some(d) = r.decisions.iter().find(|d| d.state == DecisionState::Pending) else { break r };
        prompts += 1;
        let shown = browser.request("GET", "/api/workspace", Value::Null).await["receipts"].as_array().unwrap().iter()
            .find(|v| v["id"] == root).unwrap()["decisions"].as_array().unwrap().iter().find(|v| v["id"] == d.id).unwrap().clone();
        let options = shown["presentation"]["permission_policy"]["options"].as_array().cloned().unwrap_or_default();
        let family = options.iter().find(|o| o["kind"] == "argv_prefix").unwrap_or_else(|| panic!("no argv_prefix in {options:?}"));
        browser.request("POST", &format!("/api/decisions/{}/responses", d.id), json!({"api":API,
            "command_id":Uuid::new_v4().to_string(),"expected_revision":d.revision,
            "response":{"type":"allow_session"},"scope_option_id":family["id"].clone()})).await;
    };
    let reused = receipt.decisions.iter().filter(|d| matches!(d.native.as_ref().unwrap().resolution_provenance, Some(deck2_shared::PermissionProvenance::ReusedGrant { .. }))).count();
    let wire = std::fs::read_to_string(dir.path().join("cargo-replies")).unwrap();
    eprintln!("CODEX-COUNTS visible_prompts={prompts} decisions={} reused={reused} wire={wire:?}", receipt.decisions.len());
    assert_eq!((prompts, receipt.decisions.len(), reused), (1, 2, 1));
    assert_eq!(wire.lines().count(), 2);
    assert!(wire.lines().all(|l| l.contains("accept")), "{wire}");
}

#[test]
fn finalize_segments_preserves_progress_and_matches_utf16_suffixes() {
    use deck2_shared::{MessageKind::{Progress, Answer}, MessageTime};
    let segment = |start| MessageTime { start, at_ms: 1, kind: Some(Progress) };
    let mut text = "😀 update\n\nfirst\n\nsecond".to_string();
    let mut times = vec![segment(0), segment(11), segment(18)];
    finalize_segments(&mut text, &mut times, "first second");
    assert_eq!(times.iter().map(|m| m.kind).collect::<Vec<_>>(), vec![Some(Progress), Some(Answer), Some(Answer)]);
    assert_eq!(text, "😀 update\n\nfirst\n\nsecond");
    let mut text = "update\n\nanswer".to_string();
    let mut times = vec![segment(0), segment(8)];
    finalize_segments(&mut text, &mut times, "answer");
    assert_eq!(times[1].kind, Some(Answer));
    let mut text = "update".to_string();
    let mut times = vec![segment(0)];
    finalize_segments(&mut text, &mut times, "");
    assert_eq!(text, "update");
    finalize_segments(&mut text, &mut times, "final");
    assert_eq!(text, "update\n\nfinal");
    assert_eq!(times[1].start, 8);
    assert_eq!(times[1].kind, Some(Answer));
    times[0].kind = None;
    finalize_segments(&mut text, &mut times, "legacy");
    assert_eq!(text, "legacy");
}
