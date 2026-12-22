use super::{evidence::concurrency, execution::run, ledger::terminal_seq, *};
use crate::{Store, server::App, tasks::digest};
use deck2_shared::{Mode, Phase};
use serde_json::{Value, json};
use std::time::Duration;
fn prepared() -> Store {
    prepare(Store::open_memory("/fixture").unwrap())
}
fn prepare(mut s: Store) -> Store {
    s.register_codex("a".repeat(64)).unwrap();
    let c=serde_json::from_value(json!({"api":deck2_shared::API,"id":"normal-owner-test","title":"Session","members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"},"investigate":{"runnerId":"codex","modelId":"gpt-6.1-sol"}}})).unwrap();
    s.create_session(&c).unwrap();
    s
}
#[test]
fn integrated_outcome_yields_to_next_user_input() {
    check_outcome_queue("integrated", false, false, true);
}

#[test]
fn integrated_outcome_yields_to_next_user_input_after_reopen() {
    check_outcome_queue("integrated", false, true, true);
}

#[test]
fn outcome_queue_preserves_blocked_or_unresolved_work() {
    check_outcome_queue("blocked", false, true, false);
    check_outcome_queue("integrated", true, true, false);
}

fn check_outcome_queue(state: &str, with_finding: bool, reopen: bool, skip: bool) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let mut s = prepare(Store::open(&path, "/fixture").unwrap());
    let session = "normal-owner-test";
    let lead = "lead-before-outcome";
    root(&mut s, lead, session);
    let mut delegation = json!({"agent":"investigate","task":"Inspect the project"});
    if with_finding {
        delegation["findings"] =
            json!({"items":[{"id":"F1","state":"blocker","text":"Follow-up required"}]});
    }
    let admitted = tool(&mut s, lead, "deck_delegate", &delegation, "delegate").unwrap();
    let id = admitted["taskId"].as_str().unwrap();
    let mut task = s.task(id).unwrap();
    let attempt = &mut task.attempts[0];
    attempt.phase = Phase::Completed;
    attempt.settled_ms = Some(crate::now());
    attempt.report = Some(deck2_shared::TaskReport {
        attempt: attempt.id.clone(),
        digest: digest(b"Evidence"),
        text: "Evidence".into(),
    });
    let attempt = attempt.id.clone();
    s.save_normal_task(&task).unwrap();
    s.enqueue_task_outcome(id, &attempt).unwrap();
    let outcome = s
        .pending_receipts()
        .unwrap()
        .into_iter()
        .find(|r| r.continuation.is_some())
        .unwrap();
    let user = serde_json::from_value(json!({
        "api":deck2_shared::API,"id":"next-real-user-input","session":session,
        "prompt":"Next user message","mode":"session_v1","queue":true
    }))
    .unwrap();
    s.admit(&user).unwrap();
    let seq = terminal_seq(&s, id, &attempt).unwrap();
    tool(
        &mut s,
        lead,
        "deck_task_result",
        &json!({"taskId":id,"attempt":1}),
        "read",
    )
    .unwrap();
    tool(&mut s, lead, "deck_task_integrate",
            &json!({"taskId":id,"attempt":1,"state":"integrated","note":"Checked report","evidenceSeqs":[seq]}),
            "integrate").unwrap();
    if state == "blocked" {
        tool(&mut s, lead, "deck_task_integrate",
                &json!({"taskId":id,"attempt":1,"state":"blocked","note":"Needs follow-up","evidenceSeqs":[seq]}),
                "block").unwrap();
    }
    assert!(
        s.claim_next().unwrap().is_none(),
        "Lead still owns the session"
    );
    assert_eq!(s.get(&outcome.id).unwrap().unwrap().phase, Phase::Queued);
    let mut receipt = s.get(lead).unwrap().unwrap();
    receipt.phase = Phase::Completed;
    receipt.dispatch_ms = Some(receipt.accepted_ms);
    s.save(&mut receipt).unwrap();
    if reopen {
        drop(s);
        s = Store::open(&path, "/fixture").unwrap();
    }
    let next = s.claim_next().unwrap().unwrap();
    assert_eq!(next.id, user.id);
    if !skip {
        assert_eq!(s.get(&outcome.id).unwrap().unwrap().phase, Phase::Queued);
        let mut settled = next;
        settled.phase = Phase::Completed;
        settled.dispatch_ms = Some(settled.accepted_ms);
        s.save(&mut settled).unwrap();
        assert_eq!(s.claim_next().unwrap().unwrap().id, outcome.id);
        return;
    }
    let skipped = s.get(&outcome.id).unwrap().unwrap();
    assert_eq!(skipped.phase, Phase::Completed);
    assert!(skipped.dispatch_ms.is_none());
    assert!(
        !s.pending_receipts()
            .unwrap()
            .iter()
            .any(|r| r.id == outcome.id)
    );
    s.enqueue_task_outcome(id, &attempt).unwrap();
    assert_eq!(
        s.get(&outcome.id).unwrap().unwrap().revision,
        skipped.revision
    );
}
fn root(s: &mut Store, id: &str, session: &str) {
    let c=serde_json::from_value(json!({"api":deck2_shared::API,"id":id,"session":session,"prompt":"Coordinate the task","mode":"session_v1"})).unwrap();
    let mut r = s.admit(&c).unwrap();
    r.phase = Phase::Running;
    r.generation = "generation".into();
    r.thread = Some("thread".into());
    r.turn = Some("turn".into());
    s.save(&mut r).unwrap();
}
#[test]
fn claude_failed_cleanup_retains_partial_report_after_settlement() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let mut store = prepare(Store::open(&path, "/fixture").unwrap());
    root(&mut store, "report-root", "normal-owner-test");
    let admitted = tool(
        &mut store,
        "report-root",
        "deck_delegate",
        &json!({"agent":"investigate","task":"Collect evidence"}),
        "report-delegate",
    )
    .unwrap();
    let id = admitted["taskId"].as_str().unwrap().to_owned();
    let mut task = store.task(&id).unwrap();
    task.attempts[0].phase = Phase::Running;
    let attempt = task.attempts[0].id.clone();
    store.save_normal_task(&task).unwrap();
    let app = App::new(
        store,
        "127.0.0.1:32123".into(),
        "/missing".into(),
        None,
        "admin".into(),
        "recover".into(),
    );
    crate::claude::member::retain_report(&app, &id, &attempt, "observed evidence").unwrap();
    {
        let mut store = app.store.lock().unwrap();
        let saved = store.task(&id).unwrap();
        assert_eq!(
            saved.attempts[0].report.as_ref().unwrap().text,
            "observed evidence"
        );
        assert_eq!(
            tool(
                &mut store,
                "report-root",
                "deck_task_result",
                &json!({"taskId":id,"attempt":1}),
                "active-read"
            )
            .unwrap_err(),
            "Task has no terminal settled result"
        );
        let mut uncertain = saved;
        uncertain.attempts[0].phase = Phase::Uncertain;
        store.save_normal_task(&uncertain).unwrap();
        assert_eq!(
            tool(
                &mut store,
                "report-root",
                "deck_task_result",
                &json!({"taskId":id,"attempt":1}),
                "uncertain-read"
            )
            .unwrap_err(),
            "Task has no terminal settled result"
        );
    }
    crate::claude::member::settle(
        &app,
        &id,
        &attempt,
        Err("bridge exited unsuccessfully".into()),
    )
    .unwrap();
    drop(app);
    let mut store = Store::open(&path, "/fixture").unwrap();
    let mut caller = store.get("report-root").unwrap().unwrap();
    caller.phase = Phase::Running;
    caller.cancel_requested = false;
    store.save(&mut caller).unwrap();
    let result = tool(
        &mut store,
        "report-root",
        "deck_task_result",
        &json!({"taskId":id,"attempt":1}),
        "settled-read",
    )
    .unwrap();
    assert_eq!(result["phase"], "failed");
    assert_eq!(result["result"]["text"], "observed evidence");
    assert_eq!(result["partial"], true);
    assert_eq!(result["finalReport"], false);
    assert_eq!(result["detail"], "bridge exited unsuccessfully");
}
fn parallel_fixture(keys: &[&str]) -> (tempfile::TempDir, App, Vec<(String, String)>) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().to_str().unwrap();
    let binary = dir.path().join("codex");
    std::fs::write(&binary, include_str!("../../tests/fake_session_native.py")).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    let hash = digest(&std::fs::read(&binary).unwrap());
    let mut s = Store::open_memory(project).unwrap();
    s.register_codex(hash.clone()).unwrap();
    s.create_session(&serde_json::from_value(json!({"api":deck2_shared::API,"id":"parallel-session","title":"Parallel","members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"},"apply-deep":{"runnerId":"codex","modelId":"gpt-6.1-sol"}}})).unwrap()).unwrap();
    root(&mut s, "parallel-root", "parallel-session");
    let mut owners = vec![];
    for key in keys {
        let admitted = tool(
            &mut s,
            "parallel-root",
            "deck_delegate",
            &json!({"agent":"apply-deep","task":format!("Waiting-policy hold {key}")}),
            key,
        )
        .unwrap();
        let id = admitted["taskId"].as_str().unwrap().to_string();
        let mut t = s.task(&id).unwrap();
        t.attempts[0].configuration.as_mut().unwrap().runner = Some(deck2_shared::RunnerBinding {
            path: binary.to_str().unwrap().into(),
            executable: hash.clone(),
            ownership: "external".into(),
            model: None,
            qualification: "fixture-qualified".into(),
            catalog: None,
        });
        owners.push((id, t.attempts[0].id.clone()));
        s.save_task(&t).unwrap();
    }
    let app = App::new(
        s,
        "127.0.0.1:32123".into(),
        binary,
        None,
        "admin".into(),
        "recover".into(),
    );
    *app.native_role_root.lock().unwrap() = dir.path().join("roles");
    (dir, app, owners)
}
// Oracle: read-only Quality may consume scoped instruction resources with
// native approvals disabled; native file/shell and foreign host effects stay denied.
#[tokio::test]
async fn readonly_quality_consumes_scoped_skill_without_native_approval() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("codex");
    let mut script = include_str!("../../tests/fake_session_native.py").to_string();
    let needle = "  if not member and text.startswith('CONTINUE_MIXED '):";
    let behavior = r#"  if member and 'READONLY_SKILL_CHECK' in text:
   assert permissions==':read-only' and policy=='never'
   policies=overrides['deck-session'].get('tools',{})
   assert all(policies.get(name,{}).get('approval_mode')=='approve' for name in ['deck_skill_load','deck_project_inspect','deck_git_inspect'])
   inspection=tool('deck_project_inspect',{'command':'cat','path':'fixture.txt'})
   assert inspection['lines']==[{'line':1,'text':'project text'}]
   output=tool('deck_skill_load',{'skill':'deck-verification'})['sha256']
   out({'method':'item/agentMessage/delta','params':{'threadId':thread,'turnId':turn,'delta':output}})
   out({'method':'turn/completed','params':{'threadId':thread,'turn':{'id':turn,'status':'completed'}}})
   continue
"#;
    assert!(script.contains(needle));
    script = script.replace(needle, &format!("{behavior}{needle}"));
    std::fs::write(&binary, script).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    let hash = digest(&std::fs::read(&binary).unwrap());
    let mut s = Store::open_memory(dir.path().to_str().unwrap()).unwrap();
    s.set_trust(dir.path().to_str().unwrap(), true).unwrap();
    std::fs::write(dir.path().join("fixture.txt"), "project text").unwrap();
    s.register_codex(hash.clone()).unwrap();
    s.create_session(&serde_json::from_value(json!({"api":deck2_shared::API,"id":"readonly-skill-session","title":"Quality","members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"},"quality":{"runnerId":"codex","modelId":"gpt-6.1-sol"}}})).unwrap()).unwrap();
    root(&mut s, "readonly-skill-root", "readonly-skill-session");
    let result = tool(
        &mut s,
        "readonly-skill-root",
        "deck_delegate",
        &json!({"agent":"quality","task":"READONLY_SKILL_CHECK","continuity":"fresh"}),
        "readonly-load",
    )
    .unwrap();
    let id = result["taskId"].as_str().unwrap().to_string();
    let mut t = s.task(&id).unwrap();
    t.attempts[0].configuration.as_mut().unwrap().runner = Some(deck2_shared::RunnerBinding {
        path: binary.to_str().unwrap().into(),
        executable: hash,
        ownership: "external".into(),
        model: None,
        qualification: "fixture-qualified".into(),
        catalog: None,
    });
    let attempt = t.attempts[0].id.clone();
    s.save_task(&t).unwrap();
    let app = App::new(
        s,
        "127.0.0.1:32123".into(),
        binary,
        None,
        "admin".into(),
        "recover".into(),
    );
    *app.native_role_root.lock().unwrap() = dir.path().join("roles");
    app.start_task(&id, &attempt).unwrap();
    member_settled(&app, &id).await;
    let t = app.store.lock().unwrap().task(&id).unwrap();
    let a = &t.attempts[0];
    assert_eq!(a.phase, Phase::Completed, "{}", a.detail);
    let expected =
        crate::session_skills::call("deck_skill_load", &json!({"skill":"deck-verification"}))
            .unwrap();
    assert!(
        a.report
            .as_ref()
            .unwrap()
            .text
            .contains(expected["sha256"].as_str().unwrap()),
        "read-only role did not receive the selected resource: {:?}",
        a.report
    );
    assert!(
        app.receipt("readonly-skill-root")
            .unwrap()
            .decisions
            .is_empty(),
        "scoped reads must not need a native approval relay"
    );
    crate::session_tasks::inspect_events(&app.store.lock().unwrap().conn).unwrap();
}
async fn barrier(dir: &std::path::Path, key: &str) {
    tokio::time::timeout(Duration::from_secs(8), async {
        while !dir.join(key).exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("transport barrier");
}
async fn member_settled(app: &App, task: &str) {
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let t = app.store.lock().unwrap().task(task).unwrap();
            let registered = app
                .active
                .lock()
                .unwrap()
                .contains_key(&format!("child:{}", t.attempts[0].id));
            if !t.attempts[0].phase.active() && !registered {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("member settlement");
}
// Protects actual concurrent production member execution: B must acknowledge
// its turn while A is held by the external transport barrier (design Slice A).
#[tokio::test]
async fn parallel_members_cross_dispatch_barrier_before_sibling_release() {
    let (dir, app, owners) = parallel_fixture(&["a", "b"]);
    for (task, attempt) in &owners {
        app.start_task(task, attempt).unwrap();
    }
    let overlap = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if dir.path().join("ready-a").exists() && dir.path().join("ready-b").exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    // Always release fixture processes, including on a RED assertion.
    for key in ["a", "b"] {
        std::fs::write(dir.path().join(format!("release-{key}")), "").unwrap();
    }
    assert!(
        overlap.is_ok(),
        "B could not reach dispatch while A owned its running barrier"
    );
    let (a, b) = {
        let s = app.store.lock().unwrap();
        (s.task(&owners[0].0).unwrap(), s.task(&owners[1].0).unwrap())
    };
    assert_ne!(a.attempts[0].native_pid, b.attempts[0].native_pid);
    for (own, other) in [(&a, &b), (&b, &a)] {
        let summary = concurrency(&own.attempts[0]);
        assert_eq!(summary["status"], "potentially_mixed");
        assert!(
            summary["overlaps"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["task"] == other.id && v["attempt"] == other.attempts[0].id)
        );
        let prompt = handoff(own, &own.attempts[0], true).unwrap();
        let payload: Value = serde_json::from_str(prompt.lines().nth(1).unwrap()).unwrap();
        assert_eq!(payload["concurrency"], summary);
    }
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if owners.iter().all(|(id, _)| {
                app.store.lock().unwrap().task(id).unwrap().attempts[0]
                    .settled_ms
                    .is_some()
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    for (id, _) in &owners {
        let t = app.store.lock().unwrap().task(id).unwrap();
        assert_eq!(t.attempts[0].phase, Phase::Completed);
        assert_eq!(
            t.attempts[0].report.as_ref().unwrap().text,
            "Connected reply"
        );
    }
}

// Oracle: cancellation revokes only the target during preparation and running;
// capacity releases after observed process cleanup, while B stays Running.
#[tokio::test]
async fn member_cancel_during_preparation_and_running_preserves_sibling() {
    for scenario in ["preparing", "running", "approval"] {
        let preparing = scenario == "preparing";
        let (dir, app, owners) = parallel_fixture(&["b"]);
        let (b, battempt) = &owners[0];
        app.start_task(b, battempt).unwrap();
        barrier(dir.path(), "ready-b").await;
        if preparing {
            std::fs::write(dir.path().join("member-hold-preparation"), "").unwrap();
        }
        let (task, attempt) = {
            let mut s = app.store.lock().unwrap();
            let r=tool(&mut s,"parallel-root","deck_delegate",&json!({"agent":"apply-deep","task":if scenario=="approval" {"Native command"} else {"Waiting-policy hold a"}}),"cancel-target").unwrap();
            let mut t = s.task(r["taskId"].as_str().unwrap()).unwrap();
            t.attempts[0].configuration.as_mut().unwrap().runner = s.task(b).unwrap().attempts[0]
                .configuration
                .as_ref()
                .unwrap()
                .runner
                .clone();
            let ids = (t.id.clone(), t.attempts[0].id.clone());
            s.save_task(&t).unwrap();
            ids
        };
        app.start_task(&task, &attempt).unwrap();
        if preparing {
            tokio::time::timeout(Duration::from_secs(8), async {
                loop {
                    let pid = app.store.lock().unwrap().task(&task).unwrap().attempts[0].native_pid;
                    if pid.is_some_and(|pid| {
                        dir.path().join(format!("member-preparing-{pid}")).exists()
                    }) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
        } else if scenario == "approval" {
            tokio::time::timeout(Duration::from_secs(8), async {
                while !app
                    .receipt("parallel-root")
                    .unwrap()
                    .decisions
                    .iter()
                    .any(|d| {
                        d.task.as_deref() == Some(task.as_str())
                            && d.state == deck2_shared::DecisionState::Pending
                    })
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
        } else {
            barrier(dir.path(), "ready-a").await;
        }
        if scenario == "running" {
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(601)).await;
            tokio::time::resume();
            tokio::time::sleep(Duration::from_millis(150)).await;
            assert_eq!(
                app.store.lock().unwrap().task(&task).unwrap().attempts[0].phase,
                Phase::Running
            );
        }
        let before = app.store.lock().unwrap().task(&task).unwrap();
        assert_eq!(before.attempts[0].dispatch_ms.is_none(), preparing);
        update(&app, &task, &attempt, crate::tasks::cancel_attempt).unwrap();
        member_settled(&app, &task).await;
        let t = app.store.lock().unwrap().task(&task).unwrap();
        assert_eq!(t.attempts[0].phase, Phase::Cancelled);
        assert_eq!(
            unsafe { libc::kill(t.attempts[0].native_pid.unwrap() as i32, 0) },
            -1,
            "target process must be reaped before settlement"
        );
        assert_eq!(
            app.store.lock().unwrap().task(b).unwrap().attempts[0].phase,
            Phase::Running
        );
        if scenario == "approval" {
            assert!(
                app.receipt("parallel-root")
                    .unwrap()
                    .decisions
                    .iter()
                    .filter(|d| d.task.as_deref() == Some(task.as_str()))
                    .all(|d| d.state == deck2_shared::DecisionState::Invalidated)
            );
        }
        std::fs::write(dir.path().join("release-b"), "").unwrap();
        member_settled(&app, b).await;
        assert_eq!(
            app.store.lock().unwrap().task(b).unwrap().attempts[0].phase,
            Phase::Completed
        );
    }
}

// A blank turn must fail without keeping the session reserved or publishing a report.
#[tokio::test]
async fn blank_member_completion_releases_capacity_without_a_success_report() {
    let (dir, app, owners) = parallel_fixture(&["blank-report"]);
    let (task, attempt) = &owners[0];
    std::fs::write(dir.path().join("release-blank-report"), "").unwrap();
    app.start_task(task, attempt).unwrap();
    member_settled(&app, task).await;
    let store = app.store.lock().unwrap();
    let task = store.task(task).unwrap();
    let attempt = &task.attempts[0];
    assert_eq!(attempt.phase, Phase::Failed, "{}", attempt.detail);
    assert!(attempt.report.is_none() && attempt.settled_ms.is_some());
    assert!(!store.member_blocks_root(&Mode::SessionV1, &task.session).unwrap());
}

#[tokio::test]
async fn dispatched_member_exit_releases_capacity_after_cleanup() {
    let (dir, app, owners) = parallel_fixture(&["a"]);
    let (task, attempt) = &owners[0];
    app.start_task(task, attempt).unwrap();
    barrier(dir.path(), "ready-a").await;
    let before = app.store.lock().unwrap().task(task).unwrap();
    assert!(before.attempts[0].dispatch_ms.is_some());
    let pid = before.attempts[0].native_pid.unwrap() as i32;
    assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
    member_settled(&app, task).await;
    let store = app.store.lock().unwrap();
    let after = store.task(task).unwrap();
    assert_eq!(after.attempts[0].phase, Phase::Failed);
    assert!(after.attempts[0].settled_ms.is_some());
    assert!(
        !store
            .member_blocks_root(&Mode::SessionV1, &after.session)
            .unwrap()
    );
}

// Fault injection at ownership publication: a successfully spawned process
// must be explicitly reaped before the failed admission releases its slot.
#[tokio::test]
async fn post_spawn_ownership_failure_is_settled_before_capacity_release() {
    let (_dir, app, owners) = parallel_fixture(&["a"]);
    let poisoned = app.clone();
    assert!(
        std::thread::spawn(move || {
            let _guard = poisoned.history.lock().unwrap();
            panic!("Injected ownership journal failure");
        })
        .join()
        .is_err()
    );
    app.start_task(&owners[0].0, &owners[0].1).unwrap();
    member_settled(&app, &owners[0].0).await;
    let t = app.store.lock().unwrap().task(&owners[0].0).unwrap();
    let a = &t.attempts[0];
    assert_eq!(a.phase, Phase::Failed);
    assert!(a.settled_ms.is_some());
    assert!(a.dispatch_ms.is_none());
    assert!(a.detail.contains("Original ownership unavailable"));
    assert_eq!(unsafe { libc::kill(a.native_pid.unwrap() as i32, 0) }, -1);
}

// Root cancellation must revoke its completed origin and outcome descendants,
// while unrelated roots retain their independent member authority.
#[test]
fn cancelling_completed_root_revokes_outcome_chain_without_touching_other_root() {
    let mut s = prepared();
    root(&mut s, "cancel-origin-alpha", "normal-owner-test");
    let first = tool(
        &mut s,
        "cancel-origin-alpha",
        "deck_delegate",
        &json!({"agent":"investigate","task":"First Alpha"}),
        "alpha-first",
    )
    .unwrap();
    let second = tool(
        &mut s,
        "cancel-origin-alpha",
        "deck_delegate",
        &json!({"agent":"investigate","task":"Second Alpha"}),
        "alpha-second",
    )
    .unwrap();
    let mut first = s.task(first["taskId"].as_str().unwrap()).unwrap();
    first.attempts[0].phase = Phase::Completed;
    first.attempts[0].settled_ms = Some(crate::now());
    s.save_normal_task(&first).unwrap();
    let mut second = s.task(second["taskId"].as_str().unwrap()).unwrap();
    second.attempts[0].phase = Phase::Running;
    second.attempts[0].dispatch_ms = Some(crate::now());
    s.save_task(&second).unwrap();
    let mut origin = s.get("cancel-origin-alpha").unwrap().unwrap();
    origin.phase = Phase::Completed;
    s.save(&mut origin).unwrap();
    s.enqueue_task_outcome(&first.id, &first.attempts[0].id)
        .unwrap();
    s.create_session(&serde_json::from_value(json!({"api":deck2_shared::API,"id":"cancel-beta-session","title":"Beta","members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"},"investigate":{"runnerId":"codex","modelId":"gpt-6.1-sol"}}})).unwrap()).unwrap();
    root(&mut s, "cancel-origin-beta", "cancel-beta-session");
    let beta = tool(
        &mut s,
        "cancel-origin-beta",
        "deck_delegate",
        &json!({"agent":"investigate","task":"Independent Beta"}),
        "beta-member",
    )
    .unwrap();
    let mut beta = s.task(beta["taskId"].as_str().unwrap()).unwrap();
    beta.attempts[0].phase = Phase::Running;
    s.save_task(&beta).unwrap();
    let mut r = s.get("cancel-origin-beta").unwrap().unwrap();
    r.phase = Phase::Completed;
    s.save(&mut r).unwrap();
    let mut continuation = s
        .all()
        .unwrap()
        .into_iter()
        .find(|r| r.continuation.is_some())
        .unwrap();
    continuation.phase = Phase::Running;
    continuation.generation = "outcome-generation".into();
    continuation.thread = Some("outcome-thread".into());
    continuation.turn = Some("outcome-turn".into());
    s.save(&mut continuation).unwrap();
    let descendant = tool(
        &mut s,
        &continuation.id,
        "deck_delegate",
        &json!({"agent":"investigate","task":"Outcome descendant"}),
        "outcome-member",
    )
    .unwrap();
    s.request_cancel("cancel-origin-alpha").unwrap();
    assert!(
        s.get("cancel-origin-alpha")
            .unwrap()
            .unwrap()
            .cancel_requested,
        "completed origin retained future authority"
    );
    assert!(
        s.get(&continuation.id).unwrap().unwrap().cancel_requested,
        "active outcome escaped ancestor cancellation"
    );
    assert!(
        s.outcome_prompt(&s.get(&continuation.id).unwrap().unwrap())
            .is_err()
    );
    assert!(s.task(&second.id).unwrap().attempts[0].cancel_requested);
    assert!(
        s.task(descendant["taskId"].as_str().unwrap())
            .unwrap()
            .attempts[0]
            .cancel_requested
    );
    let beta = s.task(&beta.id).unwrap();
    assert!(!beta.attempts[0].cancel_requested);
    assert!(
        !s.get("cancel-origin-beta")
            .unwrap()
            .unwrap()
            .cancel_requested
    );
    validate_authority(&s, &beta, &beta.attempts[0]).unwrap();
    let before = s.all().unwrap().len();
    second = s.task(&second.id).unwrap();
    second.attempts[0].phase = Phase::Cancelled;
    second.attempts[0].settled_ms = Some(crate::now());
    s.save_normal_task(&second).unwrap();
    s.enqueue_task_outcome(&second.id, &second.attempts[0].id)
        .unwrap();
    assert_eq!(
        s.all().unwrap().len(),
        before,
        "cancelled origin woke the Lead again"
    );
}

// Accepted work has no waiter process: its cancellation must itself publish
// exactly one terminal reference so callers can retrieve a truthful partial result.
#[test]
fn queued_cancel_publishes_one_exact_terminal_result_without_a_worker() {
    let mut s = prepared();
    root(&mut s, "queued-cancel-origin", "normal-owner-test");
    let a = tool(
        &mut s,
        "queued-cancel-origin",
        "deck_delegate",
        &json!({"agent":"investigate","task":"Waiting for capacity"}),
        "queued-delegate",
    )
    .unwrap();
    let id = a["taskId"].as_str().unwrap();
    for command in ["cancel-first", "cancel-again"] {
        tool(
            &mut s,
            "queued-cancel-origin",
            "deck_task_cancel",
            &json!({"taskId":id,"attempt":1}),
            command,
        )
        .unwrap();
    }
    let cancelled = s.task(id).unwrap();
    let seq = terminal_seq(&s, id, &cancelled.attempts[0].id).unwrap();
    let blocked = json!({"taskId":id,"attempt":1,"state":"blocked","note":"Needs a follow-up","evidenceSeqs":[seq]});
    assert!(
        tool(
            &mut s,
            "queued-cancel-origin",
            "deck_task_integrate",
            &blocked,
            "blocked-before-read"
        )
        .is_err()
    );
    let result = tool(
        &mut s,
        "queued-cancel-origin",
        "deck_task_result",
        &json!({"taskId":id,"attempt":1}),
        "read-cancelled",
    )
    .unwrap();
    assert_eq!(result["phase"], "cancelled");
    assert_eq!(result["partial"], true);
    assert_eq!(result["finalReport"], false);
    assert!(result["result"].is_null());
    assert!(result["resultSeq"].as_u64().unwrap() > 0);
    assert_eq!(
        tool(
            &mut s,
            "queued-cancel-origin",
            "deck_task_integrate",
            &blocked,
            "blocked-after-read"
        )
        .unwrap()["state"],
        "blocked"
    );
    let t = s.task(id).unwrap();
    assert!(t.attempts[0].native_pid.is_none());
    assert!(t.attempts[0].dispatch_ms.is_none());
    assert_eq!(
        s.conn
            .query_row(
                "SELECT count(*) FROM session_events WHERE task=?1 AND kind='task.terminal'",
                [id],
                |r| r.get::<_, u64>(0)
            )
            .unwrap(),
        1
    );
}

// ASSIGN-05: recorded task model/effort and observations survive changes to
// member defaults. New tasks use the changed default under current authority.
#[test]
fn assignment_defaults_do_not_rewrite_continued_tasks_or_observations() {
    let mut s = prepared();
    root(&mut s, "assignment-old-root", "normal-owner-test");
    let first = tool(
        &mut s,
        "assignment-old-root",
        "deck_delegate",
        &json!({"agent":"investigate","task":"First work"}),
        "assignment-first",
    )
    .unwrap();
    let id = first["taskId"].as_str().unwrap();
    let mut t = s.task(id).unwrap();
    let admitted = serde_json::to_value(&t.attempts[0]).unwrap();
    let updated = serde_json::from_value(
        json!({"runnerId":"codex","modelId":"openai-codex/recorded-worker","thinking":"high"}),
    )
    .unwrap();
    s.assign_member("normal-owner-test", "investigate", updated, 1)
        .unwrap();
    let preserved = s.task(id).unwrap();
    assert_eq!(
        serde_json::to_value(&preserved.attempts[0]).unwrap(),
        admitted
    );
    validate_authority(&s, &preserved, &preserved.attempts[0]).unwrap();
    // An already admitted Lead turn cannot gain a newly configured role.
    let added =
        serde_json::from_value(json!({"runnerId":"codex","modelId":"gpt-6.1-sol"})).unwrap();
    s.assign_member("normal-owner-test", "quality", added, 2)
        .unwrap();
    assert!(
        tool(
            &mut s,
            "assignment-old-root",
            "deck_delegate",
            &json!({"agent":"quality","task":"Unadmitted role"}),
            "assignment-old-role"
        )
        .is_err()
    );
    t.attempts[0].phase = Phase::Completed;
    t.attempts[0].settled_ms = Some(crate::now());
    t.attempts[0].context.compacted = true;
    s.save_task(&t).unwrap();
    let observation = t.attempts[0].context.clone();
    let mut r = s.get("assignment-old-root").unwrap().unwrap();
    r.phase = Phase::Completed;
    s.save(&mut r).unwrap();
    assert_eq!(s.task(id).unwrap().attempts[0].context, observation);
    root(&mut s, "assignment-new-root", "normal-owner-test");
    tool(
        &mut s,
        "assignment-new-root",
        "deck_delegate",
        &json!({"agent":"investigate","continueTaskId":id,"task":"Continue"}),
        "assignment-continue",
    )
    .unwrap();
    let continued = s.task(id).unwrap();
    assert_eq!(continued.attempts[1].requested_model, "gpt-6.1-sol");
    assert_eq!(
        continued.attempts[1]
            .configuration
            .as_ref()
            .unwrap()
            .session_contract
            .as_ref()
            .unwrap()
            .members["investigate"]
            .thinking,
        None
    );
    assert_eq!(continued.attempts[0].context, observation);
    let fresh = tool(
        &mut s,
        "assignment-new-root",
        "deck_delegate",
        &json!({"agent":"investigate","task":"Different new work"}),
        "assignment-fresh",
    )
    .unwrap();
    let fresh = s.task(fresh["taskId"].as_str().unwrap()).unwrap();
    assert_eq!(
        fresh.attempts[0].requested_model,
        "openai-codex/recorded-worker"
    );
    assert_eq!(
        fresh.attempts[0]
            .configuration
            .as_ref()
            .unwrap()
            .session_contract
            .as_ref()
            .unwrap()
            .members["investigate"]
            .thinking
            .as_deref(),
        Some("high")
    );
}
// Protects role targeting and delivery outside the historical evidence.
#[test]
fn code_economy_targets_member_handoffs_and_lifecycle_quality() {
    let mut s = prepared();
    root(&mut s, "economy-root", "normal-owner-test");
    let result = tool(
        &mut s,
        "economy-root",
        "deck_delegate",
        &json!({"agent":"investigate","task":"Read"}),
        "economy-first",
    )
    .unwrap();
    let mut task = s.task(result["taskId"].as_str().unwrap()).unwrap();
    let section = "## Code Economy";
    for (role, expected) in [
        ("architect", 1),
        ("apply-fast", 1),
        ("apply-deep", 1),
        ("quality", 1),
        ("investigate", 0),
        ("setup", 0),
        ("lead", 0),
    ] {
        task.owner = role.into();
        for fresh in [true, false] {
            let prompt = handoff(&task, &task.attempts[0], fresh).unwrap();
            let (history, current) = prompt.split_once("END HISTORICAL EVIDENCE.").unwrap();
            assert!(!history.contains(section), "{role}");
            assert_eq!(
                current.matches(section).count(),
                expected,
                "{role}, fresh={fresh}"
            );
        }
    }
    assert_eq!(
        crate::lifecycle::quality_instructions()
            .matches(section)
            .count(),
        1
    );
    assert!(!crate::lifecycle::lead_instructions().contains(section));
}

// Protects complete mandatory claims, exact predecessor access and lifecycle
// finality at the production launch-prompt boundary (fresh and native).
#[test]
fn bounded_handoff_preserves_claims_and_partial_predecessor() {
    let mut s = prepared();
    root(&mut s, "handoff-root", "normal-owner-test");
    let result = tool(
        &mut s,
        "handoff-root",
        "deck_delegate",
        &json!({"agent":"investigate","task":"First"}),
        "handoff-first",
    )
    .unwrap();
    let mut t = s.task(result["taskId"].as_str().unwrap()).unwrap();
    t.attempts[0].phase = Phase::Cancelled;
    t.attempts[0].settled_ms = Some(crate::now());
    t.attempts[0].report = Some(deck2_shared::TaskReport {
        attempt: t.attempts[0].id.clone(),
        digest: digest(b"retained output"),
        text: "retained output".into(),
    });
    s.save_normal_task(&t).unwrap();
    tool(
        &mut s,
        "handoff-root",
        "deck_delegate",
        &json!({"agent":"investigate","continueTaskId":t.id,"task":"Current instruction 🦀"}),
        "handoff-next",
    )
    .unwrap();
    let mut t = s.task(&t.id).unwrap();
    let mut claims = json!({"acceptance":{"items":(0..7).map(|i|json!({"id":format!("A{i}"),"text":"a".repeat(990)})).collect::<Vec<_>>()},"findings":(0..3).map(|i|json!({"id":format!("F{i}"),"state":"blocker","text":format!("BLOCKER_{i}_{}","界".repeat(300))})).collect::<Vec<_>>(),"sourceTasks":[{"taskId":t.id,"attempt":1}],"actor":{"receiptId":"handoff-root"},"revision":7});
    claims["historicalFindingDefinitions"] = json!(
        (0..40)
            .map(|i| (
                format!("OLD{i}"),
                json!({"id":format!("OLD{i}"),"state":"open","text":"old".repeat(250)})
            ))
            .collect::<std::collections::BTreeMap<_, _>>()
    );
    claims["findingStates"] = json!(
        (0..40)
            .map(|i| (format!("OLD{i}"), json!({"state":"resolved","seq":1})))
            .collect::<std::collections::BTreeMap<_, _>>()
    );
    crate::session_structured::merge(&s,"normal-owner-test",None,&json!({"acceptance":claims["acceptance"],"findings":{"items":claims["findings"]},"sourceTasks":claims["sourceTasks"]})).unwrap();
    let retained = tool(
        &mut s,
        "handoff-root",
        "deck_task_result",
        &json!({"taskId":t.id,"attempt":1}),
        "handoff-read",
    )
    .unwrap();
    assert_eq!(retained["finalReport"], false);
    assert_eq!(retained["partial"], true);
    assert_eq!(retained["result"]["text"], "retained output");
    t.attempts[1].structured = Some(json!({"state":claims,"continuity":"auto"}).to_string());
    t.original=Some(serde_json::from_value(json!({"source":"fixture-source","task_id":t.id,"display_id":"fixture","fingerprint":"f".repeat(64),"capture_seq":99,"maximum":2,"lead":"lead","assignment":{"runnerId":"codex","modelId":"gpt-6.1-sol"},"role":"deck-investigate","continuity_role":"work","predecessor":{"state":"interrupted","integration":{"attempt":1,"seq":88,"actor":{"taskId":"lead","attempt":2},"data":{"state":"integrated","note":"界".repeat(10000)}}},"claims":{},"handoff":"界".repeat(10000)})).unwrap());
    for fresh in [true, false] {
        let prompt = handoff(&t, &t.attempts[1], fresh).unwrap();
        for item in claims["acceptance"]["items"].as_array().unwrap() {
            assert!(prompt.contains(item["text"].as_str().unwrap()));
        }
        for item in claims["findings"].as_array().unwrap() {
            assert!(
                prompt.contains(item["text"].as_str().unwrap()),
                "active blocker lost"
            );
        }
        assert!(prompt.contains(&t.attempts[0].id));
        assert!(prompt.contains("Current instruction 🦀"));
        assert!(
            prompt.len() - t.attempts[1].prompt.len() - "\nCurrent Lead instruction:\n".len()
                <= 32768
        );
        assert!(prompt.contains("sourceTasks"));
        assert!(prompt.contains("fixture-source"));
        if fresh {
            assert!(prompt.contains("retained output"));
        }
        let payload: Value = serde_json::from_str(prompt.lines().nth(1).unwrap()).unwrap();
        assert_eq!(payload["predecessors"][0]["partial"], true);
        assert_eq!(payload["predecessors"][0]["finalReport"], false);
        assert_eq!(payload["predecessors"][0]["attemptId"], t.attempts[0].id);
        assert_eq!(
            payload["structuredLeadClaims"]["state"]["sourceTasks"],
            claims["sourceTasks"]
        );
        assert_eq!(
            payload["structuredLeadClaims"]["state"]["actor"],
            claims["actor"]
        );
        assert_eq!(payload["structuredLeadClaims"]["state"]["revision"], 7);
    }
    // Individually admissible 8 KiB acceptance/findings plus mandatory
    // original finding provenance can exceed the overall historical budget.
    let mut overflow = claims;
    let refs=(1..=16).map(|seq|json!({"source":"original","store":"s".repeat(64),"session":"session-".repeat(14),"fingerprint":"f".repeat(64),"seq":seq})).collect::<Vec<_>>();
    // Seven short original findings with sixteen numeric references each fit
    // the original claim limits. Source qualification expands those required
    // references; it must fail explicitly when the whole payload cannot fit.
    overflow["findings"]=json!((0..7).map(|i|json!({"id":format!("F{i}"),"state":"blocker","text":"x".repeat(700),"evidenceSeqs":refs})).collect::<Vec<_>>());
    t.attempts[1].structured = Some(json!({"state":overflow}).to_string());
    assert!(handoff(&t, &t.attempts[1], true).is_err());
    assert!(handoff(&t, &t.attempts[1], false).is_err());
    for state in [
        json!({}),
        json!({"acceptance":{"items":[]},"findings":[],"sourceTasks":[]}),
        json!({"findings":[{"id":"closed","state":"resolved","text":"CLOSED_MARKER"}],"findingStates":{"closed":{"state":"resolved","seq":1}}}),
    ] {
        t.attempts[1].structured = Some(json!({"state":state}).to_string());
        let prompt = handoff(&t, &t.attempts[1], true).unwrap();
        let payload: Value = serde_json::from_str(prompt.lines().nth(1).unwrap()).unwrap();
        let projected = &payload["structuredLeadClaims"]["state"];
        assert_eq!(projected.get("acceptance"), state.get("acceptance"));
        if state.get("findings").is_some() {
            assert_eq!(projected["findings"], json!([]));
        } else {
            assert!(projected.get("findings").is_none());
        }
        assert!(!prompt.contains("CLOSED_MARKER"));
    }
}

// Protects global shutdown after task ownership moves to a later Lead receipt.
#[test]
fn graceful_shutdown_preserves_unclaimed_continuation_and_forced_stop_cancels_it() {
    let mut s = prepared();
    root(&mut s, "shutdown-origin", "normal-owner-test");
    let delegated = tool(
        &mut s,
        "shutdown-origin",
        "deck_delegate",
        &json!({"agent":"investigate","task":"First"}),
        "shutdown-first",
    )
    .unwrap();
    let id = delegated["taskId"].as_str().unwrap();
    let mut t = s.task(id).unwrap();
    t.attempts[0].phase = Phase::Completed;
    s.save_normal_task(&t).unwrap();
    let mut r = s.get("shutdown-origin").unwrap().unwrap();
    r.phase = Phase::Completed;
    s.save(&mut r).unwrap();
    root(&mut s, "shutdown-later", "normal-owner-test");
    tool(
        &mut s,
        "shutdown-later",
        "deck_delegate",
        &json!({"agent":"investigate","continueTaskId":id,"task":"Continue"}),
        "shutdown-next",
    )
    .unwrap();
    let mut r = s.get("shutdown-later").unwrap().unwrap();
    r.phase = Phase::Completed;
    s.save(&mut r).unwrap();
    let app = App::new(
        s,
        "127.0.0.1:32123".into(),
        "/missing".into(),
        None,
        "admin".into(),
        "recover".into(),
    );
    let before = app.store.lock().unwrap().task(id).unwrap();
    app.shutdown();
    let store = app.store.lock().unwrap();
    let pending = store.task(id).unwrap();
    assert_eq!(pending, before);
    assert!(validate_authority(&store, &pending, &pending.attempts[1]).is_ok());
    assert_eq!(pending.attempts[1].phase, Phase::Accepted);
    assert!(terminal_seq(&store, id, &pending.attempts[1].id).is_err());
    store.cancel_tasks_for_shutdown(true).unwrap();
    let task = store.task(id).unwrap();
    assert_eq!(task.attempts[0].phase, Phase::Completed);
    let cancelled = &task.attempts[1];
    assert_eq!(cancelled.phase, Phase::Cancelled);
    assert!(cancelled.cancel_requested);
    assert!(terminal_seq(&store, id, &cancelled.id).is_ok());
    inspect_events(&store.conn).unwrap();
}

// Oracle: adapter-codex session driver invalidates input after tool completion
// and for the rest of a compacted turn; occupancy is never a native safe bound.
#[test]
fn continuity_input_invalidates_after_tools_and_compaction() {
    let mut s = prepared();
    root(&mut s, "input-origin", "normal-owner-test");
    let r = tool(
        &mut s,
        "input-origin",
        "deck_delegate",
        &json!({"agent":"investigate","task":"Read"}),
        "input-delegate",
    )
    .unwrap();
    let mut t = s.task(r["taskId"].as_str().unwrap()).unwrap();
    let a = &mut t.attempts[0];
    a.native_session = Some("thread".into());
    a.native_message = Some("turn".into());
    a.observed_model = Some("gpt-6.1-sol".into());
    let usage = json!({"method":"thread/tokenUsage/updated","params":{"threadId":"thread","turnId":"turn","tokenUsage":{"last":{"inputTokens":123,"totalTokens":999},"total":{"inputTokens":999999}}}});
    crate::codex_protocol::observe_input(a, &usage);
    let input: Value = serde_json::from_str(a.structured.as_deref().unwrap()).unwrap();
    assert_eq!(input["requestInput"]["tokens"], 123);
    assert_eq!(input["requestInput"]["final"], false);
    crate::codex_protocol::observe_input(
        a,
        &json!({"method":"item/completed","params":{"threadId":"thread","turnId":"turn","item":{"type":"mcpToolCall"}}}),
    );
    let input: Value = serde_json::from_str(a.structured.as_deref().unwrap()).unwrap();
    assert!(input["requestInput"].is_null());
    a.context.compacted = true;
    crate::codex_protocol::observe_input(a, &usage);
    let input: Value = serde_json::from_str(a.structured.as_deref().unwrap()).unwrap();
    assert!(input["requestInput"].is_null());
}

// Tests exercise both injected-bound contracts and production-style automatic
// Codex selection at the launch seam (not a real provider's compaction config).
#[tokio::test]
async fn qualified_continuity_uses_native_resume_and_only_confirmed_absence_reseeds() {
    use std::os::unix::fs::PermissionsExt;
    for scenario in [
        "native",
        "fresh",
        "missing",
        "wrong-ack",
        "transport",
        "approval",
        "approval-reuse",
        "auto-resume",
        "auto-too-full",
        "auto-fresh",
        "auto-missing",
        "auto-wrong-ack",
        "auto-transport",
        "auto-contradictory",
        "auto-alias",
    ] {
        let auto = scenario.starts_with("auto-");
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().to_str().unwrap();
        let binary = dir.path().join("codex");
        std::fs::write(&binary, include_str!("../../tests/fake_session_native.py")).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let hash = digest(&std::fs::read(&binary).unwrap());
        let runner = deck2_shared::RunnerBinding {
            path: binary.to_str().unwrap().into(),
            executable: hash.clone(),
            ownership: "external".into(),
            model: None,
            qualification: "fixture-qualified".into(),
            catalog: None,
        };
        let mut store = Store::open_memory(project).unwrap();
        store.register_codex(hash.clone()).unwrap();
        let model = if scenario == "auto-alias" { "openai-codex/gpt-6.1-sol" } else { "gpt-6.1-sol" };
        let c=serde_json::from_value(json!({"api":deck2_shared::API,"id":"native-policy-session","title":"Fixture","members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"},"apply-deep":{"runnerId":"codex","modelId":model}}})).unwrap();
        store.create_session(&c).unwrap();
        root(&mut store, "native-policy-root", "native-policy-session");
        let result = tool(
            &mut store,
            "native-policy-root",
            "deck_delegate",
            &json!({"agent":"apply-deep","task":"Original work"}),
            "first",
        )
        .unwrap();
        let id = result["taskId"].as_str().unwrap().to_string();
        let mut t = store.task(&id).unwrap();
        if auto {
            let ended = crate::now() - 360_000;
            let (input_tokens, total_tokens) = if scenario == "auto-too-full" {
                (210_000u64, 215_000u64)
            } else {
                (100_000u64, 105_000u64)
            };
            let a = &mut t.attempts[0];
            let first_attempt = a.id.clone();
            a.configuration.as_mut().unwrap().runner = Some(runner.clone());
            a.phase = Phase::Completed;
            a.dispatch_ms = Some(ended - 1_000);
            a.acknowledgment_ms = Some(ended - 900);
            a.settled_ms = Some(ended);
            a.native_session = Some("normal-thread".into());
            a.native_message = Some("normal-turn".into());
            a.observed_model = Some("gpt-6.1-sol".into());
            let usage = json!({
                "method": "thread/tokenUsage/updated",
                "params": {
                    "threadId": "normal-thread",
                    "turnId": "normal-turn",
                    "tokenUsage": {
                        "last": { "inputTokens": input_tokens, "totalTokens": total_tokens },
                        "modelContextWindow": 258_400
                    }
                }
            });
            crate::observations::observe(
                &mut a.context,
                &usage,
                "normal-thread",
                "normal-turn",
                &first_attempt,
                a.observed_model.as_deref(),
            );
            if let Some(reading) = a.context.observation.as_mut() {
                reading.observed_ms = ended - 100;
            }
            crate::codex_protocol::observe_input(a, &usage);
            let mut prior_state: Value =
                serde_json::from_str(a.structured.as_deref().unwrap()).unwrap();
            prior_state["requestInput"]["final"] = json!(true);
            a.structured = Some(prior_state.to_string());
            a.report = Some(deck2_shared::TaskReport {
                attempt: first_attempt.clone(),
                digest: digest(b"Prior report"),
                text: "Prior report".into(),
            });
            store.save_normal_task(&t).unwrap();
            let seq = terminal_seq(&store, &id, &first_attempt).unwrap();
            tool(
                &mut store,
                "native-policy-root",
                "deck_task_result",
                &json!({"taskId": &id, "attempt": 1}),
                "auto-read",
            )
            .unwrap();
            tool(
                &mut store,
                "native-policy-root",
                "deck_task_integrate",
                &json!({"taskId": &id, "attempt": 1, "state": "integrated", "note": "Checked prior report", "evidenceSeqs": [seq]}),
                "auto-integrate",
            )
            .unwrap();
        } else {
            let a = &mut t.attempts[0];
            a.phase = Phase::Completed;
            a.dispatch_ms = Some(crate::now() - 10);
            a.acknowledgment_ms = Some(crate::now() - 10);
            a.settled_ms = Some(crate::now());
            a.native_session = Some("normal-thread".into());
            a.native_message = Some("normal-turn".into());
            a.structured = Some(json!({"requestInput":{"tokens":100,"basis":"codex-last-input","nativeThreadId":"normal-thread","nativeTurnId":"normal-turn","modelId":"gpt-6.1-sol","final":true}}).to_string());
            store.save_normal_task(&t).unwrap();
        }
        let mut origin = store.get("native-policy-root").unwrap().unwrap();
        origin.phase = Phase::Completed;
        store.save(&mut origin).unwrap();
        root(&mut store, "native-policy-later", "native-policy-session");
        let delegate_args = if auto {
            let mut args = json!({"agent":"apply-deep","continueTaskId":id,"task":"Continue fixture"});
            if scenario == "auto-fresh" {
                args["continuity"] = json!("fresh");
            }
            args
        } else {
            json!({"agent":"apply-deep","continueTaskId":id,"task":if scenario.starts_with("approval") {"Native command"} else {"Continue fixture"},"continuity":if scenario=="fresh" {"fresh"} else {"native"},"continuityJustification":"Qualified fixture context retained"})
        };
        let r = tool(
            &mut store,
            "native-policy-later",
            "deck_delegate",
            &delegate_args,
            "second",
        )
        .unwrap();
        assert_eq!(r["attempt"], 2);
        let mut t = store.task(&id).unwrap();
        let a = &mut t.attempts[1];
        a.configuration.as_mut().unwrap().runner = Some(runner);
        a.phase = Phase::Preparing;
        let attempt = a.id.clone();
        let bound = (!auto).then(|| {
            json!({"runnerId":"codex","modelId":"gpt-6.1-sol","version":"0.166.0","configKey":crate::session_continuity::config_key(a),"inputSafeExclusiveCap":150000,"triggerTokens":160000,"basis":"input","evidenceRef":"injected exact fixture runner/model/config evidence"})
        });
        store.save_task(&t).unwrap();
        let app = App::new(
            store,
            "127.0.0.1:32123".into(),
            binary,
            None,
            "admin".into(),
            "recover".into(),
        );
        *app.native_role_root.lock().unwrap() = dir.path().join("empty-roles");
        *app.continuity_bound.lock().unwrap() = bound;
        if scenario == "auto-contradictory" {
            std::fs::write(dir.path().join("contradictory-reply"), "").unwrap();
        }
        if matches!(scenario, "missing" | "auto-missing" | "auto-contradictory") {
            std::fs::write(dir.path().join("missing-history"), "").unwrap();
        }
        if matches!(scenario, "wrong-ack" | "auto-wrong-ack") {
            std::fs::write(dir.path().join("wrong-member-cwd"), "").unwrap();
        }
        if matches!(scenario, "transport" | "auto-transport") {
            std::fs::write(dir.path().join("lose-resume"), "").unwrap();
        }
        let result = if scenario.starts_with("approval") {
            let execution = app.clone();
            let task = id.clone();
            let active = attempt.clone();
            let running = tokio::spawn(async move { run(&execution, &task, &active).await });
            let decision = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    if let Some(d) = app
                        .receipt("native-policy-later")
                        .unwrap()
                        .decisions
                        .into_iter()
                        .find(|d| d.state == deck2_shared::DecisionState::Pending)
                    {
                        break d;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            assert!(
                app.receipt("native-policy-root")
                    .unwrap()
                    .decisions
                    .is_empty()
            );
            assert_eq!(decision.task.as_deref(), Some(id.as_str()));
            assert_eq!(decision.attempt, attempt);
            app.store
                .lock()
                .unwrap()
                .resolve(
                    &decision.id,
                    &deck2_shared::Resolve {
                        api: deck2_shared::API,
                        command_id: "current-member-consent".into(),
                        expected_revision: decision.revision,
                        response: if scenario == "approval-reuse" {
                            deck2_shared::DecisionResponse::AllowSession
                        } else {
                            deck2_shared::DecisionResponse::AllowOnce
                        },
                    },
                )
                .unwrap();
            tokio::time::timeout(Duration::from_secs(5), running)
                .await
                .unwrap()
                .unwrap()
        } else {
            tokio::time::timeout(Duration::from_secs(10), run(&app, &id, &attempt))
                .await
                .expect("bounded native fixture")
        };
        let task = app.store.lock().unwrap().task(&id).unwrap();
        let a = task.attempts.last().unwrap();
        let state: Value = serde_json::from_str(a.structured.as_deref().unwrap()).unwrap();
        let journey = std::fs::read_to_string(dir.path().join("journey")).unwrap_or_default();
        if ["wrong-ack", "transport", "auto-wrong-ack", "auto-transport", "auto-contradictory"].contains(&scenario) {
            assert!(result.is_err(), "{scenario}");
            assert!(
                a.dispatch_ms.is_none(),
                "untrusted acknowledgment dispatched input"
            );
            assert!(
                !journey.contains("thread/start"),
                "uncertain identity cannot fresh replay"
            );
            if auto {
                assert_eq!(state["selection"]["continuity"], "native");
                assert_eq!(state["selection"]["override"], "none");
            }
        } else {
            assert!(result.is_ok(), "{scenario}: {result:?}");
            if scenario.starts_with("approval") {
                // The fixture performs the approved effect but never emits a
                // report. Preserve the effect and consent without claiming success.
                assert_eq!(a.phase, Phase::Failed);
                assert!(a.report.is_none() && a.settled_ms.is_some());
            } else {
                assert_eq!(a.phase, Phase::Completed);
                assert_eq!(a.report.as_ref().unwrap().text, "Connected reply");
            }
            assert_eq!(task.authority_root(a), "native-policy-later");
            if scenario.starts_with("approval") {
                assert_eq!(
                    std::fs::read_to_string(dir.path().join("native-created.txt")).unwrap(),
                    "allowed\n"
                );
            }
            assert_eq!(
                journey,
                match scenario {
                    "native" | "approval" | "approval-reuse" | "auto-resume" | "auto-alias" => "thread/resume\n",
                    "fresh" | "auto-fresh" | "auto-too-full" => "thread/start\n",
                    _ => "thread/resume-missing\nthread/start\n",
                }
            );
            let wire = std::fs::read_to_string(dir.path().join("wire")).unwrap();
            let turn = wire
                .lines()
                .map(|line| serde_json::from_str::<Value>(line).unwrap())
                .find(|request| request["method"] == "turn/start")
                .unwrap();
            let text = turn["params"]["input"][0]["text"].as_str().unwrap();
            assert_eq!(text.matches("## Code Economy").count(), 1, "{scenario}");
            if scenario == "approval-reuse" {
                // A distinct task/process for the same configured actor must
                // reuse delivered consent, never grant to another actor.
                let later = {
                    let mut store = app.store.lock().unwrap();
                    tool(
                        &mut store,
                        "native-policy-later",
                        "deck_delegate",
                        &json!({"agent":"apply-deep","task":"Native command again"}),
                        "third-reuse",
                    )
                    .unwrap()["taskId"]
                        .as_str()
                        .unwrap()
                        .to_string()
                };
                let mut next = app.store.lock().unwrap().task(&later).unwrap();
                let next_attempt = {
                    let a = &mut next.attempts[0];
                    a.configuration = t.attempts.last().unwrap().configuration.clone();
                    a.phase = Phase::Preparing;
                    a.id.clone()
                };
                app.store.lock().unwrap().save_task(&next).unwrap();
                tokio::time::timeout(Duration::from_secs(5), run(&app, &later, &next_attempt))
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    std::fs::read_to_string(dir.path().join("native-created.txt")).unwrap(),
                    "allowed\nallowed\n"
                );
                let r = app.receipt("native-policy-later").unwrap();
                let original = &r.decisions[0];
                let reused = r
                    .decisions
                    .iter()
                    .find(|d| d.task.as_deref() == Some(&later))
                    .unwrap();
                assert_eq!(
                    original.native.as_ref().unwrap().resolution_provenance,
                    Some(deck2_shared::PermissionProvenance::User)
                );
                assert_eq!(
                    reused.native.as_ref().unwrap().resolution_provenance,
                    Some(deck2_shared::PermissionProvenance::ReusedGrant {
                        source_decision: original.id.clone()
                    })
                );
                assert_eq!(reused.state, deck2_shared::DecisionState::Settled);
            }
            if matches!(scenario, "missing" | "auto-missing") {
                assert_eq!(state["selection"]["continuity"], "reseeded");
                assert_eq!(state["selection"]["reason"], "native-session-not-found");
            } else if scenario == "native" {
                assert_eq!(state["selection"]["override"], "granted");
            } else if matches!(scenario, "auto-resume" | "auto-alias") {
                assert_eq!(state["selection"]["continuity"], "native");
                assert_eq!(state["selection"]["override"], "none");
                assert!(
                    state["selection"]["reason"]
                        .as_str()
                        .is_some_and(|r| !r.is_empty()),
                    "{scenario} must record a selection reason"
                );
            } else if scenario == "auto-fresh" {
                assert_eq!(state["selection"]["continuity"], "reseeded");
                assert_eq!(state["selection"]["override"], "none");
                assert_eq!(state["selection"]["reason"], "forced-fresh");
            } else if scenario == "auto-too-full" {
                assert_eq!(state["selection"]["continuity"], "reseeded");
                assert_eq!(state["selection"]["override"], "none");
                assert!(
                    !matches!(
                        state["selection"]["reason"].as_str(),
                        None
                            | Some("")
                            | Some("native-compaction-bound-unknown")
                            | Some("predecessor-age")
                            | Some("latest-attempt-integrated")
                    ),
                    "{scenario} must reject on context budget, got {:?}",
                    state["selection"]["reason"]
                );
            }
        }
    }
}

#[test]
fn mode_updates_preserve_admitted_policy_pending_approvals_and_native_history() {
    let mut s = prepared();
    root(&mut s, "mode-origin-test", "normal-owner-test");
    s.bind_native(
        "normal-owner-test",
        "thread",
        Mode::SessionV1,
        deck2_shared::NativeRunner::Codex,
    )
    .unwrap();
    let mut r = s.get("mode-origin-test").unwrap().unwrap();
    let d = crate::session_contract::native_decision(&r, "generation", "thread", "turn",
            &json!({"id":80,"method":"item/commandExecution/requestApproval","params":{"threadId":"thread","turnId":"turn","command":"read fixture"}})).unwrap();
    r.decisions.push(d);
    s.save(&mut r).unwrap();
    let before = serde_json::to_value(&r).unwrap();
    let changed = s.set_approvals("normal-owner-test", "yolo").unwrap();
    assert_eq!(changed.native.unwrap().thread, "thread");
    let c = changed.contract.unwrap();
    assert_eq!(
        (c.approvals.as_str(), c.revision, c.generation),
        ("yolo", 1, 1)
    );
    assert_eq!(
        serde_json::to_value(s.get(&r.id).unwrap().unwrap()).unwrap(),
        before
    );
    // New attempts admit the live mode without transferring assignments or granting pending actions.
    let delegated = tool(
        &mut s,
        &r.id,
        "deck_delegate",
        &json!({"agent":"investigate","task":"Read fixture"}),
        "mode-delegation",
    )
    .unwrap();
    let t = s.task(delegated["taskId"].as_str().unwrap()).unwrap();
    assert_eq!(
        t.attempts[0]
            .configuration
            .as_ref()
            .unwrap()
            .session_contract
            .as_ref()
            .unwrap()
            .approvals,
        "yolo"
    );
    assert!(s.set_approvals("foreign-session", "yolo").is_err());
    assert!(s.set_approvals("normal-owner-test", "auto").is_err());
    assert_eq!(
        s.session_by_id("normal-owner-test")
            .unwrap()
            .contract
            .unwrap()
            .approvals,
        "yolo"
    );
    s.set_approvals("normal-owner-test", "relay").unwrap();
    assert_eq!(
        s.get(&r.id).unwrap().unwrap().decisions[0].state,
        deck2_shared::DecisionState::Pending
    );
}
#[test]
fn approval_mode_is_durable_and_retryable_without_widening_legacy() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("state.sqlite");
    let id;
    {
        let mut s = Store::open(&path, "/fixture").unwrap();
        id = s.session.clone();
        assert!(s.set_approvals(&id, "yolo").is_err());
        let c = serde_json::from_value(json!({"api":deck2_shared::API,"id":"durable-yolo-test","title":"Session","members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"}}})).unwrap();
        s.create_session(&c).unwrap();
        s.set_approvals("durable-yolo-test", "yolo").unwrap();
        s.set_approvals("durable-yolo-test", "yolo").unwrap();
    }
    let mut s = Store::open(&path, "/fixture").unwrap();
    assert!(s.session_by_id(&id).unwrap().contract.is_none());
    assert_eq!(
        s.session_by_id("durable-yolo-test")
            .unwrap()
            .contract
            .unwrap()
            .approvals,
        "yolo"
    );
    s.set_approvals("durable-yolo-test", "relay").unwrap();
    drop(s);
    assert_eq!(
        Store::open(&path, "/fixture")
            .unwrap()
            .session_by_id("durable-yolo-test")
            .unwrap()
            .contract
            .unwrap()
            .approvals,
        "relay"
    );
}
#[test]
fn explicit_yolo_creation_retains_legacy_isolation() {
    let mut s = prepared();
    let create = serde_json::from_value(json!({"api":deck2_shared::API,"id":"yolo-explicit-test","title":"YOLO","members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"}},"approvals":"yolo"})).unwrap();
    let created = s
        .create_session(&create)
        .expect("Explicit per-session YOLO is supported");
    assert_eq!(created.contract.unwrap().approvals, "yolo");
    assert_eq!(
        s.session_by_id("normal-owner-test")
            .unwrap()
            .contract
            .unwrap()
            .approvals,
        "relay"
    );
    let invalid = serde_json::from_value(json!({"api":deck2_shared::API,"id":"legacy-yolo-test","title":"Legacy","approvals":"yolo"})).unwrap();
    assert!(s.create_session(&invalid).is_err());
}
#[test]
fn revocation_blocks_member_permission_after_the_origin_lead_has_settled() {
    let mut s = prepared();
    root(&mut s, "permission-origin", "normal-owner-test");
    let delegated = tool(
        &mut s,
        "permission-origin",
        "deck_delegate",
        &json!({"agent":"investigate","task":"Read fixture"}),
        "permission-delegate",
    )
    .unwrap();
    let task = delegated["taskId"].as_str().unwrap();
    let mut t = s.task(task).unwrap();
    let a = &mut t.attempts[0];
    a.phase = Phase::Running;
    a.native_session = Some("member-thread".into());
    a.native_message = Some("member-turn".into());
    let attempt = a.id.clone();
    let generation = a.generation.clone();
    s.save_task(&t).unwrap();
    let mut r = s.get("permission-origin").unwrap().unwrap();
    let mut member = r.clone();
    member.thread = Some("member-thread".into());
    member.turn = Some("member-turn".into());
    member.generation = generation.clone();
    member.attempt = attempt.clone();
    let mut d = crate::session_contract::native_decision(&member, &generation, "member-thread", "member-turn",
            &json!({"id":80,"method":"item/commandExecution/requestApproval","params":{"threadId":"member-thread","turnId":"member-turn","command":"read fixture"}})).unwrap();
    d.task = Some(task.into());
    d.attempt = attempt.clone();
    d.state = deck2_shared::DecisionState::Responded;
    d.resolution = Some(deck2_shared::Resolve {
        api: deck2_shared::API,
        command_id: "member-consent".into(),
        expected_revision: d.revision,
        response: deck2_shared::DecisionResponse::AllowOnce,
    });
    let decision = d.id.clone();
    r.decisions.push(d);
    r.phase = Phase::Completed;
    s.save(&mut r).unwrap();
    s.revoke_session_grants("normal-owner-test").unwrap();
    assert!(
        s.authorize_member_response("permission-origin", &decision, task, &attempt)
            .unwrap()
            .is_none()
    );
}
#[test]
fn report_retrieval_and_integration_survive_lead_continuation_without_transferring_owner() {
    let mut s = prepared();
    root(&mut s, "owner-command-01", "normal-owner-test");
    let result = tool(
            &mut s,
            "owner-command-01",
            "deck_delegate",
            &json!({"agent":"investigate","task":"Inspect the project","findings":{"items":[{"id":"F1","state":"open","text":"Explicit review required"},{"id":"F2","state":"open","text":"Still unresolved"}]}}),
            "delegate-once",
        )
        .unwrap();
    let id = result["taskId"].as_str().unwrap();
    let mut t = s.task(id).unwrap();
    let a = &mut t.attempts[0];
    a.phase = Phase::Completed;
    a.report = Some(deck2_shared::TaskReport {
        attempt: a.id.clone(),
        digest: digest(b"Evidence"),
        text: "Evidence".into(),
    });
    s.save_normal_task(&t).unwrap();
    let mut r = s.get("owner-command-01").unwrap().unwrap();
    r.phase = Phase::Completed;
    s.save(&mut r).unwrap();
    root(&mut s, "owner-command-02", "normal-owner-test");
    let seq = terminal_seq(&s, id, &t.attempts[0].id).unwrap();
    let integration = json!({"taskId":id,"attempt":1,"state":"integrated","note":"Checked report","evidenceSeqs":[seq],"findingResolutions":[{"taskId":id,"findingId":"F1","state":"resolved","reason":"Checked the exact report","evidenceSeqs":[seq]}]});
    assert!(
        tool(
            &mut s,
            "owner-command-02",
            "deck_task_integrate",
            &integration,
            "integrate-before-read"
        )
        .is_err()
    );
    let retrieved = tool(
        &mut s,
        "owner-command-02",
        "deck_task_result",
        &json!({"taskId":id,"attempt":1}),
        "result-read",
    )
    .unwrap();
    assert_eq!(retrieved["result"]["text"], "Evidence");
    let mut implicit = integration.clone();
    implicit.as_object_mut().unwrap().remove("attempt");
    assert!(
        tool(
            &mut s,
            "owner-command-02",
            "deck_task_integrate",
            &implicit,
            "implicit-integration"
        )
        .is_err()
    );
    let mut foreign = integration.clone();
    foreign["evidenceSeqs"] = json!([seq, 999999]);
    assert!(
        tool(
            &mut s,
            "owner-command-02",
            "deck_task_integrate",
            &foreign,
            "foreign-integration"
        )
        .is_err()
    );

    tool(
        &mut s,
        "owner-command-02",
        "deck_task_integrate",
        &integration,
        "integration",
    )
    .unwrap();
    let claims: Value =
        serde_json::from_str(s.task(id).unwrap().structured.as_deref().unwrap()).unwrap();
    assert_eq!(claims["findingStates"]["F1"]["state"], "resolved");
    assert_eq!(claims["findings"].as_array().unwrap().len(), 1);
    assert_eq!(claims["findings"][0]["id"], "F2");
    assert!(
        tool(
            &mut s,
            "owner-command-02",
            "deck_delegate",
            &json!({"agent":"quality","continueTaskId":id,"task":"Retry"}),
            "transfer"
        )
        .is_err()
    );
    let continued = tool(
        &mut s,
        "owner-command-02",
        "deck_delegate",
        &json!({"agent":"investigate","continueTaskId":id,"task":"Continue"}),
        "continue",
    )
    .unwrap();
    assert_eq!(continued["taskId"], id);
    assert_eq!(continued["attempt"], 2);
    let continued_task = s.task(id).unwrap();
    assert_eq!(
        continued_task.authority_root(continued_task.attempts.last().unwrap()),
        "owner-command-02"
    );
    s.cancel_tasks("owner-command-01").unwrap();
    assert!(
        !s.task(id)
            .unwrap()
            .attempts
            .last()
            .unwrap()
            .cancel_requested
    );
    let legacy = s.session.clone();
    let mut r = s.get("owner-command-02").unwrap().unwrap();
    r.phase = Phase::Completed;
    s.save(&mut r).unwrap();
    let mut settled = s.task(id).unwrap();
    settled.attempts.last_mut().unwrap().phase = Phase::Completed;
    s.save_normal_task(&settled).unwrap();
    root(&mut s, "owner-command-03", "normal-owner-test");
    tool(
        &mut s,
        "owner-command-03",
        "deck_task_integrate",
        &integration,
        "integration",
    )
    .unwrap();
    assert_eq!(s.task(id).unwrap().attempts[0].treatments.len(), 1);
    let mut reopened = integration.clone();
    reopened["note"] = json!("Re-review after explicit new finding evidence");
    reopened["findingResolutions"][0]["state"] = json!("open");
    reopened["findingResolutions"][0]["reason"] = json!("Explicit Lead reopening after re-review");
    assert!(
        tool(
            &mut s,
            "owner-command-03",
            "deck_task_integrate",
            &reopened,
            "integration-without-current-read"
        )
        .is_err()
    );
    tool(
        &mut s,
        "owner-command-03",
        "deck_task_result",
        &json!({"taskId":id,"attempt":1}),
        "current-result-read",
    )
    .unwrap();
    tool(
        &mut s,
        "owner-command-03",
        "deck_task_integrate",
        &reopened,
        "integration-reopen",
    )
    .unwrap();
    let claims: Value =
        serde_json::from_str(s.task(id).unwrap().structured.as_deref().unwrap()).unwrap();
    assert_eq!(claims["findingStates"]["F1"]["state"], "open");
    tool(
        &mut s,
        "owner-command-03",
        "deck_task_integrate",
        &integration,
        "integration",
    )
    .unwrap();
    let claims: Value =
        serde_json::from_str(s.task(id).unwrap().structured.as_deref().unwrap()).unwrap();
    assert_eq!(claims["findingStates"]["F1"]["state"], "open");
    assert_eq!(s.task(id).unwrap().attempts[0].treatments.len(), 2);

    assert_eq!(
        s.conn
            .query_row(
                "SELECT COUNT(*) FROM session_events WHERE kind LIKE 'integration:%'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        2
    );
    inspect_events(&s.conn).unwrap();
    // A forged legacy receipt cannot obtain the connected role authority.
    let c=serde_json::from_value(json!({"api":deck2_shared::API,"id":"foreign-command","session":legacy,"mode":"session_v1","prompt":"Foreign"})).unwrap();
    assert!(s.admit(&c).is_err());
}

// A local reader failure cannot impersonate a request to stop the whole team.
#[test]
fn health2_lead_reader_loss_preserves_seven_admissions_and_member_consent() {
    for stop in [false, true] {
        let (_dir, app, owners) = parallel_fixture(&["a", "b", "c", "d", "e", "f", "g"]);
        let root = "parallel-root";
        {
            let s = app.store.lock().unwrap();
            for (task, _) in &owners[..3] {
                let mut t = s.task(task).unwrap();
                let a = &mut t.attempts[0];
                a.phase = Phase::Running;
                a.text = format!("partial {task}");
                a.native_session = Some(format!("thread-{task}"));
                a.native_message = Some(format!("turn-{task}"));
                s.save_task(&t).unwrap();
            }
        }
        let (task, attempt) = &owners[0];
        let mut r = app.receipt(root).unwrap();
        let decision = |thread:&str, turn:&str, id:u32| {
            let mut owner = r.clone();
            if id == 1 {
                owner.generation=app.store.lock().unwrap().task(task).unwrap().attempts[0].generation.clone();
                owner.thread=Some(thread.into());
                owner.turn=Some(turn.into());
                owner.attempt=attempt.clone();
            }
            crate::session_contract::native_decision(&owner, &owner.generation, thread, turn,
                &json!({"id":id,"method":"item/commandExecution/requestApproval","params":{"threadId":thread,"turnId":turn,"command":"read fixture"}})).unwrap()
        };
        let mut member = decision(&format!("thread-{task}"), &format!("turn-{task}"), 1);
        member.task = Some(task.clone());
        member.attempt = attempt.clone();
        let lead = decision("thread", "turn", 2);
        r.decisions.extend([member,lead]);
        r.text = "partial lead".into();
        r.cancel_requested = stop;
        app.store.lock().unwrap().save(&mut r).unwrap();
        crate::native::finish_execution(&app,root,Err("reader lost".into()));
        let s=app.store.lock().unwrap();
        let r=s.get(root).unwrap().unwrap();
        assert_eq!(r.phase,Phase::Uncertain);
        assert_eq!(r.text,"partial lead");
        use deck2_shared::DecisionState;
        assert_eq!(r.decisions[1].state,DecisionState::Invalidated);
        assert_eq!(r.decisions[0].state,if stop {DecisionState::Invalidated} else {DecisionState::Pending});
        for (i,(id,attempt)) in owners.iter().enumerate() {
            let t=s.task(id).unwrap();
            let a=&t.attempts[0];
            assert_eq!(&a.id,attempt);
            assert_eq!(a.cancel_requested,stop);
            assert_eq!(validate_authority(&s,&t,a).is_ok(),!stop);
            if i<3 {
                assert_eq!(a.phase,if stop {Phase::Cancelling} else {Phase::Running});
                assert_eq!(a.text,format!("partial {id}"));
                assert!(a.settled_ms.is_none());
            } else {
                assert_eq!(a.phase,if stop {Phase::Cancelled} else {Phase::Accepted});
                assert!(a.dispatch_ms.is_none());
            }
        }
    }
}

// Oracle: issue #38. A controlled member transport must receive identical role
// instructions, task scope/context, live follow-up guidance, follow-up handoff,
// and report handling for every Lead presentation preference, while every Lead
// adapter (Codex, Claude, Antigravity, OpenCode) and reuse key reflects the mode.
#[tokio::test]
async fn lead_personality_preserves_controlled_member_execution() {
    use crate::lead_personality::{Mode, apply_for_test, lock_for_test};
    let _guard = lock_for_test();
    let mut baseline = None;
    let mut followup_baseline = None;
    let mut codex_leads = std::collections::BTreeSet::new();
    let mut claude_leads = std::collections::BTreeSet::new();
    let mut agy_leads = std::collections::BTreeSet::new();
    let mut opencode_leads = std::collections::BTreeSet::new();
    let mut opencode_members = std::collections::BTreeSet::new();

    for mode in [Mode::Teacher, Mode::Pragmatic, Mode::ExtremeSaver] {
        let (dir, app, owners) = parallel_fixture(&["style"]);
        let binary = dir.path().join("codex");
        let base_script = include_str!("../../tests/fake_session_native.py");
        let script = base_script
            .replace("codex-cli 0.166.0", "codex-cli 0.170.0")
            .replace(
                "v=json.loads(line);m=v.get('method');p=v.get('params',{})",
                "v=json.loads(line);m=v.get('method');p=v.get('params',{})\n if m in ['thread/start','thread/resume','turn/start','turn/steer']:\n  with (root/'style-wire').open('a') as f:f.write(json.dumps(v)+'\\n')",
            )
            .replace(
                "    for _ in range(1200):\n     if (root/('release-'+key)).exists():break\n     time.sleep(.025)\n    else:raise RuntimeError('Waiting policy fixture release deadline')",
                "    import select\n    for _ in range(1200):\n     if (root/('release-'+key)).exists():break\n     ready,_,_=select.select([sys.stdin],[],[],.025)\n     if ready:\n      extra=sys.stdin.readline()\n      if extra:\n       ev=json.loads(extra)\n       if ev.get('method')=='turn/steer':\n        with (root/'style-wire').open('a') as f:f.write(json.dumps(ev)+'\\n')\n        result(ev,{'turnId':ev['params']['expectedTurnId']})\n    else:raise RuntimeError('Waiting policy fixture release deadline')",
            );
        assert!(script.contains("codex-cli 0.170.0") && script.contains("select.select"));
        std::fs::write(&binary, &script).unwrap();
        let new_hash = digest(&std::fs::read(&binary).unwrap());
        let (task, attempt) = &owners[0];
        let receipt_snapshot = {
            let store = app.store.lock().unwrap();
            apply_for_test(&store, mode);
            let mut t = store.task(task).unwrap();
            t.attempts[0].provenance.executable = new_hash.clone();
            let config = t.attempts[0].configuration.as_mut().unwrap();
            config.codex_executable = Some(new_hash.clone());
            config.runner.as_mut().unwrap().executable = new_hash;
            store.save_task(&t).unwrap();
            let receipt = store.get("parallel-root").unwrap().unwrap();
            let contract = receipt
                .configuration
                .as_ref()
                .unwrap()
                .session_contract
                .as_ref()
                .unwrap();
            codex_leads.insert(crate::session_roles::lead_instructions(
                "Lead fixture",
                contract,
            ));
            claude_leads.insert(crate::claude::lead_instructions(contract).unwrap());
            agy_leads.insert(crate::agy::lead_instructions(contract).unwrap());
            receipt
        };
        // Verify reuse key rotation when ONLY the personality mode changes on the
        // exact same fixture app, binary, and receipt.
        if mode == Mode::Teacher {
            let mut keys = std::collections::BTreeSet::new();
            for candidate_mode in [Mode::Teacher, Mode::Pragmatic, Mode::ExtremeSaver] {
                {
                    let store = app.store.lock().unwrap();
                    apply_for_test(&store, candidate_mode);
                }
                keys.insert(
                    crate::native::reuse::key(&app, &binary, &receipt_snapshot, true).unwrap(),
                );
            }
            assert_eq!(
                keys.len(),
                3,
                "Codex reuse key must rotate when only Lead personality changes"
            );
            let store = app.store.lock().unwrap();
            apply_for_test(&store, mode);
        }
        {
            let lead_role = crate::session_roles::Role::opencode(dir.path(), "lead").unwrap();
            let member_role =
                crate::session_roles::Role::opencode(dir.path(), "apply-deep").unwrap();
            let bridge = json!({"url":"http://127.0.0.1:0/mcp","http_headers":{}});
            let context = crate::connected_opencode::source::context_mode::Launch::default();
            opencode_leads.insert(
                crate::connected_opencode::runtime::launch_config(
                    &lead_role, "lead", &bridge, true, false, &context,
                )
                .unwrap()["agent"]["lead"]["prompt"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            );
            opencode_members.insert(
                crate::connected_opencode::runtime::launch_config(
                    &member_role,
                    "apply-deep",
                    &bridge,
                    true,
                    false,
                    &context,
                )
                .unwrap()["agent"]["apply-deep"]["prompt"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            );
        }

        app.start_task(task, attempt).unwrap();
        let (thread_id, turn_id, logical_task) =
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    let ready = dir.path().join("ready-style").exists();
                    let (phase, detail, guidance_open, session, message, logical) = {
                        let store = app.store.lock().unwrap();
                        let t = store.task(task).unwrap();
                        let a = &t.attempts[0];
                        (
                            a.phase.clone(),
                            a.detail.clone(),
                            a.guidance_open,
                            a.native_session.clone(),
                            a.native_message.clone(),
                            t.logical_id().to_owned(),
                        )
                    };
                    if !phase.active() {
                        panic!("member settled before becoming steerable ({mode:?}): phase={phase:?} detail={detail:?} ready={ready} guidance_open={guidance_open} session={session:?} message={message:?}");
                    }
                    if ready
                        && guidance_open
                        && let (Some(thread), Some(turn)) = (session, message)
                    {
                        break (thread, turn, logical);
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap_or_else(|_| {
                let store = app.store.lock().unwrap();
                let t = store.task(task).unwrap();
                let a = &t.attempts[0];
                let ready = dir.path().join("ready-style").exists();
                let wire = std::fs::read_to_string(dir.path().join("style-wire")).unwrap_or_default();
                panic!("member must become steerable while running ({mode:?}): phase={:?} detail={:?} ready={ready} guidance_open={} session={:?} message={:?} wire={wire:?}", a.phase, a.detail, a.guidance_open, a.native_session, a.native_message);
            });

        let guidance_args = json!({
            "taskId": logical_task,
            "attemptId": attempt,
            "threadId": thread_id,
            "expectedTurnId": turn_id,
            "commandId": uuid::Uuid::new_v4().to_string(),
            "text": "Keep the existing scope and cite exact source lines in your final report.",
        });
        let admission = {
            let store = app.store.lock().unwrap();
            let lead = store.get("parallel-root").unwrap().unwrap();
            crate::member_guidance::admit(&store, &lead, &guidance_args).unwrap()
        };
        let guided = crate::member_guidance::wait(&app, admission).await.unwrap();
        assert_eq!(guided["status"], "accepted", "{guided}");

        std::fs::write(dir.path().join("release-style"), "").unwrap();
        member_settled(&app, task).await;

        let wire = std::fs::read_to_string(dir.path().join("style-wire")).unwrap();
        let messages: Vec<Value> = wire
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let instructions = messages
            .iter()
            .find(|v| v["method"] == "thread/start")
            .unwrap()["params"]["developerInstructions"]
            .clone();
        let input = messages
            .iter()
            .find(|v| v["method"] == "turn/start")
            .unwrap()["params"]["input"][0]["text"]
            .as_str()
            .unwrap();
        let steer = messages
            .iter()
            .find(|v| v["method"] == "turn/steer")
            .expect("controlled runner must receive turn/steer guidance")["params"]["input"][0]
            ["text"]
            .as_str()
            .unwrap()
            .to_owned();
        // Historical envelopes contain fresh task IDs/times. Compare the entire
        // active assignment, including role policy, scope, context and deliverables.
        let assignment = input
            .split_once("ACTIVE TASK ASSIGNMENT")
            .unwrap()
            .1
            .to_string();
        assert!(!instructions.as_str().unwrap().contains("Lead user-facing communication"));
        assert!(!assignment.contains("Lead user-facing communication"));
        assert!(!steer.contains("Lead user-facing communication"));

        let store = app.store.lock().unwrap();
        let mut t = store.task(task).unwrap();
        let a = &t.attempts[0];
        assert_eq!(a.phase, Phase::Completed, "{}", a.detail);
        let observed = (instructions, assignment, steer, a.report.as_ref().unwrap().text.clone());
        if let Some(expected) = &baseline {
            assert_eq!(&observed, expected);
        } else {
            baseline = Some(observed);
        }

        // Verify follow-up attempt handoff also stays identical across all modes.
        let mut followup = a.clone();
        followup.id = "followup-attempt-2".into();
        followup.prompt = "Continue the verified slice and report remaining caveats.".into();
        t.attempts.push(followup);
        let followup_prompt = handoff(&t, t.attempts.last().unwrap(), true).unwrap();
        let followup_assignment = followup_prompt
            .split_once("ACTIVE TASK ASSIGNMENT")
            .unwrap()
            .1
            .to_string();
        assert!(!followup_assignment.contains("Lead user-facing communication"));
        if let Some(expected) = &followup_baseline {
            assert_eq!(&followup_assignment, expected);
        } else {
            followup_baseline = Some(followup_assignment);
        }
    }
    assert_eq!(codex_leads.len(), 3, "Codex Lead must reflect all three modes");
    assert_eq!(claude_leads.len(), 3, "Claude Lead must reflect all three modes");
    assert_eq!(agy_leads.len(), 3, "Antigravity Lead must reflect all three modes");
    assert_eq!(opencode_leads.len(), 3, "OpenCode Lead must reflect all three modes");
    assert_eq!(opencode_members.len(), 1, "OpenCode member must be unaffected");
    assert!(
        !opencode_members
            .iter()
            .next()
            .unwrap()
            .contains("Lead user-facing communication")
    );
}
