use super::*;
use deck2_shared::{API, Mode, RunnerBinding, ScopedSubmit};
use std::os::unix::fs::symlink;

fn executable(path: &Path, script: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

fn fixture(dir: &Path) -> App {
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = dir.join("codex");
    executable(
        &path,
        "if [ \"$1\" = '--version' ]; then echo 'codex-cli 0.166.0'; else exit 2; fi",
    );
    let store = Store::open(&dir.join("state.db"), dir.to_str().unwrap()).unwrap();
    let mut configuration = store.configuration().unwrap();
    let hash = file_digest(&path).unwrap();
    configuration.runner = Some(RunnerBinding {
        path: path.to_str().unwrap().into(),
        executable: hash.clone(),
        ownership: "external_unknown".into(),
        model: None,
        qualification: crate::runner_management::QUALIFICATION.into(),
        catalog: None,
    });
    configuration.codex_executable = Some(hash);
    configuration.revision = store.next_configuration_revision().unwrap();
    store.save_configuration(&configuration).unwrap();
    App::new(
        store,
        "fixture".into(),
        path,
        None,
        "admin".into(),
        "recovery".into(),
    )
}

fn operation(app: &App, phase: &str) -> Update {
    Update {
        id: uuid::Uuid::new_v4().to_string(),
        project: app.project.clone(),
        target: "codex".into(),
        installation_id: installation_id("codex", &app.binary),
        identity: Identity::read(app.binary.clone()).unwrap(),
        expected_revision: app.store.lock().unwrap().configuration().unwrap().revision,
        phase: phase.into(),
        detail: String::new(),
        output: String::new(),
        pid: None,
        boot: crate::platform::process::boot_id().ok(),
        result: None,
        installed: None,
        requires_qualification: false,
        result_qualified: false,
        process_settled: false,
        updater_error: None,
        recovery_deadline_ms: None,
    }
}

#[tokio::test]
async fn fixed_commands_and_prefix_ownership() {
    let dir = tempfile::tempdir().unwrap();
    let prefix = dir.path();
    let package = prefix.join("lib/node_modules/@openai/codex");
    let installed = package.join("bin/codex.js");
    executable(&installed, "exit 0");
    std::fs::write(
        package.join("package.json"),
        r#"{"name":"@openai/codex","bin":{"codex":"bin/codex.js"}}"#,
    )
    .unwrap();
    let npm = prefix.join("lib/node_modules/npm/bin/npm-cli.js");
    executable(
        &npm,
        &format!(
            r#"if [ "$1" = prefix ] && [ "$2" = -g ]; then echo '{}'; else printf '%s\n' "$@"; fi"#,
            prefix.display()
        ),
    );
    std::fs::create_dir(prefix.join("bin")).unwrap();
    symlink(&npm, prefix.join("bin/npm")).unwrap();
    let launcher = prefix.join("bin/codex");
    symlink(&installed, &launcher).unwrap();
    let identity = Identity::read(launcher.clone()).unwrap();
    let cmd = npm_update_command(&identity, prefix, prefix).await.unwrap();
    assert_eq!(
        cmd.as_std().get_program(),
        prefix.join("bin/npm").as_os_str()
    );
    let mut output = String::new();
    run_process(
        cmd,
        Duration::from_secs(2),
        |_| Ok(()),
        |s| {
            output.push_str(s);
            Ok(())
        },
    )
    .await
    .unwrap();
    assert_eq!(
        output.lines().collect::<Vec<_>>(),
        ["install", "-g", "@openai/codex"]
    );

    executable(&npm, "echo /some-other-prefix");
    assert!(npm_update_command(&identity, prefix, prefix).await.is_err());
    let other = prefix.join("other/codex");
    executable(&other, "exit 0");
    std::fs::remove_file(&launcher).unwrap();
    symlink(&other, &launcher).unwrap();
    assert!(npm_command(&Identity::read(launcher).unwrap(), prefix, prefix).is_err());

    let native = prefix.join("agy");
    executable(
        &native,
        "[ \"$#\" = 1 ] && [ \"$1\" = update ] && ! read line && [ \"$PWD\" = / ]",
    );
    let cmd = native_update_command(&Identity::read(native).unwrap(), prefix).unwrap();
    run_process(cmd, Duration::from_secs(2), |_| Ok(()), |_| Ok(()))
        .await
        .unwrap();
}

#[tokio::test]
async fn nonzero_exit_and_timeout_settle_process_group() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("helper");
    executable(&path, "exit 42");
    let mut group = None;
    let result = run_process(
        update_command(&path, dir.path()).unwrap(),
        Duration::from_secs(2),
        |child| {
            group = child.id();
            Ok(())
        },
        |_| Ok(()),
    )
    .await;
    assert!(result.is_err());
    assert!(crate::claude::process_group_stopped(group.unwrap() as i32));

    executable(&path, "/bin/sleep 10 &\nwait");
    let mut group = None;
    let result = run_process(
        update_command(&path, dir.path()).unwrap(),
        Duration::from_millis(250),
        |child| {
            group = child.id();
            Ok(())
        },
        |_| Ok(()),
    )
    .await;
    assert!(result.is_err());
    assert!(crate::claude::process_group_stopped(group.unwrap() as i32));
}

#[test]
fn release_response_is_tied_to_package_and_cache_to_exact_digest() {
    assert_eq!(
        release_version(br#"{"version":"2.0.0","name":"@openai/codex"}"#).unwrap(),
        "2.0.0"
    );
    assert!(release_version(br#"{"version":"2.0.0","name":"different"}"#).is_err());
    assert!(release_version(br#"{"version":"latest","name":"@openai/codex"}"#).is_err());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("codex");
    executable(&path, "exit 0");
    let before = Identity::read(path.clone()).unwrap();
    let cached = Installation {
        id: installation_id("codex", &path),
        revision: before.revision(),
        identity: before.clone(),
        target: "codex".into(),
        method: Method::Npm,
        installed: Some("codex-cli 1.0.0".into()),
        available: Some("2.0.0".into()),
        checked_ms: Some(now()),
        retry_ms: 0,
        stamp: stamp(&path),
        failures: 0,
        offline: false,
    };
    assert!(cached_for(Some(cached.clone()), &before).is_some());
    executable(&path, "exit 1");
    assert!(cached_for(Some(cached), &Identity::read(path).unwrap()).is_none());
}

#[tokio::test]
async fn first_check_and_update_history_survive_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let app = fixture(dir.path());
    let mut first = operation(&app, "waiting");
    first.id = "z-first".into();
    let mut second = operation(&app, "waiting");
    second.id = "a-second".into();

    assert!(app.store.lock().unwrap().held_updates().unwrap().is_empty());
    check(&app, "codex", true).await.unwrap();
    {
        let store = app.store.lock().unwrap();
        assert!(store.updates().unwrap().is_empty());
        store.save_update(&first).unwrap();
        store.save_update(&second).unwrap();
        first.phase = "qualifying".into();
        store.save_update(&first).unwrap();
    }
    drop(app);

    let reopened = Store::open(&dir.path().join("state.db"), dir.path().to_str().unwrap()).unwrap();
    let cached = reopened
        .update_checks(&first.installation_id)
        .unwrap()
        .unwrap();
    assert_eq!(cached.installed.as_deref(), Some("codex-cli 0.166.0"));
    let held = reopened.held_updates().unwrap();
    assert_eq!(
        held.iter().map(|op| op.id.as_str()).collect::<Vec<_>>(),
        [second.id.as_str(), first.id.as_str()]
    );
    assert_eq!(held[1].phase, "qualifying");
}

#[tokio::test]
async fn successful_updater_exit_with_failed_qualification_keeps_dispatch_held() {
    let dir = tempfile::tempdir().unwrap();
    let app = fixture(dir.path());
    let mut op = operation(&app, "qualifying");
    op.requires_qualification = true;
    op.process_settled = true;
    let updater = dir.path().join("updater");
    executable(&updater, "exit 0");
    run_process(
        update_command(&updater, dir.path()).unwrap(),
        Duration::from_secs(2),
        |_| Ok(()),
        |_| Ok(()),
    )
    .await
    .unwrap();
    work(app.clone(), op, true).await;
    {
        let store = app.store.lock().unwrap();
        let result = store.updates().unwrap().remove(0);
        assert_eq!(result.phase, "failed");
        assert!(result.installed.is_some());
        assert!(!result.result_qualified);
        assert!(store.runner_update_blocker(&app.binary).unwrap().is_some());
    }
    std::fs::write(&app.binary, include_bytes!("../../../scripts/fixtures/s7-codex.py")).unwrap();
    start_checks(&app, true);
    start_checks(&app, true);
    let saved = wait_for_qualification(&app).await;
    assert_eq!(saved.phase, "interrupted");
    assert!(!saved.holds());
}

#[tokio::test]
async fn persisted_reservation_blocks_queue_and_restart_settles_once() {
    exercise_queue_after_update(true).await;
}

#[tokio::test]
async fn failed_updater_with_usable_replacement_releases_queue_once() {
    exercise_queue_after_update(false).await;
}

async fn exercise_queue_after_update(interrupted: bool) {
    let dir = tempfile::tempdir().unwrap();
    let app = fixture(dir.path());
    let mut op = operation(&app, "waiting");
    let scoped = {
        let mut store = app.store.lock().unwrap();
        let session = store
            .create_session(
                &serde_json::from_value(serde_json::json!({
                    "api": API, "id": "update-queue", "title": "Update fixture",
                    "members": {"lead": {"runnerId":"codex","modelId":"gpt-6.1-sol"}}
                }))
                .unwrap(),
            )
            .unwrap();
        let scoped = ScopedSubmit {
            api: API,
            id: "waiting-input".into(),
            session: session.id,
            mode: Mode::SessionV1,
            prompt: "queued during update".into(),
            fresh: true,
            queue: true,
            attachments: vec![],
        };
        let mut active = scoped.clone();
        active.id = "interrupted-turn".into();
        active.queue = false;
        let mut started = store.admit(&active).unwrap();
        started.phase = Phase::Uncertain;
        started.dispatch_ms = Some(now());
        store.save(&mut started).unwrap();
        store.save_update(&op).unwrap();
        assert!(in_use(&app, &store, &app.active.lock().unwrap(), &op).unwrap());
        let queued = store.admit(&scoped).unwrap();
        assert_eq!(queued.phase, Phase::Queued);
        assert!(store.claim_next().unwrap().is_none());
        // Existing restart recovery confirms the old native process stopped.
        started.phase = Phase::Failed;
        store.save(&mut started).unwrap();
        assert!(store.claim_next().unwrap().is_none());
        scoped
    };
    let updater = dir.path().join("fake-package-updater");
    executable(
        &updater,
        &format!(
            "printf x >> '{}'; exit {}",
            dir.path().join("updates").display(),
            if interrupted { 0 } else { 17 }
        ),
    );
    let mut command = update_command(&updater, dir.path()).unwrap();
    let process_file = app
        .store
        .lock()
        .unwrap()
        .updater_processes()
        .unwrap()
        .lock(&op.id)
        .unwrap();
    record_process(&mut command, process_file);
    op.phase = "spawning".into();
    op.requires_qualification = true;
    app.store.lock().unwrap().save_update(&op).unwrap();
    let exit = run_process(command, Duration::from_secs(2), |_| Ok(()), |_| Ok(())).await;
    if interrupted {
        exit.as_ref().unwrap();
    } else {
        assert!(exit.as_ref().unwrap_err().contains("17"));
    }
    // Replace the installation as a package manager would. On restart the
    // supervisor has no recorded exit and must not infer success.
    std::fs::write(
        &app.binary,
        include_bytes!("../../../scripts/fixtures/s7-codex.py"),
    )
    .unwrap();
    let updated = file_digest(&app.binary).unwrap();
    assert_ne!(op.identity.digest, updated);
    let app = if interrupted {
        drop(app);
        App::new(
            Store::open(&dir.path().join("state.db"), dir.path().to_str().unwrap()).unwrap(),
            "fixture".into(),
            dir.path().join("codex"),
            None,
            "admin".into(),
            "recovery".into(),
        )
    } else {
        app
    };
    assert!(app.store.lock().unwrap().claim_next().unwrap().is_none());
    app.store.lock().unwrap().conn.execute_batch(
        "CREATE TABLE qualified_phases(phase TEXT);
         CREATE TRIGGER record_qualification AFTER UPDATE ON runner_updates
         WHEN json_extract(NEW.body, '$.result_qualified')
         BEGIN INSERT INTO qualified_phases VALUES(json_extract(NEW.body, '$.phase')); END;"
    ).unwrap();
    if interrupted {
        let mut persisted = app.store.lock().unwrap().updates().unwrap().remove(0);
        recover(&app, &mut persisted).await.unwrap();
    } else {
        qualify(&app, &mut op, Some(exit)).await.unwrap();
    }
    let mut store = app.store.lock().unwrap();
    let mut claimed = store.claim_next().unwrap().unwrap();
    assert_eq!(claimed.id, scoped.id);
    store.validate_snapshot(claimed.configuration.as_ref().unwrap()).unwrap();
    assert_eq!(
        claimed.configuration.as_ref().unwrap().codex_executable.as_deref(),
        Some(updated.as_str())
    );
    assert_eq!(
        store
            .get("interrupted-turn")
            .unwrap()
            .unwrap()
            .configuration
            .unwrap()
            .codex_executable
            .as_deref(),
        Some(op.identity.digest.as_str())
    );
    assert_eq!(std::fs::read(dir.path().join("updates")).unwrap(), b"x");
    assert!(store.claim_next().unwrap().is_none());
    assert_eq!(
        store.get("interrupted-turn").unwrap().unwrap().phase,
        Phase::Failed
    );
    assert_eq!(original_runner_pin(&store.conn, &scoped.id).unwrap().unwrap().executable,
        op.identity.digest);
    claimed.phase = Phase::Completed;
    claimed.dispatch_ms = Some(now());
    store.save(&mut claimed).unwrap();
    drop(store);
    drop(app);
    let mut reopened = Store::open(&dir.path().join("state.db"), dir.path().to_str().unwrap()).unwrap();
    let phases: String = reopened.conn.query_row(
        "SELECT group_concat(phase) FROM qualified_phases", [], |row| row.get(0)
    ).unwrap();
    assert_eq!(phases, if interrupted { "interrupted" } else { "failed" });
    let saved = reopened.updates().unwrap().remove(0);
    assert_eq!(saved.phase, phases);
    if !interrupted {
        assert!(saved.detail.contains("17"));
    }
    let durable = reopened.get(&scoped.id).unwrap().unwrap();
    assert_eq!(durable.phase, Phase::Completed);
    assert_eq!(durable.attempt, claimed.attempt);
    assert!(reopened.claim_next().unwrap().is_none());
}

#[tokio::test]
async fn default_codex_admission_and_claim_respect_maintenance() {
    let dir = tempfile::tempdir().unwrap();
    let app = fixture(dir.path());
    let mut op = operation(&app, "waiting");
    let input = {
        let mut store = app.store.lock().unwrap();
        // A persisted Codex registration can have a digest before an explicit
        // launcher selection exists, while execution uses the daemon launcher.
        let mut configuration = store.configuration().unwrap();
        configuration.runner = None;
        configuration.revision = store.next_configuration_revision().unwrap();
        store.save_configuration(&configuration).unwrap();
        op.expected_revision = configuration.revision;
        let session = store.create_session(&serde_json::from_value(serde_json::json!({
            "api": API, "id": "default-codex", "title": "Default Codex",
            "members": {"lead": {"runnerId":"codex","modelId":"gpt-6.1-sol"}}
        })).unwrap()).unwrap();
        let input = ScopedSubmit {
            api: API, id: "default-queued-input".into(), session: session.id,
            mode: Mode::SessionV1, prompt: "First".into(), fresh: true,
            queue: true, attachments: vec![],
        };
        let queued = store.admit(&input).unwrap();
        assert!(queued.configuration.as_ref().unwrap().runner.is_none());
        let mut second = input.clone();
        second.id = "default-next-input".into();
        second.prompt = "Second".into();
        store.admit(&second).unwrap();
        let alternate = dir.path().join("other/codex");
        executable(&alternate, "exit 0");
        let mut other = configuration.clone();
        other.revision = store.next_configuration_revision().unwrap();
        let other_pin = default_pin(Some(&alternate), Some(&file_digest(&alternate).unwrap())).unwrap();
        other.codex_executable = Some(other_pin.executable.clone());
        other.runner = Some(other_pin);
        store.save_configuration(&other).unwrap();
        let other_session = store.create_session(&serde_json::from_value(serde_json::json!({
            "api": API, "id": "other-codex", "title": "Other Codex",
            "members": {"lead": {"runnerId":"codex","modelId":"gpt-6.1-sol"}}
        })).unwrap()).unwrap();
        let mut independent = input.clone();
        independent.id = "other-queued-input".into();
        independent.session = other_session.id;
        store.admit(&independent).unwrap();
        configuration.revision = store.next_configuration_revision().unwrap();
        store.save_configuration(&configuration).unwrap();
        op.expected_revision = configuration.revision;
        store.save_update(&op).unwrap();
        let mut unblocked = store.claim_next().unwrap().unwrap();
        assert_eq!(unblocked.id, independent.id);
        unblocked.phase = Phase::Completed;
        store.save(&mut unblocked).unwrap();
        assert!(store.claim_next().unwrap().is_none());
        let mut direct = input.clone();
        direct.id = "default-direct-input".into();
        direct.queue = false;
        assert!(store.admit(&direct).is_err());
        assert!(store.get(&direct.id).unwrap().is_none());
        input
    };
    drop(app);
    let app = App::new(
        Store::open(&dir.path().join("state.db"), dir.path().to_str().unwrap()).unwrap(),
        "fixture".into(), dir.path().join("codex"), None, "admin".into(), "recovery".into(),
    );
    assert!(app.store.lock().unwrap().configuration().unwrap().runner.is_none());
    assert!(app.store.lock().unwrap().claim_next().unwrap().is_none());
    recover(&app, &mut op).await.unwrap();
    let mut store = app.store.lock().unwrap();
    let mut first = store.claim_next().unwrap().unwrap();
    assert_eq!(first.id, input.id);
    assert!(store.claim_next().unwrap().is_none());
    first.phase = Phase::Completed;
    store.save(&mut first).unwrap();
    assert_eq!(store.claim_next().unwrap().unwrap().id, "default-next-input");
    assert!(store.claim_next().unwrap().is_none());
}

#[tokio::test]
async fn expired_recovery_without_process_identity_keeps_the_reservation() {
    let dir = tempfile::tempdir().unwrap();
    let app = fixture(dir.path());
    let mut op = operation(&app, "updating");
    op.pid = Some(std::process::id() as i32);
    op.requires_qualification = true;
    op.recovery_deadline_ms = Some(0);
    app.store.lock().unwrap().save_update(&op).unwrap();
    tokio::time::timeout(Duration::from_millis(500), work(app.clone(), op, true))
        .await.expect("ambiguous recovery must settle to an actionable state");
    let store = app.store.lock().unwrap();
    let pending = store.updates().unwrap().remove(0);
    assert_eq!(pending.phase, "failed");
    assert!(pending.pid.is_some());
    assert!(store.runner_update_blocker(&app.binary).unwrap().is_some());
}

#[tokio::test]
async fn recovery_rechecks_a_spawning_record_with_no_boot_or_leader_identity() {
    let dir = tempfile::tempdir().unwrap();
    let app = fixture(dir.path());
    let mut op = operation(&app, "spawning");
    op.boot = None;
    op.requires_qualification = true;
    op.recovery_deadline_ms = Some(0);
    // An absent record does not prove there was no fork.
    assert!(recover(&app, &mut op).await.is_err());
    let updater = dir.path().join("fake-updater");
    let marker = dir.path().join("invocations");
    executable(&updater, &format!("echo once >> '{}'\nexec /bin/sleep 30", marker.display()));
    let mut command = update_command(&updater, dir.path()).unwrap();
    record_process(&mut command, app.store.lock().unwrap().updater_processes().unwrap().lock(&op.id).unwrap());
    app.store.lock().unwrap().save_update(&op).unwrap();
    let mut child = command.spawn().unwrap();
    drop(command);
    let pid = child.id().unwrap() as i32;
    tokio::time::timeout(Duration::from_secs(2), async {
        while !marker.exists() { tokio::time::sleep(Duration::from_millis(10)).await; }
    }).await.unwrap();
    let held = recover(&app, &mut op).await;
    assert!(held.is_err());
    assert_eq!(op.pid, Some(pid));
    assert!(child.try_wait().unwrap().is_none());
    assert!(app.store.lock().unwrap().runner_update_blocker(&app.binary).unwrap().is_some());

    child.kill().await.unwrap();
    child.wait().await.unwrap();
    std::fs::write(&app.binary, include_bytes!("../../../scripts/fixtures/s7-codex.py")).unwrap();
    recover(&app, &mut op).await.unwrap();
    assert!(app.store.lock().unwrap().runner_update_blocker(&app.binary).unwrap().is_none());
    assert_eq!(std::fs::read_to_string(marker).unwrap(), "once\n");
}

#[test]
fn member_claim_follows_qualified_symlink_transition() {
    let dir = tempfile::tempdir().unwrap();
    let app = fixture(dir.path());
    let old = dir.path().join("old/codex");
    std::fs::create_dir(old.parent().unwrap()).unwrap();
    std::fs::rename(&app.binary, &old).unwrap();
    symlink(&old, &app.binary).unwrap();
    let mut op = operation(&app, "updating");

    let mut store = app.store.lock().unwrap();
    let mut c = store.configuration().unwrap();
    c.runner.as_mut().unwrap().path = old.to_str().unwrap().into();
    c.revision = store.next_configuration_revision().unwrap();
    store.save_configuration(&c).unwrap();
    let session = store.create_session(&serde_json::from_value(serde_json::json!({
        "api": API, "id": "waiting-member", "title": "Waiting member",
        "members": {
            "lead": {"runnerId":"codex","modelId":"gpt-6.1-sol"},
            "apply-deep": {"runnerId":"codex","modelId":"gpt-6.1-sol"}
        }
    })).unwrap()).unwrap();
    let mut lead = store.admit(&ScopedSubmit {
        api: API, id: "member-lead".into(), session: session.id,
        mode: Mode::SessionV1, prompt: "Coordinate".into(), fresh: true,
        queue: false, attachments: vec![],
    }).unwrap();
    lead.phase = Phase::Running;
    lead.generation = "fixture-generation".into();
    lead.thread = Some("member-thread".into());
    lead.turn = Some("member-turn".into());
    store.save(&mut lead).unwrap();
    let accepted = crate::session_tasks::tool(
        &mut store, &lead.id, "deck_delegate",
        &serde_json::json!({"agent":"apply-deep","task":"Inspect the fixture"}), "update-member",
    ).unwrap();
    let task = store.task(accepted["taskId"].as_str().unwrap()).unwrap();
    let original = &task.attempts[0];
    lead.phase = Phase::Completed;
    store.save(&mut lead).unwrap();
    store.save_update(&op).unwrap();
    let live = Default::default();
    assert!(store.claim_configured_member("", &live, 1, Some(1)).unwrap().is_none());

    let new = dir.path().join("new/codex");
    executable(&new, "exit 0");
    std::fs::remove_file(&app.binary).unwrap();
    symlink(&new, &app.binary).unwrap();
    op.result = Some(Identity::read(app.binary.clone()).unwrap());
    op.result_qualified = true;
    op.phase = "applied".into();
    store.save_update(&op).unwrap();
    let mut next = op.clone();
    next.id = uuid::Uuid::new_v4().to_string();
    next.identity = op.result.clone().unwrap();
    next.result_qualified = false;
    next.result = None;
    next.phase = "waiting".into();
    store.save_update(&next).unwrap();
    assert!(store.claim_configured_member("", &live, 1, Some(1)).unwrap().is_none());
    next.phase = "interrupted".into();
    store.save_update(&next).unwrap();
    let claimed = store.claim_configured_member("", &live, 1, Some(1)).unwrap().unwrap();
    let attempt = &claimed.attempts[0];
    assert_eq!(attempt.id, original.id);
    assert_eq!(attempt.authority, original.authority);
    let snapshot = attempt.configuration.as_ref().unwrap();
    let binding = snapshot.runner.as_ref().unwrap();
    assert_eq!(Path::new(&binding.path), new);
    assert_eq!(binding.executable, file_digest(&new).unwrap());
    assert_eq!(binding.executable, attempt.provenance.executable);
    store.validate_snapshot(snapshot).unwrap();
    assert!(store.claim_configured_member("", &live, 1, Some(1)).unwrap().is_none());
}

#[tokio::test]
async fn qualifying_codex_reprobes_when_the_launcher_bytes_stay_equal() {
    let dir = tempfile::tempdir().unwrap();
    let app = fixture(dir.path());
    let runtime = dir.path().join("native-codex");
    executable(&runtime, "echo 'codex-cli 0.166.0'");
    executable(&app.binary, &format!(r#"exec '{}' "$@""#, runtime.display()));
    let (_, before) = crate::native::qualify_version(&app.binary).await.unwrap();
    assert_eq!(before.to_string(), "0.166.0");
    let mut op = operation(&app, "qualifying");
    op.requires_qualification = true;
    op.process_settled = true;
    executable(&runtime, "echo 'codex-cli 0.172.0'");
    assert_eq!(Identity::read(app.binary.clone()).unwrap(), op.identity);
    qualify(&app, &mut op, Some(Err("updater failed".into())))
        .await
        .expect_err("version alone cannot qualify the runtime");
    assert_eq!(op.installed.as_deref(), Some("codex-cli 0.172.0"));
    assert!(op.requires_qualification);
    std::fs::write(&runtime, include_bytes!("../../../scripts/fixtures/s7-codex.py")).unwrap();
    let mut op = app.store.lock().unwrap().updates().unwrap().remove(0);
    recover(&app, &mut op).await.unwrap();
    assert_eq!(op.phase, "failed");
    assert_eq!(op.detail, "updater failed");
    assert!(op.result_qualified);
    assert_eq!(op.result.unwrap().digest, op.identity.digest);
}

#[test]
fn native_installations_retain_their_launcher_path_policy() {
    let dir = tempfile::tempdir().unwrap();
    let app = fixture(dir.path());
    let new = dir.path().join("new/runner");
    executable(&new, "exit 0");

    for (target, expect_canonical) in [("agy", true), ("claude", false)] {
        let launcher = dir.path().join(target);
        executable(&launcher, "exit 1");
        let mut op = operation(&app, "applied");
        op.target = target.into();
        op.identity = Identity::read(launcher.clone()).unwrap();
        let mut pin = default_pin(Some(&launcher), Some(&op.identity.digest)).unwrap();
        std::fs::remove_file(&launcher).unwrap();
        symlink(&new, &launcher).unwrap();
        op.result = Some(Identity::read(launcher.clone()).unwrap());
        assert!(op.advance_pin(&mut pin));
        assert_eq!(Path::new(&pin.path), if expect_canonical { &new } else { &launcher });
        assert_eq!(pin.executable, file_digest(&new).unwrap());
    }
}

#[tokio::test]
async fn failed_native_updates_require_readiness_even_with_unchanged_launchers() {
    const CHILD: &str = "DECK_TEST_NATIVE_UPDATE_HOME";
    let Some(home) = std::env::var_os(CHILD) else {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "runner_updates::tests::failed_native_updates_require_readiness_even_with_unchanged_launchers"])
            .env(CHILD, &home)
            .env("HOME", &home)
            .env("PATH", home.join(".local/bin"))
            .output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
        assert!(home.join("state.db").exists(), "child test did not run");
        return;
    };
    let home = PathBuf::from(home);
    let app = fixture(&home);
    for target in ["claude", "agy"] {
        let path = home.join(".local/bin").join(target);
        let script = r#"case "$1" in
            update) echo update >> "$0.calls"; exit 17 ;;
            --version) echo 1.0 ;;
            *) exit 1 ;;
        esac"#;
        if target == "claude" {
            let version = home.join(".local/share/claude/versions/1");
            executable(&version, script);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            symlink(version, &path).unwrap();
        } else {
            executable(&path, script);
        }
        let mut op = operation(&app, "waiting");
        op.target = target.into();
        op.identity = Identity::read(path.clone()).unwrap();
        op.installation_id = installation_id(target, &path);
        app.store.lock().unwrap().save_update(&op).unwrap();
        work(app.clone(), op, false).await;
        let store = app.store.lock().unwrap();
        let saved = store.updates().unwrap().into_iter().find(|op| op.target == target).unwrap();
        assert!(saved.detail.contains("17"), "{}", saved.detail);
        assert_eq!(saved.phase, "failed");
        assert!(store.runner_update_blocker(&path).unwrap().is_some(), "{target}");
        assert_eq!(saved.installed.as_deref(), Some("1.0"));
        assert_eq!(std::fs::read_to_string(path.with_extension("calls")).unwrap(), "update\n");
        assert!(!saved.result_qualified);
    }
}

#[tokio::test]
async fn rejected_qualification_rolls_back_pin_and_preserves_hold_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let app = fixture(dir.path());
    let mut op = operation(&app, "updating");
    op.requires_qualification = true;
    {
        let store = app.store.lock().unwrap();
        store.save_update(&op).unwrap();
        store.conn.execute_batch(
            "CREATE TEMP TRIGGER reject_qualification BEFORE UPDATE ON runner_updates
             WHEN json_extract(NEW.body, '$.result_qualified')
             BEGIN SELECT RAISE(ABORT, 'simulated write failure'); END;"
        ).unwrap();
    }
    std::fs::write(&app.binary, include_bytes!("../../../scripts/fixtures/s7-codex.py")).unwrap();
    let error = qualify(&app, &mut op, Some(Err("update failed".into())))
        .await
        .unwrap_err();
    assert_eq!(error, "Cannot persist runner update");
    assert!(op.holds() && !op.result_qualified);
    drop(app);

    let store = Store::open(&dir.path().join("state.db"), dir.path().to_str().unwrap()).unwrap();
    assert_eq!(store.configuration().unwrap().runner.unwrap().executable, op.identity.digest);
    assert!(store.runner_update_blocker(&op.identity.path).unwrap().is_some());
    let saved = store.updates().unwrap().remove(0);
    assert!(!saved.result_qualified);
    assert_eq!(saved.updater_error.as_deref(), Some("update failed"));
}

async fn wait_for_qualification(app: &App) -> Update {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let saved = app.store.lock().unwrap().updates().unwrap().remove(0);
            if saved.result_qualified {
                break saved;
            }
            assert!(saved.holds());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("the verified runner must release its hold")
}

#[tokio::test]
async fn startup_retries_only_readiness_for_a_settled_failure() {
    let dir = tempfile::tempdir().unwrap();
    let app = fixture(dir.path());
    let mut op = operation(&app, "failed");
    op.process_settled = true;
    op.requires_qualification = true;
    op.updater_error = Some("update exited 17".into());
    app.store.lock().unwrap().save_update(&op).unwrap();
    let runner = dir.path().join("runtime");
    std::fs::write(&runner, include_bytes!("../../../scripts/fixtures/s7-codex.py")).unwrap();
    executable(&app.binary, &format!(r#"
        if [ "$1" = update ]; then echo replay >> '{0}/updates'; exit 1; fi
        if [ ! -f '{0}/probed' ]; then echo first > '{0}/probed'; exit 1; fi
        exec /usr/bin/python3 '{0}/runtime' "$@"
    "#, dir.path().display()));
    drop(app);
    let app = App::new(
        Store::open(&dir.path().join("state.db"), dir.path().to_str().unwrap()).unwrap(),
        "fixture".into(), dir.path().join("codex"), None, "admin".into(), "recovery".into(),
    );
    recover_updates(&app).unwrap();
    let saved = wait_for_qualification(&app).await;
    assert_eq!(saved.phase, "failed");
    assert_eq!(saved.detail, "update exited 17");
    assert!(!saved.holds());
    assert!(dir.path().join("probed").exists());
    assert!(!dir.path().join("updates").exists());
}

#[tokio::test]
async fn qualification_commit_failure_stops_worker_before_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let app = fixture(dir.path());
    let mut op = operation(&app, "qualifying");
    op.process_settled = true;
    op.requires_qualification = true;
    {
        let store = app.store.lock().unwrap();
        store.save_update(&op).unwrap();
        store.conn.execute_batch(
            "PRAGMA foreign_keys=ON;
             CREATE TEMP TABLE parent(id INTEGER PRIMARY KEY);
             CREATE TEMP TABLE child(id INTEGER REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED);
             CREATE TEMP TRIGGER fail_commit AFTER UPDATE ON runner_updates
             WHEN json_extract(NEW.body, '$.result_qualified')
             BEGIN INSERT INTO child VALUES(1); END;"
        ).unwrap();
    }
    std::fs::write(&app.binary, include_bytes!("../../../scripts/fixtures/s7-codex.py")).unwrap();
    work(app.clone(), op.clone(), true).await;
    let store = app.store.lock().unwrap();
    assert!(store.conn.is_autocommit());
    assert_eq!(store.configuration().unwrap().runner.unwrap().executable, op.identity.digest);
    assert!(store.runner_update_blocker(&app.binary).unwrap().is_some());
    assert!(!app.persistence_available());
    assert_eq!(store.updates().unwrap().remove(0).phase, "qualifying");
}
