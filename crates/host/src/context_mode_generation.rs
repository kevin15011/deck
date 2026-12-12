use super::{Path, PathBuf};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    os::unix::fs::MetadataExt,
    sync::{Arc, Mutex, OnceLock},
};

type Directories = HashMap<PathBuf, (String, Arc<Vec<PathBuf>>)>;

fn directory_entries(cache: &Path) -> Arc<Vec<PathBuf>> {
    static DIRECTORIES: OnceLock<Mutex<Directories>> = OnceLock::new();
    let mut identity = Identities(Sha256::new());
    identity.path(cache);
    let key = format!("{:x}", identity.0.finalize());
    let directories = DIRECTORIES.get_or_init(Mutex::default);
    {
        let directories = directories.lock().unwrap();
        if let Some((previous, paths)) = directories.get(cache)
            && previous == &key
        {
            return Arc::clone(paths);
        }
    }
    let mut paths: Vec<_> = fs::read_dir(cache)
        .into_iter()
        .flatten()
        .take(64)
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .collect();
    paths.sort_unstable();
    let paths = Arc::new(paths);
    let mut directories = directories.lock().unwrap();
    if directories.len() >= 32 {
        directories.clear();
    }
    directories.insert(cache.into(), (key, Arc::clone(&paths)));
    paths
}

struct Identities(Sha256);

impl Identities {
    fn bytes(&mut self, value: &[u8]) {
        self.0.update((value.len() as u64).to_le_bytes());
        self.0.update(value);
    }

    fn path(&mut self, path: &Path) {
        self.bytes(path.as_os_str().as_encoded_bytes());
        let Ok(entry) = fs::symlink_metadata(path) else {
            self.bytes(b"unavailable");
            return;
        };
        if entry.is_symlink() {
            if let Ok(target) = path.read_link() {
                self.bytes(target.as_os_str().as_encoded_bytes());
            }
            if let Ok(target) = fs::metadata(path) {
                self.metadata(&target);
            }
        }
        self.metadata(&entry);
    }

    fn metadata(&mut self, m: &fs::Metadata) {
        for value in [
            m.dev(),
            m.ino(),
            m.mode().into(),
            m.len(),
            m.mtime() as u64,
            m.mtime_nsec() as u64,
            m.ctime() as u64,
            m.ctime_nsec() as u64,
        ] {
            self.0.update(value.to_le_bytes());
        }
    }

    fn paths(&mut self, root: &Path, entries: &[&str]) {
        for name in entries {
            self.path(&root.join(name));
        }
    }

    fn packages(&mut self, cache: &Path, entries: &[&str]) {
        self.path(cache);
        for path in directory_entries(cache).iter() {
            self.paths(path, entries);
        }
    }
}

// Optional tool updates affect new process selection, not active authority.
// The native config has its own normalized key, including future defaults.
pub(crate) fn codex_runtime(root: &Path) -> String {
    super::fingerprint("codex", root)
}

fn codex_packages(id: &mut Identities, root: &Path) {
    id.bytes(root.as_os_str().as_encoded_bytes());
    id.paths(
        root,
        &[
            "hooks.json",
            ".deck-context-mode-migration.json",
            ".deck-context-mode-recovery.json",
            ".tmp/marketplaces/context-mode/.agents/plugins/marketplace.json",
            "plugins/installed_plugins.json",
            ".tmp/marketplaces/context-mode/.codex-plugin/marketplace.json",
        ],
    );
    id.packages(
        &root.join("plugins/cache/context-mode/context-mode"),
        &[
            ".codex-plugin/plugin.json",
            ".codex-plugin/mcp.json",
            ".codex-plugin/hooks.json",
            "package.json",
            "server.mjs",
            "hook.mjs",
            "cli.mjs",
        ],
    );
}

pub(super) fn artifacts(runner: &str, root: &Path) -> String {
    let mut id = Identities(Sha256::new());
    id.bytes(runner.as_bytes());
    id.bytes(root.as_os_str().as_encoded_bytes());
    let home = super::super::home().ok();
    match runner {
        "codex" => {
            id.path(&root.join("config.toml"));
            codex_packages(&mut id, root);
        }
        "claude" => {
            id.paths(
                root,
                &[
                    "settings.json",
                    "settings.local.json",
                    ".mcp.json",
                    "plugins",
                    "plugins/installed_plugins.json",
                    "plugins/known_marketplaces.json",
                    "plugins/marketplaces/context-mode/.claude-plugin/marketplace.json",
                ],
            );
            id.packages(
                &root.join("plugins/cache/context-mode/context-mode"),
                &[
                    ".claude-plugin/plugin.json",
                    ".mcp.json",
                    "hooks/hooks.json",
                    "hooks/claude-code.json",
                    "package.json",
                    "server.mjs",
                    "hook.mjs",
                    "cli.mjs",
                ],
            );
        }
        "opencode" => {
            id.paths(
                root,
                &[
                    "opencode.json",
                    "opencode.jsonc",
                    "package.json",
                    "bun.lock",
                    "bun.lockb",
                ],
            );
            for folder in ["plugins", "plugin"] {
                id.packages(&root.join(folder), &[""]);
            }
            let store = root.join(crate::connected_opencode::source::context_mode::package::STORE);
            id.path(&store.join("current.json"));
            id.packages(
                &store,
                &[
                    "node_modules/context-mode/package.json",
                    "node_modules/context-mode/opencode/plugin.js",
                    "node_modules/context-mode/server.mjs",
                ],
            );
            if let Some(file) = std::env::var_os("OPENCODE_CONFIG") {
                id.path(&PathBuf::from(file));
            }
            if let Some(content) = std::env::var_os("OPENCODE_CONFIG_CONTENT") {
                id.bytes(content.as_encoded_bytes());
            }
            if let Some(home) = &home {
                let config = xdg("XDG_CONFIG_HOME", home, ".config").join("opencode");
                if &config != root {
                    id.paths(&config, &["opencode.json", "opencode.jsonc"]);
                    for folder in ["plugins", "plugin"] {
                        id.packages(&config.join(folder), &[""]);
                    }
                }
                let cache = xdg("XDG_CACHE_HOME", home, ".cache").join("opencode");
                id.path(&config.join("config.json"));
                id.paths(
                    &home.join(".opencode"),
                    &["opencode.json", "opencode.jsonc"],
                );
                let entries = [
                    "package.json",
                    "server.mjs",
                    "hook.mjs",
                    "opencode/plugin.js",
                ];
                let packages = cache.join("packages");
                id.path(&packages);
                for package in directory_entries(&packages).iter().filter(|path| {
                    path.file_name()
                        .is_some_and(|name| name.as_encoded_bytes().starts_with(b"context-mode@"))
                }) {
                    id.paths(&package.join("node_modules/context-mode"), &entries);
                }
                id.paths(&cache.join("node_modules/context-mode"), &entries);
                id.paths(&root.join("node_modules/context-mode"), &entries);
            }
        }
        "agy" => {
            id.paths(
                root,
                &["settings.json", "config/mcp_config.json", "mcp_config.json"],
            );
            if let Some(home) = &home {
                id.paths(
                    home,
                    &[
                        ".gemini/config/mcp_config.json",
                        ".gemini/antigravity-cli/settings.json",
                    ],
                );
                id.packages(&home.join(".gemini/config/plugins"), &["mcp_config.json"]);
                let packages = crate::agy::context_mode::root(home);
                id.path(&packages.join("selection.json"));
                id.packages(&packages, &["package.json", "server.mjs", "run.mjs"]);
            }
        }
        _ => {}
    }
    format!("{:x}", id.0.finalize())
}

fn xdg(variable: &str, home: &Path, default: &str) -> PathBuf {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(default))
}

pub(super) fn runtime(runner: &str, root: &Path, state: Option<&Path>) -> String {
    let mut id = Identities(Sha256::new());
    if runner == "codex" {
        codex_packages(&mut id, root);
    } else {
        id.bytes(artifacts(runner, root).as_bytes());
    }
    // Intent changes reusable process inputs. Owning the same installation
    // after a repair changes evidence, but does not itself change policy.
    let desired = state
        .map(|state| super::preferences::read(state, runner))
        .transpose()
        .map(|policy| policy.map(|policy| policy.desired).unwrap_or_default());
    id.bytes(match desired {
        Ok(super::Desired::Native) => b"native",
        Ok(super::Desired::Enabled) => b"enabled",
        Ok(super::Desired::Disabled) => b"disabled",
        Err(_) => b"unavailable",
    });
    if let Ok(node) = crate::runner_management::path_tool("node") {
        id.path(&node);
    }
    format!("{:x}", id.0.finalize())
}

// Claude rewrites pluginUsage and unrelated project metadata during normal
// turns. Only the effective MCP declarations contribute to this identity.
fn claude_inputs(id: &mut Identities, root: &Path, project: &Path) {
    let mut paths = std::collections::BTreeSet::from([root.join(".claude.json")]);
    if let Ok(home) = super::super::home() {
        paths.insert(home.join(".claude.json"));
    }
    for path in paths {
        id.bytes(path.as_os_str().as_encoded_bytes());
        if path
            .symlink_metadata()
            .is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound)
        {
            id.bytes(b"missing");
            continue;
        }
        let parsed = crate::session_roles::read(&path, 1024 * 1024)
            .ok()
            .and_then(|body| serde_json::from_str::<serde_json::Value>(&body).ok());
        let Some(config) = parsed.filter(|c| c.is_object()) else {
            id.bytes(b"unreadable");
            continue;
        };
        id.bytes(config["mcpServers"].to_string().as_bytes());
        if let Some(key) = project.to_str() {
            id.bytes(config["projects"][key]["mcpServers"].to_string().as_bytes());
        }
    }
    id.paths(
        project,
        &[
            ".claude/settings.json",
            ".claude/settings.local.json",
            ".mcp.json",
        ],
    );
}

pub(crate) fn claude_runtime(root: &Path, project: &str) -> String {
    let mut id = Identities(Sha256::new());
    id.bytes(super::fingerprint("claude", root).as_bytes());
    claude_inputs(&mut id, root, Path::new(project));
    format!("{:x}", id.0.finalize())
}

pub(super) fn selection(
    runner: &str,
    root: &Path,
    state: &Path,
    binary: Option<&Path>,
    project: &Path,
    trusted: bool,
) -> String {
    let mut id = Identities(Sha256::new());
    id.bytes(artifacts(runner, root).as_bytes());
    id.path(&state.join(format!("{runner}.json")));
    id.bytes(project.as_os_str().as_encoded_bytes());
    id.bytes(&[u8::from(trusted)]);
    match runner {
        "opencode" => {
            use crate::connected_opencode::source::context_mode::project_dirs;
            for dir in project_dirs(project, trusted) {
                id.paths(&dir, &["opencode.json", "opencode.jsonc"]);
                let local = dir.join(".opencode");
                id.paths(&local, &["opencode.json", "opencode.jsonc"]);
                for folder in ["plugins", "plugin"] {
                    id.packages(&local.join(folder), &[""]);
                }
            }
        }
        "claude" => claude_inputs(&mut id, root, project),
        "agy" => {
            for name in [".agents", ".agent", "_agents", "_agent"] {
                let dir = project.join(name);
                id.path(&dir.join("mcp_config.json"));
                id.packages(&dir.join("plugins"), &["mcp_config.json"]);
            }
        }
        _ => {}
    }
    if runner == "opencode" {
        id.bytes(
            crate::connected_opencode::source::context_mode::package::generation(root).as_bytes(),
        );
    }
    if let Some(path) = binary {
        id.path(path);
    }
    if let Ok(node) = crate::runner_management::path_tool("node") {
        id.path(&node);
    }
    format!("{:x}", id.0.finalize())
}
