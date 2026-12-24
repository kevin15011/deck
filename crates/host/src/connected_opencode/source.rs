//! Read-only native inputs. Digests contain no credential values; no native
//! profile, installation or conversation directory is created or rewritten.
use super::*;
#[path = "context_mode.rs"]
pub(crate) mod context_mode;
use crate::tasks::digest;
use deck2_shared::{AdmissionSnapshot, NativeBinding, NativeRunner, RunnerBinding};
use std::{
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

pub fn executable() -> Result<PathBuf, String> {
    use crate::external_tools::{native_executable, runner_on_path};
    let name = std::env::var_os("DECK2_OPENCODE").unwrap_or_else(|| "opencode".into());
    let path = Path::new(&name);
    let selected = if path.is_absolute() {
        native_executable(path)
    } else {
        runner_on_path(&name).and_then(|p| native_executable(&p)).or_else(|| {
            if name != "opencode" { return None; }
            let home = std::env::var_os("HOME")?;
            native_executable(&PathBuf::from(home).join(".opencode/bin/opencode"))
        })
    };
    selected.filter(|path| path.metadata().is_ok_and(|m| m.len() <= 512 * 1024 * 1024))
        .ok_or_else(|| "OpenCode executable unavailable".into())
}

fn config_override(key: &str) -> Option<PathBuf> {
    std::env::var_os(key).map(PathBuf::from).filter(|p| {
        !crate::external_tools::deck1_path(p)
            && !p.canonicalize().is_ok_and(|p| crate::external_tools::deck1_path(&p))
    })
}

fn global_config() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME").ok_or("Native home unavailable")?;
    Ok(config_override("XDG_CONFIG_HOME")
        .unwrap_or_else(|| PathBuf::from(home).join(".config")).join("opencode"))
}

pub fn root() -> Result<PathBuf, String> {
    config_override("OPENCODE_CONFIG_DIR").map_or_else(global_config, Ok)
}

fn legacy_plugin(name: &str) -> bool {
    crate::external_tools::deck1_reference(name)
        || name.rsplit('/').next().is_some_and(|file| {
            file == "deck-model-variants" || file.starts_with("deck-model-variants.")
                || file.starts_with("deck-model-variants@")
        })
}

fn legacy_path(path: &Path) -> bool {
    crate::external_tools::deck1_path(path)
        || path.ends_with("prompts/deck-team")
        || path.file_name().and_then(|s| s.to_str()).is_some_and(legacy_plugin)
}

pub(super) fn remove_legacy_registrations(config: &mut Value) -> bool {
    let mut changed = false;
    if let Some(plugins) = config.get_mut("plugin").and_then(Value::as_array_mut) {
        let before = plugins.len();
        plugins.retain(|plugin| {
            let name = plugin.as_str().or_else(|| plugin.get(0).and_then(Value::as_str));
            !name.is_some_and(legacy_plugin)
        });
        changed |= plugins.len() != before;
    }
    if let Some(servers) = config.get_mut("mcp").and_then(Value::as_object_mut) {
        let before = servers.len();
        servers.retain(|name, server| {
            name != "deck" && !name.ends_with("-deck") && !server["command"].as_array().is_some_and(|args| {
                args.iter().filter_map(Value::as_str).any(crate::external_tools::deck1_reference)
            })
        });
        changed |= servers.len() != before;
    }
    if let Some(agents) = config.get_mut("agent").and_then(Value::as_object_mut) {
        let before = agents.len();
        agents.retain(|_, entry| {
            !entry["prompt"].as_str().is_some_and(|prompt| {
                prompt.starts_with("{file:") && prompt.contains("prompts/deck-team/")
            })
        });
        changed |= agents.len() != before;
    }
    changed
}

fn context_file(path: &Path) -> bool {
    path.to_str().is_some_and(context_mode::context_plugin)
        || path.canonicalize().ok().as_deref().and_then(Path::to_str).is_some_and(context_mode::context_plugin)
}

fn rebase_file_references(value: &mut Value, base: &Path) {
    match value {
        Value::String(text) => {
            let mut rest = text.as_str();
            let mut rebased = String::new();
            while let Some((prefix, suffix)) = rest.split_once("{file:") {
                let Some((path, next)) = suffix.split_once('}') else { break };
                rebased.push_str(prefix);
                rebased.push_str("{file:");
                if Path::new(path).is_relative() && !path.starts_with('~') {
                    rebased.push_str(&base.join(path).to_string_lossy());
                } else {
                    rebased.push_str(path);
                }
                rebased.push('}');
                rest = next;
            }
            rebased.push_str(rest);
            *text = rebased;
        }
        Value::Array(items) => items.iter_mut().for_each(|value| rebase_file_references(value, base)),
        Value::Object(fields) => fields.values_mut().for_each(|value| rebase_file_references(value, base)),
        _ => {}
    }
}

// Native OpenCode merges plugin registrations additively. A later config
// override cannot remove those entries, so project a filtered profile when
// legacy contributions are present, before the child initializes.
pub(super) fn isolate_legacy_profile(
    command: &mut tokio::process::Command,
    runtime: &Path,
    project: &Path,
    trusted: bool,
    omit_context: bool,
) -> Result<(), String> {
    use std::io::ErrorKind;
    let global = global_config()?;
    let root = root()?;
    let explicit = config_override("OPENCODE_CONFIG");
    for key in ["OPENCODE_CONFIG", "OPENCODE_CONFIG_DIR"] {
        if std::env::var_os(key).is_some() && config_override(key).is_none() {
            command.env_remove(key);
        }
    }
    if std::env::var_os("XDG_CONFIG_HOME").is_some() && config_override("XDG_CONFIG_HOME").is_none() {
        command.env_remove("XDG_CONFIG_HOME");
    }
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("Native home unavailable")?);
    let mut profile_dirs = vec![global.clone(), home.join(".opencode")];
    if !profile_dirs.contains(&root) { profile_dirs.push(root.clone()); }

    let load = |file: &Path| -> Result<Option<(Value, bool)>, String> {
        if legacy_path(file) { return Ok(None); }
        let file = if file.is_absolute() { file.to_path_buf() } else { project.join(file) };
        match file.symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err("Native configuration unavailable".into()),
            Ok(_) => {}
        }
        let mut value = jsonc(&crate::session_roles::read(&file, 1024 * 1024)?)?;
        let legacy = remove_legacy_registrations(&mut value)
            | (omit_context && context_mode::remove_context_mode(&mut value));
        let base = file.parent().ok_or("Native configuration directory unavailable")?;
        rebase_file_references(&mut value, base);
        if let Some(plugins) = value.get_mut("plugin").and_then(Value::as_array_mut) {
            for plugin in plugins {
                let spec = match plugin {
                    Value::Array(parts) => match parts.first_mut() {
                        Some(spec) => spec,
                        None => continue,
                    },
                    _ => plugin,
                };
                if let Some(relative) = spec.as_str().filter(|p| p.starts_with("./") || p.starts_with("../")) {
                    *spec = json!(reqwest::Url::from_file_path(base.join(relative))
                        .map_err(|_| "Native plugin path unavailable")?.as_str());
                }
            }
        }
        Ok(Some((value, legacy)))
    };

    let mut files = ["config.json", "opencode.json", "opencode.jsonc"].map(|name| global.join(name)).to_vec();
    if let Some(explicit) = explicit { files.push(explicit); }
    for dir in profile_dirs.iter().filter(|dir| **dir != global) {
        files.extend(["opencode.json", "opencode.jsonc"].map(|name| dir.join(name)));
    }
    let mut projected = json!({});
    let mut legacy = false;
    let mut apply = |file: &Path| -> Result<(), String> {
        if let Some((mut value, found)) = load(file)? {
            legacy |= found;
            let mut plugins = projected["plugin"].as_array().cloned().unwrap_or_default();
            if let Some(extra) = value.as_object_mut().and_then(|o| o.remove("plugin")).and_then(|v| v.as_array().cloned()) {
                plugins.extend(extra);
                projected["plugin"] = json!(plugins);
            }
            merge(&mut projected, value);
        }
        Ok(())
    };
    for file in &files { apply(file)?; }

    let project_dirs = context_mode::project_dirs(project, trusted);
    let mut project_files = Vec::new();
    for dir in project_dirs.iter().rev() {
        project_files.extend(["opencode.json", "opencode.jsonc"].map(|name| dir.join(name)));
        project_files.extend(["opencode.json", "opencode.jsonc"].map(|name| dir.join(".opencode").join(name)));
    }
    let mut project_legacy = false;
    for file in &project_files {
        project_legacy |= load(file)?.is_some_and(|(_, found)| found);
    }
    for dir in &project_dirs {
        for component in ["plugin", "plugins"] {
            let dir = dir.join(".opencode").join(component);
            if let Ok(entries) = std::fs::read_dir(dir) {
                for entry in entries.take(4096) {
                    let path = entry.map_err(|_| "Native plugin unavailable")?.path();
                    project_legacy |= legacy_path(&path)
                        || path.read_link().is_ok_and(|target| legacy_path(&target))
                        || (omit_context && context_file(&path));
                }
            }
        }
    }
    if project_legacy {
        for file in &project_files { apply(file)?; }
        command.env("OPENCODE_DISABLE_PROJECT_CONFIG", "true");
        profile_dirs.extend(project_dirs.into_iter().map(|dir| dir.join(".opencode")));
    }
    let mut plugins = projected["plugin"].as_array().cloned().unwrap_or_default();
    let mut count = 0;
    for dir in profile_dirs {
        for name in ["plugin", "plugins"] {
            let path = dir.join(name);
            let entries = match std::fs::read_dir(&path) {
                Ok(entries) => entries,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(_) => return Err("Native plugin directory unavailable".into()),
            };
            for entry in entries {
                count += 1;
                if count > 4096 { return Err("Native plugin inspection limit".into()); }
                let path = entry.map_err(|_| "Native plugin unavailable")?.path();
                if legacy_path(&path) || path.canonicalize().is_ok_and(|p| legacy_path(&p))
                    || (omit_context && context_file(&path)) {
                    legacy = true;
                } else if matches!(path.extension().and_then(|e| e.to_str()), Some("ts" | "js")) {
                    let url = reqwest::Url::from_file_path(path).map_err(|_| "Native plugin path unavailable")?;
                    plugins.push(json!(url.as_str()));
                }
            }
        }
    }
    if !(legacy || project_legacy) { return Ok(()); }
    if !plugins.is_empty() { projected["plugin"] = json!(plugins); }
    let config_home = runtime.join("config");
    let isolated = config_home.join("opencode");
    std::fs::create_dir_all(&isolated).map_err(|_| "Cannot initialize isolated OpenCode configuration")?;
    std::fs::write(isolated.join("opencode.json"), projected.to_string()).map_err(|_| "Cannot write isolated OpenCode configuration")?;
    command.env("XDG_CONFIG_HOME", config_home)
        .env("OPENCODE_CONFIG_DIR", &isolated)
        .env("OPENCODE_TEST_HOME", runtime)
        .env_remove("OPENCODE_CONFIG");
    Ok(())
}

pub(super) fn storage_path() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME").ok_or("Native home unavailable")?;
    let path = std::env::var_os("OPENCODE_DB")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(home).join(".local/share"))
                .join("opencode/opencode.db")
        });
    if path.is_absolute() {
        Ok(path)
    } else {
        Err("Relative native storage is unsupported".into())
    }
}

/// Resolve the native database path and the existing directory that holds it.
fn storage_location() -> Result<(PathBuf, PathBuf), String> {
    let path = storage_path()?;
    // The database may not exist until native startup. Bind its canonical parent
    // chain, without binding a database inode that native legitimately replaces.
    let mut parent = path.as_path();
    while !parent.exists() {
        parent = parent.parent().ok_or("Native storage root unavailable")?;
    }
    let mut resolved = parent
        .canonicalize()
        .map_err(|_| "Native storage cannot be resolved")?
        .join(
            path.strip_prefix(parent)
                .map_err(|_| "Native storage identity invalid")?,
        );
    // Existing databases were admitted with a trailing separator from
    // joining the empty suffix. Use that same identity before creation.
    if parent != path {
        resolved.push("");
    }
    Ok((resolved, parent.to_owned()))
}
fn storage_digest(resolved: &Path, volume: &str) -> String {
    digest(format!("{}:{volume}:{}", resolved.display(), unsafe { libc::geteuid() }).as_bytes())
}
pub fn storage() -> Result<String, String> {
    let (resolved, parent) = storage_location()?;
    let volume = crate::project_identity::volume_of(&parent)
        .map_err(|_| "Native storage identity unavailable")?;
    Ok(storage_digest(&resolved, &volume))
}
/// Whether a recorded digest names the current storage. Earlier releases hashed
/// the device number, which macOS can change on restart; conversations recorded
/// that way must still resume.
pub(super) fn storage_matches(recorded: &str) -> Result<bool, String> {
    if storage()? == recorded {
        return Ok(true);
    }
    let (resolved, parent) = storage_location()?;
    Ok(crate::project_identity::recorded_devices(&parent)
        .map_err(|_| "Native storage identity unavailable")?
        .iter()
        .any(|device| storage_digest(&resolved, &device.to_string()) == recorded))
}
/// JSONC lexical normalization, preserving strings and rejecting unterminated
/// comments/strings. serde performs structural validation.
pub fn jsonc(raw: &str) -> Result<Value, String> {
    let out = jsonc_bytes(raw, false)?;
    serde_json::from_slice(&out).map_err(|_| "Native JSONC configuration invalid".into())
}

pub(crate) fn jsonc_bytes(raw: &str, keep_trailing: bool) -> Result<Vec<u8>, String> {
    let b = raw.as_bytes();
    let mut out = b.to_vec();
    let mut i = 0;
    let mut string = false;
    while i < b.len() {
        if string {
            if b[i] == b'\\' {
                i += 2;
                continue;
            }
            if b[i] == b'"' {
                string = false;
            }
            i += 1;
            continue;
        }
        if b[i] == b'"' {
            string = true;
            i += 1;
            continue;
        }
        if b[i..].starts_with(b"//") {
            while i < b.len() && b[i] != b'\n' {
                out[i] = b' ';
                i += 1;
            }
            continue;
        }
        if b[i..].starts_with(b"/*") {
            out[i] = b' ';
            out[i + 1] = b' ';
            i += 2;
            loop {
                if i + 1 >= b.len() {
                    return Err("Unterminated native config comment".into());
                }
                if b[i..].starts_with(b"*/") {
                    out[i] = b' ';
                    out[i + 1] = b' ';
                    i += 2;
                    break;
                }
                if b[i] != b'\n' {
                    out[i] = b' ';
                }
                i += 1;
            }
            continue;
        }
        i += 1;
    }
    if string {
        return Err("Unterminated native config string".into());
    }
    if keep_trailing { return Ok(out); }
    let mut i = 0;
    let mut string = false;
    while i < out.len() {
        if string {
            if out[i] == b'\\' {
                i += 2;
                continue;
            }
            if out[i] == b'"' {
                string = false;
            }
        } else if out[i] == b'"' {
            string = true;
        } else if out[i] == b',' {
            let mut j = i + 1;
            while j < out.len() && out[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < out.len() && matches!(out[j], b'}' | b']') {
                out[i] = b' ';
            }
        }
        i += 1;
    }
    Ok(out)
}
pub fn merge(base: &mut Value, next: Value) {
    if let (Some(a), Some(b)) = (base.as_object_mut(), next.as_object()) {
        for (k, v) in b {
            if let Some(old) = a.get_mut(k) {
                merge(old, v.clone());
            } else {
                a.insert(k.clone(), v.clone());
            }
        }
    } else {
        *base = next;
    }
}

#[derive(Clone)]
enum StampEntry {
    Absent,
    Dir,
    File {
        meta: [u64; 11],
        settled: bool,
        sha: String,
    },
}

/// Fast claim-time recheck of the exact configuration tree captured outside
/// global locks. Settled files are verified via full Unix metadata; files
/// modified within the timestamp-granularity window are re-hashed.
#[derive(Clone)]
pub(super) struct ConfigStamp {
    project: String,
    trusted: bool,
    env_digest: String,
    entries: BTreeMap<String, StampEntry>,
}

fn file_meta(m: &std::fs::Metadata) -> [u64; 11] {
    [
        m.dev(),
        m.ino(),
        m.len(),
        m.mode() as u64,
        m.uid() as u64,
        m.gid() as u64,
        m.nlink(),
        m.mtime() as u64,
        m.mtime_nsec() as u64,
        m.ctime() as u64,
        m.ctime_nsec() as u64,
    ]
}

fn env_hashes() -> BTreeMap<String, String> {
    // Hash the effective environment rather than copying credentials into state.
    // Native may read provider-specific variables with arbitrary names.
    std::env::vars_os()
        .filter(|(k, _)| !matches!(k.to_str(), Some("SHLVL" | "_")))
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                digest(v.as_encoded_bytes()),
            )
        })
        .collect()
}

fn configuration_roots(project: &str, trusted: bool) -> Result<Vec<PathBuf>, String> {
    let root = root()?;
    if !trusted {
        for name in ["OPENCODE_CONFIG", "OPENCODE_CONFIG_DIR"] {
            if let Some(path) = config_override(name) {
                let path = if path.is_absolute() {
                    path
                } else {
                    Path::new(project).join(path)
                };
                if path.starts_with(project)
                    || path.canonicalize().is_ok_and(|p| p.starts_with(project))
                {
                    return Err(
                        "Explicit OpenCode project configuration requires project trust".into(),
                    );
                }
            }
        }
    }
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("Native home unavailable")?);
    let mut roots = Vec::new();
    for dir in [
        root,
        global_config()?,
        home.join(".opencode"),
        PathBuf::from("/etc/opencode"),
    ] {
        for name in [
            "config.json",
            "opencode.json",
            "opencode.jsonc",
            "plugins",
            "plugin",
            "agents",
            "agent",
            "modes",
            "mode",
            "skills",
            "prompts",
            "package.json",
            "bun.lock",
        ] {
            roots.push(dir.join(name));
        }
    }
    if let Some(p) = config_override("OPENCODE_CONFIG") {
        let p = if p.is_absolute() {
            p
        } else {
            Path::new(project).join(p)
        };
        roots.push(p);
    }
    if trusted {
        let mut p = Some(Path::new(project));
        while let Some(dir) = p {
            for name in ["opencode.json", "opencode.jsonc", ".opencode"] {
                let path = dir.join(name);
                if name == ".opencode" {
                    for item in [
                        "opencode.json",
                        "opencode.jsonc",
                        "plugins",
                        "plugin",
                        "agents",
                        "agent",
                        "modes",
                        "mode",
                        "skills",
                        "prompts",
                    ] {
                        roots.push(path.join(item));
                    }
                } else {
                    roots.push(path);
                }
            }
            p = dir.parent();
        }
    }
    Ok(roots)
}

impl ConfigStamp {
    pub(super) fn verify(&self, project: &str, trusted: bool) -> Result<(), String> {
        if project != self.project || trusted != self.trusted {
            return Err("Native configuration changed".into());
        }
        let env_digest = digest(serde_json::to_vec(&env_hashes()).unwrap().as_slice());
        if env_digest != self.env_digest {
            return Err("Native configuration changed".into());
        }
        fn verify_walk(
            path: &Path,
            entries: &BTreeMap<String, StampEntry>,
            seen: &mut BTreeSet<String>,
            depth: u8,
        ) -> Result<(), String> {
            if legacy_path(path) {
                return Ok(());
            }
            if depth > 24 || seen.len() > 4096 {
                return Err("Native source inspection limit".into());
            }
            let m = match std::fs::symlink_metadata(path) {
                Ok(m) => m,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    let key = path.to_string_lossy().into_owned();
                    if !matches!(entries.get(&key), Some(StampEntry::Absent)) {
                        return Err("Native configuration changed".into());
                    }
                    seen.insert(key);
                    return Ok(());
                }
                Err(_) => return Err("Native source unavailable".into()),
            };
            if m.is_symlink() {
                if path.read_link().is_ok_and(|target| legacy_path(&target)) {
                    return Ok(());
                }
                return Err("Native configuration symlink cannot be attested".into());
            }
            let key = path.to_string_lossy().into_owned();
            if m.is_dir() {
                if !matches!(entries.get(&key), Some(StampEntry::Dir)) {
                    return Err("Native configuration changed".into());
                }
                seen.insert(key);
                for e in std::fs::read_dir(path).map_err(|_| "Native source unavailable")? {
                    verify_walk(
                        &e.map_err(|_| "Native source unavailable")?.path(),
                        entries,
                        seen,
                        depth + 1,
                    )?;
                }
            } else {
                let Some(StampEntry::File { meta, settled, sha }) = entries.get(&key) else {
                    return Err("Native configuration changed".into());
                };
                if !m.is_file()
                    || m.mode() & 0o022 != 0
                    || m.uid() != unsafe { libc::geteuid() }
                    || file_meta(&m) != *meta
                {
                    return Err("Native configuration changed".into());
                }
                if *settled {
                    crate::session_roles::check_parents(path)?;
                } else {
                    let text = crate::session_roles::read(path, 1024 * 1024)?;
                    if digest(text.as_bytes()) != *sha {
                        return Err("Native configuration changed".into());
                    }
                }
                seen.insert(key);
            }
            Ok(())
        }
        let mut seen = BTreeSet::new();
        for path in configuration_roots(project, trusted)? {
            verify_walk(&path, &self.entries, &mut seen, 0)?;
        }
        if seen.len() != self.entries.len() {
            return Err("Native configuration changed".into());
        }
        Ok(())
    }
}

pub(super) fn capture_configuration(
    project: &str,
    trusted: bool,
) -> Result<(String, ConfigStamp), String> {
    let mut files = BTreeMap::new();
    let mut entries = BTreeMap::new();
    let mut total = 0;
    fn capture(
        path: &Path,
        files: &mut BTreeMap<String, String>,
        entries: &mut BTreeMap<String, StampEntry>,
        total: &mut usize,
        depth: u8,
    ) -> Result<(), String> {
        if legacy_path(path) {
            return Ok(());
        }
        if depth > 24 || files.len() > 4096 || *total > 16 * 1024 * 1024 {
            return Err("Native source inspection limit".into());
        }
        let m = match std::fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let key = path.to_string_lossy().into_owned();
                files.insert(key.clone(), "absent".into());
                entries.insert(key, StampEntry::Absent);
                return Ok(());
            }
            Err(_) => return Err("Native source unavailable".into()),
        };
        if m.is_symlink() {
            if path.read_link().is_ok_and(|target| legacy_path(&target)) {
                return Ok(());
            }
            return Err("Native configuration symlink cannot be attested".into());
        }
        let key = path.to_string_lossy().into_owned();
        if m.is_dir() {
            files.insert(key.clone(), "directory".into());
            entries.insert(key, StampEntry::Dir);
            for e in std::fs::read_dir(path).map_err(|_| "Native source unavailable")? {
                capture(
                    &e.map_err(|_| "Native source unavailable")?.path(),
                    files,
                    entries,
                    total,
                    depth + 1,
                )?;
            }
        } else {
            let text = crate::session_roles::read(path, 1024 * 1024)?;
            let sha = digest(text.as_bytes());
            *total += text.len();
            let after = std::fs::symlink_metadata(path).map_err(|_| "Native source unavailable")?;
            let meta = file_meta(&m);
            let settled = file_meta(&after) == meta
                && std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .is_ok_and(|now| now.as_secs() as i64 > m.ctime() + 2);
            files.insert(key.clone(), sha.clone());
            entries.insert(key, StampEntry::File { meta, settled, sha });
        }
        Ok(())
    }
    for path in configuration_roots(project, trusted)? {
        capture(&path, &mut files, &mut entries, &mut total, 0)?;
    }
    let env = env_hashes();
    let env_digest = digest(serde_json::to_vec(&env).unwrap().as_slice());
    let full = digest(
        serde_json::to_vec(&(project, trusted, &files, &env))
            .unwrap()
            .as_slice(),
    );
    Ok((
        full,
        ConfigStamp {
            project: project.to_owned(),
            trusted,
            env_digest,
            entries,
        },
    ))
}

pub fn configuration(project: &str, trusted: bool) -> Result<String, String> {
    capture_configuration(project, trusted).map(|(digest, _)| digest)
}

/// In-memory stamp of policy, instructions, login metadata and enabled helpers.
/// Keep credentials and this short-lived stamp out of the admission record.
/// Returns `None` on any uncertainty so callers skip reuse and retire stale slots.
pub(super) fn reuse_inputs_fingerprint(project: &str, trusted: bool, external: &Value) -> Option<String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;

    const MAX_FILES: usize = 128;
    const MAX_FILE_BYTES: u64 = 1024 * 1024;
    const MAX_TOTAL_BYTES: u64 = 8 * 1024 * 1024;

    let home = PathBuf::from(std::env::var_os("HOME")?);
    let root = root().ok()?;
    let global = global_config().ok()?;
    let managed = context_mode::managed_dir(Path::new(project));
    let mut instruction_paths = BTreeSet::from([
        managed.join("opencode.json"),
        managed.join("opencode.jsonc"),
    ]);
    for dir in [root.clone(), global.clone(), home.join(".opencode"), PathBuf::from("/etc/opencode")] {
        for name in ["AGENTS.md", "CLAUDE.md"] {
            instruction_paths.insert(dir.join(name));
        }
    }
    instruction_paths.insert(home.join(".claude/CLAUDE.md"));
    if trusted {
        for dir in Path::new(project).ancestors() {
            for name in ["AGENTS.md", "CLAUDE.md"] {
                instruction_paths.insert(dir.join(name));
                instruction_paths.insert(dir.join(".opencode").join(name));
            }
        }
    }
    if instruction_paths.len() > MAX_FILES {
        return None;
    }

    let mut auth_paths = BTreeSet::new();
    if let Ok(db) = storage_path()
        && let Some(parent) = db.parent()
    {
        auth_paths.insert(parent.join("auth.json"));
    }
    auth_paths.insert(root.join("auth.json"));
    auth_paths.insert(global.join("auth.json"));

    let mut total_bytes = 0u64;
    let mut entries = BTreeMap::<String, String>::new();
    // A tool can be upgraded without changing its configured path. Inspect
    // only file identity here, never launch a helper or request its inventory.
    for (name, spec) in external.as_object()? {
        if spec["enabled"] == true {
            let path = Path::new(spec["command"].as_str()?);
            let identity = crate::native::executable_identity(path).ok()?;
            entries.insert(format!("helper:{name}"), ProbeKey::exe_key(&identity));
        }
    }
    for path in instruction_paths {
        let key = format!("instruction:{}", path.to_string_lossy());
        let before = match std::fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                entries.insert(key, "absent".into());
                continue;
            }
            Err(_) => return None,
        };
        if before.is_symlink() || !before.is_file() || before.len() > MAX_FILE_BYTES {
            return None;
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)
            .ok()?;
        let opened = file.metadata().ok()?;
        if !opened.is_file() || opened.len() > MAX_FILE_BYTES || file_meta(&opened) != file_meta(&before) {
            return None;
        }
        let mut bytes = Vec::new();
        file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).ok()?;
        let after = std::fs::symlink_metadata(&path).ok()?;
        if bytes.len() as u64 != opened.len() || file_meta(&after) != file_meta(&opened) {
            return None;
        }
        total_bytes = total_bytes.checked_add(bytes.len() as u64)?;
        if total_bytes > MAX_TOTAL_BYTES {
            return None;
        }
        entries.insert(key, format!("file:{:?}:{}", file_meta(&opened), digest(&bytes)));
    }
    for path in auth_paths {
        let key = format!("auth:{}", path.to_string_lossy());
        match std::fs::symlink_metadata(&path) {
            Ok(m) if !m.is_symlink() => {
                entries.insert(key, format!("meta:{:?}", file_meta(&m)));
            }
            Ok(_) => return None,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                entries.insert(key, "absent".into());
            }
            Err(_) => return None,
        }
    }
    serde_json::to_vec(&(project, trusted, entries))
        .ok()
        .map(|bytes| digest(&bytes))
}

pub(crate) fn executable_fingerprint(
    path: &Path,
) -> Result<(crate::native::ExecutableIdentity, String), String> {
    let identify = || crate::native::executable_identity(path)
        .map_err(|_| "OpenCode executable unavailable or not executable");
    let identity = identify()?;
    let meta = std::fs::metadata(path).map_err(|_| "OpenCode executable unavailable")?;
    if !meta.is_file() || meta.len() > 512 * 1024 * 1024 {
        return Err("OpenCode executable unavailable".into());
    }
    let sha = crate::tasks::file_digest(path).map_err(|_| "OpenCode executable unavailable")?;
    if identify()? != identity {
        return Err("OpenCode executable changed during verification".into());
    }
    Ok((identity, sha))
}

pub fn bind(
    snapshot: &mut AdmissionSnapshot,
    assignment: &MemberAssignment,
    member: &str,
    trusted: bool,
) -> Result<(), String> {
    if assignment.runner_id != "opencode" {
        return Ok(());
    }
    let path = executable()?;
    let (_, executable) = executable_fingerprint(&path)?;
    let role = crate::session_roles::Role::opencode(&root()?, member)?;
    let binding = RunnerBinding {
        path: path.to_string_lossy().into_owned(),
        executable,
        ownership: "external_unknown".into(),
        model: None,
        qualification: QUALIFICATION.into(),
        catalog: None,
    };
    snapshot.native = Some(NativeBinding {
        runner: NativeRunner::Opencode,
        protocol: PROTOCOL.into(),
        version: VERSION_FAMILY.into(),
        executable: binding.clone(),
        storage: storage()?,
        configuration: configuration(&snapshot.project.root, trusted)?,
        role: role.identity(),
    });
    snapshot.runner = Some(binding);
    Ok(())
}

pub(super) const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(20);
const VERSION_CACHE_TTL: Duration = Duration::from_secs(300);
const MODELS_CACHE_TTL: Duration = Duration::from_secs(60);
const MAX_CACHE_ENTRIES: usize = 32;
const MAX_INFLIGHT_ENTRIES: usize = 64;

pub(super) fn timeout_message(kind: &str) -> String {
    format!(
        "OpenCode {kind} timed out after {}s; check provider configuration and test it in a terminal.",
        DISCOVERY_TIMEOUT.as_secs()
    )
}

fn map_probe_error(kind: &str, fallback: &str, error: String) -> String {
    if error == crate::native::PROBE_TIMED_OUT {
        timeout_message(kind)
    } else if fallback.is_empty() {
        error
    } else {
        fallback.into()
    }
}

#[derive(Clone)]
pub(super) struct ProbeKey {
    pub executable: crate::native::ExecutableIdentity,
    pub configuration: String,
    pub storage: String,
    pub project: String,
    pub trusted: bool,
    pub omit: bool,
}

impl ProbeKey {
    pub(super) fn from_verified(
        executable: &crate::native::ExecutableIdentity,
        configuration: &str,
        storage: &str,
        project: &str,
        trusted: bool,
        omit: bool,
    ) -> Self {
        Self {
            executable: executable.clone(),
            configuration: configuration.to_owned(),
            storage: storage.to_owned(),
            project: project.to_owned(),
            trusted,
            omit,
        }
    }

    pub(super) fn capture(
        binary: &Path,
        project: &str,
        trusted: bool,
        omit: bool,
    ) -> Result<Self, String> {
        let executable = crate::native::executable_identity(binary)
            .map_err(|_| "OpenCode executable unavailable or not executable")?;
        let configuration = configuration(project, trusted)?;
        let storage = storage()?;
        Ok(Self::from_verified(
            &executable,
            &configuration,
            &storage,
            project,
            trusted,
            omit,
        ))
    }

    fn exe_key(identity: &crate::native::ExecutableIdentity) -> String {
        digest(format!("{identity:?}").as_bytes())
    }

    pub(super) fn models_cache_key(&self, managed_plugin: Option<&str>) -> String {
        let exe = Self::exe_key(&self.executable);
        digest(
            serde_json::to_vec(&(
                "models",
                &exe,
                &self.configuration,
                &self.storage,
                &self.project,
                self.trusted,
                self.omit,
                managed_plugin,
            ))
            .unwrap()
            .as_slice(),
        )
    }

    pub(super) fn config_coalesce_key(&self) -> String {
        let exe = Self::exe_key(&self.executable);
        digest(
            serde_json::to_vec(&(
                "config",
                &exe,
                &self.configuration,
                &self.storage,
                &self.project,
                self.trusted,
                self.omit,
            ))
            .unwrap()
            .as_slice(),
        )
    }

    pub(super) fn reuse_digest(&self) -> String {
        let exe = Self::exe_key(&self.executable);
        digest(
            serde_json::to_vec(&(
                "reuse",
                &exe,
                &self.configuration,
                &self.storage,
                &self.project,
                self.trusted,
                self.omit,
            ))
            .unwrap()
            .as_slice(),
        )
    }
}

struct InflightProbe<V> {
    rx: tokio::sync::watch::Receiver<Option<Result<V, String>>>,
    count: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    abort: std::sync::Arc<tokio::sync::Notify>,
}

/// Bounded in-memory probe cache and cancel-safe in-flight coalescer.
/// Errors are never cached; cancelling one waiter only aborts the subprocess
/// when the last active waiter drops.
pub(super) struct SharedProbes<V> {
    cache: std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, V)>>,
    inflight: std::sync::Mutex<std::collections::HashMap<String, InflightProbe<V>>>,
}

impl<V: Clone + Send + Sync + 'static> SharedProbes<V> {
    pub(super) fn new() -> Self {
        Self {
            cache: std::sync::Mutex::new(std::collections::HashMap::new()),
            inflight: std::sync::Mutex::new(std::collections::HashMap::new()),
        }
    }

    fn get_cached(&self, key: &str, ttl: Duration) -> Option<V> {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        let now = std::time::Instant::now();
        if let Some((at, value)) = cache.get(key) {
            if now.duration_since(*at) < ttl {
                return Some(value.clone());
            }
            cache.remove(key);
        }
        None
    }

    fn store(&self, key: String, value: V, ttl: Duration) {
        if ttl.is_zero() {
            return;
        }
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        let now = std::time::Instant::now();
        cache.retain(|_, (at, _)| now.duration_since(*at) < ttl);
        if !cache.contains_key(&key)
            && cache.len() >= MAX_CACHE_ENTRIES
            && let Some(oldest) = cache
                .iter()
                .min_by_key(|(_, (at, _))| *at)
                .map(|(k, _)| k.clone())
        {
            cache.remove(&oldest);
        }
        cache.insert(key, (now, value));
    }

    pub(super) async fn run_or_join<F, Fut>(
        &'static self,
        key: String,
        ttl: Duration,
        use_cache: bool,
        run: F,
    ) -> Result<V, String>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<V, String>> + Send + 'static,
    {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        if use_cache
            && let Some(cached) = self.get_cached(&key, ttl)
        {
            return Ok(cached);
        }
        struct Waiter<V: Clone + Send + Sync + 'static> {
            owner: &'static SharedProbes<V>,
            key: String,
            rx: tokio::sync::watch::Receiver<Option<Result<V, String>>>,
            count: Arc<AtomicUsize>,
            abort: Arc<tokio::sync::Notify>,
        }
        impl<V: Clone + Send + Sync + 'static> Drop for Waiter<V> {
            fn drop(&mut self) {
                if self.count.fetch_sub(1, Ordering::AcqRel) == 1 {
                    let mut inflight = self.owner.inflight.lock().unwrap_or_else(|e| e.into_inner());
                    if self.count.load(Ordering::Acquire) == 0
                        && inflight
                            .get(&self.key)
                            .is_some_and(|e| Arc::ptr_eq(&e.count, &self.count))
                    {
                        inflight.remove(&self.key);
                        self.abort.notify_one();
                    }
                }
            }
        }
        let mut waiter = {
            let mut inflight = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
            if use_cache
                && let Some(cached) = self.get_cached(&key, ttl)
            {
                return Ok(cached);
            }
            if let Some(existing) = inflight.get(&key) {
                existing.count.fetch_add(1, Ordering::AcqRel);
                Waiter {
                    owner: self,
                    key: key.clone(),
                    rx: existing.rx.clone(),
                    count: existing.count.clone(),
                    abort: existing.abort.clone(),
                }
            } else if inflight.len() >= MAX_INFLIGHT_ENTRIES {
                // Launching a private probe here would bypass the concurrency
                // limit precisely when the host is under the heaviest load.
                return Err("OpenCode discovery is at capacity. Retry when another check finishes.".into());
            } else {
                let (tx, rx) = tokio::sync::watch::channel(None);
                let count = Arc::new(AtomicUsize::new(1));
                let abort = Arc::new(tokio::sync::Notify::new());
                inflight.insert(
                    key.clone(),
                    InflightProbe {
                        rx: rx.clone(),
                        count: count.clone(),
                        abort: abort.clone(),
                    },
                );
                let task_key = key.clone();
                let task_count = count.clone();
                let task_abort = abort.clone();
                tokio::spawn(async move {
                    struct Guard<V: Clone + Send + Sync + 'static> {
                        owner: &'static SharedProbes<V>,
                        key: Option<String>,
                        count: Arc<AtomicUsize>,
                    }
                    impl<V: Clone + Send + Sync + 'static> Drop for Guard<V> {
                        fn drop(&mut self) {
                            if let Some(key) = self.key.take() {
                                let mut inflight =
                                    self.owner.inflight.lock().unwrap_or_else(|e| e.into_inner());
                                if inflight
                                    .get(&key)
                                    .is_some_and(|e| Arc::ptr_eq(&e.count, &self.count))
                                {
                                    inflight.remove(&key);
                                }
                            }
                        }
                    }
                    let mut guard = Guard {
                        owner: self,
                        key: Some(task_key.clone()),
                        count: task_count,
                    };
                    let result = tokio::select! {
                        res = run() => res,
                        _ = task_abort.notified() => Err("OpenCode probe cancelled".into()),
                    };
                    if let Ok(ref value) = result {
                        self.store(task_key, value.clone(), ttl);
                    }
                    if let Some(key) = guard.key.take() {
                        let mut inflight =
                            self.inflight.lock().unwrap_or_else(|e| e.into_inner());
                        if inflight
                            .get(&key)
                            .is_some_and(|e| Arc::ptr_eq(&e.count, &guard.count))
                        {
                            inflight.remove(&key);
                        }
                    }
                    let _ = tx.send(Some(result));
                });
                Waiter {
                    owner: self,
                    key,
                    rx,
                    count,
                    abort,
                }
            }
        };
        loop {
            if let Some(result) = waiter.rx.borrow().clone() {
                return result;
            }
            if waiter.rx.changed().await.is_err() {
                return Err("OpenCode probe interrupted".into());
            }
        }
    }
}

static VERSION_PROBES: std::sync::LazyLock<SharedProbes<semver::Version>> =
    std::sync::LazyLock::new(SharedProbes::new);
static MODELS_PROBES: std::sync::LazyLock<SharedProbes<Vec<Model>>> =
    std::sync::LazyLock::new(SharedProbes::new);

pub(crate) async fn probe_v2_version(binary: &Path) -> Result<semver::Version, String> {
    let identity = crate::native::executable_identity(binary)
        .map_err(|_| "OpenCode executable unavailable or not executable")?;
    let key = digest(format!("version:{}", ProbeKey::exe_key(&identity)).as_bytes());
    let binary = binary.to_path_buf();
    VERSION_PROBES
        .run_or_join(key, VERSION_CACHE_TTL, true, move || async move {
            let mut cmd = tokio::process::Command::new(&binary);
            cmd.args(["--version"]).env_remove("CODEX_REMOTE");
            let raw = crate::native::opencode_probe(cmd, false, true, DISCOVERY_TIMEOUT)
                .await
                .map_err(|e| map_probe_error("version probe (--version)", "", e))?;
            let text = std::str::from_utf8(&raw)
                .map_err(|_| format!("Invalid OpenCode version output. {UPGRADE_HINT}"))?;
            let version = require_v2_version(text)?;
            let after = crate::native::executable_identity(&binary)
                .map_err(|_| "OpenCode executable unavailable or not executable")?;
            if after != identity {
                return Err("OpenCode executable changed during version verification".into());
            }
            Ok(version)
        })
        .await
}

pub async fn inventory(project: &str, trusted: bool) -> Result<Vec<Model>, String> {
    let context = context_mode::launch(Path::new(project), trusted, true)?;
    inventory_with_context(project, trusted, &context).await
}

pub(super) async fn models_with_key(
    binary: &Path,
    key: &ProbeKey,
    context: &context_mode::Launch,
    use_cache: bool,
) -> Result<Vec<Model>, String> {
    let cache_key = key.models_cache_key(context.managed_plugin.as_deref());
    let binary = binary.to_path_buf();
    let project = key.project.clone();
    let trusted = key.trusted;
    let omit = context.omit;
    let expected_exe = key.executable.clone();
    let expected_config = key.configuration.clone();
    MODELS_PROBES
        .run_or_join(cache_key, MODELS_CACHE_TTL, use_cache, move || async move {
            let runtime = tempfile::Builder::new()
                .prefix("d2oc-inventory-")
                .tempdir_in("/tmp")
                .map_err(|_| "OpenCode discovery runtime unavailable")?;
            let mut command = tokio::process::Command::new(&binary);
            // The default 2.x command auto-starts a persistent background service.
            command
                .args(["models", "--standalone"])
                .current_dir(&project)
                .env("OPENCODE_DISABLE_AUTOUPDATE", "true")
                .env_remove("CODEX_REMOTE");
            if !trusted {
                command
                    .env("OPENCODE_DISABLE_PROJECT_CONFIG", "true")
                    .env("OPENCODE_DISABLE_EXTERNAL_SKILLS", "true");
            }
            if let Ok(raw) = std::env::var("OPENCODE_CONFIG_CONTENT") {
                let mut config = jsonc(&raw)?;
                if remove_legacy_registrations(&mut config)
                    | (omit && context_mode::remove_context_mode(&mut config))
                {
                    command.env("OPENCODE_CONFIG_CONTENT", config.to_string());
                }
            }
            isolate_legacy_profile(&mut command, runtime.path(), Path::new(&project), trusted, omit)?;
            let out = crate::native::opencode_probe(command, true, false, DISCOVERY_TIMEOUT)
                .await
                .map_err(|e| map_probe_error("model discovery (models --standalone)", "", e))?;
            let after_exe = crate::native::executable_identity(&binary)
                .map_err(|_| "OpenCode executable unavailable or not executable")?;
            if after_exe != expected_exe {
                return Err("OpenCode executable changed during model discovery".into());
            }
            if configuration(&project, trusted)? != expected_config {
                return Err("OpenCode configuration changed during discovery".into());
            }
            parse_models(std::str::from_utf8(&out).map_err(|_| "Native model output invalid")?)
        })
        .await
}

#[cfg(test)]
pub(super) async fn models_with_context(
    binary: &Path,
    project: &str,
    trusted: bool,
    context: &context_mode::Launch,
) -> Result<Vec<Model>, String> {
    let key = ProbeKey::capture(binary, project, trusted, context.omit)?;
    models_with_key(binary, &key, context, true).await
}

pub(super) async fn inventory_with_context(
    project: &str,
    trusted: bool,
    context: &context_mode::Launch,
) -> Result<Vec<Model>, String> {
    let path = executable()?;
    let role = crate::session_roles::Role::opencode(&root()?, "lead")?;
    let key = ProbeKey::capture(&path, project, trusted, context.omit)?;
    let _version = probe_v2_version(&path).await?;
    // Explicit readiness refresh bypasses cache hits while coalescing with an
    // identical in-flight probe and updating the cache on success.
    let models = models_with_key(&path, &key, context, false).await?;
    role.verify()?;
    if configuration(project, trusted)? != key.configuration {
        return Err("OpenCode configuration changed during discovery".into());
    }
    Ok(models)
}

#[cfg(test)]
mod startup_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    // Protects: ConfigStamp detects fresh same-size content writes (racily-clean
    // window), file additions, deletions and env changes, while matching the
    // exact digest produced by configuration().
    #[test]
    fn configuration_stamp_tracks_digest_and_rejects_drift() {
        const NAME: &str = "connected_opencode::source::startup_tests::configuration_stamp_tracks_digest_and_rejects_drift";
        if std::env::var_os("DECK2_CONFIG_STAMP_CHILD").is_none() {
            let root = tempfile::tempdir().unwrap();
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", NAME, "--test-threads=1"])
                .env("DECK2_CONFIG_STAMP_CHILD", root.path())
                .env("HOME", root.path())
                .env("XDG_CONFIG_HOME", root.path().join("config"))
                .env("XDG_DATA_HOME", root.path().join("data"))
                .env_remove("OPENCODE_CONFIG_DIR")
                .env_remove("OPENCODE_CONFIG")
                .env_remove("OPENCODE_CONFIG_CONTENT")
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr)
            );
            return;
        }
        let dir = PathBuf::from(std::env::var_os("DECK2_CONFIG_STAMP_CHILD").unwrap());
        let project = dir.join("project");
        let cfg = project.join("opencode.json");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(&cfg, r#"{"a":1}"#).unwrap();
        let project_str = project.to_str().unwrap();

        let (captured, stamp) = capture_configuration(project_str, true).unwrap();
        assert_eq!(captured, configuration(project_str, true).unwrap());
        stamp.verify(project_str, true).unwrap();
        // Model a settled file whose parent permissions change before claim.
        let mut settled = stamp.clone();
        for entry in settled.entries.values_mut() {
            if let StampEntry::File { settled, .. } = entry { *settled = true; }
        }
        std::fs::set_permissions(&project, std::fs::Permissions::from_mode(0o770)).unwrap();
        assert!(settled.verify(project_str, true).is_err());
        std::fs::set_permissions(&project, std::fs::Permissions::from_mode(0o700)).unwrap();

        // Same-size overwrite inside the racily-clean window must be rejected.
        std::fs::write(&cfg, r#"{"a":2}"#).unwrap();
        assert!(stamp.verify(project_str, true).is_err());

        // File addition in a watched directory must be rejected.
        let (_, stamp2) = capture_configuration(project_str, true).unwrap();
        let extra = project.join("opencode.jsonc");
        std::fs::write(&extra, "{}").unwrap();
        assert!(stamp2.verify(project_str, true).is_err());

        // File removal must be rejected.
        let (_, stamp3) = capture_configuration(project_str, true).unwrap();
        std::fs::remove_file(&extra).unwrap();
        assert!(stamp3.verify(project_str, true).is_err());

        // Environment change must be rejected.
        let (_, stamp4) = capture_configuration(project_str, true).unwrap();
        unsafe { std::env::set_var("DECK2_STAMP_TEST_VAR", "changed") };
        assert!(stamp4.verify(project_str, true).is_err());
    }

    // Protects: executable_fingerprint matches raw SHA-256 and fails closed if
    // executable permissions are removed or the file disappears.
    #[test]
    fn executable_fingerprint_matches_digest_and_enforces_mode() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("opencode");
        let body = b"#!/bin/sh\necho 2.6.7\n";
        std::fs::write(&bin, body).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();

        let (id, sha) = executable_fingerprint(&bin).unwrap();
        assert_eq!(sha, digest(body));
        assert_eq!(id, crate::native::executable_identity(&bin).unwrap());

        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(executable_fingerprint(&bin).is_err());
        assert!(executable_fingerprint(&dir.path().join("missing")).is_err());
    }
}

#[cfg(all(test, target_os = "macos"))]
mod storage_tests {
    use super::*;

    // Issue #45: a conversation recorded on an earlier boot must still resume.
    #[test]
    fn issue45_storage_recorded_under_another_device_number_still_matches() {
        let (resolved, _) = storage_location().unwrap();
        assert!(storage_matches(&storage().unwrap()).unwrap());
        for device in ["16777229", "16777230", "16777231"] {
            assert!(storage_matches(&storage_digest(&resolved, device)).unwrap());
        }
        let other = resolved.with_file_name("other.db");
        assert!(!storage_matches(&storage_digest(&other, "16777230")).unwrap());
    }
}
