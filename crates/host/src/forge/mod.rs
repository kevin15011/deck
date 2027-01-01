//! One bounded RPC per owned child. No installed Forge release is admitted yet.
mod admission;
mod binding;
pub(crate) mod coordinator;
mod creation;
mod github;
mod scheduler;
pub(crate) mod settings;
mod storage;
pub(crate) mod tools;
mod wire;

use creation::Scope;

use crate::{
    forge_profiles,
    native::{PROBE_RESERVATION, ProbeGroup},
    projects,
    server::{App, ProjectState, secret},
};
use axum::{
    Json,
    extract::Query,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, BufReader},
    process::Command,
    sync::Mutex,
    time::{Instant, timeout_at},
};

#[derive(Default)]
pub(crate) struct Runtime {
    development: OnceLock<Launch>,
    slot: Arc<Mutex<()>>,
    timer: scheduler::Timer,
    settings: Arc<Mutex<()>>,
    #[cfg(test)]
    pub(crate) fake:
        OnceLock<tokio::sync::mpsc::UnboundedSender<(String, tokio::sync::oneshot::Sender<()>)>>,
    #[cfg(test)]
    admitting: tokio::sync::Notify,
}

struct Launch {
    binary: PathBuf,
    state: PathBuf,
    deck: PathBuf,
}

fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

impl App {
    /// Uses the Forge installed in the user's data directory. Only Deck's usual
    /// state gets it, because two hosts cannot share one Forge store. Launches
    /// never search PATH, and create no Forge state when none is installed.
    pub fn enable_installed_forge(&self, deck: &Path, default: &Path) {
        let data = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share")
            });
        let binary = data.join("deck-forge/deck-forge");
        let usual =
            matches!((deck.canonicalize(), default.canonicalize()), (Ok(a), Ok(b)) if a == b);
        if !usual || !binary.is_file() {
            return;
        }
        let state = default.with_file_name("deck-forge");
        match Launch::resolve(deck, default, &state, &binary, true) {
            Ok(launch) => self.install_development(launch),
            Err(reason) => eprintln!("Installed Forge ignored. {reason}"),
        }
    }

    /// Called only by an explicit development launch, the only one that reads
    /// the override.
    pub fn enable_forge_development(
        &self,
        deck: &Path,
        default: &Path,
        state: &Path,
    ) -> std::result::Result<(), &'static str> {
        let binary = std::env::var_os("DECK_FORGE_BIN").ok_or("DECK_FORGE_BIN is not set.")?;
        let launch = Launch::resolve(deck, default, state, Path::new(&binary), false)?;
        self.install_development(launch);
        self.forge
            .development
            .get()
            .map(|_| ())
            .ok_or("Forge operation storage is unavailable.")
    }

    fn install_development(&self, launch: Launch) {
        if self.store.lock().unwrap().provision_forge().is_ok() {
            let _ = self.forge.development.set(launch);
        } else {
            eprintln!("Forge development launch refused. Its operation storage is unavailable.");
        }
    }
}

impl Launch {
    #[cfg(test)]
    fn development(deck: &Path, default: &Path, state: &Path, binary: &Path) -> Option<Self> {
        Self::resolve(deck, default, state, binary, false).ok()
    }

    fn resolve(
        deck: &Path,
        default: &Path,
        state: &Path,
        binary: &Path,
        create: bool,
    ) -> std::result::Result<Self, &'static str> {
        if !binary.is_absolute() || !state.is_absolute() {
            return Err("Forge binary and state paths must be absolute.");
        }
        let deck = deck
            .canonicalize()
            .map_err(|_| "Cannot resolve Deck state.")?;
        let default = default
            .canonicalize()
            .unwrap_or_else(|_| default.to_owned());
        let binary = binary
            .canonicalize()
            .map_err(|_| "Cannot resolve the Forge binary.")?;
        if binary.starts_with(&deck) || binary.starts_with(&default) {
            return Err("The Forge binary is inside Deck state.");
        }
        if !binary.is_file() {
            return Err("The Forge binary must be a file.");
        }
        let conflict = "Forge and Deck state directories cannot contain each other.";
        if create && !state.exists() {
            let parent = state
                .parent()
                .and_then(|p| p.canonicalize().ok())
                .ok_or("Cannot resolve the Forge state parent.")?;
            let candidate = parent.join(state.file_name().ok_or("Invalid Forge state path.")?);
            if overlaps(&deck, &candidate) || overlaps(&default, &candidate) {
                return Err(conflict);
            }
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&candidate)
                .map_err(|_| "Cannot create the Forge state directory.")?;
        }
        let state = state
            .canonicalize()
            .map_err(|_| "Cannot resolve Forge state.")?;
        if overlaps(&deck, &state) || overlaps(&state, &default) {
            return Err(conflict);
        }
        if !state.is_dir() {
            return Err("Forge state must be a directory.");
        }
        Ok(Self {
            deck,
            state,
            binary,
        })
    }

    fn command(&self, root: &Path, project: &str) -> Result<Command> {
        let meta = self
            .state
            .symlink_metadata()
            .map_err(|_| Error::Unavailable)?;
        if !meta.is_dir()
            || meta.mode() & 0o077 != 0
            || meta.uid() != unsafe { libc::geteuid() }
            || self.state.canonicalize().ok().as_ref() != Some(&self.state)
            || self.binary.canonicalize().ok().as_ref() != Some(&self.binary)
            || overlaps(root, &self.state)
            || overlaps(root, &self.deck)
            || [&self.state, root]
                .iter()
                .any(|p| p.join("launcher.json").try_exists().unwrap_or(true))
        {
            return Err(Error::Unavailable);
        }
        let mut cmd = Command::new(&self.binary);
        cmd.arg("rpc")
            .arg("--state-dir")
            .arg(&self.state)
            .arg("--project-id")
            .arg(project)
            .arg("--project")
            .arg(root)
            .current_dir(&self.state)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // Forge uses the user path for merge hooks, never for RPC executable lookup.
        for (source, target) in [
            ("PATH", "DECK_FORGE_USER_PATH"),
            ("SSH_AUTH_SOCK", "SSH_AUTH_SOCK"),
            ("GNUPGHOME", "GNUPGHOME"),
        ] {
            if let Some(value) = std::env::var_os(source) {
                cmd.env(target, value);
            }
        }
        crate::platform::child::private_stdio(cmd.as_std_mut());
        Ok(cmd)
    }
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Error {
    Unknown,
    Stale,
    Conflict,
    NotFound,
    GithubRejected,
    Unauthorized,
    HostChanged,
    GithubUnavailable,
    GhMissing,
    SignIn,
    Repository,
    Label,
    Model,
    Storage,
    Restricted,
    NotGit,
    Unavailable,
    Incompatible,
    Crashed,
    Busy,
    #[serde(rename = "busy")]
    Retry(#[serde(skip)] u64),
    Timeout,
    Invalid,
}
type Result<T> = std::result::Result<T, Error>;

pub(crate) async fn status(
    ProjectState(app): ProjectState<App>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Some(denied) = crate::web_identity::effect_denied() {
        return denied;
    }
    let page = if query.get("view").is_some_and(|v| v == "all") {
        activity(&app, &query).await
    } else {
        run(&app, query.get("cursor")).await
    };
    let result = match page {
        Ok(page) => json!({"status":"ok","page":page}),
        Err(error) => {
            if matches!(
                error,
                Error::Invalid | Error::Crashed | Error::Timeout | Error::Incompatible
            ) {
                eprintln!("Forge private channel ended: {error:?}");
            }
            // Transport failures can never prove an unanswered effect was not applied.
            json!({"status":error,"outcome":"unknown"})
        }
    };
    Json(result).into_response()
}

// The worktree status sample misses queued issues and has no PR evidence.
// Read the ledger without holding settings or scheduler reservations.
async fn activity(app: &App, query: &HashMap<String, String>) -> Result<Value> {
    let permit = app
        .forge
        .slot
        .clone()
        .try_lock_owned()
        .map_err(|_| Error::Busy)?;
    let (project, host, revision) = {
        let store = app.store.lock().unwrap();
        let project = settings::trusted(&store, &app.project)?;
        let marker = storage::Marker::current(&store.conn).map_err(|_| Error::Storage)?;
        if marker.uncertain {
            return Err(Error::Restricted);
        }
        let revision = Scope::work_revision(&store, &project, &marker.host).ok();
        (project.id, marker.host, revision)
    };
    let scope = Scope {
        project: &project,
        host: host.clone(),
        revision: revision.unwrap_or(1),
        work: false,
    };
    let mut args = json!({"projectId":project});
    if let Some(id) = query.get("workId") {
        args["workId"] = json!(id);
        if !wire::id(&args["workId"]) {
            return Err(Error::Invalid);
        }
        let page = rpc(app, scope, "work.inspect", args, Arc::new(permit)).await?;
        return Ok(json!({"pr":page["pr"]}));
    }
    args["view"] = json!("all");
    args["limit"] = json!(100);
    if let Some(cursor) = query.get("cursor") {
        if cursor.parse::<u64>().ok().is_none_or(|v| v > 10000) {
            return Err(Error::Invalid);
        }
        args["cursor"] = json!(cursor);
    }
    let mut page = rpc(app, scope, "work.list", args, Arc::new(permit)).await?;
    if let Some(revision) = revision
        && !query.contains_key("cursor")
    {
        scheduler::add_summary(app, &project, &host, revision, &mut page)?;
    }
    Ok(page)
}

async fn run(app: &App, cursor: Option<&String>) -> Result<Value> {
    invoke(app, cursor, false).await
}

// Reserved for the internal reconciler. No installed release or HTTP route can request work.
async fn invoke(app: &App, cursor: Option<&String>, work: bool) -> Result<Value> {
    app.forge.development.get().ok_or(Error::Unavailable)?;
    let permit = app
        .forge
        .slot
        .clone()
        .try_lock_owned()
        .map_err(|_| Error::Busy)?;
    let project = projects::id(&app.project);
    let (binding, scope) = {
        let store = app.store.lock().unwrap();
        if !store.trusted_project(&app.project).unwrap_or(false) {
            return Err(Error::Unavailable);
        }
        let marker = storage::Marker::current(&store.conn).map_err(|_| Error::Unavailable)?;
        if work && marker.uncertain {
            return Err(Error::Unavailable);
        }
        let host = marker.host;
        let binding = store
            .project_by_id(&project)
            .map_err(|_| Error::Unavailable)?;
        let revision = if work {
            Scope::work_revision(&store, &binding, &host).map_err(|_| Error::Unavailable)?
        } else {
            1
        };
        let scope = Scope {
            project: &project,
            host,
            revision,
            work,
        };
        (binding, scope)
    };
    if binding.root != app.project {
        return Err(Error::Unavailable);
    }
    projects::validate(&binding).map_err(|_| Error::Unavailable)?;
    let mut args = json!({"projectId":project,"limit":100});
    if work {
        args = json!({"projectId":project,"key":uuid::Uuid::new_v4().to_string(),"trigger":"reconcile","dryRun":false});
    } else if let Some(cursor) = cursor {
        args["cursor"] = json!(cursor);
        if !wire::id(&args["cursor"]) {
            return Err(Error::Invalid);
        }
    }
    rpc(
        app,
        scope,
        if work { "run" } else { "status" },
        args,
        Arc::new(permit),
    )
    .await
}

async fn rpc(
    app: &App,
    scope: Scope<'_>,
    op: &str,
    args: Value,
    permit: Arc<dyn Send + Sync>,
) -> Result<Value> {
    let launch = app.forge.development.get().ok_or(Error::Unavailable)?;
    let mut cmd = launch
        .command(Path::new(&app.project), scope.project)
        .inspect_err(|_| {
            eprintln!("Forge launch refused. Its binary, state directory or project changed.");
        })?;
    if matches!(op, "issue.create" | "run") || (op == "enabled.set" && args["enabled"] == true) {
        #[cfg(not(test))]
        github::github_env(&mut cmd);
        #[cfg(test)]
        cmd.env("HOME", &launch.state).env("PATH", &launch.state);
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    let (mut child, group) = PROBE_RESERVATION
        .sync_scope(permit, || ProbeGroup::spawn(&mut cmd, false))
        .map_err(|error| {
            eprintln!("Forge child could not start: {error}");
            Error::Unavailable
        })?;
    let running = if op == "run" {
        Some(scheduler::Running::register(
            app,
            &scope,
            child.id().ok_or(Error::Crashed)?,
        )?)
    } else {
        None
    };
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let result = exchange(app, scope, op, args, deadline, &mut output, &mut input).await;
    drop(input);
    drop(running);
    group.finish(child).await.map_err(|_| Error::Crashed)?;
    result
}

fn unexpected(next: std::io::Result<&[u8]>) -> Error {
    match next {
        Ok(bytes) if !bytes.is_empty() => Error::Invalid,
        _ => Error::Crashed,
    }
}

async fn exchange(
    app: &App,
    scope: Scope<'_>,
    op: &str,
    args: Value,
    deadline: Instant,
    reader: &mut (impl AsyncBufRead + Unpin),
    writer: &mut (impl AsyncWrite + Unpin),
) -> Result<Value> {
    let nonce = secret();
    let cap = secret();
    let project = scope.project;
    let mode = if scope.work { "work" } else { "read" };
    let settings = !matches!(op, "run" | "status");
    let handshake = async {
        let hello = json!({
            "v":2, "id":"d1", "op":"hello", "args":{
                "min":2, "max":2, "nonce":nonce, "cap":cap, "hostId":scope.host,
                "scope":{"project":project, "mode":mode, "revision":scope.revision}, "dryRun":false
            }
        });
        wire::send(writer, hello).await?;
        let msg = wire::read(reader).await?;
        if msg["v"].is_number() && msg["v"] != 2 {
            return Err(Error::Incompatible);
        }
        wire::response(&msg, "d1")?;
        wire::hello(&msg["result"], &nonce)?;
        if (scope.work || settings)
            && !msg["result"]["features"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f == op)
        {
            return Err(Error::Incompatible);
        }
        Ok(())
    };
    timeout_at(deadline, handshake)
        .await
        .map_err(|_| Error::Timeout)??;
    if Instant::now() >= deadline {
        return Err(Error::Timeout);
    }
    let deadline = Instant::now()
        + Duration::from_secs(match (op, args["trigger"].as_str()) {
            ("run", Some("reconcile")) => 300,
            ("run", _) => 60,
            _ => 10,
        });
    let call = async {
        let status = json!({"v":2,"id":"d2","op":op,"args":args,"cap":cap});
        // Reject unsolicited frames already queued alongside hello.
        tokio::select! {
            biased;
            next = reader.fill_buf() => return Err(unexpected(next)),
            sent = wire::send(writer, status.clone()) => sent?,
        }
        let mut seen = HashSet::new();
        let mut profiles = None;
        loop {
            let mut msg = wire::read(reader).await?;
            if Instant::now() >= deadline {
                return Err(Error::Timeout);
            }
            if msg.get("op").is_none() {
                wire::response(&msg, "d2")?;
                let page = msg["result"].take();
                let valid = if matches!(
                    op,
                    "work.list" | "work.context" | "work.decide" | "issue.create"
                ) {
                    tools::valid(op, &page, &status["args"])
                } else if op == "work.inspect" {
                    wire::inspect(&page, &status["args"]["workId"])
                } else if settings {
                    settings::valid(op, &page, &status["args"])
                } else if scope.work {
                    wire::run(&page)
                } else {
                    wire::status(&page)
                };
                if !valid || page.to_string().contains(&cap) {
                    return Err(Error::Invalid);
                }
                return Ok(page);
            }
            if settings {
                return Err(Error::Invalid);
            }
            let id = msg["id"].as_str().ok_or(Error::Invalid)?;
            if !wire::object(&msg, &["id", "v", "op", "cap", "args"], &[])
                || msg["v"] != 2
                || msg["cap"] != cap
                || !wire::id(&msg["id"])
                || !id.starts_with('f')
                || id.contains(&cap)
                || !wire::id(&msg["op"])
                || msg["op"] == "hello"
                || !msg["args"].is_object()
                || msg["args"].to_string().contains(&cap)
                || seen.len() == 1024
                || !seen.insert(id.to_owned())
            {
                return Err(Error::Invalid);
            }
            // A second frame before our reply violates the single-call window.
            let reply = tokio::select! {
                biased;
                next = reader.fill_buf() => return Err(unexpected(next)),
                result = timeout_at(deadline.min(Instant::now()+Duration::from_secs(10)),async {
                    if msg["op"]=="profiles.list" {
                        list(app,project,&msg["args"],&mut profiles).await
                    } else {
                        scope.dispatch(app,msg["op"].as_str().unwrap(),&msg["args"]).await
                    }
                }) => result.map_err(|_|Error::Timeout)?,
            };
            if Instant::now() >= deadline {
                return Err(Error::Timeout);
            }
            let answer = match reply {
                Ok(result) => json!({"v":2,"id":id,"ok":true,"result":result}),
                Err("BUSY") => {
                    json!({"v":2,"id":id,"ok":false,"error":{"code":"BUSY","message":"BUSY","retryable":true,"outcome":"not_applied","retryAfterMs":100}})
                }
                Err("UNKNOWN_OUTCOME") => {
                    json!({"v":2,"id":id,"ok":false,"error":{"code":"UNKNOWN_OUTCOME","message":"UNKNOWN_OUTCOME","retryable":false,"outcome":"unknown"}})
                }
                Err(code) => json!({"v":2,"id":id,"ok":false,"error":{
                    "code":code,"message":code,"retryable":false,"outcome":"not_applied"
                }}),
            };
            wire::send(writer, answer).await?;
        }
    };
    timeout_at(deadline, call)
        .await
        .map_err(|_| Error::Timeout)?
}

async fn list(
    app: &App,
    project: &str,
    args: &Value,
    snapshot: &mut Option<Vec<Value>>,
) -> std::result::Result<Value, &'static str> {
    if !wire::object(args, &["projectId"], &["limit", "cursor"]) || !wire::id(&args["projectId"]) {
        return Err("INVALID");
    }
    if args["projectId"] != project {
        return Err("UNAUTHORIZED");
    }
    let limit = match args.get("limit") {
        None => 100,
        Some(n) => n
            .as_u64()
            .filter(|n| (1..=100).contains(n))
            .ok_or("INVALID")? as usize,
    };
    let start = match args.get("cursor") {
        None => 0,
        Some(c) if wire::id(c) => c
            .as_str()
            .unwrap()
            .parse::<usize>()
            .map_err(|_| "INVALID")?,
        _ => return Err("INVALID"),
    };
    if snapshot.is_none() {
        let app = app.clone();
        *snapshot = Some(
            tokio::task::spawn_blocking(move || {
                forge_profiles::summaries(&app, false).map_err(|_| "STORAGE")
            })
            .await
            .map_err(|_| "STORAGE")??,
        );
    }
    let profiles = snapshot.as_ref().unwrap();
    if start > profiles.len() {
        return Err("INVALID");
    }
    let end = (start + limit).min(profiles.len());
    let mut page = json!({"profiles":&profiles[start..end]});
    if end < profiles.len() {
        page["nextCursor"] = json!(end.to_string())
    }
    Ok(page)
}

#[cfg(test)]
mod tests;
