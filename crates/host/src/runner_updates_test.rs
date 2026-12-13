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
        process_start: None,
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
async fn successful_updater_exit_with_failed_qualification_keeps_dispatch_held() {
    let dir = tempfile::tempdir().unwrap();
    let app = fixture(dir.path());
    let mut op = operation(&app, "qualifying");
    op.requires_qualification = true;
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
    let store = app.store.lock().unwrap();
    let result = store.updates().unwrap().remove(0);
    assert_eq!(result.phase, "failed");
    assert!(result.installed.is_some());
    assert!(!result.result_qualified);
    assert!(store.runner_update_blocker(&app.binary).unwrap().is_some());
}

#[tokio::test]
async fn persisted_reservation_blocks_queue_and_restart_settles_once() {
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
        &format!("printf x >> '{}'", dir.path().join("updates").display()),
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
    run_process(command, Duration::from_secs(2), |_| Ok(()), |_| Ok(()))
        .await
        .unwrap();
    // Replace the installation as a package manager would. The supervisor
    // stopped before recording the updater exit or publishing this binding.
    std::fs::write(
        &app.binary,
        include_bytes!("../../../scripts/fixtures/s7-codex.py"),
    )
    .unwrap();
    let updated = file_digest(&app.binary).unwrap();
    assert_ne!(op.identity.digest, updated);
    drop(app);

    let app = App::new(
        Store::open(&dir.path().join("state.db"), dir.path().to_str().unwrap()).unwrap(),
        "fixture".into(),
        dir.path().join("codex"),
        None,
        "admin".into(),
        "recovery".into(),
    );
    assert!(app.store.lock().unwrap().claim_next().unwrap().is_none());
    recover(&app, &mut op).await.unwrap();
    let mut store = app.store.lock().unwrap();
    let claimed = store.claim_next().unwrap().unwrap();
    assert_eq!(claimed.id, scoped.id);
    assert_eq!(
        claimed.configuration.unwrap().codex_executable.as_deref(),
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
}
