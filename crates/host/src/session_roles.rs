//! Packaged Deck role content delivered through supported session interfaces.
//! Native profiles never supply Deck role/plugin authority.
use crate::tasks::digest;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs::OpenOptions,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
pub(crate) const CONFIG_CHANGED: &str = "Native execution configuration changed during the turn";

pub(crate) fn lead_instructions(body: &str, contract: &deck2_shared::SessionContract) -> String {
    use std::fmt::Write as _;

    let mut instructions = format!("{body}\n\n{}\n\n", crate::session_contract::POLICY);
    let mut members = crate::session_contract::configured_member_ids(contract).peekable();
    if members.peek().is_none() {
        instructions.push_str("No members are assigned for new tasks.");
        return instructions;
    }
    instructions.push_str("## Configured members for new tasks\n");
    for id in members {
        let assignment = &contract.members[id];
        let purpose = match id {
            "investigate" => "Find causes, including unclear readiness failures, and trace unfamiliar behavior",
            "architect" => "Resolve contracts, design choices, and sequencing",
            "apply-fast" => "Implement work with a known project pattern and repair identified readiness issues",
            "apply-deep" => "Implement complex systems or algorithms",
            "quality" => "Review an existing candidate independently",
            _ => unreachable!("configured member IDs are canonical specialist roles"),
        };
        let runner_model = serde_json::json!(format!(
            "{}/{}",
            assignment.runner_id, assignment.model_id
        ));
        writeln!(instructions, "- {id} ({runner_model}) — {purpose}").unwrap();
    }
    instructions
}

#[derive(Clone)]
pub struct Role {
    pub instructions: String,
    pub sandbox: Option<String>,
    pub hooks: Vec<(String, String)>,
    files: BTreeMap<PathBuf, String>,
    project: Option<PathBuf>,
    catalog_policy: Option<BTreeMap<&'static str, String>>,
    pub fallback: bool,
    pub model: Option<String>,
    pub effort: Option<String>,
}
pub(crate) fn read(path: &Path, max: u64) -> Result<String, String> {
    for parent in path.ancestors().skip(1) {
        let m = std::fs::symlink_metadata(parent).map_err(|_| "Native role parent unavailable")?;
        if !m.is_dir()
            || (m.mode() & 0o022 != 0 && !(m.uid() == 0 && m.mode() & 0o1000 != 0))
            || (m.uid() != 0 && m.uid() != unsafe { libc::geteuid() })
        {
            return Err("Unsafe native role parent".into());
        }
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| "Native role file unavailable")?;
    let before = file
        .metadata()
        .map_err(|_| "Native role identity unavailable")?;
    if !before.is_file()
        || before.len() > max
        || before.mode() & 0o022 != 0
        || before.uid() != unsafe { libc::geteuid() }
    {
        return Err("Unsafe native role file".into());
    }
    let mut body = String::new();
    let mut file = file;
    (&mut file)
        .take(max + 1)
        .read_to_string(&mut body)
        .map_err(|_| "Native role is not bounded UTF-8")?;
    let after = file.metadata().map_err(|_| "Native role changed")?;
    let current = std::fs::symlink_metadata(path).map_err(|_| "Native role replaced")?;
    if body.len() as u64 != before.len()
        || before.ino() != current.ino()
        || before.dev() != current.dev()
        || before.mtime_nsec() != after.mtime_nsec()
        || before.ctime_nsec() != after.ctime_nsec()
        || before.mtime() != after.mtime()
        || before.ctime() != after.ctime()
    {
        return Err("Native role changed during capture".into());
    }
    Ok(body)
}
// Registration makes a plugin catalog discoverable. The plugins table separately
// selects executable plugins. Keep referenced catalogs (including profiles) bound.
fn catalog_policy(body: &str) -> Option<BTreeMap<&'static str, String>> {
    scoped_policy(body, None)
}

fn scoped_policy(body: &str, project: Option<&Path>) -> Option<BTreeMap<&'static str, String>> {
    fn references_catalog(value: &toml::Value, suffix: &str) -> bool {
        match value {
            toml::Value::Table(table) => table
                .iter()
                .any(|(key, v)| key.ends_with(suffix) || references_catalog(v, suffix)),
            toml::Value::Array(values) => values.iter().any(|v| references_catalog(v, suffix)),
            toml::Value::String(s) => s.ends_with(suffix),
            _ => false,
        }
    }

    let mut config: toml::Value = toml::from_str(body).ok()?;
    let table = config.as_table_mut()?;
    // Per-turn guards include trust for this project and its ancestors.
    // The shared catalog fingerprint has no project-specific authority.
    if let Some(project) = project {
        if let Some(entries) = table.get_mut("projects").and_then(toml::Value::as_table_mut) {
            entries.retain(|path, _| project.starts_with(Path::new(path)));
            if entries.is_empty() {
                table.remove("projects");
            }
        }
    } else {
        table.remove("projects");
    }
    for runtime in ["tui", "notice"] {
        table.remove(runtime);
    }
    // Connected execution pins the resolved assignment at turn/start.
    // Keep these defaults in the full launch key, outside the active fence.
    for key in ["model", "model_reasoning_effort"] {
        if table.get(key).is_some_and(toml::Value::is_str) {
            table.remove(key);
        }
    }
    if let Some(toml::Value::Table(hooks)) = table.get_mut("hooks") {
        hooks.remove("state");
        if hooks.is_empty() {
            table.remove("hooks");
        }
    }
    if let Some(catalogs) = config.as_table_mut()?.remove("marketplaces") {
        let mut catalogs = catalogs.as_table()?.clone();
        catalogs.retain(|name, _| references_catalog(&config, &format!("@{name}")));
        if !catalogs.is_empty() {
            config
                .as_table_mut()?
                .insert("marketplaces".into(), toml::Value::Table(catalogs));
        }
    }
    // Persist only fixed category names in diagnostics. Never include a
    // user-controlled table key, command, endpoint, credential or value.
    let mut sections = BTreeMap::<_, BTreeMap<_, _>>::new();
    for (key, value) in config.as_table()? {
        let section = match key.as_str() {
            "sandbox_mode" | "sandbox_workspace_write" | "permissions" | "approval_policy" | "approvals_reviewer" => "permissions",
            "projects" => "trust",
            "features" => "features",
            "model_provider" | "model_providers" | "forced_login_method" | "cli_auth_credentials_store" => "provider",
            "mcp_servers" => "mcp",
            "hooks" => "hooks",
            "plugins" | "marketplaces" => "plugins",
            _ => "other",
        };
        sections.entry(section).or_default().insert(key, value);
    }
    Some(sections.into_iter().map(|(k,v)| (k,digest(format!("{v:?}").as_bytes()))).collect())
}

pub(crate) fn codex_policy_key(path: &Path) -> Result<String, String> {
    let body = match std::fs::symlink_metadata(path) {
        Ok(_) => read(path, 1024 * 1024)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => return Err("Native configuration unavailable".into()),
    };
    Ok(catalog_policy(&body).map(|policy| digest(format!("{policy:?}").as_bytes()))
        .unwrap_or_else(|| digest(body.as_bytes())))
}
impl Role {
    pub fn load(member: &str) -> Result<Self, String> {
        let root = std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".codex")))
            .ok_or("Native home unavailable")?;
        Self::at(&root, member)
    }
    pub(crate) fn packaged_instructions(member: &str) -> Result<String, String> {
        if !crate::session_contract::MEMBERS.contains(&member) {
            return Err("Unknown canonical role".into());
        }
        static PACKAGED: std::sync::OnceLock<Result<Value, String>> = std::sync::OnceLock::new();
        let roles = PACKAGED
            .get_or_init(|| {
                serde_json::from_str(include_str!("../assets/session-roles.json"))
                    .map_err(|_| "Invalid packaged canonical roles".into())
            })
            .as_ref()
            .map_err(Clone::clone)?;
        let mut instructions = roles[member]["agentBody"]
            .as_str()
            .ok_or("Canonical role missing")?
            .to_owned();
        instructions.push_str("\n\n");
        instructions.push_str(crate::session_skills::GUIDANCE);
        Ok(instructions)
    }

    pub fn at(root: &Path, member: &str) -> Result<Self, String> {
        Self::from_project_config(root, member, None)
    }
    pub fn at_project(root: &Path, member: &str, project: &Path) -> Result<Self, String> {
        Self::from_project_config(root, member, Some(project.to_owned()))
    }
    fn from_project_config(root: &Path, member: &str, project: Option<PathBuf>) -> Result<Self, String> {
        let instructions = Self::packaged_instructions(member)?;
        let config = root.join("config.toml");
        let mut files = BTreeMap::new();
        let body = match std::fs::symlink_metadata(&config) {
            Ok(_) => Some(read(&config, 1024 * 1024)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return Err("Native configuration unavailable".into()),
        };
        files.insert(
            config,
            body.as_ref()
                .map_or_else(|| "absent".into(), |s| digest(s.as_bytes())),
        );
        let catalog_policy = scoped_policy(body.as_deref().unwrap_or(""), project.as_deref());
        Ok(Self {
            project,
            instructions,
            sandbox: matches!(member, "investigate" | "quality").then(|| "read-only".into()),
            hooks: vec![],
            files,
            catalog_policy,
            fallback: true,
            model: None,
            effort: None,
        })
    }
    pub fn opencode(root: &Path, member: &str) -> Result<Self, String> {
        let mut role = Self::at(root, member)?;
        role.catalog_policy = None;
        Ok(role)
    }
    pub fn verify(&self) -> Result<(), String> {
        for (path, hash) in &self.files {
            let body = match std::fs::symlink_metadata(path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && hash == "absent" => continue,
                Ok(_) => read(path, 1024 * 1024)?,
                _ => return Err("Native configuration unavailable during execution".into()),
            };
            if digest(body.as_bytes()) == *hash {
                continue;
            }
            if let (Some(before), Some(after)) = (&self.catalog_policy, scoped_policy(&body, self.project.as_deref())) {
                if before == &after {
                    continue;
                }
                let changed = before.keys().chain(after.keys())
                    .filter(|k| before.get(*k) != after.get(*k))
                    .copied().collect::<std::collections::BTreeSet<_>>()
                    .into_iter().collect::<Vec<_>>().join(",");
                return Err(format!("{CONFIG_CHANGED} [configuration={changed}]"));
            }
            return Err(format!("{CONFIG_CHANGED} [configuration=unclassified]"));
        }
        Ok(())
    }
    pub fn identity(&self) -> String {
        digest(
            serde_json::to_string(&(
                &self.instructions,
                &self.sandbox,
                &self.hooks,
                &self.model,
                &self.effort,
                &self.files,
            ))
            .unwrap_or_default()
            .as_bytes(),
        )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn health2_trust_is_scoped_to_the_current_project_and_ancestors() {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join("config.toml");
        let base = "[projects.'/repo']\ntrust_level = 'trusted'\n";
        std::fs::write(&config, base).unwrap();
        let role = super::Role::at_project(home.path(), "lead", std::path::Path::new("/repo/sub")).unwrap();
        std::fs::write(&config, format!("{base}[projects.'/repo2']\ntrust_level = 'untrusted'")).unwrap();
        role.verify().unwrap();
        std::fs::write(&config, base.replace("trusted","untrusted")).unwrap();
        assert!(role.verify().unwrap_err().contains("configuration=trust"));
    }

    #[test]
    fn lead_assembles_one_routing_and_intake_section() {
        let instructions = super::Role::packaged_instructions("lead").unwrap();
        for heading in ["## Route selection", "## Communication"] {
            assert_eq!(
                instructions.lines().filter(|line| *line == heading).count(),
                1
            );
        }
    }

    // Protects the prompt budget and keeps specialist trigger IDs loadable.
    #[test]
    fn packaged_role_prompts_are_bounded_and_reference_available_skills() {
        for &member in crate::session_contract::MEMBERS {
            let instructions = super::Role::packaged_instructions(member).unwrap();
            assert!(
                instructions.len() <= 24 * 1024,
                "{member} prompt exceeded its budget"
            );
            if member == "lead" {
                continue;
            }
            let (_, triggers) = instructions.split_once("## Skill triggers\n").unwrap();
            let (triggers, _) = triggers.split_once("\n## ").unwrap();
            let ids: Vec<_> = triggers.split('`').skip(1).step_by(2).collect();
            assert!((1..=8).contains(&ids.len()), "{member} trigger count");
            for id in ids {
                crate::session_skills::call("deck_skill_load", &serde_json::json!({"skill":id}))
                    .unwrap_or_else(|error| panic!("{member} references {id}: {error}"));
            }
        }
    }

    // Plug-and-play: arbitrary legacy materialization must neither become
    // executable authority nor block packaged Deck content in a clean profile.
    #[test]
    fn packaged_roles_ignore_global_deck_materialization() {
        let d = tempfile::tempdir().unwrap();
        let clean = super::Role::at(d.path(), "lead").unwrap();
        std::fs::create_dir(d.path().join("deck")).unwrap();
        std::fs::write(d.path().join("deck/manifest.json"), "broken legacy receipt").unwrap();
        let with_legacy = super::Role::at(d.path(), "lead").unwrap();
        assert_eq!(clean.identity(), with_legacy.identity());
        assert!(with_legacy.hooks.is_empty());
        std::fs::write(d.path().join("config.toml"), "sandbox_mode = 'read-only'").unwrap();
        assert!(
            with_legacy.verify().is_err(),
            "Native policy changes still revoke held preparation"
        );
        assert_ne!(
            super::Role::at(d.path(), "lead").unwrap().identity(),
            super::Role::opencode(d.path(), "quality")
                .unwrap()
                .identity()
        );
        assert_eq!(
            std::fs::read_to_string(d.path().join("deck/manifest.json")).unwrap(),
            "broken legacy receipt"
        );
    }
    #[test]
    fn pinned_turn_survives_defaults_but_not_scope_or_permission_changes() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("config.toml");
        let initial = "model = 'old'\nmodel_reasoning_effort = 'medium'\nsandbox_mode = 'read-only'\n";
        std::fs::write(&path, initial).unwrap();
        let role = super::Role::at(home.path(), "apply-deep").unwrap();
        let fence = super::codex_policy_key(&path).unwrap();
        let next = initial.replace("old", "new").replace("medium", "high");
        std::fs::write(&path, &next).unwrap();
        role.verify().unwrap();
        assert_eq!(super::codex_policy_key(&path).unwrap(), fence);
        assert_ne!(role.identity(), super::Role::at(home.path(), "apply-deep").unwrap().identity());
        for change in ["approval_policy='never'", "[features]\nshell_tool=false", "[mcp_servers.other]\ncommand='sensitive-command'", "model_provider='external'", "[plugins.'tool@market']\nenabled=true"] {
            std::fs::write(&path, format!("{next}{change}\n")).unwrap();
            let error = role.verify().unwrap_err();
            assert!(!error.contains("sensitive-command"));
        }
        std::fs::write(&path,next.replace("read-only","danger-full-access")).unwrap();
        assert!(role.verify().is_err());
    }
    #[test]
    fn registering_an_unused_catalog_preserves_running_roles() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("config.toml");
        let base = "approval_policy = 'on-request'\n";
        std::fs::write(&path, base).unwrap();
        let lead = super::Role::at(home.path(), "lead").unwrap();
        let member = super::Role::at(home.path(), "apply-fast").unwrap();
        let registered = format!("{base}[marketplaces.tools]\nsource = '/catalog'\n");
        std::fs::write(&path, &registered).unwrap();
        lead.verify().unwrap();
        member.verify().unwrap();
        let active = format!("{registered}[plugins.'sample@tools']\nenabled = true\n");
        std::fs::write(&path, &active).unwrap();
        assert!(lead.verify().is_err());
        let selected = super::Role::at(home.path(), "lead").unwrap();
        std::fs::write(&path, active.replace("/catalog", "/different")).unwrap();
        assert!(selected.verify().is_err());
    }

    // Codex records trust for a project the first time it opens a thread
    // there, mid-attempt. That bookkeeping must never fail the turn.
    #[test]
    fn codex_runtime_bookkeeping_preserves_running_roles() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("config.toml");
        let base = "approval_policy = 'on-request'\n[projects.'/a']\ntrust_level = 'trusted'\n";
        std::fs::write(&path, base).unwrap();
        let lead = super::Role::at(home.path(), "lead").unwrap();
        let key = super::codex_policy_key(&path).unwrap();
        let written = format!(
            "{base}[projects.'/new']\ntrust_level = 'trusted'\n[tui.model_availability_nux]\nseen = 1\n\
             [notice]\nhide = true\n[hooks.state.'x:stop:0:0']\ntrusted_hash = 'h'\n"
        );
        std::fs::write(&path, &written).unwrap();
        lead.verify().unwrap();
        assert_eq!(super::codex_policy_key(&path).unwrap(), key);
        std::fs::write(&path, format!("{written}[mcp_servers.extra]\ncommand = 'x'\n")).unwrap();
        assert!(lead.verify().is_err(), "Native MCP changes still revoke the attempt");
    }
    #[test]
    fn parses_native_role_toml_without_executing_it() {
        let raw = "name = 'deck-lead'\ndeveloper_instructions = 'Canonical role'\nsandbox_mode = 'read-only'\n";
        let parsed: Result<toml::Value, _> = toml::from_str(raw);
        assert!(parsed.is_ok(), "{}", parsed.unwrap_err().message());
    }
    #[test]
    #[ignore = "explicit read-only native role qualification"]
    fn selected_native_role_parser_diagnostic() {
        let root = std::env::var_os("CODEX_HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join(".codex")
            });
        let raw = super::read(&root.join("agents/deck-lead.toml"), 1024 * 1024).unwrap();
        let parsed: Result<toml::Value, _> = toml::from_str(&raw);
        if let Err(error) = parsed {
            panic!(
                "Native parser category: {}; byte span: {:?}",
                error.message(),
                error.span()
            );
        }
        let role = super::Role::at(&root, "lead").unwrap();
        role.verify().unwrap();
        println!(
            "Native role snapshot: fallback={}, hooks={}, files={}",
            role.fallback,
            role.hooks.len(),
            role.files.len()
        );
    }
}
