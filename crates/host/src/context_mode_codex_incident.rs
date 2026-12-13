use super::{
    Bundle, FsPath, MARKET, Value, bundle_cache, cache_script_version, context_name, json,
    server_script,
};
use std::path::PathBuf;

const MATCHER: &str = "^(Bash|apply_patch|mcp__context_mode__ctx_.*)$";
const PROJECTION: &str = "# Deck Context Mode projection v1 ";

pub(super) fn codex_events() -> [(&'static str, Option<&'static str>); 4] {
    [
        ("SessionStart", None),
        ("UserPromptSubmit", None),
        ("PreToolUse", Some(MATCHER)),
        ("PostToolUse", Some(MATCHER)),
    ]
}

fn hook_group(command: &str, matcher: Option<&str>) -> Value {
    let mut group = json!({"hooks":[{"type":"command","command":command,"timeout":5}]});
    if let Some(matcher) = matcher {
        group["matcher"] = json!(matcher);
    }
    group
}

pub(super) fn native_hooks(hooks: &Value) -> bool {
    let command = r#"node "${PLUGIN_ROOT}/hook.mjs" --agent codex"#;
    hooks["hooks"].as_object().is_some_and(|events| {
        events.len() == codex_events().len()
            && codex_events()
                .into_iter()
                .all(|(event, matcher)| events[event] == json!([hook_group(command, matcher)]))
    })
}

pub(super) fn mentions_hook(command: &str) -> bool {
    context_name(command) || (command.contains("hook.mjs") && command.contains("--agent codex"))
}

pub(super) fn has_hook(hooks: &Value) -> bool {
    hooks.as_object().is_some_and(|events| {
        events
            .values()
            .filter_map(Value::as_array)
            .flatten()
            .any(group_mentions_hook)
    })
}

fn group_mentions_hook(group: &Value) -> bool {
    group["command"].as_str().is_some_and(mentions_hook)
        || group["hooks"].as_array().is_some_and(|hooks| {
            hooks
                .iter()
                .any(|hook| hook["command"].as_str().is_some_and(mentions_hook))
        })
}

#[derive(PartialEq)]
pub(super) struct Incident {
    pub(super) hooks: Value,
    pub(super) obsolete: PathBuf,
    direct: Value,
}

impl Incident {
    pub(super) fn detect(
        root: &FsPath,
        server: &Value,
        hooks: &Value,
        bundle: &Bundle,
    ) -> Option<Self> {
        let version = generated_server_version(root, server)?;
        let obsolete = bundle_cache(root).join(version.to_string());
        if version >= bundle.version {
            return None;
        }
        let command = server["command"].as_str()?;
        let hook = obsolete.join("hook.mjs");
        let hook = hook.to_str().filter(|path| safe_shell_path(path))?;
        let command = format!("\"{command}\" \"{hook}\" --agent codex");
        let mut hooks = hooks.clone();
        let events = hooks.get_mut("hooks")?.as_object_mut()?;
        let mut removed = 0;
        for (event, groups) in events {
            let groups = groups.as_array_mut()?;
            let mut kept = Vec::with_capacity(groups.len());
            let mut found = false;
            for group in std::mem::take(groups) {
                // Codex keys trust by event and position. Never move a later
                // group, even if its command would remain byte-identical.
                if found {
                    return None;
                }
                if !group_mentions_hook(&group) {
                    kept.push(group);
                    continue;
                }
                let (_, matcher) = codex_events()
                    .into_iter()
                    .find(|(name, _)| *name == event)?;
                if group != hook_group(&command, matcher) {
                    return None;
                }
                found = true;
                removed += 1;
            }
            *groups = kept;
        }
        if removed != codex_events().len() {
            return None;
        }
        Some(Self {
            hooks,
            obsolete,
            direct: server.clone(),
        })
    }
}

fn generated_server_version(root: &FsPath, server: &Value) -> Option<semver::Version> {
    let command = server["command"].as_str()?;
    if !FsPath::new(command).is_absolute() || !safe_shell_path(command) {
        return None;
    }
    let script = server_script(server)?;
    let cache = bundle_cache(root);
    let version = cache_script_version(&script, &cache, "server.mjs")?;
    if script != cache.join(version.to_string()).join("server.mjs") {
        return None;
    }
    let mut expected = json!({
        "command": command, "args": [script, "--agent", "codex"],
        "default_tools_approval_mode": "approve", "omit_tools_from": ["deferred"]
    });
    if !server["env"].is_null() {
        expected["env"] = json!({"CODEX_HOME": root.to_str()?});
    }
    (server == &expected).then_some(version)
}

fn projection_marker(server: &Value) -> String {
    use sha2::{Digest, Sha256};
    format!("{PROJECTION}{:x}", Sha256::digest(server.to_string()))
}

// The marker and server are published in the same file exchange. Require
// both the marker and the exact generated shape before following upgrades.
#[derive(PartialEq)]
pub(super) struct Projection {
    pub(super) version: semver::Version,
    marker: String,
}

pub(super) fn projection(root: &FsPath, body: &str, server: &Value) -> Option<Projection> {
    let version = generated_server_version(root, server)?;
    let marker = projection_marker(server);
    let mut markers = body
        .lines()
        .filter(|line| line.trim_start().starts_with(PROJECTION));
    (markers.next()? == marker && markers.next().is_none())
        .then_some(Projection { version, marker })
}

pub(super) fn rebind_server(
    root: &FsPath,
    body: &str,
    mut config: Value,
    bundle: &Bundle,
) -> Result<String, String> {
    let server = &mut config["mcp_servers"][MARKET];
    let old_arg = server["args"][0].to_string();
    let previous_marker = projection_marker(server);
    server["args"][0] = json!(
        bundle_cache(root)
            .join(bundle.version.to_string())
            .join("server.mjs")
    );
    let new_arg = server["args"][0].to_string();
    let marker = projection_marker(server);
    let mut candidate = String::with_capacity(body.len() + marker.len());
    let mut direct = false;
    let mut replaced = false;
    for line in body.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            direct =
                trimmed.split('#').next().unwrap_or("").trim_end() == "[mcp_servers.context-mode]";
        }
        if direct && line.trim_end_matches(['\r', '\n']) == previous_marker {
            continue;
        }
        if direct
            && trimmed
                .split_once('=')
                .is_some_and(|(key, _)| key.trim() == "args")
            && line.matches(&old_arg).count() == 1
        {
            candidate.push_str(&marker);
            candidate.push('\n');
            candidate.push_str(&line.replace(&old_arg, &new_arg));
            replaced = true;
        } else {
            candidate.push_str(line);
        }
    }
    let parsed: Value =
        toml::from_str(&candidate).map_err(|_| "Cannot safely rebind the Codex MCP entry")?;
    if !replaced
        || parsed != config
        || projection(root, &candidate, &parsed["mcp_servers"][MARKET])
            .is_none_or(|projection| projection.version != bundle.version)
    {
        return Err("Codex MCP declaration uses a customized TOML layout. Review its registration before repairing.".into());
    }
    Ok(candidate)
}

fn safe_shell_path(path: &str) -> bool {
    !path.contains(['"', '\\', '$', '`']) && !path.chars().any(char::is_control)
}

// Preserve all bytes outside the two generated tables. Parse both versions
// and compare every unrelated value before allowing publication.
pub(super) fn without_direct_entry(body: &str) -> Result<String, String> {
    let mut original: Value = toml::from_str(body).map_err(|_| "Invalid Codex configuration")?;
    let servers = original["mcp_servers"]
        .as_object_mut()
        .ok_or("Missing Codex MCP settings")?;
    servers
        .remove(MARKET)
        .ok_or("Missing direct Context Mode entry")?;
    if servers.is_empty() {
        original.as_object_mut().unwrap().remove("mcp_servers");
    }
    let mut candidate = String::with_capacity(body.len());
    let mut owned = false;
    for line in body.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            owned = matches!(
                trimmed.split('#').next().unwrap_or("").trim_end(),
                "[mcp_servers.context-mode]" | "[mcp_servers.context-mode.env]"
            );
        }
        if !owned || trimmed.is_empty() || trimmed.starts_with('#') {
            candidate.push_str(line);
        } else if trimmed.contains('#') {
            return Err(
                "Review comments in the obsolete Codex MCP declaration before removing it.".into(),
            );
        }
    }
    let parsed: Value =
        toml::from_str(&candidate).map_err(|_| "Cannot safely edit Codex MCP settings")?;
    if parsed != original {
        return Err("Codex MCP declaration uses a customized TOML layout. Review its registration before repairing.".into());
    }
    Ok(candidate)
}

// JSON syntax permits repeated keys. Codex and Deck must never disagree
// about the declaration being identified or the entry to retain.
pub(super) fn parse_json(body: &str) -> Result<Value, serde_json::Error> {
    use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
    use std::fmt;

    struct Unique(Value);

    impl<'de> Deserialize<'de> for Unique {
        fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
            input.deserialize_any(UniqueVisitor)
        }
    }

    struct UniqueVisitor;

    impl<'de> Visitor<'de> for UniqueVisitor {
        type Value = Unique;

        fn expecting(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
            output.write_str("JSON without duplicate keys")
        }

        fn visit_map<M: MapAccess<'de>>(self, mut entries: M) -> Result<Unique, M::Error> {
            let mut map = serde_json::Map::new();
            while let Some((key, Unique(value))) = entries.next_entry::<String, Unique>()? {
                if map.insert(key, value).is_some() {
                    return Err(de::Error::custom("Duplicate Codex JSON key"));
                }
            }
            Ok(Unique(Value::Object(map)))
        }

        fn visit_seq<S: SeqAccess<'de>>(self, mut entries: S) -> Result<Unique, S::Error> {
            let mut list = Vec::new();
            while let Some(Unique(value)) = entries.next_element()? {
                list.push(value);
            }
            Ok(Unique(Value::Array(list)))
        }

        fn visit_unit<E: de::Error>(self) -> Result<Unique, E> {
            Ok(Unique(Value::Null))
        }

        fn visit_bool<E: de::Error>(self, value: bool) -> Result<Unique, E> {
            Ok(Unique(value.into()))
        }

        fn visit_i64<E: de::Error>(self, value: i64) -> Result<Unique, E> {
            Ok(Unique(value.into()))
        }

        fn visit_u64<E: de::Error>(self, value: u64) -> Result<Unique, E> {
            Ok(Unique(value.into()))
        }

        fn visit_f64<E: de::Error>(self, value: f64) -> Result<Unique, E> {
            Ok(Unique(value.into()))
        }

        fn visit_str<E: de::Error>(self, value: &str) -> Result<Unique, E> {
            Ok(Unique(value.into()))
        }
    }

    serde_json::from_str::<Unique>(body).map(|value| value.0)
}
