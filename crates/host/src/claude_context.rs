//! Local Claude Code Context Mode inventory shared by settings and SDK launches.
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

use crate::external_tools::context_mode::{PLUGIN, context_server, lifecycle};

pub(crate) const HOOKS: &str = "hooks/claude-code.json";
const CACHE: &str = "plugins/cache/context-mode/context-mode";

pub(crate) async fn read(path: &Path) -> Result<Value, String> {
    use tokio::io::AsyncReadExt;

    const LIMIT: u64 = 1024 * 1024;
    let file = match tokio::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .await
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Value::Null),
        Err(_) => return Err("Cannot open Claude Code Context Mode configuration".into()),
    };
    let metadata = file
        .metadata()
        .await
        .map_err(|_| "Cannot inspect Claude Code Context Mode configuration")?;
    if !metadata.is_file() || metadata.len() > LIMIT {
        return Err("Claude Code Context Mode configuration exceeds its inspection bounds".into());
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| "Cannot read Claude Code Context Mode configuration")?;
    if bytes.len() as u64 > LIMIT {
        return Err("Claude Code Context Mode configuration exceeds its inspection bounds".into());
    }
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|_| "Invalid Claude Code Context Mode configuration")?;
    if !value.is_object() {
        return Err("Invalid Claude Code Context Mode configuration".into());
    }
    Ok(value)
}

#[derive(Default)]
pub(crate) struct Inventory {
    pub(crate) marketplace: Value,
    pub(crate) entries: Vec<(String, Value)>,
    pub(crate) selected: Option<Package>,
    pub(crate) enabled: Value,
    pub(crate) native_enabled: Value,
    pub(crate) servers: BTreeSet<String>,
    pub(crate) plugins: BTreeSet<String>,
    pub(crate) direct_hooks: bool,
    pub(crate) hooks_disabled: bool,
}

pub(crate) struct Package {
    pub(crate) version: semver::Version,
    pub(crate) server: PathBuf,
    pub(crate) root: PathBuf,
    pub(crate) hooks: bool,
}

fn plugin_id(id: &str) -> bool {
    id.split_once('@')
        .is_some_and(|(name, _)| name.eq_ignore_ascii_case("context-mode"))
}

fn official_source(source: &str) -> bool {
    let repo = source.strip_prefix("https://github.com/").unwrap_or(source);
    repo.strip_suffix(".git")
        .unwrap_or(repo)
        .eq_ignore_ascii_case("mksglu/context-mode")
}

pub(crate) fn official_market(row: &Value) -> bool {
    let source = &row["source"];
    match source["source"].as_str() {
        Some("github") => source["repo"].as_str(),
        Some("git") => source["url"].as_str(),
        _ => None,
    }
    .is_some_and(official_source)
        && source["ref"].is_null()
        && source["path"].is_null()
}

fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_:@.".contains(&b))
}

// Resolve exactly the version selected by the native registry. No directory
// discovery, symlinked commands, package-on-demand, or fallback to a cached release.
async fn package(root: &Path, row: &Value) -> Option<Package> {
    let version: semver::Version = row["version"].as_str()?.parse().ok()?;
    let install = root.join(CACHE).join(version.to_string());
    if Path::new(row["installPath"].as_str()?) != install
        || install.canonicalize().ok().as_deref() != Some(install.as_path())
    {
        return None;
    }
    let manifest_path = install.join(".claude-plugin/plugin.json");
    if !regular(&manifest_path) {
        return None;
    }
    let manifest = read(&manifest_path).await.ok()?;
    let server = install.join("server.mjs");
    let mcp = &manifest["mcpServers"]["context-mode"];
    if manifest["name"] != "context-mode"
        || manifest["version"] != version.to_string()
        || manifest["mcpServers"].as_object()?.len() != 1
        || !regular(&server)
        || !matches!(mcp["type"].as_str(), None | Some("stdio"))
        || mcp
            .as_object()?
            .keys()
            .any(|key| !matches!(key.as_str(), "type" | "command" | "args"))
        || mcp["command"] != "node"
        || mcp["args"] != json!(["${CLAUDE_PLUGIN_ROOT}/server.mjs", "--agent", "claude-code"])
        || install.join(".mcp.json").symlink_metadata().is_ok()
    {
        return None;
    }
    let hook_config = install.join(HOOKS);
    let hooks = manifest["hooks"] == format!("./{HOOKS}")
        && regular(&hook_config)
        && regular(&install.join("hook.mjs"))
        && read(&hook_config)
            .await
            .is_ok_and(|config| qualified_hooks(&config))
        && install.join("hooks/hooks.json").symlink_metadata().is_err();
    Some(Package {
        version,
        server,
        root: install,
        hooks,
    })
}

fn qualified_hooks(config: &Value) -> bool {
    let Some(events) = config["hooks"].as_object() else {
        return false;
    };
    events.contains_key("SessionStart")
        && events.contains_key("PreToolUse")
        && events.contains_key("PostToolUse")
        && events.values().all(|entries| {
            let Some([entry]) = entries.as_array().map(Vec::as_slice) else {
                return false;
            };
            let Some([hook]) = entry["hooks"].as_array().map(Vec::as_slice) else {
                return false;
            };
            hook["type"] == "command"
                && hook["command"] == "node \"${CLAUDE_PLUGIN_ROOT}/hook.mjs\" --agent claude-code"
        })
}

pub(crate) fn regular(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    path.canonicalize().ok().as_deref() == Some(path)
        && path.symlink_metadata().is_ok_and(|metadata| {
            metadata.is_file()
                && metadata.mode() & 0o022 == 0
                && (metadata.uid() == 0 || metadata.uid() == unsafe { libc::geteuid() })
        })
}

impl Inventory {
    fn config(&mut self, value: &Value) {
        for (id, enabled) in value["enabledPlugins"].as_object().into_iter().flatten() {
            if plugin_id(id) && safe_name(id) {
                self.plugins.insert(id.clone());
                if id == PLUGIN {
                    self.enabled = enabled.clone();
                }
            }
        }
        self.hooks_disabled |= value["disableAllHooks"] == true;
        self.direct_hooks |= value["hooks"]
            .as_object()
            .into_iter()
            .flat_map(|events| events.values())
            .filter_map(Value::as_array)
            .flatten()
            .filter_map(|entry| entry["hooks"].as_array())
            .flatten()
            .any(|hook| context_server("", hook));
        self.registrations(value);
    }

    fn registrations(&mut self, value: &Value) {
        self.servers.extend(
            value["mcpServers"]
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(name, entry)| context_server(name, entry))
                .map(|(name, _)| name.to_owned()),
        );
    }

    pub(crate) async fn inspect(
        home: &Path,
        root: &Path,
        project: Option<&Path>,
    ) -> Result<Self, String> {
        let installed = read(&root.join("plugins/installed_plugins.json")).await?;
        let marketplaces = read(&root.join("plugins/known_marketplaces.json")).await?;
        if !installed.is_null()
            && (!matches!(installed["version"].as_u64(), Some(1 | 2))
                || !installed["plugins"].is_object())
        {
            return Err("Unsupported Claude Code plugin registry".into());
        }
        let mut inventory = Self {
            marketplace: marketplaces["context-mode"].clone(),
            ..Self::default()
        };
        for (id, rows) in installed["plugins"].as_object().into_iter().flatten() {
            if !plugin_id(id) {
                continue;
            }
            if !safe_name(id) {
                return Err("Unsupported Claude Code Context Mode plugin inventory".into());
            }
            inventory.plugins.insert(id.clone());
            if let Some(rows) = rows.as_array() {
                inventory
                    .entries
                    .extend(rows.iter().cloned().map(|row| (id.clone(), row)));
            } else if installed["version"] == 1 && rows.is_object() {
                inventory.entries.push((id.clone(), rows.clone()));
            } else {
                return Err("Malformed Claude Code Context Mode plugin inventory".into());
            }
        }
        inventory.config(&read(&root.join("settings.json")).await?);
        inventory.native_enabled = inventory.enabled.clone();
        inventory.registrations(&read(&root.join(".mcp.json")).await?);
        for path in [home.join(".claude.json"), root.join(".claude.json")] {
            let preferences = read(&path).await?;
            inventory.registrations(&preferences);
            if let Some(project) = project.and_then(Path::to_str) {
                inventory.registrations(&preferences["projects"][project]);
            }
        }
        if let Some(project) = project {
            for file in [".claude/settings.json", ".claude/settings.local.json"] {
                inventory.config(&read(&project.join(file)).await?);
            }
            inventory.registrations(&read(&project.join(".mcp.json")).await?);
        }
        if inventory.plugins.len() == 1
            && official_market(&inventory.marketplace)
            && let [(id, row)] = inventory.entries.as_slice()
            && id == PLUGIN
            && row["scope"] == "user"
            && row["projectPath"].is_null()
        {
            inventory.selected = package(root, row).await;
        }
        Ok(inventory)
    }
}

// Forward only a qualified server path and the names to block. Commands or
// credentials from runner files never cross the Deck bootstrap pipe.
pub(crate) async fn launch(
    home: &Path,
    root: &Path,
    project: Option<&Path>,
    member: bool,
) -> Value {
    let inspected = Inventory::inspect(home, root, project).await;
    let unreadable = inspected.is_err();
    let inventory = inspected.unwrap_or_default();
    let eligible = !member
        && project.is_some()
        && lifecycle::enabled("claude")
        && inventory.native_enabled == true
        && inventory.enabled == true
        && inventory.servers.is_empty()
        && !inventory.direct_hooks;
    let package = inventory
        .selected
        .filter(|package| eligible && (package.hooks || inventory.hooks_disabled));
    let names = inventory
        .servers
        .iter()
        .filter(|name| safe_name(name))
        .collect::<Vec<_>>();
    json!({
        "serverPath": package.map(|package| package.server),
        "plugins": inventory.plugins,
        "servers": names,
        "strictMcp": unreadable || inventory.servers.len() != names.len(),
    })
}

#[cfg(test)]
pub(crate) fn fixture(root: &Path, version: &str) -> PathBuf {
    use std::fs;
    let selected = root.join(CACHE).join(version);
    fs::create_dir_all(selected.join(".claude-plugin")).unwrap();
    fs::create_dir_all(selected.join("hooks")).unwrap();
    let manifest = json!({
        "name": "context-mode",
        "version": version,
        "mcpServers": {"context-mode": {
            "command": "node",
            "args": ["${CLAUDE_PLUGIN_ROOT}/server.mjs", "--agent", "claude-code"],
        }},
        "hooks": "./hooks/claude-code.json",
    });
    let hook = json!([{"hooks": [{"type": "command",
        "command": "node \"${CLAUDE_PLUGIN_ROOT}/hook.mjs\" --agent claude-code"}]}]);
    fs::write(
        selected.join(".claude-plugin/plugin.json"),
        manifest.to_string(),
    )
    .unwrap();
    fs::write(
        selected.join(HOOKS),
        json!({"hooks": {
            "SessionStart": hook, "PreToolUse": hook, "PostToolUse": hook,
        }})
        .to_string(),
    )
    .unwrap();
    fs::write(selected.join("server.mjs"), "/* local fixture */").unwrap();
    fs::write(selected.join("hook.mjs"), "/* local fixture */").unwrap();
    fs::write(
        root.join("plugins/installed_plugins.json"),
        json!({"version": 2, "plugins": {
            (PLUGIN): [{"scope":"user","installPath":selected,"version":version}]
        }})
        .to_string(),
    )
    .unwrap();
    fs::write(
        root.join("plugins/known_marketplaces.json"),
        json!({
            "context-mode":{"source":{"source":"github","repo":"mksglu/context-mode"}}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        root.join("settings.json"),
        json!({"enabledPlugins":{(PLUGIN):true}}).to_string(),
    )
    .unwrap();
    selected
}

#[cfg(test)]
#[tokio::test]
async fn claude_inventory_follows_native_selection_and_detects_competing_scopes() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    let root = home.join(".claude");
    let old = fixture(&root, "2.2.4");
    fixture(&root, "2.2.7");
    let expected = Inventory::inspect(&home, &root, None)
        .await
        .unwrap()
        .selected
        .unwrap();
    assert_eq!(expected.version.to_string(), "2.2.7");
    std::fs::write(
        home.join(".claude.json"),
        json!({"mcpServers":{"custom-alias":{
            "command":"node", "args":[old.join("server.mjs")]
        }}})
        .to_string(),
    )
    .unwrap();
    let inventory = Inventory::inspect(&home, &root, None).await.unwrap();
    assert!(inventory.servers.contains("custom-alias"));
    std::fs::remove_file(expected.server).unwrap();
    assert!(
        Inventory::inspect(&home, &root, None)
            .await
            .unwrap()
            .selected
            .is_none()
    );
    assert!(old.join("server.mjs").is_file());
}
