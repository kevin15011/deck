//! Codex owns plugin selection and hook trust. Deck reconciles recognizable local projections.
use super::{INSTALL, home, run, runners};
use crate::{
    native::Native,
    server::{ProjectState, problem},
};
use axum::{
    Json,
    extract::Path,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    path::{Path as FsPath, PathBuf},
    time::Duration,
};
use tokio::process::Command;

pub(crate) const PLUGIN: &str = "context-mode@context-mode";
const MARKET: &str = "context-mode";
const SOURCE: &str = "mksglu/context-mode";

#[path = "context_mode_agy.rs"]
mod agy;
#[path = "context_mode_claude.rs"]
mod claude;
#[cfg(test)]
#[path = "context_mode_codex_tests.rs"]
mod codex_tests;
#[path = "context_mode_codex_incident.rs"]
mod incident;
#[path = "context_mode_opencode.rs"]
mod opencode;
#[path = "context_mode_codex_transaction.rs"]
mod transaction;

use incident::{Incident, Projection};
use transaction::{Home, Target};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum State {
    NotInstalled,
    Installed,
    Incomplete,
    Stale,
    Standalone,
    MigrationAvailable,
    Conflict,
    Disabled,
    CheckFailed,
}

struct Status {
    state: State,
    version: Option<semver::Version>,
    detail: &'static str,
}

impl Status {
    fn new(state: State, detail: &'static str) -> Self {
        Self {
            state,
            version: None,
            detail,
        }
    }
}

// Native lists collapse same-name registrations. Inspect user intent before
// asking Codex which transport won, including explicitly disabled entries.
fn context_name(value: &str) -> bool {
    value
        .split(|c: char| matches!(c, '/' | '\\' | '@' | ':' | ' ' | '\t' | '"' | '\''))
        .any(|part| matches!(part, "context-mode" | "context_mode" | "context-mode.cmd"))
}

pub(crate) fn context_server(name: &str, spec: &Value) -> bool {
    context_name(name)
        || ["command", "url"]
            .iter()
            .any(|key| spec[key].as_str().is_some_and(context_name))
        || spec["args"]
            .as_array()
            .is_some_and(|args| args.iter().any(|v| v.as_str().is_some_and(context_name)))
}

fn official_source(source: &str) -> bool {
    let repo = source.strip_prefix("https://github.com/").unwrap_or(source);
    repo.strip_suffix(".git")
        .unwrap_or(repo)
        .eq_ignore_ascii_case(SOURCE)
}

fn managed_market(market: &Value) -> bool {
    market["source_type"] == "git"
        && market["source"].as_str().is_some_and(official_source)
        && market["ref"].is_null()
        && market["ref_name"].is_null()
        && (market["sparse_paths"].is_null()
            || market["sparse_paths"].as_array().is_some_and(Vec::is_empty))
}

fn plugin_features_enabled(config: &Value) -> bool {
    ["plugins", "hooks", "plugin_hooks"]
        .iter()
        .all(|key| config["features"][key] != false)
}

async fn config(root: &FsPath) -> Result<Value, String> {
    let Some(body) = runners::read(&root.join("config.toml")).await? else {
        return Ok(json!({}));
    };
    toml::from_str(&body).map_err(|_| "Cannot parse Codex configuration".into())
}

pub(crate) async fn configured() -> bool {
    let Ok(root) = home().and_then(|p| runners::codex_home(&p)) else {
        return false;
    };
    configured_at(&root).await
}

pub(crate) async fn configured_at(root: &FsPath) -> bool {
    config(root).await.is_ok_and(|config| {
        config["plugins"][PLUGIN]["enabled"] == true
            && plugin_features_enabled(&config)
            && managed_market(&config["marketplaces"][MARKET])
    })
}

pub(crate) fn plugin_hook(hook: &Value) -> bool {
    hook["source"] == "plugin" && hook["pluginId"] == PLUGIN
}

fn hooks_ready(hooks: &[Value]) -> bool {
    let own: Vec<_> = hooks.iter().filter(|hook| plugin_hook(hook)).collect();
    let expected = [
        "sessionStart",
        "userPromptSubmit",
        "preToolUse",
        "postToolUse",
    ];
    own.len() == expected.len()
        && expected.into_iter().all(|event| {
            own.iter()
                .filter(|hook| {
                    hook["eventName"] == event
                        && hook["enabled"] == true
                        && hook["trustStatus"] == "trusted"
                })
                .count()
                == 1
        })
}

const MIGRATION_FILE: &str = ".deck-context-mode-migration.json";

fn marketplace_root(root: &FsPath) -> PathBuf {
    root.join(".tmp/marketplaces").join(MARKET)
}

pub(crate) async fn passive_marketplace_source() -> Option<String> {
    let root = home().and_then(|home| runners::codex_home(&home)).ok()?;
    passive_source(&root).await
}

async fn passive_source(root: &FsPath) -> Option<String> {
    let config = config(root).await.ok()?;
    // Codex automatically upgrades Git marketplaces at app-server startup.
    // Keep resolution on its existing checkout while making this one a local
    // source for the process. Native config on disk remains the Git source.
    managed_market(&config["marketplaces"][MARKET])
        .then(|| serde_json::to_string(&marketplace_root(root)).ok())
        .flatten()
}

fn legacy_server(spec: &Value) -> bool {
    spec.as_object().is_some_and(|spec| spec.len() == 2)
        && spec["command"].as_str().is_some_and(|command| {
            let path = FsPath::new(command);
            (command == MARKET || path.is_absolute())
                && path.file_name().is_some_and(|name| name == MARKET)
        })
        && spec["args"] == json!(["mcp"])
}

async fn read_json(path: &FsPath) -> Result<Value, String> {
    match runners::read(path).await? {
        Some(body) => {
            incident::parse_json(&body).map_err(|_| format!("Cannot parse {}", path.display()))
        }
        None => Ok(Value::Null),
    }
}

fn node_command(command: &str) -> bool {
    let path = FsPath::new(command);
    command == "node" || path.is_absolute() && path.file_name().is_some_and(|n| n == "node")
}

fn bundle_hook(command: &str, bundle: &FsPath) -> bool {
    let Some(prefix) = command.strip_suffix(" --agent codex") else {
        return false;
    };
    let script = bundle.join("hook.mjs");
    let Some(script) = script.to_str() else {
        return false;
    };
    [
        format!(" \"{script}\""),
        format!(" '{script}'"),
        format!(" {script}"),
    ]
    .iter()
    .filter_map(|suffix| prefix.strip_suffix(suffix))
    .any(|node| {
        let unquoted = node
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .or_else(|| node.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
            .unwrap_or(node);
        node_command(unquoted)
            && (node != unquoted || !node.contains(char::is_whitespace))
            && !unquoted.contains([';', '|', '&', '$', '`', '<', '>', '\n', '\r', '"', '\''])
    })
}

// The previous bundle may already have been pruned. Validate the exact
// cache layout and semver without resolving the missing target on disk.
fn cache_script_version(script: &FsPath, cache: &FsPath, name: &str) -> Option<semver::Version> {
    if script.file_name()? != name {
        return None;
    }
    semver::Version::parse(script.parent()?.strip_prefix(cache).ok()?.to_str()?).ok()
}

fn verify_hook_inventory(hooks: &[Value], bundle: &FsPath) -> Result<(), String> {
    for hook in hooks
        .iter()
        .filter(|h| !plugin_hook(h) && h["enabled"] == true && h["trustStatus"] == "trusted")
    {
        let Some(command) = hook["command"].as_str().filter(|cmd| context_name(cmd)) else {
            continue;
        };
        if !bundle_hook(command, bundle) {
            return Err(
                "Deck could not identify the source of an enabled Context Mode hook.".into(),
            );
        }
        if hook["eventName"].is_string()
            && hooks.iter().any(|other| {
                plugin_hook(other)
                    && other["enabled"] == true
                    && other["trustStatus"] == "trusted"
                    && other["eventName"] == hook["eventName"]
                    && other["matcher"] == hook["matcher"]
            })
        {
            return Err("Codex reports enabled user and plugin Context Mode hooks for the same event and matcher.".into());
        }
    }
    Ok(())
}

async fn catalog_version(root: &FsPath) -> Result<Option<semver::Version>, String> {
    let index = read_json(&root.join(".agents/plugins/marketplace.json")).await?;
    if index.is_null() {
        return Ok(None);
    }
    let source = index["plugins"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| entry["name"] == MARKET)
        .filter(|_| index["name"] == MARKET)
        .filter(|entry| entry["source"]["source"] == "local")
        .and_then(|entry| entry["source"]["path"].as_str())
        .map(FsPath::new)
        .filter(|path| {
            path.components().all(|part| {
                matches!(
                    part,
                    std::path::Component::CurDir | std::path::Component::Normal(_)
                )
            })
        })
        .ok_or("The cached official marketplace has no valid Context Mode plugin source")?;
    let canonical_root = tokio::fs::canonicalize(root)
        .await
        .map_err(|_| "The cached Context Mode marketplace is unavailable")?;
    let bundle = tokio::fs::canonicalize(root.join(source))
        .await
        .map_err(|_| "The cached Context Mode marketplace bundle is unavailable")?;
    if !bundle.starts_with(canonical_root) {
        return Err("The cached Context Mode marketplace bundle is outside its checkout".into());
    }
    manifest_version(&bundle).await.map(Some)
}

struct Bundle {
    version: semver::Version,
    path: PathBuf,
    hooks: Vec<String>,
    mcp: Value,
}

fn bundle_cache(root: &FsPath) -> PathBuf {
    root.join("plugins/cache").join(MARKET).join(MARKET)
}

async fn installed_bundle(root: &FsPath) -> Result<Option<Bundle>, String> {
    let cache = bundle_cache(root);
    let mut versions = match tokio::fs::read_dir(&cache).await {
        Ok(versions) => versions,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("Cannot read the Context Mode plugin cache".into()),
    };
    let canonical_home = root
        .canonicalize()
        .map_err(|_| "Cannot resolve the Codex home")?;
    let actual = cache
        .canonicalize()
        .map_err(|_| "Cannot resolve the Context Mode plugin cache")?;
    if actual != bundle_cache(&canonical_home) {
        return Err("The official Context Mode cache has an unexpected path".into());
    }
    let mut count = 0;
    let mut active: Option<semver::Version> = None;
    while let Some(entry) = versions
        .next_entry()
        .await
        .map_err(|_| "Cannot inspect plugin versions")?
    {
        count += 1;
        if count > 64 {
            return Err("The Context Mode cache exceeds its inspection limit".into());
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == "local" {
            return Err("Codex has a local override for the Context Mode plugin".into());
        }
        let kind = entry
            .file_type()
            .await
            .map_err(|_| "Cannot inspect the plugin cache entry")?;
        if kind.is_symlink() {
            return Err("The Context Mode cache contains an unsafe release entry".into());
        }
        if !kind.is_dir() {
            continue;
        }
        let version = semver::Version::parse(&name)
            .map_err(|_| "Codex has a non-release Context Mode cache override")?;
        // Codex orders installed SemVer directories with its SemVer comparator.
        // Local and non-SemVer overrides require native resolution and are
        // intentionally excluded from Deck-managed repairs.
        if active.as_ref().is_none_or(|current| &version > current) {
            active = Some(version);
        }
    }
    let Some(version) = active else {
        return Ok(None);
    };
    let bundle = actual.join(version.to_string());
    for name in [
        ".codex-plugin/plugin.json",
        ".codex-plugin/mcp.json",
        ".codex-plugin/hooks.json",
        "server.mjs",
        "hook.mjs",
    ] {
        let file = bundle.join(name);
        if !file.symlink_metadata().is_ok_and(|m| m.is_file())
            || file.canonicalize().ok().as_ref() != Some(&file)
        {
            return Ok(None);
        }
    }
    let manifest = read_json(&bundle.join(".codex-plugin/plugin.json")).await?;
    if manifest["name"] != MARKET
        || manifest["version"] != version.to_string()
        || manifest["mcpServers"] != "./.codex-plugin/mcp.json"
        || manifest["hooks"] != "./.codex-plugin/hooks.json"
        || bundle.join("plugin.json").symlink_metadata().is_ok()
    {
        return Ok(None);
    }
    let mcp = read_json(&bundle.join(".codex-plugin/mcp.json")).await?;
    let server = &mcp["mcpServers"][MARKET];
    if !mcp["mcpServers"]
        .as_object()
        .is_some_and(|servers| servers.len() == 1)
        || !server.as_object().is_some_and(|server| {
            server.keys().all(|key| {
                matches!(
                    key.as_str(),
                    "command"
                        | "args"
                        | "cwd"
                        | "default_tools_approval_mode"
                        | "omit_tools_from"
                        | "env"
                )
            })
        })
        || server["command"] != "node"
        || server["args"] != json!(["./server.mjs", "--agent", "codex"])
        || server["cwd"] != "."
        || (!server["env"].is_null() && server["env"] != json!({"CODEX_HOME": root}))
    {
        return Ok(None);
    }
    let hooks = read_json(&bundle.join(".codex-plugin/hooks.json")).await?;
    if !incident::native_hooks(&hooks) {
        return Ok(None);
    }
    let hook_keys = [
        "session_start",
        "user_prompt_submit",
        "pre_tool_use",
        "post_tool_use",
    ]
    .map(|event| format!("{PLUGIN}:.codex-plugin/hooks.json:{event}:0:0"))
    .to_vec();
    Ok(Some(Bundle {
        version,
        path: bundle,
        hooks: hook_keys,
        mcp: server.clone(),
    }))
}

fn hooks_approved(state: &Value, hooks: &[String]) -> bool {
    hooks.iter().all(|key| {
        state[key]["enabled"] != false
            && state[key]["trusted_hash"]
                .as_str()
                .is_some_and(|hash| !hash.is_empty())
    })
}

struct Runner {
    home: PathBuf,
    root: PathBuf,
    binary: PathBuf,
    project: Option<PathBuf>,
}

struct Observation {
    status: Status,
    marketplace: bool,
    bundle: Option<Bundle>,
    catalog_version: Option<semver::Version>,
    legacy: Option<Value>,
    incident: Option<Incident>,
    projection: Option<Projection>,
}

impl Runner {
    fn for_app(app: &crate::server::App) -> Result<Self, String> {
        let home = home()?;
        let root = runners::codex_home(&home)?;
        let binary = app.selected_binary()?;
        Ok(Self {
            home,
            root,
            binary,
            project: Some(PathBuf::from(&app.project)),
        })
    }

    fn command(&self, binary: &FsPath) -> Command {
        let mut cmd = Command::new(binary);
        cmd.env("HOME", &self.home)
            .env("CODEX_HOME", &self.root)
            .env("NO_COLOR", "1")
            .current_dir(&self.home);
        cmd
    }

    async fn codex(&self, args: &[&str], seconds: u64, failure: &str) -> Result<Vec<u8>, String> {
        let mut cmd = self.command(&self.binary);
        cmd.args(args);
        run(cmd, Duration::from_secs(seconds))
            .await
            .map_err(|error| format!("{failure} {error}"))
    }

    async fn observe(&self) -> Result<Observation, String> {
        // Native inventory can initialize auth, start an app-server, or refresh
        // plugin caches. Settings reads the persisted configuration and bundles only.
        let local_home = Home::open(&self.root)?;
        let body = local_home
            .as_ref()
            .map(|home| home.snapshot(Target::Config))
            .transpose()?
            .flatten()
            .map(|file| file.body);
        let config: Value = body
            .as_deref()
            .map(toml::from_str)
            .transpose()
            .map_err(|_| "Cannot parse Codex configuration")?
            .unwrap_or_else(|| json!({}));
        let market = &config["marketplaces"][MARKET];
        let marketplace = !market.is_null();
        let plugin = &config["plugins"][PLUGIN];
        let mut observed = Observation {
            status: Status::new(
                State::NotInstalled,
                "Official Codex plugin is available to install.",
            ),
            marketplace,
            bundle: None,
            catalog_version: None,
            legacy: None,
            incident: None,
            projection: None,
        };
        let other_plugin = config["plugins"].as_object().is_some_and(|plugins| {
            plugins
                .keys()
                .any(|id| id != PLUGIN && id.starts_with("context-mode@"))
        });
        let servers: Vec<_> = config["mcp_servers"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(name, spec)| context_server(name, spec))
            .collect();

        let legacy = match servers.as_slice() {
            [(name, spec)] if name.as_str() == MARKET && legacy_server(spec) => Some(*spec),
            _ => None,
        };

        if other_plugin || marketplace && !managed_market(market) {
            observed.status = Status::new(
                State::Conflict,
                "Another Context Mode plugin or a custom marketplace registration needs review in Codex.",
            );
            return Ok(observed);
        }
        if !plugin_features_enabled(&config) || plugin["enabled"] == false {
            observed.status = Status::new(
                State::Disabled,
                "Codex has disabled the plugin or hooks. Enable them there before continuing.",
            );
            return Ok(observed);
        }
        let local = if plugin["enabled"] == true && managed_market(market) {
            installed_bundle(&self.root).await?
        } else {
            None
        };
        let user_hooks = match local_home {
            Some(dir) => dir.snapshot(Target::Hooks)?.map(|snapshot| snapshot.body),
            None => None,
        };
        let user_hooks: Value = user_hooks
            .as_deref()
            .map(incident::parse_json)
            .transpose()
            .map_err(|_| "Cannot parse Codex hooks.json")?
            .unwrap_or(Value::Null);
        let inline = incident::has_hook(&config["hooks"]);
        let file_hook = incident::has_hook(&user_hooks["hooks"]);
        if let (Some(bundle), [(name, direct)]) = (local.as_ref(), servers.as_slice())
            && !inline
            && name.as_str() == MARKET
        {
            observed.incident =
                Incident::detect(&self.root, direct, &user_hooks, bundle).filter(|incident| {
                    match incident.obsolete.symlink_metadata() {
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
                        _ => false,
                    }
                });
            if !file_hook && projection_supported(bundle, &config) {
                observed.projection = body
                    .as_deref()
                    .and_then(|body| incident::projection(&self.root, body, direct))
                    .filter(|projection| projection.version <= bundle.version);
            }
        }
        let stale = observed.incident.is_some()
            || observed
                .projection
                .as_ref()
                .zip(local.as_ref())
                .is_some_and(|(projection, bundle)| projection.version < bundle.version);
        let standalone = !servers.is_empty() && !stale && observed.projection.is_none();
        if inline || file_hook && !stale {
            observed.status = Status::new(
                State::Conflict,
                "Codex has modified, duplicate, or unrecognized Context Mode hook declarations.",
            );
            return Ok(observed);
        }

        if standalone {
            let pending = read_json(&self.root.join(MIGRATION_FILE)).await?;
            let can_migrate = managed_market(market)
                && legacy.is_some_and(|spec| {
                    (plugin.is_null() && pending.is_null()) || &pending == spec
                });
            if can_migrate {
                observed.legacy = legacy.cloned();
                observed.status = Status::new(
                    State::MigrationAvailable,
                    "Install the official plugin and replace the old Codex MCP entry. A failed migration can be retried here.",
                );
            } else {
                observed.status = if plugin.is_null() {
                    Status::new(
                        State::Standalone,
                        "Codex has a standalone Context Mode MCP registration that Deck cannot safely migrate.",
                    )
                } else {
                    Status::new(
                        State::Conflict,
                        "Codex has overlapping Context Mode registrations. Review them before continuing.",
                    )
                };
                return Ok(observed);
            }
        }

        if marketplace {
            observed.catalog_version = catalog_version(&marketplace_root(&self.root)).await?;
        }
        if plugin.is_null() {
            return Ok(observed);
        }
        if !marketplace
            || plugin["enabled"] != true
            || plugin["mcp_servers"][MARKET]["enabled"] == false
        {
            observed.status = Status::new(
                State::Conflict,
                "The Context Mode plugin lacks its official marketplace or its MCP server is disabled.",
            );
            return Ok(observed);
        }
        if let Some(bundle) = local {
            if !standalone {
                observed.status = if stale {
                    Status::new(
                        State::Stale,
                        if observed.projection.is_some() {
                            "The Context Mode MCP entry needs to follow the selected Codex bundle."
                        } else {
                            "Choose Repair once to replace the obsolete Codex MCP and hook declarations."
                        },
                    )
                } else if hooks_approved(&config["hooks"]["state"], &bundle.hooks) {
                    Status::new(
                        State::Installed,
                        "The native plugin and saved hook approvals are present in Codex.",
                    )
                } else {
                    Status::new(
                        State::Incomplete,
                        "Review the plugin hooks in Codex to grant any missing approvals.",
                    )
                };
                observed.status.version = Some(bundle.version.clone());
            }
            observed.bundle = Some(bundle);
        } else if !standalone {
            observed.status = Status::new(
                State::Incomplete,
                "Codex configuration references the plugin, but its installed bundle or MCP declaration is incomplete.",
            );
        }
        Ok(observed)
    }

    async fn apply(&self, action: Action) -> Result<(Status, Outcome), String> {
        let before = self.observe().await?;
        let state = before.status.state;
        if matches!(
            state,
            State::Standalone | State::Conflict | State::Disabled | State::CheckFailed
        ) {
            return Err(before.status.detail.into());
        }
        if state == State::Stale {
            return Err(
                "Reconcile the obsolete Codex registration before changing the plugin.".into(),
            );
        }
        if matches!(action, Action::Migrate) != (state == State::MigrationAvailable) {
            return Err("Refresh Context Mode in Settings and use the action shown there.".into());
        }
        if matches!(action, Action::Install) && before.bundle.is_some() {
            return Ok((before.status, Outcome::Current));
        }
        match action {
            Action::Install => {
                if !matches!(state, State::NotInstalled) && before.bundle.is_none() {
                    return Err("Review the existing Codex registration and its files before adding Context Mode.".into());
                }
                tokio::fs::create_dir_all(&self.root)
                    .await
                    .map_err(|_| "Cannot create the Codex home")?;
                Home::open(&self.root)?.ok_or("Cannot safely open the Codex home")?;
                if !before.marketplace {
                    self.codex(
                        &["plugin", "marketplace", "add", SOURCE],
                        90,
                        "Could not add the official Context Mode marketplace.",
                    )
                    .await?;
                }
                if before.bundle.is_none() {
                    self.codex(
                        &["plugin", "add", PLUGIN],
                        90,
                        "Could not install the Context Mode plugin.",
                    )
                    .await?;
                }
            }
            Action::Migrate => {
                let legacy = before
                    .legacy
                    .as_ref()
                    .ok_or("The legacy registration changed")?;
                let bundle_current = before
                    .bundle
                    .as_ref()
                    .is_some_and(|bundle| Some(&bundle.version) == before.catalog_version.as_ref());
                self.migrate(legacy, bundle_current).await?;
            }
            Action::Update => {
                if before.bundle.is_none() {
                    return Err("Complete the native plugin installation before updating.".into());
                }
                self.codex(
                    &["plugin", "marketplace", "upgrade", MARKET],
                    90,
                    "Could not refresh the Context Mode marketplace.",
                )
                .await?;
            }
        }

        let mut current = self.observe().await?;
        if matches!(action, Action::Update)
            && matches!(current.status.state, State::Installed | State::Incomplete)
            && current.catalog_version.is_some()
            && current.status.version != current.catalog_version
        {
            self.codex(
                &["plugin", "add", PLUGIN],
                90,
                "Could not refresh the installed Context Mode plugin.",
            )
            .await?;
            current = self.observe().await?;
        }
        if current.status.state == State::NotInstalled {
            return Err(
                "Codex finished the command but did not expose the native plugin registration."
                    .into(),
            );
        }
        if !matches!(
            current.status.state,
            State::Installed | State::Incomplete | State::Stale
        ) {
            return Err(current.status.detail.into());
        }
        if current.bundle.is_none() {
            return Err(
                "Codex did not expose the native plugin registration after the command.".into(),
            );
        }
        if current.status.version != current.catalog_version
            || before
                .status
                .version
                .as_ref()
                .zip(current.status.version.as_ref())
                .is_some_and(|(old, new)| new < old)
        {
            return Err(
                "The requested Context Mode version could not be verified in Codex.".into(),
            );
        }
        // Installation and update verify the local package's resulting registration.
        // Plugin hooks are left to Codex's explicit user trust flow.
        let outcome = match action {
            Action::Install | Action::Migrate if before.bundle.is_none() => Outcome::Installed,
            Action::Migrate => Outcome::Current,
            Action::Update if before.status.version != current.status.version => Outcome::Updated,
            Action::Install | Action::Update => Outcome::Current,
        };
        Ok((current.status, outcome))
    }

    async fn migrate(&self, legacy: &Value, bundle_present: bool) -> Result<(), String> {
        let path = tokio::fs::canonicalize(self.root.join("config.toml"))
            .await
            .map_err(|_| "Cannot resolve the Codex configuration")?;
        if !bundle_present {
            Native::check_legacy_context_mode(&self.binary, &self.home, &path, legacy, false)
                .await?;
        }
        // Record the one known entry before installing. A failed or interrupted
        // plugin command may leave both registrations. Only this saved intent
        // permits the migration to resume in that state.
        let journal = self.root.join(MIGRATION_FILE);
        if read_json(&journal).await?.is_null() {
            use std::io::Write;
            let mut saved = tempfile::NamedTempFile::new_in(&self.root)
                .map_err(|_| "Cannot start the Context Mode migration")?;
            saved
                .write_all(legacy.to_string().as_bytes())
                .and_then(|()| saved.as_file().sync_all())
                .map_err(|_| "Cannot save the legacy Context Mode registration")?;
            saved
                .persist_noclobber(&journal)
                .map_err(|_| "The Context Mode migration changed. Refresh Settings and retry.")?;
        }
        if !bundle_present {
            self.codex(
                &["plugin", "add", PLUGIN],
                90,
                "Could not install the Context Mode plugin. The legacy MCP entry is still available.",
            ).await?;
        }
        let current = self.observe().await?;
        if current.status.state != State::MigrationAvailable
            || current.legacy.as_ref() != Some(legacy)
            || !current
                .bundle
                .as_ref()
                .is_some_and(|bundle| Some(&bundle.version) == current.catalog_version.as_ref())
        {
            return Err("The native plugin or legacy entry could not be verified. Refresh Settings before retrying.".into());
        }
        Native::check_legacy_context_mode(&self.binary, &self.home, &path, legacy, true).await?;
        if !config(&self.root).await?["mcp_servers"][MARKET].is_null() {
            return Err(
                "Codex did not remove the legacy entry. Retry the migration from Settings.".into(),
            );
        }
        tokio::fs::remove_file(&journal)
            .await
            .map_err(|_| "The entry was migrated. Refresh Settings to continue plugin setup.")?;
        Ok(())
    }

    async fn mcp_inventory(&self) -> Result<Vec<Value>, String> {
        let root = serde_json::to_string(&marketplace_root(&self.root))
            .map_err(|_| "Invalid local marketplace path")?;
        let source = format!("marketplaces.context-mode.source={root}");
        let inventory = self
            .codex(
                &[
                    "-c",
                    "marketplaces.context-mode.source_type=\"local\"",
                    "-c",
                    &source,
                    "mcp",
                    "list",
                    "--json",
                ],
                8,
                "Codex could not verify the native MCP registration.",
            )
            .await?;
        serde_json::from_slice(&inventory)
            .map_err(|_| "Codex returned an invalid MCP inventory".into())
    }

    async fn verify_registration(
        &self,
        bundle: &FsPath,
        direct: Option<&Value>,
    ) -> Result<Vec<Value>, String> {
        let servers = self.mcp_inventory().await?;
        if direct.is_some_and(|entry| !effective_direct_registration(&servers, entry)) {
            return Err(
                "Codex did not select the policy-preserving Context Mode MCP entry.".into(),
            );
        }
        match matching_registration(&servers, bundle).await {
            Registration::Native => {},
            Registration::Missing => return Err("Codex did not expose an enabled Context Mode MCP registration.".into()),
            Registration::Conflict => return Err("Codex exposed multiple enabled Context Mode MCP registrations.".into()),
            Registration::Unrecognized => return Err("Deck could not match the reported MCP command to the installed Context Mode bundle.".into()),
        }
        let hooks = Native::inspect_context_mode_hooks(
            &self.binary,
            self.project.as_deref().unwrap_or(&self.home),
        )
        .await?;
        verify_hook_inventory(&hooks, bundle)?;
        Ok(hooks)
    }
}

async fn manage(
    app: &crate::server::App,
    operation: Option<lifecycle::Operation>,
    owned: bool,
) -> Result<lifecycle::Report, String> {
    Runner::for_app(app)?.manage(operation, owned).await
}

impl Runner {
    async fn manage(
        &self,
        operation: Option<lifecycle::Operation>,
        owned: bool,
    ) -> Result<lifecycle::Report, String> {
        self.manage_inner(operation, owned, true).await
    }

    // The read-only Refresh path never starts a transaction. If it observes
    // drift the coordinator retries under a maintenance reservation.
    async fn manage_inner(
        &self,
        operation: Option<lifecycle::Operation>,
        owned: bool,
        may_repair: bool,
    ) -> Result<lifecycle::Report, String> {
        use lifecycle::Operation::{
            Disable, Enable, Install, Migrate, Refresh, Repair, Uninstall, Update,
        };

        let home = Home::open(&self.root)?;
        let pending = home.as_ref().map(Home::pending).transpose()?.flatten();
        let mut outcome = operation.map(|_| Outcome::Current);
        if let Some(journal) = pending {
            let refresh_repairs = journal.permits_refresh(&self.root);
            if !may_repair
                || !(operation == Some(Repair) || operation == Some(Refresh) && refresh_repairs)
            {
                if !may_repair || matches!(operation, None | Some(Enable | Disable | Refresh)) {
                    let mut report = lifecycle::Report::new(Status::new(
                        State::Incomplete,
                        if refresh_repairs {
                            "A Context Mode configuration repair is pending."
                        } else {
                            "Choose Repair to authorize recovery of the obsolete Codex registration."
                        },
                    ));
                    report.actions.push(Repair);
                    report.refresh_repairs = refresh_repairs;
                    return Ok(report);
                }
                return Err("Finish the pending Codex repair before changing Context Mode.".into());
            }
            let directory = home.as_ref().unwrap();
            let recovery = async {
                let bundle = installed_bundle(&self.root)
                    .await?
                    .ok_or("The replacement Codex plugin is unavailable")?;
                if bundle_fingerprint(&bundle.path)? != journal.bundle {
                    return Err("The replacement Codex plugin changed during a partially published repair. The recovery journal has been retained.".into());
                }
                directory.finish(&journal)
            }
            .await;
            match recovery {
                Ok(()) => outcome = Some(Outcome::Updated),
                Err(error) if !directory.discard_unpublished(&journal)? => return Err(error),
                Err(_) => {}
            }
        }

        let mut observed = self.observe().await?;
        let mut policy_conflict = false;
        let prior_receipt = if owned && matches!(operation, Some(Uninstall | Update)) {
            self.owned_receipt(&observed).await?
        } else {
            None
        };
        if observed.status.state == State::Stale {
            let bundle = observed
                .bundle
                .as_ref()
                .expect("a stale registration has a qualified bundle");
            let config = config(&self.root).await?;
            policy_conflict =
                !self.equivalent_policy(bundle, &config) && !projection_supported(bundle, &config);
            if may_repair
                && !policy_conflict
                && (operation == Some(Repair)
                    || operation == Some(Refresh) && observed.projection.is_some())
            {
                let home = home.as_ref().ok_or("The Codex home was replaced")?;
                self.repair_registration(home, bundle, &observed, operation == Some(Repair))
                    .await?;
                observed = self.observe().await?;
                if !matches!(observed.status.state, State::Installed | State::Incomplete) {
                    return Err("Codex did not retain the reconciled registration.".into());
                }
                outcome = Some(Outcome::Updated);
            }
        }
        match operation {
            Some(Install | Update | Migrate) => {
                if observed.status.state == State::Stale {
                    return Err(
                        "Repair the stale Codex registration before changing the plugin.".into(),
                    );
                }
                if owned && operation == Some(Update) && prior_receipt.is_none() {
                    return Err("The Deck-owned Codex plugin changed outside Deck. Review its configuration and files before updating.".into());
                }
                let action = match operation {
                    Some(Install) => Action::Install,
                    Some(Update) => Action::Update,
                    _ => Action::Migrate,
                };
                let cache_absent = if matches!(action, Action::Install | Action::Migrate) {
                    match bundle_cache(&self.root).symlink_metadata() {
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
                        _ => false,
                    }
                } else {
                    false
                };
                if matches!(action, Action::Install) && observed.bundle.is_none() && !cache_absent {
                    return Err("A pre-existing Context Mode cache needs review before installing in Codex.".into());
                }
                let prior_projection = observed.projection;
                let (_, result) = self.apply(action).await?;
                observed = self.observe().await?;
                if observed.status.state == State::Stale {
                    if prior_projection.is_none() || prior_projection != observed.projection {
                        return Err("The Codex registration changed during the native plugin operation. Refresh Settings and review the repair action.".into());
                    }
                    let bundle = observed
                        .bundle
                        .as_ref()
                        .expect("a stale registration has a qualified bundle");
                    let home = home.as_ref().ok_or("The Codex home was replaced")?;
                    self.repair_registration(home, bundle, &observed, false)
                        .await?;
                    observed = self.observe().await?;
                    if !matches!(observed.status.state, State::Installed | State::Incomplete) {
                        return Err("Codex did not retain the reconciled registration.".into());
                    }
                }
                outcome = Some(result);
                if matches!(outcome, Some(Outcome::Installed)) {
                    if cache_absent {
                        self.save_receipt(&observed).await?;
                    } else {
                        // Re-establishing a registration does not establish ownership of a prior cache.
                        outcome = Some(Outcome::Current);
                    }
                } else if prior_receipt.is_some() && matches!(operation, Some(Update)) {
                    self.save_receipt(&observed).await?;
                }
            }
            Some(Uninstall) => {
                if !owned {
                    return Err(
                        "Deck cannot establish ownership of this Codex installation.".into(),
                    );
                }
                if self.uninstalled().await? {
                    if let Some(home) = &home {
                        home.remove_receipt()?;
                    }
                } else {
                    if prior_receipt.is_none() {
                        return Err("The Codex plugin is external or its configuration or files changed. Review it in Codex before uninstalling.".into());
                    }
                    self.codex(
                        &["plugin", "remove", PLUGIN],
                        90,
                        "Codex could not remove the Deck-owned Context Mode plugin.",
                    )
                    .await?;
                    if !self.uninstalled().await? {
                        return Err("Codex did not fully remove the Deck-owned plugin.".into());
                    }
                    observed = self.observe().await?;
                    home.as_ref()
                        .ok_or("The Codex home was replaced")?
                        .remove_receipt()?;
                    outcome = Some(Outcome::Updated);
                }
            }
            None | Some(Refresh | Repair | Enable | Disable) => {}
        }

        let state = observed.status.state;
        let mut report = lifecycle::Report::new(observed.status);
        report.outcome = outcome;
        report.available_version = observed.catalog_version.map(|v| v.to_string());
        report.source = match state {
            State::Standalone | State::MigrationAvailable => "standalone",
            _ if observed.marketplace || observed.bundle.is_some() => "marketplace",
            _ => "unknown",
        }
        .into();
        if state == State::NotInstalled {
            report.actions.push(Install);
        }
        if state == State::MigrationAvailable {
            report.actions.push(Migrate);
        }
        if observed.bundle.is_some() && matches!(state, State::Installed | State::Incomplete) {
            report.actions.push(Update);
        }
        if owned && observed.projection.is_none() && observed.incident.is_none() {
            report.actions.push(Uninstall);
        }
        if state == State::Stale {
            report.plugin = "declared".into();
            report.mcp = "stale".into();
            report.hooks = "stale".into();
            if policy_conflict {
                report.status.state = State::Conflict;
                report.status.detail = "Codex cannot replace the obsolete MCP declaration while preserving its deferred-tool policy.";
                report.effective = "blocked".into();
                report.diagnostic = Some("The active bundle does not reproduce the obsolete entry's environment, tool omission or approval policy. The original configuration is intact.".into());
            } else {
                report.actions.push(Repair);
                report.refresh_repairs = observed.projection.is_some();
            }
        } else if let Some(bundle) = &observed.bundle {
            report.plugin = "declared".into();
            report.mcp = "declared".into();
            report.hooks = if state == State::Installed {
                "approval_saved"
            } else {
                "untrusted"
            }
            .into();

            // Persisted approvals are hints. Only Codex can attest to hashes and
            // effective enablement, including configuration layers outside this file.
            if state == State::Installed
                && !(may_repair && operation == Some(Refresh))
                && matches!(
                    operation,
                    Some(Install | Update | Migrate | Refresh | Repair)
                )
            {
                match self
                    .probe_bundle(bundle, observed.projection.is_some())
                    .await
                {
                    Ok(()) => {
                        report.mcp = "local_tools_verified".into();
                        report.hooks = "trusted".into();
                    }
                    Err(error) => {
                        report.status.state = State::Incomplete;
                        report.status.detail =
                            "The Codex Context Mode integration could not be verified.";
                        report.diagnostic = Some(error);
                    }
                }
            }
        }
        Ok(report)
    }

    async fn repair_registration(
        &self,
        home: &Home,
        bundle: &Bundle,
        observed: &Observation,
        explicit_repair: bool,
    ) -> Result<(), String> {
        if observed.projection.is_none() && !(explicit_repair && observed.incident.is_some()) {
            return Err(
                "Choose Repair to authorize replacing the obsolete Codex registration.".into(),
            );
        }
        let config_file = home
            .snapshot(Target::Config)?
            .ok_or("Codex configuration is unavailable")?;
        let config: Value =
            toml::from_str(&config_file.body).map_err(|_| "Cannot parse Codex configuration")?;
        let direct = &config["mcp_servers"][MARKET];
        let latest = self.observe().await?;
        if latest
            .bundle
            .as_ref()
            .is_none_or(|selected| selected.path != bundle.path || selected.mcp != bundle.mcp)
            || latest.status.state != State::Stale
        {
            return Err(
                "The obsolete Codex registration or its replacement changed during repair.".into(),
            );
        }
        let project_direct =
            observed.projection.is_some() || !self.equivalent_policy(bundle, &config);
        if project_direct && !projection_supported(bundle, &config) {
            return Err(
                "The Codex MCP entry cannot be rebound while preserving its policy.".into(),
            );
        }
        let mut changes = Vec::new();
        if let Some(incident) = &observed.incident {
            let hooks_file = home
                .snapshot(Target::Hooks)?
                .ok_or("Codex hooks.json is unavailable")?;
            let hooks = incident::parse_json(&hooks_file.body)
                .map_err(|_| "Cannot parse Codex hooks.json")?;
            let check = Incident::detect(&self.root, direct, &hooks, bundle)
                .filter(|check| check == incident && latest.incident.as_ref() == Some(check))
                .ok_or("The obsolete Codex registration changed during repair")?;
            let new_hooks = serde_json::to_string_pretty(&check.hooks)
                .map_err(|_| "Cannot encode Codex hook configuration")?
                + "\n";
            changes.push((Target::Hooks, hooks_file, new_hooks));
        } else if latest.projection != observed.projection
            || incident::projection(&self.root, &config_file.body, direct) != observed.projection
        {
            return Err("The Deck-managed Codex MCP entry changed during repair.".into());
        }
        let generation = bundle_fingerprint(&bundle.path)?;
        if let Some(project) = &self.project {
            let config_path = self
                .root
                .join("config.toml")
                .canonicalize()
                .map_err(|_| "Cannot resolve the Codex configuration")?;
            Native::check_legacy_context_mode(&self.binary, project, &config_path, direct, false)
                .await?;
            if project_direct
                && !effective_direct_registration(&self.mcp_inventory().await?, direct)
            {
                return Err("Codex did not select the direct Context Mode MCP entry as its sole enabled registration.".into());
            }
        }
        let new_config = if project_direct {
            incident::rebind_server(&self.root, &config_file.body, config, bundle)?
        } else {
            incident::without_direct_entry(&config_file.body)?
        };
        changes.insert(0, (Target::Config, config_file, new_config));
        if installed_bundle(&self.root)
            .await?
            .is_none_or(|selected| selected.path != bundle.path || selected.mcp != bundle.mcp)
            || bundle_fingerprint(&bundle.path)? != generation
        {
            return Err(
                "The selected Codex plugin changed during repair. Refresh and retry.".into(),
            );
        }
        let journal = home.prepare(generation, changes, explicit_repair)?;
        if bundle_fingerprint(&bundle.path)? != journal.bundle {
            return Err("The replacement Codex plugin changed before repair. The recovery journal has been retained.".into());
        }
        home.finish(&journal)
    }

    async fn probe_bundle(&self, bundle: &Bundle, projected: bool) -> Result<(), String> {
        if !marketplace_root(&self.root).is_dir() {
            return Err(
                "The local marketplace snapshot is unavailable for offline verification.".into(),
            );
        }
        let before = bundle_fingerprint(&bundle.path)?;
        let direct = if projected {
            Some(config(&self.root).await?["mcp_servers"][MARKET].clone())
        } else {
            None
        };
        let hooks = self
            .verify_registration(&bundle.path, direct.as_ref())
            .await?;
        if !hooks_ready(&hooks) {
            return Err(
                "Review the four Context Mode plugin hooks and their current trust in Codex."
                    .into(),
            );
        }
        let node = crate::runner_management::path_tool("node")?;
        if bundle_fingerprint(&bundle.path)? != before {
            return Err("The selected Context Mode bundle changed before verification.".into());
        }
        let probe = lifecycle::probe(&node, &bundle.path.join("server.mjs"), "codex").await?;
        if bundle_fingerprint(&bundle.path)? != before {
            return Err("The selected Context Mode bundle changed during verification.".into());
        }
        let _ = (probe.version, probe.tools);
        Ok(())
    }

    fn equivalent_policy(&self, bundle: &Bundle, config: &Value) -> bool {
        let policy = &config["plugins"][PLUGIN]["mcp_servers"][MARKET];
        let environment = &config["mcp_servers"][MARKET]["env"];
        policy.is_null()
            && (environment.is_null()
                || self.root == self.home.join(".codex")
                || environment == &bundle.mcp["env"])
            && bundle.mcp["omit_tools_from"] == json!(["deferred"])
            && bundle.mcp["default_tools_approval_mode"] == "approve"
    }

    async fn receipt_data(&self, observed: &Observation) -> Result<Option<String>, String> {
        let cfg = config(&self.root).await?;
        let plugin = &cfg["plugins"][PLUGIN];
        if !matches!(observed.status.state, State::Installed | State::Incomplete)
            || plugin != &json!({"enabled":true})
            || !managed_market(&cfg["marketplaces"][MARKET])
            || observed.bundle.is_none()
            || observed.projection.is_some()
        {
            return Ok(None);
        }
        let cache = bundle_cache(&self.root);
        let cache = cache
            .canonicalize()
            .map_err(|_| "Cannot resolve the plugin cache")?;
        Ok(Some(
            bundle_fingerprint(&cache)? + "\n" + &cfg["marketplaces"][MARKET].to_string(),
        ))
    }

    async fn uninstalled(&self) -> Result<bool, String> {
        Ok(config(&self.root).await?["plugins"][PLUGIN].is_null()
            && matches!(bundle_cache(&self.root).symlink_metadata(),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound
            ))
    }

    async fn owned_receipt(&self, observed: &Observation) -> Result<Option<String>, String> {
        let Some(home) = Home::open(&self.root)? else {
            return Ok(None);
        };
        let saved = home.receipt()?;
        let actual = self.receipt_data(observed).await?;
        Ok(actual.filter(|value| saved.as_ref() == Some(value)))
    }

    async fn save_receipt(&self, observed: &Observation) -> Result<(), String> {
        let home = Home::open(&self.root)?.ok_or("The Codex home is unavailable")?;
        let evidence = self
            .receipt_data(observed)
            .await?
            .ok_or("Cannot establish ownership of the resulting Codex installation")?;
        home.save_receipt(&evidence)
    }
}

fn projection_supported(bundle: &Bundle, config: &Value) -> bool {
    // The same-name direct server wins over the native one. Do not shadow
    // a user override or a changed approval policy on the selected plugin.
    config["plugins"][PLUGIN]["mcp_servers"][MARKET].is_null()
        && bundle.mcp["default_tools_approval_mode"] == "approve"
        && (bundle.mcp["omit_tools_from"].is_null()
            || bundle.mcp["omit_tools_from"] == json!(["deferred"]))
}

fn effective_direct_registration(servers: &[Value], expected: &Value) -> bool {
    let mut enabled = enabled_context_servers(servers);
    let Some(server) = enabled.next() else {
        return false;
    };
    let transport = &server["transport"];
    enabled.next().is_none()
        && server["name"] == MARKET
        && transport["type"] == "stdio"
        && transport["command"] == expected["command"]
        && transport["args"] == expected["args"]
        && transport["env"] == expected["env"]
        && transport["env_vars"].as_array().is_none_or(Vec::is_empty)
        && transport["cwd"].is_null()
}

fn bundle_fingerprint(root: &FsPath) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    use std::{
        fs,
        io::Read,
        os::unix::fs::{MetadataExt, OpenOptionsExt},
    };
    const BYTES: u64 = 64 * 1024 * 1024;
    let mut digest = Sha256::new();
    let mut paths = vec![root.to_path_buf()];
    let mut count = 0;
    let mut remaining = BYTES;
    while let Some(path) = paths.pop() {
        count += 1;
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)
            .map_err(|_| "Cannot safely open a Context Mode package entry")?;
        let meta = file
            .metadata()
            .map_err(|_| "Cannot inspect a Context Mode package entry")?;
        if count > 1024 || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o022 != 0 {
            return Err(
                "The Context Mode package has unsafe ownership, permissions or size".into(),
            );
        }
        let name = path
            .strip_prefix(root)
            .unwrap()
            .as_os_str()
            .as_encoded_bytes();
        digest.update(name.len().to_le_bytes());
        digest.update(name);
        for value in [
            meta.dev(),
            meta.ino(),
            meta.len(),
            u64::from(meta.mode()),
            meta.mtime() as u64,
            meta.mtime_nsec() as u64,
        ] {
            digest.update(value.to_le_bytes());
        }
        if meta.is_dir() {
            let mut entries = fs::read_dir(&path)
                .map_err(|_| "Cannot list the Context Mode package")?
                .take(1025)
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| "Cannot inspect the Context Mode package")?;
            if count + entries.len() > 1024 {
                return Err("The Context Mode package exceeds its inspection limit".into());
            }
            entries.sort_unstable();
            paths.extend(entries);
        } else if meta.is_file() && meta.nlink() == 1 && meta.len() <= remaining {
            let read = std::io::copy(&mut file.take(remaining + 1), &mut digest)
                .map_err(|_| "Cannot read a Context Mode package entry")?;
            remaining = remaining
                .checked_sub(read)
                .ok_or("The Context Mode package exceeds its inspection limit")?;
        } else {
            return Err(
                "The Context Mode package contains an unsafe file or exceeds its inspection limit"
                    .into(),
            );
        }
    }
    Ok(format!("{:x}", digest.finalize()))
}

async fn manifest_version(root: &FsPath) -> Result<semver::Version, String> {
    let body = runners::read(&root.join(".codex-plugin/plugin.json"))
        .await?
        .ok_or("The Context Mode plugin manifest is missing")?;
    let manifest: Value =
        serde_json::from_str(&body).map_err(|_| "Invalid Context Mode plugin manifest")?;
    manifest["version"]
        .as_str()
        .filter(|_| manifest["name"] == MARKET)
        .and_then(|v| semver::Version::parse(v).ok())
        .ok_or("Invalid Context Mode manifest version".into())
}

#[derive(Debug, PartialEq, Eq)]
enum Registration {
    Missing,
    Native,
    Conflict,
    Unrecognized,
}

fn server_script(spec: &Value) -> Option<PathBuf> {
    if !spec["url"].is_null() || !spec["command"].as_str().is_some_and(node_command) {
        return None;
    }
    let args = spec["args"].as_array()?;
    if args.len() != 3 || args[1] != "--agent" || args[2] != "codex" {
        return None;
    }
    let script = FsPath::new(args[0].as_str()?);
    if script.is_absolute() {
        return Some(script.to_owned());
    }
    let cwd = FsPath::new(spec["cwd"].as_str()?);
    cwd.is_absolute().then(|| cwd.join(script))
}

async fn bundle_server(spec: &Value, bundle: &FsPath) -> bool {
    let Some(path) = server_script(spec) else {
        return false;
    };
    tokio::fs::canonicalize(path)
        .await
        .is_ok_and(|p| p == bundle.join("server.mjs"))
}

fn enabled_context_servers(servers: &[Value]) -> impl Iterator<Item = &Value> {
    servers.iter().filter(|s| {
        s["enabled"] == true
            && s["name"]
                .as_str()
                .is_some_and(|name| context_server(name, &s["transport"]))
    })
}

async fn matching_registration(servers: &[Value], bundle: &FsPath) -> Registration {
    let mut enabled = enabled_context_servers(servers);
    let Some(server) = enabled.next() else {
        return Registration::Missing;
    };
    if enabled.next().is_some() {
        return Registration::Conflict;
    }
    if server["name"] == MARKET
        && server["transport"]["type"] == "stdio"
        && bundle_server(&server["transport"], bundle).await
    {
        Registration::Native
    } else {
        Registration::Unrecognized
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Install,
    Migrate,
    Update,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Installed,
    Updated,
    Current,
}

#[path = "context_mode_api.rs"]
mod api;
#[path = "context_mode_lifecycle.rs"]
pub(crate) mod lifecycle;
#[cfg(test)]
use api::Request;
pub use api::{change, inspect, inspect_selected};
#[allow(unused_imports)]
pub(crate) use lifecycle::{enabled, fingerprint};

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn runner(home: &FsPath, binary: PathBuf) -> Runner {
        Runner {
            home: home.to_owned(),
            root: home.join("custom-codex"),
            binary,
            project: None,
        }
    }

    // Protects the Settings entry point for the old Deck-owned MCP registration.
    #[tokio::test]
    async fn context_mode_offers_legacy_migration_without_running_codex() {
        let home = tempfile::tempdir().unwrap();
        let runner = runner(home.path(), home.path().join("must-not-run"));
        std::fs::create_dir(&runner.root).unwrap();
        let fixture = r#"
[marketplaces.context-mode]
source_type = "git"
source = "https://github.com/mksglu/context-mode.git"
[mcp_servers.context-mode]
command = "/fixture/bin/context-mode"
args = ["mcp"]
[mcp_servers.other]
command = "other"
"#;
        let config = runner.root.join("config.toml");
        std::fs::write(&config, fixture).unwrap();
        let status = runner.observe().await.unwrap().status;
        assert_eq!(
            serde_json::to_value(status.state).unwrap(),
            "migration_available"
        );
        assert_eq!(std::fs::read_to_string(config).unwrap(), fixture);
    }

    // Protects the user-authorized migration across lost command acknowledgments and a
    // rejected versioned write. The fixture never runs Codex, Node, Git, or a package manager.
    #[tokio::test]
    async fn context_mode_migration_retries_without_reinstalling_or_replacing_other_servers() {
        use std::fs;
        let home = tempfile::tempdir().unwrap();
        let binary = home.path().join("codex");
        let runner = runner(home.path(), binary.clone());
        let catalog = marketplace_root(&runner.root);
        let cache = runner
            .root
            .join("plugins/cache/context-mode/context-mode/2.2.1");
        let manifest = r#"{"name":"context-mode","version":"2.2.1","mcpServers":"./.codex-plugin/mcp.json","hooks":"./.codex-plugin/hooks.json"}"#;
        fs::create_dir_all(catalog.join(".agents/plugins")).unwrap();
        fs::create_dir_all(catalog.join("plugin/.codex-plugin")).unwrap();
        fs::create_dir_all(cache.join(".codex-plugin")).unwrap();
        fs::write(catalog.join(".agents/plugins/marketplace.json"), r#"{"name":"context-mode","plugins":[{"name":"context-mode","source":{"source":"local","path":"./plugin"}}]}"#).unwrap();
        fs::write(catalog.join("plugin/.codex-plugin/plugin.json"), manifest).unwrap();
        fs::write(cache.join(".codex-plugin/plugin.json"), manifest).unwrap();
        fs::write(cache.join(".codex-plugin/mcp.json"), r#"{"mcpServers":{"context-mode":{"command":"node","args":["./server.mjs","--agent","codex"],"cwd":"."}}}"#).unwrap();
        fs::write(cache.join("hook.mjs"), "").unwrap();
        let mut hooks = json!({});
        for (event, matcher) in incident::codex_events() {
            let mut group = json!({"hooks":[{"type":"command","command":r#"node "${PLUGIN_ROOT}/hook.mjs" --agent codex"#,"timeout":5}]});
            if let Some(matcher) = matcher {
                group["matcher"] = json!(matcher);
            }
            hooks[event] = json!([group]);
        }
        fs::write(
            cache.join(".codex-plugin/hooks.json"),
            json!({"hooks":hooks}).to_string(),
        )
        .unwrap();
        fs::write(cache.join("cli.mjs"), "").unwrap();
        fs::write(cache.join("server.mjs"), "").unwrap();
        let original = r#"[marketplaces.context-mode]
source_type = "git"
source = "https://github.com/mksglu/context-mode.git"

[mcp_servers.context-mode]
command = "/fixture/bin/context-mode"
args = ["mcp"]

# Independent server
[mcp_servers.personal]
command = "keep"
args = ["this"]
"#;
        let file = runner.root.join("config.toml");
        fs::write(&file, original).unwrap();
        fs::write(home.path().join("data"), "preserve opaque data").unwrap();
        crate::test_python::write_script(
            &binary,
            r#"#!/usr/bin/env python3
import hashlib, json, sys, tomllib
from pathlib import Path
home = Path(__file__).parent
root = home / 'custom-codex'
file = root / 'config.toml'
args = sys.argv[1:]
with (home / 'commands').open('a') as log:
    log.write(' '.join(args[:3]) + '\n')
if args == ['plugin', 'add', 'context-mode@context-mode']:
    assert (root / '.deck-context-mode-migration.json').exists()
    assert '[mcp_servers.context-mode]' in file.read_text()
    with file.open('a') as config:
        config.write('''
[plugins."context-mode@context-mode"]
enabled = true
[hooks.state."context-mode@context-mode:.codex-plugin/hooks.json:session_start:0:0"]
trusted_hash = "sha256:fixture"
[hooks.state."context-mode@context-mode:.codex-plugin/hooks.json:user_prompt_submit:0:0"]
trusted_hash = "sha256:fixture"
[hooks.state."context-mode@context-mode:.codex-plugin/hooks.json:pre_tool_use:0:0"]
trusted_hash = "sha256:fixture"
[hooks.state."context-mode@context-mode:.codex-plugin/hooks.json:post_tool_use:0:0"]
trusted_hash = "sha256:fixture"
''')
    sys.exit(1)  # Installation happened but command acknowledgment was lost.
if args == ['mcp', 'list', '--json']:
    print(json.dumps([{'name':'context-mode','enabled':True,'transport':{
        'type':'stdio','command':'node','args':['./server.mjs','--agent','codex'],
        'cwd':str(root / 'plugins/cache/context-mode/context-mode/2.2.1')}}]))
    sys.exit()
assert args[0] == 'app-server'
for line in sys.stdin:
    request = json.loads(line)
    method = request['method']
    if method == 'initialized':
        continue
    body = file.read_text()
    version = hashlib.sha256(body.encode()).hexdigest()
    if method == 'initialize':
        result = {'userAgent':'deck2/0.170.0'}
    elif method == 'config/read':
        assert request['params']['includeLayers']
        layers = [{'name':{'type':'user','file':str(file)},'version':version,
                   'config':tomllib.loads(body)}]
        if (home / 'foreign-layer').exists():
            layers.append({'name':{'type':'system'},'config':{
                'mcp_servers':{'context-mode':{'url':'https://example.invalid/mcp'}}}})
        result = {'layers':layers}
    elif method == 'config/value/write':
        params = request['params']
        assert params == {'keyPath':'mcp_servers.context-mode','value':None,
            'mergeStrategy':'replace','expectedVersion':version,'filePath':str(file)}
        with (home / 'writes').open('a') as log:
            log.write('write\n')
        if (home / 'reject').exists():
            print(json.dumps({'id':request['id'],'error':{'code':-1,'message':'version conflict'}}), flush=True)
            continue
        start = body.index('[mcp_servers.context-mode]')
        end = body.index('# Independent server')
        file.write_text(body[:start] + body[end:])
        result = {'status':'ok'}
    elif method == 'hooks/list':
        result = {'data':[{'cwd':str(home),'errors':[],'hooks':[{
            'source':'plugin','pluginId':'context-mode@context-mode',
            'enabled':True,'trustStatus':'trusted'}]}]}
    else:
        raise AssertionError(method)
    print(json.dumps({'id':request['id'],'result':result}), flush=True)
"#,
        );

        for _ in 0..2 {
            assert_eq!(
                runner.observe().await.unwrap().status.state,
                State::MigrationAvailable
            );
        }
        assert_eq!(fs::read_to_string(&file).unwrap(), original);
        assert!(!home.path().join("commands").exists());
        assert!(!runner.root.join(MIGRATION_FILE).exists());
        let source = passive_source(&runner.root).await.unwrap();
        assert_eq!(serde_json::from_str::<PathBuf>(&source).unwrap(), catalog);
        for wrong_action in [Action::Install, Action::Update] {
            assert!(runner.apply(wrong_action).await.is_err());
        }
        assert!(!home.path().join("commands").exists());

        fs::write(home.path().join("foreign-layer"), "").unwrap();
        assert!(runner.apply(Action::Migrate).await.is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), original);
        assert!(!runner.root.join(MIGRATION_FILE).exists());
        fs::remove_file(home.path().join("foreign-layer")).unwrap();

        assert!(runner.apply(Action::Migrate).await.is_err());
        assert_eq!(
            runner.observe().await.unwrap().status.state,
            State::MigrationAvailable
        );
        assert_eq!(
            fs::read_to_string(&file).unwrap().lines().next(),
            original.lines().next()
        );
        assert!(!config(&runner.root).await.unwrap()["mcp_servers"][MARKET].is_null());

        fs::write(home.path().join("foreign-layer"), "").unwrap();
        assert!(runner.apply(Action::Migrate).await.is_err());
        assert!(!home.path().join("writes").exists());
        fs::remove_file(home.path().join("foreign-layer")).unwrap();

        fs::write(home.path().join("reject"), "").unwrap();
        let before_rejection = fs::read_to_string(&file).unwrap();
        assert!(runner.apply(Action::Migrate).await.is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), before_rejection);
        assert_eq!(
            runner.observe().await.unwrap().status.state,
            State::MigrationAvailable
        );
        fs::remove_file(home.path().join("reject")).unwrap();

        let (status, _) = runner.apply(Action::Migrate).await.unwrap();
        assert_eq!(status.state, State::Installed);
        assert!(!runner.root.join(MIGRATION_FILE).exists());
        assert!(
            !fs::read_to_string(&file)
                .unwrap()
                .contains("[mcp_servers.context-mode]")
        );
        assert!(fs::read_to_string(&file).unwrap().contains(
            "# Independent server\n[mcp_servers.personal]\ncommand = \"keep\"\nargs = [\"this\"]"
        ));
        assert_eq!(
            fs::read_to_string(home.path().join("data")).unwrap(),
            "preserve opaque data"
        );
        let commands = fs::read_to_string(home.path().join("commands")).unwrap();
        assert_eq!(commands.matches("plugin add").count(), 1);
        assert!(!commands.contains("plugin list"));
        assert!(!commands.contains("marketplace"));
        assert_eq!(
            runner.observe().await.unwrap().status.state,
            State::Installed
        );
        assert_eq!(
            fs::read_to_string(home.path().join("commands")).unwrap(),
            commands
        );
    }

    #[tokio::test]
    async fn context_mode_distinguishes_resolved_plugin_paths_from_duplicates() {
        let temp = tempfile::tempdir().unwrap();
        let bundle = temp
            .path()
            .canonicalize()
            .unwrap()
            .join("context-mode/2.2.1");
        std::fs::create_dir_all(&bundle).unwrap();
        let script = bundle.join("server.mjs");
        std::fs::write(&script, "").unwrap();
        let mut row = json!({"name":MARKET,"enabled":true,"transport":{"type":"stdio",
            "command":"/opt/node/bin/node","args":[script,"--agent","codex"]}});
        assert_eq!(
            matching_registration(&[row.clone()], &bundle).await,
            Registration::Native
        );
        assert_eq!(
            matching_registration(&[row.clone(), row.clone()], &bundle).await,
            Registration::Conflict
        );
        row["transport"]["args"][0] = json!("other.mjs");
        assert_eq!(
            matching_registration(&[row], &bundle).await,
            Registration::Unrecognized
        );
        let hook = format!(
            "\"/opt/node/bin/node\" \"{}/hook.mjs\" --agent codex",
            bundle.display()
        );
        assert!(bundle_hook(&hook, &bundle));
        assert!(!bundle_hook(&format!("{hook} && other-command"), &bundle));
        let plugin = json!({"source":"plugin","pluginId":PLUGIN,"enabled":true,"trustStatus":"trusted","eventName":"preToolUse","matcher":"Bash"});
        let mut user = json!({"source":"user","enabled":false,"trustStatus":"trusted","eventName":"preToolUse","matcher":"Bash","command":hook});
        assert!(verify_hook_inventory(&[plugin.clone(), user.clone()], &bundle).is_ok());
        user["enabled"] = json!(true);
        assert!(
            verify_hook_inventory(&[plugin.clone(), user.clone()], &bundle)
                .unwrap_err()
                .contains("same event")
        );
        user["matcher"] = json!("Edit");
        assert!(verify_hook_inventory(&[plugin, user], &bundle).is_ok());
    }

    // Protects installer ownership. An aliased standalone server can be
    // shadowed in native inventory, but setup must preserve its config bytes.
    #[tokio::test]
    async fn context_mode_standalone_and_duplicate_block_install_and_update() {
        let home = tempfile::tempdir().unwrap();
        let runner = runner(home.path(), home.path().join("must-not-run"));
        std::fs::create_dir(&runner.root).unwrap();
        let standalone =
            "[mcp_servers.personal]\ncommand = 'npx'\nargs = ['-y', 'context-mode@latest']\n";
        for (suffix, expected) in [
            ("", State::Standalone),
            (
                "\n[plugins.'context-mode@context-mode']\nenabled = true\n",
                State::Conflict,
            ),
        ] {
            let fixture = format!("{standalone}{suffix}");
            let config = runner.root.join("config.toml");
            std::fs::write(&config, &fixture).unwrap();
            assert_eq!(runner.observe().await.unwrap().status.state, expected);
            for action in [Action::Install, Action::Update, Action::Migrate] {
                let error = runner.apply(action).await.err().unwrap();
                assert!(error.contains("registration"));
                assert_eq!(std::fs::read_to_string(&config).unwrap(), fixture);
            }
        }
    }

    // Protects the command boundary. A vendor process exiting zero without
    // installing anything must yield a conflict, not a success response.
    #[tokio::test]
    async fn context_mode_vendor_success_requires_native_state() {
        let home = tempfile::tempdir().unwrap();
        let binary = home.path().join("codex");
        std::fs::write(
            &binary,
            r#"#!/bin/sh
case "$1 $2" in
  'plugin list') printf '%s\n' '{"installed":[]}' ;;
  'mcp list') printf '%s\n' '[]' ;;
  'plugin marketplace') test "$3 $4" = 'add mksglu/context-mode' ;;
  'plugin add') test "$3" = 'context-mode@context-mode' ;;
  *) exit 1 ;;
esac
"#,
        )
        .unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
        let runner = runner(home.path(), binary);
        std::fs::create_dir(&runner.root).unwrap();
        assert_eq!(
            runner.observe().await.unwrap().status.state,
            State::NotInstalled
        );
        assert!(
            runner
                .apply(Action::Install)
                .await
                .err()
                .unwrap()
                .contains("native plugin registration")
        );
    }

    // The operator supplies the real executable. The subprocess owns the only
    // HOME and CODEX_HOME it can touch and inherits no saved Codex credentials.
    #[tokio::test]
    #[ignore = "uses the official marketplace and real Codex and Node"]
    async fn context_mode_isolated_native_lifecycle() {
        const CHILD: &str = "DECK2_CONTEXT_MODE_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let binary = std::env::var_os("DECK2_CONTEXT_MODE_TEST_CODEX")
                .expect("Set DECK2_CONTEXT_MODE_TEST_CODEX to an absolute Codex executable");
            let dir = tempfile::Builder::new()
                .prefix("deck-context-mode-test-")
                .tempdir()
                .unwrap();
            std::fs::write(dir.path().join(".fixture"), "disposable").unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .args([
                    "--exact",
                    "external_tools::context_mode::tests::context_mode_isolated_native_lifecycle",
                    "--ignored",
                    "--nocapture",
                ])
                .env(CHILD, dir.path())
                .env("DECK2_CONTEXT_MODE_TEST_CODEX", binary)
                .env("HOME", dir.path())
                .env("CODEX_HOME", dir.path().join("custom-codex"))
                .env("XDG_CONFIG_HOME", dir.path().join("config"))
                .env("XDG_DATA_HOME", dir.path().join("data"))
                .env("XDG_CACHE_HOME", dir.path().join("cache"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .current_dir(dir.path())
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            println!("{}", String::from_utf8_lossy(&output.stdout));
            return;
        }
        let home = PathBuf::from(std::env::var_os(CHILD).unwrap());
        let binary = PathBuf::from(std::env::var_os("DECK2_CONTEXT_MODE_TEST_CODEX").unwrap());
        assert!(home.is_absolute() && binary.is_absolute());
        assert!(home.starts_with(std::env::temp_dir()));
        assert!(
            home.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("deck-context-mode-test-")
        );
        assert_eq!(
            std::fs::read_to_string(home.join(".fixture")).unwrap(),
            "disposable"
        );
        assert_eq!(std::env::var_os("HOME").as_deref(), Some(home.as_os_str()));
        assert_eq!(
            std::env::var_os("CODEX_HOME").as_deref(),
            Some(home.join("custom-codex").as_os_str())
        );
        let runner = runner(&home, binary.clone());
        let project = home.to_str().unwrap();
        let store = crate::Store::open_memory(project).unwrap();
        let app = crate::server::App::new(
            store,
            "127.0.0.1:1234".into(),
            binary.clone(),
            None,
            "admin".into(),
            "recover".into(),
        );
        async fn body(response: Response) -> Value {
            let status = response.status();
            let data = axum::body::to_bytes(response.into_body(), 1024 * 1024)
                .await
                .unwrap();
            let value: Value = serde_json::from_slice(&data).unwrap();
            assert_eq!(status, StatusCode::OK, "{value}");
            value
        }
        let read = body(inspect(ProjectState(app.clone())).await).await;
        assert_eq!(read["state"], "not_installed");
        let send = |action| {
            change(
                ProjectState(app.clone()),
                Path("codex".into()),
                Json(Request {
                    api: deck2_shared::API,
                    action,
                }),
            )
        };
        let installed = body(send(lifecycle::Operation::Install).await).await;
        assert!(matches!(
            installed["state"].as_str(),
            Some("installed" | "incomplete")
        ));
        assert_eq!(installed["outcome"], "installed");
        assert!(configured().await);
        println!("verified native plugin {}", installed["version"]);
        let updated = body(send(lifecycle::Operation::Update).await).await;
        assert!(matches!(
            updated["state"].as_str(),
            Some("installed" | "incomplete")
        ));
        assert!(matches!(
            updated["outcome"].as_str(),
            Some("current" | "updated")
        ));

        // Exercise the production member launch flags and the native trust
        // inventory. This requires neither an account nor a model request.
        let assignment = deck2_shared::MemberAssignment {
            runner_id: "codex".into(),
            model_id: "fixture".into(),
            thinking: None,
        };
        for (member, enabled) in [("apply-deep", true), ("quality", false)] {
            let role = crate::session_roles::Role::at(&runner.root, member).unwrap();
            let mut native = Native::start_member(&binary, member, &assignment, json!({}), role)
                .await
                .unwrap();
            native.initialize().await.unwrap();
            let hooks = native
                .request("hooks/list", json!({"cwds":[project]}))
                .await
                .unwrap();
            let ready = hooks["data"][0]["hooks"]
                .as_array()
                .is_some_and(|hooks| hooks_ready(hooks));
            native.terminate().await.unwrap();
            assert!(
                !ready,
                "{member} cannot inherit automatic hook trust ({enabled})"
            );
        }
        println!("verified native hook load for Apply Deep and isolation for Quality");
    }
}
