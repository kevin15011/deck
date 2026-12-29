//! One read-only RPC per owned child. No installed Forge release is admitted yet.
mod wire;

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
    os::unix::fs::MetadataExt,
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
    /// Called only by an explicit foreground development launch. Ordinary
    /// launches never resolve the override, search PATH or create Forge state.
    pub fn enable_forge_development(&self, deck: &Path, default: &Path, state: &Path) {
        let launch = std::env::var_os("DECK_FORGE_BIN")
            .and_then(|binary| Launch::development(deck, default, state, Path::new(&binary)));
        let Some(launch) = launch else {
            eprintln!(
                "Forge development launch refused. DECK_FORGE_BIN and the Forge state directory must \
                 be existing absolute paths, and Deck needs a state directory other than its default. \
                 The directories cannot overlap or contain each other."
            );
            return;
        };
        let _ = self.forge.development.set(launch);
    }
}

impl Launch {
    fn development(deck: &Path, default: &Path, state: &Path, binary: &Path) -> Option<Self> {
        if !binary.is_absolute() || !state.is_absolute() {
            return None;
        }
        let deck = deck.canonicalize().ok()?;
        let state = state.canonicalize().ok()?;
        let binary = binary.canonicalize().ok()?;
        let default = default
            .canonicalize()
            .unwrap_or_else(|_| default.to_owned());
        if overlaps(&deck, &state)
            || overlaps(&deck, &default)
            || overlaps(&state, &default)
            || binary.starts_with(&deck)
            || binary.starts_with(&default)
            || !binary.is_file()
        {
            return None;
        }
        Some(Self {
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
        crate::platform::child::private_stdio(cmd.as_std_mut());
        Ok(cmd)
    }
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Error {
    Unavailable,
    Incompatible,
    Crashed,
    Busy,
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
    let result = match run(&app, query.get("cursor")).await {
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

async fn run(app: &App, cursor: Option<&String>) -> Result<Value> {
    let launch = app.forge.development.get().ok_or(Error::Unavailable)?;
    let permit = app
        .forge
        .slot
        .clone()
        .try_lock_owned()
        .map_err(|_| Error::Busy)?;
    let project = projects::id(&app.project);
    let binding = {
        let store = app.store.lock().unwrap();
        if !store.trusted_project(&app.project).unwrap_or(false) {
            return Err(Error::Unavailable);
        }
        store
            .project_by_id(&project)
            .map_err(|_| Error::Unavailable)?
    };
    projects::validate(&binding).map_err(|_| Error::Unavailable)?;
    let mut args = json!({"projectId":project,"limit":100});
    if let Some(cursor) = cursor {
        args["cursor"] = json!(cursor);
        if !wire::id(&args["cursor"]) {
            return Err(Error::Invalid);
        }
    }
    let mut cmd = launch
        .command(Path::new(&binding.root), &project)
        .inspect_err(|_| {
            eprintln!("Forge launch refused. Its binary, state directory or project changed.");
        })?;
    let deadline = Instant::now() + Duration::from_secs(3);
    let (mut child, group) = PROBE_RESERVATION
        .sync_scope(Arc::new(permit), || ProbeGroup::spawn(&mut cmd, false))
        .map_err(|error| {
            eprintln!("Forge child could not start: {error}");
            Error::Unavailable
        })?;
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let result = exchange(app, &project, args, deadline, &mut output, &mut input).await;
    drop(input);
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
    project: &str,
    args: Value,
    deadline: Instant,
    reader: &mut (impl AsyncBufRead + Unpin),
    writer: &mut (impl AsyncWrite + Unpin),
) -> Result<Value> {
    let nonce = secret();
    let cap = secret();
    // No operation store exists in 9B. Assert continuity only within this
    // invocation. Never grant work scope with this ephemeral identity.
    let handshake = async {
        let hello = json!({
            "v":1, "id":"d1", "op":"hello", "args":{
                "min":1, "max":1, "nonce":nonce, "cap":cap, "hostId":secret(),
                "scope":{"project":project, "mode":"read", "revision":1}, "dryRun":false
            }
        });
        wire::send(writer, hello).await?;
        let msg = wire::read(reader).await?;
        wire::response(&msg, "d1")?;
        wire::hello(&msg["result"], &nonce)
    };
    timeout_at(deadline, handshake)
        .await
        .map_err(|_| Error::Timeout)??;
    if Instant::now() >= deadline {
        return Err(Error::Timeout);
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    let call = async {
        let status = json!({"v":1,"id":"d2","op":"status","args":args,"cap":cap});
        // Reject unsolicited frames already queued alongside hello.
        tokio::select! {
            biased;
            next = reader.fill_buf() => return Err(unexpected(next)),
            sent = wire::send(writer, status) => sent?,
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
                if !wire::status(&page) || page.to_string().contains(&cap) {
                    return Err(Error::Invalid);
                }
                return Ok(page);
            }
            let id = msg["id"].as_str().ok_or(Error::Invalid)?;
            if !wire::object(&msg, &["id", "v", "op", "cap", "args"], &[])
                || msg["v"] != 1
                || msg["cap"] != cap
                || !wire::id(&msg["id"])
                || !id.starts_with('f')
                || id.contains(&cap)
                || !wire::id(&msg["op"])
                || msg["op"] == "hello"
                || !msg["args"].is_object()
                || seen.len() == 1024
                || !seen.insert(id.to_owned())
            {
                return Err(Error::Invalid);
            }
            // A second frame before our reply violates the single-call window.
            let reply = tokio::select! {
                biased;
                next = reader.fill_buf() => return Err(unexpected(next)),
                result = async {
                    if msg["op"]=="profiles.list" {
                        list(app,project,&msg["args"],&mut profiles).await
                    } else {
                        Err("UNSUPPORTED")
                    }
                } => result,
            };
            if Instant::now() >= deadline {
                return Err(Error::Timeout);
            }
            let answer = match reply {
                Ok(result) => json!({"v":1,"id":id,"ok":true,"result":result}),
                Err(code) => json!({"v":1,"id":id,"ok":false,"error":{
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
                forge_profiles::summaries(&app).map_err(|_| "STORAGE")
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
