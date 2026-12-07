use super::lifecycle::{finish_quality, lifecycle_call};
use super::*;
fn fixture() -> (tempfile::TempDir, App, String) {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    std::fs::write(project.join("checks.py"), "assert True\n").unwrap();
    std::fs::write(
        project.join("project.json"),
        "/usr/bin/python3 -I -B checks.py\n",
    )
    .unwrap();
    let mut s =
        crate::Store::open(&dir.path().join("state.db"), project.to_str().unwrap()).unwrap();
    s.set_trust(project.to_str().unwrap(), true).unwrap();
    s.register_codex(crate::tasks::digest(
        &std::fs::read("/usr/bin/true").unwrap(),
    ))
    .unwrap();
    s.create_change(&crate::lifecycle::CreateChange {
        api: deck2_shared::API,
        id: "operation-change".into(),
        session: s.session.clone(),
        intent: "Implement checks".into(),
        acceptance: "Check actual behavior".into(),
        scope: vec!["checks.py".into()],
        check: "checks.py".into(),
        command_source: "project.json".into(),
        artifact_permission: true,
    })
    .unwrap();
    let mut r = s
        .admit(&deck2_shared::ScopedSubmit {
            attachments: Vec::new(),
            api: deck2_shared::API,
            id: "lead-command".into(),
            prompt: "Implement".into(),
            mode: Mode::Developer,
            session: s.session.clone(),
            queue: false,
            fresh: true,
        })
        .unwrap();
    r.phase = Phase::Running;
    r.generation = "generation".into();
    r.thread = Some("lead-thread".into());
    r.turn = Some("lead-turn".into());
    s.save(&mut r).unwrap();
    let app = App::new(
        s,
        "127.0.0.1:1234".into(),
        PathBuf::from("/usr/bin/true"),
        Some("Fake-effect fixture".into()),
        "admin".into(),
        "recovery".into(),
    );
    (dir, app, r.id)
}
#[tokio::test]
async fn duplicate_artifact_lost_ack_and_foreign_calls_never_replay() {
    let (_dir, app, id) = fixture();
    let (_tx, mut rx) = watch::channel(false);
    let op:crate::lifecycle::Operation=serde_json::from_value(json!({"action":"artifact","revision":1,"artifact":"review.md","body":"Exact review receipt\\n"})).unwrap();
    let first = lifecycle_call(&app, &id, "stable-call", &op, "generation", &mut rx)
        .await
        .unwrap();
    assert_eq!(
        first,
        lifecycle_call(&app, &id, "stable-call", &op, "generation", &mut rx)
            .await
            .unwrap()
    );
    let path = Path::new(&app.project).join("openspec/changes/operation-change/review.md");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), op.body);
    let mut changed = op.clone();
    changed.body = "Different content".into();
    assert!(
        lifecycle_call(&app, &id, "stable-call", &changed, "generation", &mut rx)
            .await
            .is_err()
    );
    assert!(
        lifecycle_call(&app, &id, "foreign", &op, "foreign-generation", &mut rx)
            .await
            .is_err()
    );
    let session = app.receipt(&id).unwrap().session;
    let mut c = app.store.lock().unwrap().change_for(&session).unwrap();
    let pending = crate::tasks::digest(format!("{id}:lost-ack").as_bytes());
    c.calls.insert(
        pending,
        crate::lifecycle::CallReceipt {
            payload: serde_json::to_string(&changed).unwrap(),
            result: None,
        },
    );
    app.store.lock().unwrap().save_change(&c).unwrap();
    let unknown = lifecycle_call(&app, &id, "lost-ack", &changed, "generation", &mut rx)
        .await
        .unwrap();
    assert_eq!(unknown["state"], "recovery_required");
    assert_eq!(std::fs::read_to_string(path).unwrap(), op.body);
}
#[tokio::test]
async fn lifecycle_storage_failure_stops_effect_release_and_dispatch() {
    let (_dir, app, id) = fixture();
    let (_tx, mut rx) = watch::channel(false);
    app.store.lock().unwrap().conn.execute_batch("CREATE TRIGGER fail_change BEFORE UPDATE ON changes BEGIN SELECT RAISE(ABORT,'injected persistence failure'); END;").unwrap();
    let op:crate::lifecycle::Operation=serde_json::from_value(json!({"action":"artifact","revision":1,"artifact":"working-brief.md","body":"Must not publish"})).unwrap();
    assert!(
        lifecycle_call(&app, &id, "write-call", &op, "generation", &mut rx)
            .await
            .is_err()
    );
    assert!(!app.persistence_available());
    assert!(!Path::new(&app.project).join("openspec").exists());
}
#[tokio::test]
async fn quality_model_completion_never_releases_project_before_cleanup() {
    use crate::lifecycle::*;
    for cancelled in [false, true] {
        for failed in [false, true] {
            let (_dir, app, id) = fixture();
            let r = app.receipt(&id).unwrap();
            let mut c = app.store.lock().unwrap().change_for(&r.session).unwrap();
            let candidate = app.store.lock().unwrap().candidate(&c, "native").unwrap();
            c.reviews.push(Review {
                native_pid: Some(99),
                runner: "codex 0.166.0".into(),
                requested_model: "gpt-6.1-sol".into(),
                prompt: String::new(),
                definitions: vec![],
                id: "review-attempt".into(),
                root: id.clone(),
                parent_attempt: r.attempt.clone(),
                generation: r.generation.clone(),
                candidate,
                snapshot: "/snapshot".into(),
                owner: "quality".into(),
                phase: "checking".into(),
                native_session: Some("quality-thread".into()),
                native_turn: Some("quality-turn".into()),
                model: Some("gpt-6.1-sol".into()),
                delivery: quality_instructions(),
                commands: vec![],
                report: "Immutable model report".into(),
                report_digest: crate::tasks::digest(b"Immutable model report"),
                treatment: None,
                treatment_authority: None,
                accepted_ms: 1,
                settled_ms: None,
                verdict: None,
            });
            app.store.lock().unwrap().save_change(&c).unwrap();
            // Model output is available while the process cleanup boundary is held.
            app.change(&id, |r| {
                r.phase = Phase::Completed;
                r.cancel_requested = cancelled;
            })
            .unwrap();
            let queued = {
                let mut store = app.store.lock().unwrap();
                let session = store.session.clone();
                let command = deck2_shared::ScopedSubmit {
                    attachments: Vec::new(),
                    api: deck2_shared::API,
                    id: "next-command".into(),
                    prompt: "Next".into(),
                    mode: Mode::Developer,
                    session,
                    queue: false,
                    fresh: true,
                };
                assert!(store.admit(&command).is_err());
                let queued = deck2_shared::ScopedSubmit {
                    attachments: Vec::new(),
                    queue: true,
                    ..command
                };
                store.admit(&queued).unwrap();
                store.pause_queue(false).unwrap();
                assert!(store.claim_next().unwrap().is_none());
                queued
            };
            let mut expected = c.clone();
            finish_quality(
                &app,
                &id,
                &mut c,
                &mut expected,
                &Ok(()),
                &if failed {
                    Err("Delayed cleanup failed".into())
                } else {
                    Ok(())
                },
            )
            .unwrap();
            assert!(
                app.store
                    .lock()
                    .unwrap()
                    .change_for(&r.session)
                    .unwrap()
                    .roots
                    .contains(&queued.id),
                "review settlement erased admitted developer ownership"
            );
            assert_eq!(c.reviews[0].report, "Immutable model report");
            assert_eq!(
                c.reviews[0].phase,
                if failed {
                    "uncertain"
                } else if cancelled {
                    "cancelled"
                } else {
                    "settled"
                }
            );
            let mut store = app.store.lock().unwrap();
            assert_eq!(store.tasks_unsettled().unwrap(), failed);
            let next = store.claim_next().unwrap();
            assert_eq!(next.is_none(), failed);
            if let Some(next) = next {
                assert_eq!(next.id, queued.id);
            }
        }
    }
}
#[tokio::test]
async fn unsupported_or_self_certified_verification_cannot_complete_change() {
    let (_dir, app, id) = fixture();
    let (_tx, mut rx) = watch::channel(false);
    assert!(
        serde_json::from_value::<crate::lifecycle::Operation>(
            json!({"action":"complete","revision":1,"exit_code":0,"approved":true})
        )
        .is_err()
    );
    let op: crate::lifecycle::Operation =
        serde_json::from_value(json!({"action":"complete","revision":1})).unwrap();
    let result = lifecycle_call(&app, &id, "complete-call", &op, "generation", &mut rx)
        .await
        .unwrap();
    assert_eq!(result["completion"], "incomplete");
    assert!(!result["gaps"].as_array().unwrap().is_empty());
}
