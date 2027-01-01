use super::*;
use tower::ServiceExt;
fn scope_fixture() -> (tempfile::TempDir, App) {
    let d = tempfile::tempdir().unwrap();
    let app = App::new(
        Store::open_memory(d.path().to_str().unwrap()).unwrap(),
        "127.0.0.1:1234".into(),
        "/missing".into(),
        None,
        "admin".into(),
        "recover".into(),
    );
    *app.scope_root.lock().unwrap() = Some(d.path().join("scopes"));
    (d, app)
}

#[tokio::test]
async fn standalone_skills_routes_enforce_browser_authentication_and_origin() {
    let (_dir, app) = scope_fixture();
    let routes = router(app.clone());
    let request = |method, path, cookie, origin| {
        let mut builder = axum::http::Request::builder()
            .method(method)
            .uri(path)
            .header("host", &app.host)
            .header("content-type", "application/json");
        if cookie {
            builder = builder.header("cookie", format!("{}={}", app.cookie_name, app.cookie));
        }
        if origin {
            builder = builder.header("origin", format!("http://{}", app.host));
        }
        builder.body(Body::from("{}")).unwrap()
    };
    for path in ["/api/skills", "/api/skills/operations/missing"] {
        let response = routes.clone().oneshot(request("GET", path, false, false)).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    let path = "/api/skills/operations";
    for (cookie, origin) in [(false, true), (true, false)] {
        let response = routes.clone().oneshot(request("POST", path, cookie, origin)).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    let response = routes.clone().oneshot(request("POST", path, true, true)).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let response = routes.oneshot(request("GET", "/api/skills/operations/missing", true, false)).await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn review_shell_nonces_and_chunks_are_served_by_the_router() {
    use http_body_util::BodyExt;
    let (_dir, app) = scope_fixture();
    let host = app.host.to_owned();
    let routes = router(app);
    let get = |path: &str| {
        let request = axum::http::Request::builder()
            .uri(path)
            .header("host", &host)
            .body(Body::empty())
            .unwrap();
        routes.clone().oneshot(request)
    };
    let mut nonces = std::collections::HashSet::new();
    for path in ["/", "/index.html", "/"] {
        let res = get(path).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
        let csp = res.headers()["content-security-policy"].to_str().unwrap();
        assert!(csp.split("; ").any(|rule| rule == "script-src 'self'"));
        let style = csp.split("; ").find(|rule| rule.starts_with("style-src ")).unwrap();
        let nonce = style.split("'nonce-").nth(1).unwrap().trim_end_matches('\'').to_owned();
        assert!(nonce.len() >= 22 && nonces.insert(nonce.clone()));
        let html = res.into_body().collect().await.unwrap().to_bytes();
        assert!(String::from_utf8_lossy(&html).contains(&format!("nonce=\"{nonce}\"")));
    }

    let chunk = ASSETS.get_dir("chunks").unwrap().files()
        .find(|file| file.path().extension().is_some_and(|ext| ext == "js")).unwrap();
    let res = get(&format!("/{}", chunk.path().display())).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(res.headers()[header::CONTENT_TYPE].to_str().unwrap().contains("javascript"));
    assert_eq!(res.headers()[header::CACHE_CONTROL], "public, max-age=31536000, immutable");
    assert_eq!(res.headers()["x-content-type-options"], "nosniff");
    let missing = get("/chunks/missing.js").await.unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(missing.headers()[header::CACHE_CONTROL], "no-store");
}

#[tokio::test]
async fn legacy_review_routes_require_authentication_and_return_gone() {
    use http_body_util::BodyExt;
    let (_dir, app) = scope_fixture();
    let host = app.host.to_owned();
    let session = app.store.lock().unwrap().session.clone();
    let cookie = format!("{}={}", app.cookie_name, app.cookie);
    let routes = router(app);
    let catalog = format!("/api/sessions/{session}/git");
    let file = format!("{catalog}/revision/file");
    for path in [catalog, file] {
        for origin in [None, Some("http://evil.invalid"), Some("http://127.0.0.1:1234")] {
            let mut get = axum::http::Request::builder().uri(&path).header("host", &host);
            if let Some(origin) = origin {
                get = get.header("origin", origin).header("cookie", &cookie);
            }
            let res = routes.clone().oneshot(get.body(Body::empty()).unwrap()).await.unwrap();
            if origin != Some("http://127.0.0.1:1234") {
                assert_eq!(res.status(), StatusCode::FORBIDDEN);
                continue;
            }
            assert_eq!(res.status(), StatusCode::GONE);
            let body = res.into_body().collect().await.unwrap().to_bytes();
            let problem: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(problem["code"], "review_replaced");
            assert!(problem["message"].as_str().unwrap().to_lowercase().contains("reload"));
        }
    }
}

#[tokio::test]
async fn workspace_stream_authorizes_and_replays_commit_between_bootstrap_and_subscribe() {
    use http_body_util::BodyExt;
    let dir = tempfile::tempdir().unwrap();
    let store =
        Store::open(&dir.path().join("state.db"), dir.path().to_str().unwrap()).unwrap();
    let app = App::new(
        store,
        "127.0.0.1:1234".into(),
        "/missing".into(),
        None,
        "admin".into(),
        "recover".into(),
    );
    let router = router(app.clone());
    let get = |path: &str, authenticated| {
        let mut req = axum::http::Request::builder()
            .uri(path)
            .header("host", &app.host);
        if authenticated {
            req = req.header("cookie", format!("{}={}", app.cookie_name, app.cookie));
        }
        req.body(Body::empty()).unwrap()
    };
    let denied = router
        .clone()
        .oneshot(get("/api/workspace/events", false))
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    let bootstrap = router
        .clone()
        .oneshot(get("/api/workspace?transport=events", true))
        .await
        .unwrap();
    assert_eq!(bootstrap.status(), StatusCode::OK);
    let cursor = bootstrap.headers()["x-deck-workspace-cursor"]
        .to_str()
        .unwrap()
        .to_owned();
    let initial: serde_json::Value =
        serde_json::from_slice(&bootstrap.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(initial["queue_paused"], true);
    let change = sidebar_call(
        &app,
        "/api/queue",
        json!({"api": API, "paused": false}),
        true,
        true,
    )
    .await;
    assert_eq!(change.status(), StatusCode::OK);
    let path = format!("/api/workspace/events?after={cursor}");
    for _ in 0..2 {
        let response = router.clone().oneshot(get(&path, true)).await.unwrap();
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "text/event-stream"
        );
        let mut body = response.into_body();
        assert_eq!(
            body.frame().await.unwrap().unwrap().into_data().unwrap(),
            ": ready\n\n"
        );
        let frame = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                let frame = body.frame().await.unwrap().unwrap().into_data().unwrap();
                if !frame.starts_with(b"event: heartbeat") {
                    break frame;
                }
            }
        })
        .await
        .unwrap();
        let frame = std::str::from_utf8(&frame).unwrap();
        assert!(frame.contains("event: delta"));
        let payload: serde_json::Value = serde_json::from_str(
            frame
                .lines()
                .find_map(|line| line.strip_prefix("data: "))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(payload["fields"]["queue_paused"], false);
        assert_eq!(payload["collections"], json!({}));
    }
    // Publish enough committed revisions to evict the original cursor.
    for revision in 0..=crate::workspace_events::REPLAY_FRAMES {
        let response = sidebar_call(
            &app,
            "/api/queue",
            json!({"api": API, "paused": revision % 2 == 0}),
            true,
            true,
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let snapshot = router
            .clone()
            .oneshot(get("/api/workspace?transport=events", true))
            .await
            .unwrap();
        assert_eq!(snapshot.status(), StatusCode::OK);
    }
    let lagged = router.clone().oneshot(get(&path, true)).await.unwrap();
    let frames = lagged.into_body().collect().await.unwrap().to_bytes();
    assert!(
        std::str::from_utf8(&frames)
            .unwrap()
            .contains("event: resync")
    );
    let foreign_epoch = router
        .oneshot(get("/api/workspace/events?after=old:0", true))
        .await
        .unwrap();
    let frames = foreign_epoch
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes();
    assert!(
        std::str::from_utf8(&frames)
            .unwrap()
            .contains("event: resync")
    );
}

pub(crate) async fn sidebar_call(
    app: &App,
    path: &str,
    body: serde_json::Value,
    auth: bool,
    origin: bool,
) -> Response {
    let mut r = axum::http::Request::builder()
        .method("POST")
        .uri(path)
        .header("host", &app.host)
        .header("content-type", "application/json");
    if auth {
        r = r.header("cookie", format!("{}={}", app.cookie_name, app.cookie));
    }
    if origin {
        r = r.header("origin", format!("http://{}", app.host));
    }
    router(app.clone())
        .oneshot(r.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap()
}

// Protects send-latency attribution: a send delayed by a workspace
// projection must name it, with waits that fit inside the observed span.
// Oracle: the holder's known hold time; fails if the blocker is untagged.
#[tokio::test]
async fn send_behind_a_workspace_projection_reports_the_projection() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("state.db"), dir.path().to_str().unwrap()).unwrap();
    let session = store.session.clone();
    let app = App::new(store, "127.0.0.1:1234".into(), "/missing".into(), None, "admin".into(), "recover".into());
    // Build the router before contention: production builds it once at startup.
    let routed = router(app.clone());
    let post = |id: &str| {
        let body = json!({"api":API,"session":session,"id":id,"prompt":"p","queue":true,"fresh":false});
        axum::http::Request::builder().method("POST").uri("/api/commands")
            .header("host", &app.host).header("content-type", "application/json")
            .header("cookie", format!("{}={}", app.cookie_name, app.cookie))
            .header("origin", format!("http://{}", app.host))
            .body(Body::from(body.to_string())).unwrap()
    };
    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let holder = {
        let app = app.clone();
        std::thread::spawn(move || {
            let mut trace = crate::latency::Trace::new("workspace");
            let active = trace.lock(&app.active, crate::latency::Lock::Active);
            let history = trace.lock(&app.history, crate::latency::Lock::History);
            let store = trace.lock(&app.store, crate::latency::Lock::Store);
            held_tx.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(150));
            trace.release();
            drop((store, history, active));
        })
    };
    held_rx.recv().unwrap();
    let blocked = routed.clone().oneshot(post("behind-projection")).await.unwrap();
    holder.join().unwrap();
    assert_eq!(blocked.status(), StatusCode::OK);
    let timing = blocked.headers()["server-timing"].to_str().unwrap().to_owned();
    let part = |name: &str| -> f64 {
        timing.split(", ").find_map(|p| p.strip_prefix(name)?.strip_prefix(";dur=")?.split(';').next()?.parse().ok())
            .unwrap_or_else(|| panic!("{name} missing in {timing}"))
    };
    assert!(timing.contains("deck_lock_blocker") && timing.contains("desc=\"workspace\""), "{timing}");
    assert!(part("deck_lock_blocker") >= 100.0, "{timing}");
    // The first lock the sender needs is the one being held.
    assert!(part("deck_lock_pre") + part("deck_lock_active") >= 100.0, "{timing}");
    assert!(part("deck_lock_pre") + part("deck_lock_active") + part("deck_lock_history") + part("deck_lock_store")
        <= part("deck_receipt"), "waits exceed the handler wall time: {timing}");
    let kept = crate::latency::take_submit("behind-projection").expect("submit waits retained for dispatch");
    assert_eq!(kept.blocker, "workspace");
    // A send after release is uncontended and says so.
    let idle = routed.clone().oneshot(post("after-release")).await.unwrap();
    assert_eq!(idle.status(), StatusCode::OK);
    let idle_timing = idle.headers()["server-timing"].to_str().unwrap().to_owned();
    assert!(idle_timing.contains("desc=\"none\""), "{idle_timing}");
    assert_eq!(crate::latency::ORDER_VIOLATIONS.load(std::sync::atomic::Ordering::Relaxed), 0);
}

#[tokio::test]
async fn remove_settled_local_session_with_task_history() {
    remove_settled_session_with_blocked_integration(deck2_shared::Phase::Completed).await;
}

#[tokio::test]
async fn remove_settled_local_session_with_failed_task_history() {
    remove_settled_session_with_blocked_integration(deck2_shared::Phase::Failed).await;
}

async fn remove_settled_session_with_blocked_integration(terminal_phase: deck2_shared::Phase) {
    use deck2_shared::{Phase, TaskReport};
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().to_str().unwrap();
    let path = dir.path().join("state.db");
    let project_file = dir.path().join("project.txt");
    let native_transcript = dir.path().join("native-transcript.jsonl");
    std::fs::write(&project_file, "Project contents").unwrap();
    std::fs::write(&native_transcript, "Native history").unwrap();
    let mut store = Store::open(&path, project).unwrap();
    let keep = store.session.clone();
    let session = "removal-fixture";
    store.register_codex("a".repeat(64)).unwrap();
    store
        .create_session(
            &serde_json::from_value(json!({
                "api": API, "id": session, "title": "Disposable history",
                "members": {"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"},
                             "investigate":{"runnerId":"codex","modelId":"gpt-6.1-sol"}}
            }))
            .unwrap(),
        )
        .unwrap();
    let mut root = store
        .admit(
            &serde_json::from_value(json!({
                "api": API, "id": "removal-root", "session": session,
                "prompt": "Coordinate the task", "mode": "session_v1"
            }))
            .unwrap(),
        )
        .unwrap();
    root.phase = Phase::Running;
    root.generation = "fixture-generation".into();
    root.dispatch_ms = Some(crate::now());
    root.thread = Some("fixture-thread".into());
    root.turn = Some("fixture-turn".into());
    store.save(&mut root).unwrap();
    let task = crate::session_tasks::tool(
        &mut store,
        &root.id,
        "deck_delegate",
        &json!({"agent":"investigate","task":"Inspect the project"}),
        "fixture-delegation",
    )
    .unwrap();
    let decision = crate::session_decisions::tool(
        &mut store,
        &root.id,
        "deck_decision_open",
        &json!({"commandId":"removal-open-question","key":"scope","question":"Continue?",
            "source":{"promptId":root.id}}),
    )
    .unwrap();
    let mut task = store.task(task["taskId"].as_str().unwrap()).unwrap();
    let attempt = task.attempts[0].id.clone();
    store
        .record_graph_query(
            &task.id,
            &attempt,
            "removal-graph-query",
            &json!({"phase":"accepted","tool":"search_graph"}),
        )
        .unwrap();
    root.phase = Phase::Completed;
    store.save(&mut root).unwrap();
    let keep_input = store
        .admit(
            &serde_json::from_value(json!({
                "api": API, "id": "unrelated-queued", "session": keep,
                "prompt": "Keep this input", "mode": "read_only", "queue": true
            }))
            .unwrap(),
        )
        .unwrap();
    let snapshot = store
        .capture_snapshot(
            &root.id,
            &task.id,
            &attempt,
            "fixture-snapshot",
            "project.txt",
            "Project contents".into(),
            deck2_shared::HelperSelection {
                version: "fixture".into(),
                executable: "fixture".into(),
                catalog: "fixture".into(),
            },
        )
        .unwrap();
    store
        .snapshot_access(&snapshot.id, &attempt, "fixture-read")
        .unwrap();
    let app = App::new(
        store,
        "127.0.0.1:32123".into(),
        "/missing-native".into(),
        Some("unavailable fixture".into()),
        "admin".into(),
        "reopen".into(),
    );

    let remove = || {
        sidebar_call(
            &app,
            "/api/sessions/removal-fixture/remove",
            json!({"api": API}),
            true,
            true,
        )
    };
    for (phase, message) in [
        (Phase::Accepted, "active and queued work"),
        (Phase::Uncertain, "uncertain process ownership"),
    ] {
        task.attempts[0].phase = phase;
        app.store.lock().unwrap().save_task(&task).unwrap();
        let response = remove().await;
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        assert!(String::from_utf8_lossy(&body).contains(message));
        assert!(app.store.lock().unwrap().task(&task.id).is_ok());
    }
    {
        let store = app.store.lock().unwrap();
        let task_attempt = &mut task.attempts[0];
        if terminal_phase == Phase::Completed {
            task_attempt.report = Some(TaskReport {
                attempt: attempt.clone(),
                digest: crate::tasks::digest(b"Member report"),
                text: "Member report".into(),
            });
        }
        task_attempt.phase = terminal_phase;
        task_attempt.settled_ms = Some(crate::now());
        store.save_normal_task(&task).unwrap();
    }
    let response = remove().await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    assert!(String::from_utf8_lossy(&body).contains("outstanding decisions"));
    let mut outcome = {
        let mut store = app.store.lock().unwrap();
        crate::session_decisions::user(
            &mut store,
            session,
            &json!({
                "commandId":"removal-cancel-question","decisionId":decision["decisionId"],
                "expectedRevision":1,"type":"decision.cancel","note":"Cancelled by user"
            }),
        )
        .unwrap();
        store.enqueue_task_outcome(&task.id, &attempt).unwrap();
        store
            .all()
            .unwrap()
            .into_iter()
            .find(|r| r.continuation.is_some())
            .unwrap()
    };
    assert_eq!(remove().await.status(), StatusCode::CONFLICT);
    {
        let mut store = app.store.lock().unwrap();
        outcome.phase = Phase::Running;
        store.save(&mut outcome).unwrap();
        let result = crate::session_tasks::tool(
            &mut store,
            &outcome.id,
            "deck_task_result",
            &json!({"taskId":task.id,"attempt":1}),
            "removal-read-outcome",
        )
        .unwrap();
        let integration = crate::session_tasks::tool(
            &mut store,
            &outcome.id,
            "deck_task_integrate",
            &json!({"taskId":task.id,"attempt":1,"state":"blocked",
                "note":"Follow-up recorded for later","evidenceSeqs":[result["resultSeq"]]}),
            "removal-integrate-outcome",
        )
        .unwrap();
        assert_eq!(integration["state"], "blocked");
    }
    assert_eq!(remove().await.status(), StatusCode::CONFLICT);
    {
        let mut store = app.store.lock().unwrap();
        outcome.phase = Phase::Completed;
        store.save(&mut outcome).unwrap();
        Store::inspect(&store.conn, project).unwrap();
        store
            .conn
            .execute_batch(
                "CREATE TRIGGER fail_removal BEFORE DELETE ON sessions
            BEGIN SELECT RAISE(ABORT, 'fixture fault'); END;",
            )
            .unwrap();
    }
    assert_eq!(remove().await.status(), StatusCode::CONFLICT);
    {
        let store = app.store.lock().unwrap();
        assert!(store.task(&task.id).is_ok());
        assert!(store.get(&root.id).unwrap().is_some());
        assert!(store.read_snapshot(&snapshot.id, Some(&attempt)).is_ok());
        Store::inspect(&store.conn, project).unwrap();
        store
            .conn
            .execute_batch("DROP TRIGGER fail_removal")
            .unwrap();
    }
    let response = remove().await;
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    drop(app);

    let store = Store::open(&path, project).unwrap();
    assert!(store.session_by_id(session).is_err());
    assert!(store.get(&root.id).unwrap().is_none());
    assert!(store.task(&task.id).is_err());
    assert_eq!(store.session_by_id(&keep).unwrap().id, keep);
    assert_eq!(
        store.get(&keep_input.id).unwrap().unwrap().phase,
        Phase::Queued
    );
    for table in [
        "task_calls",
        "cbm_queries",
        "read_snapshots",
        "snapshot_accesses",
        "session_events",
        "session_decisions",
        "decision_commands",
    ] {
        let rows: usize = store
            .conn
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(rows, 0, "{table}");
    }
    assert_eq!(
        std::fs::read_to_string(&project_file).unwrap(),
        "Project contents"
    );
    assert_eq!(
        std::fs::read_to_string(&native_transcript).unwrap(),
        "Native history"
    );
}

// protects: Q91-01 rejects target authority reuse and mismatched retries at the production route.
// Oracle: explicit transition creates a new current contract and leaves
// historical session identity, selection, native context and grants intact.
#[tokio::test]
async fn legacy_transition_preserves_source_and_starts_with_relay_authority() {
    let d=tempfile::tempdir().unwrap();
    let binary=d.path().join("codex");
    std::fs::write(&binary,include_bytes!("../../../../scripts/fixtures/s7-codex.py")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&binary,std::fs::Permissions::from_mode(0o700)).unwrap();
    let app=App::new(Store::open_memory(d.path().to_str().unwrap()).unwrap(),"127.0.0.1:1234".into(),binary,None,"admin".into(),"recover".into());
    *app.scope_root.lock().unwrap()=Some(d.path().join("scopes"));
    *app.native_role_root.lock().unwrap()=d.path().join("roles");
    let mut source=app.store.lock().unwrap().create_session(&serde_json::from_value(json!({"api":API,"id":"legacy-source-session","title":"Legacy"})).unwrap()).unwrap();
    {
        let mut store=app.store.lock().unwrap();
        store.bind_native(&source.id,"historical-readonly-thread",deck2_shared::Mode::ReadOnly,deck2_shared::NativeRunner::Codex).unwrap();
        source=store.session_by_id(&source.id).unwrap();
        let mut config=store.configuration().unwrap();config.revision+=1;config.team_enabled=false;store.save_configuration(&config).unwrap();
    }
    let digest=crate::tasks::digest(&serde_json::to_vec(&source).unwrap());
    let body=json!({"api":API,"expected_source_digest":digest,"session":{"api":API,"id":"canonical-transition-session","title":"Canonical","members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"}}}});
    let url="/api/sessions/legacy-source-session/transition";
    // An ordinary existing session must never be repurposed, even when all
    // normalized assignments/title match and approvals are omitted.
    for approvals in ["yolo", "relay"] {
        let mut existing=body["session"].clone();
        existing["id"]=json!(format!("existing-{approvals}-target"));
        existing["approvals"]=json!(approvals);
        assert_eq!(sidebar_call(&app,"/api/sessions",existing.clone(),true,true).await.status(),StatusCode::OK);
        let before={
            let mut store=app.store.lock().unwrap();
            store.bind_native(existing["id"].as_str().unwrap(),"unrelated-native-thread",deck2_shared::Mode::SessionV1,deck2_shared::NativeRunner::Codex).unwrap();
            serde_json::to_value(store.sessions().unwrap()).unwrap()
        };
        let mut collision=body.clone();
        existing.as_object_mut().unwrap().remove("approvals");
        collision["session"]=existing;
        assert_eq!(sidebar_call(&app,url,collision,true,true).await.status(),StatusCode::CONFLICT,"unrelated existing {approvals} target must be rejected");
        let store=app.store.lock().unwrap();
        assert_eq!(serde_json::to_value(store.sessions().unwrap()).unwrap(),before,"source and existing target must remain unchanged");
        assert_eq!(store.conn.query_row("SELECT COUNT(*) FROM meta WHERE key LIKE 'session-transition:%'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    }
    let response=sidebar_call(&app,url,body.clone(),true,true).await;
    let status=response.status();
    assert_eq!(status,StatusCode::OK);
    let value:serde_json::Value=serde_json::from_slice(&axum::body::to_bytes(response.into_body(),1024*1024).await.unwrap()).unwrap();
    assert_eq!(status,StatusCode::OK,"{value}");
    assert_eq!(value["contract"]["approvals"],"relay");
    assert!(value["native"].is_null());
    assert!(value["original"].is_null());
    assert_eq!(value["contract"]["members"].as_object().unwrap().len(),crate::session_contract::MEMBERS.len());
    let after=app.store.lock().unwrap().session_by_id(&source.id).unwrap();
    assert_eq!(serde_json::to_value(after).unwrap(),serde_json::to_value(&source).unwrap());
    assert_eq!(sidebar_call(&app,url,body.clone(),true,true).await.status(),StatusCode::OK,"retry must be idempotent");
    let before=serde_json::to_value(app.store.lock().unwrap().sessions().unwrap()).unwrap();
    let mut changed=body.clone(); changed["session"]["title"]=json!("Different retry");
    assert_eq!(sidebar_call(&app,url,changed,true,true).await.status(),StatusCode::CONFLICT);
    let mut changed=body.clone(); changed["session"]["members"]["lead"]["modelId"]=json!("gpt-6.1-terra");
    assert_eq!(sidebar_call(&app,url,changed,true,true).await.status(),StatusCode::CONFLICT);
    let other=app.store.lock().unwrap().create_session(&serde_json::from_value(json!({"api":API,"id":"other-legacy-source","title":"Other"})).unwrap()).unwrap();
    let mut changed=body.clone();changed["expected_source_digest"]=json!(crate::tasks::digest(&serde_json::to_vec(&other).unwrap()));
    assert_eq!(sidebar_call(&app,"/api/sessions/other-legacy-source/transition",changed,true,true).await.status(),StatusCode::CONFLICT);
    assert_eq!(serde_json::to_value(app.store.lock().unwrap().sessions().unwrap().into_iter().filter(|s|s.id!=other.id).collect::<Vec<_>>()).unwrap(),before);
    let mut foreign=body.clone();foreign["session"]["project_id"]=json!("foreign-project");
    assert_eq!(sidebar_call(&app,url,foreign,true,true).await.status(),StatusCode::CONFLICT);
    let mut explicit=body.clone();explicit["session"]["approvals"]=json!("relay");
    assert_eq!(sidebar_call(&app,url,explicit,true,true).await.status(),StatusCode::OK,"explicit and omitted relay are equivalent retries");
    let mut elevated=body.clone(); elevated["session"]["id"]=json!("forbidden-yolo-transition"); elevated["session"]["approvals"]=json!("yolo");
    assert_eq!(sidebar_call(&app,url,elevated,true,true).await.status(),StatusCode::CONFLICT);
    let mut stale=body;stale["expected_source_digest"]=json!("0".repeat(64));
    assert_eq!(sidebar_call(&app,url,stale,true,true).await.status(),StatusCode::CONFLICT);
    assert!(!app.store.lock().unwrap().configuration().unwrap().team_enabled,"historical disabled Investigator selection must remain unchanged");
    {
        let mut store=app.store.lock().unwrap();
        let mut r=store.admit(&serde_json::from_value(json!({"api":API,"id":"historical-unsettled-input","session":source.id,"mode":"read_only","prompt":"Do not replay"})).unwrap()).unwrap();
        r.phase=deck2_shared::Phase::Uncertain;store.save(&mut r).unwrap();
    }
    let guarded=json!({"api":API,"expected_source_digest":digest,"session":{"api":API,"id":"blocked-unsettled-transition","title":"Blocked","members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"}}}});
    assert_eq!(sidebar_call(&app,url,guarded,true,true).await.status(),StatusCode::CONFLICT);
}
// Protects auth/CSRF and durable title validation at the real production router.
#[tokio::test]
async fn sidebar_mutations_keep_auth_scope_and_names() {
    let (_d, app) = scope_fixture();
    let id = app.store.lock().unwrap().session.clone();
    let url = format!("/api/sessions/{id}/rename");
    let body = json!({"api":API,"title":"Renamed"});
    assert_eq!(
        sidebar_call(&app, &url, body.clone(), false, true)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        sidebar_call(&app, &url, body.clone(), true, false)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        sidebar_call(
            &app,
            &url,
            json!({"api":API,"title":"bad\nname"}),
            true,
            true
        )
        .await
        .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        sidebar_call(&app, &url, body, true, true).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        app.store.lock().unwrap().session_by_id(&id).unwrap().title,
        "Renamed"
    );
    assert_eq!(
        sidebar_call(
            &app,
            "/api/sessions/foreign-session/rename",
            json!({"api":API,"title":"Other"}),
            true,
            true
        )
        .await
        .status(),
        StatusCode::CONFLICT
    );
}
#[tokio::test]
async fn project_trust_is_explicit_and_bound_to_the_registered_folder() {
    let (d, app) = scope_fixture();
    let root = d.path().join("trust-target");
    std::fs::create_dir(&root).unwrap();
    let path = root.to_str().unwrap();
    let key = crate::projects::id(path);
    let add = json!({"api":API,"root":root,"trusted":true});
    let saved = || app.store.lock().unwrap().trusted_project(path).unwrap();

    for (auth, origin) in [(false, true), (true, false)] {
        assert_eq!(sidebar_call(&app, "/api/projects", add.clone(), auth, origin).await.status(), StatusCode::FORBIDDEN);
    }
    assert!(app.store.lock().unwrap().project_by_id(&key).is_err());
    let startup_trust = app.store.lock().unwrap().trusted_project(&app.project).unwrap();
    assert_eq!(sidebar_call(&app, "/api/projects", add, true, true).await.status(), StatusCode::OK);
    assert!(saved());
    let binding = app.store.lock().unwrap().project_by_id(&key).unwrap();
    let add_default = json!({"api":API,"root":root});
    assert_eq!(sidebar_call(&app, "/api/projects", add_default.clone(), true, true).await.status(), StatusCode::OK);
    assert!(saved());
    let revoke = json!({"api":API,"project":path,"binding":binding,"trusted":false});
    assert_eq!(sidebar_call(&app, "/api/project/trust", revoke.clone(), true, true).await.status(), StatusCode::OK);
    assert!(!saved());

    std::fs::rename(&root, d.path().join("previous-trust-target")).unwrap();
    std::fs::create_dir(&root).unwrap();
    let grant = json!({"api":API,"project":path,"binding":binding,"trusted":true});
    assert_eq!(sidebar_call(&app, "/api/project/trust", grant.clone(), true, true).await.status(), StatusCode::CONFLICT);
    assert_eq!(sidebar_call(&app, "/api/projects", add_default, true, true).await.status(), StatusCode::OK);
    assert!(!saved());
    assert_eq!(sidebar_call(&app, "/api/project/trust", grant, true, true).await.status(), StatusCode::CONFLICT);
    let replacement = app.store.lock().unwrap().project_by_id(&key).unwrap();
    assert_eq!(sidebar_call(&app, "/api/project/trust", json!({"api":API,"project":path,"binding":replacement,"trusted":true}), true, true).await.status(), StatusCode::OK);
    assert_eq!(sidebar_call(&app, "/api/project/trust", revoke, true, true).await.status(), StatusCode::CONFLICT);
    assert!(saved());
    assert_eq!(app.store.lock().unwrap().trusted_project(&app.project).unwrap(), startup_trust);
}

// Removal is a navigation preference: retain history, reject active and last-project removal.
#[tokio::test]
async fn sidebar_project_remove_guards_and_restore() {
    let (d, app) = scope_fixture();
    let first = {
        let store = app.store.lock().unwrap();
        store.session_by_id(&store.session).unwrap()
    };
    assert_eq!(
        sidebar_call(
            &app,
            &format!("/api/projects/{}/remove", first.project.id),
            json!({"api":API}),
            true,
            true
        )
        .await
        .status(),
        StatusCode::CONFLICT
    );
    let dir = d.path().join("second");
    std::fs::create_dir(&dir).unwrap();
    assert_eq!(
        sidebar_call(
            &app,
            "/api/projects",
            json!({"api":API,"root":dir}),
            true,
            true
        )
        .await
        .status(),
        StatusCode::OK
    );
    let project = crate::projects::id(dir.to_str().unwrap());
    {
        let mut store = app.store.lock().unwrap();
        store
            .create_session(&deck2_shared::SessionCommand {
                api: API,
                id: "sidebar-session".into(),
                title: "Sidebar session".into(),
                project_id: Some(project.clone()),
                members: None,
                approvals: None,
            })
            .unwrap();
        store
            .admit(&deck2_shared::ScopedSubmit {
                api: API,
                id: "sidebar-command".into(),
                session: "sidebar-session".into(),
                prompt: "queued fixture".into(),
                attachments: vec![],
                mode: deck2_shared::Mode::ReadOnly,
                queue: true,
                fresh: true,
            })
            .unwrap();
    }
    assert_eq!(
        sidebar_call(
            &app,
            &format!("/api/projects/{project}/remove"),
            json!({"api":API}),
            true,
            true
        )
        .await
        .status(),
        StatusCode::CONFLICT
    );
    {
        let mut store = app.store.lock().unwrap();
        store.request_cancel("sidebar-command").unwrap();
    }
    assert_eq!(
        sidebar_call(
            &app,
            &format!("/api/projects/{project}/remove"),
            json!({"api":API}),
            true,
            true
        )
        .await
        .status(),
        StatusCode::OK
    );
    {
        let store = app.store.lock().unwrap();
        assert!(store.navigation().unwrap().projects[&project].hidden);
        assert!(store.session_by_id("sidebar-session").is_ok());
        assert!(!store.trusted_project(dir.to_str().unwrap()).unwrap());
    }
    assert_eq!(
        sidebar_call(
            &app,
            "/api/projects",
            json!({"api":API,"root":dir}),
            true,
            true
        )
        .await
        .status(),
        StatusCode::OK
    );
    assert!(!app.store.lock().unwrap().navigation().unwrap().projects[&project].hidden);
}

// Protects startup registration from reversing explicit removal, including first registration.
#[tokio::test]
async fn sidebar_hidden_registration_is_only_restored_by_explicit_add() {
    let (d, app) = scope_fixture();
    let dir = d.path().join("historical");
    std::fs::create_dir(&dir).unwrap();
    let id = crate::projects::id(dir.to_str().unwrap());
    {
        let mut store = app.store.lock().unwrap();
        let mut n = store.navigation().unwrap();
        n.projects.entry(id.clone()).or_default().hidden = true;
        store.save_navigation(&n).unwrap();
        store.register_project(dir.to_str().unwrap()).unwrap();
        store.register_project(dir.to_str().unwrap()).unwrap();
        assert!(
            store.navigation().unwrap().projects[&id].hidden,
            "automatic registration must retain removal"
        );
    }
    assert_eq!(
        sidebar_call(
            &app,
            "/api/projects",
            json!({"api":API,"root":dir}),
            true,
            true
        )
        .await
        .status(),
        StatusCode::OK
    );
    assert!(!app.store.lock().unwrap().navigation().unwrap().projects[&id].hidden);
    // Previously unavailable history: Add reaches the new-registration branch.
    let dir = d.path().join("new-history");
    std::fs::create_dir(&dir).unwrap();
    let id = crate::projects::id(dir.to_str().unwrap());
    {
        let store = app.store.lock().unwrap();
        let mut n = store.navigation().unwrap();
        n.projects.entry(id.clone()).or_default().hidden = true;
        store.save_navigation(&n).unwrap();
    }
    assert_eq!(
        sidebar_call(
            &app,
            "/api/projects",
            json!({"api":API,"root":dir}),
            true,
            true
        )
        .await
        .status(),
        StatusCode::OK
    );
    assert!(!app.store.lock().unwrap().navigation().unwrap().projects[&id].hidden);
}
// Protects same-ID local sessions and navigation entries from historical mutations.
#[tokio::test]
async fn sidebar_historical_mutations_reject_local_identity_collision() {
    let (d, app) = scope_fixture();
    let history = d.path().join("history");
    let id = app.store.lock().unwrap().session.clone();
    let dir = history.join("sessions").join(&id);
    std::fs::create_dir_all(&dir).unwrap();
    let project = crate::projects::id(d.path().to_str().unwrap());
    let bytes=json!({"v":1,"sessionId":id,"projectRoot":d.path(),"projectId":project,"title":"Historical","createdAt":"2026-01-01T00:00:00Z","members":{}}).to_string();
    std::fs::write(dir.join("session.json"), &bytes).unwrap();
    app.history_root(Some(history.clone()));
    use std::os::unix::fs::PermissionsExt;
    for path in [&history, &history.join("sessions"), &dir] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    std::fs::set_permissions(
        dir.join("session.json"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    assert_eq!(
        app.history.lock().unwrap().navigation_project(&id).unwrap(),
        project
    );
    let before = app.store.lock().unwrap().session_by_id(&id).unwrap().title;
    for action in ["rename", "remove"] {
        assert_eq!(
            sidebar_call(
                &app,
                &format!("/api/sidebar/projects/{project}/sessions/{id}/{action}"),
                json!({"api":API,"title":"Historical renamed"}),
                true,
                true
            )
            .await
            .status(),
            StatusCode::CONFLICT
        );
    }
    let store = app.store.lock().unwrap();
    assert_eq!(store.session_by_id(&id).unwrap().title, before);
    assert!(store.navigation().unwrap().sessions.is_empty());
    assert_eq!(
        std::fs::read_to_string(dir.join("session.json")).unwrap(),
        bytes
    );
}

// PROJECT73-Q03: HTTP omission resolves the startup selection once, before
// preparation and persistence; explicit/retried identity cannot switch roots.
#[tokio::test]
async fn project74_create_default_is_consistent_with_startup_project() {
    use http_body_util::BodyExt;
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let mut s = Store::open_memory(a.path().to_str().unwrap()).unwrap();
    let pa = s
        .project_by_id(&crate::projects::id(a.path().to_str().unwrap()))
        .unwrap();
    let pb = s.register_project(b.path().to_str().unwrap()).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let binary = a.path().join("codex");
    std::fs::write(
        &binary,
        include_bytes!("../../../../scripts/fixtures/s7-codex.py"),
    )
    .unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    let initial = App::new(
        s,
        "127.0.0.1:1234".into(),
        binary,
        None,
        "admin".into(),
        "recover".into(),
    );
    *initial.scope_root.lock().unwrap() = Some(a.path().join("scopes"));
    *initial.native_role_root.lock().unwrap() = a.path().join("roles");
    let app = initial.project_context(&pb.id).unwrap();
    for (id, project, expected) in [
        ("default-session", None, &pb),
        ("explicit-a-session", Some(&pa.id), &pa),
        ("explicit-b-session", Some(&pb.id), &pb),
        ("default-session", None, &pb),
    ] {
        let response = router(app.clone())
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/sessions")
                    .header("host", &app.host)
                    .header("origin", format!("http://{}", app.host))
                    .header("cookie", format!("{}={}", app.cookie_name, app.cookie))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"api":API,"id":id,"title":id,"project_id":project}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let value: serde_json::Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(value["project"]["id"], expected.id);
    }
    {
        let mut s = app.store.lock().unwrap();
        let r = s
            .admit(&ScopedSubmit {
                api: API,
                id: "default-fresh-input".into(),
                session: "default-session".into(),
                prompt: "fresh input".into(),
                mode: deck2_shared::Mode::ReadOnly,
                queue: true,
                fresh: true,
                attachments: vec![],
            })
            .unwrap();
        assert_eq!(r.configuration.unwrap().project, pb);
    }

    let response=router(app.clone()).oneshot(axum::http::Request::builder().method("POST").uri("/api/sessions")
            .header("host",&app.host).header("origin",format!("http://{}",app.host)).header("cookie",format!("{}={}",app.cookie_name,app.cookie)).header("content-type","application/json")
            .body(Body::from(json!({"api":API,"id":"prepared-default-session","title":"Prepared default","members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"}}}).to_string())).unwrap()).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        app.store
            .lock()
            .unwrap()
            .session_by_id("prepared-default-session")
            .unwrap()
            .project,
        pb
    );
    let calls = std::fs::read_to_string(a.path().join("calls.jsonl")).unwrap();
    let reads = calls
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|v| v["method"] == "config/read")
        .collect::<Vec<_>>();
    assert!(
        !reads.is_empty(),
        "creation must actually prepare native inventory"
    );
    assert!(
        reads.iter().all(|v| v["params"]["cwd"] == pb.root),
        "creation preparation crossed projects"
    );
    let conflict = create_session(
        State(app.clone()),
        Json(SessionCommand {
            api: API,
            id: "default-session".into(),
            title: "default-session".into(),
            project_id: Some(pa.id),
            members: None,
            approvals: None,
        }),
    )
    .await;
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    let workspace = workspace_response(&app);
    let value: serde_json::Value =
        serde_json::from_slice(&workspace.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert!(value["project_availability"][&pb.id].is_null());
}

// PROJECT73-Q05: actual prepared Investigator evidence belongs only to its
// root; a foreign project must remain unobserved until independently prepared.
#[tokio::test]
async fn project74_investigator_projection_is_project_bound() {
    use http_body_util::BodyExt;
    use std::os::unix::fs::PermissionsExt;
    let (d, app) = scope_fixture();
    let b = tempfile::tempdir().unwrap();
    let binary = d.path().join("codex");
    std::fs::write(d.path().join("case"), "ready").unwrap();
    std::fs::write(
        &binary,
        include_bytes!("../../../../scripts/fixtures/codex-investigator.py"),
    )
    .unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    let runner = crate::opencode::Runner::prepare_codex(
        &binary,
        d.path(),
        d.path(),
        crate::opencode::read_tools(),
        None,
    )
    .await
    .unwrap();
    *app.team.lock().unwrap() = Some(runner);
    let p = app
        .store
        .lock()
        .unwrap()
        .register_project(b.path().to_str().unwrap())
        .unwrap();
    let other = app.project_context(&p.id).unwrap();
    for (context, observed) in [(app.clone(), true), (other.clone(), false)] {
        let r = configuration(ProjectState(context.clone())).await;
        let v: serde_json::Value =
            serde_json::from_slice(&r.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(
            !v["observed"].is_null(),
            observed,
            "foreign Investigator appeared prepared"
        );
        let r = router(context.clone())
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/runners")
                    .header("host", &context.host)
                    .header(
                        "cookie",
                        format!("{}={}", context.cookie_name, context.cookie),
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let v: serde_json::Value =
            serde_json::from_slice(&r.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(v["open_code"]["ready"], observed);
    }
    let runner = crate::opencode::Runner::prepare_codex(
        &binary,
        d.path(),
        b.path(),
        crate::opencode::read_tools(),
        None,
    )
    .await
    .unwrap();
    *app.team.lock().unwrap() = Some(runner);
    let r = configuration(ProjectState(other)).await;
    let v: serde_json::Value =
        serde_json::from_slice(&r.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert!(!v["observed"].is_null());
}

#[tokio::test]
async fn project74_workspace_availability_is_per_project() {
    use http_body_util::BodyExt;
    let (_d, app) = scope_fixture();
    let b = tempfile::tempdir().unwrap();
    let binary = b.path().join("codex");
    std::fs::write(&binary, b"fixture edge").unwrap();
    let pb = {
        let mut s = app.store.lock().unwrap();
        let p = s.register_project(b.path().to_str().unwrap()).unwrap();
        let mut c = s.configuration_for(&p.root).unwrap();
        c.runner = Some(deck2_shared::RunnerBinding {
            path: binary.to_str().unwrap().into(),
            executable: crate::tasks::digest(b"fixture edge"),
            ownership: "external_unknown".into(),
            model: None,
            qualification: crate::runner_management::QUALIFICATION.into(),
            catalog: None,
        });
        c.revision = s.next_configuration_revision().unwrap();
        s.save_configuration(&c).unwrap();
        p
    };
    let r = workspace_response(&app);
    let v: serde_json::Value =
        serde_json::from_slice(&r.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert!(v["availability"].is_string());
    assert!(v["project_availability"][crate::projects::id(&app.project)].is_string());
    assert_eq!(v["project_availability"][pb.id], serde_json::Value::Null);
}

fn admit_owned(app: &App) -> bool {
    let Ok(mut active) = app.active.try_lock() else {
        return false;
    };
    let Ok(mut store) = app.store.try_lock() else {
        return false;
    };
    app.retain_auth_scope().unwrap();
    let command = ScopedSubmit {
        attachments: Vec::new(),
        api: API,
        id: "new-owned-command".into(),
        session: store.session.clone(),
        prompt: "inspect".into(),
        mode: deck2_shared::Mode::ReadOnly,
        fresh: true,
        queue: true,
    };
    store.admit(&command).unwrap();
    active.insert(command.id, watch::channel(false).0);
    true
}
// S7A-Q01: deterministic scheduler probe at the settled-check/release boundary.
// Oracle: concurrent admitted work must retain the kernel reservation until
// both durable work and process ownership settle. No sleeps or fake locks.
#[tokio::test]
async fn auth_release_completion_interleaving() {
    release_interleaving(false).await;
}
#[tokio::test]
async fn auth_release_cancellation_interleaving() {
    release_interleaving(true).await;
}
async fn release_interleaving(cancellation: bool) {
    {
        let (_d, app) = scope_fixture();
        app.retain_auth_scope().unwrap();
        let mut receipt = {
            let mut s = app.store.lock().unwrap();
            let c = ScopedSubmit {
                attachments: Vec::new(),
                api: API,
                id: "old-command".into(),
                session: s.session.clone(),
                prompt: "inspect".into(),
                mode: deck2_shared::Mode::ReadOnly,
                fresh: true,
                queue: false,
            };
            s.admit(&c).unwrap()
        };
        receipt.phase = deck2_shared::Phase::Completed;
        app.store.lock().unwrap().save(&mut receipt).unwrap();
        let admitted = Arc::new(AtomicBool::new(false));
        let other = app.clone();
        let observed = admitted.clone();
        *app.release_probe.lock().unwrap() = Some(Box::new(move || {
            observed.store(admit_owned(&other), Ordering::SeqCst);
        }));
        if cancellation {
            cancel(State(app.clone()), Path(receipt.id)).await;
        } else {
            app.clear_active(&receipt.id);
        }
        if !admitted.load(Ordering::SeqCst) {
            assert!(admit_owned(&app));
        }
        // Separate file description represents another host's exclusive login.
        assert!(
            app.scope_lock(true).is_err(),
            "cleanup lost new admission reservation"
        );
        let mut r = app.receipt("new-owned-command").unwrap();
        r.phase = deck2_shared::Phase::Completed;
        app.store.lock().unwrap().save(&mut r).unwrap();
        app.clear_active("unrelated-cleanup");
        assert!(
            app.scope_lock(true).is_err(),
            "terminal receipt still has a process owner"
        );
        r.phase = deck2_shared::Phase::Uncertain;
        app.store.lock().unwrap().save(&mut r).unwrap();
        app.clear_active(&r.id);
        assert!(
            app.scope_lock(true).is_err(),
            "uncertain receipt retains scope without a process registration"
        );
        r.phase = deck2_shared::Phase::Completed;
        app.store.lock().unwrap().save(&mut r).unwrap();
        app.clear_active(&r.id);
        assert!(
            app.scope_lock(true).is_ok(),
            "settled work must release reservation"
        );
    }
}
// A concurrently forked reader can briefly inherit this CLOEXEC descriptor.
// Incidental copies must not retain a logically settled host reservation.
#[tokio::test]
async fn settled_auth_release_does_not_wait_for_incidental_descriptor() {
    let (_dir, app) = scope_fixture();
    app.retain_auth_scope().unwrap();
    let inherited = app
        .auth_scope
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .0
        .try_clone()
        .unwrap();
    app.release_settled_auth_scope();
    assert!(
        app.scope_lock(true).is_ok(),
        "settled scope must unlock despite incidental descriptor"
    );
    drop(inherited);
}
// Rejected queued input cannot release a terminal process's reservation.
#[tokio::test]
async fn auth_release_rejected_admission_retains_process_owner() {
    let (_d, app) = scope_fixture();
    app.retain_auth_scope().unwrap();
    app.active
        .lock()
        .unwrap()
        .insert("login:uncertain".into(), watch::channel(false).0);
    let command = ScopedSubmit {
        attachments: Vec::new(),
        api: API,
        id: "invalid-command".into(),
        session: "wrong-session".into(),
        prompt: "inspect".into(),
        mode: deck2_shared::Mode::ReadOnly,
        fresh: true,
        queue: true,
    };
    let response = submit(
        State(app.clone()),
        axum::extract::Query(Default::default()),
        Json(command),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert!(app.scope_lock(true).is_err());
    app.clear_active("unrelated");
    assert!(app.scope_lock(true).is_err());
    app.clear_active("login:uncertain");
    assert!(app.scope_lock(true).is_ok());
}
// S4-Q01: a durable terminal model state cannot bypass a live process owner.
// Exercise the authenticated default router; queued input and retries remain safe.
#[tokio::test]
async fn direct_submission_respects_live_process_owner() {
    let root=tempfile::tempdir().unwrap();
    let store = Store::open_memory(root.path().to_str().unwrap()).unwrap();
    let app = App::new(
        store,
        "127.0.0.1:1234".into(),
        "/missing".into(),
        None,
        "admin".into(),
        "recover".into(),
    );
    let (sender, _receiver) = watch::channel(false);
    app.active
        .lock()
        .unwrap()
        .insert("child:old-process".into(), sender);
    let command = |queue| {
        json!({"api":API,"id":"next-command-01","session":app.store.lock().unwrap().session,"prompt":"next","mode":"read_only","queue":queue,"fresh":true}).to_string()
    };
    let request = |body| {
        axum::http::Request::builder()
            .method("POST")
            .uri("/api/commands")
            .header("host", &app.host)
            .header("origin", format!("http://{}", app.host))
            .header("cookie", format!("{}={}", app.cookie_name, app.cookie))
            .header("content-type", "application/json")
            .body(Body::from(body))
            .unwrap()
    };
    let response = router(app.clone())
        .oneshot(request(command(false)))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert!(
        app.store
            .lock()
            .unwrap()
            .get("next-command-01")
            .unwrap()
            .is_none()
    );
    // Connected mode also needs positive proof of an independent owner;
    // the child: prefix alone cannot grant overlap eligibility.
    let mut connected:serde_json::Value=serde_json::from_str(&command(false)).unwrap();
    connected["id"]=json!("next-connected-01");connected["mode"]=json!("session_v1");
    let response=router(app.clone()).oneshot(request(connected.to_string())).await.unwrap();
    assert_eq!(response.status(),StatusCode::CONFLICT);
    assert!(app.store.lock().unwrap().get("next-connected-01").unwrap().is_none());
    for _ in 0..2 {
        let response = router(app.clone())
            .oneshot(request(command(true)))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }
    let s = app.store.lock().unwrap();
    assert_eq!(s.all().unwrap().len(), 1);
    assert_eq!(
        s.get("next-command-01").unwrap().unwrap().phase,
        deck2_shared::Phase::Queued
    );
}
// protects: authenticated busy canonical input admission, durable idempotence,
// cancellation and live/uncertain execution fences. No provider calls.
#[tokio::test]
async fn busy_canonical_submission_queues_without_opt_in() {
    use tower::ServiceExt;
    use axum::body::Body;
    let (_d, app, _bridge)=crate::session_mcp::tests::fixture().await;
    let body=json!({"api":API,"id":"busy-user-input","session":"coordination-session","prompt":"Next message","mode":"session_v1"});
    let request=|body:serde_json::Value| axum::http::Request::builder().method("POST").uri("/api/commands")
        .header("host",&app.host).header("origin",format!("http://{}",app.host))
        .header("cookie",format!("{}={}",app.cookie_name,app.cookie)).header("content-type","application/json")
        .body(Body::from(body.to_string())).unwrap();
    for _ in 0..2 {
        let response=router(app.clone()).oneshot(request(body.clone())).await.unwrap();
        assert_eq!(response.status(),StatusCode::OK,"busy input must be accepted once");
        let value:serde_json::Value=serde_json::from_slice(&axum::body::to_bytes(response.into_body(),1024*1024).await.unwrap()).unwrap();
        assert_eq!(value["phase"],"queued");
    }
    let mut conflict=body.clone();conflict["prompt"]=json!("Changed payload");
    assert_eq!(router(app.clone()).oneshot(request(conflict)).await.unwrap().status(),StatusCode::CONFLICT);
    let mut s=app.store.lock().unwrap();
    assert_eq!(s.all().unwrap().len(),2);
    assert!(s.claim_next().unwrap().is_none());
    let mut r=s.get("coordination-root").unwrap().unwrap();r.phase=deck2_shared::Phase::Uncertain;s.save(&mut r).unwrap();
    assert!(s.claim_next().unwrap().is_none());
    let cancelled=s.request_cancel("busy-user-input").unwrap();
    assert_eq!(cancelled.phase,deck2_shared::Phase::Cancelled);assert!(cancelled.dispatch_ms.is_none());
    assert_eq!(s.get("coordination-root").unwrap().unwrap().phase,deck2_shared::Phase::Uncertain);
}

// Protects: only the challenged selection can reconnect, without implicitly trusting the project.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn issue45_reconnection_api() {
    use std::os::unix::fs::MetadataExt;
    let (dir, app) = scope_fixture();
    let root = dir.path().to_str().unwrap();
    let session = {
        let store = app.store.lock().unwrap();
        let legacy = format!("1:{}", dir.path().metadata().unwrap().ino());
        for table in ["projects", "sessions"] {
            let field = if table == "projects" {
                "$.identity"
            } else {
                "$.project.identity"
            };
            store
                .conn
                .execute(
                    &format!("UPDATE {table} SET body=json_set(body, '{field}', ?1)"),
                    [&legacy],
                )
                .unwrap();
        }
        store.session.clone()
    };
    let request = json!({"api":API,"root":root});
    let response = sidebar_call(&app, "/api/projects", request.clone(), true, true).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let problem: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(problem["code"], "project_reconnection_required");
    assert_eq!(problem["reconnection"]["conversationCount"], 1);
    assert_eq!(problem["reconnection"]["root"], root);
    let mut retry = request;
    retry["reconnection"] =
        json!({"choice":"reconnect","challenge":problem["reconnection"]["challenge"]});
    retry["trusted"] = json!(true);
    let stale = sidebar_call(&app, "/api/projects", retry.clone(), true, true).await;
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    let body = axum::body::to_bytes(stale.into_body(), 4096).await.unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap()["code"],
        "project_reconnection_stale"
    );
    assert!(
        app.store
            .lock()
            .unwrap()
            .execution_project(&session)
            .is_err()
    );
    retry["trusted"] = json!(false);
    assert_eq!(
        sidebar_call(&app, "/api/projects", retry, true, true)
            .await
            .status(),
        StatusCode::OK
    );
    let store = app.store.lock().unwrap();
    assert!(store.execution_project(&session).is_ok());
    assert!(!store.trusted_project(root).unwrap());
}
