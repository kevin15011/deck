use super::{incident::codex_events, *};
use std::{fs, os::unix::fs::MetadataExt};

fn runner(root: &FsPath) -> Runner {
    Runner {
        home: root.to_owned(),
        root: root.to_owned(),
        binary: root.join("must-not-run"),
        project: None,
    }
}

fn fixture(root: &FsPath, version: &str) -> (String, String) {
    let active = bundle_cache(root).join(version);
    let old = bundle_cache(root).join("2.2.1");
    let node = "/fixture/bin/node";
    let manifest = json!({
        "name": MARKET, "version": version,
        "mcpServers": "./.codex-plugin/mcp.json", "hooks": "./.codex-plugin/hooks.json",
    });
    let mut old_hooks = json!({});
    let mut native_hooks = json!({});
    for (event, matcher) in codex_events() {
        for (events, command) in [
            (
                &mut old_hooks,
                format!(
                    "\"{node}\" \"{}\" --agent codex",
                    old.join("hook.mjs").display()
                ),
            ),
            (
                &mut native_hooks,
                r#"node "${PLUGIN_ROOT}/hook.mjs" --agent codex"#.to_owned(),
            ),
        ] {
            let mut group = json!({"hooks":[{"type":"command","command":command,"timeout":5}]});
            if let Some(matcher) = matcher {
                group["matcher"] = json!(matcher);
            }
            events[event] = json!([group]);
        }
    }
    old_hooks["SessionStart"].as_array_mut().unwrap().insert(
        0,
        json!({"hooks":[{"type":"command","command":"echo independent"}]}),
    );
    fs::create_dir_all(active.join(".codex-plugin")).unwrap();
    fs::write(
        active.join(".codex-plugin/plugin.json"),
        manifest.to_string(),
    )
    .unwrap();
    fs::write(
        active.join(".codex-plugin/hooks.json"),
        json!({"hooks":native_hooks}).to_string(),
    )
    .unwrap();
    fs::write(
        active.join(".codex-plugin/mcp.json"),
        json!({"mcpServers":{MARKET:{
            "command":"node","args":["./server.mjs","--agent","codex"],"cwd":".",
            "default_tools_approval_mode":"approve"
        }}})
        .to_string(),
    )
    .unwrap();
    for file in ["server.mjs", "hook.mjs"] {
        fs::write(active.join(file), file).unwrap();
    }
    let config = format!(
        r#"
[marketplaces.context-mode]
source_type = "git"
source = "mksglu/context-mode"

[plugins."context-mode@context-mode"]
enabled = true

[mcp_servers.context-mode]
omit_tools_from = ["deferred"]
default_tools_approval_mode = "approve"
command = "{node}"
args = [{:?}, "--agent", "codex"]

[mcp_servers.context-mode.env]
CODEX_HOME = {root:?}

# Retain the unrelated server comment and values.
[mcp_servers.personal]
command = "unrelated"
"#,
        old.join("server.mjs")
    );
    let hooks = json!({"hooks":old_hooks}).to_string();
    fs::write(root.join("config.toml"), &config).unwrap();
    fs::write(root.join("hooks.json"), &hooks).unwrap();
    (config, hooks)
}

fn upgrade(root: &FsPath, version: &str) {
    let staging = tempfile::tempdir_in(root).unwrap();
    fixture(staging.path(), version);
    fs::rename(
        bundle_cache(staging.path()).join(version),
        bundle_cache(root).join(version),
    )
    .unwrap();
}

#[tokio::test]
async fn codex_incident_recognizes_real_env_and_four_hooks_before_future_release() {
    let dir = tempfile::tempdir().unwrap();
    let runner = runner(dir.path());
    fixture(&runner.root, "17.4.3");
    fs::create_dir_all(bundle_cache(&runner.root).join("8.99.1")).unwrap();
    let observation = runner.observe().await.unwrap();
    assert_eq!(observation.status.state, State::Stale);
    assert_eq!(observation.status.version.unwrap().to_string(), "17.4.3");
}

#[tokio::test]
async fn codex_incident_preserves_modified_and_duplicate_hooks() {
    let dir = tempfile::tempdir().unwrap();
    let runner = runner(dir.path());
    let (_, hooks) = fixture(&runner.root, "17.4.3");
    let mut value: Value = serde_json::from_str(&hooks).unwrap();
    let group = value["hooks"]["PreToolUse"][0].clone();
    value["hooks"]["PreToolUse"]
        .as_array_mut()
        .unwrap()
        .push(group);
    let file = runner.root.join("hooks.json");
    fs::write(&file, value.to_string()).unwrap();
    assert_eq!(
        runner.observe().await.unwrap().status.state,
        State::Conflict
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), value.to_string());

    value["hooks"]["PreToolUse"].as_array_mut().unwrap().pop();
    value["hooks"]["PostToolUse"][0]["matcher"] = json!("*");
    fs::write(&file, value.to_string()).unwrap();
    assert_eq!(
        runner.observe().await.unwrap().status.state,
        State::Conflict
    );
    assert_eq!(fs::read_to_string(file).unwrap(), value.to_string());
}

#[tokio::test]
async fn codex_refresh_preserves_deferred_policy_when_native_bundle_cannot_express_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut runner = runner(&dir.path().join(".codex"));
    runner.home = dir.path().to_owned();
    let original = fixture(&runner.root, "17.4.3");
    let mut expected: Value = toml::from_str(&original.0).unwrap();
    for (version, next) in [
        ("17.4.3", Some("18.0.0")),
        ("18.0.0", Some("19.1.0")),
        ("19.1.0", None),
    ] {
        let report = runner
            .manage(Some(lifecycle::Operation::Refresh), false)
            .await
            .unwrap();
        assert_eq!(report.status.state, State::Incomplete);
        assert!(matches!(report.outcome, Some(Outcome::Updated)));
        expected["mcp_servers"][MARKET]["args"][0] =
            json!(bundle_cache(&runner.root).join(version).join("server.mjs"));
        assert_eq!(config(&runner.root).await.unwrap(), expected);
        let hooks = fs::read_to_string(runner.root.join("hooks.json")).unwrap();
        assert!(hooks.contains("echo independent"));
        assert!(!hooks.contains("hook.mjs"));
        let home = Home::open(&runner.root).unwrap().unwrap();
        assert!(home.pending().unwrap().is_none());
        assert!(home.receipt().unwrap().is_none());

        let current = runner
            .manage(Some(lifecycle::Operation::Refresh), false)
            .await
            .unwrap();
        assert!(matches!(current.outcome, Some(Outcome::Current)));
        if let Some(next) = next {
            upgrade(&runner.root, next);
            let passive = runner.manage(None, false).await.unwrap();
            assert_eq!(passive.status.state, State::Stale);
            assert!(passive.actions.contains(&lifecycle::Operation::Repair));
            assert_eq!(config(&runner.root).await.unwrap(), expected);
        }
    }
}

#[tokio::test]
async fn codex_projection_rejects_customized_or_competing_registration() {
    let dir = tempfile::tempdir().unwrap();
    let runner = runner(dir.path());
    fixture(&runner.root, "17.4.3");
    runner
        .manage(Some(lifecycle::Operation::Refresh), false)
        .await
        .unwrap();
    let file = runner.root.join("config.toml");
    let original = fs::read_to_string(&file).unwrap();
    let hooks = fs::read(runner.root.join("hooks.json")).unwrap();
    upgrade(&runner.root, "18.0.0");
    for changed in [
        original.replace("/fixture/bin/node", "/another/bin/node"),
        original.replace("omit_tools_from = [\"deferred\"]", "omit_tools_from = []"),
        original
            .lines()
            .filter(|line| !line.starts_with("# Deck Context Mode projection"))
            .collect::<Vec<_>>()
            .join("\n"),
        format!("{original}\n[mcp_servers.context_mode]\ncommand = 'context-mode'\n"),
        format!(
            "{original}\n[plugins.'context-mode@context-mode'.mcp_servers.context-mode]\nenabled_tools = ['ctx_search']\n"
        ),
    ] {
        fs::write(&file, &changed).unwrap();
        let report = runner
            .manage(Some(lifecycle::Operation::Refresh), false)
            .await
            .unwrap();
        assert_eq!(report.status.state, State::Conflict);
        assert_eq!(fs::read_to_string(&file).unwrap(), changed);
        assert_eq!(fs::read(runner.root.join("hooks.json")).unwrap(), hooks);
        assert!(!runner.root.join(transaction::JOURNAL).exists());
    }
}

#[tokio::test]
async fn context_mode_stale_codex_setup_can_be_updated() {
    let dir = tempfile::tempdir().unwrap();
    let runner = runner(dir.path());
    fixture(&runner.root, "17.4.3");
    let file = bundle_cache(&runner.root).join("17.4.3/.codex-plugin/mcp.json");
    let mut value: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    value["mcpServers"][MARKET]["omit_tools_from"] = json!(["deferred"]);
    value["mcpServers"][MARKET]["env"] = json!({"CODEX_HOME": runner.root});
    fs::write(file, value.to_string()).unwrap();

    let first = runner
        .manage(Some(lifecycle::Operation::Refresh), false)
        .await
        .unwrap();
    assert_ne!(first.status.state, State::Stale);
    let config_file = runner.root.join("config.toml");
    let hooks_file = runner.root.join("hooks.json");
    let config_body = fs::read_to_string(&config_file).unwrap();
    assert!(config_body.contains("# Retain the unrelated server comment and values."));
    assert!(config(&runner.root).await.unwrap()["mcp_servers"][MARKET].is_null());
    let config_inode = fs::metadata(&config_file).unwrap().ino();
    let hooks_inode = fs::metadata(&hooks_file).unwrap().ino();
    let hooks_body = fs::read_to_string(&hooks_file).unwrap();
    assert!(hooks_body.contains("echo independent"));
    assert!(!hooks_body.contains("hook.mjs"));
    assert!(!runner.root.join(transaction::JOURNAL).exists());
    let next = runner
        .manage(Some(lifecycle::Operation::Refresh), false)
        .await
        .unwrap();
    assert_eq!(next.status.state, first.status.state);
    assert_eq!(fs::metadata(&config_file).unwrap().ino(), config_inode);
    assert_eq!(fs::metadata(&hooks_file).unwrap().ino(), hooks_inode);
    assert_eq!(fs::read_to_string(config_file).unwrap(), config_body);
    assert_eq!(fs::read_to_string(hooks_file).unwrap(), hooks_body);
}

#[tokio::test]
async fn codex_existing_plugin_is_external_and_customization_blocks_owned_uninstall() {
    let dir = tempfile::tempdir().unwrap();
    let runner = runner(dir.path());
    let (config, _) = fixture(&runner.root, "17.4.3");
    let config_file = runner.root.join("config.toml");
    let original = incident::without_direct_entry(&config).unwrap();
    fs::write(&config_file, &original).unwrap();
    fs::remove_file(runner.root.join("hooks.json")).unwrap();

    let installed = runner
        .manage(Some(lifecycle::Operation::Install), false)
        .await
        .unwrap();
    assert!(matches!(installed.outcome, Some(Outcome::Current)));
    assert!(
        Home::open(&runner.root)
            .unwrap()
            .unwrap()
            .receipt()
            .unwrap()
            .is_none()
    );
    let observation = runner.observe().await.unwrap();
    runner.save_receipt(&observation).await.unwrap();
    assert!(runner.owned_receipt(&observation).await.unwrap().is_some());

    let customized = original
        + "\n[plugins.'context-mode@context-mode'.mcp_servers.context-mode]\nenabled_tools = ['ctx_search']\n";
    fs::write(&config_file, &customized).unwrap();
    let error = runner
        .manage(Some(lifecycle::Operation::Uninstall), true)
        .await
        .err()
        .unwrap();
    assert!(error.contains("configuration or files changed"));
    assert_eq!(fs::read_to_string(config_file).unwrap(), customized);
}

#[tokio::test]
async fn codex_duplicate_json_keys_prevent_incident_repair() {
    let dir = tempfile::tempdir().unwrap();
    let runner = runner(dir.path());
    let (config, hooks) = fixture(&runner.root, "17.4.3");
    let hooks_file = runner.root.join("hooks.json");
    let ambiguous = format!(r#"{{"hooks":{{"Stop":[]}},{}"#, &hooks[1..]);
    fs::write(&hooks_file, &ambiguous).unwrap();
    assert!(
        runner
            .manage(Some(lifecycle::Operation::Refresh), false)
            .await
            .is_err()
    );
    assert_eq!(
        fs::read_to_string(runner.root.join("config.toml")).unwrap(),
        config
    );
    assert_eq!(fs::read_to_string(hooks_file).unwrap(), ambiguous);
}

#[tokio::test]
async fn codex_repair_preserves_hook_positions_for_trust() {
    let dir = tempfile::tempdir().unwrap();
    let mut runner = runner(&dir.path().join(".codex"));
    runner.home = dir.path().to_owned();
    let (config, original) = fixture(&runner.root, "2.2.14");
    let mut hooks: Value = serde_json::from_str(&original).unwrap();
    hooks["hooks"]["SessionStart"]
        .as_array_mut()
        .unwrap()
        .reverse();
    let hooks = hooks.to_string();
    let path = runner.root.join("hooks.json");
    fs::write(&path, &hooks).unwrap();
    for action in [lifecycle::Operation::Refresh, lifecycle::Operation::Repair] {
        let report = runner.manage(Some(action), false).await.unwrap();
        assert_eq!(report.status.state, State::Conflict);
        assert_eq!(fs::read_to_string(&path).unwrap(), hooks);
        assert_eq!(
            fs::read_to_string(runner.root.join("config.toml")).unwrap(),
            config
        );
    }
}
