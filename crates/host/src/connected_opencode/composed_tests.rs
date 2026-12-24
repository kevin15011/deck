use super::*;
use crate::{Store, server::App};
use deck2_shared::{API, Phase};
use std::{os::unix::fs::PermissionsExt, path::PathBuf};

// The provider never confirmed the result. The durable history must keep
// that fact while a confirmed-dead server must release the execution slot.
fn assert_unknown_outcome_and_released_slot(store: &Store, id: &str) {
    let receipt = store.get(id).unwrap().unwrap();
    assert_eq!(receipt.phase, Phase::Failed);
    assert!(receipt.dispatch_ms.is_some());
    let pid = i32::try_from(receipt.native_pid.unwrap()).unwrap();
    assert!(pid > 1 && crate::claude::process_group_stopped(pid));
    let phases: Vec<String> = store
        .conn
        .prepare(
            "SELECT json_extract(body,'$.phase') FROM session_events
         WHERE kind LIKE 'receipt:%' AND attempt=?1 AND json_extract(body,'$.receiptId')=?2 ORDER BY seq",
        )
        .unwrap()
        .query_map(rusqlite::params![receipt.attempt, id], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(phases.iter().any(|phase| phase == "uncertain"));
    assert_eq!(phases.last().map(String::as_str), Some("failed"));
    assert!(store.pending_receipts().unwrap().iter().all(|r| r.id != id));
}

// Preserve only synthetic request traces; no native configuration/passwords.
fn preserve_witness(root: &std::path::Path, name: &str) {
    let Some(target) = std::env::var_os("DECK2_OPENCODE_EVIDENCE_DIR") else {
        return;
    };
    let target = PathBuf::from(target).join(name);
    std::fs::create_dir_all(&target).unwrap();
    for file in [
        "opencode-wire",
        "wire",
        "native-protocol",
        "dispatch-count",
        "abort-child-pid",
        "fixture-stderr",
        "fixture-stages",
    ] {
        let source = root.join(file);
        if source.is_file() {
            std::fs::copy(source, target.join(file)).unwrap();
        }
    }
}

// Protects OPENCODE-01/02/05 at default production composition over ACP stdio.
// The native process is the only fake; the real Store, MCP and selected dispatch execute.
#[tokio::test]
async fn ordinary_catalog_execution_and_restart_with_codex_absent() {
    let name = "connected_opencode::composed_tests::ordinary_catalog_execution_and_restart_with_codex_absent";
    if std::env::var_os("DECK2_OPENCODE_COMPOSED_CHILD").is_none() {
        let d = tempfile::tempdir().unwrap();
        let binary = d.path().join("opencode");
        std::fs::write(
            &binary,
            include_str!("../../tests/fake_connected_opencode.py"),
        )
        .unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let shims = d.path().join("shims");
        let native = d.path().join("config/opencode");
        std::fs::create_dir(&shims).unwrap();
        std::fs::create_dir_all(native.join("deck")).unwrap();
        std::fs::write(native.join("deck/manifest.json"), b"malformed legacy metadata").unwrap();
        let legacy_config = d.path().join("config/deck");
        std::fs::create_dir(&legacy_config).unwrap();
        std::fs::write(legacy_config.join("opencode.json"), "malformed legacy override").unwrap();
        let legacy = native.join("opencode.json");
        let profile = json!({"mcp":{
            "deck":{"type":"local","command":["deck","broken"]},
            "personal":{"type":"local","command":["/usr/bin/true"]}
        },"plugin":["file:///missing/deck/plugins/deck-model-variants.js"],
            "agent":{"deck-lead":{"prompt":"{file:prompts/deck-team/deck-lead.md}"}}
        });
        std::fs::write(&legacy, profile.to_string()).unwrap();
        std::fs::create_dir_all(d.path().join("managed")).unwrap();
        std::fs::write(d.path().join("managed/opencode.json"), r#"{"permissions":[{"action":"shell","resource":"git log --oneline","effect":"ask"},{"action":"shell","resource":"cargo test --lib","effect":"ask"}]}"#).unwrap();
        let shim = shims.join("opencode");
        std::fs::write(&shim, "#!/bin/sh\nexec deck runner-launch opencode \"$@\"\n").unwrap();
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o700)).unwrap();
        let search = std::env::join_paths(
            [shims, d.path().into()].into_iter().chain(std::env::split_paths(
                &std::env::var_os("PATH").unwrap_or_default(),
            )),
        )
        .unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture", "--test-threads=1"])
            .env("DECK2_OPENCODE_COMPOSED_CHILD", d.path())
            .env_remove("DECK2_OPENCODE")
            .env("PATH", search)
            .env("DECK2_TEST_EXPECT_ISOLATED_PROFILE", d.path().join("config"))
            .env("HOME", d.path())
            .env("CODEX_HOME", d.path().join("codex-home"))
            .env("XDG_CONFIG_HOME", d.path().join("config"))
            .env("XDG_DATA_HOME", d.path().join("data"))
            .env("OPENCODE_CONFIG_DIR", &legacy_config)
            .env("OPENCODE_CONFIG", legacy_config.join("opencode.json"))
            .env_remove("OPENCODE_CONFIG_CONTENT")
            .env_remove("OPENCODE_DB")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(std::fs::read_to_string(legacy).unwrap(), profile.to_string());
        preserve_witness(d.path(), "mixed-and-restart");
        return;
    }
    let dir = PathBuf::from(std::env::var_os("DECK2_OPENCODE_COMPOSED_CHILD").unwrap());
    let project = dir.to_str().unwrap();
    let path = dir.join("state.db");
    let app = App::new(
        Store::open(&path, project).unwrap(),
        "127.0.0.1:32123".into(),
        dir.join("missing-codex"),
        Some("Codex absent".into()),
        "admin".into(),
        "recover".into(),
    );
    *app.native_role_root.lock().unwrap() = dir.join("missing-codex-role");
    let data = crate::session_contract::model_data(&app).await.unwrap();
    assert_eq!(data["runners"][0]["available"], false);
    assert_eq!(data["runners"][1]["available"], true, "{data}");
    let assignments = serde_json::from_value(json!({
        "lead": {"runnerId": "opencode", "modelId": "a/model/revision", "thinking": "off"},
        "apply-deep": {"runnerId": "opencode", "modelId": "b/model/revision", "thinking": "off"}
    }))
    .unwrap();
    let members = crate::session_contract::creation_members(&app, &assignments)
        .await
        .unwrap();
    let c = serde_json::from_value(
        json!({"api":API,"id":"opencode-composed-session","title":"Fixture","members":members}),
    )
    .unwrap();
    app.store.lock().unwrap().create_session(&c).unwrap();
    // Protects: the second request is retained while the first owns the
    // session. It is dispatched exactly once on the same native thread.
    let enqueue = |id: &str, prompt: &str, queue: bool| {
        serde_json::from_value::<deck2_shared::ScopedSubmit>(json!({
            "api":API, "id":id, "session":"opencode-composed-session",
            "mode":"session_v1", "prompt":prompt, "queue":queue, "fresh":false
        })).unwrap()
    };
    {
        let mut store = app.store.lock().unwrap();
        store.admit(&enqueue("opencode-first-command", "Remember fixture", false)).unwrap();
        let next = store.admit(&enqueue("opencode-second-command", "Continue fixture", true)).unwrap();
        assert_eq!(next.phase, Phase::Queued);
        assert!(store.claim_next().unwrap().is_none());
    }
    for id in ["opencode-first-command", "opencode-second-command"] {
        if id == "opencode-first-command" {
            let (_tx, rx) = tokio::sync::watch::channel(false);
            crate::native::run(app.clone(), id.into(), dir.join("missing-codex"), rx).await;
        } else {
            tokio::time::timeout(Duration::from_secs(10), async {
                while app.receipt(id).unwrap().phase.active() || app.receipt(id).unwrap().phase == Phase::Queued {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }).await.unwrap();
        }
        let r = app.receipt(id).unwrap();
        assert_eq!(r.phase, Phase::Completed, "{}", r.detail);
        assert_eq!(r.text, "Connected OpenCode a/model/revision");
        assert_eq!(r.message_times.last().and_then(|m| m.kind.as_ref()), Some(&deck2_shared::MessageKind::Answer));
        assert!(
            r.runner.starts_with("opencode "),
            "Receipt runner must match immutable native admission: {}",
            r.runner
        );
    }
    // Protects tool rendezvous cleanup on a real production startup failure.
    // The ACP adapter forwards only enabled servers. Supply an isolated
    // executable instead of relying on a developer's installed tools.
    let cbm = dir.join(".local/bin/codebase-memory-mcp");
    std::fs::create_dir_all(cbm.parent().unwrap()).unwrap();
    std::fs::write(&cbm, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&cbm, std::fs::Permissions::from_mode(0o700)).unwrap();
    app.store.lock().unwrap().set_trust(project, true).unwrap();
    std::fs::write(dir.join("fail-start"), "").unwrap();
    let command = serde_json::from_value(json!({
        "api": API, "id": "opencode-start-failure", "session": "opencode-composed-session",
        "prompt": "fixture", "mode": "session_v1", "fresh": false
    }))
    .unwrap();
    app.store.lock().unwrap().admit(&command).unwrap();
    let (_tx, rx) = tokio::sync::watch::channel(false);
    crate::native::run(
        app.clone(),
        "opencode-start-failure".into(),
        dir.join("missing-codex"),
        rx,
    )
    .await;
    assert_eq!(
        app.receipt("opencode-start-failure").unwrap().phase,
        Phase::Failed
    );
    let runtime_path =
        PathBuf::from(std::fs::read_to_string(dir.join("failed-tool-runtime")).unwrap());
    assert!(
        runtime_path.starts_with("/tmp")
            && runtime_path
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("d2oc-tool-")
    );
    assert!(
        !runtime_path.exists(),
        "failed OpenCode startup leaked {}",
        runtime_path.display()
    );
    std::fs::remove_file(dir.join("fail-start")).unwrap();

    // Protects: a provider silently returning build mode must receive no input.
    std::fs::write(dir.join("wrong-mode"), "").unwrap();
    let mismatch = serde_json::from_value(json!({
        "api":API, "id":"opencode-mode-failure", "session":"opencode-composed-session",
        "prompt":"Never dispatch", "mode":"session_v1", "fresh":false
    })).unwrap();
    app.store.lock().unwrap().admit(&mismatch).unwrap();
    let (_tx, rx) = tokio::sync::watch::channel(false);
    crate::native::run(app.clone(), "opencode-mode-failure".into(), dir.join("missing-codex"), rx).await;
    assert_eq!(app.receipt("opencode-mode-failure").unwrap().phase, Phase::Failed);
    std::fs::remove_file(dir.join("wrong-mode")).unwrap();

    let wire = std::fs::read_to_string(dir.join("opencode-wire")).unwrap();
    let calls = wire
        .lines()
        .map(|s| serde_json::from_str::<Value>(s).unwrap())
        .collect::<Vec<_>>();
    let prompts = calls
        .iter()
        .filter(|v| v["method"] == "session/prompt")
        .collect::<Vec<_>>();
    assert_eq!(prompts.len(), 2);
    assert!(prompts.iter().all(|v| v["mode"] == "lead"));
    assert_eq!(prompts[0]["model"], "a/model/revision");
    assert_eq!(prompts[0]["sessionId"], prompts[1]["sessionId"]);
    assert!(calls.iter().any(|v| v["method"] == "session/new"));
    assert!(calls.iter().any(|v| v["method"] == "session/resume"));
    assert!(calls.iter().any(|v| {
        v["method"] == "session/set_config_option"
            && v["configId"] == "model"
            && v["value"] == "a/model/revision"
    }));
    assert!(calls
        .iter()
        .filter(|v| v.get("mcp").is_some())
        .all(|v| v["mcp"]["result"]["isError"] != true));

    let sibling = crate::external_path::external_tempdir();
    std::fs::write(sibling.path().join("readme"), "fixture").unwrap();
    std::fs::write(
        dir.join("external-file"),
        sibling
            .path()
            .canonicalize()
            .unwrap()
            .join("readme")
            .to_str()
            .unwrap(),
    )
    .unwrap();
    app.store.lock().unwrap().set_trust(project, true).unwrap();

    let assert_intrinsic = |decision: &deck2_shared::Decision| {
        assert_ne!(decision.state, deck2_shared::DecisionState::Pending);
        assert_eq!(decision.resolution.as_ref().unwrap().response, deck2_shared::DecisionResponse::AllowOnce);
        let native = decision.native.as_ref().unwrap();
        assert!(native.identity.is_none() && native.permission.is_none() && native.always_note.is_none());
        assert!(matches!(native.resolution_provenance, Some(deck2_shared::PermissionProvenance::Intrinsic)));
    };
    // ACP permission replies never promote session consent to allow_always.
    for (id, prompt, response, expected_option) in [
        (
            "opencode-location",
            "NATIVE_PERMISSION LOCATION_BATCH",
            None,
            "once",
        ),
        (
            "opencode-location-private",
            "NATIVE_PERMISSION LOCATION_PRIVATE",
            None,
            "reject",
        ),
        (
            "opencode-deny-command",
            "NATIVE_PERMISSION NATIVE_DENY",
            None,
            "reject",
        ),
        (
            "opencode-session-command",
            "NATIVE_PERMISSION",
            Some(deck2_shared::DecisionResponse::AllowOnce),
            "once",
        ),
        (
            "opencode-intrinsic-search",
            "SHELL_CMD grep -i -A 40 old src/*.rs --include=*.rs | head",
            None,
            "once",
        ),
        (
            "opencode-first-search",
            "SHELL_CMD git diff --stat | head -100",
            Some(deck2_shared::DecisionResponse::AllowSession),
            "once",
        ),
        (
            "opencode-explicit-git", "SHELL_CMD git log --oneline",
            Some(deck2_shared::DecisionResponse::AllowOnce), "once",
        ),
        (
            "opencode-first-test", "SHELL_CMD cargo test",
            Some(deck2_shared::DecisionResponse::AllowSession), "once",
        ),
        (
            "opencode-explicit-cargo", "SHELL_CMD cargo test --lib",
            Some(deck2_shared::DecisionResponse::AllowOnce), "once",
        ),
        (
            "opencode-later-search",
            "SHELL_CMD git branch --show-current && git status | head -30",
            None,
            "once",
        ),
    ] {
        let command = serde_json::from_value(json!({
            "api": API, "id": id, "session": "opencode-composed-session",
            "prompt": prompt, "mode": "session_v1", "fresh": false
        }))
        .unwrap();
        app.store.lock().unwrap().admit(&command).unwrap();
        let (_tx, rx) = tokio::sync::watch::channel(false);
        let running = tokio::spawn(crate::native::run(
            app.clone(),
            id.into(),
            dir.join("missing-codex"),
            rx,
        ));
        tokio::time::timeout(Duration::from_secs(25), async {
            loop {
                let r = app.receipt(id).unwrap();
                if let Some(d) = r
                    .decisions
                    .iter()
                    .find(|d| d.state == deck2_shared::DecisionState::Pending)
                {
                    let response = response
                        .clone()
                        .expect("Native denial must never request user permission");
                    assert!(
                        app.store
                            .lock()
                            .unwrap()
                            .resolve(
                                &d.id,
                                &deck2_shared::Resolve {
                                    api: API,
                                    command_id: format!("always-refused-{id}"),
                                    expected_revision: d.revision,
                                    response: deck2_shared::DecisionResponse::AllowAlways,
                                },
                            )
                            .is_err(),
                        "ACP permissions must reject AllowAlways"
                    );
                    if id.starts_with("opencode-explicit-") {
                        let n = d.native.as_ref().unwrap();
                        assert!(n.identity.is_none() && n.permission.is_none());
                        let mut store = app.store.lock().unwrap();
                        store.reconsider_permission(id, &d.id).unwrap();
                        assert!(!store.session_grant(d).unwrap());
                        let mut stale = d.clone();
                        stale.native.as_mut().unwrap().resolution_provenance =
                            Some(deck2_shared::PermissionProvenance::ReusedGrant { source_decision: "stale".into() });
                        assert!(!store.permission_current(&stale).unwrap());
                        assert_eq!(store.get(id).unwrap().unwrap().decisions[0].state, deck2_shared::DecisionState::Pending);
                    }
                    let family = id.starts_with("opencode-first-").then(|| {
                        d.native.as_ref().unwrap().permission.as_ref().unwrap()
                            .options.iter().find(|o| o.kind == "command_family")
                            .expect("the user can allow git.inspect").id.as_str()
                    });
                    app.store
                        .lock()
                        .unwrap()
                        .resolve_scope(
                            &d.id,
                            &deck2_shared::Resolve {
                                api: API,
                                command_id: format!("reply-{id}"),
                                expected_revision: d.revision,
                                response,
                            },
                            family,
                        )
                        .unwrap();
                    break;
                }
                if r.phase == Phase::Completed {
                    assert!(response.is_none());
                    break;
                }
                if matches!(r.phase, Phase::Failed | Phase::Uncertain) {
                    panic!("{}", r.detail);
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            running.await.unwrap();
        })
        .await
        .unwrap();
        assert_eq!(app.receipt(id).unwrap().phase, Phase::Completed);
        let wire = std::fs::read_to_string(dir.join("opencode-wire")).unwrap();
        let delivered = wire
            .lines()
            .filter_map(|s| serde_json::from_str::<Value>(s).ok())
            .rfind(|v| v.get("delivered").is_some())
            .unwrap();
        assert_eq!(
            delivered["delivered"]["outcome"]["optionId"],
            expected_option
        );
        if id == "opencode-intrinsic-search" {
            assert_intrinsic(&app.receipt(id).unwrap().decisions[0]);
        }
        if id == "opencode-later-search" {
            let r = app.receipt(id).unwrap();
            assert!(matches!(r.decisions[0].native.as_ref().unwrap().resolution_provenance,
                Some(deck2_shared::PermissionProvenance::ReusedGrant { .. })));
        }
        if id.starts_with("opencode-location") {
            // Both automatic replies must be auditable without creating a reusable grant.
            let receipt = app.store.lock().unwrap().get(id).unwrap().unwrap();
            // A batch crossing the interactive quota must retain every one-shot reply.
            let expected_count = if id == "opencode-location" { 65 } else { 1 };
            assert_eq!(receipt.decisions.len(), expected_count, "{id} lost a location decision");
            for decision in &receipt.decisions {
                execution::validate_approval(decision).unwrap();
                assert_eq!(decision.state, deck2_shared::DecisionState::Settled);
                assert!(decision.delivered_ms.is_some());
                assert!(decision.native.as_ref().unwrap().identity.is_none());
                assert_eq!(
                    decision.resolution.as_ref().unwrap().response,
                    if expected_option == "once" {
                        deck2_shared::DecisionResponse::AllowOnce
                    } else {
                        deck2_shared::DecisionResponse::Deny
                    }
                );
            }
        }
    }

    // Lead changes clear only the execution generation, never the history.
    let before = app
        .store
        .lock()
        .unwrap()
        .session_by_id("opencode-composed-session")
        .unwrap();
    let next = app
        .store
        .lock()
        .unwrap()
        .assign_member(
            &before.id,
            "lead",
            serde_json::from_value(
                json!({"runnerId":"opencode","modelId":"b/model/revision","thinking":"off"}),
            )
            .unwrap(),
            before.contract.unwrap().revision,
        )
        .unwrap();
    assert!(next.native.is_none());
    let command = serde_json::from_value(json!({
        "api": API, "id": "opencode-reassigned-command", "session": next.id,
        "prompt": "New selection", "mode": "session_v1", "fresh": false
    }))
    .unwrap();
    app.store.lock().unwrap().admit(&command).unwrap();
    let (_tx, rx) = tokio::sync::watch::channel(false);
    crate::native::run(
        app.clone(),
        "opencode-reassigned-command".into(),
        dir.join("missing-codex"),
        rx,
    )
    .await;
    assert_eq!(
        app.receipt("opencode-reassigned-command").unwrap().phase,
        Phase::Completed
    );
    let wire = std::fs::read_to_string(dir.join("opencode-wire")).unwrap();
    let calls = wire
        .lines()
        .map(|s| serde_json::from_str::<Value>(s).unwrap())
        .collect::<Vec<_>>();
    let last = calls
        .iter()
        .rfind(|v| v["method"] == "session/prompt")
        .unwrap();
    assert_eq!(last["model"], "b/model/revision");

    // Exercise both directions through actual session MCP delegation and immutable
    // recorded task assignments.
    let codex = dir.join("codex");
    std::fs::write(&codex, include_str!("../../tests/fake_session_native.py")).unwrap();
    std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o700)).unwrap();
    // The inspection endpoint rejects a project rooted in private Deck storage.
    let mixed_state = dir.join("mixed-state");
    std::fs::create_dir(&mixed_state).unwrap();
    let mixed_db = mixed_state.join("mixed.db");
    let mixed = App::new(
        Store::open(&mixed_db, project).unwrap(),
        "127.0.0.1:32124".into(),
        codex.clone(),
        None,
        "admin".into(),
        "recover".into(),
    );
    *mixed.native_role_root.lock().unwrap() = dir.join("missing-codex-role");
    for (session, lead, worker, prompt, role) in [
        (
            "codex-leads-quality",
            "codex",
            "opencode",
            "Delegate fixture quality work",
            "quality",
        ),
        (
            "codex-leads-investigation",
            "codex",
            "opencode",
            "Delegate fixture investigate work",
            "investigate",
        ),
        (
            "codex-leads-opencode",
            "codex",
            "opencode",
            "Delegate fixture apply-deep work",
            "apply-deep",
        ),
        (
            "opencode-leads-codex",
            "opencode",
            "codex",
            "DELEGATE_OPENCODE",
            "apply-deep",
        ),
    ] {
        let assign = |runner: &str| {
            if runner == "codex" {
                json!({"runnerId":runner,"modelId":"gpt-6.1-sol","thinking":"high"})
            } else {
                json!({"runnerId":runner,"modelId":"b/model/revision","thinking":"off"})
            }
        };
        let c = serde_json::from_value(json!({
            "api": API, "id": session, "title": session,
            "members": {"lead": assign(lead), (role): assign(worker)}
        }))
        .unwrap();
        mixed.store.lock().unwrap().create_session(&c).unwrap();
        if worker == "opencode" {
            mixed.store.lock().unwrap().set_trust(project, true).unwrap();
            std::fs::write(dir.join("member-searches"), "").unwrap();
        }
        let command = serde_json::from_value(json!({
            "api": API, "id": format!("input-{session}"), "session": session,
            "prompt": prompt, "mode": "session_v1", "fresh": false
        }))
        .unwrap();
        mixed.store.lock().unwrap().admit(&command).unwrap();
        let (_tx, rx) = tokio::sync::watch::channel(false);
        crate::native::run(mixed.clone(), format!("input-{session}"), codex.clone(), rx).await;
        assert_eq!(
            mixed.receipt(&format!("input-{session}")).unwrap().phase,
            Phase::Completed,
            "{}",
            mixed.receipt(&format!("input-{session}")).unwrap().detail
        );
        tokio::time::timeout(Duration::from_secs(35), async {
            loop {
                let tasks = mixed.store.lock().unwrap().tasks().unwrap();
                let selected = tasks.iter().find(|t| t.session == session);
                if let Some(t) = selected {
                    let a = &t.attempts[0];
                    if worker == "opencode" {
                        let r = mixed.receipt(&format!("input-{session}")).unwrap();
                        let mut count = 0;
                        for request in r.decisions.iter().filter(|d| d.task.as_ref() == Some(&t.id)) {
                            assert_intrinsic(request);
                            count += 1;
                        }
                        if a.phase == Phase::Completed {
                            assert_eq!(count, 3);
                        }
                    }
                    assert_eq!(
                        a.configuration
                            .as_ref()
                            .unwrap()
                            .session_contract
                            .as_ref()
                            .unwrap()
                            .members[role]
                            .runner_id,
                        worker
                    );
                    if a.phase == Phase::Completed {
                        break;
                    }
                    if matches!(a.phase, Phase::Uncertain | Phase::Failed) {
                        panic!("{}", a.detail);
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(35), async {
            loop {
                if mixed
                    .store
                    .lock()
                    .unwrap()
                    .all()
                    .unwrap()
                    .iter()
                    .all(|r| !r.phase.active() && r.phase != Phase::Queued)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        if matches!(role, "investigate" | "quality") {
            continue;
        }
        let task = mixed
            .store
            .lock()
            .unwrap()
            .tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.session == session)
            .unwrap();
        let before = mixed.store.lock().unwrap().session_by_id(session).unwrap();
        mixed
            .store
            .lock()
            .unwrap()
            .assign_member(
                session,
                "apply-deep",
                serde_json::from_value(assign(lead)).unwrap(),
                before.contract.unwrap().revision,
            )
            .unwrap();
        let command = serde_json::from_value(json!({
            "api": API, "id": format!("continue-{session}"), "session": session,
            "prompt": format!("CONTINUE_MIXED {}", task.id), "mode": "session_v1", "fresh": false
        }))
        .unwrap();
        mixed.store.lock().unwrap().admit(&command).unwrap();
        let (_tx, rx) = tokio::sync::watch::channel(false);
        crate::native::run(
            mixed.clone(),
            format!("continue-{session}"),
            codex.clone(),
            rx,
        )
        .await;
        assert_eq!(
            mixed.receipt(&format!("continue-{session}")).unwrap().phase,
            Phase::Completed
        );
        tokio::time::timeout(Duration::from_secs(35), async {
            loop {
                let t = mixed.store.lock().unwrap().task(&task.id).unwrap();
                if let Some(a) = t.attempts.get(1) {
                    assert_eq!(
                        a.configuration
                            .as_ref()
                            .unwrap()
                            .session_contract
                            .as_ref()
                            .unwrap()
                            .members[role]
                            .runner_id,
                        worker
                    );
                    assert!(a.provenance.runner.starts_with(worker));
                    if a.phase == Phase::Completed {
                        assert_eq!(a.report.as_ref().unwrap().attempt, a.id);
                        break;
                    }
                    if matches!(a.phase, Phase::Failed | Phase::Uncertain) {
                        panic!("{}", a.detail);
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(35), async {
            loop {
                if mixed
                    .store
                    .lock()
                    .unwrap()
                    .all()
                    .unwrap()
                    .iter()
                    .all(|r| !r.phase.active() && r.phase != Phase::Queued)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            mixed
                .store
                .lock()
                .unwrap()
                .tasks()
                .unwrap()
                .iter()
                .filter(|t| t.session == session)
                .count(),
            1
        );
    }
    drop(mixed);
    Store::open(&mixed_db, project).unwrap();

    let command = serde_json::from_value(json!({
        "api": API, "id": "opencode-lost-ack-command", "session": next.id,
        "prompt": "LOST_ACK", "mode": "session_v1", "fresh": false
    }))
    .unwrap();
    app.store.lock().unwrap().admit(&command).unwrap();
    let queued = enqueue("opencode-restart-next", "After restart fixture", true);
    assert_eq!(app.store.lock().unwrap().admit(&queued).unwrap().phase, Phase::Queued);
    let (_tx, rx) = tokio::sync::watch::channel(false);
    let active = tokio::spawn(crate::native::run(
        app.clone(), "opencode-lost-ack-command".into(), dir.join("missing-codex"), rx,
    ));
    tokio::time::timeout(Duration::from_secs(10), async {
        while !dir.join("ack-pending").exists() {
            assert!(!active.is_finished());
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    // Stop the old host from picking up the queue during shutdown.
    app.shutdown_requested.store(true, std::sync::atomic::Ordering::SeqCst);
    std::fs::write(dir.join("release-ack"), "").unwrap();
    active.await.unwrap();
    // The old host cannot settle the outcome while its queue is shutting down.
    assert_eq!(app.receipt("opencode-lost-ack-command").unwrap().phase, Phase::Uncertain);
    drop(app);
    let store = Store::open(&path, project).unwrap();
    assert_eq!(store.all().unwrap().len(), 17);
    assert_intrinsic(&store.get("opencode-intrinsic-search").unwrap().unwrap().decisions[0]);
    for id in ["opencode-first-search", "opencode-later-search"] {
        assert_eq!(store.get(id).unwrap().unwrap().phase, Phase::Completed);
    }
    assert_eq!(store.get("opencode-lost-ack-command").unwrap().unwrap().phase, Phase::Uncertain);
    assert_eq!(
        store
            .session_by_id("opencode-composed-session")
            .unwrap()
            .native
            .unwrap()
            .runner,
        Some(deck2_shared::NativeRunner::Opencode)
    );
    let prior = store.get("opencode-lost-ack-command").unwrap().unwrap();
    let reopened = App::new(store, "127.0.0.1:32123".into(), dir.join("missing-codex"),
        Some("Codex absent".into()), "admin".into(), "recover".into());
    assert_eq!(reopened.receipt(&queued.id).unwrap().phase, Phase::Queued);
    let before = std::fs::read_to_string(dir.join("opencode-wire")).unwrap();
    reopened.pump_queue();
    reopened.pump_queue();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let next = reopened.receipt(&queued.id).unwrap();
            if next.phase != Phase::Queued && !next.phase.active() {
                assert_eq!(next.phase, Phase::Completed, "{}", next.detail);
                assert_eq!(next.thread, prior.thread);
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    let after = std::fs::read_to_string(dir.join("opencode-wire")).unwrap();
    assert_eq!(after[before.len()..].lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|v| v["method"] == "session/prompt").count(), 1);
    assert_unknown_outcome_and_released_slot(&reopened.store.lock().unwrap(), "opencode-lost-ack-command");

}

// OPENCODE-05: a lost cancel acknowledgment cannot release the storage lease
// while an owned descendant is alive.
#[tokio::test]
async fn abort_drains_descendants_before_releasing_storage() {
    const NAME: &str =
        "connected_opencode::composed_tests::abort_drains_descendants_before_releasing_storage";
    if std::env::var_os("DECK2_ABORT_CHILD").is_none() {
        let d = tempfile::tempdir().unwrap();
        let binary = d.path().join("opencode");
        std::fs::write(
            &binary,
            include_str!("../../tests/fake_connected_opencode.py"),
        )
        .unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--test-threads=1", "--nocapture"])
            .env("DECK2_ABORT_CHILD", d.path())
            .env("DECK2_OPENCODE", binary)
            .env("HOME", d.path())
            .env("CODEX_HOME", d.path().join("native"))
            .env("XDG_CONFIG_HOME", d.path().join("config"))
            .env("XDG_DATA_HOME", d.path().join("data"))
            .env_remove("OPENCODE_CONFIG_DIR")
            .env_remove("OPENCODE_CONFIG")
            .env_remove("OPENCODE_CONFIG_CONTENT")
            .env_remove("OPENCODE_DB")
            .output()
            .unwrap();
        preserve_witness(d.path(), "hanging-abort");
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }
    let d = PathBuf::from(std::env::var_os("DECK2_ABORT_CHILD").unwrap());
    let project = d.to_str().unwrap();
    let db = d.join("state.db");
    let app = App::new(
        Store::open(&db, project).unwrap(),
        "127.0.0.1:32126".into(),
        d.join("missing-codex"),
        Some("Codex absent".into()),
        "admin".into(),
        "recover".into(),
    );
    let session = serde_json::from_value(json!({
        "api": API, "id": "abort-owned-session", "title": "Abort",
        "members": {"lead": {"runnerId": "opencode", "modelId": "a/model/revision"}}
    }))
    .unwrap();
    app.store.lock().unwrap().create_session(&session).unwrap();
    let command = serde_json::from_value(json!({
        "api": API, "id": "abort-owned-command", "session": "abort-owned-session",
        "mode": "session_v1", "prompt": "HANG_ABORT", "fresh": false
    }))
    .unwrap();
    app.store.lock().unwrap().admit(&command).unwrap();
    let (cancel, rx) = tokio::sync::watch::channel(false);
    let mut running = tokio::spawn(crate::native::run(
        app.clone(),
        "abort-owned-command".into(),
        d.join("missing-codex"),
        rx,
    ));
    let readiness = tokio::time::timeout(Duration::from_secs(15), async {
        while !d.join("abort-child-pid").exists() {
            if running.is_finished() {
                return Err("native attempt ended before descendant readiness");
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        Ok(())
    })
    .await;
    if !matches!(readiness, Ok(Ok(()))) {
        let receipt = app.receipt("abort-owned-command").unwrap();
        eprintln!(
            "abort fixture readiness: result={readiness:?} task_finished={} phase={:?} detail={} native_pid={:?} native_alive={} stages={} stderr={} wire={}",
            running.is_finished(),
            receipt.phase,
            receipt.detail,
            receipt.native_pid,
            receipt
                .native_pid
                .is_some_and(|pid| unsafe { libc::kill(pid as i32, 0) } == 0),
            std::fs::read_to_string(d.join("fixture-stages")).unwrap_or_default(),
            std::fs::read_to_string(d.join("fixture-stderr")).unwrap_or_default(),
            std::fs::read_to_string(d.join("opencode-wire")).unwrap_or_default()
        );
        let _ = cancel.send(true);
        let settled = tokio::time::timeout(Duration::from_secs(10), &mut running).await;
        panic!("abort fixture did not become ready: settlement={settled:?}");
    }
    let pid = std::fs::read_to_string(d.join("abort-child-pid"))
        .unwrap()
        .parse::<i32>()
        .unwrap();
    app.change("abort-owned-command", |r| r.cancel_requested = true)
        .unwrap();
    cancel.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !d.join("abort-entered").exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let scopes = crate::managed_tools::Directory::open_root(
        &std::env::temp_dir().join(format!("deck2-opencode-scopes-{}", unsafe {
            libc::geteuid()
        })),
    )
    .unwrap();
    let storage = source::storage().unwrap();
    assert!(
        scopes.lock_mode(&storage, true).is_err(),
        "Abort in flight still owns storage"
    );
    assert_eq!(unsafe { libc::kill(pid, 0) }, 0);
    tokio::time::timeout(Duration::from_secs(10), running)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(
        unsafe { libc::kill(pid, 0) },
        0,
        "Owned descendant must be drained before the attempt settles"
    );
    assert!(scopes.lock_mode(&storage, true).is_ok());
    assert_unknown_outcome_and_released_slot(&app.store.lock().unwrap(), "abort-owned-command");
    drop(app);
    let reopened = Store::open(&db, project).unwrap();
    assert_unknown_outcome_and_released_slot(&reopened, "abort-owned-command");
    let wire = std::fs::read_to_string(d.join("opencode-wire")).unwrap();
    assert_eq!(
        wire.lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|v| v["method"] == "session/prompt")
            .count(),
        1,
        "No restart replay"
    );
}

// Protects: cold DB discovery serializes models before debug config, warm turns
// reuse cached version and model probes while still inspecting permissions
// fresh, and cancellation during preflight kills the probe and skips ACP.
#[tokio::test]
async fn opencode_startup_overlaps_preflights_probes_version_once_and_cancels() {
    const NAME: &str = "connected_opencode::composed_tests::opencode_startup_overlaps_preflights_probes_version_once_and_cancels";
    if std::env::var_os("DECK2_PREFLIGHT_CHILD").is_none() {
        let d = tempfile::tempdir().unwrap();
        let binary = d.path().join("opencode");
        let script = r#"#!/usr/bin/env python3
import json, os, pathlib, sys, time
root = pathlib.Path(__file__).parent
log = root / 'probe-log'
def record(name):
    with log.open('a') as f:
        f.write(name + '\n')
if sys.argv[1:] == ['--version']:
    record('version')
    print('2.6.7')
    sys.exit(0)
if sys.argv[1:] == ['models', '--standalone']:
    record('models')
    database = root / 'data/opencode/opencode.db'
    if not database.exists():
        database.parent.mkdir(parents=True, exist_ok=True)
        database.write_text('initialized')
    print('a/model/revision')
    sys.exit(0)
if sys.argv[1:] == ['debug', 'config', '--standalone']:
    record('config')
    if (root / 'cold').exists():
        assert (root / 'data/opencode/opencode.db').is_file()
    if (root / 'hang-config').exists():
        pending = root / 'cancel-config-pid.pending'
        pending.write_text(str(os.getpid()))
        pending.replace(root / 'cancel-config-pid')
        time.sleep(30)
        sys.exit(4)
    print(json.dumps([{'type': 'document', 'info': {'permissions': []}}]))
    sys.exit(0)
assert sys.argv[1:] == ['acp'], sys.argv
record('acp')
mode = 'build'
model = 'a/model/revision'
def send(msg):
    sys.stdout.write(json.dumps(msg) + '\n')
    sys.stdout.flush()
def opts():
    return [
        {'id': 'mode', 'currentValue': mode, 'options': []},
        {'id': 'model', 'currentValue': model, 'options': []},
    ]
for line in sys.stdin:
    msg = json.loads(line)
    m = msg.get('method')
    i = msg.get('id')
    p = msg.get('params', {})
    if m == 'initialize':
        send({'jsonrpc': '2.0', 'id': i, 'result': {
            'protocolVersion': 1,
            'agentCapabilities': {'mcpCapabilities': {'http': True}},
        }})
    elif m == 'session/new':
        send({'jsonrpc': '2.0', 'id': i, 'result': {'sessionId': 'ses_1', 'configOptions': opts()}})
    elif m == 'session/set_config_option':
        if p['configId'] == 'mode':
            mode = p['value']
        elif p['configId'] == 'model':
            model = p['value']
        send({'jsonrpc': '2.0', 'id': i, 'result': {'configOptions': opts()}})
    elif m == 'session/prompt':
        send({'jsonrpc': '2.0', 'method': 'session/update', 'params': {
            'sessionId': 'ses_1',
            'update': {'sessionUpdate': 'agent_message_chunk', 'content': {'type': 'text', 'text': 'ok'}},
        }})
        send({'jsonrpc': '2.0', 'id': i, 'result': {'stopReason': 'end_turn'}})
"#;
        std::fs::write(&binary, script).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--test-threads=1", "--nocapture"])
            .env("DECK2_PREFLIGHT_CHILD", d.path())
            .env("DECK2_OPENCODE", binary)
            .env("HOME", d.path())
            .env("CODEX_HOME", d.path().join("native"))
            .env("XDG_CONFIG_HOME", d.path().join("config"))
            .env("XDG_DATA_HOME", d.path().join("data"))
            .env_remove("OPENCODE_CONFIG_DIR")
            .env_remove("OPENCODE_CONFIG")
            .env_remove("OPENCODE_CONFIG_CONTENT")
            .env_remove("OPENCODE_DB")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }
    let d = PathBuf::from(std::env::var_os("DECK2_PREFLIGHT_CHILD").unwrap());
    let before_creation = source::storage().unwrap();
    let project = d.to_str().unwrap();
    let app = App::new(
        Store::open(&d.join("state.db"), project).unwrap(),
        "127.0.0.1:32127".into(),
        d.join("missing-codex"),
        Some("Codex absent".into()),
        "admin".into(),
        "recover".into(),
    );
    let session = serde_json::from_value(json!({
        "api": API, "id": "preflight-session", "title": "Preflight",
        "members": {"lead": {"runnerId": "opencode", "modelId": "a/model/revision"}}
    }))
    .unwrap();
    app.store.lock().unwrap().create_session(&session).unwrap();

    // Cold turn initializes the DB with models before running debug config.
    std::fs::write(d.join("cold"), "").unwrap();
    let cold = serde_json::from_value(json!({
        "api": API, "id": "preflight-cold", "session": "preflight-session",
        "mode": "session_v1", "prompt": "Initialize"
    })).unwrap();
    app.store.lock().unwrap().admit(&cold).unwrap();
    let (_tx, rx) = tokio::sync::watch::channel(false);
    crate::native::run(app.clone(), "preflight-cold".into(), d.join("missing-codex"), rx).await;
    let cold = app.receipt("preflight-cold").unwrap();
    assert_eq!(cold.phase, Phase::Completed, "{}", cold.detail);
    assert_eq!(source::storage().unwrap(), before_creation);
    let log = std::fs::read_to_string(d.join("probe-log")).unwrap();
    let count = |log: &str, name: &str| log.lines().filter(|l| *l == name).count();
    assert_eq!(count(&log, "version"), 1, "expected single cold --version probe: {log}");
    assert_eq!(count(&log, "models"), 1, "expected single cold models probe: {log}");
    assert_eq!(count(&log, "config"), 1, "expected single cold debug config probe: {log}");
    assert_eq!(count(&log, "acp"), 1, "expected single cold acp launch: {log}");
    std::fs::remove_file(d.join("cold")).unwrap();
    std::fs::write(d.join("probe-log"), "").unwrap();

    // Warm turn reuses cached version and models while re-running debug config.
    let first = serde_json::from_value(json!({
        "api": API, "id": "preflight-first", "session": "preflight-session",
        "mode": "session_v1", "prompt": "First", "fresh": true
    }))
    .unwrap();
    app.store.lock().unwrap().admit(&first).unwrap();
    let (_tx, rx) = tokio::sync::watch::channel(false);
    crate::native::run(app.clone(), "preflight-first".into(), d.join("missing-codex"), rx).await;
    let r = app.receipt("preflight-first").unwrap();
    assert_eq!(r.phase, Phase::Completed, "{}", r.detail);
    let log = std::fs::read_to_string(d.join("probe-log")).unwrap();
    assert_eq!(count(&log, "version"), 0, "warm turn must reuse cached --version: {log}");
    assert_eq!(count(&log, "models"), 0, "warm turn must reuse cached models: {log}");
    assert_eq!(count(&log, "config"), 1, "warm turn must inspect permissions fresh: {log}");
    assert_eq!(count(&log, "acp"), 1, "expected single warm acp launch: {log}");

    // Cancellation during uncached debug config kills the probe and skips ACP.
    std::fs::write(d.join("hang-config"), "").unwrap();
    let second = serde_json::from_value(json!({
        "api": API, "id": "preflight-cancel", "session": "preflight-session",
        "mode": "session_v1", "prompt": "Cancel me", "fresh": false
    }))
    .unwrap();
    app.store.lock().unwrap().admit(&second).unwrap();
    let (cancel, rx) = tokio::sync::watch::channel(false);
    let running = tokio::spawn(crate::native::run(
        app.clone(),
        "preflight-cancel".into(),
        d.join("missing-codex"),
        rx,
    ));
    tokio::time::timeout(Duration::from_secs(5), async {
        while !d.join("cancel-config-pid").exists() {
            assert!(!running.is_finished(), "preflight exited before hanging");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let pid = std::fs::read_to_string(d.join("cancel-config-pid"))
        .unwrap()
        .parse::<i32>()
        .unwrap();
    cancel.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(app.receipt("preflight-cancel").unwrap().phase, Phase::Cancelled);
    tokio::time::timeout(Duration::from_secs(2), async {
        while unsafe { libc::kill(pid, 0) } == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let log = std::fs::read_to_string(d.join("probe-log")).unwrap();
    assert_eq!(
        count(&log, "acp"),
        1,
        "cancelled preflight must not launch acp: {log}"
    );
}

// Protects: parallel OpenCode members coalesce version/models/config probes
// while preserving role filtering, cancelling one waiter leaves another alive,
// failed probes are never cached, config drift invalidates models cache,
// permissions are never stale across turns, and timeout errors are distinct.
#[tokio::test]
async fn opencode_discovery_coalesces_recovers_isolates_cancel_and_tracks_drift() {
    const NAME: &str = "connected_opencode::composed_tests::opencode_discovery_coalesces_recovers_isolates_cancel_and_tracks_drift";
    if std::env::var_os("DECK2_DISCOVERY_CHILD").is_none() {
        let d = tempfile::tempdir().unwrap();
        let binary = d.path().join("opencode");
        let script = r#"#!/usr/bin/env python3
import json, os, pathlib, sys, time
root = pathlib.Path(__file__).parent
log = root / 'probe-log'
def record(name):
    with log.open('a') as f:
        f.write(name + '\n')
def wait_for(marker):
    deadline = time.monotonic() + 5.0
    while not (root / marker).exists():
        if time.monotonic() > deadline:
            sys.exit(9)
        time.sleep(0.01)
if sys.argv[1:] == ['--version']:
    record('version')
    if (root / 'version-gate').exists():
        (root / 'version-entered').touch()
        wait_for('version-release')
    print('2.6.7')
    sys.exit(0)
if sys.argv[1:] == ['models', '--standalone']:
    record('models')
    if (root / 'fail-models').exists():
        sys.exit(5)
    if (root / 'models-gate').exists():
        (root / 'models-entered').touch()
        wait_for('models-release')
    print('a/model/revision')
    sys.exit(0)
if sys.argv[1:] == ['debug', 'config', '--standalone']:
    record('config')
    if (root / 'config-hold').exists():
        pending = root / 'config-hold-pid.pending'
        pending.write_text(str(os.getpid()))
        pending.replace(root / 'config-hold-pid')
        wait_for('config-hold-release')
    if (root / 'config-v2').exists():
        print(json.dumps([{'type': 'document', 'info': {
            'permissions': [{'action': 'edit', 'resource': '*', 'effect': 'deny'}],
        }}]))
        sys.exit(0)
    print(json.dumps([{'type': 'document', 'info': {
        'permissions': [{'action': 'shell', 'resource': '*', 'effect': 'ask'}],
        'agents': {'quality': {'permissions': [{'action': 'read', 'resource': 'private*', 'effect': 'deny'}]}},
    }}]))
    sys.exit(0)
sys.exit(2)
"#;
        std::fs::write(&binary, script).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--test-threads=1", "--nocapture"])
            .env("DECK2_DISCOVERY_CHILD", d.path())
            .env("DECK2_OPENCODE", binary)
            .env("HOME", d.path())
            .env("XDG_CONFIG_HOME", d.path().join("config"))
            .env("XDG_DATA_HOME", d.path().join("data"))
            .env_remove("OPENCODE_CONFIG_DIR")
            .env_remove("OPENCODE_CONFIG")
            .env_remove("OPENCODE_CONFIG_CONTENT")
            .env_remove("OPENCODE_DB")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }

    let d = PathBuf::from(std::env::var_os("DECK2_DISCOVERY_CHILD").unwrap());
    let bin = d.join("opencode");
    let project = d.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let cfg = project.join("opencode.json");
    std::fs::write(&cfg, r#"{"v":1}"#).unwrap();
    let project_str = project.to_str().unwrap();
    let ctx = source::context_mode::Launch::default();
    let count = |name: &str| {
        std::fs::read_to_string(d.join("probe-log"))
            .unwrap_or_default()
            .lines()
            .filter(|l| *l == name)
            .count()
    };

    // 1. Simultaneous members coalesce version, models and debug config while
    // preserving role-specific permission filtering.
    std::fs::write(d.join("version-gate"), "").unwrap();
    std::fs::write(d.join("models-gate"), "").unwrap();
    std::fs::write(d.join("config-hold"), "").unwrap();
    let v1 = tokio::spawn({
        let b = bin.clone();
        async move { source::probe_v2_version(&b).await }
    });
    let v2 = tokio::spawn({
        let b = bin.clone();
        async move { source::probe_v2_version(&b).await }
    });
    let m1 = tokio::spawn({
        let (b, p, c) = (bin.clone(), project_str.to_owned(), source::context_mode::Launch::default());
        async move { source::models_with_context(&b, &p, true, &c).await }
    });
    let m2 = tokio::spawn({
        let (b, p, c) = (bin.clone(), project_str.to_owned(), source::context_mode::Launch::default());
        async move { source::models_with_context(&b, &p, true, &c).await }
    });
    let r_lead = tokio::spawn({
        let (b, p) = (bin.clone(), project_str.to_owned());
        async move { runtime::native_rules(&b, &p, "lead", true, false).await }
    });
    let r_quality = tokio::spawn({
        let (b, p) = (bin.clone(), project_str.to_owned());
        async move { runtime::native_rules(&b, &p, "quality", true, false).await }
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !d.join("version-entered").exists()
            || !d.join("models-entered").exists()
            || !d.join("config-hold-pid").exists()
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    // Cancel one waiter (r_lead); r_quality must still succeed on the same probe.
    let pid = std::fs::read_to_string(d.join("config-hold-pid"))
        .unwrap()
        .parse::<i32>()
        .unwrap();
    r_lead.abort();
    let _ = r_lead.await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(unsafe { libc::kill(pid, 0) }, 0, "cancelling one waiter killed shared probe");

    std::fs::write(d.join("version-release"), "").unwrap();
    std::fs::write(d.join("models-release"), "").unwrap();
    std::fs::write(d.join("config-hold-release"), "").unwrap();
    assert_eq!(v1.await.unwrap().unwrap().major, 2);
    assert_eq!(v2.await.unwrap().unwrap().major, 2);
    assert_eq!(m1.await.unwrap().unwrap().len(), 1);
    assert_eq!(m2.await.unwrap().unwrap().len(), 1);
    let quality_rules = r_quality.await.unwrap().unwrap();
    assert_eq!(quality_rules.len(), 2, "expected global + quality rule: {quality_rules:?}");
    assert_eq!(count("version"), 1);
    assert_eq!(count("models"), 1);
    assert_eq!(count("config"), 1);

    // 2. Role filtering check on a fresh uncached config inspection.
    std::fs::remove_file(d.join("config-hold")).unwrap();
    let lead_rules = runtime::native_rules(&bin, project_str, "lead", true, false).await.unwrap();
    assert_eq!(lead_rules.len(), 1, "lead must not inherit quality rule: {lead_rules:?}");
    assert_eq!(count("config"), 2, "debug config must not be cached across turns");

    // 3. Failed probe recovery: errors are never cached.
    std::fs::write(&cfg, r#"{"v":2}"#).unwrap();
    std::fs::write(d.join("fail-models"), "").unwrap();
    assert!(source::models_with_context(&bin, project_str, true, &ctx).await.is_err());
    assert_eq!(count("models"), 2);
    std::fs::remove_file(d.join("fail-models")).unwrap();
    std::fs::remove_file(d.join("models-gate")).unwrap();
    assert_eq!(source::models_with_context(&bin, project_str, true, &ctx).await.unwrap().len(), 1);
    assert_eq!(count("models"), 3);

    // 4. Warm hit, config drift invalidation, and no stale permissions.
    assert_eq!(source::models_with_context(&bin, project_str, true, &ctx).await.unwrap().len(), 1);
    assert_eq!(count("models"), 3, "unchanged config must hit models cache");
    std::fs::write(&cfg, r#"{"v":3}"#).unwrap();
    assert_eq!(source::models_with_context(&bin, project_str, true, &ctx).await.unwrap().len(), 1);
    assert_eq!(count("models"), 4, "config drift must invalidate models cache");
    std::fs::write(d.join("config-v2"), "").unwrap();
    let updated_rules = runtime::native_rules(&bin, project_str, "lead", true, false).await.unwrap();
    assert_eq!(updated_rules[0]["permission"], "edit");
    assert_eq!(updated_rules[0]["action"], "deny");
    assert_eq!(count("models"), 4);

    // 5. Distinct actionable timeout messages and OpenCode probe timeout.
    let t_ver = source::timeout_message("version probe (--version)");
    let t_mod = source::timeout_message("model discovery (models --standalone)");
    let t_cfg = source::timeout_message("permission inspection (debug config --standalone)");
    assert!(t_ver.contains("20s") && t_mod.contains("20s") && t_cfg.contains("20s"));
    assert_ne!(t_ver, t_mod);
    assert_ne!(t_mod, t_cfg);
    assert_ne!(t_ver, t_cfg);
    let mut sleepy = tokio::process::Command::new("/bin/sh");
    sleepy.args(["-c", "sleep 5"]);
    let err = crate::native::opencode_probe(sleepy, false, false, Duration::from_millis(50))
        .await
        .unwrap_err();
    assert_eq!(err, crate::native::PROBE_TIMED_OUT);
}

// Protects OpenCode 2.x Lead live steering (`_session/steering`):
// capability present/absent gating, text-only queue eligibility, host reference
// prefix (slash-command safety), exact `injected` acceptance & inbox detail,
// duplicate reply suppression, output segmentation on `messageId` change,
// explicit rejection requeue, lost ACK on completion, timeout, in-flight stop,
// and restart with Dispatching steering without replay.
#[tokio::test]
async fn opencode_lead_steering_lifecycle_and_recovery() {
    const NAME: &str =
        "connected_opencode::composed_tests::opencode_lead_steering_lifecycle_and_recovery";
    if std::env::var_os("DECK2_OPENCODE_STEER_CHILD").is_none() {
        let d = tempfile::tempdir().unwrap();
        let binary = d.path().join("opencode");
        std::fs::write(
            &binary,
            include_str!("../../tests/fake_connected_opencode.py"),
        )
        .unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--test-threads=1", "--nocapture"])
            .env("DECK2_OPENCODE_STEER_CHILD", d.path())
            .env("DECK2_OPENCODE", binary)
            .env("HOME", d.path())
            .env("CODEX_HOME", d.path().join("native"))
            .env("XDG_CONFIG_HOME", d.path().join("config"))
            .env("XDG_DATA_HOME", d.path().join("data"))
            .env_remove("OPENCODE_CONFIG_DIR")
            .env_remove("OPENCODE_CONFIG")
            .env_remove("OPENCODE_CONFIG_CONTENT")
            .env_remove("OPENCODE_DB")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }

    let d = PathBuf::from(std::env::var_os("DECK2_OPENCODE_STEER_CHILD").unwrap());
    let project = d.to_str().unwrap();
    let db = d.join("state.db");
    let app = App::new(
        Store::open(&db, project).unwrap(),
        "127.0.0.1:32128".into(),
        d.join("missing-codex"),
        Some("Codex absent".into()),
        "admin".into(),
        "recover".into(),
    );
    let session = "opencode-steer-session";
    let c = serde_json::from_value(json!({
        "api": API,
        "id": session,
        "title": "Steering",
        "members": {"lead": {"runnerId": "opencode", "modelId": "a/model/revision"}}
    }))
    .unwrap();
    app.store.lock().unwrap().create_session(&c).unwrap();

    let enqueue = |id: &str, prompt: &str, queue: bool, attachments: Vec<String>| {
        let cmd: deck2_shared::ScopedSubmit = serde_json::from_value(json!({
            "api": API,
            "id": id,
            "session": session,
            "mode": "session_v1",
            "prompt": prompt,
            "queue": queue,
            "fresh": false,
            "attachments": attachments,
        }))
        .unwrap();
        app.store.lock().unwrap().admit(&cmd).unwrap()
    };

    let clear_markers = || {
        for name in [
            "prompt-running",
            "release-prompt",
            "steer-entered",
            "release-steer",
            "no-steering",
            "steering-false",
            "steer-duplicate",
            "steer-split-message",
            "steer-reject-no-turn",
            "steer-reject-prompt-required",
            "steer-ambiguous",
            "steer-lost-ack",
            "steer-hold",
        ] {
            let _ = std::fs::remove_file(d.join(name));
        }
    };

    let wait_prompt_running = || async {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !d.join("prompt-running").exists() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
    };

    let admit_queued_steering = |root: &deck2_shared::Receipt, source: &deck2_shared::Receipt| {
        let steer_id = uuid::Uuid::new_v4().to_string();
        let entry = deck2_shared::SteeringReceipt {
            command: deck2_shared::SteeringCommand {
                id: steer_id.clone(),
                session: root.session.clone(),
                thread_id: root.thread.clone().unwrap(),
                expected_turn_id: root.turn.clone().unwrap(),
                text: source.prompt.clone(),
            },
            state: deck2_shared::SteeringState::Pending,
            admitted_ms: crate::now(),
            queued_source: Some(deck2_shared::QueuedSteeringSource {
                id: source.id.clone(),
                attempt: source.attempt.clone(),
            }),
            resend_requested: false,
        };
        app.change(&root.id, |r| r.steering.push(entry)).unwrap();
        steer_id
    };

    let wait_steer_state = async |root_id: &str, steer_id: &str| {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let r = app.receipt(root_id).unwrap();
                if let Some(s) = r.steering.iter().find(|s| s.command.id == steer_id)
                    && !matches!(
                        s.state,
                        deck2_shared::SteeringState::Pending
                            | deck2_shared::SteeringState::Dispatching
                    )
                {
                    return s.state;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap()
    };

    // 1. Capability absent: can_steer stays false and queue is ineligible.
    clear_markers();
    std::fs::write(d.join("no-steering"), "").unwrap();
    enqueue("steer-absent-root", "STEER_WAIT", false, vec![]);
    let queued_absent = enqueue("steer-absent-queued", "Waiting text", true, vec![]);
    let (_tx, rx) = tokio::sync::watch::channel(false);
    let running = tokio::spawn(crate::native::run(
        app.clone(),
        "steer-absent-root".into(),
        d.join("missing-codex"),
        rx,
    ));
    wait_prompt_running().await;
    let r = app.receipt("steer-absent-root").unwrap();
    assert!(!r.can_steer, "can_steer must remain false when capability absent");
    {
        let store = app.store.lock().unwrap();
        assert!(crate::steering::eligible_queue_ids(&store, &[r, queued_absent]).unwrap().is_empty());
    }
    std::fs::write(d.join("release-prompt"), "").unwrap();
    running.await.unwrap();
    // Drain the queued turn so later scenarios start idle.
    tokio::time::timeout(Duration::from_secs(10), async {
        while app.receipt("steer-absent-queued").unwrap().phase.active()
            || app.receipt("steer-absent-queued").unwrap().phase == Phase::Queued
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    // 2. Capability present: text-only eligibility, slash-safe host prefix,
    //    exact `injected` acceptance, inbox detail, duplicate reply ignored,
    //    and output segments preserved across changing messageId.
    // Retire the parked process from sub-case 1 since `no-steering` is an
    // initialize-time fake marker invisible to ProbeKey.
    app.retire_native_session(session).await.unwrap();
    clear_markers();
    std::fs::write(d.join("steer-duplicate"), "").unwrap();
    std::fs::write(d.join("steer-split-message"), "").unwrap();
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(4, 4)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let bytes = png.into_inner();
    let meta = crate::images::validate(&bytes).unwrap();
    let image = app
        .store
        .lock()
        .unwrap()
        .upload_image(session, "steer-img", meta, &bytes)
        .unwrap();
    enqueue("steer-ok-root", "STEER_WAIT", false, vec![]);
    let queued_image = enqueue("steer-image-only", "", true, vec![image.id]);
    let queued_text = enqueue("steer-slash-text", "/help check", true, vec![]);
    let (_tx, rx) = tokio::sync::watch::channel(false);
    let running = tokio::spawn(crate::native::run(
        app.clone(),
        "steer-ok-root".into(),
        d.join("missing-codex"),
        rx,
    ));
    wait_prompt_running().await;
    let r = app.receipt("steer-ok-root").unwrap();
    assert!(r.can_steer, "can_steer must be true when _meta.steering.supported == true");
    {
        let store = app.store.lock().unwrap();
        let eligible = crate::steering::eligible_queue_ids(
            &store,
            &[r.clone(), queued_image.clone(), queued_text.clone()],
        )
        .unwrap();
        assert_eq!(eligible, vec![queued_text.id.clone()]);
        // A queued prompt admitted under a different native configuration must
        // wait for its own dispatch, even within the same session generation.
        let mut changed = queued_text.clone();
        changed.configuration.as_mut().unwrap().native.as_mut().unwrap().configuration = "f".repeat(64);
        assert!(crate::steering::eligible_queue_ids(&store, &[r.clone(), changed]).unwrap().is_empty());
    }
    // Recall the queued image before releasing the prompt so pump_queue cannot
    // dispatch it after steer-ok-root finishes.
    app.store
        .lock()
        .unwrap()
        .recall_input(session, &queued_image.id, &queued_image.attempt)
        .unwrap();
    let steer_id = admit_queued_steering(&r, &queued_text);
    assert_eq!(
        wait_steer_state("steer-ok-root", &steer_id).await,
        deck2_shared::SteeringState::Accepted
    );
    let source = app.receipt(&queued_text.id).unwrap();
    assert!(
        source.detail.contains("OpenCode") && !source.detail.contains("delivered to the current turn"),
        "unexpected OpenCode inbox detail: {}",
        source.detail
    );
    assert_eq!(source.phase, Phase::Cancelled);
    assert_eq!(source.steered_to.as_deref(), Some("steer-ok-root"));
    std::fs::write(d.join("release-prompt"), "").unwrap();
    running.await.unwrap();
    let done = app.receipt("steer-ok-root").unwrap();
    assert_eq!(done.phase, Phase::Completed, "{}", done.detail);
    assert_eq!(done.text, "First segment.\n\nSecond segment.");
    assert_eq!(done.message_times.len(), 2);
    assert_eq!(done.message_times[0].kind, Some(deck2_shared::MessageKind::Progress));
    assert_eq!(done.message_times[1].kind, Some(deck2_shared::MessageKind::Answer));
    let wire = std::fs::read_to_string(d.join("opencode-wire")).unwrap();
    let steer_req = wire
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .rfind(|v| v["method"] == "_session/steering")
        .expect("missing _session/steering request");
    let prompt_req = wire
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .rfind(|v| v["method"] == "session/prompt")
        .unwrap();
    assert_ne!(steer_req["id"], prompt_req["id"]);
    let sent_text = steer_req["text"].as_str().unwrap();
    assert!(!sent_text.starts_with('/'));
    assert!(sent_text.contains("Current host input reference: promptId=steer-slash-text"));
    assert!(sent_text.ends_with("\nCurrent input: /help check"));

    // 3. Explicit rejection (noRunningTurn) returns the queued message to FIFO.
    clear_markers();
    std::fs::write(d.join("steer-reject-no-turn"), "").unwrap();
    enqueue("steer-reject-root", "STEER_WAIT", false, vec![]);
    let queued_reject = enqueue("steer-reject-queued", "Retry after turn", true, vec![]);
    let (_tx, rx) = tokio::sync::watch::channel(false);
    let running = tokio::spawn(crate::native::run(
        app.clone(),
        "steer-reject-root".into(),
        d.join("missing-codex"),
        rx,
    ));
    wait_prompt_running().await;
    let r = app.receipt("steer-reject-root").unwrap();
    let steer_id = admit_queued_steering(&r, &queued_reject);
    assert_eq!(
        wait_steer_state("steer-reject-root", &steer_id).await,
        deck2_shared::SteeringState::Rejected
    );
    let requeued = app.receipt(&queued_reject.id).unwrap();
    assert_eq!(requeued.phase, Phase::Queued);
    assert!(requeued.steered_to.is_none());
    std::fs::write(d.join("release-prompt"), "").unwrap();
    running.await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while app.receipt(&queued_reject.id).unwrap().phase.active()
            || app.receipt(&queued_reject.id).unwrap().phase == Phase::Queued
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(app.receipt(&queued_reject.id).unwrap().phase, Phase::Completed);

    // 4. Lost ACK on prompt completion -> Uncertain without auto resend.
    clear_markers();
    std::fs::write(d.join("steer-lost-ack"), "").unwrap();
    enqueue("steer-lost-root", "STEER_WAIT", false, vec![]);
    let queued_lost = enqueue("steer-lost-queued", "Never resend", true, vec![]);
    let (_tx, rx) = tokio::sync::watch::channel(false);
    let running = tokio::spawn(crate::native::run(
        app.clone(),
        "steer-lost-root".into(),
        d.join("missing-codex"),
        rx,
    ));
    wait_prompt_running().await;
    let r = app.receipt("steer-lost-root").unwrap();
    let steer_id = admit_queued_steering(&r, &queued_lost);
    tokio::time::timeout(Duration::from_secs(5), async {
        while !d.join("steer-entered").exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    std::fs::write(d.join("release-prompt"), "").unwrap();
    running.await.unwrap();
    let done = app.receipt("steer-lost-root").unwrap();
    let settled = done
        .steering
        .iter()
        .find(|s| s.command.id == steer_id)
        .unwrap();
    assert_eq!(settled.state, deck2_shared::SteeringState::Uncertain);
    let src = app.receipt(&queued_lost.id).unwrap();
    assert_eq!(src.phase, Phase::Cancelled);
    assert_eq!(src.steered_to.as_deref(), Some("steer-lost-root"));

    // 4b. Timeout while prompt remains active -> Uncertain without auto resend.
    clear_markers();
    std::fs::write(d.join("steer-lost-ack"), "").unwrap();
    enqueue("steer-timeout-root", "STEER_WAIT", false, vec![]);
    let queued_timeout = enqueue("steer-timeout-queued", "Timeout never resend", true, vec![]);
    let (_tx, rx) = tokio::sync::watch::channel(false);
    let running = tokio::spawn(crate::native::run(
        app.clone(),
        "steer-timeout-root".into(),
        d.join("missing-codex"),
        rx,
    ));
    wait_prompt_running().await;
    let r = app.receipt("steer-timeout-root").unwrap();
    let steer_id = admit_queued_steering(&r, &queued_timeout);
    assert_eq!(
        wait_steer_state("steer-timeout-root", &steer_id).await,
        deck2_shared::SteeringState::Uncertain
    );
    std::fs::write(d.join("release-prompt"), "").unwrap();
    running.await.unwrap();
    assert_eq!(app.receipt("steer-timeout-root").unwrap().phase, Phase::Completed);
    let src = app.receipt(&queued_timeout.id).unwrap();
    assert_eq!(src.phase, Phase::Cancelled);
    assert_eq!(src.steered_to.as_deref(), Some("steer-timeout-root"));

    // 5. In-flight stop while steering is held -> Uncertain, no replay.
    clear_markers();
    std::fs::write(d.join("steer-hold"), "").unwrap();
    enqueue("steer-stop-root", "STEER_WAIT", false, vec![]);
    let queued_stop = enqueue("steer-stop-queued", "Stop during steer", true, vec![]);
    let (cancel, rx) = tokio::sync::watch::channel(false);
    let running = tokio::spawn(crate::native::run(
        app.clone(),
        "steer-stop-root".into(),
        d.join("missing-codex"),
        rx,
    ));
    wait_prompt_running().await;
    let r = app.receipt("steer-stop-root").unwrap();
    let steer_id = admit_queued_steering(&r, &queued_stop);
    tokio::time::timeout(Duration::from_secs(5), async {
        while !d.join("steer-entered").exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    app.change("steer-stop-root", |r| r.cancel_requested = true)
        .unwrap();
    cancel.send(true).unwrap();
    running.await.unwrap();
    let stopped = app.receipt("steer-stop-root").unwrap();
    assert_eq!(stopped.phase, Phase::Failed);
    let entry = stopped
        .steering
        .iter()
        .find(|s| s.command.id == steer_id)
        .unwrap();
    assert_eq!(entry.state, deck2_shared::SteeringState::Uncertain);
    let wire_before = std::fs::read_to_string(d.join("opencode-wire")).unwrap();
    let steers_before = wire_before
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|v| v["method"] == "_session/steering")
        .count();

    // 6. Restart with Dispatching steering settles Uncertain without replay.
    // A confirmed stopped process releases only the next queued prompt.
    let restart_root = enqueue("steer-restart-root", "Interrupted", false, vec![]);
    let restart_src = enqueue("steer-restart-src", "In flight", true, vec![]);
    let restart_next = enqueue("steer-restart-next", "Continue", true, vec![]);
    let mut r = restart_root;
    r.native_pid = stopped.native_pid;
    r.phase = Phase::Running;
    r.dispatch_ms = Some(crate::now());
    r.thread = Some("ses_opaque_1".into());
    r.turn = Some("msg_restart".into());
    r.can_steer = true;
    r.steering.push(deck2_shared::SteeringReceipt {
        command: deck2_shared::SteeringCommand {
            id: uuid::Uuid::new_v4().to_string(),
            session: session.into(),
            thread_id: "ses_opaque_1".into(),
            expected_turn_id: "msg_restart".into(),
            text: restart_src.prompt.clone(),
        },
        state: deck2_shared::SteeringState::Pending,
        admitted_ms: crate::now(),
        queued_source: Some(deck2_shared::QueuedSteeringSource {
            id: restart_src.id.clone(),
            attempt: restart_src.attempt.clone(),
        }),
        resend_requested: false,
    });
    app.store.lock().unwrap().save(&mut r).unwrap();
    r.steering[0].state = deck2_shared::SteeringState::Dispatching;
    app.store.lock().unwrap().save(&mut r).unwrap();
    drop(app);
    let reopened = Store::open(&db, project).unwrap();
    let recovered = reopened.get("steer-restart-root").unwrap().unwrap();
    assert_eq!(recovered.phase, Phase::Uncertain);
    assert_eq!(
        recovered.steering[0].state,
        deck2_shared::SteeringState::Uncertain
    );
    let recovered_src = reopened.get("steer-restart-src").unwrap().unwrap();
    assert_eq!(recovered_src.phase, Phase::Cancelled);
    assert_eq!(
        recovered_src.steered_to.as_deref(),
        Some("steer-restart-root")
    );
    let host = App::new(reopened, "127.0.0.1:32128".into(), d.join("missing-codex"),
        Some("Codex absent".into()), "admin".into(), "recover".into());
    host.pump_queue();
    host.pump_queue();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let next = host.receipt(&restart_next.id).unwrap();
            if next.phase != Phase::Queued && !next.phase.active() {
                assert_eq!(next.phase, Phase::Completed, "{}", next.detail);
                assert_eq!(next.thread, stopped.thread);
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    assert_unknown_outcome_and_released_slot(&host.store.lock().unwrap(), "steer-restart-root");
    let wire_after = std::fs::read_to_string(d.join("opencode-wire")).unwrap();
    assert_eq!(wire_after[wire_before.len()..].lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|v| v["method"] == "session/prompt").count(), 1);
    let steers_after = wire_after
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|v| v["method"] == "_session/steering")
        .count();
    assert_eq!(steers_after, steers_before, "restart must never replay steering");
}

// Protects warm Lead process reuse, session/close handshake, fresh bridge URL
// per resume, non-parking on background shell / max_tokens / close failure,
// single cold fallback after failed warm resume, owned_pids tracking, dead
// process recovery, and retirement wiring.
#[tokio::test]
async fn opencode_warm_lead_reuse_guards_and_retirement() {
    const NAME: &str =
        "connected_opencode::composed_tests::opencode_warm_lead_reuse_guards_and_retirement";
    if std::env::var_os("DECK2_OPENCODE_REUSE_CHILD").is_none() {
        let d = tempfile::tempdir().unwrap();
        let binary = d.path().join("opencode");
        std::fs::write(
            &binary,
            include_str!("../../tests/fake_connected_opencode.py"),
        )
        .unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--test-threads=1", "--nocapture"])
            .env("DECK2_OPENCODE_REUSE_CHILD", d.path())
            .env("OPENCODE_TEST_MANAGED_CONFIG_DIR", d.path().join("managed"))
            .env("DECK2_OPENCODE", binary)
            .env("HOME", d.path())
            .env("CODEX_HOME", d.path().join("native"))
            .env("XDG_CONFIG_HOME", d.path().join("config"))
            .env("XDG_DATA_HOME", d.path().join("data"))
            .env_remove("OPENCODE_CONFIG_DIR")
            .env_remove("OPENCODE_CONFIG")
            .env_remove("OPENCODE_CONFIG_CONTENT")
            .env_remove("OPENCODE_DB")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }

    let d = PathBuf::from(std::env::var_os("DECK2_OPENCODE_REUSE_CHILD").unwrap());
    let project = d.to_str().unwrap();
    let app = App::new(
        Store::open(&d.join("state.db"), project).unwrap(),
        "127.0.0.1:32129".into(),
        d.join("missing-codex"),
        Some("Codex absent".into()),
        "admin".into(),
        "recover".into(),
    );
    let session = "opencode-reuse-session";
    let c = serde_json::from_value(json!({
        "api": API,
        "id": session,
        "title": "Reuse",
        "members": {"lead": {"runnerId": "opencode", "modelId": "a/model/revision"}}
    }))
    .unwrap();
    app.store.lock().unwrap().create_session(&c).unwrap();

    let run_turn = async |id: &str, prompt: &str, fresh: bool| {
        let cmd: deck2_shared::ScopedSubmit = serde_json::from_value(json!({
            "api": API, "id": id, "session": session,
            "mode": "session_v1", "prompt": prompt, "fresh": fresh
        }))
        .unwrap();
        app.store.lock().unwrap().admit(&cmd).unwrap();
        let (_tx, rx) = tokio::sync::watch::channel(false);
        crate::native::run(app.clone(), id.into(), d.join("missing-codex"), rx).await;
        let r = app.receipt(id).unwrap();
        assert_eq!(r.phase, Phase::Completed, "{id}: {}", r.detail);
        r
    };
    let wire_calls = || {
        std::fs::read_to_string(d.join("opencode-wire"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .collect::<Vec<_>>()
    };

    // 1. Compatible warm turn reuses the same PID after session/close with a fresh bridge URL.
    let r1 = run_turn("opencode-reuse-1", "First", false).await;
    let pid1 = r1.native_pid.unwrap();
    assert!(app.opencode_reuse.owned_pids().contains(&(pid1 as i32)));
    assert!(app.opencode_reuse.loaded_session(session));

    let r2 = run_turn("opencode-reuse-2", "Second", false).await;
    let pid2 = r2.native_pid.unwrap();
    assert_eq!(pid1, pid2, "compatible warm turn must reuse parked PID");
    assert_eq!(r1.thread, r2.thread);
    let calls = wire_calls();
    assert!(calls.iter().any(|v| v["method"] == "session/close" && v["pid"] == pid1));
    let new_url = calls.iter().find(|v| v["method"] == "session/new").unwrap()["deckUrl"].as_str().unwrap().to_owned();
    let res_url = calls.iter().find(|v| v["method"] == "session/resume").unwrap()["deckUrl"].as_str().unwrap().to_owned();
    assert_ne!(new_url, res_url, "warm resume must bind a fresh per-attempt bridge URL");
    assert_eq!(calls.iter().filter(|v| v["method"] == "session/prompt").count(), 2);
    let starts = std::fs::read_to_string(d.join("fixture-stages")).unwrap();
    assert_eq!(starts.lines().filter(|line| line.contains("debug")).count(), 1,
        "a compatible warm turn must not launch another policy inspection");

    // 2. Failed warm resume stops old PID cleanly and falls back once to cold start.
    std::fs::write(d.join("fail-resume-once"), "").unwrap();
    let before_prompts = calls.iter().filter(|v| v["method"] == "session/prompt").count();
    let r3 = run_turn("opencode-reuse-3", "Fallback", false).await;
    let pid3 = r3.native_pid.unwrap();
    assert_ne!(pid3, pid1, "failed warm resume must fall back to a new cold PID");
    assert!(!crate::claude::process_group_stopped(pid3 as i32));
    assert!(crate::claude::process_group_stopped(pid1 as i32));
    let calls = wire_calls();
    assert_eq!(calls.iter().filter(|v| v["method"] == "session/prompt").count(), before_prompts + 1);

    // 3. Background shell (rawOutput.metadata.status == "running" with shellID) blocks parking.
    let r4 = run_turn("opencode-reuse-4", "BG_SHELL", false).await;
    assert_eq!(r4.native_pid.unwrap(), pid3);
    assert!(!app.opencode_reuse.loaded_session(session), "running background shell must prevent parking");

    // 4. max_tokens stopReason blocks parking.
    let r5 = run_turn("opencode-reuse-5", "MAX_TOKENS", false).await;
    assert_ne!(r5.native_pid.unwrap(), pid3);
    assert!(!app.opencode_reuse.loaded_session(session), "max_tokens must prevent parking");

    // 5. Failed session/close stops the process cleanly instead of parking.
    std::fs::write(d.join("fail-close"), "").unwrap();
    let r6 = run_turn("opencode-reuse-6", "CloseFail", false).await;
    assert!(!app.opencode_reuse.loaded_session(session), "failed session/close must not park");
    assert!(crate::claude::process_group_stopped(r6.native_pid.unwrap() as i32));
    std::fs::remove_file(d.join("fail-close")).unwrap();

    // 6. Dead parked process is replaced cleanly without failing the next turn.
    let r7 = run_turn("opencode-reuse-7", "ParkAgain", false).await;
    let pid7 = r7.native_pid.unwrap() as i32;
    assert!(app.opencode_reuse.owned_pids().contains(&pid7));
    unsafe { libc::kill(-pid7, libc::SIGKILL) };
    tokio::time::timeout(Duration::from_secs(2), async {
        while !crate::claude::process_group_stopped(pid7) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let r8 = run_turn("opencode-reuse-8", "AfterDeath", false).await;
    let pid8 = r8.native_pid.unwrap() as i32;
    assert_ne!(pid8, pid7);
    assert!(app.opencode_reuse.owned_pids().contains(&pid8));

    // 7. Context generation & session retirement paths drain and clear owned_pids.
    app.opencode_reuse.retire_context_generation(project, "different-generation").await.unwrap();
    assert!(!app.opencode_reuse.loaded_session(session));
    assert!(app.opencode_reuse.owned_pids().is_empty());
    assert!(crate::claude::process_group_stopped(pid8));

    let r9 = run_turn("opencode-reuse-9", "BeforeRetire", false).await;
    let pid9 = r9.native_pid.unwrap() as i32;
    assert!(app.opencode_reuse.owned_pids().contains(&pid9));
    // Native instructions can change independently of the Deck role.
    let config = d.join("config/opencode");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("AGENTS.md"), "Use the new instructions.").unwrap();
    let updated = run_turn("opencode-reuse-instructions", "After edit", false).await;
    assert_ne!(updated.native_pid, Some(pid9 as u32), "native instruction changes must retire the previous process");
    assert_eq!(updated.thread, r9.thread);
    assert!(crate::claude::process_group_stopped(pid9));
    app.retire_native().await.unwrap();
    assert!(app.opencode_reuse.owned_pids().is_empty());
    assert!(crate::claude::process_group_stopped(updated.native_pid.unwrap() as i32));

    // No malformed acknowledgment or late work may leave an idle process.
    let mut retained = Vec::new();
    for (i, reply) in ["false", r#"{"sessionId":"wrong"}"#, "late-work"].iter().enumerate() {
        std::fs::write(d.join("bad-close"), reply).unwrap();
        run_turn(&format!("opencode-bad-close-{i}"), "Finish", false).await;
        if app.opencode_reuse.loaded_session(session) {
            retained.push(*reply);
        }
    }
    std::fs::remove_file(d.join("bad-close")).unwrap();

    // A tool update can preserve the helper path while replacing its executable.
    let helper = d.join(".local/bin/codebase-memory-mcp");
    std::fs::create_dir_all(helper.parent().unwrap()).unwrap();
    std::fs::write(&helper, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
    app.store.lock().unwrap().set_trust(project, true).unwrap();
    let a = run_turn("opencode-before-helper", "Before update", false).await;
    std::fs::write(&helper, "#!/bin/sh\n# replaced\nexit 0\n").unwrap();
    let b = run_turn("opencode-after-helper", "After update", false).await;
    if a.native_pid == b.native_pid {
        retained.push("replaced helper");
    }
    let managed = d.join("managed/opencode.json");
    std::fs::create_dir_all(managed.parent().unwrap()).unwrap();
    std::fs::write(&managed, r#"{"permissions":[{"effect":"deny","action":"shell","resource":"managed*"}]}"#).unwrap();
    let c = run_turn("opencode-after-policy", "After policy change", false).await;
    if b.native_pid == c.native_pid || !wire_calls().iter().any(|v| {
        v["denied"].as_array().is_some_and(|rules| rules.iter().any(|r| r == "managed*"))
    }) {
        retained.push("changed policy");
    }
    assert!(app.opencode_reuse.loaded_session(session));

    // A stalled warm handshake must release the queue without sending the cancelled input.
    let submit = |id: &str, queue: bool| {
        let command = serde_json::from_value(json!({
            "api": API, "id": id, "session": session, "mode": "session_v1",
            "prompt": id, "queue": queue, "fresh": false
        })).unwrap();
        app.store.lock().unwrap().admit(&command).unwrap()
    };
    let prompts = || wire_calls().iter().filter(|v| v["method"] == "session/prompt").count();
    let before = prompts();
    let stalled = "opencode-stalled-resume";
    let next = "opencode-after-resume";
    std::fs::write(d.join("stall-resume"), "").unwrap();
    submit(stalled, false);
    let (cancel, rx) = tokio::sync::watch::channel(false);
    let running = tokio::spawn(crate::native::run(app.clone(), stalled.into(), d.join("missing-codex"), rx));
    tokio::time::timeout(Duration::from_secs(5), async {
        while !d.join("resume-entered").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    assert_eq!(submit(next, true).phase, Phase::Queued);
    app.change(stalled, |r| r.cancel_requested = true).unwrap();
    cancel.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(5), running).await
        .unwrap_or_else(|_| panic!("slow cancellation, invalid reuse: {retained:?}")).unwrap();
    assert_eq!(app.receipt(stalled).unwrap().phase, Phase::Cancelled);
    assert!(app.receipt(stalled).unwrap().dispatch_ms.is_none());
    tokio::time::timeout(Duration::from_secs(10), async {
        while app.receipt(next).unwrap().phase.active() || app.receipt(next).unwrap().phase == Phase::Queued {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    assert_eq!(app.receipt(next).unwrap().phase, Phase::Completed);
    assert_eq!(prompts(), before + 1);
    assert!(retained.is_empty(), "invalid reuse: {retained:?}");

    std::fs::write(managed, r#"{"mcp":{"servers":{"deck":{}}}}"#).unwrap();
    let blocked = "opencode-managed-collision";
    submit(blocked, false);
    let (_tx, rx) = tokio::sync::watch::channel(false);
    crate::native::run(app.clone(), blocked.into(), d.join("missing-codex"), rx).await;
    let receipt = app.receipt(blocked).unwrap();
    assert_eq!(receipt.phase, Phase::Failed);
    assert!(receipt.dispatch_ms.is_none());
    assert_eq!(prompts(), before + 1);
    app.retire_native().await.unwrap();
}

// Protects: (1) a cancelled ACP reply due to missing/invalid/duplicate allow_once
// is terminal (Invalidated), auditable, never marks Delivered, and creates no grant,
// while native deny behavior is preserved; (2) glob wildcard precedence matches
// native denies like `grep --include=*` against `grep --include=*.tsx foo src`.
#[tokio::test]
async fn opencode_cancelled_allow_once_is_terminal_and_grep_glob_denies() {
    const NAME: &str =
        "connected_opencode::composed_tests::opencode_cancelled_allow_once_is_terminal_and_grep_glob_denies";
    if std::env::var_os("DECK2_OPENCODE_CANCEL_OPT_CHILD").is_none() {
        let d = tempfile::tempdir().unwrap();
        let binary = d.path().join("opencode");
        std::fs::write(
            &binary,
            include_str!("../../tests/fake_connected_opencode.py"),
        )
        .unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--test-threads=1", "--nocapture"])
            .env("DECK2_OPENCODE_CANCEL_OPT_CHILD", d.path())
            .env("DECK2_OPENCODE", binary)
            .env("HOME", d.path())
            .env("CODEX_HOME", d.path().join("native"))
            .env("XDG_CONFIG_HOME", d.path().join("config"))
            .env("XDG_DATA_HOME", d.path().join("data"))
            .env_remove("OPENCODE_CONFIG_DIR")
            .env_remove("OPENCODE_CONFIG")
            .env_remove("OPENCODE_CONFIG_CONTENT")
            .env_remove("OPENCODE_DB")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }

    let d = PathBuf::from(std::env::var_os("DECK2_OPENCODE_CANCEL_OPT_CHILD").unwrap());
    let project = d.to_str().unwrap();
    let app = App::new(
        Store::open(&d.join("state.db"), project).unwrap(),
        "127.0.0.1:32129".into(),
        d.join("missing-codex"),
        Some("Codex absent".into()),
        "admin".into(),
        "recover".into(),
    );
    app.store.lock().unwrap().set_trust(project, true).unwrap();
    let managed = d.join("managed/opencode.json");
    std::fs::create_dir_all(managed.parent().unwrap()).unwrap();
    std::fs::write(
        &managed,
        r#"{"permissions":[{"action":"shell","resource":"grep --include=*","effect":"deny"},{"action":"shell","resource":"ls *","effect":"ask"},
            {"action":"deck_deck_task_wait","resource":"*","effect":"ask"},
            {"action":"deck_deck_task_cancel","resource":"*","effect":"deny"}]}"#,
    )
    .unwrap();
    let session = "opencode-cancel-opt-session";
    let c = serde_json::from_value(json!({
        "api": API,
        "id": session,
        "title": "Cancel option",
        "members": {
            "lead": {"runnerId": "opencode", "modelId": "a/model/revision"},
            "quality": {"runnerId": "opencode", "modelId": "b/model/revision"}
        }
    }))
    .unwrap();
    app.store.lock().unwrap().create_session(&c).unwrap();

    let last_delivered = || {
        std::fs::read_to_string(d.join("opencode-wire"))
            .unwrap()
            .lines()
            .filter_map(|s| serde_json::from_str::<Value>(s).ok())
            .rfind(|v| v.get("delivered").is_some())
            .unwrap()["delivered"]["outcome"]
            .clone()
    };

    let run_with = |id: &str, prompt: &str, response: Option<deck2_shared::DecisionResponse>| {
        let app = app.clone();
        let d = d.clone();
        let id = id.to_owned();
        let prompt = prompt.to_owned();
        async move {
            let cmd = serde_json::from_value(json!({
                "api": API, "id": id, "session": session,
                "prompt": prompt, "mode": "session_v1", "fresh": false
            }))
            .unwrap();
            app.store.lock().unwrap().admit(&cmd).unwrap();
            let (_tx, rx) = tokio::sync::watch::channel(false);
            let running = tokio::spawn(crate::native::run(
                app.clone(),
                id.clone(),
                d.join("missing-codex"),
                rx,
            ));
            let mut saw_pending = false;
            tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    let r = app.receipt(&id).unwrap();
                    if let Some(dec) = r
                        .decisions
                        .iter()
                        .find(|dec| dec.state == deck2_shared::DecisionState::Pending)
                    {
                        saw_pending = true;
                        let choice = response
                            .clone()
                            .expect("unexpected pending approval for natively denied command");
                        if choice == deck2_shared::DecisionResponse::AllowOnce {
                            // AllowSession must be refused when allow_once is not uniquely valid.
                            assert!(
                                app.store
                                    .lock()
                                    .unwrap()
                                    .resolve(
                                        &dec.id,
                                        &deck2_shared::Resolve {
                                            api: API,
                                            command_id: format!("deny-session-{id}"),
                                            expected_revision: dec.revision,
                                            response: deck2_shared::DecisionResponse::AllowSession,
                                        },
                                    )
                                    .is_err()
                            );
                        }
                        app.store
                            .lock()
                            .unwrap()
                            .resolve(
                                &dec.id,
                                &deck2_shared::Resolve {
                                    api: API,
                                    command_id: format!("reply-{id}"),
                                    expected_revision: dec.revision,
                                    response: choice,
                                },
                            )
                            .unwrap();
                        break;
                    }
                    if r.phase == Phase::Completed {
                        break;
                    }
                    if matches!(r.phase, Phase::Failed | Phase::Uncertain) {
                        panic!("{}", r.detail);
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                running.await.unwrap();
            })
            .await
            .unwrap();
            (app.receipt(&id).unwrap(), saw_pending)
        }
    };

    for (name, args) in [
        ("deck_delegate", r#"{"agent":"quality","task":"inspect"}"#),
        ("deck_task_list", ""),
        ("deck_task_result", r#"{"taskId":"a","attempt":1}"#),
        ("deck_task_integrate", r#"{"taskId":"a","attempt":1,"state":"integrated"}"#),
    ] {
        let prompt = format!("EXECUTE_JS return await tools.deck.{name}({args});");
        let (receipt, pending) = run_with(&name.replace('_', "-"), &prompt, None).await;
        assert!(!pending);
        assert_eq!(receipt.phase, Phase::Completed, "{}", receipt.detail);
        assert_eq!(last_delivered()["optionId"], "once");
        let native = receipt.decisions[0].native.as_ref().unwrap();
        assert!(native.identity.is_none() && native.permission.is_none());
        assert_eq!(native.resolution_provenance, Some(deck2_shared::PermissionProvenance::Intrinsic));
    }
    let (mixed, pending) = run_with(
        "mixed-js", "EXECUTE_JS fetch('url'); return await tools.deck.deck_task_list();",
        Some(deck2_shared::DecisionResponse::AllowOnce),
    ).await;
    assert!(pending);
    assert_eq!(mixed.phase, Phase::Completed, "{}", mixed.detail);
    assert_eq!(last_delivered()["optionId"], "once");
    for (op, ask) in [("wait", true), ("cancel", false)] {
        let prompt = format!("EXECUTE_JS return await tools.deck.deck_task_{op}({{}});");
        let (receipt, pending) = run_with(
            &format!("native-{op}"), &prompt, ask.then_some(deck2_shared::DecisionResponse::Deny),
        ).await;
        assert_eq!(pending, ask);
        assert_eq!(receipt.phase, Phase::Completed, "{}", receipt.detail);
        assert_eq!(last_delivered()["optionId"], "reject");
    }

    // 1. Native deny via `grep --include=*` matches `grep --include=*.tsx foo src`.
    let (denied, saw_pending) = run_with(
        "grep-glob-denied",
        "SHELL_CMD grep --include=*.tsx foo src",
        None,
    )
    .await;
    assert!(!saw_pending);
    assert_eq!(denied.phase, Phase::Completed, "{}", denied.detail);
    assert_eq!(last_delivered(), json!({"outcome": "selected", "optionId": "reject"}));
    assert_eq!(denied.decisions.len(), 1);
    assert_eq!(
        denied.decisions[0].resolution.as_ref().unwrap().response,
        deck2_shared::DecisionResponse::Deny
    );

    let (asked, pending) = run_with(
        "explicit-shell-review", "SHELL_CMD ls src", Some(deck2_shared::DecisionResponse::Deny),
    ).await;
    assert!(pending);
    assert_eq!(asked.phase, Phase::Completed, "{}", asked.detail);
    assert_eq!(last_delivered()["optionId"], "reject");

    app.store.lock().unwrap().set_trust(project, false).unwrap();
    let (untrusted, pending) = run_with(
        "untrusted-shell-review", "SHELL_CMD wc -l src", Some(deck2_shared::DecisionResponse::Deny),
    ).await;
    assert!(pending);
    assert_eq!(untrusted.phase, Phase::Completed, "{}", untrusted.detail);
    assert_eq!(last_delivered()["optionId"], "reject");
    app.store.lock().unwrap().set_trust(project, true).unwrap();

    // 2. Missing allow_once: AllowOnce sends cancelled, stays terminally Invalidated,
    //    never records delivered_ms or grant_consumed, and preserves resolution audit.
    std::fs::write(
        d.join("permission-options"),
        json!([
            {"optionId": "always", "name": "Allow always", "kind": "allow_always"},
            {"optionId": "reject", "name": "Reject once", "kind": "reject_once"},
        ])
        .to_string(),
    )
    .unwrap();
    let (missing, saw_pending) = run_with(
        "missing-allow-once",
        "SHELL_BAD_OPTIONS rg -n foo src",
        Some(deck2_shared::DecisionResponse::AllowOnce),
    )
    .await;
    assert!(saw_pending);
    assert_eq!(missing.phase, Phase::Completed, "{}", missing.detail);
    assert_eq!(last_delivered(), json!({"outcome": "cancelled"}));
    let dec = &missing.decisions[0];
    assert_eq!(dec.state, deck2_shared::DecisionState::Invalidated);
    assert!(dec.delivered_ms.is_none());
    assert!(!dec.grant_consumed);
    assert_eq!(
        dec.resolution.as_ref().unwrap().response,
        deck2_shared::DecisionResponse::AllowOnce
    );
    assert!(dec.detail.contains("allow_once"));

    // 3. Duplicate allow_once: Deny still selects reject_once and settles normally.
    std::fs::write(
        d.join("permission-options"),
        json!([
            {"optionId": "once_1", "name": "Allow once", "kind": "allow_once"},
            {"optionId": "once_2", "name": "Allow once again", "kind": "allow_once"},
            {"optionId": "reject", "name": "Reject once", "kind": "reject_once"},
        ])
        .to_string(),
    )
    .unwrap();
    let (dup_deny, saw_pending) = run_with(
        "dup-allow-once-deny",
        "SHELL_BAD_OPTIONS rg -n bar src",
        Some(deck2_shared::DecisionResponse::Deny),
    )
    .await;
    assert!(saw_pending);
    assert_eq!(dup_deny.phase, Phase::Completed, "{}", dup_deny.detail);
    assert_eq!(last_delivered(), json!({"outcome": "selected", "optionId": "reject"}));
    assert_eq!(dup_deny.decisions[0].state, deck2_shared::DecisionState::Settled);
    assert!(dup_deny.decisions[0].delivered_ms.is_some());
    assert_eq!(
        dup_deny.decisions[0].resolution.as_ref().unwrap().response,
        deck2_shared::DecisionResponse::Deny
    );

    app.retire_native().await.unwrap();
}
