//! Read-only discovery and the exact, fingerprinted reclamation inventory.
use crate::platform::{SUN_PATH_MAX, fs as platform};
use super::{
    Continuation, NativeCodex, Sources,
    fs::{self as safe, Stamp},
    import::{Binding, read_event, read_report, reconcile, session_project},
    runners,
};
use crate::{Store, history::migration_input as input};
use deck2_shared::ProjectBinding;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io,
    os::unix::{
        ffi::OsStrExt,
    },
    path::{Path, PathBuf},
};

const MAX_ENTRIES: usize = 150_000;
pub(super) const ADOPTED: &[&str] = &[
    "original-history.db",
    "original-history.db-wal",
    "original-history.db-shm",
    "original-history.db-journal",
];
const WEB: &[&str] = &[
    "devices.json",
    "push.json",
    "push-attention.json",
    "push-attention.sqlite",
    "lead-replies.json",
    "lead-replies.sqlite",
];
const MODEL: &str = "dictation/models/ggml-large-v3-turbo-q5_0.bin";

#[derive(Clone)]
pub(super) struct Environment {
    pub home: PathBuf,
    pub pi: PathBuf,
    pub sources: Sources,
    pub destination: PathBuf,
    pub runners: runners::Locations,
    pub managed: PathBuf,
}

fn absolute(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

impl Environment {
    pub fn discover(destination: PathBuf, managed: PathBuf, binary: &Path) -> Result<Self, String> {
        let home = absolute("HOME").ok_or("Home directory unavailable")?;
        let config = absolute("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
        let codex = absolute("CODEX_HOME").unwrap_or_else(|| home.join(".codex"));
        let executable = if binary.is_absolute() {
            Some(binary.to_path_buf())
        } else {
            std::env::var_os("PATH").and_then(|paths| {
                std::env::split_paths(&paths)
                    .map(|dir| dir.join(binary))
                    .find(|p| p.is_absolute() && p.is_file())
            })
        };
        let legacy = |name, fallback| {
            absolute(name)
                .unwrap_or_else(|| home.join(fallback))
                .join("deck")
        };
        Ok(Self {
            home: home.clone(),
            pi: crate::standalone_skills::pi_directory(&home),
            sources: Sources {
                state: legacy("XDG_STATE_HOME", ".local/state"),
                config: Some(config.join("deck")),
                data: Some(legacy("XDG_DATA_HOME", ".local/share")),
                cache: Some(legacy("XDG_CACHE_HOME", ".cache")),
                artifact_store: Some(managed.clone()),
                native_codex: executable
                    .filter(|p| p.file_name().is_some_and(|n| n == "codex"))
                    .map(|executable| NativeCodex {
                        executable,
                        storage: codex.clone(),
                    }),
                override_defaults: false,
            },
            destination,
            managed,
            runners: runners::Locations {
                codex,
                claude: absolute("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home.join(".claude")),
                claude_json: home.join(".claude.json"),
                gemini: home.join(".gemini"),
                opencode_config: absolute("OPENCODE_CONFIG"),
                opencode_dirs: absolute("OPENCODE_CONFIG_DIR")
                    .into_iter()
                    .chain([config.join("opencode")])
                    .collect(),
            },
        })
    }
    pub fn roots(&self) -> Vec<PathBuf> {
        [&self.sources.state]
            .into_iter()
            .chain(self.sources.config.iter())
            .chain(self.sources.data.iter())
            .chain(self.sources.cache.iter())
            .cloned()
            .collect()
    }
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Summary {
    pub projects: usize,
    pub sessions: SessionCounts,
    pub attachments: usize,
    pub dictation_model: bool,
    pub host_defaults: usize,
    pub push: bool,
    pub push_subscriptions: usize,
    pub devices: usize,
}
#[derive(Default, Serialize)]
pub(super) struct SessionCounts {
    pub native: usize,
    pub history_recap: usize,
    pub read_only_missing_project: usize,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Kind {
    File,
    Directory,
    Socket,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Deletion {
    pub path: PathBuf,
    pub root: PathBuf,
    pub kind: Kind,
    pub(super) stamp: Stamp,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Retained {
    pub path: PathBuf,
    pub reason: String,
}
#[derive(Debug, Serialize)]
pub(super) struct UnreadableSession {
    pub id: String,
    pub reason: String,
}

pub(super) struct Preview {
    pub revision: String,
    pub detected: bool,
    pub summary: Summary,
    pub runners: Vec<runners::Candidate>,
    pub runner_edits: Vec<runners::Edit>,
    pub design_removals: Vec<crate::standalone_skills::DesignRemoval>,
    pub directories: BTreeMap<PathBuf, Stamp>,
    pub deletions: Vec<Deletion>,
    pub reclaimable_bytes: u64,
    pub warnings: Vec<String>,
    pub blockers: Vec<String>,
    pub unreadable_sessions: Vec<UnreadableSession>,
    pub retained: Vec<Retained>,
}

fn overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

pub(super) fn active(state: &Path) -> bool {
    let daemon = state.join("daemon");
    let socket = daemon.join("daemon.sock");
    if let Ok(dir) = safe::directory(&daemon) {
        if [
            "daemon.lock.gate",
            "runner-mutation.json",
            "runner-mutation.json.gate",
        ]
        .into_iter()
        .any(|name| platform::child_path(&dir, name).and_then(fs::symlink_metadata).is_ok())
        {
            return true;
        }
        for name in ["daemon.lock", "daemon.json"] {
            match platform::child_path(&dir, name).and_then(fs::symlink_metadata) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(_) => return true,
                Ok(_) => {}
            }
            let pid = crate::web_identity::value(&dir, name)
                .ok()
                .and_then(|v| v["pid"].as_u64())
                .and_then(|pid| i32::try_from(pid).ok())
                .filter(|pid| *pid > 0);
            if !pid.is_some_and(|pid| {
                (unsafe { libc::kill(pid, 0) }) < 0
                    && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
            }) {
                return true;
            }
        }
    }
    let socket = if socket.as_os_str().as_bytes().len() >= SUN_PATH_MAX {
        PathBuf::from(format!("/tmp/deck-{}/daemon.sock", unsafe {
            libc::geteuid()
        }))
    } else {
        socket
    };
    if socket.symlink_metadata().is_ok() {
        return platform::unix_socket_registered(&socket);
    }
    // Older installations may reserve a top-level lock. Unknown ownership
    // fails closed without acquiring or rewriting it.
    state.join("daemon.lock").symlink_metadata().is_ok()
}

#[derive(Default)]
struct History {
    projects: BTreeSet<PathBuf>,
    sessions: BTreeSet<String>,
    unreadable_sessions: BTreeMap<String, String>,
    assets: BTreeSet<PathBuf>,
}

fn load_history(
    env: &Environment,
    roots: &[(&Path, File)],
    summary: &mut Summary,
    blockers: &mut Vec<String>,
) -> Result<History, String> {
    let reader = input::reader(env.sources.state.clone());
    let live_exists = roots.iter().any(|(path, _)| *path == env.sources.state);
    let adopted = input::adopted_db(&env.destination)
        .map_err(|_| "Invalid or unsafe adopted history database")?;
    let identity = crate::tasks::digest(env.sources.state.as_os_str().as_bytes());
    let archived = adopted
        .as_ref()
        .map(|db| input::adopted_ids(db, &identity))
        .transpose()
        .map_err(|_| "Adopted history does not match the discovered Deck 1 source")?
        .unwrap_or_default()
        .into_iter()
        .collect::<BTreeSet<_>>();
    let live = if live_exists {
        input::session_ids(&reader)
            .map_err(|_| "Invalid or unsafe Deck 1 session directory")?
            .into_iter()
            .collect::<BTreeSet<_>>()
    } else {
        BTreeSet::new()
    };
    let mut history = History::default();
    let catalogs = [
        live_exists.then(|| reader.catalog()).transpose(),
        adopted
            .as_ref()
            .map(|db| db.optional_catalog())
            .transpose()
            .map(Option::flatten),
    ];
    for catalog in catalogs {
        let Some(catalog) = catalog.map_err(|_| "Deck 1 project catalog is invalid")? else {
            continue;
        };
        for issue in catalog["issues"].as_array().into_iter().flatten() {
            if let Some(id) = issue["sessionId"].as_str()
                && (live.contains(id) || archived.contains(id))
            {
                history.unreadable_sessions.insert(
                    id.into(),
                    issue["message"]
                        .as_str()
                        .unwrap_or("Invalid Deck 1 session metadata")
                        .into(),
                );
            } else {
                blockers.push("The Deck 1 project catalog has an unresolved issue".into());
            }
        }
        for project in catalog["projects"].as_array().into_iter().flatten() {
            if let Some(path) = project["path"].as_str() {
                history.projects.insert(path.into());
            }
        }
    }
    for id in live.union(&archived) {
        if history.unreadable_sessions.contains_key(id) {
            continue;
        }
        let result = (|| {
            let logs = live
                .contains(id)
                .then(|| input::SessionInput::logs(&reader, id))
                .transpose()?;
            let old = archived
                .contains(id)
                .then(|| input::SessionInput::adopted(adopted.as_ref().unwrap(), id))
                .transpose()?;
            let chosen = reconcile(logs, old)?;
            let (metadata, session_summary, _, count, tail) = chosen.head()?;
            if let Some(issue) = tail {
                return Err(issue.to_owned());
            }
            let root = session_project(id, &metadata, &session_summary)?;
            history.projects.insert(root.into());
            let mut binding = Binding::default();
            let mut recovery = input::PassiveRecovery::default();
            let mut images = BTreeMap::new();
            let mut reports = BTreeSet::new();
            let mut assets = BTreeSet::new();
            for seq in 1..=count {
                let event = read_event(&chosen.raw(seq)?, id, seq)?;
                binding.observe(&event);
                recovery.observe(&event)?;
                let data = &event["data"];
                for reference in data["attachments"].as_array().into_iter().flatten() {
                    let image = reference["attachmentId"].as_str().unwrap_or("");
                    if let Some(previous) = images.insert(image.to_owned(), reference.clone())
                        && &previous != reference
                    {
                        return Err("Conflicting Deck 1 attachment references".into());
                    }
                }
                if !data["reportArtifact"].is_null() {
                    let reference = data["reportArtifact"].to_string();
                    if reports.insert(reference) {
                        let (path, _, _) =
                            read_report(roots, &env.sources.state, &data["reportArtifact"], id)?;
                        assets.insert(path);
                    }
                } else if data["reportArtifactUnavailable"] == true
                    || data["reportArtifactUnavailable"].is_string()
                {
                    return Err("Deck 1 reports this referenced artifact as unavailable".into());
                }
            }
            for (image, reference) in &images {
                input::image(&reader, id, image, reference)
                    .map_err(|reason| format!("Deck 1 attachment could not be read: {reason}"))?;
                for ext in ["json", "image"] {
                    assets.insert(
                        env.sources
                            .state
                            .join("sessions")
                            .join(id)
                            .join("attachments")
                            .join(format!("{image}.{ext}")),
                    );
                }
            }
            chosen.messages(|_, _, _, _| Ok(()))?;
            let project = ProjectBinding {
                id: crate::projects::id(root),
                root: root.into(),
                identity: crate::projects::identity(root).ok(),
            };
            let (_, _, mode) = binding.continuation(
                &env.sources,
                &session_summary,
                &project,
                &recovery.finish(),
            )?;
            summary.attachments += images.len();
            history.assets.extend(assets);
            Ok::<_, String>(mode)
        })();
        match result {
            Ok(mode) => {
                if live.contains(id) {
                    history.sessions.insert(id.clone());
                }
                match mode {
                    Continuation::Native => summary.sessions.native += 1,
                    Continuation::HistoryRecap => summary.sessions.history_recap += 1,
                    Continuation::ReadOnlyMissingProject => {
                        summary.sessions.read_only_missing_project += 1
                    }
                }
            }
            Err(reason) => {
                history.unreadable_sessions.insert(id.clone(), reason);
            }
        }
    }
    summary.projects = history.projects.len();
    Ok(history)
}

fn read_optional(dir: &File, name: &str) -> Result<Option<Value>, String> {
    if input::optional_entry(dir, name)? {
        crate::web_identity::value(dir, name)
            .map(Some)
            .map_err(str::to_owned)
    } else {
        Ok(None)
    }
}

fn config_counts(
    env: &Environment,
    roots: &[(&Path, File)],
    summary: &mut Summary,
) -> Result<(), String> {
    let find = |p: &Path| {
        roots
            .iter()
            .find(|(path, _)| p == *path)
            .map(|(_, file)| file)
    };
    if let Some(dir) = env.sources.config.as_deref().and_then(find)
        && let Some(config) = read_optional(dir, "config.json")?
    {
        if !config.is_object()
            || !(config["crossRunner"].is_object() || config["crossRunner"].is_null())
        {
            return Err("Invalid Deck 1 configuration".into());
        }
        let fields: serde_json::Map<String, Value> =
            ["members", "maxConcurrentTasks", "executionBudget"]
                .into_iter()
                .filter_map(|key| {
                    config["crossRunner"]
                        .get(key)
                        .map(|value| (key.into(), value.clone()))
                })
                .collect();
        summary.host_defaults = fields.len();
        serde_json::from_value::<crate::host_team_defaults::HostTeamDefaults>(Value::Object(
            fields,
        ))
        .map_err(|_| "Invalid typed Deck 1 host defaults")?;
    }
    if let Some(dir) = find(&env.sources.state)
        && input::optional_entry(dir, "web")?
    {
        let web = crate::web_identity::open_at(dir, "web", true)?;
        if let Some(push) = read_optional(&web, "push.json")? {
            summary.push_subscriptions = push["subscriptions"]
                .as_array()
                .ok_or("Invalid Deck 1 push subscriptions")?
                .len();
        }
        for name in &WEB[1..] {
            summary.push |= input::optional_entry(&web, name)?;
        }
        if input::optional_entry(&web, "devices.json")? {
            summary.devices = crate::web_identity::migration_repair_devices(&web)?
                .as_array()
                .map_or(0, Vec::len);
        }
    }
    summary.dictation_model = find(&env.sources.state)
        .is_some_and(|dir| input::source_file(dir, Path::new(MODEL)).is_ok());
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Root {
    State,
    Config,
    Data,
    Cache,
}

fn known(root: Root, relative: &Path, history: &History, path: &Path, directory: bool) -> bool {
    if history.assets.contains(path) && !directory {
        return true;
    }
    if directory
        && (relative.as_os_str().is_empty()
            || history
                .assets
                .range(path.to_path_buf()..)
                .next()
                .is_some_and(|asset| asset.starts_with(path)))
    {
        return true;
    }
    let parts: Vec<_> = relative.iter().filter_map(|name| name.to_str()).collect();
    match (root, parts.as_slice(), directory) {
        (
            Root::State,
            ["projects.json" | "supermemory-sessions.json" | "state.yaml" | "manifest.json"],
            false,
        )
        | (Root::Config, ["config.json" | "manifest.json" | "state.yaml"], false)
        | (Root::State, ["web" | "sessions" | "dictation"], true)
        | (Root::State, ["web", "listener.json"], false)
        | (Root::State, ["dictation", "models" | "tmp"], true)
        | (Root::State, ["dictation", "settings.json"], false) => true,
        (Root::State, [name], false) if name.starts_with("supermemory-runtime.jsonl") => true,
        (Root::Config, [name], false) => {
            ["config.json.bak.", "config.json.before-", "supermemory-"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
        }
        (
            Root::State,
            [
                "daemon" | "backups" | "history" | "interactive-search" | "logs" | "runner-fences"
                | "runner-history" | "runtime" | "secrets" | "workspace-backups",
                ..,
            ],
            _,
        )
        | (
            Root::Data,
            [
                "claude" | "codex" | "pi" | "tools" | "opencode" | "backups",
                ..,
            ],
            _,
        )
        | (
            Root::Cache,
            [
                "backups" | "opencode" | "opencode-model-inventory" | "pi" | "releases",
                ..,
            ],
            _,
        ) => directory || parts.len() > 1,
        (Root::Cache, [name, ..], _) if name.starts_with("release-v") => true,
        (Root::State, ["web", name], false) => {
            WEB.contains(name)
                || ["-wal", "-shm", "-journal"].into_iter().any(|suffix| {
                    name.strip_suffix(suffix)
                        .is_some_and(|base| WEB.contains(&base) && base.ends_with(".sqlite"))
                })
        }
        (Root::State, ["dictation", "models", _], false) => relative == Path::new(MODEL),
        // The confirmed skip covers this session directory. Inventory still
        // excludes unsafe entries, Git directories, and protected paths.
        (Root::State, ["sessions", id], true) | (Root::State, ["sessions", id, _, ..], _)
            if history.unreadable_sessions.contains_key(*id) =>
        {
            true
        }
        (Root::State, ["sessions", id], true)
        | (Root::State, ["sessions", id, "events" | "attachments"], true)
        | (Root::State, ["sessions", id, "session.json"], false) => history.sessions.contains(*id),
        (Root::State, ["sessions", id, "events", filename], false) => {
            history.sessions.contains(*id)
                && filename
                    .as_bytes()
                    .get(..6)
                    .is_some_and(|prefix| prefix.iter().all(u8::is_ascii_digit))
                && filename.len() == 12
                && filename.ends_with(".jsonl")
        }
        _ => false,
    }
}

#[derive(Default)]
struct Inventory {
    seen: BTreeMap<PathBuf, Stamp>,
    dirs: BTreeMap<PathBuf, Stamp>,
    keep: BTreeMap<PathBuf, Retained>,
    remove: BTreeMap<PathBuf, Deletion>,
    count: usize,
}
impl Inventory {
    fn retain(&mut self, path: &Path, reason: &str) {
        let path = PathBuf::from(path.to_string_lossy().replace(char::is_control, "�"));
        self.keep.insert(
            path.clone(),
            Retained {
                path,
                reason: reason.into(),
            },
        );
    }

    fn visit(
        &mut self,
        root: &Path,
        path: &Path,
        entry: (platform::EntryMetadata, Option<File>),
        scope: Root,
        history: &History,
        protected: &[PathBuf],
    ) -> Result<bool, String> {
        self.count += 1;
        if self.count > MAX_ENTRIES || path.strip_prefix(root).unwrap().components().count() > 64 {
            return Err("Deck 1 inventory exceeds scan limits".into());
        }
        let (meta, directory) = entry;
        let stamp = Stamp::of_entry(&meta);
        if protected.iter().any(|target| path.starts_with(target)) {
            self.retain(path, "Protected project, runner or Deck 2 storage");
            return Ok(false);
        }
        let relative = path.strip_prefix(root).unwrap();
        if !path
            .to_str()
            .is_some_and(|s| !s.chars().any(char::is_control))
        {
            self.retain(path, "Unsupported path encoding");
            return Ok(false);
        }
        self.seen.insert(path.to_path_buf(), stamp.clone());
        let kind = if meta.is_dir() {
            Kind::Directory
        } else if meta.is_file() {
            Kind::File
        } else if meta.is_socket() && relative == Path::new("daemon/daemon.sock") {
            Kind::Socket
        } else {
            self.retain(path, "Symlink or unexpected filesystem entry");
            return Ok(false);
        };
        if meta.uid != unsafe { libc::geteuid() } || meta.mode & 0o022 != 0 {
            self.retain(path, "Entry ownership or permissions are unsafe");
            return Ok(false);
        }
        if !known(scope, relative, history, path, kind == Kind::Directory) {
            self.retain(path, "Unrecognized Deck 1 entry");
            return Ok(false);
        }
        if kind == Kind::Directory {
            let fd = directory.ok_or("Cannot inspect Deck 1 directory")?;
            let exists = |name| {
                platform::child_path(&fd, name)
                    .and_then(fs::symlink_metadata)
                    .is_ok()
            };
            if path.file_name().is_some_and(|name| name == ".git")
                || exists(".git")
                || (exists("HEAD")
                    && exists("objects"))
            {
                self.retain(path, "Git project directory");
                return Ok(false);
            }
            self.dirs.insert(path.into(), stamp.clone());
            let mut entries = platform::read_dir_fd(&fd)
                .map_err(|_| "Cannot enumerate Deck 1 directory")?
                .take(MAX_ENTRIES - self.count + 1)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| "Cannot enumerate Deck 1 entry")?;
            if entries.len() > MAX_ENTRIES - self.count {
                return Err("Deck 1 inventory exceeds scan limits".into());
            }
            entries.sort_unstable_by_key(|e| e.file_name());
            let mut empty_after_cleanup = !protected.iter().any(|target| target.starts_with(path));
            for entry in entries {
                let name = entry.file_name();
                let child = path.join(&name);
                match platform::probe_walk(&fd, &name, true) {
                    Ok(entry) => {
                        empty_after_cleanup &=
                            self.visit(root, &child, entry, scope, history, protected)?
                    }
                    Err(_) => {
                        self.retain(&child, "Mount boundary or unavailable entry");
                        empty_after_cleanup = false;
                    }
                }
            }
            if !empty_after_cleanup {
                self.retain(path, "Contains retained paths");
                return Ok(false);
            }
        }
        // Keep recording source stamps for the revision, but never plan to
        // reclaim legacy dictation files or their containing directories.
        if scope == Root::State && relative.starts_with("dictation") {
            self.retain(path, "Legacy dictation data retained for manual review");
            return Ok(false);
        }
        self.remove.insert(
            path.into(),
            Deletion {
                path: path.into(),
                root: root.into(),
                kind,
                stamp,
            },
        );
        Ok(true)
    }
}

pub(super) fn reclaimable(deletions: &[Deletion]) -> u64 {
    let mut inodes = BTreeMap::new();
    for deletion in deletions.iter().filter(|item| item.kind == Kind::File) {
        let count = inodes
            .entry(deletion.stamp.identity())
            .or_insert((0, &deletion.stamp));
        count.0 += 1;
    }
    inodes
        .values()
        .filter(|(count, stamp)| *count == stamp.links)
        .map(|(_, stamp)| stamp.bytes)
        .sum()
}

pub(super) fn protected_from_store(store: &Store) -> Result<Vec<PathBuf>, String> {
    store
        .projects()?
        .into_iter()
        .map(|project| Ok(PathBuf::from(project.root)))
        .collect()
}

pub(super) fn scan(env: &Environment, mut protected: Vec<PathBuf>) -> Result<Preview, String> {
    input::private_root(&env.destination).map_err(|_| "Invalid Deck 2 state directory")?;
    let mut warnings = Vec::new();
    let mut blockers = Vec::new();
    let roots = env.roots();
    let daemon_active = active(&env.sources.state);
    if daemon_active {
        warnings.push("Deck 1 appears to be running or its ownership is uncertain. Stop Deck 1 before migrating.".into());
        blockers.push("Deck 1 daemon must be stopped before migration".into());
    }
    let mut inputs = Vec::new();
    let mut inventory = Inventory::default();
    let mut detected = false;
    for path in &roots {
        if overlap(path, &env.destination)
            || overlap(path, &env.managed)
            || env.runners.protected().any(|runner| overlap(path, runner))
        {
            return Err("Deck 1 discovery overlaps Deck 2 or a runner directory".into());
        }
        match safe::probe(path) {
            Ok(entry) => {
                detected = true;
                match input::source_root(path) {
                    Ok(dir)
                        if Stamp::of(&dir.metadata().map_err(|_| "Source unavailable")?)
                            .identity()
                            == Stamp::of_entry(&entry)
                                .identity() =>
                    {
                        inputs.push((path.as_path(), dir))
                    }
                    _ => blockers.push(format!("Deck 1 source is unsafe: {}", path.display())),
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => {
                detected = true;
                blockers.push(format!(
                    "Deck 1 source is unsafe or mounted: {}",
                    path.display()
                ));
            }
        }
    }
    let mut summary = Summary::default();
    let history = match load_history(env, &inputs, &mut summary, &mut blockers) {
        Ok(history) => history,
        Err(message) => {
            blockers.push(message);
            History::default()
        }
    };
    protected.extend(history.projects.iter().cloned());
    let mut runner_protected = protected.clone();
    runner_protected.extend([env.destination.clone(), env.managed.clone()]);
    let (runners, runner_issues) = runners::scan(&env.runners, &roots, &runner_protected);
    blockers.extend(runner_issues);
    let mut opencode = env.runners.opencode_dirs.clone();
    opencode.push(env.home.join(".config/opencode"));
    let legacy_skill_roots = crate::standalone_skills::legacy_roots(
        &env.home,
        &env.runners.codex,
        &env.runners.claude,
        &opencode,
        &env.pi,
    )
    .into_iter()
    .map(|(_, root)| root)
    .collect::<Vec<_>>();
    runner_protected.extend(roots.iter().cloned());
    let design_removals =
        crate::standalone_skills::design_candidates(&legacy_skill_roots, &runner_protected)?;
    let runner_edits: Vec<_> = runners
        .iter()
        .flat_map(|candidate| candidate.edits().cloned())
        .collect();
    detected |= !runner_edits.is_empty() || !design_removals.is_empty();

    protected.extend([env.destination.clone(), env.managed.clone()]);
    protected.extend(env.runners.protected().map(Path::to_path_buf));
    for (root, scope) in [
        Some((&env.sources.state, Root::State)),
        env.sources.config.as_ref().map(|p| (p, Root::Config)),
        env.sources.data.as_ref().map(|p| (p, Root::Data)),
        env.sources.cache.as_ref().map(|p| (p, Root::Cache)),
    ]
    .into_iter()
    .flatten()
    {
        if inputs.iter().any(|(path, _)| *path == root) {
            let entry =
                safe::probe_walk(root).map_err(|_| "Source changed during scan")?;
            inventory.visit(root, root, entry, scope, &history, &protected)?;
        }
    }
    let dest = input::private_root(&env.destination)?;
    for name in ADOPTED {
        match platform::probe_entry(&dest, name.as_ref(), true) {
            Ok(meta) => {
                detected = true;
                let path = env.destination.join(name);
                let stamp = Stamp::of_entry(&meta);
                inventory.seen.insert(path.clone(), stamp.clone());
                if meta.is_file()
                    && meta.uid == unsafe { libc::geteuid() }
                    && meta.mode & 0o077 == 0
                {
                    inventory.remove.insert(
                        path.clone(),
                        Deletion {
                            path,
                            root: env.destination.clone(),
                            kind: Kind::File,
                            stamp,
                        },
                    );
                } else {
                    blockers.push(format!("Unsafe adopted history sidecar: {name}"));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => blockers.push(format!(
                "Adopted history sidecar is unsafe or mounted: {name}"
            )),
        }
    }
    if !inventory
        .remove
        .contains_key(&env.destination.join(ADOPTED[0]))
        && ADOPTED[1..]
            .iter()
            .any(|name| inventory.remove.contains_key(&env.destination.join(name)))
    {
        blockers.push("Adopted history has sidecars without a verified database".into());
    }
    if config_counts(env, &inputs, &mut summary).is_err() {
        blockers
            .push("Deck 1 host settings, push or device indexes are invalid or unreadable".into());
    }
    let unreadable_sessions: Vec<_> = history
        .unreadable_sessions
        .into_iter()
        .map(|(id, reason)| UnreadableSession { id, reason })
        .collect();
    let deletions: Vec<_> = inventory.remove.into_values().collect();
    let retained: Vec<_> = inventory.keep.into_values().collect();
    let mut hash = Sha256::new();
    serde_json::to_writer(
        &mut DigestWriter(&mut hash),
        &(
            "deck1-reclamation-v1",
            roots,
            &env.destination,
            &summary,
            &inventory.seen,
            &runner_edits,
            &design_removals,
            &deletions,
            &retained,
            &warnings,
            &blockers,
            &unreadable_sessions,
        ),
    )
    .map_err(|_| "Cannot fingerprint migration preview")?;
    for runner in &runners {
        serde_json::to_writer(&mut DigestWriter(&mut hash), &runner.fingerprint())
            .map_err(|_| "Cannot fingerprint runner configuration")?;
    }
    let reclaimable_bytes = reclaimable(&deletions);
    Ok(Preview {
        revision: format!("{:x}", hash.finalize()),
        detected,
        summary,
        runners,
        runner_edits,
        design_removals,
        deletions,
        directories: inventory.dirs,
        reclaimable_bytes,
        warnings,
        blockers,
        unreadable_sessions,
        retained,
    })
}

struct DigestWriter<'a>(&'a mut Sha256);
impl io::Write for DigestWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
