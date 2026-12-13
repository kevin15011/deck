use super::*;

fn app_at(root: &Path) -> App {
    let app = App::new(
        crate::Store::open_memory(root.to_str().unwrap()).unwrap(),
        "127.0.0.1:12345".into(),
        "/nonexistent".into(),
        None,
        "admin".into(),
        "recover".into(),
    );
    *app.scope_root.lock().unwrap() = Some(root.join("locks"));
    app
}

#[test]
fn lifecycle_reservation_excludes_admission_in_both_directions() {
    let root = tempfile::tempdir().unwrap();
    let app = app_at(root.path());
    let other = app_at(root.path());
    {
        let _mutation = reserve(&app).unwrap().unwrap();
        assert!(app.retain_auth_scope().is_err());
        assert!(other.retain_auth_scope().is_err());
        assert!(reserve(&app).unwrap().is_none());
    }
    app.retain_auth_scope().unwrap();
    assert!(reserve(&app).unwrap().is_none());
    assert!(reserve(&other).unwrap().is_none());
}

#[test]
fn lifecycle_reservation_defers_until_worker_settles() {
    let root = tempfile::tempdir().unwrap();
    let app = app_at(root.path());
    let (stop, _) = tokio::sync::watch::channel(false);
    app.active
        .lock()
        .unwrap()
        .insert("child:pending".into(), stop);
    assert!(reserve(&app).unwrap().is_none());
    app.active.lock().unwrap().clear();
    assert!(reserve(&app).unwrap().is_some());
}

#[test]
fn preferences_round_trip_without_granting_ownership_to_another_home() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let installation = root.path().join("one");
    let other = root.path().join("two");
    let (directory, _lock) = preferences::lock(&state).unwrap();
    let mut policy = preferences::read(&state, "codex").unwrap();
    assert_eq!(policy.desired, Desired::Native);
    assert!(!policy.owns(&installation));
    policy.desired = Desired::Disabled;
    policy.record_install(&installation);
    preferences::write(&directory, "codex", &policy).unwrap();
    let reopened = preferences::read(&state, "codex").unwrap();
    assert_eq!(reopened.desired, Desired::Disabled);
    assert!(reopened.owns(&installation));
    assert!(!reopened.owns(&other));
}

#[test]
fn fingerprint_changes_when_same_version_entry_point_is_replaced() {
    let root = tempfile::tempdir().unwrap();
    let cache = root
        .path()
        .join("plugins/cache/context-mode/context-mode/2.2.14");
    std::fs::create_dir_all(&cache).unwrap();
    let server = cache.join("server.mjs");
    std::fs::write(&server, "a").unwrap();
    let first = generation::artifacts("codex", root.path());
    assert_eq!(first, generation::artifacts("codex", root.path()));
    let staged = cache.join("replacement");
    std::fs::write(&staged, "b").unwrap();
    std::fs::rename(staged, server).unwrap();
    assert_ne!(first, generation::artifacts("codex", root.path()));
}

#[test]
fn completed_action_cannot_publish_attestation_for_replaced_artifacts() {
    let mut entry = Entry::default();
    let mut report = Report::new(Status::new(State::Installed, "fixture"));
    report.verified = true;
    entry.publish("before", "after".into(), report);
    assert!(entry.report.is_none());
    assert!(entry.needs_refresh("after"));
}

#[test]
fn disabled_policy_preserves_native_package_facts() {
    let mut status = Status::new(State::Installed, "fixture");
    status.version = Some(semver::Version::new(2, 2, 14));
    let mut report = Report::new(status);
    report.verified = true;
    report.actions.push(Operation::Update);
    let snapshot = Snapshot::new(report, Desired::Disabled, false, false);
    assert_eq!(snapshot.report.status.state, State::Disabled);
    assert_eq!(snapshot.report.status.version.unwrap().major, 2);
    assert!(!snapshot.report.verified);
    assert!(!snapshot.report.actions.contains(&Operation::Update));
    assert!(snapshot.report.actions.contains(&Operation::Enable));
}

#[test]
fn adapter_selection_follows_package_pointers_and_project_declarations() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (runner, path) in [
        ("opencode", "deck2-context-mode/current.json"),
        (
            "opencode",
            "deck2-context-mode/release/node_modules/context-mode/opencode/plugin.js",
        ),
        ("claude", ".claude/settings.local.json"),
        ("agy", ".agents/plugins/example/mcp_config.json"),
    ] {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "initial").unwrap();
        let key = || generation::selection(runner, root, root, None, root, true);
        let before = key();
        assert_eq!(before, key());
        std::fs::write(&path, "replacement").unwrap();
        assert_ne!(before, key(), "{runner}: {}", path.display());
    }
}

#[test]
fn private_package_ownership_survives_either_side_of_activation() {
    let home = tempfile::tempdir().unwrap();
    let state = preferences::root(home.path());
    let (directory, _guard) = preferences::lock(&state).unwrap();
    for runner in ["agy", "opencode"] {
        let root = home.path().join(runner);
        let mut policy = preferences::read(&state, runner).unwrap();
        let first = policy.reserve_package(&root, None).unwrap();
        preferences::write(&directory, runner, &policy).unwrap();
        let mut policy = preferences::read(&state, runner).unwrap();
        assert!(policy.owns_package(&root, first));
        let second = policy.reserve_package(&root, Some(first)).unwrap();
        preferences::write(&directory, runner, &policy).unwrap();
        let mut policy = preferences::read(&state, runner).unwrap();
        assert!(policy.owns_package(&root, first));
        assert!(policy.owns_package(&root, second));
        assert!(!policy.owns_package(home.path(), second));
        assert!(
            policy
                .reserve_package(&root, Some(uuid::Uuid::new_v4()))
                .is_err()
        );
        policy.remove_install(&root);
        assert!(!policy.owns_package(&root, second));
    }
}

#[test]
fn evidence_follows_only_live_processes_in_the_same_project() {
    let runtime = Runtime::default();
    let report = || Report::new(Status::new(State::Installed, "fixture"));
    let old = runtime.record("claude", "first", "old", Some("2.2.1".into()), true);
    let mut other = report();
    assert!(!runtime.overlay("claude", "second", "new", &mut other));
    assert!(other.loaded_version.is_none());
    let mut stale = report();
    assert!(runtime.overlay("claude", "first", "new", &mut stale));
    assert_eq!(stale.loaded_version.as_deref(), Some("2.2.1"));
    let current = runtime.record("claude", "first", "new", Some("2.2.13".into()), true);
    let mut mixed = report();
    assert!(runtime.overlay("claude", "first", "new", &mut mixed));
    assert!(mixed.loaded_version.is_none());
    drop(old);
    let mut active = report();
    assert!(!runtime.overlay("claude", "first", "new", &mut active));
    assert_eq!(active.loaded_version.as_deref(), Some("2.2.13"));
    drop(current);
    let mut settled = report();
    assert!(!runtime.overlay("claude", "first", "new", &mut settled));
    assert!(settled.loaded_version.is_none());
}

#[test]
fn claude_bookkeeping_and_other_projects_do_not_invalidate_the_selected_runtime() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let project = root.join("project");
    let key = || generation::selection("claude", root, root, None, &project, true);
    let save = |usage, other, local, global| {
        let path = root.join("staged");
        let config = serde_json::json!({
            "pluginUsage": usage,
            "projects": {
                (project.to_str().unwrap()): {"mcpServers": {"local":{"command":local}}},
                "elsewhere": {"mcpServers":{"other":{"command":other}}}
            },
            "mcpServers":{"global":{"command":global}}
        });
        std::fs::write(&path, config.to_string()).unwrap();
        std::fs::rename(path, root.join(".claude.json")).unwrap();
    };
    save(1, "one", "node", "node");
    let initial = key();
    save(2, "two", "node", "node");
    assert_eq!(initial, key());
    save(2, "two", "local", "node");
    assert_ne!(initial, key());
    let local = key();
    save(2, "two", "local", "global");
    assert_ne!(local, key());
}
