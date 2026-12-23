//! Read-only native inputs. Digests contain no credential values; no native
//! profile, installation or conversation directory is created or rewritten.
use super::*;
#[path = "context_mode.rs"]
pub(crate) mod context_mode;
use crate::tasks::digest;
use deck2_shared::{AdmissionSnapshot, NativeBinding, NativeRunner, RunnerBinding};
use std::{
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

/// Resolve the native database path and the existing directory that holds it.
fn storage_location() -> Result<(PathBuf, PathBuf), String> {
    let home = std::env::var_os("HOME").ok_or("Native home unavailable")?;
    let path = std::env::var_os("OPENCODE_DB")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(home).join(".local/share"))
                .join("opencode/opencode.db")
        });
    let path = if path.is_absolute() {
        path
    } else {
        return Err("Relative native storage is unsupported".into());
    };
    // The database may not exist until native startup. Bind its canonical parent
    // chain, without binding a database inode that native legitimately replaces.
    let mut parent = path.as_path();
    while !parent.exists() {
        parent = parent.parent().ok_or("Native storage root unavailable")?;
    }
    let resolved = parent
        .canonicalize()
        .map_err(|_| "Native storage cannot be resolved")?
        .join(
            path.strip_prefix(parent)
                .map_err(|_| "Native storage identity invalid")?,
        );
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

pub fn configuration(project: &str, trusted: bool) -> Result<String, String> {
    let mut files = BTreeMap::new();
    let mut total = 0;
    fn capture(
        path: &Path,
        files: &mut BTreeMap<String, String>,
        total: &mut usize,
        depth: u8,
    ) -> Result<(), String> {
        if legacy_path(path) { return Ok(()); }
        if depth > 24 || files.len() > 4096 || *total > 16 * 1024 * 1024 {
            return Err("Native source inspection limit".into());
        }
        let m = match std::fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                files.insert(path.to_string_lossy().into_owned(), "absent".into());
                return Ok(());
            }
            Err(_) => return Err("Native source unavailable".into()),
        };
        if m.is_symlink() {
            if path.read_link().is_ok_and(|target| legacy_path(&target)) { return Ok(()); }
            return Err("Native configuration symlink cannot be attested".into());
        }
        if m.is_dir() {
            files.insert(path.to_string_lossy().into_owned(), "directory".into());
            for e in std::fs::read_dir(path).map_err(|_| "Native source unavailable")? {
                capture(
                    &e.map_err(|_| "Native source unavailable")?.path(),
                    files,
                    total,
                    depth + 1,
                )?;
            }
        } else {
            let text = crate::session_roles::read(path, 1024 * 1024)?;
            *total += text.len();
            files.insert(path.to_string_lossy().into_owned(), digest(text.as_bytes()));
        }
        Ok(())
    }
    let root = root()?;
    if !trusted {
        for name in ["OPENCODE_CONFIG", "OPENCODE_CONFIG_DIR"] {
            if let Some(path) = config_override(name) {
                let path = PathBuf::from(path);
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
    for dir in [root.clone(), global_config()?, home.join(".opencode"), PathBuf::from("/etc/opencode")] {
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
            capture(&dir.join(name), &mut files, &mut total, 0)?;
        }
    }
    if let Some(p) = config_override("OPENCODE_CONFIG") {
        let p = if p.is_absolute() { p } else { Path::new(project).join(p) };
        capture(&p, &mut files, &mut total, 0)?;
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
                        capture(&path.join(item), &mut files, &mut total, 0)?;
                    }
                } else {
                    capture(&path, &mut files, &mut total, 0)?;
                }
            }
            p = dir.parent();
        }
    }
    // Hash the effective environment rather than copying credentials into state.
    // Native may read provider-specific variables with arbitrary names.
    let env = std::env::vars_os()
        .filter(|(k, _)| !matches!(k.to_str(), Some("SHLVL" | "_")))
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                digest(v.as_encoded_bytes()),
            )
        })
        .collect::<BTreeMap<_, _>>();
    Ok(digest(
        serde_json::to_vec(&(project, trusted, files, env))
            .unwrap()
            .as_slice(),
    ))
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
    let executable = digest(&std::fs::read(&path).map_err(|_| "OpenCode executable unavailable")?);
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

pub(crate) async fn probe_v2_version(binary: &Path) -> Result<semver::Version, String> {
    let raw = crate::native::command_probe(binary, &["--version"]).await?;
    let text = std::str::from_utf8(&raw)
        .map_err(|_| format!("Invalid OpenCode version output. {UPGRADE_HINT}"))?;
    require_v2_version(text)
}

pub async fn inventory(project: &str, trusted: bool) -> Result<Vec<Model>, String> {
    let context = context_mode::launch(Path::new(project), trusted, true)?;
    inventory_with_context(project, trusted, &context).await
}

pub(super) async fn inventory_with_context(
    project: &str,
    trusted: bool,
    context: &context_mode::Launch,
) -> Result<Vec<Model>, String> {
    let path = executable()?;
    let role = crate::session_roles::Role::opencode(&root()?, "lead")?;
    let before = configuration(project, trusted)?;
    let _version = probe_v2_version(&path).await?;
    let runtime = tempfile::Builder::new().prefix("d2oc-inventory-").tempdir_in("/tmp")
        .map_err(|_| "OpenCode discovery runtime unavailable")?;
    let mut command = tokio::process::Command::new(path);
    // The default 2.x command auto-starts a persistent background service.
    command.args(["models", "--standalone"]).current_dir(project)
        .env("OPENCODE_DISABLE_AUTOUPDATE", "true").env_remove("CODEX_REMOTE");
    if !trusted {
        command.env("OPENCODE_DISABLE_PROJECT_CONFIG", "true")
            .env("OPENCODE_DISABLE_EXTERNAL_SKILLS", "true");
    }
    if let Ok(raw) = std::env::var("OPENCODE_CONFIG_CONTENT") {
        let mut config = jsonc(&raw)?;
        if remove_legacy_registrations(&mut config) | (context.omit && context_mode::remove_context_mode(&mut config)) {
            command.env("OPENCODE_CONFIG_CONTENT", config.to_string());
        }
    }
    isolate_legacy_profile(&mut command, runtime.path(), Path::new(project), trusted, context.omit)?;
    let out = crate::native::read_command_probe(command, true, false).await?;
    role.verify()?;
    if configuration(project, trusted)? != before {
        return Err("OpenCode configuration changed during discovery".into());
    }
    parse_models(std::str::from_utf8(&out).map_err(|_| "Native model output invalid")?)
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
