use super::{
    Outcome, PLUGIN, SOURCE, State, Status,
    lifecycle::{self, Operation, Report},
};
use crate::{
    claude::context::{HOOKS, Inventory, Package, official_market, regular},
    external_tools::{home, run, runners::claude_home},
    managed_tools::Directory,
    server::App,
    tasks::digest,
};
use serde_json::{Value, json};
use std::{
    ffi::CString,
    io::ErrorKind,
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::process::Command;

struct Runner {
    home: PathBuf,
    root: PathBuf,
    binary: PathBuf,
}

const CONFLICT: &str = "Review overlapping or custom Context Mode registrations in Claude Code.";
const PARTIAL: &str =
    "Claude Code selects an incomplete Context Mode package. Repair the native installation.";
const UNOWNED: &str = "Claude Code Context Mode differs from the installation recorded by Deck.";

impl Runner {
    fn for_host() -> Result<Self, String> {
        let home = home()?;
        let root = claude_home(&home)?;
        Ok(Self {
            root: root.canonicalize().unwrap_or(root),
            home,
            binary: crate::claude::executable()?,
        })
    }

    async fn command(&self, args: &[&str]) -> Result<(), String> {
        let mut cmd = Command::new(&self.binary);
        cmd.args(args)
            .env("HOME", &self.home)
            .env("CLAUDE_CONFIG_DIR", &self.root)
            .env("NO_COLOR", "1")
            .env("DISABLE_AUTOUPDATER", "1")
            .current_dir(&self.home);
        run(cmd, Duration::from_secs(90))
            .await
            .map(|_| ())
            .map_err(|_| {
                format!(
                    "Claude Code could not complete `claude {}`.",
                    args.join(" ")
                )
            })
    }

    // The coordinator holds the cross-process installation lock. The marker
    // records only this exact user installation, without copying native settings.
    fn receipt(&self) -> (PathBuf, String) {
        let directory = self.home.join(".local/share/deck2-context-mode-v1");
        let scope = digest(self.root.as_os_str().as_encoded_bytes());
        (directory, format!("claude-{scope}.ownership"))
    }

    fn saved(&self) -> Result<Option<String>, String> {
        let (path, name) = self.receipt();
        match path.join(&name).symlink_metadata() {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(_) => Err("Cannot inspect Claude Code Context Mode ownership".into()),
            Ok(_) => {
                let bytes = Directory::existing_root(&path)?.bytes(&name, 128)?;
                String::from_utf8(bytes)
                    .map(Some)
                    .map_err(|_| "Invalid Claude Code Context Mode ownership".into())
            }
        }
    }

    fn remember(&self, identity: &str) -> Result<(), String> {
        let (path, name) = self.receipt();
        let directory = Directory::existing_root(&path)?;
        let staging = format!(".claude-{}", crate::server::secret());
        directory.write(&staging, identity.as_bytes())?;
        let staging = CString::new(staging).unwrap();
        let name = CString::new(name).unwrap();
        let fd = directory.0.as_raw_fd();
        if unsafe { libc::renameat(fd, staging.as_ptr(), fd, name.as_ptr()) } != 0 {
            unsafe { libc::unlinkat(fd, staging.as_ptr(), 0) };
            return Err("Cannot publish Claude Code Context Mode ownership".into());
        }
        directory
            .0
            .sync_all()
            .map_err(|_| "Cannot persist Claude Code Context Mode ownership".into())
    }

    async fn inspect(&self, project: Option<&Path>) -> Result<Inventory, String> {
        Inventory::inspect(&self.home, &self.root, project).await
    }

    async fn verify(&self, project: Option<&Path>) -> Result<Inventory, String> {
        let inventory = self.inspect(project).await?;
        if report(&inventory).status.state != State::Installed {
            return Err(
                "Claude Code did not select the requested Context Mode installation.".into(),
            );
        }
        Ok(inventory)
    }
}

fn identity(inventory: &Inventory) -> Option<String> {
    let package = inventory.selected.as_ref()?;
    let files = [
        ".claude-plugin/plugin.json",
        "server.mjs",
        "package.json",
        HOOKS,
        "hook.mjs",
    ];
    let mut artifacts = Vec::new();
    for file in files {
        let path = package.root.join(file);
        let identity = match path.symlink_metadata() {
            Ok(m) if regular(&path) && m.nlink() == 1 => json!([
                m.dev(),
                m.ino(),
                m.len(),
                m.mode(),
                m.ctime(),
                m.ctime_nsec()
            ]),
            Err(error) if error.kind() == ErrorKind::NotFound => Value::Null,
            _ => return None,
        };
        artifacts.push(identity);
    }
    Some(digest(
        json!([
            inventory.entries,
            inventory.marketplace,
            inventory.native_enabled,
            artifacts
        ])
        .to_string()
        .as_bytes(),
    ))
}

fn report(inventory: &Inventory) -> Report {
    let market = official_market(&inventory.marketplace);
    let registered = !inventory.entries.is_empty();
    let plugin = inventory.selected.as_ref();
    let collision = (!inventory.marketplace.is_null() && !market)
        || inventory.entries.len() > 1
        || inventory.plugins.iter().any(|id| id != PLUGIN)
        || (registered && (!inventory.servers.is_empty() || inventory.direct_hooks))
        || inventory.entries.first().is_some_and(|(id, row)| {
            id != PLUGIN || row["scope"] != "user" || !row["projectPath"].is_null()
        });
    let (state, detail) = if collision || (registered && !market) {
        (State::Conflict, CONFLICT)
    } else if !inventory.servers.is_empty() || inventory.direct_hooks {
        (State::Standalone, CONFLICT)
    } else if !registered && inventory.enabled == true {
        (State::Incomplete, PARTIAL)
    } else if !registered {
        (
            State::NotInstalled,
            "The official Claude Code plugin is available to install.",
        )
    } else if inventory.native_enabled != true || inventory.enabled != true {
        (
            State::Disabled,
            "Claude Code has disabled the Context Mode plugin.",
        )
    } else if plugin.is_none()
        || plugin.is_some_and(|package| !package.hooks && !inventory.hooks_disabled)
    {
        (State::Incomplete, PARTIAL)
    } else {
        (
            State::Installed,
            "Claude Code selects the official Context Mode user plugin.",
        )
    };
    let mut report = Report::new(Status {
        state,
        detail,
        version: inventory
            .entries
            .first()
            .and_then(|(_, row)| row["version"].as_str()?.parse().ok()),
    });
    report.source = if market {
        "official_marketplace"
    } else if registered || !inventory.marketplace.is_null() {
        "external"
    } else {
        "unknown"
    }
    .into();
    report.plugin = if registered { "user_scope" } else { "absent" }.into();
    report.mcp = if collision {
        "conflict"
    } else if !inventory.servers.is_empty() {
        "standalone"
    } else if plugin.is_some() {
        "declared"
    } else {
        "unverified"
    }
    .into();
    report.hooks = if inventory.hooks_disabled || state == State::Disabled {
        "disabled"
    } else if inventory.direct_hooks {
        "conflict"
    } else if plugin.is_some_and(|p| p.hooks) {
        "declared"
    } else {
        "unverified"
    }
    .into();
    report.effective = match state {
        State::Conflict | State::Standalone => "blocked",
        State::Disabled => "disabled",
        State::Incomplete => "degraded",
        _ => "unverified",
    }
    .into();
    match state {
        State::NotInstalled => report.actions.push(Operation::Install),
        State::Installed => report.actions.push(Operation::Update),
        _ => {}
    }
    report
}

async fn probe_selected(package: &Package, report: &mut Report) {
    let result = async {
        let node = crate::runner_management::path_tool("node")
            .map_err(|_| "Node is unavailable for the local MCP check.")?;
        lifecycle::probe(&node, &package.server, "claude-code").await
    }
    .await;
    match result {
        Ok(probe) => {
            report.mcp = "local_tools_verified".into();
            let scope = if let Some(version) = probe.version {
                format!(
                    "Standalone MCP reported {version} and {} tools.",
                    probe.tools.len()
                )
            } else {
                format!("Standalone MCP reported {} tools.", probe.tools.len())
            };
            report.diagnostic = Some(format!(
                "{scope} SDK and hook delivery await runtime evidence."
            ));
        }
        Err(error) => {
            report.mcp = "probe_failed".into();
            report.effective = "degraded".into();
            report.diagnostic = Some(error);
        }
    }
}

pub(super) async fn manage(
    app: &App,
    op: Option<Operation>,
    owned: bool,
) -> Result<Report, String> {
    let runner = Runner::for_host()?;
    let project = app
        .store
        .lock()
        .unwrap()
        .trusted_project(&app.project)?
        .then(|| Path::new(&app.project));
    let before = runner.inspect(project).await?;
    let mut observed = report(&before);
    let saved = runner.saved()?;
    let identity_before = identity(&before);
    let unchanged = owned && saved.is_some() && saved == identity_before;
    let recover =
        saved.as_deref() == Some("install-pending") && observed.status.state == State::NotInstalled;
    let fresh_install = !owned
        && op == Some(Operation::Install)
        && matches!(saved.as_deref(), None | Some("removed"));
    if recover {
        observed.actions.push(Operation::Repair);
    }
    if unchanged {
        observed.actions.push(Operation::Uninstall);
    } else if owned || saved.as_deref() == Some("install-pending") && !recover {
        observed.diagnostic = Some(UNOWNED.into());
    }
    let Some(op) = op else { return Ok(observed) };
    if op == Operation::Refresh {
        let generation = lifecycle::claude_runtime(&runner.root, &app.project);
        app.claude_reuse
            .retire_context_generation(&app.project, &generation)
            .await?;
        if observed.status.state == State::Installed
            && let Some(package) = &before.selected
        {
            probe_selected(package, &mut observed).await;
        }
        observed.outcome = Some(Outcome::Current);
        return Ok(observed);
    }
    let current = runner.inspect(project).await?;
    if current.entries != before.entries
        || current.marketplace != before.marketplace
        || current.enabled != before.enabled
        || identity(&current) != identity_before
        || report(&current).status.state != observed.status.state
    {
        return Err("Claude Code Context Mode changed before the requested operation.".into());
    }
    let outcome = match op {
        Operation::Install if observed.status.state == State::Installed => Outcome::Current,
        Operation::Install | Operation::Repair
            if observed.status.state == State::NotInstalled && (fresh_install || recover) =>
        {
            runner.remember("install-pending")?;
            if before.marketplace.is_null() {
                runner
                    .command(&["plugin", "marketplace", "add", SOURCE])
                    .await?;
            }
            let current = runner.inspect(project).await?;
            if !official_market(&current.marketplace)
                || report(&current).status.state != State::NotInstalled
            {
                return Err(
                    "Claude Code marketplace or plugin selection changed before installation."
                        .into(),
                );
            }
            runner
                .command(&["plugin", "install", PLUGIN, "--scope", "user"])
                .await?;
            let after = runner.verify(project).await?;
            runner.remember(
                &identity(&after).ok_or("Cannot establish Context Mode installation ownership")?,
            )?;
            Outcome::Installed
        }
        Operation::Update if observed.status.state == State::Installed && (!owned || unchanged) => {
            runner
                .command(&["plugin", "update", PLUGIN, "--scope", "user"])
                .await?;
            let after = runner.verify(project).await?;
            let version = after.selected.as_ref().map(|package| &package.version);
            let previous = before.selected.as_ref().map(|package| &package.version);
            if version < previous {
                return Err(
                    "Claude Code selected an older Context Mode version after update.".into(),
                );
            }
            if unchanged {
                runner.remember(
                    &identity(&after)
                        .ok_or("Cannot establish Context Mode installation ownership")?,
                )?;
            }
            if version == previous {
                Outcome::Current
            } else {
                Outcome::Updated
            }
        }
        Operation::Uninstall
            if unchanged && matches!(observed.status.state, State::Installed | State::Disabled) =>
        {
            runner
                .command(&["plugin", "uninstall", PLUGIN, "--scope", "user"])
                .await?;
            if !runner.inspect(project).await?.entries.is_empty() {
                return Err(
                    "Claude Code still reports a Context Mode plugin after uninstall.".into(),
                );
            }
            runner.remember("removed")?;
            Outcome::Current
        }
        _ => {
            return Err(if owned && !unchanged {
                UNOWNED
            } else {
                observed.status.detail
            }
            .into());
        }
    };
    let mut after = report(&runner.inspect(project).await?);
    after.outcome = Some(outcome);
    Ok(after)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use serde_json::json;
    use std::{fs, os::unix::fs::PermissionsExt};
    use tower::ServiceExt;

    fn fake(path: &Path, script: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, script).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    async fn request(
        router: &Router,
        cookie: &str,
        path: &str,
        action: Option<&str>,
        expected: StatusCode,
    ) -> Value {
        let req = Request::builder()
            .method(if action.is_some() { "POST" } else { "GET" })
            .uri(path)
            .header("host", "127.0.0.1:12345")
            .header("origin", "http://127.0.0.1:12345")
            .header("cookie", cookie)
            .header("content-type", "application/json")
            .body(Body::from(
                action
                    .map(|action| json!({"api":deck2_shared::API,"action":action}).to_string())
                    .unwrap_or_default(),
            ))
            .unwrap();
        let response = router.clone().oneshot(req).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), 32 * 1024).await.unwrap();
        assert_eq!(status, expected, "{}", String::from_utf8_lossy(&body));
        serde_json::from_slice(&body).unwrap()
    }

    // Protects the public settings routes and effective Claude home resolution.
    // Only vendor commands may create integration files. State comes from their inventories.
    #[tokio::test]
    async fn claude_tools_use_official_commands_through_settings() {
        const CHILD: &str = "DECK2_CLAUDE_TOOLS_TEST_HOME";
        let Some(home) = std::env::var_os(CHILD).map(PathBuf::from) else {
            let dir = tempfile::Builder::new()
                .prefix("deck-claude-tools-")
                .tempdir()
                .unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .env_clear()
                .env("HOME", dir.path())
                .env("TMPDIR", std::env::temp_dir())
                .env("CLAUDE_CONFIG_DIR", dir.path().join("custom-claude"))
                .env("CODEX_HOME", dir.path().join("custom-codex"))
                .env("PATH", dir.path().join(".local/bin"))
                .env(CHILD, dir.path())
                .args(["--exact", "external_tools::context_mode::claude::tests::claude_tools_use_official_commands_through_settings", "--nocapture"])
                .output().unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        };
        let root = home.join("custom-claude");
        assert!(home.is_absolute() && home.starts_with(std::env::temp_dir()));
        assert_eq!(std::env::var_os("HOME").as_deref(), Some(home.as_os_str()));
        assert_eq!(
            std::env::var_os("CLAUDE_CONFIG_DIR").as_deref(),
            Some(root.as_os_str())
        );
        fs::create_dir(&root).unwrap();
        let bin = home.join(".local/bin");
        fake(
            &bin.join("claude"),
            r#"#!/usr/bin/python3
import json, os, sys
from pathlib import Path
home = Path(os.environ['HOME'])
root = Path(os.environ['CLAUDE_CONFIG_DIR'])
assert root == home / 'custom-claude' and Path.cwd() == home
args = sys.argv[1:]
plugins = root / 'plugins'
plugins.mkdir(exist_ok=True)
market = plugins / 'known_marketplaces.json'
registry = plugins / 'installed_plugins.json'
plugin_id = 'context-mode@context-mode'
with (home / 'claude-calls').open('a') as log:
    log.write(' '.join(args) + '\n')
if args == ['plugin', 'marketplace', 'add', 'mksglu/context-mode']:
    market.write_text(json.dumps({'context-mode': {'source': {'source':'github','repo':'mksglu/context-mode'}}}))
elif len(args) == 5 and args[0] == 'plugin' and args[2:] == [plugin_id, '--scope', 'user']:
    assert market.exists()
    if (home / 'claude-no-effect').exists(): sys.exit()
    if args[1] == 'uninstall':
        registry.write_text(json.dumps({'version': 2, 'plugins': {}}))
        (root / 'settings.json').write_text('{}')
        sys.exit()
    assert args[1] in ('install', 'update')
    version = '2.2.2' if args[1] == 'install' else '2.2.3'
    selected = plugins / 'cache' / 'context-mode' / 'context-mode' / version
    (selected / '.claude-plugin').mkdir(parents=True, exist_ok=True)
    (selected / 'hooks').mkdir(exist_ok=True)
    registry.write_text(json.dumps({'version':2, 'plugins':{plugin_id:[
        {'scope':'user', 'installPath':str(selected), 'version':version}]}}))
    (root / 'settings.json').write_text(json.dumps({'enabledPlugins':{plugin_id:True}}))
    (selected / '.claude-plugin' / 'plugin.json').write_text(json.dumps({
        'name':'context-mode', 'version':version, 'hooks':'./hooks/claude-code.json',
        'mcpServers':{'context-mode':{'command':'node',
            'args':['${CLAUDE_PLUGIN_ROOT}/server.mjs', '--agent', 'claude-code']}}}))
    hook = {'hooks':[{'type':'command','command':'node "${CLAUDE_PLUGIN_ROOT}/hook.mjs" --agent claude-code'}]}
    (selected / 'hooks' / 'claude-code.json').write_text(json.dumps({'hooks':{
        'SessionStart':[hook], 'PreToolUse':[hook], 'PostToolUse':[hook]}}))
    (selected / 'server.mjs').write_text('// fixture')
    (selected / 'hook.mjs').write_text('// fixture')
else:
    raise AssertionError(args)
"#,
        );
        fake(
            &bin.join("node"),
            r#"#!/usr/bin/python3
import json, sys
from pathlib import Path
assert sys.argv[2:] == ['--agent', 'claude-code']
assert Path(sys.argv[1]).read_text() == '// fixture'
for line in sys.stdin:
    request = json.loads(line)
    if request['method'] == 'initialize':
        result = {'protocolVersion': '2025-11-25', 'capabilities': {'tools': {}},
                  'serverInfo': {'name': 'context-mode', 'version': '2.2.3'}}
    elif request['method'] == 'tools/list':
        result = {'tools': [{'name': name, 'inputSchema': {'type': 'object'}}
                           for name in ['ctx_execute', 'ctx_search', 'ctx_index']]}
    else:
        assert request['method'] == 'notifications/initialized'
        continue
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
"#,
        );
        fake(
            &bin.join("rtk"),
            r#"#!/usr/bin/python3
import os, sys
from pathlib import Path
home = Path(os.environ['HOME'])
root = Path(os.environ['CLAUDE_CONFIG_DIR'])
assert root == home / 'custom-claude' and Path.cwd() == home
with (home / 'rtk-calls').open('a') as log:
    log.write(' '.join(sys.argv[1:]) + '\n')
rtk = root / 'RTK.md'
settings = root / 'settings.json'
claude = root / 'CLAUDE.md'
if sys.argv[1:] == ['init', '--show']:
    if rtk.exists():
        print('[ok] Hook: rtk hook claude (native binary command)')
        print('[ok] RTK.md: fixture')
        print('[ok] Global (~/.claude/CLAUDE.md): @RTK.md reference')
        print('[ok] settings.json: RTK hooks configured (PreToolUse)')
    else:
        print('[--] Hook: not found')
        print('[--] RTK.md: not found')
        print('[--] Global (~/.claude/CLAUDE.md): not found')
        print('[warn] settings.json: PreToolUse hook missing')
elif sys.argv[1:] == ['init', '-g', '--auto-patch']:
    rtk.write_text('refreshed' if rtk.exists() else 'installed')
    settings.write_text('{}')
    claude.write_text('@RTK.md\n')
elif sys.argv[1:] == ['init', '-g', '--uninstall']:
    rtk.unlink()
    claude.unlink()
else:
    raise AssertionError(sys.argv[1:])
"#,
        );
        let store = crate::Store::open_memory(home.to_str().unwrap()).unwrap();
        let app = crate::server::App::new(
            store,
            "127.0.0.1:12345".into(),
            "/unused".into(),
            None,
            "admin".into(),
            "recover".into(),
        );
        let auth = crate::server::router(app.clone())
            .oneshot(
                Request::post("/auth")
                    .header("host", "127.0.0.1:12345")
                    .header("origin", "http://127.0.0.1:12345")
                    .body(Body::from(app.issue_launch()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let cookie = auth.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        let router = crate::server::router(app);
        let cm = "/api/tools/context-mode/runners/claude";
        let rtk = "/api/tools/rtk/runners/claude";
        let ok = StatusCode::OK;
        assert_eq!(
            request(&router, cookie, cm, None, ok).await["state"],
            "not_installed"
        );
        assert!(!home.join("claude-calls").exists());
        fs::write(home.join("claude-no-effect"), "").unwrap();
        request(&router, cookie, cm, Some("install"), StatusCode::CONFLICT).await;
        fs::remove_file(home.join("claude-no-effect")).unwrap();
        assert_eq!(
            request(&router, cookie, cm, Some("install"), ok).await["version"],
            "2.2.2"
        );
        let updated = request(&router, cookie, cm, Some("update"), ok).await;
        assert_eq!(updated["version"], "2.2.3");
        assert_eq!(updated["outcome"], "updated");

        let refreshed = request(&router, cookie, cm, Some("refresh"), ok).await;
        assert_eq!(refreshed["mcp"], "local_tools_verified");
        assert!(refreshed["loaded_version"].is_null());

        let settings = root.join("settings.json");
        let original_settings = fs::read_to_string(&settings).unwrap();
        assert_eq!(
            request(&router, cookie, cm, Some("disable"), ok).await["state"],
            "disabled"
        );
        assert_eq!(fs::read_to_string(&settings).unwrap(), original_settings);
        assert_eq!(
            request(&router, cookie, cm, Some("enable"), ok).await["state"],
            "installed"
        );
        fs::write(&settings, original_settings.replace("true", "false")).unwrap();
        assert_eq!(
            request(&router, cookie, cm, None, ok).await["state"],
            "disabled"
        );
        request(&router, cookie, cm, Some("uninstall"), StatusCode::CONFLICT).await;
        fs::write(&settings, &original_settings).unwrap();
        let registry = root.join("plugins/installed_plugins.json");
        let original_registry = fs::read_to_string(&registry).unwrap();
        fs::write(
            &registry,
            original_registry.replace("context-mode@context-mode", "context-mode@foreign"),
        )
        .unwrap();
        assert_eq!(
            request(&router, cookie, cm, None, ok).await["state"],
            "conflict"
        );
        request(&router, cookie, cm, Some("install"), StatusCode::CONFLICT).await;
        fs::write(&registry, &original_registry).unwrap();

        // Hold the shared mutation gate and demonstrate that a second writer
        // cannot enter the native installer while passive inspection still works.
        {
            let lock = super::super::INSTALL.try_lock().unwrap();
            request(&router, cookie, cm, Some("update"), StatusCode::CONFLICT).await;
            assert_eq!(
                request(&router, cookie, cm, None, ok).await["version"],
                "2.2.3"
            );
            drop(lock);
        }
        assert_eq!(
            request(&router, cookie, cm, Some("uninstall"), ok).await["state"],
            "not_installed"
        );
        assert!(root.join("plugins/known_marketplaces.json").is_file());
        assert_eq!(
            fs::read_to_string(home.join("claude-calls"))
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            [
                "plugin marketplace add mksglu/context-mode",
                "plugin install context-mode@context-mode --scope user",
                "plugin install context-mode@context-mode --scope user",
                "plugin update context-mode@context-mode --scope user",
                "plugin uninstall context-mode@context-mode --scope user",
            ]
        );

        for action in ["install", "update", "remove"] {
            let result = request(&router, cookie, rtk, Some(action), ok).await;
            assert_eq!(
                result["runner"],
                json!({"id":"claude","state":if action == "remove" {"not_installed"} else {"installed"}})
            );
            assert!(
                result["changes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|change| change["path"] == root.join("RTK.md").to_str().unwrap())
            );
        }
        assert_eq!(
            fs::read_to_string(home.join("rtk-calls")).unwrap(),
            concat!(
                "init -g --auto-patch\ninit --show\n",
                "init -g --auto-patch\ninit --show\n",
                "init -g --uninstall\ninit --show\n",
            )
        );
    }
}
