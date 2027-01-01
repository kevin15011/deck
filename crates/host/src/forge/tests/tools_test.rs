use super::*;

fn reply(dir: &Path, value: Value) {
    fs::write(dir.join("mode"), "tools").unwrap();
    fs::write(dir.join("reply"), value.to_string()).unwrap();
}
fn calls(dir: &Path) -> Vec<Value> {
    fs::read_to_string(dir.join("calls"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
fn reopen(t: &tempfile::TempDir, app: &App) {
    close_store(app);
    *app.store.lock().unwrap() = Store::open(&t.path().join("deck/db"), &app.project).unwrap();
}

#[test]
fn coordinator_is_atomic_visible_and_idle() {
    let (temp, app, _, args) = authorized();
    let before = app.store.lock().unwrap().sessions().unwrap().len();
    {
        let store = app.store.lock().unwrap();
        store
            .conn
            .execute(
                "INSERT INTO meta VALUES(?1,?2)",
                [
                    format!("forge-settings:{}", args["projectId"].as_str().unwrap()),
                    json!({"instructions":"extra"}).to_string(),
                ],
            )
            .unwrap();
        store
            .conn
            .execute("INSERT INTO meta VALUES('forge-approvals:A:1','yolo')", [])
            .unwrap();
    }
    let items = vec![json!({"workId":"w","decisionId":"q","title":"untrusted-title"}); 100];
    let get = || coordinator::prepare(&app, &items).unwrap();
    let (session, prompt) = std::thread::scope(|s| {
        let other = s.spawn(get);
        let result = get();
        assert_eq!(result.0.id, other.join().unwrap().0.id);
        result
    });
    assert!(prompt.ends_with("extra") && !prompt.contains("untrusted-title"));
    assert_eq!(prompt.matches("decisionId").count(), 32);
    reopen(&temp, &app);
    assert_eq!(session.id, get().0.id);
    let store = app.store.lock().unwrap();
    let contract = session.contract.unwrap();
    assert_eq!(contract.approvals, "yolo");
    assert_eq!(
        contract.members,
        store.forge_profile("A", 1).unwrap().unwrap().members
    );
    assert_eq!(session.project.root, app.project);
    assert!(store.all().unwrap().is_empty());
    assert_eq!(store.sessions().unwrap().len(), before + 1);
    store
        .conn
        .execute("DELETE FROM sessions WHERE id=?1", [&session.id])
        .unwrap();
    drop(store);
    let replacement = get().0.id;
    assert_ne!(replacement, session.id);
    assert_eq!(get().0.id, replacement);
}

#[tokio::test]
async fn issue_retry_survives_restart_and_rotates_only_after_refusal() {
    let (temp, app, state, _) = authorized();
    let mut draft = json!({"title":"Repair parser","body":"Handle empty input"});
    let submit = |a: Value| {
        let app = &app;
        async move { tools::invoke(app, "deck_forge_create_issue", &a, || true).await }
    };
    reply(
        &state,
        json!({"state":"possible_duplicate","matches":[{"number":2,"state":"CLOSED","url":"link","title":"Repair parser"}]}),
    );
    assert_eq!(
        submit(draft.clone()).await.unwrap()["matches"][0]["number"],
        2
    );
    draft["differentIssues"] = json!([2]);
    reply(&state, json!("lost"));
    assert!(submit(draft.clone()).await.is_err());
    reopen(&temp, &app);
    reply(&state, json!({"state":"unknown"}));
    assert_eq!(submit(draft.clone()).await.unwrap()["state"], "unknown");
    reply(&state, json!("GITHUB_REJECTED"));
    assert!(
        submit(draft.clone())
            .await
            .unwrap_err()
            .contains("GITHUB_REJECTED")
    );
    reopen(&temp, &app);
    reply(
        &state,
        json!({"state":"awaiting_approval","assignedToViewer":false,"title":"Repair parser","number":3,"url":"link"}),
    );
    let created = submit(draft.clone()).await.unwrap();
    assert_eq!(created["number"], 3);
    assert_eq!(created["assignedToViewer"], false);
    assert!(created["guidance"].as_str().unwrap().contains("#3"));
    reply(
        &state,
        json!({"state":"awaiting_approval","assignedToViewer":true,"title":"Repair parser","number":3,"url":"link"}),
    );
    let assigned = submit(draft).await.unwrap();
    assert_eq!(assigned["assignedToViewer"], true);
    assert_ne!(assigned["guidance"], created["guidance"]);
    let log = calls(&state);
    assert_eq!(log.len(), 6);
    assert_eq!(log[1]["differentIssues"], json!([2]));
    assert!(
        log[..4]
            .iter()
            .all(|a| a["requestId"] == log[0]["requestId"])
    );
    assert_ne!(log[3]["requestId"], log[4]["requestId"]);
    assert_eq!(log[4]["requestId"], log[5]["requestId"]);
}

#[tokio::test]
async fn tools_validate_context_receipts_and_errors() {
    let (_temp, app, state, _) = authorized();
    let call = |name, a: Value| {
        let app = &app;
        async move { tools::invoke(app, name, &a, || true).await }
    };
    let item = json!({"workId":"w","state":"queued","number":1,"title":"title","decisionId":"q","decisionKind":"initial","reason":"","sessionId":"","prUrl":""});
    let base = json!({"item":item,"knownWork":[],"limits":{"decisionBytes":24576,"corrections":3,"used":0}});
    for (key, source) in [
        (
            "untrustedIssue",
            json!({"issueId":"i","title":"title","body":"data"}),
        ),
        (
            "untrustedTask",
            json!({"workId":"w","title":"title","body":"data"}),
        ),
        (
            "untrustedFeedback",
            json!({"pr":"pr","head":"a".repeat(40),"target":"b".repeat(40),"paths":[],"findings":[]}),
        ),
    ] {
        let mut page = base.clone();
        page[key] = source.clone();
        reply(&state, page);
        assert_eq!(
            call("deck_forge_read", json!({"workId":"w"}))
                .await
                .unwrap()[key],
            source
        );
    }
    let mut feedback = include_str!("../../../tests/protocol-v2.jsonl")
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|v| v["result"].get("untrustedFeedback").is_some())
        .unwrap()["result"]
        .take();
    let work = json!({"workId":feedback["item"]["workId"]});
    assert!(tools::valid("work.context", &feedback, &work));
    feedback["untrustedFeedback"]["findings"][1]["excerpt"] = json!("ok");
    feedback["untrustedFeedback"]["findings"][0]["excerpt"] = json!("é".repeat(8191));
    assert!(tools::valid("work.context", &feedback, &work));
    feedback["untrustedFeedback"]["findings"][0]["excerpt"] = json!("é".repeat(8192));
    assert!(!tools::valid("work.context", &feedback, &work));
    feedback["untrustedFeedback"]["findings"][0]["excerpt"] = json!("short");
    let findings = feedback["untrustedFeedback"]["findings"]
        .as_array_mut()
        .unwrap();
    findings.push(findings[0].clone());
    assert!(!tools::valid("work.context", &feedback, &work));
    reply(&state, base);
    assert!(
        call("deck_forge_read", json!({"workId":"w"}))
            .await
            .is_err()
    );
    let plan = json!({"workId":"w","decisionId":"q","summary":"change","priority":1,"instructions":["repair"],"acceptance":["works"],"dependencies":[],"likelyPaths":[],"evidenceIds":["i"]});
    let mut fix = plan.clone();
    let id = "a".repeat(64);
    fix["priority"] = json!(0);
    fix["evidenceIds"] = json!([id]);
    fix["dispositions"] = json!([
        {"id":id,"action":"fix","reason":"reproduced"},
        {"id":"b".repeat(64),"action":"false_positive","reason":"guarded"}
    ]);
    let before = calls(&state).len();
    assert!(call("deck_forge_follow_up", plan.clone()).await.is_err());
    let mut duplicate = fix.clone();
    duplicate["dispositions"][1]["id"] = json!(id);
    assert!(call("deck_forge_follow_up", duplicate).await.is_err());
    assert_eq!(calls(&state).len(), before);
    for ids in [json!([]), json!(["b".repeat(64)]), json!([id, id])] {
        let mut bad = fix.clone();
        bad["evidenceIds"] = ids;
        let before = calls(&state).len();
        assert!(call("deck_forge_follow_up", bad).await.is_err());
        assert_eq!(calls(&state).len(), before);
    }
    for action in ["start", "fix", "wait", "no_fix", "ask_user"] {
        let receipt = json!({"workId":"w","decisionId":"q","action":action});
        reply(&state, receipt.clone());
        let (name, a) = match action {
            "start" => ("deck_forge_start", plan.clone()),
            "fix" => ("deck_forge_follow_up", fix.clone()),
            _ => {
                let mut a = receipt;
                a["reason"] = json!("reason");
                if action == "no_fix" {
                    a["dispositions"] = json!([fix["dispositions"][1]]);
                }
                ("deck_forge_resolve", a)
            }
        };
        assert_eq!(call(name, a).await.unwrap()["action"], action);
        if action == "fix" {
            assert_eq!(
                calls(&state).last().unwrap()["dispositions"],
                fix["dispositions"]
            );
        }
    }
    for code in [
        "STALE",
        "CONFLICT",
        "INVALID",
        "UNAUTHORIZED",
        "NOT_FOUND",
        "GITHUB_UNAVAILABLE",
        "BUSY",
    ] {
        reply(&state, json!(code));
        let count = calls(&state).len();
        let err = call("deck_forge_list", json!({})).await.unwrap_err();
        assert!(err.contains(code), "{err}");
        assert_eq!(
            calls(&state).len() - count,
            if code == "BUSY" { 2 } else { 1 }
        );
    }
}

#[tokio::test]
async fn lead_inventory_and_calls_follow_the_live_project() {
    use crate::session_mcp::{Bridge, tests::call};
    let (_temp, app, state, args) = authorized_runner("codex", "gpt-6.1-sol");
    let (session, _) = coordinator::prepare(&app, &[]).unwrap();
    let worker = create_bound(&app, &args, false).await;
    let admit = |id: &str, session: &str| {
        let mut store = app.store.lock().unwrap();
        let cmd=serde_json::from_value(json!({"api":deck2_shared::API,"id":id,"session":session,"mode":"session_v1","prompt":"Coordinate"})).unwrap();
        let mut r = store.admit(&cmd).unwrap();
        r.phase = deck2_shared::Phase::Running;
        r.thread = Some("thread".into());
        r.turn = Some("turn".into());
        r.dispatch_ms = Some(crate::now());
        store.save(&mut r).unwrap();
    };
    admit("coordination-root", &session.id);
    let lead = Bridge::start(&app, "coordination-root").await.unwrap();
    let count = |b: &Bridge| {
        b.inventory()
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["name"].as_str().unwrap().starts_with("deck_forge_"))
            .count()
    };
    assert_eq!(count(&lead), 6);
    for tool in lead.inventory().as_array().unwrap() {
        let name = tool["name"].as_str().unwrap();
        if matches!(
            name,
            "deck_forge_start" | "deck_forge_follow_up" | "deck_forge_resolve"
        ) {
            let schema = &tool["inputSchema"];
            assert_eq!(
                schema["properties"].get("dispositions").is_some(),
                name != "deck_forge_start"
            );
            assert_eq!(
                schema["required"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("dispositions")),
                name == "deck_forge_follow_up"
            );
        }
    }
    let (task, attempt) = {
        let mut store = app.store.lock().unwrap();
        let task = crate::session_tasks::tool(
            &mut store,
            "coordination-root",
            "deck_delegate",
            &json!({"agent":"apply-deep","task":"Report"}),
            "task-id",
        )
        .unwrap()["taskId"]
            .as_str()
            .unwrap()
            .to_string();
        let attempt = store.task(&task).unwrap().attempts[0].id.clone();
        (task, attempt)
    };
    let member = Bridge::start_member(&app, &task, &attempt).await.unwrap();
    assert_eq!(count(&member), 0);
    admit("execution-root", worker["sessionId"].as_str().unwrap());
    let tree = Bridge::start(&app, "execution-root").await.unwrap();
    assert_eq!(count(&tree), 0);
    reply(&state, json!({"items":[],"fingerprint":"1".repeat(64)}));
    let list = |a| call(lead.config.clone(), "deck_forge_list", a);
    assert_eq!(
        list(json!({"projectId":"foreign"})).await["result"]["isError"],
        true
    );
    let result = list(json!({})).await;
    assert_eq!(result["result"]["isError"], false, "{result}");
    assert_eq!(
        calls(&state),
        vec![json!({"projectId":args["projectId"],"view":"pending"})]
    );
    app.store
        .lock()
        .unwrap()
        .conn
        .execute("UPDATE forge_authorizations SET enabled=0", [])
        .unwrap();
    assert!(list(json!({})).await.get("error").is_some());
    assert_eq!(count(&lead), 0);
    assert_eq!(calls(&state).len(), 1);
    assert!(coordinator::prepare(&app, &[]).is_err());
}
