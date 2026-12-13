use super::*;
use serde_json::json;

fn write(path: &Path, value: &Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, value.to_string()).unwrap();
}

#[test]
fn external_config_checks_native_sources_without_mutating_them() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let roots = Config::new(home.path(), project.path());
    assert_eq!(roots.registration().unwrap(), Registration::None);

    let global = home.path().join(".gemini/config/mcp_config.json");
    write(
        &global,
        &json!({"mcpServers":{"unrelated":{"command":"other"}}}),
    );
    let local = project
        .path()
        .join(".agents/plugins/custom/mcp_config.json");
    write(
        &local,
        &json!({"mcpServers":{"alias":{"serverUrl":"https://example.test/context-mode"}}}),
    );
    assert_eq!(roots.registration().unwrap(), Registration::External);
    let before = fs::read(&global).unwrap();
    write(
        &local,
        &json!({"mcpServers":{"alias":{"command":"npx","args":["context-mode"],"disabled":true}}}),
    );
    assert_eq!(roots.registration().unwrap(), Registration::Disabled);
    write(
        &local,
        &json!({"mcpServers":{"alias":{"command":"npx","args":["context-mode"]}}}),
    );
    write(
        &global,
        &json!({"mcpServers":{"context-mode":{"command":"custom"}}}),
    );
    assert_eq!(roots.registration().unwrap(), Registration::Collision);
    fs::write(&global, &before).unwrap();
    fs::write(&local, b"{").unwrap();
    assert!(roots.registration().is_err());
    assert_eq!(fs::read(&global).unwrap(), before);
}

#[test]
fn ambiguous_or_linked_configuration_fails_closed() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let roots = Config::new(home.path(), project.path());
    let global = home.path().join(".gemini/config/mcp_config.json");
    fs::create_dir_all(global.parent().unwrap()).unwrap();
    fs::write(
        &global,
        br#"{"mcpServers":{"context-mode":{"command":"npx"},"context-mode":{"command":"other"}}}"#,
    )
    .unwrap();
    assert!(roots.registration().is_err());
    fs::remove_file(&global).unwrap();
    let outside = project.path().join("custom.json");
    fs::write(&outside, b"{}").unwrap();
    std::os::unix::fs::symlink(outside, &global).unwrap();
    assert!(roots.registration().is_err());
}
