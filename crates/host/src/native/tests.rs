use super::*;
use super::prepare::acknowledged_reasoning;
use super::runtime::request_rejection;
use super::dispatch::run_inner;
use super::probes::{CLAUDE_CATALOG_TIMEOUT, IMAGE_CLEANUP_GATES, PROBE_TIMEOUT};
#[cfg(target_os = "linux")]
use super::probes::{ProbeExit, probe};
#[cfg(target_os = "linux")]
use tokio::process::Command;

#[test]
fn resume_rejection_distinguishes_busy_from_missing_history() {
    let reject = |reason| request_rejection("thread/resume", Some("abc"), Some(reason));
    assert!(reject("thread abc already has an active writer").contains("another Codex client"));
    assert_eq!(reject("no rollout found for thread id abc"), "native-session-not-found");
    assert!(!reject("thread xyz already has an active writer").contains("another Codex client"));
}

// Protocol oracle: absence is unknown; only known native acknowledgement
// values establish a model-bound level, including on resumed threads.
#[test]
fn effective_reasoning_requires_native_acknowledgement() {
    for value in [json!({"model":"a"}), json!({"model":"a","reasoningEffort":null})] {
        assert!(acknowledged_reasoning(&value,"thread/start").unwrap().is_none());
    }
    assert!(acknowledged_reasoning(&json!({"model":"a","reasoningEffort":""}),"thread/start").is_err());
    assert!(acknowledged_reasoning(&json!({"reasoningEffort":"high"}),"thread/start").is_err());
    let ack=acknowledged_reasoning(&json!({"model":"b","reasoningEffort":"low"}),"thread/resume").unwrap().unwrap();
    assert_eq!(ack.model,"b");assert_eq!(ack.effort,"low");assert_eq!(ack.source,"thread/resume");
}

use std::os::unix::fs::PermissionsExt;

#[test]
fn claude_catalog_probe_has_a_longer_deadline() {
    assert_eq!(PROBE_TIMEOUT, Duration::from_secs(5));
    assert_eq!(CLAUDE_CATALOG_TIMEOUT, Duration::from_secs(20));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn stalled_claude_catalog_probe_times_out_and_reaps_its_group() {
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("probe");
    std::fs::write(
        &binary,
        "#!/bin/sh\nsleep 300 &\nprintf '%s %s\\n' \"$$\" \"$!\" > \"$0.pids\"\nwait\n",
    )
    .unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    // Use the real clock for cleanup because the kernel schedules process exits.
    let result = probe(
        Command::new(&binary),
        true,
        ProbeExit::Success,
        false,
        Duration::from_secs(1),
    )
    .await;
    assert_eq!(result.unwrap_err(), PROBE_TIMED_OUT);

    let pids = std::fs::read_to_string(binary.with_extension("pids")).unwrap();
    let pids: Vec<u32> = pids
        .split_whitespace()
        .map(|pid| pid.parse().unwrap())
        .collect();
    assert_eq!(pids.len(), 2);
    for pid in pids {
        assert!(!Path::new("/proc").join(pid.to_string()).exists(), "probe left PID {pid}");
    }
}

#[tokio::test]
async fn explicit_yolo_preserves_readonly_and_narrower_native_roles() {
    let d = tempfile::tempdir().unwrap();
    let binary = d.path().join("codex");
    std::fs::write(&binary, include_str!("../../tests/fake_session_native.py")).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut n = Native::start(&binary).await.unwrap();
    n.connected = true;
    n.set_approval_mode("yolo");
    let mut role = crate::session_roles::Role::at(d.path(), "lead").unwrap();
    for (sandbox, expected) in [
        ("read-only", ":read-only"),
        ("workspace-write", ":workspace"),
        ("danger-full-access", ":danger-full-access"),
    ] {
        role.sandbox = Some(sandbox.into());
        n.role = Some(role.clone());
        assert_eq!(n.permission_policy(false).0, expected);
        assert_eq!(n.permission_policy(false).1, "never");
        n.read_only_role = true;
        assert_eq!(
            n.permission_policy(false),
            (":read-only", "never", "readOnly")
        );
        n.read_only_role = false;
    }
    n.set_approval_mode("relay");
    assert_eq!(
        n.permission_policy(false),
        (":read-only", "on-request", "readOnly")
    );
    n.connected = false;
    n.set_approval_mode("yolo");
    assert_eq!(
        n.permission_policy(false),
        (":read-only", "never", "readOnly")
    );
    n.terminate().await.unwrap();
}
// Protects the user-approved relay baseline for Codex members (option A).
// Oracle: trusted write-capable members match the Lead's workspace-write /
// on-request; read-only roles and untrusted projects never gain writes.
#[tokio::test]
async fn trusted_write_capable_members_share_the_lead_relay_baseline() {
    let d = tempfile::tempdir().unwrap();
    let binary = d.path().join("codex");
    std::fs::write(&binary, include_str!("../../tests/fake_session_native.py")).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut n = Native::start(&binary).await.unwrap();
    let settings = crate::external_tools::Settings { codebase_memory: false, rtk: false, context7: false };
    n.connected = true;
    n.session_member = true;
    n.set_approval_mode("relay");
    n.external_tools = Some((settings.clone(), true, d.path().into()));
    assert_eq!(n.permission_policy(false), (":workspace", "on-request", "workspaceWrite"));
    n.read_only_role = true;
    assert_eq!(n.permission_policy(false), (":read-only", "never", "readOnly"));
    n.read_only_role = false;
    let mut role = crate::session_roles::Role::at(d.path(), "lead").unwrap();
    role.sandbox = Some("read-only".into());
    n.role = Some(role);
    assert_eq!(n.permission_policy(false), (":read-only", "never", "readOnly"));
    n.role = None;
    n.external_tools = Some((settings, false, d.path().into()));
    assert_eq!(n.permission_policy(false), (":read-only", "on-request", "readOnly"));
    n.terminate().await.unwrap();
}
#[tokio::test]
async fn external_path_codex_patch_requires_trusted_write_role_and_profile() {
    let (dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
    let binary = dir.path().join("codex");
    std::fs::write(&binary, include_str!("../../tests/fake_session_native.py")).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut n = Native::start(&binary).await.unwrap();
    n.connected = true;
    n.session_member = true;
    n.set_approval_mode("yolo");
    let settings = crate::external_tools::Settings {
        codebase_memory: false,
        rtk: false,
        context7: false,
    };
    n.external_tools = Some((settings, true, dir.path().into()));
    let other = crate::external_path::external_tempdir();
    let path = other.path().canonicalize().unwrap().join("change.rs");
    std::fs::write(&path, "before").unwrap();
    let params = json!({"threadId":"thread","turnId":"turn","itemId":"file",
        "changes":[{"path":path,"kind":{"type":"update"},"diff":"patch"}]});
    let decision = {
        let mut store = app.store.lock().unwrap();
        store.set_trust(&app.project, true).unwrap();
        let r = store.get("coordination-root").unwrap().unwrap();
        let mut d = crate::codex_protocol::native_decision(
            &r,
            &r.generation,
            "thread",
            "turn",
            &json!({"id":899,"method":"item/fileChange/requestApproval","params":params}),
        )
        .unwrap();
        crate::permission_bounds::correlate_files(&mut d);
        store.bind_permission(&mut d).unwrap();
        d
    };
    let allowed = |native: &Native, role: &str| {
        let mut d = decision.clone();
        d.native
            .as_mut()
            .unwrap()
            .permission
            .as_mut()
            .unwrap()
            .actor["role"] = json!(role);
        native.allow_residual_yolo(&mut d, &params, dir.path())
    };
    assert!(allowed(&n, "apply-deep"));
    assert!(!allowed(&n, "quality"));
    n.read_only_role = true;
    assert!(!allowed(&n, "apply-deep"));
    n.read_only_role = false;
    n.external_tools.as_mut().unwrap().1 = false;
    assert!(!allowed(&n, "apply-deep"));
    n.terminate().await.unwrap();
}

// DAILY52-Q01: HTTP cancellation plus unobserved reaping retain admission.
#[tokio::test]
async fn quota_cleanup_failure_retains_scope_until_reaper_confirms() {
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("codex");
    std::fs::write(
        &binary,
        r#"#!/usr/bin/python3
import json,sys,os,pathlib,time
root=pathlib.Path(__file__).parent
(root/'pid').write_text(str(os.getpid()))
for line in sys.stdin:
 v=json.loads(line)
 if v['method']=='initialized':continue
 if v['method']=='account/rateLimits/read':
  (root/'entered').touch()
  while (root/'hold').exists():time.sleep(.01)
 print(json.dumps({'id':v['id'],'result':{'rateLimits':{'planType':'pro'}}}),flush=True)
"#,
    )
    .unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    let app = App::new(
        crate::Store::open_memory("/fixture").unwrap(),
        "127.0.0.1:12345".into(),
        binary,
        None,
        "a".into(),
        "r".into(),
    );
    *app.scope_root.lock().unwrap() = Some(dir.path().join("scopes"));
    std::fs::write(dir.path().join("hold"), "").unwrap();
    let a = app.clone();
    let request = tokio::spawn(async move {
        crate::quota::refresh(axum::extract::State(a), axum::extract::Path("codex".into()))
            .await
    });
    for _ in 0..300 {
        if dir.path().join("entered").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(dir.path().join("entered").exists());
    let pid = std::fs::read_to_string(dir.path().join("pid"))
        .unwrap()
        .parse()
        .unwrap();
    let first =
        std::sync::Arc::new((tokio::sync::Notify::new(), tokio::sync::Notify::new(), true));
    IMAGE_CLEANUP_GATES
        .lock()
        .unwrap()
        .insert(pid, first.clone());
    std::fs::remove_file(dir.path().join("hold")).unwrap();
    first.0.notified().await;
    request.abort();
    let second = std::sync::Arc::new((
        tokio::sync::Notify::new(),
        tokio::sync::Notify::new(),
        false,
    ));
    IMAGE_CLEANUP_GATES
        .lock()
        .unwrap()
        .insert(pid, second.clone());
    first.1.notify_one();
    second.0.notified().await;
    assert!(app.active.lock().unwrap().contains_key("quota:codex"));
    assert!(app.scope_lock(true).is_err());
    second.1.notify_one();
    for _ in 0..300 {
        if app.active.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(app.active.lock().unwrap().is_empty());
    assert!(app.scope_lock(true).is_ok());
}
// STARTUP-Q01: default native preparation fails before turn/start for the
// historical copied-policy shape. Reopening must preserve exact receipt bytes.
#[tokio::test]
async fn legacy_failed_continuation_reopens_without_rewriting_history() {
    let root = tempfile::tempdir().unwrap();
    let binary = root.path().join("codex");
    std::fs::write(&binary, include_str!("../../tests/fake_native.py")).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(root.path().join("mode"), "normal").unwrap();
    let path = root.path().join("state.db");
    let project = root.path().to_str().unwrap();
    let app = App::new(
        crate::Store::open(&path, project).unwrap(),
        "127.0.0.1:12345".into(),
        binary.clone(),
        None,
        "admin".into(),
        "recovery".into(),
    );
    let mut command = deck2_shared::ScopedSubmit {
        api: deck2_shared::API,
        id: "previous-command".into(),
        session: app.store.lock().unwrap().session.clone(),
        prompt: "synthetic fixture".into(),
        attachments: vec![],
        mode: Mode::ReadOnly,
        fresh: true,
        queue: false,
    };
    app.store.lock().unwrap().admit(&command).unwrap();
    let (_tx, cancel) = watch::channel(false);
    run(app.clone(), command.id.clone(), binary.clone(), cancel).await;
    let previous = app.receipt(&command.id).unwrap();
    assert_eq!(previous.phase, Phase::Completed);
    command.id = "historical-mode-change".into();
    command.mode = Mode::ReviewedEdit;
    {
        let mut s = app.store.lock().unwrap();
        let project = s.project.clone();
        s.set_trust(&project, true).unwrap();
        // Recreate bytes written by the former non-fresh admission path.
        let mut r = s.admit(&command).unwrap();
        r.fresh = false;
        r.configuration = previous.configuration.clone();
        s.save(&mut r).unwrap();
    }
    let (_tx, cancel) = watch::channel(false);
    run(app.clone(), command.id.clone(), binary, cancel).await;
    let r = app.receipt(&command.id).unwrap();
    assert_eq!(r.phase, Phase::Failed);
    assert_eq!(
        r.detail,
        "Admitted native content is unavailable in this build; no fallback"
    );
    assert!(r.dispatch_ms.is_none() && r.thread.is_none() && r.turn.is_none());
    assert_eq!(
        std::fs::read_to_string(root.path().join("dispatches"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    // Every unsupported variation still rejects at the read-only boundary.
    // These are counterexamples to broad "failed means safe" compatibility.
    {
        let store = app.store.lock().unwrap();
        let original = serde_json::to_value(&r).unwrap();
        for (field, value) in [
            ("fresh", json!(true)),
            ("phase", json!("completed")),
            ("phase", json!("queued")),
            ("phase", json!("uncertain")),
            ("dispatch_ms", json!(1)),
            ("acknowledgment_ms", json!(1)),
            ("handshake_ms", json!(1)),
            ("first_output_ms", json!(1)),
            ("thread", json!("foreign-thread")),
            ("turn", json!("foreign-turn")),
            ("generation", json!("foreign-generation")),
            ("text", json!("output")),
            ("detail", json!("some other failure")),
            ("cancel_requested", json!(true)),
            ("local_tool_calls", json!(1)),
            ("mode", json!("team")),
            ("policy", json!("unknown-policy")),
        ] {
            let mut invalid = original.clone();
            invalid[field] = value;
            store
                .conn
                .execute(
                    "UPDATE receipts SET body=?1 WHERE id=?2",
                    rusqlite::params![invalid.to_string(), r.id],
                )
                .unwrap();
            assert!(
                crate::Store::inspect(&store.conn, project).is_err(),
                "accepted invalid {field}"
            );
        }
        for field in ["runner", "codex_executable", "definitions"] {
            let mut invalid = original.clone();
            invalid["configuration"][field] = if field == "definitions" {
                json!([])
            } else {
                json!(null)
            };
            store
                .conn
                .execute(
                    "UPDATE receipts SET body=?1 WHERE id=?2",
                    rusqlite::params![invalid.to_string(), r.id],
                )
                .unwrap();
            assert!(
                crate::Store::inspect(&store.conn, project).is_err(),
                "accepted invalid snapshot {field}"
            );
        }
        store
            .conn
            .execute(
                "UPDATE receipts SET body=?1 WHERE id=?2",
                rusqlite::params![original.to_string(), r.id],
            )
            .unwrap();
        store
            .conn
            .execute_batch(
                "SAVEPOINT witness; DELETE FROM receipts WHERE id='previous-command';",
            )
            .unwrap();
        assert!(
            crate::Store::inspect(&store.conn, project).is_err(),
            "missing historical witness accepted"
        );
        store
            .conn
            .execute_batch("ROLLBACK TO witness; RELEASE witness;")
            .unwrap();
        store
            .conn
            .execute_batch("SAVEPOINT future; UPDATE meta SET value='999' WHERE key='schema';")
            .unwrap();
        assert!(crate::Store::inspect(&store.conn, project).is_err());
        store
            .conn
            .execute_batch("ROLLBACK TO future; RELEASE future;")
            .unwrap();
    }
    let before: Vec<String> = app
        .store
        .lock()
        .unwrap()
        .conn
        .prepare("SELECT body FROM receipts ORDER BY rowid")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    drop(app);
    let mut s =
        crate::Store::open(&path, project).expect("legitimate failed continuation must reopen");
    let after: Vec<String> = s
        .conn
        .prepare("SELECT body FROM receipts ORDER BY rowid")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(before, after);
    assert!(s.claim_next().is_ok());
}
// ORDINARY-Q02: exercise receipt publication through real native pipes.
// Oracle: delivery must retain the admitted profile and its policy digest;
// reviewed permission must not replace ordinary provenance with legacy policy.
#[tokio::test]
async fn native_delivery_retains_admitted_profile() {
    for mode in [
        Mode::OrdinaryReadOnlyV1,
        Mode::OrdinaryReviewedV1,
        Mode::ReviewedEdit,
    ] {
        let root = tempfile::tempdir().unwrap();
        let binary = root.path().join("codex");
        let source = include_str!("../../tests/fake_native.py").replace(
            "('on-request' if mode.startswith('edit') else 'never')",
            if mode.editing() {
                "'on-request'"
            } else {
                "'never'"
            },
        );
        std::fs::write(&binary, source).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(root.path().join("mode"), "normal").unwrap();
        let project = root.path().to_str().unwrap();
        let app = App::new(
            crate::Store::open_memory(project).unwrap(),
            "127.0.0.1:12345".into(),
            binary.clone(),
            None,
            "admin".into(),
            "recovery".into(),
        );
        {
            let mut s = app.store.lock().unwrap();
            s.set_trust(project, true).unwrap();
            let session = s.session.clone();
            if mode.ordinary() {
                let configuration = s.configuration().unwrap();
                s.save_ordinary_selection(&session, 0, mode.clone(), configuration, None)
                    .unwrap();
            }
            s.admit(&deck2_shared::ScopedSubmit {
                api: deck2_shared::API,
                id: "delivery-command".into(),
                session,
                prompt: "Inspect".into(),
                attachments: vec![],
                mode: mode.clone(),
                fresh: true,
                queue: false,
            })
            .unwrap();
        }
        let (_sender, mut cancel) = watch::channel(false);
        tokio::time::timeout(
            Duration::from_secs(10),
            run_inner(&app, "delivery-command", &binary, &mut cancel),
        )
        .await
        .unwrap()
        .unwrap();
        let receipt = app.receipt("delivery-command").unwrap();
        assert_eq!(receipt.phase, Phase::Completed);
        assert!(receipt.configuration.as_ref().unwrap().delivery_observed);
        assert!(
            receipt
                .delivery
                .split_whitespace()
                .any(|word| word.trim_end_matches(';') == receipt.policy),
            "delivery lost admitted profile: {:?}",
            mode
        );
        if mode.ordinary() {
            assert!(receipt.delivery.contains(&crate::tasks::digest(
                crate::ordinary::INSTRUCTIONS.as_bytes()
            )));
            assert!(receipt.delivery.contains(if mode.editing() {
                "review each edit"
            } else {
                "Permission: read-only"
            }));
            assert!(
                receipt
                    .delivery
                    .contains("Investigator tools: not selected")
            );
        }
    }
}

// Q02: real fake-native pipes exercise production dispatch, error and task cancellation.
// Pause reaping to observe ownership while process cleanup is still unresolved.
#[tokio::test]
async fn image_files_live_until_fault_and_cancel_cleanup_settles() {
    for fault in ["error", "ack", "cancel", "uncertain"] {
        let root = tempfile::tempdir().unwrap();
        let binary = root.path().join("codex");
        let source = include_str!("../../tests/fake_native.py").replace(
            "  if mode=='lost-ack':sys.exit(0)",
            r#"  if mode=='image-fault':
   (root/'image-path.tmp').write_text(next(v['path'] for v in p['input'] if v['type']=='localImage'))
   (root/'image-path.tmp').rename(root/'image-path')
   while not (root/'release-fault').exists():time.sleep(.005)
   if (root/'fault').read_text() in ['error','uncertain']:out({'id':req['id'],'error':{'message':'fixture error'}})
   elif (root/'fault').read_text()=='ack':result(req,{'turn':{}})
   else:time.sleep(60)
   continue
  if mode=='lost-ack':sys.exit(0)"#,
        );
        std::fs::write(&binary, source).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(root.path().join("mode"), "image-fault").unwrap();
        std::fs::write(root.path().join("fault"), fault).unwrap();
        let app = App::new(
            crate::Store::open_memory(root.path().to_str().unwrap()).unwrap(),
            "127.0.0.1:12345".into(),
            binary.clone(),
            None,
            "admin".into(),
            "recovery".into(),
        );
        {
            let mut store = app.store.lock().unwrap();
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::DynamicImage::new_rgb8(7, 9)
                .write_to(&mut bytes, image::ImageFormat::Png)
                .unwrap();
            let session = store.session.clone();
            let image = store
                .upload_image(
                    &session,
                    "fault-image",
                    crate::images::validate(bytes.get_ref()).unwrap(),
                    bytes.get_ref(),
                )
                .unwrap();
            store
                .admit(&deck2_shared::ScopedSubmit {
                    api: deck2_shared::API,
                    id: "image-fault-command".into(),
                    session,
                    prompt: "inspect".into(),
                    attachments: vec![image.id],
                    mode: Mode::ReadOnly,
                    fresh: true,
                    queue: false,
                })
                .unwrap();
        }
        let (_sender, mut cancel) = watch::channel(false);
        let owned = app.clone();
        let task = tokio::spawn(async move {
            run_inner(&owned, "image-fault-command", &binary, &mut cancel).await
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            while !root.path().join("image-path").exists() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let path =
            PathBuf::from(std::fs::read_to_string(root.path().join("image-path")).unwrap());
        let pid = app
            .receipt("image-fault-command")
            .unwrap()
            .native_pid
            .unwrap();
        let gate = std::sync::Arc::new((
            tokio::sync::Notify::new(),
            tokio::sync::Notify::new(),
            fault == "uncertain",
        ));
        IMAGE_CLEANUP_GATES
            .lock()
            .unwrap()
            .insert(pid, gate.clone());
        std::fs::write(root.path().join("release-fault"), "ready").unwrap();
        if fault == "cancel" {
            task.abort();
        }
        let _ = task.await;
        tokio::time::timeout(Duration::from_secs(5), gate.0.notified())
            .await
            .unwrap();
        let retained = path.exists();
        let retry_gate = std::sync::Arc::new((
            tokio::sync::Notify::new(),
            tokio::sync::Notify::new(),
            false,
        ));
        if fault == "uncertain" {
            IMAGE_CLEANUP_GATES
                .lock()
                .unwrap()
                .insert(pid, retry_gate.clone());
        }
        gate.1.notify_one();
        if fault == "uncertain" {
            tokio::time::timeout(Duration::from_secs(5), retry_gate.0.notified())
                .await
                .unwrap();
            let retry_retained = path.exists();
            retry_gate.1.notify_one();
            assert!(
                retry_retained,
                "unknown cleanup discarded images before retry settlement"
            );
        }
        assert!(retained, "image removed before {fault} cleanup settled");
        tokio::time::timeout(Duration::from_secs(5), async {
            while path.exists() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
    }
}
// S1-Q03: prove bytes were consumed before dropping the read future, then
// resume the same framed notification through actual OS pipes.
#[tokio::test]
async fn consumed_prefix_survives_cancelled_read_future() {
    let root = tempfile::tempdir().unwrap();
    let binary = root.path().join("wire");
    let ready = root.path().join("prefix-ready");
    std::fs::write(
        &binary,
        r#"#!/usr/bin/env python3
import sys
sys.stdout.write('{"method":"split",');sys.stdout.flush()
open(READY, 'w').close()
sys.stdin.readline()
sys.stdout.write('"params":{"delta":"intact"}}\n');sys.stdout.flush()
sys.stdin.readline()
"#
        .replace("READY", &format!("{:?}", ready)),
    )
    .unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut native = Native::start(&binary).await.unwrap();
    // Establish the pipe precondition before testing cancellation. The old
    // 100 ms window accidentally included Python startup under build load.
    tokio::time::timeout(Duration::from_secs(5), async {
        while !ready.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(100), native.read_wire())
            .await
            .is_err()
    );
    assert_eq!(native.partial, br#"{"method":"split","#);
    native.write(json!({"continue":true})).await.unwrap();
    let value = native.read_wire().await.unwrap();
    assert_eq!(value, json!({"method":"split","params":{"delta":"intact"}}));
    assert!(native.partial.is_empty());
}
