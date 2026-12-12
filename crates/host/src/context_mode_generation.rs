use super::{Path, PathBuf};
use sha2::{Digest, Sha256};
use std::{fs, os::unix::fs::MetadataExt};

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
        let Ok(dir) = fs::read_dir(cache) else { return };
        let mut paths = Vec::new();
        for entry in dir.take(65) {
            let Ok(entry) = entry else {
                self.bytes(b"incomplete directory");
                return;
            };
            if paths.len() == 64 {
                self.bytes(b"directory limit");
                return;
            }
            paths.push(entry.path());
        }
        paths.sort_unstable();
        for path in paths {
            self.paths(&path, entries);
        }
    }
}

// Optional tool updates affect new process selection, not active authority.
// The native config has its own normalized key, including future defaults.
pub(crate) fn codex_runtime(root: &Path) -> String {
    let mut id = Identities(Sha256::new());
    codex_packages(&mut id, root);
    format!("{:x}", id.0.finalize())
}

fn codex_packages(id: &mut Identities, root: &Path) {
    id.paths(
        root,
        &[
            "hooks.json",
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
                    "package.json",
                    "server.mjs",
                    "hook.mjs",
                    "cli.mjs",
                ],
            );
            if let Some(home) = &home {
                id.path(&home.join(".claude.json"));
            }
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
            if let Some(file) = std::env::var_os("OPENCODE_CONFIG") {
                id.path(&PathBuf::from(file));
            }
            if let Some(content) = std::env::var_os("OPENCODE_CONFIG_CONTENT") {
                id.bytes(content.as_encoded_bytes());
            }
            if let Some(home) = &home {
                let config = xdg("XDG_CONFIG_HOME", home, ".config").join("opencode");
                id.paths(&config, &["opencode.json", "opencode.jsonc"]);
                let cache = xdg("XDG_CACHE_HOME", home, ".cache").join("opencode");
                let entries = ["package.json", "server.mjs", "hook.mjs", "dist/index.js"];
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

pub(super) fn selected(runner: &str, root: &Path, binary: Option<&Path>) -> String {
    let mut id = Identities(Sha256::new());
    id.bytes(artifacts(runner, root).as_bytes());
    if let Some(path) = binary {
        id.path(path);
    }
    if let Ok(node) = crate::runner_management::path_tool("node") {
        id.path(&node);
    }
    format!("{:x}", id.0.finalize())
}
