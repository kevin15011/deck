//! Offline standalone skill catalog and host-user installation ledger.
mod bundle;
mod files;
mod legacy;

pub(crate) use legacy::{DesignRemoval, LegacyRoot, design_candidates, remove_design};

use crate::{managed_tools::Directory, migration::fs as safe, server::problem};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path as ApiPath},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use deck2_shared::{
    SkillCatalog, SkillDestination, SkillDestinationId as Destination,
    SkillInstallationState as State, SkillObservation, SkillOperation,
    SkillOperationAction as Action, SkillOperationItem, SkillOperationOutcome as Outcome,
    SkillOperationRequest, SkillSelection, SkillSelectionKeyword, StandaloneSkill,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs,
    io::{self, Write},
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

const DESTINATIONS: [Destination; 3] = [Destination::Shared, Destination::Claude, Destination::Agy];

fn destination_name(destination: Destination) -> &'static str {
    match destination {
        Destination::Shared => "shared",
        Destination::Claude => "claude",
        Destination::Agy => "agy",
    }
}

struct Layout {
    home: PathBuf,
    state: PathBuf,
    codex: PathBuf,
    claude: PathBuf,
    opencode: Vec<PathBuf>,
    pi: PathBuf,
}

fn resolve(value: Option<std::ffi::OsString>, default: PathBuf) -> PathBuf {
    value
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && !p.components().any(|c| c == Component::ParentDir))
        .unwrap_or(default)
}

impl Layout {
    fn discover() -> Result<Self, String> {
        let home = resolve(std::env::var_os("HOME"), PathBuf::new());
        if home.as_os_str().is_empty() || home == Path::new("/") {
            return Err("Host user home is unavailable".into());
        }
        let config = resolve(std::env::var_os("XDG_CONFIG_HOME"), home.join(".config"));
        let default_opencode = config.join("opencode");
        let actual_opencode = resolve(
            std::env::var_os("OPENCODE_CONFIG_DIR"),
            default_opencode.clone(),
        );
        let mut opencode = vec![
            actual_opencode,
            default_opencode,
            home.join(".config/opencode"),
        ];
        opencode.sort_unstable();
        opencode.dedup();
        Ok(Self {
            state: home.join(".local/state/deck2/standalone-skills"),
            codex: resolve(std::env::var_os("CODEX_HOME"), home.join(".codex")),
            claude: resolve(std::env::var_os("CLAUDE_CONFIG_DIR"), home.join(".claude")),
            pi: pi_directory(&home),
            home,
            opencode,
        })
    }

    fn destination(&self, id: Destination) -> SkillDestination {
        let (label, path, runners) = match id {
            Destination::Shared => (
                "Codex and OpenCode",
                self.home.join(".agents/skills"),
                &["codex", "opencode"][..],
            ),
            Destination::Claude => ("Claude Code", self.claude.join("skills"), &["claude"][..]),
            Destination::Agy => (
                "Antigravity",
                crate::agy::global_profile_root(&self.home).join("skills"),
                &["agy"][..],
            ),
        };
        SkillDestination {
            id,
            label: label.into(),
            path,
            affected_runners: runners.iter().map(|s| (*s).into()).collect(),
        }
    }

    fn roots(&self, id: Destination) -> Vec<LegacyRoot> {
        legacy_roots(
            &self.home,
            &self.codex,
            &self.claude,
            &self.opencode,
            &self.pi,
        )
        .into_iter()
        .filter(|(destination, _)| *destination == id)
        .map(|(_, root)| root)
        .collect()
    }
}

pub(crate) fn pi_directory(home: &Path) -> PathBuf {
    resolve(
        std::env::var_os("PI_CODING_AGENT_DIR"),
        home.join(".pi/agent"),
    )
}

pub(crate) fn legacy_roots(
    home: &Path,
    codex: &Path,
    claude: &Path,
    opencode: &[PathBuf],
    pi: &Path,
) -> Vec<(Destination, LegacyRoot)> {
    let agy = crate::agy::global_profile_root(home);
    let mut roots = vec![
        (
            Destination::Shared,
            LegacyRoot::new(home.join(".agents/skills")).owned_by("codex", codex),
        ),
        (
            Destination::Claude,
            LegacyRoot::new(claude.join("skills")).owned_by("claude", claude),
        ),
        (
            Destination::Agy,
            LegacyRoot::new(agy.join("skills")).owned_by("agy", &agy),
        ),
        (
            Destination::Shared,
            LegacyRoot::new(codex.join("skills")).owned_by("codex", codex),
        ),
        (
            Destination::Claude,
            LegacyRoot::new(home.join(".claude/skills")).owned_by("claude", &home.join(".claude")),
        ),
    ];
    for config in opencode {
        for directory in ["skills", "skill"] {
            roots.push((
                Destination::Shared,
                LegacyRoot::new(config.join(directory)).owned_by("opencode", config),
            ));
        }
    }
    for agent in [pi.to_owned(), home.join(".pi/agent")] {
        for relative in ["deck/package/skills", "skills"] {
            roots.push((
                Destination::Shared,
                LegacyRoot::new(agent.join(relative)).owned_by("pi", &agent),
            ));
        }
    }
    roots.push((
        Destination::Shared,
        LegacyRoot::new(home.join(".pi/skills")),
    ));
    let mut paths = BTreeSet::new();
    roots.retain(|(destination, root)| paths.insert((*destination, root.path.clone())));
    roots
}

#[derive(Debug)]
enum Error {
    Invalid(&'static str),
    Conflict(&'static str),
    Unauthorized,
    Storage(String),
}
impl From<String> for Error {
    fn from(value: String) -> Self {
        Self::Storage(value)
    }
}
impl From<io::Error> for Error {
    fn from(value: io::Error) -> Self {
        Self::Storage(value.to_string())
    }
}
impl Error {
    fn response(self) -> Response {
        match self {
            Self::Invalid(message) => problem(StatusCode::BAD_REQUEST, "skills-invalid", message),
            Self::Conflict(code) => problem(
                StatusCode::CONFLICT,
                code,
                "The skill catalog or operation request changed",
            ),
            Self::Unauthorized => problem(
                StatusCode::FORBIDDEN,
                "device-required",
                "Device access ended",
            ),
            Self::Storage(message) => problem(
                StatusCode::SERVICE_UNAVAILABLE,
                "skills-unavailable",
                message,
            ),
        }
    }
}

fn read_json<T: DeserializeOwned>(state: &Directory, name: &str) -> Result<Option<T>, Error> {
    match safe::open(&state.0, name.as_ref(), libc::O_RDONLY, true) {
        Ok(file) => {
            let metadata = file.metadata()?;
            if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o077 != 0 {
                return Err("Unsafe skills ledger file".to_owned().into());
            }
            let bytes = files::read_stable(file, 8 * 1024 * 1024)?;
            serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| e.to_string().into())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn save_json(state: &Directory, name: &str, data: &impl Serialize) -> Result<(), Error> {
    let bytes = serde_json::to_vec(data).map_err(|e| e.to_string())?;
    let root = safe::fd_path(&state.0)?;
    let mut stage = tempfile::Builder::new()
        .prefix(".ledger-")
        .tempfile_in(&root)?;
    stage.write_all(&bytes)?;
    stage.as_file().sync_all()?;
    stage.persist(root.join(name)).map_err(|e| e.error)?;
    state.0.sync_all()?;
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Ownership {
    snapshot: files::Snapshot,
    operation_id: String,
}

fn owner_name(destination: Destination, root: &Path, id: &str) -> String {
    format!(
        "owned-{}-{}-{id}.json",
        destination_name(destination),
        crate::tasks::digest(root.as_os_str().as_encoded_bytes())
    )
}

struct Observed {
    state: State,
    snapshot: Option<files::Snapshot>,
    operation_id: Option<String>,
}

fn observe(
    ledger: &Directory,
    destination: Destination,
    root: &LegacyRoot,
    id: &str,
    skill: &bundle::Skill,
    receipts: &legacy::Receipts,
) -> Result<Observed, Error> {
    let owner: Option<Ownership> = read_json(ledger, &owner_name(destination, &root.path, id))?;
    let snapshot = match files::root(&root.path, false)
        .and_then(|parent| files::Snapshot::read(&parent, id.as_ref()))
    {
        Ok(snapshot) => snapshot,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Observed {
                state: State::Available,
                snapshot: None,
                operation_id: None,
            });
        }
        Err(_) => {
            return Ok(Observed {
                state: State::Conflict,
                snapshot: None,
                operation_id: None,
            });
        }
    };
    let (state, operation_id) =
        if let Some(owner) = owner.filter(|o| o.snapshot.identity == snapshot.identity) {
            if owner.snapshot == snapshot {
                (State::InstalledByDeck, Some(owner.operation_id))
            } else {
                (State::Modified, None)
            }
        } else {
            match receipts.state(id, &snapshot, &skill.legacy) {
                (true, _) => (State::InstalledByDeck1, None),
                (false, true) => (State::Modified, None),
                _ => (State::External, None),
            }
        };
    Ok(Observed {
        state,
        snapshot: Some(snapshot),
        operation_id,
    })
}

fn catalog(layout: &Layout) -> Result<SkillCatalog, Error> {
    let bundle = bundle::get()?;
    let ledger = Directory::open_root(&layout.state)?;
    let _guard = ledger.lock_wait("operations.lock", false)?;
    let mut skills = Vec::new();
    let roots = DESTINATIONS
        .into_iter()
        .flat_map(|id| {
            layout
                .roots(id)
                .into_iter()
                .enumerate()
                .map(move |(index, root)| {
                    let receipts = legacy::Receipts::read(&root);
                    (id, index == 0, root, receipts)
                })
        })
        .collect::<Vec<_>>();
    for (id, skill) in &bundle.manifest.skills {
        let mut observations = Vec::new();
        for (destination, primary, root, receipts) in &roots {
            let state = observe(&ledger, *destination, root, id, skill, receipts)?.state;
            if *primary || state != State::Available {
                observations.push(SkillObservation {
                    destination_id: *destination,
                    path: root.path.join(id),
                    state,
                });
            }
        }
        skills.push(StandaloneSkill {
            id: id.clone(),
            name: id.clone(),
            description: skill.description.clone(),
            category: skill.category.clone(),
            destinations: DESTINATIONS.to_vec(),
            observations,
        });
    }
    Ok(SkillCatalog {
        catalog_revision: bundle.revision.clone(),
        skills,
        destinations: DESTINATIONS
            .into_iter()
            .map(|id| layout.destination(id))
            .collect(),
    })
}

#[derive(Serialize, Deserialize)]
struct Target {
    skill_id: String,
    destination: Destination,
    root: PathBuf,
    #[serde(default)]
    removing: Option<files::Snapshot>,
}

#[derive(Serialize, Deserialize)]
struct OperationRecord {
    request: SkillOperationRequest,
    targets: Vec<Target>,
    operation: SkillOperation,
}

fn operation_id(key: &str) -> String {
    crate::tasks::digest(key.as_bytes())
}
fn operation_file(id: &str) -> String {
    format!("operation-{id}.json")
}

fn admit(
    layout: &Layout,
    request: SkillOperationRequest,
    id: String,
    bundle: &bundle::Bundle,
) -> Result<OperationRecord, Error> {
    if request.expected_catalog_revision != bundle.revision {
        return Err(Error::Conflict("skills-stale-catalog"));
    }
    let ids = match &request.skill_ids {
        SkillSelection::Keyword(SkillSelectionKeyword::All) => {
            bundle.manifest.skills.keys().cloned().collect()
        }
        SkillSelection::List(ids)
            if !ids.is_empty() && ids.iter().all(|id| bundle.manifest.skills.contains_key(id)) =>
        {
            ids.iter().cloned().collect::<BTreeSet<_>>()
        }
        _ => return Err(Error::Invalid("Choose at least one known skill")),
    };
    let destinations = request.destination_ids.as_deref().unwrap_or(&DESTINATIONS);
    if destinations.is_empty() {
        return Err(Error::Invalid("Choose at least one destination"));
    }
    let mut targets = Vec::new();
    for &destination in destinations.iter().collect::<BTreeSet<_>>() {
        let roots = layout.roots(destination);
        for (index, root) in roots.into_iter().enumerate() {
            if index > 0
                && (request.action == Action::Install || fs::symlink_metadata(&root.path).is_err())
            {
                continue;
            }
            for skill_id in &ids {
                targets.push(Target {
                    skill_id: skill_id.clone(),
                    destination,
                    root: root.path.clone(),
                    removing: None,
                });
            }
        }
    }
    let operation = SkillOperation {
        id,
        action: request.action,
        catalog_revision: bundle.revision.clone(),
        completed: false,
        results: Vec::new(),
    };
    Ok(OperationRecord {
        request,
        targets,
        operation,
    })
}

fn install(
    ledger: &Directory,
    target: &Target,
    bundle: &bundle::Bundle,
    operation_id: &str,
) -> Result<(), Error> {
    let root = files::root(&target.root, true)?;
    let stage = tempfile::Builder::new()
        .prefix(".deck2-stage-")
        .tempdir_in(safe::fd_path(&root)?)?;
    let stage_name = stage.path().file_name().unwrap();
    files::write_skill(stage.path(), &target.skill_id, bundle)?;
    let staged = files::Snapshot::read(&root, stage_name)?;
    if !staged.matches_bundle(&bundle.manifest.skills[&target.skill_id]) {
        return Err("Staged skill does not match the offline bundle"
            .to_owned()
            .into());
    }
    let path = owner_name(target.destination, &target.root, &target.skill_id);
    // A receipt names the staged inode. Before publication it cannot confer
    // ownership of any directory already at the destination.
    save_json(
        ledger,
        &path,
        &Ownership {
            snapshot: staged,
            operation_id: operation_id.into(),
        },
    )?;
    files::rename(&root, stage_name, &root, target.skill_id.as_ref())?;
    root.sync_all()?;
    Ok(())
}

fn item(
    target: &Target,
    state: State,
    outcome: Outcome,
    message: Option<String>,
) -> SkillOperationItem {
    SkillOperationItem {
        skill_id: target.skill_id.clone(),
        destination_id: target.destination,
        path: target.root.join(&target.skill_id),
        state,
        outcome,
        message,
    }
}

fn execute_target(
    layout: &Layout,
    ledger: &Directory,
    bundle: &bundle::Bundle,
    file: &str,
    record: &mut OperationRecord,
    index: usize,
) -> Result<SkillOperationItem, Error> {
    let target = &record.targets[index];
    let Some(root) = layout
        .roots(target.destination)
        .into_iter()
        .find(|r| r.path == target.root)
    else {
        return Ok(item(
            target,
            State::Conflict,
            Outcome::Preserved,
            Some("Destination configuration changed".into()),
        ));
    };
    let skill = &bundle.manifest.skills[&target.skill_id];
    let observed = observe(
        ledger,
        target.destination,
        &root,
        &target.skill_id,
        skill,
        &legacy::Receipts::read(&root),
    )?;
    let op = &record.operation.id;
    match (record.operation.action, observed.state) {
        (Action::Install, State::InstalledByDeck)
            if observed.operation_id.as_deref() == Some(op) =>
        {
            Ok(item(
                target,
                State::InstalledByDeck,
                Outcome::Installed,
                None,
            ))
        }
        (Action::Install, State::Available) => {
            install(ledger, target, bundle, op)?;
            Ok(item(
                target,
                State::InstalledByDeck,
                Outcome::Installed,
                None,
            ))
        }
        (Action::Uninstall, _) if target.removing.is_some() => finish_removal(target, op),
        (Action::Uninstall, State::InstalledByDeck | State::InstalledByDeck1) => {
            record.targets[index].removing = observed.snapshot;
            save_json(ledger, file, record)?;
            finish_removal(&record.targets[index], &record.operation.id)
        }
        (Action::Install, State::InstalledByDeck | State::InstalledByDeck1)
        | (Action::Uninstall, State::Available) => {
            Ok(item(target, observed.state, Outcome::Skipped, None))
        }
        _ => Ok(item(target, observed.state, Outcome::Preserved, None)),
    }
}

fn finish_removal(target: &Target, op: &str) -> Result<SkillOperationItem, Error> {
    let root = files::root(&target.root, false)?;
    let quarantine = format!(".deck2-remove-{}-{}", &op[..16], target.skill_id);
    let id = OsStr::new(&target.skill_id);
    if !legacy::already_removed(&root, id, &quarantine) {
        files::quarantine_remove(&root, id, target.removing.as_ref().unwrap(), &quarantine)?;
    }
    Ok(item(target, State::Available, Outcome::Removed, None))
}

fn run(layout: &Layout, request: SkillOperationRequest) -> Result<SkillOperation, Error> {
    if request.idempotency_key.trim().is_empty() || request.idempotency_key.len() > 256 {
        return Err(Error::Invalid(
            "Provide an idempotency key of 1 to 256 bytes",
        ));
    }
    let bundle = bundle::get()?;
    let ledger = Directory::open_root(&layout.state)?;
    // All daemon instances for this user share the gate, including when two
    // configured runner roots alias the same physical destination.
    let _guard = ledger.lock_wait("operations.lock", true)?;
    crate::web_identity::authorize().map_err(|_| Error::Unauthorized)?;
    let id = operation_id(&request.idempotency_key);
    let file = operation_file(&id);
    let mut record = if let Some(record) = read_json::<OperationRecord>(&ledger, &file)? {
        if record.request != request {
            return Err(Error::Conflict("skills-idempotency-conflict"));
        }
        if record.operation.completed {
            return Ok(record.operation);
        }
        if record.operation.catalog_revision != bundle.revision {
            return Err(Error::Conflict("skills-stale-catalog"));
        }
        crate::web_identity::admit().map_err(|_| Error::Unauthorized)?;
        record
    } else {
        let record = admit(layout, request, id, bundle)?;
        crate::web_identity::admit().map_err(|_| Error::Unauthorized)?;
        save_json(&ledger, &file, &record)?;
        record
    };
    for index in record.operation.results.len()..record.targets.len() {
        let result = match execute_target(layout, &ledger, bundle, &file, &mut record, index) {
            Ok(result) => result,
            Err(Error::Storage(message)) => item(
                &record.targets[index],
                State::Conflict,
                Outcome::Error,
                Some(message),
            ),
            Err(error) => return Err(error),
        };
        record.operation.results.push(result);
        save_json(&ledger, &file, &record)?;
    }
    record.operation.completed = true;
    save_json(&ledger, &file, &record)?;
    Ok(record.operation)
}

fn lookup(layout: &Layout, id: &str) -> Result<Option<SkillOperation>, Error> {
    if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(None);
    }
    let ledger = Directory::open_root(&layout.state)?;
    Ok(read_json::<OperationRecord>(&ledger, &operation_file(id))?.map(|r| r.operation))
}

pub(crate) fn routes() -> Router<crate::server::App> {
    Router::new()
        .route("/api/skills", get(get_catalog))
        .route(
            "/api/skills/operations",
            post(post_operation).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route("/api/skills/operations/{id}", get(get_operation))
}

async fn handle<T: Serialize + Send + 'static>(
    work: impl FnOnce(&Layout) -> Result<Option<T>, Error> + Send + 'static,
) -> Response {
    match tokio::task::spawn_blocking(crate::web_identity::inherit_blocking(move || {
        work(&Layout::discover()?)
    }))
    .await
    {
        Ok(Ok(Some(value))) => Json(value).into_response(),
        Ok(Ok(None)) => problem(
            StatusCode::NOT_FOUND,
            "skills-operation-not-found",
            "Unknown skill operation",
        ),
        Ok(Err(error)) => error.response(),
        Err(_) => problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "skills-unavailable",
            "Skill operation worker unavailable",
        ),
    }
}

async fn get_catalog() -> Response {
    handle(|layout| catalog(layout).map(Some)).await
}
async fn post_operation(Json(request): Json<SkillOperationRequest>) -> Response {
    handle(move |layout| run(layout, request).map(Some)).await
}
async fn get_operation(ApiPath(id): ApiPath<String>) -> Response {
    handle(move |layout| lookup(layout, &id)).await
}

/// Pin a private copy of the verified Deck-owned subset for a read-only mount.
#[cfg(target_os = "linux")]
pub(crate) fn snapshot_for_agy(shared_profile: &Path, target: &Path) -> Result<bool, String> {
    let root = LegacyRoot::new(shared_profile.join("skills"));
    if fs::symlink_metadata(&root.path).is_err() {
        return Ok(false);
    }
    let layout = Layout::discover()?;
    snapshot_for_agy_in(&layout, &root, target)
}

#[cfg(any(target_os = "linux", test))]
fn snapshot_for_agy_in(layout: &Layout, root: &LegacyRoot, target: &Path) -> Result<bool, String> {
    if fs::symlink_metadata(&layout.state).is_err() {
        return Ok(false);
    }
    let ledger = Directory::existing_root(&layout.state)?;
    let parent = match files::root(&root.path, false) {
        Ok(parent) => parent,
        Err(_) => return Ok(false),
    };
    let bundle = bundle::get()?;
    let mut any = false;
    for (id, skill) in &bundle.manifest.skills {
        let observed = observe(
            &ledger,
            Destination::Agy,
            root,
            id,
            skill,
            &legacy::Receipts::default(),
        )
        .map_err(|e| format!("{e:?}"))?;
        if observed.state == State::InstalledByDeck {
            files::copy_snapshot(
                &parent,
                id.as_ref(),
                &observed.snapshot.unwrap(),
                &target.join(id),
            )
            .map_err(|e| e.to_string())?;
            any = true;
        }
    }
    Ok(any)
}

#[cfg(test)]
mod tests;
