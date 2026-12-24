//! The private package and Antigravity's independently managed registrations.
use crate::managed_tools::Directory;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const CONFIG_LIMIT: u64 = 1024 * 1024;
const PACKAGE_LIMIT: u64 = 64 * 1024 * 1024;
const ACTIVE: &str = "selection.json";
const ENTRY: &str = "server.mjs";
const EXPECTED_TOOLS: &[&str] = &["ctx_execute", "ctx_index", "ctx_search"];
const AUTHORIZED_TOOLS: &[&str] = &[
    "ctx_batch",
    "ctx_doctor",
    "ctx_execute",
    "ctx_index",
    "ctx_resume",
    "ctx_search",
    "ctx_stats",
];

pub(crate) fn root(home: &Path) -> PathBuf {
    home.join(".local/share/deck2-context-mode-v1/agy-package")
}

pub(crate) struct Config<'a> {
    home: &'a Path,
    project: &'a Path,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Registration {
    None,
    External,
    Disabled,
    Collision,
}

#[derive(Deserialize)]
struct ConfigFile {
    #[serde(default, rename = "mcpServers", deserialize_with = "unique_map")]
    servers: BTreeMap<String, Server>,
}

#[derive(Deserialize)]
struct Server(#[serde(deserialize_with = "unique_map")] BTreeMap<String, Value>);

fn unique_map<'de, D, V>(d: D) -> Result<BTreeMap<String, V>, D::Error>
where
    D: Deserializer<'de>,
    V: Deserialize<'de>,
{
    struct Unique<V>(std::marker::PhantomData<V>);
    impl<'de, V: Deserialize<'de>> serde::de::Visitor<'de> for Unique<V> {
        type Value = BTreeMap<String, V>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a table of uniquely named MCP servers")
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> Result<Self::Value, A::Error> {
            let mut servers = BTreeMap::new();
            while let Some((name, spec)) = map.next_entry()? {
                if servers.insert(name, spec).is_some() {
                    return Err(serde::de::Error::custom("duplicate MCP configuration key"));
                }
            }
            Ok(servers)
        }
    }
    d.deserialize_map(Unique(std::marker::PhantomData))
}

impl<'a> Config<'a> {
    pub(crate) fn new(home: &'a Path, project: &'a Path) -> Self {
        Self { home, project }
    }

    pub(crate) fn registration(&self) -> Result<Registration, String> {
        self.scan(&[])
    }

    pub(super) fn check_aliases(&self, servers: &[Value]) -> Result<(), String> {
        self.scan(servers).map(|_| ())
    }

    fn scan(&self, servers: &[Value]) -> Result<Registration, String> {
        let mut matches = Vec::new();
        for dir in std::iter::once(self.home.join(".gemini/config"))
            .chain([".agents", ".agent", "_agents", "_agent"].map(|dir| self.project.join(dir)))
        {
            read_config(&dir.join("mcp_config.json"), servers, &mut matches)?;
            let plugins = dir.join("plugins");
            match fs::read_dir(&plugins) {
                Ok(entries) => {
                    if fs::symlink_metadata(&plugins).is_ok_and(|m| m.is_symlink()) {
                        return Err("Antigravity plugin directory is a symbolic link.".into());
                    }
                    for (index, entry) in entries.enumerate() {
                        if index == 128 {
                            return Err("Antigravity plugin discovery exceeded its limit.".into());
                        }
                        let entry = entry.map_err(|_| "Cannot inspect Antigravity plugins.")?;
                        let kind = entry
                            .file_type()
                            .map_err(|_| "Cannot inspect Antigravity plugin.")?;
                        if kind.is_symlink() {
                            return Err("Antigravity plugin is a symbolic link.".into());
                        }
                        if kind.is_dir() {
                            read_config(&entry.path().join("mcp_config.json"), servers, &mut matches)?;
                        }
                    }
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(_) => return Err("Cannot inspect Antigravity plugins.".into()),
            }
        }
        Ok(match matches.as_slice() {
            [] => Registration::None,
            [true] => Registration::Disabled,
            [false] => Registration::External,
            _ => Registration::Collision,
        })
    }
}

fn read_config(path: &Path, reserved: &[Value], matches: &mut Vec<bool>) -> Result<(), String> {
    let Some(bytes) = file_bytes(path, CONFIG_LIMIT)? else {
        return Ok(());
    };
    let fail = || {
        format!(
            "Antigravity MCP configuration is malformed at {}.",
            path.display()
        )
    };
    if path.canonicalize().map_err(|_| fail())? != crate::platform::fs::resolve_system_prefix(path)
    {
        return Err(format!(
            "Antigravity MCP configuration traverses a link at {}.",
            path.display()
        ));
    }
    // Agy can leave an empty global file before any servers are configured.
    if !reserved.is_empty() && bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(());
    }
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err(fail());
    }
    let content: ConfigFile = serde_json::from_slice(&bytes).map_err(|_| fail())?;
    for (name, Server(spec)) in content.servers {
        // An eager call exposes only mcp_<server>_<tool>. A server named
        // <alias>_<prefix> could impersonate a Deck tool beginning with prefix_.
        let alias = name.to_ascii_lowercase();
        if reserved.iter().any(|server| {
            server["name"].as_str().is_some_and(|reserved| {
                alias.strip_prefix(reserved).is_some_and(|tail| tail.is_empty() || tail.starts_with('_'))
            })
        }) {
            return Err("Antigravity MCP server name conflicts with a Deck alias.".into());
        }
        if !reserved.is_empty() {
            continue;
        }
        let disabled = match spec.get("disabled") {
            Some(v) => v.as_bool().ok_or_else(&fail)?,
            None => false,
        };
        for key in ["command", "url", "serverUrl", "httpUrl"] {
            if spec.get(key).is_some_and(|value| !value.is_string()) {
                return Err(fail());
            }
        }
        if spec.get("args").is_some_and(|args| {
            !args
                .as_array()
                .is_some_and(|args| args.iter().all(Value::is_string))
        }) {
            return Err(fail());
        }
        let spec = Value::Object(spec.into_iter().collect());
        if crate::external_tools::context_mode::context_server(&alias, &spec)
            || ["serverUrl", "httpUrl", "url"].iter().any(|key| {
                spec[key].as_str().is_some_and(|value| {
                    value
                        .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'))
                        .any(|part| {
                            matches!(
                                part.to_ascii_lowercase().as_str(),
                                "context-mode" | "context_mode"
                            )
                        })
                })
            })
        {
            matches.push(disabled);
        }
    }
    Ok(())
}

fn file_bytes(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, String> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(format!("Cannot safely read {}.", path.display())),
    };
    let meta = file.metadata().map_err(|error| error.to_string())?;
    if !meta.is_file() || meta.len() > limit {
        return Err(format!("Invalid type or size for {}.", path.display()));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > limit {
        return Err(format!(
            "File exceeded its size limit at {}.",
            path.display()
        ));
    }
    Ok(Some(bytes))
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Package {
    pub(crate) id: uuid::Uuid,
    pub(crate) version: String,
    tree: String,
    entry: String,
    manifest: String,
    worker: Option<String>,
    pub(crate) tools: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Selection {
    pub(crate) active: Option<Package>,
    pub(crate) retired: Option<Package>,
}

impl Selection {
    pub(crate) fn read(root: &Path) -> Result<Self, String> {
        match fs::symlink_metadata(root) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            _ => {}
        }
        let directory = Directory::existing_root(root)?;
        let path = directory.path()?.join(ACTIVE);
        if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
            return match fs::symlink_metadata(&path) {
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(Self::default()),
                _ => Err("Antigravity Context Mode selection is unsafe.".into()),
            };
        }
        let selection: Self = serde_json::from_slice(&directory.bytes(ACTIVE, CONFIG_LIMIT)?)
            .map_err(|_| "Antigravity Context Mode selection is malformed.")?;
        if selection
            .active
            .as_ref()
            .map(|package| package.id)
            .is_some_and(|id| {
                selection
                    .retired
                    .as_ref()
                    .is_some_and(|package| package.id == id)
            })
        {
            return Err("Antigravity Context Mode selection names the same package twice.".into());
        }
        Ok(selection)
    }

    pub(crate) fn publish(&self, root: &Path, expected: &Self) -> Result<(), String> {
        let directory = Directory::existing_root(root)?;
        let path = directory.path()?;
        let mut stage = tempfile::NamedTempFile::new_in(&path).map_err(|e| e.to_string())?;
        serde_json::to_writer(&mut stage, self).map_err(|e| e.to_string())?;
        stage
            .flush()
            .and_then(|_| stage.as_file().sync_all())
            .map_err(|e| e.to_string())?;
        if Self::read(root)? != *expected
            || crate::platform::fs::real_path(&directory.0).map_err(|e| e.to_string())? != root
        {
            return Err("Antigravity Context Mode selection changed during the operation.".into());
        }
        stage
            .persist(path.join(ACTIVE))
            .map_err(|e| e.to_string())?;
        // Publication is the commit point. Keep both generations named in the
        // record until cleanup, even if syncing this directory fails.
        directory
            .0
            .sync_all()
            .map_err(|e| format!("Package selection was published but could not be synced: {e}"))
    }

    pub(crate) fn collect_retired(&self, root: &Path) -> Result<Self, String> {
        let Some(package) = &self.retired else {
            return Ok(self.clone());
        };
        if Self::read(root)? != *self {
            return Err("Antigravity Context Mode selection changed before cleanup.".into());
        }
        let retired = package.path(root);
        match fs::symlink_metadata(&retired) {
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            _ => {
                package.verify(root)?;
                let trash = tempfile::tempdir_in(root).map_err(|e| e.to_string())?;
                // The atomic move removes the selected generation from the
                // transaction. A partial cleanup cannot affect the active one.
                fs::rename(retired, trash.path().join("retired")).map_err(|e| e.to_string())?;
                File::open(root)
                    .and_then(|f| f.sync_all())
                    .map_err(|e| e.to_string())?;
                trash.close().map_err(|e| e.to_string())?;
            }
        }
        let clean = Self {
            active: self.active.clone(),
            retired: None,
        };
        clean.publish(root, self)?;
        Ok(clean)
    }
}

fn digest_file(path: &Path, limit: u64) -> Result<Option<String>, String> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Ok(meta)
            if meta.is_file()
                && meta.nlink() == 1
                && meta.uid() == unsafe { libc::geteuid() }
                && meta.mode() & 0o022 == 0 => {}
        _ => return Err(format!("Unsafe package file at {}.", path.display())),
    }
    Ok(file_bytes(path, limit)?.map(|bytes| crate::tasks::digest(&bytes)))
}

impl Package {
    pub(crate) fn path(&self, root: &Path) -> PathBuf {
        root.join(self.id.simple().to_string())
    }

    pub(crate) fn capture(path: &Path, id: uuid::Uuid) -> Result<Self, String> {
        let manifest = file_bytes(&path.join("package.json"), CONFIG_LIMIT)?
            .ok_or("Context Mode package metadata is missing.")?;
        let json: Value = serde_json::from_slice(&manifest)
            .map_err(|_| "Invalid Context Mode package metadata.")?;
        let version = json["version"]
            .as_str()
            .and_then(|v| semver::Version::parse(v).ok())
            .filter(|v| v.pre.is_empty())
            .ok_or("Context Mode package needs a stable release version.")?;
        if json["name"] != "context-mode"
            || ["dependencies", "optionalDependencies", "peerDependencies"]
                .iter()
                .any(|key| {
                    !json[key].is_null() && !json[key].as_object().is_some_and(|v| v.is_empty())
                })
        {
            return Err("Antigravity requires the standalone bundled Context Mode package.".into());
        }
        Ok(Self {
            id,
            version: version.to_string(),
            tree: package_tree(path, false)?,
            entry: digest_file(&path.join(ENTRY), PACKAGE_LIMIT)?
                .ok_or("Context Mode package entry point is missing.")?,
            manifest: crate::tasks::digest(&manifest),
            worker: digest_file(&path.join("run.mjs"), PACKAGE_LIMIT)?,
            tools: Vec::new(),
        })
    }

    pub(crate) fn launchable(&self, root: &Path) -> Result<PathBuf, String> {
        let path = self.path(root);
        Directory::existing_root(&path)?;
        let entry = path.join(ENTRY);
        if digest_file(&entry, PACKAGE_LIMIT)?.as_ref() != Some(&self.entry)
            || digest_file(&path.join("package.json"), CONFIG_LIMIT)?.as_ref()
                != Some(&self.manifest)
            || digest_file(&path.join("run.mjs"), PACKAGE_LIMIT)? != self.worker
            || !EXPECTED_TOOLS
                .iter()
                .all(|name| self.tools.iter().any(|tool| tool == name))
        {
            return Err("Antigravity Context Mode package or verification changed.".into());
        }
        Ok(entry)
    }

    pub(crate) fn verify(&self, root: &Path) -> Result<PathBuf, String> {
        let entry = self.launchable(root)?;
        if package_tree(&self.path(root), false)? != self.tree {
            return Err("Antigravity Context Mode package contains changes outside Deck.".into());
        }
        Ok(entry)
    }

    pub(crate) fn sync_staged(&self, path: &Path) -> Result<(), String> {
        if package_tree(path, true)? != self.tree {
            return Err("Antigravity Context Mode package changed before publication.".into());
        }
        Ok(())
    }
}

fn package_tree(root: &Path, sync: bool) -> Result<String, String> {
    let mut pending = vec![root.to_owned()];
    let mut entries = BTreeMap::new();
    let mut remaining = PACKAGE_LIMIT;
    while let Some(path) = pending.pop() {
        if pending.len() + entries.len() > 4096 {
            return Err("Context Mode package contains too many files.".into());
        }
        let relative = path
            .strip_prefix(root)
            .map_err(|e| e.to_string())?
            .to_owned();
        let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o022 != 0 {
            return Err("Context Mode package has an unsafe owner or mode.".into());
        }
        if meta.is_dir() {
            for entry in fs::read_dir(&path).map_err(|e| e.to_string())?.take(4097) {
                pending.push(entry.map_err(|e| e.to_string())?.path());
            }
            entries.insert(relative, (meta, None));
        } else if meta.is_file() && meta.nlink() == 1 {
            let bytes = file_bytes(&path, remaining)?
                .ok_or("Context Mode package changed while being read.")?;
            remaining -= bytes.len() as u64;
            entries.insert(relative, (meta, Some(crate::tasks::digest(&bytes))));
        } else {
            return Err("Context Mode package contains links or unsupported file types.".into());
        }
        if sync {
            OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&path)
                .and_then(|file| file.sync_all())
                .map_err(|e| e.to_string())?;
        }
    }
    let mut hash = Sha256::new();
    for (path, (meta, content)) in entries {
        let path = path.as_os_str().as_encoded_bytes();
        hash.update(path.len().to_le_bytes());
        hash.update(path);
        hash.update(meta.mode().to_le_bytes());
        hash.update(meta.dev().to_le_bytes());
        hash.update(meta.ino().to_le_bytes());
        hash.update(content.as_deref().unwrap_or_default());
    }
    Ok(format!("{:x}", hash.finalize()))
}

pub(crate) fn launch_spec(project: &Path) -> Option<Value> {
    let home = crate::external_tools::home().ok()?.canonicalize().ok()?;
    let root = root(&home);
    let package = Selection::read(&root).ok()?.active?;
    if Config::new(&home, project).registration().ok()? != Registration::None {
        return None;
    }
    let entry = package.verify(&root).ok()?;
    let node = crate::runner_management::path_tool("node")
        .ok()?
        .canonicalize()
        .ok()?;
    let data = Directory::open_root(&root.parent()?.join("agy-data")).ok()?;
    let project = crate::tasks::digest(project.as_os_str().as_encoded_bytes());
    let project_data = data.directory(&project, true).ok()?;
    let data = crate::platform::fs::real_path(&project_data.0).ok()?;
    let tools = AUTHORIZED_TOOLS
        .iter()
        .copied()
        .filter(|name| package.tools.iter().any(|tool| tool == name));
    Some(json!({
        "enabled": true, "command": node, "args": [entry.to_str()?, "--agent", "antigravity"],
        "env": {"CONTEXT_MODE_DATA_DIR": data, "NODE_OPTIONS": "", "NODE_PATH": "", "npm_config_offline": "true"},
        "enabled_tools": tools.collect::<Vec<_>>(),
    }))
}

#[cfg(test)]
#[path = "agy_context_mode_tests.rs"]
mod tests;
