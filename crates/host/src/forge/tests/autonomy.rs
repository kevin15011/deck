use super::*;

fn reopen(temp: &tempfile::TempDir, app: &App) {
    close_store(app);
    *app.store.lock().unwrap() = Store::open(&temp.path().join("deck/db"), &app.project).unwrap();
}

#[tokio::test]
async fn lost_rebind_survives_restart() {
    let (temp, app, state, mut body) = settings_fixture();
    configure(&app, body.clone()).await.unwrap();
    fs::remove_file(temp.path().join("deck/.db.forge")).unwrap();
    reopen(&temp, &app);
    let warning = configure(&app, Value::Null).await.unwrap();
    let action = json!({"action":"reauthorize","host":warning["host"]});
    assert!(configure(&app, action).await.is_err());
    assert!(state.join("rebind").exists());
    reopen(&temp, &app);
    let off = configure(&app, Value::Null).await.unwrap();
    assert_eq!(off["revision"], 3);
    assert_eq!(off["enabled"], false);
    body["expectedRevision"] = off["revision"].clone();
    assert_eq!(configure(&app, body).await.unwrap()["enabled"], true);
}

fn receipts(app: &App) -> Vec<deck2_shared::Receipt> {
    app.store.lock().unwrap().all().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_wake_per_offer_even_after_restart_or_a_partial_decision() {
    let (temp, app, state, body) = settings_fixture();
    configure(&app, body).await.unwrap();
    let mut rx = workers(&app);
    let project = projects::id(&app.project);
    let pending = state.join("pending");
    fs::write(&pending, "").unwrap();
    let writes = || app.store.lock().unwrap().conn.total_changes();
    let before = writes();
    scheduler::tick(&app, &project, true).await.unwrap();
    assert_eq!(writes(), before, "idle scan dirtied the workspace");
    assert!(receipts(&app).is_empty());
    let (_, host, revision) =
        coordinator::enabled(&app.store.lock().unwrap(), &app.project).unwrap();
    let race = || {
        let app = app.clone();
        let host = host.clone();
        tokio::spawn(async move {
            coordinator::wake(
                &app,
                &[
                    json!({"workId":"wa","decisionId":"a"}),
                    json!({"workId":"wb","decisionId":"b"}),
                ],
                &host,
                revision,
            )
            .await
            .unwrap()
        })
    };
    let (a, b) = (race(), race());
    a.await.unwrap();
    b.await.unwrap();
    assert_eq!(receipts(&app).len(), 1);
    let first = receipts(&app).pop().unwrap();
    fs::write(&pending, "a b c").unwrap();
    scheduler::tick(&app, &project, false).await.unwrap();
    assert_eq!(receipts(&app).len(), 1);
    finish(&app, &mut rx, &first.id).await;
    reopen(&temp, &app);
    for offers in ["b a", "b"] {
        fs::write(&pending, offers).unwrap();
        scheduler::tick(&app, &project, false).await.unwrap();
        assert_eq!(receipts(&app).len(), 1);
        assert!(
            app.forge.timer.status.lock().unwrap()[&project]
                .attention
                .is_none()
        );
    }
    app.store
        .lock()
        .unwrap()
        .conn
        .execute(
            "INSERT INTO session_decisions VALUES(?1,'d','{\"state\":\"pending\"}')",
            [&first.session],
        )
        .unwrap();
    fs::write(&pending, "c").unwrap();
    scheduler::tick(&app, &project, false).await.unwrap();
    assert_eq!(receipts(&app).len(), 1);
    app.store
        .lock()
        .unwrap()
        .conn
        .execute(
            "DELETE FROM session_decisions WHERE session=?1",
            [&first.session],
        )
        .unwrap();
    scheduler::tick(&app, &project, false).await.unwrap();
    let second = receipts(&app)
        .into_iter()
        .find(|r| r.id != first.id)
        .unwrap();
    assert_eq!(second.session, first.session);
    let (command, done) = rx.recv().await.unwrap();
    assert_eq!(command, second.id);
    drop(done);
    timeout(Duration::from_secs(5), async {
        while app.active.lock().unwrap().contains_key(&command) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    reopen(&temp, &app);
    scheduler::tick(&app, &project, false).await.unwrap();
    assert_eq!(receipts(&app).len(), 2);
}

#[tokio::test]
async fn disable_during_run_revokes_locally_and_restart_finishes_disable() {
    let (temp, app, state, body) = settings_fixture();
    configure(&app, body).await.unwrap();
    let project = projects::id(&app.project);
    fs::write(state.join("pending"), "a").unwrap();
    fs::write(state.join("hang"), "").unwrap();
    let running = app.clone();
    let id = project.clone();
    let tick = tokio::spawn(async move { scheduler::tick(&running, &id, true).await });
    timeout(Duration::from_secs(5), async {
        while !state.join("runs").exists() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let page = tools::invoke(&app, "deck_forge_list", &json!({}), || true)
        .await
        .unwrap();
    assert_eq!(page["items"][0]["decisionId"], "a");
    wait_decision(&app).await;
    let off = configure(&app, json!({"action":"disable","expectedRevision":2}))
        .await
        .unwrap();
    assert_eq!(off["enabled"], false);
    assert!(!tools::enabled(&app));
    assert!(tick.await.unwrap().is_err());
    assert!(receipts(&app).is_empty());
    reopen(&temp, &app);
    assert!(!tools::enabled(&app));
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let timer = tokio::spawn(app.clone().forge_loop(stopped));
    timeout(Duration::from_secs(5), async {
        while !scheduler::roster(&app).unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    stop.send(()).unwrap();
    timer.await.unwrap();
    let config: Value = serde_json::from_slice(&fs::read(state.join("config")).unwrap()).unwrap();
    assert_eq!(config["enabled"], false);
    assert_eq!(config["revision"], 3);
    assert_eq!(
        fs::read_to_string(state.join("runs")).unwrap(),
        "scheduled\n"
    );
}

async fn wait_decision(app: &App) {
    tools::invoke(
        app,
        "deck_forge_resolve",
        &json!({"workId":"wa","decisionId":"a","action":"wait","reason":"temporarily blocked"}),
        || true,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn host_starts_enabled_project_and_stops_blocked_child() {
    let (_temp, app, state, body) = settings_fixture();
    configure(&app, body).await.unwrap();
    fs::write(state.join("pending"), "a").unwrap();
    let mut rx = workers(&app);
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let timer = tokio::spawn(app.clone().forge_loop(stopped));
    let (command, done) = timeout(Duration::from_secs(10), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        app.receipt(&command)
            .unwrap()
            .prompt
            .contains("Check the queue")
    );
    fs::write(state.join("hang"), "").unwrap();
    wait_decision(&app).await;
    done.send(()).unwrap();
    timeout(Duration::from_secs(5), async {
        while fs::read_to_string(state.join("runs"))
            .unwrap()
            .lines()
            .count()
            < 3
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    stop.send(()).unwrap();
    timer.await.unwrap();
    assert_eq!(
        fs::read_to_string(state.join("runs")).unwrap(),
        "scheduled\nreconcile\nreconcile\n"
    );
}

#[tokio::test]
async fn admission_rollback_and_due_wait_use_current_profile() {
    let (_temp, app, state, mut body) = settings_fixture();
    configure(&app, body.clone()).await.unwrap();
    let project = projects::id(&app.project);
    let mut rx = workers(&app);
    fs::write(state.join("pending"), "a").unwrap();
    app.store.lock().unwrap().conn.execute_batch("CREATE TEMP TRIGGER reject_wake BEFORE INSERT ON meta WHEN NEW.key LIKE 'forge-offer:%' BEGIN SELECT RAISE(ABORT,'test'); END;").unwrap();
    assert!(matches!(
        scheduler::tick(&app, &project, false).await,
        Err(Error::Storage)
    ));
    assert!(receipts(&app).is_empty() && rx.try_recv().is_err());
    app.store
        .lock()
        .unwrap()
        .conn
        .execute_batch("DROP TRIGGER reject_wake")
        .unwrap();
    scheduler::tick(&app, &project, false).await.unwrap();
    let first = receipts(&app).pop().unwrap();
    wait_decision(&app).await;
    finish(&app, &mut rx, &first.id).await;
    scheduler::tick(&app, &project, false).await.unwrap();
    assert_eq!(receipts(&app).len(), 1);
    body["expectedRevision"] = json!(2);
    body["approvals"] = json!("relay");
    configure(&app, body).await.unwrap();
    fs::write(state.join("pending"), "due").unwrap();
    scheduler::tick(&app, &project, false).await.unwrap();
    let second = receipts(&app)
        .into_iter()
        .find(|r| r.id != first.id)
        .unwrap();
    finish(&app, &mut rx, &second.id).await;
    let store = app.store.lock().unwrap();
    assert_ne!(first.session, second.session);
    for (session, approvals) in [(first.session, "yolo"), (second.session, "relay")] {
        assert_eq!(
            store
                .session_by_id(&session)
                .unwrap()
                .contract
                .unwrap()
                .approvals,
            approvals
        );
    }
}

#[tokio::test]
async fn missing_selected_runner_leaves_offer_unclaimed() {
    let (_temp, app, state, body) = settings_fixture();
    let _rx = workers(&app);
    {
        let store = app.store.lock().unwrap();
        let mut config = store.configuration().unwrap();
        config.revision = store.next_configuration_revision().unwrap();
        config.runner.as_mut().unwrap().path = state.join("missing-codex").display().to_string();
        store.save_configuration(&config).unwrap();
    }
    configure(&app, body).await.unwrap();
    let project = projects::id(&app.project);
    fs::write(state.join("pending"), "a").unwrap();
    scheduler::tick(&app, &project, false).await.unwrap();
    assert!(receipts(&app).is_empty());
    let status = app.forge.timer.status.lock().unwrap();
    assert_eq!(status[&project].pending, 1);
    assert!(status[&project].attention.is_some());
}

async fn offer(app: &App, ids: &str) -> Option<String> {
    let (_, host, revision) =
        coordinator::enabled(&app.store.lock().unwrap(), &app.project).unwrap();
    let items = ids
        .split_whitespace()
        .map(|id| json!({"decisionId":id,"workId":format!("w{id}")}))
        .collect::<Vec<_>>();
    coordinator::wake(app, &items, &host, revision)
        .await
        .unwrap()
}

#[tokio::test]
async fn retry_budget_and_cleanup() {
    let (temp, app, _, body) = settings_fixture();
    configure(&app, body).await.unwrap();
    let mut rx = workers(&app);
    for (n, delay) in [(1, 300_000), (2, 1_800_000), (3, 1_800_000)] {
        offer(&app, "a").await;
        assert_eq!(receipts(&app).len(), n);
        let mut turn = receipts(&app)
            .into_iter()
            .find(|r| r.phase.active())
            .unwrap();
        finish(&app, &mut rx, &turn.id).await;
        turn = app.receipt(&turn.id).unwrap();
        turn.accepted_ms = crate::now() - delay + 60_000;
        app.store.lock().unwrap().save(&mut turn).unwrap();
        offer(&app, "a").await;
        assert_eq!(receipts(&app).len(), n);
        turn.accepted_ms = crate::now() - delay;
        app.store.lock().unwrap().save(&mut turn).unwrap();
        reopen(&temp, &app);
    }
    assert!(offer(&app, "a").await.is_some());
    assert_eq!(receipts(&app).len(), 3);
    offer(&app, "").await;
    assert_eq!(
        app.store
            .lock()
            .unwrap()
            .conn
            .query_row(
                "SELECT count(*) FROM meta WHERE key GLOB 'forge-offer:*'",
                [],
                |r| r.get::<_, usize>(0)
            )
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn steering_after_settlement_does_not_block_the_coordinator() {
    let (_temp, app, _, body) = settings_fixture();
    configure(&app, body).await.unwrap();
    let mut rx = workers(&app);
    offer(&app, "a").await;
    let id = receipts(&app).pop().unwrap().id;
    finish(&app, &mut rx, &id).await;
    let mut r = app.receipt(&id).unwrap();
    r.steering.push(serde_json::from_value(json!({"id":"steer001","text":"new","session":r.session,"threadId":"t","expectedTurnId":"a","state":"accepted","admittedMs":1})).unwrap());
    app.store.lock().unwrap().save(&mut r).unwrap();
    offer(&app, "b").await;
    assert_eq!(receipts(&app).len(), 2);
    let next = receipts(&app).into_iter().find(|v| v.id != id).unwrap();
    assert_eq!(r.session, next.session);
    finish(&app, &mut rx, &next.id).await;
}

#[tokio::test]
async fn panicking_project_returns_to_backoff() {
    let (_temp, app, _, body) = settings_fixture();
    configure(&app, body).await.unwrap();
    app.forge
        .timer
        .panic_next
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let timer = tokio::spawn(app.clone().forge_loop(stopped));
    timeout(Duration::from_secs(2), async {
        while !app
            .forge
            .timer
            .status
            .lock()
            .unwrap()
            .values()
            .any(|s| s.error.is_some())
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    stop.send(()).unwrap();
    timer.await.unwrap();
}
#[tokio::test]
async fn host_stop_retries_but_explicit_cancel_survives_restart() {
    for mode in ["forced", "shutdown", "user"] {
        let (temp, app, _, body) = settings_fixture();
        configure(&app, body).await.unwrap();
        let mut rx = workers(&app);
        assert_eq!(offer(&app, "a").await, None);
        let (first, _hold) = rx.recv().await.unwrap();
        {
            let mut store = app.store.lock().unwrap();
            if mode == "user" {
                store.request_cancel(&first).unwrap();
            }
            if mode == "shutdown" {
                store.request_receipt_cancel(&first).unwrap();
            } else {
                assert_eq!(store.interrupt_for_restart().unwrap(), [first.clone()]);
            }
        }
        app.active.lock().unwrap().clear();
        app.change(&first, |r| {
            r.phase = deck2_shared::Phase::Cancelled;
            r.cancel_requested = true;
            r.accepted_ms = 1;
        })
        .unwrap();
        reopen(&temp, &app);
        offer(&app, "a").await;
        assert_eq!(
            receipts(&app).len(),
            if mode == "user" { 1 } else { 2 },
            "{mode}"
        );
    }
}

#[tokio::test]
async fn disable_revokes_while_settings_are_locked() {
    let (_temp, app, _, body) = settings_fixture();
    configure(&app, body).await.unwrap();
    let guard = app.forge.settings.lock().await;
    let off = |revision| {
        configure(
            &app,
            json!({"action":"disable","expectedRevision":revision}),
        )
    };
    assert!(matches!(off(1).await, Err(Error::Stale)));
    assert!(tools::enabled(&app));
    assert_eq!(off(2).await.unwrap()["revision"], 3);
    assert!(!tools::enabled(&app));
    drop(guard);
    let snapshot = configure(&app, Value::Null).await.unwrap();
    assert_eq!(snapshot["revision"], 3);
    assert_eq!(snapshot["enabled"], false);
}

#[tokio::test]
async fn stopped_worker_releases_slot_but_stays_interrupted() {
    let (temp, app, args, send, mut rx) = bound().await;
    let scope = scope(&app, &args);
    let turn = scope.dispatch(&app, "session.send", &send).await.unwrap();
    let (command, _hold) = rx.recv().await.unwrap();
    app.change(&command, |r| r.native_pid = Some(i32::MAX as u32))
        .unwrap();
    app.active.lock().unwrap().clear();
    reopen(&temp, &app);
    let state = temp.path().join("forge");
    fs::write(state.join("mode"), "settings").unwrap();
    fs::write(state.join("pending"), "").unwrap();
    scheduler::tick(&app, scope.project, false).await.unwrap();
    let view = scope
        .dispatch(
            &app,
            "session.get",
            &json!({
                "sessionId":send["sessionId"],"commandId":turn["commandId"]
            }),
        )
        .await
        .unwrap();
    assert_eq!(view["activeAttempt"]["stopped"], true);
    assert_eq!(view["command"]["phase"], "interrupted");
    assert_eq!(view["command"]["outcome"], "unknown");
    assert_eq!(receipts(&app).len(), 1);
}

#[tokio::test]
async fn recovered_interruption_and_explicit_cancellation_do_not_block_new_work() {
    let (temp, app, state, body) = settings_fixture();
    configure(&app, body).await.unwrap();
    let mut rx = workers(&app);
    offer(&app, "a").await;
    let (first, _hold) = rx.recv().await.unwrap();
    let old = app.receipt(&first).unwrap();
    app.change(&first, |r| {
        r.thread = Some("thread".into());
        r.turn = Some("turn".into());
        let mut decision = crate::codex_protocol::native_decision(
            r,
            &r.generation,
            "thread",
            "turn",
            &json!({"method":"item/commandExecution/requestApproval","id":1,
                "params":{"threadId":"thread","turnId":"turn","itemId":"item","command":"pwd"}}),
        )
        .unwrap();
        decision.state = deck2_shared::DecisionState::Delivered;
        r.decisions.push(decision);
        r.native_pid = Some(std::process::id());
        r.phase = deck2_shared::Phase::Running;
        r.dispatch_ms = Some(1);
        r.accepted_ms = 1;
    })
    .unwrap();
    app.active.lock().unwrap().clear();
    reopen(&temp, &app);
    let id = projects::id(&app.project);
    fs::write(state.join("pending"), "a b").unwrap();
    scheduler::tick(&app, &id, false).await.unwrap();
    assert_eq!(receipts(&app).len(), 1);
    assert!(
        app.forge.timer.status.lock().unwrap()[&id]
            .attention
            .is_some()
    );
    app.change(&first, |r| r.native_pid = None).unwrap();
    scheduler::tick(&app, &id, false).await.unwrap();
    assert_eq!(
        app.receipt(&first).unwrap().phase,
        deck2_shared::Phase::Uncertain
    );
    assert_eq!(receipts(&app).len(), 1);
    app.change(&first, |r| r.native_pid = Some(i32::MAX as u32))
        .unwrap();
    scheduler::tick(&app, &id, false).await.unwrap();
    assert_eq!(receipts(&app).len(), 2);
    let second = receipts(&app)
        .into_iter()
        .find(|r| r.phase.active())
        .unwrap();
    assert_ne!(old.session, second.session);
    for decision in ["a", "b"] {
        assert!(
            second
                .prompt
                .contains(&format!(r#""decisionId":"{decision}""#))
        );
    }
    finish(&app, &mut rx, &second.id).await;
    app.change(&second.id, |r| {
        r.cancel_requested = true;
        r.phase = deck2_shared::Phase::Cancelled;
        r.accepted_ms = 1;
    })
    .unwrap();
    assert!(offer(&app, "b").await.is_some());
    assert_eq!(receipts(&app).len(), 2);
    offer(&app, "b c").await;
    let third = receipts(&app)
        .into_iter()
        .find(|r| r.phase.active())
        .unwrap();
    assert_ne!(third.session, second.session);
    assert!(!third.prompt.contains("\"decisionId\":\"b\""));
    finish(&app, &mut rx, &third.id).await;
}

#[tokio::test]
async fn settings_wait_for_short_contention() {
    let (_temp, app, _, _) = settings_fixture();
    let guard = app.forge.settings.lock().await;
    let read = configure(&app, Value::Null);
    tokio::pin!(read);
    tokio::select! {
        biased;
        result=&mut read=>panic!("read returned while another settings action held the lock: {result:?}"),
        _=tokio::task::yield_now()=>drop(guard)
    }
    assert_eq!(read.await.unwrap()["enabled"], false);
}

#[tokio::test]
async fn stopped_worker_releases_slot_and_reports_interrupted() {
    let (temp, app, args, send, mut rx) = bound().await;
    let scope = scope(&app, &args);
    let turn = scope.dispatch(&app, "session.send", &send).await.unwrap();
    let (first, _hold) = rx.recv().await.unwrap();
    app.change(&first, |r| {
        r.native_pid = Some(i32::MAX as u32);
        r.phase = deck2_shared::Phase::Running;
        r.dispatch_ms = Some(1);
    })
    .unwrap();
    app.active.lock().unwrap().clear();
    reopen(&temp, &app);
    // Even a failed remote scan must reconcile local process evidence.
    let _ = scheduler::tick(&app, scope.project, false).await;
    let get = json!({"sessionId":send["sessionId"],"commandId":turn["commandId"]});
    let view = scope.dispatch(&app, "session.get", &get).await.unwrap();
    assert_eq!(view["command"]["phase"], "interrupted");
    assert_eq!(view["activeAttempt"]["stopped"], true);
    assert_eq!(view["canSubmit"], false);
}

fn lead_limit(app: &App, lead: usize) {
    app.store.lock().unwrap().set_host_team_defaults(&crate::host_team_defaults::HostTeamDefaults {
        execution_budget: Some(crate::session_scheduler::ExecutionBudget {
            lead,
            ..Default::default()
        }),
        ..Default::default()
    }).unwrap();
}

#[tokio::test]
async fn forge_respects_interactive_reservation() {
    let (_temp, app, _, body) = settings_fixture();
    configure(&app, body).await.unwrap();
    let mut rx = workers(&app);
    lead_limit(&app, 1);
    assert_eq!(configure(&app, Value::Null).await.unwrap()["leadLimit"], 1);
    let wait = offer(&app, "a").await;
    assert!(receipts(&app).is_empty(), "coordinator used the interactive slot");
    assert!(wait.unwrap().contains("interactive-only"));
    lead_limit(&app, 2);
    offer(&app, "a").await;
    let (first, _hold) = rx.recv().await.unwrap();
    let mut store = app.store.lock().unwrap();
    let mut r = store.get(&first).unwrap().unwrap();
    let roots = [r.clone()];
    let slots = crate::session_scheduler::LeadSlots::new(2, &roots).unwrap();
    assert!(!slots.automatic);
    let owner = store.session_by_id(&r.session).unwrap();
    assert!(store.reservation_wait(&slots).contains(&owner.title));
    // A graceful stop can retain a definitely undispatched turn.
    r.dispatch_ms = None;
    r.phase = deck2_shared::Phase::Queued;
    r.detail = "Host stopped before dispatch. Original input retained in the queue.".into();
    store.save(&mut r).unwrap();
    drop(store);
    lead_limit(&app, 1);
    let mut store = app.store.lock().unwrap();
    assert!(store.claim_next().unwrap().is_none());
    let input = user(&json!({"sessionId": r.session}));
    store.admit(&input).unwrap();
    assert_eq!(store.claim_next().unwrap().unwrap().id, input.id);
    assert_eq!(store.get(&first).unwrap().unwrap().phase, deck2_shared::Phase::Queued);
}

#[tokio::test]
async fn forge_send_honors_reservation_and_restart_fence() {
    let (_temp, app, args, send, _rx) = bound().await;
    let s = scope(&app, &args);
    lead_limit(&app, 1);
    assert_eq!(s.dispatch(&app, "session.send", &send).await, Err("BUSY"));
    lead_limit(&app, 2);
    let key = format!("session-restart:{}", send["sessionId"].as_str().unwrap());
    app.active.lock().unwrap().insert(key.clone(), tokio::sync::watch::channel(false).0);
    assert_eq!(s.dispatch(&app, "session.send", &send).await, Err("BUSY"));
    app.active.lock().unwrap().remove(&key);
    s.dispatch(&app, "session.send", &send).await.unwrap();
}

#[tokio::test]
async fn assignment_counts_survive_reconciliation_until_the_next_scan() {
    let (_temp, app, state, body) = settings_fixture();
    configure(&app, body).await.unwrap();
    let project = projects::id(&app.project);
    fs::write(state.join("pending"), "").unwrap();
    let scan = state.join("scan");
    fs::write(&scan, r#"{"viewerLogin":"alex","examined":1,"approved":1,"blocked":1,"actions":[{"issueId":"I_1","number":1,"reason":"not_assigned"}]}"#).unwrap();
    scheduler::tick(&app, &project, true).await.unwrap();
    scheduler::tick(&app, &project, false).await.unwrap();
    let settings = configure(&app, Value::Null).await.unwrap();
    assert_eq!(
        settings["scan"],
        json!({"viewerLogin":"alex","partial":false,"approved":1,"assignedToViewer":0})
    );
    fs::write(&scan, r#"{"partial":true,"reason":"incomplete_evidence"}"#).unwrap();
    assert!(scheduler::tick(&app, &project, true).await.is_err());
    assert!(configure(&app, Value::Null).await.unwrap()["scan"].is_null());
}

#[tokio::test]
async fn activity_reads_the_ledger_and_previous_scan_without_waking_work() {
    let (temp, app, state, body) = settings_fixture();
    configure(&app, body).await.unwrap();
    let project = projects::id(&app.project);
    fs::write(state.join("pending"), "").unwrap();
    fs::write(state.join("scan"), r#"{"viewerLogin":"alex","approved":1,"assignedToViewer":1,"actions":[{"issueId":"I_7","number":7,"reason":"started_elsewhere"}]}"#).unwrap();
    scheduler::tick(&app, &project, true).await.unwrap();
    reopen(&temp, &app);
    app.forge.timer.status.lock().unwrap().clear();

    let app = &app;
    let read = |work: bool| async move {
        let mut query = HashMap::from([("view".to_owned(), "all".to_owned())]);
        if work {
            query.insert("workId".into(), "w1".into());
        }
        let response = status(ProjectState(app.clone()), Query(query)).await;
        let bytes = axum::body::to_bytes(response.into_body(), 8192)
            .await
            .unwrap();
        let data: Value = serde_json::from_slice(&bytes).unwrap();
        data["page"].clone()
    };
    fs::write(state.join("mode"), "tools").unwrap();
    let sample = |id: &str| {
        include_str!("../../../tests/protocol-v2.jsonl")
            .lines()
            .map(|s| serde_json::from_str::<Value>(s).unwrap())
            .find(|v| v["id"] == id && v["ok"] == true)
            .unwrap()["result"]
            .clone()
    };
    let mut ledger = sample("d900");
    ledger["items"][0]["state"] = json!("monitoring");
    ledger["items"][0]["prUrl"] = sample("d952")["pr"]["url"].clone();
    fs::write(state.join("reply"), ledger.to_string()).unwrap();
    let page = read(false).await;
    assert_eq!(page["items"][0]["state"], "monitoring");
    assert_eq!(page["scan"]["actions"][0]["reason"], "started_elsewhere");
    assert_eq!(page["previous"], true);
    fs::write(state.join("reply"), sample("d952").to_string()).unwrap();
    let detail = read(true).await;
    assert_eq!(detail["pr"]["pendingChecks"], 1);
    assert!(detail.get("worktree").is_none());
    let calls = fs::read_to_string(state.join("calls")).unwrap();
    assert!(calls.contains(r#""view": "all""#));
    assert_eq!(calls.lines().count(), 2);
}
