use super::{config_override, global_config, jsonc, root};
use serde_json::Value;
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

#[path = "context_mode_package.rs"]
pub(crate) mod package;

#[cfg(test)]
const TOOLS: [&str; 3] = ["ctx_execute", "ctx_search", "ctx_index"];

#[cfg(test)]
pub(crate) fn context_tools_verified(ids: &Value) -> bool {
    ids.as_array().is_some_and(|ids| {
        TOOLS
            .iter()
            .all(|name| ids.iter().filter(|id| id.as_str() == Some(*name)).count() == 1)
    })
}

pub(crate) fn plugin_spec(value: &Value) -> Option<&str> {
    value
        .as_str()
        .or_else(|| value.get(0).and_then(Value::as_str))
}

fn context_name(part: &str) -> bool {
    part == "context-mode"
        || part == "context_mode"
        || part
            .strip_prefix("context-mode.")
            .is_some_and(|ext| matches!(ext, "js" | "mjs" | "ts" | "cjs" | "cmd"))
}

pub(crate) fn context_plugin(spec: &str) -> bool {
    let path = reqwest::Url::parse(spec)
        .ok()
        .and_then(|url| url.to_file_path().ok());
    let spec = path.as_deref().and_then(Path::to_str).unwrap_or(spec);
    spec.split(['/', '\\', '@', ':', '#']).any(context_name)
}

pub(crate) fn context_mcp(name: &str, spec: &Value) -> bool {
    crate::external_tools::context_mode::context_server(name, spec)
        || spec["command"]
            .as_array()
            .is_some_and(|args| args.iter().filter_map(Value::as_str).any(context_plugin))
}

#[derive(Default)]
pub(crate) struct ContextModeDeclarations {
    pub plugins: Vec<String>,
    pub servers: Vec<String>,
    pub disabled: bool,
}

impl ContextModeDeclarations {
    pub(crate) fn observe(&mut self, config: &Value) {
        for plugin in config["plugin"].as_array().into_iter().flatten() {
            if let Some(spec) = plugin_spec(plugin).filter(|spec| context_plugin(spec)) {
                self.disabled |= plugin
                    .get(1)
                    .is_some_and(|options| options["enabled"] == false);
                self.plugins.push(spec.into());
            }
        }
        if let Some(servers) = config["mcp"].as_object() {
            for (name, spec) in servers
                .iter()
                .filter(|(name, spec)| context_mcp(name, spec))
            {
                if spec["enabled"] == false {
                    self.disabled = true;
                } else {
                    self.servers.push(name.clone());
                }
            }
        }
    }

    pub(crate) fn conflict(&self) -> bool {
        self.plugins.len() + self.servers.len() > 1
    }

    fn present(&self) -> bool {
        self.disabled || !self.plugins.is_empty() || !self.servers.is_empty()
    }
}

pub(crate) fn remove_context_mode(config: &mut Value) -> bool {
    let mut changed = false;
    if let Some(plugins) = config.get_mut("plugin").and_then(Value::as_array_mut) {
        let before = plugins.len();
        plugins.retain(|value| !plugin_spec(value).is_some_and(context_plugin));
        changed |= before != plugins.len();
    }
    if let Some(servers) = config.get_mut("mcp").and_then(Value::as_object_mut) {
        let before = servers.len();
        servers.retain(|name, spec| !context_mcp(name, spec));
        changed |= before != servers.len();
    }
    changed
}

#[derive(Default)]
pub(crate) struct Sources {
    pub declarations: ContextModeDeclarations,
    pub managed: ContextModeDeclarations,
}

pub(crate) fn project_dirs(project: &Path, trusted: bool) -> Vec<PathBuf> {
    if !trusted
        || std::env::var("OPENCODE_DISABLE_PROJECT_CONFIG")
            .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        return Vec::new();
    }
    let mut dirs = Vec::new();
    for dir in project.ancestors() {
        dirs.push(dir.to_path_buf());
        if dir.join(".git").exists() {
            break;
        }
    }
    dirs
}

fn read_config(path: &Path) -> Result<Option<Value>, String> {
    if crate::external_tools::deck1_path(path) {
        return Ok(None);
    }
    match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err("Cannot inspect an OpenCode configuration file".into()),
        Ok(_) => {
            let config = jsonc(&crate::session_roles::read(path, 1024 * 1024)?)?;
            if !config.is_object() {
                return Err("OpenCode configuration must be an object".into());
            }
            Ok(Some(config))
        }
    }
}

pub(super) fn managed_dir(project: &Path) -> PathBuf {
    let system = if cfg!(target_os = "macos") {
        "/Library/Application Support/opencode"
    } else {
        "/etc/opencode"
    };
    let dir = std::env::var_os("OPENCODE_TEST_MANAGED_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(system));
    project.join(dir)
}

pub(crate) fn sources(project: &Path, trusted: bool) -> Result<Sources, String> {
    use std::collections::BTreeSet;
    let home = crate::external_tools::home()?;
    let global = global_config()?;
    let mut dirs = BTreeSet::from([global.clone(), root()?, home.join(".opencode")]);
    let mut paths = BTreeSet::from([global.join("config.json")]);
    if let Some(file) = config_override("OPENCODE_CONFIG") {
        paths.insert(project.join(file));
    }
    for dir in project_dirs(project, trusted) {
        paths.extend(["opencode.json", "opencode.jsonc"].map(|name| dir.join(name)));
        dirs.insert(dir.join(".opencode"));
    }
    let mut sources = Sources::default();
    for dir in &dirs {
        paths.extend(["opencode.json", "opencode.jsonc"].map(|name| project.join(dir).join(name)));
        for name in ["plugin", "plugins"] {
            let folder = project.join(dir).join(name);
            let entries = match std::fs::read_dir(&folder) {
                Ok(entries) => entries,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(_) => return Err("Cannot inspect OpenCode file plugins".into()),
            };
            for (index, entry) in entries.enumerate() {
                if index >= 4096 {
                    return Err("OpenCode file plugin inspection limit".into());
                }
                let path = entry
                    .map_err(|_| "Cannot inspect an OpenCode file plugin")?
                    .path();
                if !matches!(
                    path.extension().and_then(|ext| ext.to_str()),
                    Some("ts" | "js")
                ) {
                    continue;
                }
                if path.to_str().is_some_and(context_plugin)
                    || path
                        .canonicalize()
                        .ok()
                        .as_deref()
                        .and_then(Path::to_str)
                        .is_some_and(context_plugin)
                {
                    let url = reqwest::Url::from_file_path(&path)
                        .map_err(|_| "Invalid OpenCode plugin path")?;
                    sources.declarations.plugins.push(url.to_string());
                }
            }
        }
    }
    for path in paths {
        if let Some(config) = read_config(&path)? {
            sources.declarations.observe(&config);
        }
    }
    match std::env::var("OPENCODE_CONFIG_CONTENT") {
        Ok(raw) if raw.len() <= 1024 * 1024 => sources.declarations.observe(&jsonc(&raw)?),
        Ok(_) => {
            return Err("OpenCode environment configuration exceeds its inspection limit".into());
        }
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err("Invalid OpenCode environment configuration".into());
        }
        Err(std::env::VarError::NotPresent) => {}
    }
    let managed = managed_dir(project);
    for name in ["opencode.json", "opencode.jsonc"] {
        if let Some(config) = read_config(&managed.join(name))? {
            sources.managed.observe(&config);
        }
    }
    sources.declarations.disabled |= sources.managed.disabled;
    sources
        .declarations
        .plugins
        .extend(sources.managed.plugins.iter().cloned());
    sources
        .declarations
        .servers
        .extend(sources.managed.servers.iter().cloned());
    Ok(sources)
}

pub(crate) fn selected_package(spec: &str) -> Option<PathBuf> {
    let file = reqwest::Url::parse(spec)
        .ok()
        .and_then(|url| url.to_file_path().ok())
        .or_else(|| Path::new(spec).is_absolute().then(|| PathBuf::from(spec)));
    if let Some(file) = file {
        return file
            .ancestors()
            .take(3)
            .find(|path| path.join("package.json").is_file())
            .map(Path::to_path_buf);
    }
    cached_package(spec)
}

pub(crate) fn cached_package(spec: &str) -> Option<PathBuf> {
    let key = if spec == "context-mode" {
        "context-mode@latest"
    } else {
        spec
    };
    if !key.starts_with("context-mode@") || key.contains(['/', '\\']) {
        return None;
    }
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            crate::external_tools::home()
                .ok()
                .map(|home| home.join(".cache"))
        })?;
    Some(
        cache
            .join("opencode/packages")
            .join(key)
            .join("node_modules/context-mode"),
    )
}

#[derive(Default)]
pub(crate) struct Launch {
    pub omit: bool,
    pub managed_plugin: Option<String>,
}

pub(crate) fn launch(project: &Path, trusted: bool, eligible: bool) -> Result<Launch, String> {
    let sources = sources(project, trusted)?;
    let declared = &sources.declarations;
    let selected = package::current(&root()?);
    let conflict = declared.conflict()
        || (!declared.plugins.is_empty() || !declared.servers.is_empty())
            && !matches!(&selected, Ok(None));
    let opted_out = !eligible
        || !trusted
        || !crate::external_tools::context_mode::lifecycle::enabled("opencode");
    let missing_cache = declared.plugins.iter().any(|spec| {
        let local =
            spec.starts_with("file:") || spec.starts_with('.') || Path::new(spec).is_absolute();
        !local && cached_package(spec).is_none_or(|path| package::inspect(&path).is_err())
    });
    let omit = opted_out || conflict || declared.disabled || missing_cache || selected.is_err();
    if omit && (!sources.managed.plugins.is_empty() || !sources.managed.servers.is_empty()) {
        return Err(
            "OpenCode managed policy prevents isolating Context Mode for this launch".into(),
        );
    }
    let managed_plugin = match selected {
        Ok(Some(selection)) if !omit => package::verified(&root()?, &selection)
            .ok()
            .and_then(|package| {
                reqwest::Url::from_file_path(package.plugin.parent()?.parent()?).ok()
            })
            .map(|url| url.to_string()),
        _ => None,
    };
    Ok(Launch {
        omit,
        managed_plugin,
    })
}

#[cfg(test)]
#[path = "context_mode_tests.rs"]
mod tests;
