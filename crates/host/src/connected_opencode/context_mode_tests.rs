use super::*;
use serde_json::json;

#[test]
fn native_plugin_and_mcp_overlap_are_blocked_before_startup() {
    let mut declarations = ContextModeDeclarations::default();
    declarations.observe(&json!({"plugin":["context-mode@2.2.14"]}));
    declarations.observe(&json!({"mcp":{"work":{"type":"local","command":["node","/tools/context-mode/server.mjs"]}}}));
    assert!(declarations.conflict());

    let mut config = json!({
        "plugin":["context-mode@2.2.14","personal-plugin"],
        "mcp":{
            "work":{"type":"local","command":["node","/tools/context-mode/server.mjs"]},
            "personal":{"type":"remote","url":"https://example.test"}
        }
    });
    assert!(remove_context_mode(&mut config));
    assert_eq!(config["plugin"], json!(["personal-plugin"]));
    assert!(config["mcp"].get("work").is_none());
    assert!(config["mcp"]["personal"].is_object());
}

#[test]
fn native_disable_is_preserved_and_context_evidence_requires_expected_inventory() {
    let mut declarations = ContextModeDeclarations::default();
    declarations.observe(&json!({"plugin":[["context-mode", {"enabled":false}]]}));
    assert!(declarations.disabled);
    assert!(!context_tools_verified(&json!([
        "ctx_execute",
        "ctx_search"
    ])));
    assert!(context_tools_verified(&json!([
        "ctx_execute",
        "ctx_search",
        "ctx_index"
    ])));
    assert!(!context_tools_verified(&json!([
        "ctx_execute",
        "ctx_search",
        "ctx_index",
        "ctx_index"
    ])));
}

fn staged_fixture(root: &Path, version: &str) -> tempfile::TempDir {
    let stage = package::stage(root).unwrap();
    let package = stage.path().join("node_modules/context-mode");
    std::fs::create_dir_all(package.join("opencode")).unwrap();
    std::fs::write(
        package.join("package.json"),
        json!({
            "name":"context-mode", "version":version, "main":"./opencode/plugin.js"
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(package.join("opencode/plugin.js"), "export default {};").unwrap();
    std::fs::write(package.join("server.mjs"), "// fixture").unwrap();
    stage
}

#[test]
fn sealed_package_update_and_uninstall_preserve_intervening_edits() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap().join("opencode");
    let first = staged_fixture(&root, "2.2.14");
    package::publish(&root, first, None).unwrap();
    let first = package::current(&root).unwrap().unwrap();
    let second = staged_fixture(&root, "2.2.15");
    let installed = package::verified(&root, &first).unwrap();
    let stamp = package::generation(&root);
    std::fs::write(&installed.plugin, "// user modification").unwrap();

    assert_ne!(package::generation(&root), stamp);
    assert!(package::verified(&root, &first).is_err());
    assert!(package::publish(&root, second, Some(&first)).is_err());
    assert!(package::uninstall(&root, &first).is_err());
    assert_eq!(package::current(&root).unwrap(), Some(first));
    assert_eq!(
        std::fs::read_to_string(installed.plugin).unwrap(),
        "// user modification"
    );
}

#[test]
fn sealed_package_only_selects_one_generation_and_removes_owned_payload() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap().join("opencode");
    let first = staged_fixture(&root, "2.2.14");
    package::publish(&root, first, None).unwrap();
    let first = package::current(&root).unwrap().unwrap();
    let second = staged_fixture(&root, "2.2.15");
    package::publish(&root, second, Some(&first)).unwrap();
    let second = package::current(&root).unwrap().unwrap();
    let repeated = staged_fixture(&root, "2.2.15");
    assert!(!package::publish(&root, repeated, Some(&second)).unwrap());
    assert_eq!(package::current(&root).unwrap().as_ref(), Some(&second));

    assert_eq!(
        package::verified(&root, &second)
            .unwrap()
            .version
            .to_string(),
        "2.2.15"
    );
    assert!(!first.path(&root).exists());
    package::uninstall(&root, &second).unwrap();
    assert!(package::current(&root).unwrap().is_none());
    assert!(!second.path(&root).exists());
}

#[test]
fn restricted_launch_projects_global_and_project_context_mode_before_spawn() {
    let key = "DECK2_OPENCODE_CONTEXT_PROFILE_CHILD";
    let Some(home) = std::env::var_os(key) else {
        let home = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "connected_opencode::source::context_mode::tests::restricted_launch_projects_global_and_project_context_mode_before_spawn",
                "--nocapture",
            ])
            .env_clear()
            .env(key, home.path())
            .env("HOME", home.path())
            .env("XDG_CONFIG_HOME", home.path().join("config"))
            .env("XDG_DATA_HOME", home.path().join("data"))
            .env("OPENCODE_TEST_MANAGED_CONFIG_DIR", home.path().join("system"))
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    };
    let home = PathBuf::from(home).canonicalize().unwrap();
    let project = home.join("project");
    let runtime = home.join("runtime");
    let config = home.join("config/opencode");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    std::fs::create_dir_all(config.join("plugins")).unwrap();
    let global = json!({"plugin": ["context-mode"], "mcp": {
        "personal": {"type":"remote", "url":"https://example.test"}
    }});
    let project_config = json!({"mcp": {
        "alias": {"type":"local", "command":["node","/elsewhere/context-mode/server.mjs"]}
    }});
    std::fs::write(config.join("opencode.json"), global.to_string()).unwrap();
    std::fs::write(config.join("plugins/context-mode.js"), "// file plugin").unwrap();
    std::fs::write(project.join("opencode.json"), project_config.to_string()).unwrap();

    let context = launch(&project, true, false).unwrap();
    assert!(context.omit);
    let mut child = tokio::process::Command::new("unused");
    super::super::isolate_legacy_profile(&mut child, &runtime, &project, true, context.omit)
        .unwrap();
    let projected =
        jsonc(&std::fs::read_to_string(runtime.join("config/opencode/opencode.json")).unwrap())
            .unwrap();
    assert!(projected["plugin"].as_array().is_none_or(Vec::is_empty));
    assert!(projected["mcp"].get("alias").is_none());
    assert_eq!(projected["mcp"]["personal"], global["mcp"]["personal"]);
    let env: std::collections::BTreeMap<_, _> = child.as_std().get_envs().collect();
    assert_eq!(
        env.get(std::ffi::OsStr::new("OPENCODE_DISABLE_PROJECT_CONFIG"))
            .copied()
            .flatten(),
        Some(std::ffi::OsStr::new("true"))
    );
    assert!(!env.contains_key(std::ffi::OsStr::new("XDG_DATA_HOME")));
    assert_eq!(
        std::fs::read_to_string(config.join("opencode.json")).unwrap(),
        global.to_string()
    );
    assert_eq!(
        std::fs::read_to_string(project.join("opencode.json")).unwrap(),
        project_config.to_string()
    );
}

#[test]
fn package_pointer_refuses_links_before_read_or_uninstall() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap().join("opencode");
    let stage = staged_fixture(&root, "2.2.14");
    package::publish(&root, stage, None).unwrap();
    let selection = package::current(&root).unwrap().unwrap();
    let outside = home.path().join("outside.json");
    std::fs::write(&outside, "{}").unwrap();
    let pointer = root.join(package::STORE).join("current.json");
    std::fs::remove_file(&pointer).unwrap();
    std::os::unix::fs::symlink(&outside, &pointer).unwrap();
    assert!(package::current(&root).is_err());
    assert!(package::uninstall(&root, &selection).is_err());
    assert_eq!(std::fs::read_to_string(outside).unwrap(), "{}");
    assert!(selection.path(&root).is_dir());
}
