//! External runner maintenance. The Store lock serializes reservations and
//! dispatch claims. Package-manager work always runs outside that lock.
use crate::{
    Store, now,
    server::App,
    tasks::{digest, file_digest},
};
use deck2_shared::{AdmissionSnapshot, Phase, Receipt};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Seek},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
};

const TARGETS: [&str; 7] = [
    "codex",
    "claude",
    "agy",
    "opencode",
    "pi",
    "rtk",
    "codebase-memory-mcp",
];
const FRESH_MS: u64 = 6 * 60 * 60 * 1000;
const TIMEOUT: Duration = Duration::from_secs(600);
const OUTPUT_LIMIT: usize = 8192;
const REGISTRY: &str = "https://registry.npmjs.org/@openai%2fcodex/latest";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct Identity {
    path: PathBuf,
    resolved: PathBuf,
    digest: String,
    #[serde(default)]
    package_digest: Option<String>,
}
impl Identity {
    fn read(path: PathBuf) -> Result<Self, String> {
        let resolved = crate::external_tools::native_executable(&path)
            .ok_or("Cannot resolve installed executable")?;
        let digest = file_digest(&resolved).map_err(|_| "Cannot hash installed executable")?;
        if resolved.to_str().is_none() {
            return Err("Resolved installation path must be UTF-8".into());
        }
        let package_digest = npm_native(&path, &resolved)
            .map(|native| {
                file_digest(&native).map_err(|_| "Cannot hash the Codex npm native executable")
            })
            .transpose()?;
        Ok(Self {
            path,
            resolved,
            digest,
            package_digest,
        })
    }

    fn revision(&self) -> String {
        digest(&serde_json::to_vec(self).expect("UTF-8 installation paths"))
    }

    fn matches_path(&self, path: &Path) -> bool {
        path == self.path || path == self.resolved
    }
}

// The npm launcher's JavaScript can be identical across releases.
fn npm_native(path: &Path, resolved: &Path) -> Option<PathBuf> {
    if path != Path::new("/opt/homebrew/bin/codex")
        || resolved != Path::new("/opt/homebrew/lib/node_modules/@openai/codex/bin/codex.js")
    {
        return None;
    }
    let package = resolved.parent()?.parent()?;
    let (arch, triple) = if cfg!(target_arch = "aarch64") {
        ("arm64", "aarch64-apple-darwin")
    } else {
        ("x64", "x86_64-apple-darwin")
    };
    Some(package.join(format!(
        "node_modules/@openai/codex-darwin-{arch}/vendor/{triple}/bin/codex"
    )))
}

fn stamp(path: &Path) -> Option<String> {
    let resolved = path.canonicalize().ok()?;
    let identity = |path: &Path| {
        let data = path.metadata().ok()?;
        Some((
            data.dev(),
            data.ino(),
            data.len(),
            data.mtime(),
            data.mtime_nsec(),
            data.ctime(),
            data.ctime_nsec(),
        ))
    };
    let binding = identity(&resolved)?;
    let native = match npm_native(path, &resolved) {
        Some(path) => Some(identity(&path)?),
        None => None,
    };
    Some(digest(
        format!("{resolved:?}:{binding:?}:{native:?}").as_bytes(),
    ))
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Method {
    Npm,
    Native,
    Chatgpt,
    Qualification,
    Catalog,
    Terminal,
    Unknown,
}

#[derive(Clone, Deserialize, Serialize)]
struct Installation {
    id: String,
    revision: String,
    target: String,
    identity: Identity,
    method: Method,
    installed: Option<String>,
    available: Option<String>,
    checked_ms: Option<u64>,
    retry_ms: u64,
    #[serde(default)]
    stamp: Option<String>,
    failures: u32,
    offline: bool,
}

fn installation_id(target: &str, path: &Path) -> String {
    digest(
        &[
            target.as_bytes(),
            b"\0",
            path.as_os_str().as_encoded_bytes(),
        ]
        .concat(),
    )
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Update {
    id: String,
    project: String,
    target: String,
    installation_id: String,
    identity: Identity,
    expected_revision: u64,
    phase: String,
    detail: String,
    output: String,
    pid: Option<i32>,
    boot: Option<String>,
    result: Option<Identity>,
    #[serde(default)]
    result_qualified: bool,
    #[serde(default)]
    process_start: Option<u64>,
    #[serde(default)]
    recovery_deadline_ms: Option<u64>,
    installed: Option<String>,
    #[serde(default)]
    requires_qualification: bool,
}
impl Update {
    fn holds(&self) -> bool {
        matches!(
            self.phase.as_str(),
            "waiting" | "spawning" | "updating" | "qualifying" | "recovering"
        ) || self.requires_qualification
    }

    fn affects(&self, path: &Path) -> bool {
        self.identity.matches_path(path)
            || self
                .result
                .as_ref()
                .is_some_and(|new| new.matches_path(path))
    }

    fn view(&self) -> serde_json::Value {
        serde_json::json!({"id":self.id,"target":self.target,"phase":self.phase,
            "detail":self.detail,"output":self.output,"installed":self.installed})
    }
}

impl Store {
    pub(crate) fn init_runner_updates(&self) -> Result<(), String> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS runner_update_checks (id TEXT PRIMARY KEY, body TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS runner_updates (id TEXT PRIMARY KEY, body TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS runner_update_queue_pins (id TEXT PRIMARY KEY, body TEXT NOT NULL);",
        ).map_err(|_| "Cannot migrate external runner maintenance".into())
    }

    fn update_checks(&self, id: &str) -> Result<Option<Installation>, String> {
        let body: Option<String> = self
            .conn
            .query_row(
                "SELECT body FROM runner_update_checks WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| "Cannot read runner check")?;
        body.map(|body| serde_json::from_str(&body).map_err(|_| "Invalid runner check".into()))
            .transpose()
    }

    fn save_update_check(&self, check: &Installation) -> Result<(), String> {
        self.conn.execute(
            "INSERT INTO runner_update_checks VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET body=excluded.body",
            params![check.id, serde_json::to_string(check).map_err(|_| "Cannot encode runner check")?],
        ).map_err(|_| "Cannot persist runner check")?;
        Ok(())
    }

    fn query_updates(&self, query: &str) -> Result<Vec<Update>, String> {
        let mut q = self
            .conn
            .prepare_cached(query)
            .map_err(|_| "Cannot read runner updates")?;
        q.query_map([], |r| r.get::<_, String>(0))
            .map_err(|_| "Cannot read runner updates")?
            .map(|body| {
                serde_json::from_str(&body.map_err(|_| "Cannot read runner update")?)
                    .map_err(|_| "Invalid runner update".into())
            })
            .collect()
    }

    fn updates(&self) -> Result<Vec<Update>, String> {
        self.query_updates("SELECT body FROM runner_updates ORDER BY rowid DESC")
    }

    fn held_updates(&self) -> Result<Vec<Update>, String> {
        self.query_updates("SELECT body FROM runner_updates
            WHERE json_extract(body, '$.requires_qualification')=1
            OR json_extract(body, '$.phase') IN ('waiting','spawning','updating','qualifying','recovering')
            ORDER BY rowid DESC")
    }

    fn save_update(&self, op: &Update) -> Result<(), String> {
        self.conn.execute(
            "INSERT INTO runner_updates VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET body=excluded.body",
            params![op.id, serde_json::to_string(op).map_err(|_| "Cannot encode runner update")?],
        ).map_err(|_| "Cannot persist runner update")?;
        Ok(())
    }

    pub(crate) fn runner_update_view(
        &self,
        project: &str,
        id: &str,
    ) -> Result<Option<serde_json::Value>, String> {
        Ok(self
            .updates()?
            .iter()
            .find(|op| op.project == project && op.id == id)
            .map(Update::view))
    }

    pub(crate) fn runner_update_blocker(&self, path: &Path) -> Result<Option<String>, String> {
        Ok(self
            .held_updates()?
            .into_iter()
            .find(|op| op.holds() && op.affects(path))
            .map(|op| {
                if op.requires_qualification && op.phase == "failed" {
                    format!("Waiting for {} qualification: {}", op.target, op.detail)
                } else {
                    format!("Waiting for {} update", op.target)
                }
            }))
    }

    pub(crate) fn update_blocker_for_snapshot(
        &self,
        snapshot: Option<&AdmissionSnapshot>,
    ) -> Result<Option<String>, String> {
        match snapshot.and_then(|s| s.runner.as_ref()) {
            Some(binding) => self.runner_update_blocker(Path::new(&binding.path)),
            None => Ok(None),
        }
    }

    pub fn runner_update_blocks_launcher(&self, path: &Path) -> Result<bool, String> {
        Ok(self
            .held_updates()?
            .iter()
            .any(|op| op.target == "codex" && op.holds() && op.affects(path)))
    }

    pub(crate) fn refresh_undispatched_runner(&self, receipt: &mut Receipt) -> Result<(), String> {
        if receipt.phase != Phase::Queued
            || receipt.dispatch_ms.is_some()
            || receipt.native_pid.is_some()
        {
            return Ok(());
        }
        let Some(snapshot) = receipt.configuration.as_mut() else {
            return Ok(());
        };
        let Some(binding) = snapshot.runner.as_mut() else {
            return Ok(());
        };
        let original = binding.clone();
        // Only an explicitly qualified updater result can replace the binding
        // of a queue entry that has never crossed the dispatch boundary.
        for op in self
            .updates()?
            .into_iter()
            .rev()
            .filter(|op| op.result_qualified)
        {
            if op.identity.digest != binding.executable
                || !op.identity.matches_path(Path::new(&binding.path))
            {
                continue;
            }
            let Some(new) = op.result else { continue };
            if Path::new(&binding.path) == op.identity.resolved
                && op.identity.path != op.identity.resolved
            {
                binding.path = new.resolved.to_string_lossy().into_owned();
            }
            binding.executable = new.digest;
            if op.target == "codex" {
                snapshot.codex_executable = Some(binding.executable.clone());
            }
            if let Some(native) = snapshot.native.as_mut() {
                native.executable = binding.clone();
            }
        }
        if *binding != original {
            self.conn
                .execute(
                    "INSERT OR IGNORE INTO runner_update_queue_pins VALUES (?1,?2)",
                    params![
                        receipt.id,
                        serde_json::to_string(&original)
                            .map_err(|_| "Cannot encode queued runner identity")?
                    ],
                )
                .map_err(|_| "Cannot retain queued runner identity")?;
        }
        Ok(())
    }

    pub(crate) fn qualified_runner_transition(
        &self,
        target: &str,
        path: &Path,
        before: &str,
        after: &str,
    ) -> Result<bool, String> {
        let mut current = before.to_owned();
        for op in self
            .updates()?
            .into_iter()
            .rev()
            .filter(|op| op.result_qualified && op.target == target)
        {
            if op.identity.digest == current
                && op.affects(path)
                && let Some(result) = op.result
            {
                current = result.digest;
                if current == after {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub(crate) fn waiting_runner_pin(
        &self,
        target: &str,
    ) -> Result<Option<(PathBuf, String)>, String> {
        Ok(self
            .held_updates()?
            .into_iter()
            .find(|op| op.target == target && op.holds())
            .map(|op| {
                let path = if target == "agy" {
                    op.identity.resolved
                } else {
                    op.identity.path
                };
                (path, op.identity.digest)
            }))
    }

    fn updater_processes(&self) -> Result<crate::managed_tools::Directory, String> {
        let state = self
            .conn
            .path()
            .map(Path::new)
            .and_then(Path::parent)
            .filter(|p| p.is_absolute())
            .ok_or("Runner updates require a persistent state directory")?;
        crate::managed_tools::Directory::open_root(state)?.directory("runner-updaters", true)
    }
}

fn selected_path(app: &App, target: &str) -> Result<PathBuf, String> {
    let path = crate::runner_management::installed_path(app, target)?;
    if target == "codex" {
        // Older configurations may pin the canonical npm launcher.
        let launcher = Path::new("/opt/homebrew/bin/codex");
        if launcher
            .canonicalize()
            .ok()
            .is_some_and(|resolved| resolved == path)
        {
            return Ok(launcher.into());
        }
    }
    Ok(path)
}

fn update_command(path: &Path, home: &Path) -> Result<Command, String> {
    if !path.is_absolute() || crate::external_tools::native_executable(path).is_none() {
        return Err("Updater executable is unavailable".into());
    }
    let mut cmd = Command::new(path);
    let parent = path
        .parent()
        .ok_or("Updater has no installation directory")?;
    let search = std::env::join_paths([
        parent,
        Path::new("/usr/bin"),
        Path::new("/bin"),
        Path::new("/usr/sbin"),
        Path::new("/sbin"),
    ])
    .map_err(|_| "Invalid updater search path")?;
    cmd.env_clear()
        .env("HOME", home)
        .env("PATH", search)
        .env("LANG", "C")
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    Ok(cmd)
}

fn npm_command(identity: &Identity, prefix: &Path, home: &Path) -> Result<Command, String> {
    let package = prefix.join("lib/node_modules/@openai/codex");
    let launcher = package.join("bin/codex.js");
    if identity.path != prefix.join("bin/codex")
        || identity.resolved != launcher
        || launcher.canonicalize().as_deref().ok() != Some(launcher.as_path())
    {
        return Err("The npm global prefix does not own this Codex executable".into());
    }
    let manifest = std::fs::File::open(package.join("package.json"))
        .map_err(|_| "Cannot verify Codex npm ownership")?;
    let manifest: serde_json::Value = serde_json::from_reader(std::io::Read::take(manifest, 65536))
        .map_err(|_| "Cannot verify Codex npm ownership")?;
    if manifest["name"] != "@openai/codex" || manifest["bin"]["codex"] != "bin/codex.js" {
        return Err("Unexpected Codex npm package identity".into());
    }
    let npm = prefix.join("bin/npm");
    let npm_root = prefix.join("lib/node_modules/npm");
    if !npm
        .canonicalize()
        .is_ok_and(|path| path == npm_root.join("bin/npm-cli.js"))
    {
        return Err("Cannot verify the npm executable associated with Codex".into());
    }
    let mut cmd = update_command(&npm, home)?;
    // Ignore per-user/global npm configuration, including any prefix override.
    cmd.env("NPM_CONFIG_USERCONFIG", "/dev/null")
        .env(
            "NPM_CONFIG_GLOBALCONFIG",
            "/dev/null/deck2-unused-global-config",
        )
        .env("NPM_CONFIG_REGISTRY", "https://registry.npmjs.org")
        .env("NPM_CONFIG_COLOR", "false");
    Ok(cmd)
}

async fn npm_update_command(
    identity: &Identity,
    prefix: &Path,
    home: &Path,
) -> Result<Command, String> {
    let mut probe = npm_command(identity, prefix, home)?;
    probe.args(["prefix", "-g"]);
    let mut output = String::new();
    run_process(
        probe,
        Duration::from_secs(4),
        |_| Ok(()),
        |chunk| {
            if output.len() + chunk.len() > 4096 {
                return Err("Invalid npm prefix response".into());
            }
            output.push_str(chunk);
            Ok(())
        },
    )
    .await?;
    if Path::new(output.trim()) != prefix {
        return Err("The selected npm reports a different global prefix".into());
    }
    let mut cmd = npm_command(identity, prefix, home)?;
    cmd.args(["install", "-g", "@openai/codex"]);
    Ok(cmd)
}

async fn plan_command(identity: &Identity, method: &Method) -> Result<Command, String> {
    let home = crate::external_tools::home()?;
    match method {
        Method::Npm => npm_update_command(identity, Path::new("/opt/homebrew"), &home).await,
        Method::Native => native_update_command(identity, &home),
        _ => Err("This installation has no supported updater".into()),
    }
}

fn native_update_command(identity: &Identity, home: &Path) -> Result<Command, String> {
    let mut command = update_command(&identity.path, home)?;
    command.arg("update");
    Ok(command)
}

fn method(target: &str, identity: &Identity, home: &Path, deck_owned: bool) -> Method {
    match target {
        "codex" if deck_owned => Method::Catalog,
        "codex"
            if identity
                .resolved
                .components()
                .any(|c| c.as_os_str() == "ChatGPT.app") =>
        {
            Method::Chatgpt
        }
        "codex" if identity.path == Path::new("/opt/homebrew/bin/codex") => Method::Npm,
        "claude"
            if identity.path == home.join(".local/bin/claude")
                && identity.resolved.parent()
                    == Some(home.join(".local/share/claude/versions").as_path()) =>
        {
            Method::Native
        }
        "agy"
            if identity.path == home.join(".local/bin/agy")
                && identity.path == identity.resolved
                && std::fs::metadata(&identity.path)
                    .is_ok_and(|m| m.permissions().mode() & 0o111 != 0) =>
        {
            Method::Native
        }
        "opencode" => Method::Qualification,
        "pi" | "rtk" | "codebase-memory-mcp" => Method::Terminal,
        _ => Method::Unknown,
    }
}

struct Group(Option<i32>);
impl Group {
    fn kill(&self) {
        if let Some(pid) = self.0 {
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
    }
}
impl Drop for Group {
    fn drop(&mut self) {
        self.kill();
    }
}

async fn pump_output(mut pipe: impl AsyncRead + Unpin, sender: tokio::sync::mpsc::Sender<String>) {
    let mut buffer = [0; 1024];
    loop {
        let Ok(count) = pipe.read(&mut buffer).await else {
            break;
        };
        if count == 0 {
            break;
        }
        let value = String::from_utf8_lossy(&buffer[..count])
            .chars()
            .filter(|c| c.is_ascii_graphic() || *c == ' ' || *c == '\n')
            .collect();
        if sender.send(value).await.is_err() {
            break;
        }
    }
}

async fn run_process(
    mut command: Command,
    timeout: Duration,
    started: impl FnOnce(&Child) -> Result<(), String>,
    mut output: impl FnMut(&str) -> Result<(), String>,
) -> Result<(), String> {
    let mut child = command.spawn().map_err(|_| "Cannot start runner updater")?;
    let mut group = Group(
        child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .filter(|pid| *pid > 1),
    );
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let stderr = tokio::spawn(pump_output(
        child.stderr.take().ok_or("Missing updater stderr")?,
        tx.clone(),
    ));
    let stdout = tokio::spawn(pump_output(
        child.stdout.take().ok_or("Missing updater stdout")?,
        tx,
    ));
    let result = match started(&child) {
        Ok(()) => tokio::time::timeout(timeout, async {
            loop {
                tokio::select! {
                    biased;
                    status = child.wait() => break status.map_err(|_| "Cannot read updater exit status".to_owned()),
                    Some(chunk) = rx.recv() => output(&chunk)?,
                }
            }
        }).await.unwrap_or_else(|_| Err("Runner updater timed out".into())),
        Err(error) => Err(error),
    };
    group.kill();
    if tokio::time::timeout(Duration::from_secs(1), child.wait())
        .await
        .is_err()
    {
        stderr.abort();
        stdout.abort();
        return Err("Runner updater process cleanup is unresolved".into());
    }
    if let Some(pid) = group.0 {
        for _ in 0..50 {
            if crate::claude::process_group_stopped(pid) {
                group.0 = None;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        if group.0.is_some() {
            stderr.abort();
            stdout.abort();
            return Err("Runner updater process cleanup is unresolved".into());
        }
    }
    let drained = tokio::time::timeout(Duration::from_secs(1), async {
        while let Some(chunk) = rx.recv().await {
            output(&chunk)?;
        }
        Ok::<_, String>(())
    })
    .await;
    stderr.abort();
    stdout.abort();
    let status = result?;
    if let Ok(result) = drained {
        result?;
    }
    if status.success() {
        Ok(())
    } else {
        Err(format!("Runner updater exited with {status}"))
    }
}

fn append_output(buffer: &mut String, chunk: &str) {
    // Process output is filtered to ASCII before it reaches persistence.
    buffer.push_str(chunk);
    if buffer.len() > OUTPUT_LIMIT {
        buffer.drain(..buffer.len() - OUTPUT_LIMIT);
    }
}

fn release_version(body: &[u8]) -> Result<String, String> {
    let value: serde_json::Value =
        serde_json::from_slice(body).map_err(|_| "Invalid npm release response")?;
    if value["name"] != "@openai/codex" {
        return Err("Unexpected npm package identity".into());
    }
    value["version"]
        .as_str()
        .and_then(|v| semver::Version::parse(v).ok())
        .map(|version| version.to_string())
        .ok_or("Invalid npm latest version".into())
}

async fn latest_codex() -> Result<String, String> {
    let mut reply = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "Cannot configure npm release check")?
        .get(REGISTRY)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| "npm release check unavailable")?;
    let mut body = Vec::new();
    while let Some(chunk) = reply
        .chunk()
        .await
        .map_err(|_| "Cannot read npm release response")?
    {
        if body.len() + chunk.len() > 32768 {
            return Err("npm release response exceeds its bound".into());
        }
        body.extend_from_slice(&chunk);
    }
    release_version(&body)
}

fn cached_for(cache: Option<Installation>, identity: &Identity) -> Option<Installation> {
    cache.filter(|row| &row.identity == identity)
}

async fn identify(app: &App, target: &str) -> Result<Identity, String> {
    let path = selected_path(app, target)?;
    if path.to_str().is_none() {
        return Err("Installation path must be UTF-8".into());
    }
    tokio::task::spawn_blocking(move || Identity::read(path))
        .await
        .map_err(|_| "Runner identity probe stopped")?
}

async fn version(identity: &Identity) -> Result<String, String> {
    let mut output = String::new();
    let mut cmd = update_command(&identity.path, &crate::external_tools::home()?)?;
    cmd.arg("--version");
    run_process(
        cmd,
        Duration::from_secs(4),
        |_| Ok(()),
        |chunk| {
            if output.len() + chunk.len() > 512 {
                return Err("Invalid version response".into());
            }
            output.push_str(chunk);
            Ok(())
        },
    )
    .await?;
    let value = output.trim();
    if value.is_empty() || value.len() > 160 || value.contains('\n') {
        return Err("Invalid installed version response".into());
    }
    Ok(value.to_owned())
}

async fn check(app: &App, target: &str, force: bool) -> Result<(), String> {
    let path = selected_path(app, target)?;
    let observed = {
        let store = app.store.lock().unwrap();
        if store.runner_update_blocker(&path)?.is_some() {
            return Ok(());
        }
        let id = installation_id(target, &path);
        (
            store.configuration_for(&app.project)?,
            store.update_checks(&id)?,
        )
    };
    let identity = identify(app, target).await?;
    let mut method = method(
        target,
        &identity,
        &crate::external_tools::home()?,
        observed
            .0
            .runner
            .is_some_and(|b| b.ownership == "deck_owned"),
    );
    let mut cached = cached_for(observed.1, &identity);
    let fingerprint = stamp(&identity.path);
    if let Some(row) = cached.as_mut()
        && row.stamp != fingerprint
    {
        row.stamp.clone_from(&fingerprint);
        app.store.lock().unwrap().save_update_check(row)?;
    }
    if cached.is_none() {
        let store = app.store.lock().unwrap();
        store
            .conn
            .execute(
                "DELETE FROM runner_update_checks WHERE id=?1",
                [installation_id(target, &identity.path)],
            )
            .map_err(|_| "Cannot invalidate stale update check")?;
    }
    let time = now();
    if !force
        && cached.as_ref().is_some_and(|row| {
            row.retry_ms > time
                || row
                    .checked_ms
                    .is_some_and(|at| time.saturating_sub(at) < FRESH_MS)
                    && !row.offline
        })
    {
        return Ok(());
    }
    if method == Method::Npm && plan_command(&identity, &method).await.is_err() {
        method = Method::Unknown;
    }
    let installed = version(&identity).await.ok();
    let available = if method == Method::Npm {
        latest_codex().await.map(Some)
    } else {
        Ok(None)
    };
    let offline = installed.is_none() || available.is_err();
    let failures = if offline {
        cached
            .as_ref()
            .map_or(1, |row| row.failures.saturating_add(1))
    } else {
        0
    };
    let row = Installation {
        id: installation_id(target, &identity.path),
        revision: identity.revision(),
        identity: identity.clone(),
        target: target.into(),
        method,
        installed: installed.or_else(|| cached.as_ref().and_then(|row| row.installed.clone())),
        available: available.ok().flatten(),
        checked_ms: if offline {
            cached.as_ref().and_then(|row| row.checked_ms)
        } else {
            Some(now())
        },
        retry_ms: if offline {
            now() + (15_000_u64 << failures.min(5))
        } else {
            0
        },
        stamp: fingerprint.clone(),
        failures,
        offline,
    };
    if identify(app, target).await? != identity || stamp(&identity.path) != fingerprint {
        return Ok(());
    }
    let store = app.store.lock().unwrap();
    if store.runner_update_blocker(&identity.path)?.is_none() {
        store.save_update_check(&row)?;
    }
    Ok(())
}

pub(crate) async fn start_checks(app: &App, force: bool) {
    if force && app.persistence_available() {
        let pending = {
            let _admission = app.active.lock().unwrap();
            let store = app.store.lock().unwrap();
            store
                .updates()
                .unwrap_or_default()
                .into_iter()
                .filter(|op| {
                    op.project == app.project
                        && op.phase == "failed"
                        && op.requires_qualification
                        && op.pid.is_none()
                })
                .filter_map(|mut op| {
                    op.phase = "qualifying".into();
                    store.save_update(&op).ok()?;
                    Some(op)
                })
                .collect::<Vec<_>>()
        };
        for op in pending {
            let owner = app.clone();
            tokio::spawn(async move {
                let mut op = op;
                match qualify(&owner, &mut op).await {
                    Ok(()) => owner.pump_queue(),
                    Err(error) => {
                        op.phase = "failed".into();
                        op.detail = error;
                        if owner.store.lock().unwrap().save_update(&op).is_err() {
                            owner.storage_failed();
                        }
                    }
                }
            });
        }
    }
    for target in TARGETS {
        let Ok(path) = selected_path(app, target) else {
            continue;
        };
        let id = installation_id(target, &path);
        if !app
            .runner_runtime
            .lock()
            .unwrap()
            .update_checks
            .insert(id.clone())
        {
            continue;
        }
        let app = app.clone();
        tokio::spawn(async move {
            let _ = check(&app, target, force).await;
            app.runner_runtime.lock().unwrap().update_checks.remove(&id);
        });
    }
}

pub(crate) fn view(app: &App) -> Result<serde_json::Value, String> {
    let checks = app.runner_runtime.lock().unwrap().update_checks.clone();
    let paths = TARGETS.map(|target| selected_path(app, target).ok());
    let store = app.store.lock().unwrap();
    let updates = store.updates()?;
    let rows = TARGETS.iter().zip(paths).map(|(target, path)| {
        let Some(path) = path else {
            let op = updates.iter().find(|op| op.target == *target && op.project == app.project && op.holds());
            if let Some(op) = op {
                return Ok(serde_json::json!({"target":target,"method":"unknown","state":if op.phase == "failed" {"failed"} else {"updating"},
                    "operation":op.view(),"blocked":true}));
            }
            let method = match *target {
                "opencode" => Method::Qualification,
                "pi" | "rtk" | "codebase-memory-mcp" => Method::Terminal,
                _ => Method::Unknown,
            };
            return Ok(serde_json::json!({"target":target,"method":method,"state":"unknown"}));
        };
        let id = installation_id(target, &path);
        let cached = store.update_checks(&id)?;
        let current_stamp = stamp(&path);
        let stale = cached.as_ref().is_some_and(|row| row.stamp != current_stamp);
        let check = cached.filter(|_| !stale);
        let op = updates.iter().find(|op| op.installation_id == id
            && (op.project == app.project || op.holds()));
        let installed = check.as_ref().and_then(|check| check.installed.as_deref());
        let available = check.as_ref().and_then(|check| check.available.as_deref());
        let fallback = match *target {
            "opencode" => Method::Qualification,
            "pi" | "rtk" | "codebase-memory-mcp" => Method::Terminal,
            _ => Method::Unknown,
        };
        let method = check.as_ref().map(|row| &row.method).unwrap_or(&fallback);
        let update_available = installed.and_then(crate::native::codex_version)
            .zip(available.and_then(|value| semver::Version::parse(value).ok()))
            .map(|(installed, available)| available > installed);
        let state = if let Some(op) = op.filter(|op| op.holds() || matches!(op.phase.as_str(), "failed" | "interrupted")) {
            match op.phase.as_str() {
                "waiting" => "waiting",
                "failed" | "interrupted" | "recovery_required" => "failed",
                _ => "updating",
            }
        } else if checks.contains(&id) { "checking" }
        else if update_available == Some(true) { "available" }
        else if update_available == Some(false) { "current" }
        else { "unknown" };
        Ok(serde_json::json!({
            "target":target,"id":id,"revision":check.as_ref().map(|row| &row.revision),
            "method":method,"state":state,"installed":installed,"available":available,
            "checked_ms":check.as_ref().and_then(|row| row.checked_ms),
            "offline":check.as_ref().is_some_and(|row| row.offline),
            "operation":op.filter(|op| op.project==app.project).map(Update::view),
            "blocked":op.is_some_and(Update::holds),
            "stale": stale && !checks.contains(&id) && !op.is_some_and(Update::holds),
            "has_update": update_available == Some(true),
        }))
    }).collect::<Result<Vec<_>, String>>()?;
    Ok(serde_json::json!(rows))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    api: u32,
    installation_id: String,
    identity: String,
    expected_revision: u64,
    idempotency_key: String,
}

fn in_use(
    app: &App,
    store: &Store,
    active: &std::collections::HashMap<String, tokio::sync::watch::Sender<bool>>,
    op: &Update,
) -> Result<bool, String> {
    let same = |snapshot: Option<&AdmissionSnapshot>| {
        snapshot.and_then(|s| s.runner.as_ref()).map_or_else(
            || op.affects(&app.binary),
            |b| op.affects(Path::new(&b.path)),
        )
    };
    let pending = store.pending_receipts()?;
    for row in &pending {
        if same(row.configuration.as_ref()) && (row.phase.active() || row.phase == Phase::Uncertain)
        {
            return Ok(true);
        }
    }
    for task in store.tasks()? {
        for attempt in task.attempts {
            if same(attempt.configuration.as_ref())
                && (attempt.phase.active() && attempt.phase != Phase::Accepted
                    || attempt.phase == Phase::Uncertain
                    || active.contains_key(&format!("child:{}", attempt.id)))
            {
                return Ok(true);
            }
        }
    }
    for id in active.keys().filter(|id| !id.starts_with("child:")) {
        match store.get(id)? {
            Some(row) if same(row.configuration.as_ref()) => return Ok(true),
            Some(_) => {}
            None if id.starts_with("quota:")
                && id.strip_prefix("quota:") != Some(op.target.as_str()) => {}
            None => return Ok(true),
        }
    }
    Ok(store.runner_busy()?
        || app
            .shutdown_requested
            .load(std::sync::atomic::Ordering::SeqCst))
}

pub(crate) async fn submit(app: &App, req: Request) -> Result<serde_json::Value, String> {
    if req.api != deck2_shared::API || uuid::Uuid::parse_str(&req.idempotency_key).is_err() {
        return Err("Invalid runner update request".into());
    }
    let paths = TARGETS.map(|target| selected_path(app, target).ok());
    let op = {
        let _admission = app.active.lock().unwrap();
        let store = app.store.lock().unwrap();
        let ops = store.updates()?;
        if let Some(prior) = ops.iter().find(|op| op.id == req.idempotency_key) {
            if prior.project != app.project
                || prior.installation_id != req.installation_id
                || prior.expected_revision != req.expected_revision
                || prior.identity.revision() != req.identity
            {
                return Err("Runner update key belongs to a different request".into());
            }
            return Ok(prior.view());
        }
        if store.runner_operation(&req.idempotency_key).is_ok()
            || !app.persistence_available()
            || store.configuration_for(&app.project)?.revision != req.expected_revision
        {
            return Err("Runner selection changed; refresh before updating".into());
        }
        let row = store
            .update_checks(&req.installation_id)?
            .ok_or("Check this installation before updating")?;
        let selected = TARGETS.iter().zip(&paths).any(|(target, path)| {
            *target == row.target && path.as_deref() == Some(&row.identity.path)
        });
        if !selected
            || row.revision != req.identity
            || !matches!(row.method, Method::Npm | Method::Native)
            || ops.iter().any(|op| {
                op.holds() && (op.affects(&row.identity.path) || op.affects(&row.identity.resolved))
            })
        {
            return Err("Runner identity changed or maintenance is already pending".into());
        }
        let op = Update {
            id: req.idempotency_key,
            project: app.project.clone(),
            target: row.target,
            installation_id: req.installation_id,
            identity: row.identity,
            expected_revision: req.expected_revision,
            phase: "waiting".into(),
            detail: "Waiting for active turns and approvals to settle".into(),
            output: String::new(),
            pid: None,
            boot: None,
            result: None,
            installed: None,
            requires_qualification: false,
            recovery_deadline_ms: None,
            result_qualified: false,
            process_start: None,
        };
        store.save_update(&op)?;
        op
    };
    let view = op.view();
    tokio::spawn(work(app.clone(), op, false));
    Ok(view)
}

async fn qualify(app: &App, op: &mut Update) -> Result<(), String> {
    let actual = identify(app, &op.target).await?;
    if op.identity.path != actual.path {
        return Err("The selected runner path changed during maintenance".into());
    }
    op.result = Some(actual.clone());
    op.installed = Some(version(&actual).await?);
    app.store.lock().unwrap().save_update(op)?;
    match op.target.as_str() {
        "codex" => {
            crate::native::invalidate_qualifications();
            if crate::runner_management::inspect_native(&actual.path, &op.project).await?["ready"]
                != true
            {
                return Err("Codex readiness could not be confirmed after updating".into());
            }
        }
        "claude" => {
            if crate::claude_readiness::inspect(&actual.path).await
                != crate::claude_readiness::Status::SubscriptionSignedIn
            {
                return Err(
                    "Claude subscription readiness could not be confirmed after updating".into(),
                );
            }
            crate::claude::node_runtime()?;
        }
        "agy" => {
            crate::agy_readiness::probe(&actual.path)
                .await
                .map_err(str::to_owned)?;
        }
        _ => return Err("Unsupported runner qualification".into()),
    }
    if identify(app, &op.target).await? != actual {
        return Err("Runner changed during qualification".into());
    }
    let store = app.store.lock().unwrap();
    if op.target == "codex" {
        crate::runner_management::publish_qualified_update(
            &store,
            &op.identity.path,
            &op.identity.resolved,
            &actual.digest,
        )?;
    }
    op.phase = "applied".into();
    op.detail = "Runner update and Deck readiness check completed".into();
    op.requires_qualification = false;
    op.result_qualified = true;
    store.save_update(op)
}

async fn update(app: &App, op: &mut Update) -> Result<(), String> {
    loop {
        {
            let active = app.active.lock().unwrap();
            let store = app.store.lock().unwrap();
            if !app.persistence_available()
                || app
                    .shutdown_requested
                    .load(std::sync::atomic::Ordering::SeqCst)
            {
                return Err("Deck stopped before starting the updater".into());
            }
            if !in_use(app, &store, &active, op)? {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    app.retire_native().await?;
    if identify(app, &op.target).await? != op.identity {
        return Err("Runner installation changed; check again before updating".into());
    }
    let home = crate::external_tools::home()?;
    let deck_owned = app
        .store
        .lock()
        .unwrap()
        .configuration_for(&app.project)?
        .runner
        .is_some_and(|b| b.ownership == "deck_owned");
    let mut command = plan_command(
        &op.identity,
        &method(&op.target, &op.identity, &home, deck_owned),
    )
    .await?;
    if identify(app, &op.target).await? != op.identity {
        return Err("Runner changed during updater verification".into());
    }
    {
        let active = app.active.lock().unwrap();
        let store = app.store.lock().unwrap();
        if store.configuration_for(&op.project)?.revision != op.expected_revision
            || in_use(app, &store, &active, op)?
        {
            return Err("Runner configuration or active ownership changed before launch".into());
        }
        let processes = store.updater_processes()?;
        let file = processes.lock(&op.id)?;
        processes
            .0
            .sync_all()
            .map_err(|_| "Cannot persist updater process record")?;
        record_process(&mut command, file);
        op.phase = "spawning".into();
        op.requires_qualification = true;
        op.recovery_deadline_ms = Some(now() + TIMEOUT.as_millis() as u64);
        op.boot =
            Some(crate::platform::process::boot_id().map_err(|_| "Cannot identify host boot")?);
        store.save_update(op)?;
    }

    let retained = std::sync::Mutex::new(&mut *op);
    let result = run_process(
        command,
        TIMEOUT,
        |child| {
            let mut op = retained.lock().unwrap();
            op.pid = child
                .id()
                .and_then(|id| i32::try_from(id).ok())
                .filter(|pid| *pid > 1);
            op.process_start = op
                .pid
                .and_then(|pid| crate::platform::process::stat(pid).ok())
                .map(|stat| stat.starttime);
            op.phase = "updating".into();
            op.detail = "Runner updater is running".into();
            app.store.lock().unwrap().save_update(&op)
        },
        |chunk| {
            let mut op = retained.lock().unwrap();
            if !chunk.is_empty() {
                append_output(&mut op.output, chunk);
                app.store.lock().unwrap().save_update(&op)?;
            }
            Ok(())
        },
    )
    .await;
    if result
        .as_ref()
        .err()
        .is_some_and(|error| error == "Runner updater process cleanup is unresolved")
    {
        op.phase = "recovering".into();
        return result;
    }
    op.pid = None;
    if result.is_err() && identify(app, &op.target).await.as_ref() == Ok(&op.identity) {
        // A launcher can retain its bytes while npm replaces its companion
        // executable. Check actual runtime readiness before releasing Codex.
        if op.target != "codex" {
            op.requires_qualification = false;
            return result;
        }
    }
    op.phase = "qualifying".into();
    op.detail = "Checking the updated runner before allowing dispatch".into();
    app.store.lock().unwrap().save_update(op)?;
    qualify(app, op).await?;
    result
}

// Write the process group ID before exec. The inherited descriptor keeps
// the lock held until exec or exit, so a restarting host cannot see an empty
// record while a forked child can still start the updater.
fn record_process(command: &mut Command, file: std::fs::File) {
    unsafe {
        command.pre_exec(move || {
            let bytes = libc::getpid().to_ne_bytes();
            let fd = file.as_raw_fd();
            if libc::write(fd, bytes.as_ptr().cast(), bytes.len()) != bytes.len() as isize
                || libc::fsync(fd) != 0
            {
                return Err(std::io::Error::from_raw_os_error(libc::EIO));
            }
            Ok(())
        });
    }
}

async fn previous_pid(app: &App, op: &Update) -> Result<Option<i32>, String> {
    let dir = app.store.lock().unwrap().updater_processes()?;
    loop {
        match dir.lock(&op.id) {
            Ok(mut file) => {
                file.rewind()
                    .map_err(|_| "Cannot read updater process identity")?;
                let mut record = Vec::new();
                file.take(5)
                    .read_to_end(&mut record)
                    .map_err(|_| "Cannot read updater process identity")?;
                if record.is_empty() {
                    return Ok(None);
                }
                let bytes = record
                    .try_into()
                    .map_err(|_| "Invalid updater process identity")?;
                let pid = i32::from_ne_bytes(bytes);
                if pid <= 1 {
                    return Err("Invalid updater process identity".into());
                }
                return Ok(Some(pid));
            }
            Err(e) if e == "Shared artifact operation is busy; retry this same operation" => {}
            Err(e) => return Err(e),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn recover(app: &App, op: &mut Update) -> Result<(), String> {
    if op.phase == "waiting" {
        op.phase = "interrupted".into();
        op.detail = "Deck restarted before the updater started".into();
        return app.store.lock().unwrap().save_update(op);
    }
    if op.boot.as_ref() == crate::platform::process::boot_id().ok().as_ref() {
        let pid = match op.pid {
            Some(pid) => Some(pid),
            None if op.phase == "spawning" => previous_pid(app, op).await?,
            None => None,
        };
        if let Some(pid) = pid {
            op.phase = "recovering".into();
            op.pid = Some(pid);
            op.detail = "Waiting for the previous updater process group to stop".into();
            app.store.lock().unwrap().save_update(op)?;
            while !crate::claude::process_group_stopped(pid) {
                if op
                    .recovery_deadline_ms
                    .is_some_and(|deadline| now() >= deadline)
                    && let Ok(stat) = crate::platform::process::stat(pid)
                    && Some(stat.starttime) == op.process_start
                    && stat.group == pid
                {
                    unsafe {
                        libc::kill(-pid, libc::SIGKILL);
                    }
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
    op.pid = None;
    op.phase = "qualifying".into();
    op.detail = "Checking runner readiness after the interrupted update".into();
    app.store.lock().unwrap().save_update(op)?;
    qualify(app, op).await?;
    op.phase = "interrupted".into();
    op.detail =
        "Updater outcome was interrupted. Deck verified the installed runner is ready.".into();
    app.store.lock().unwrap().save_update(op)
}

async fn work(app: App, mut op: Update, recovering: bool) {
    let mut result = if recovering {
        recover(&app, &mut op).await
    } else {
        update(&app, &mut op).await
    };
    if result.is_err() && op.phase == "recovering" && !recovering {
        result = recover(&app, &mut op).await;
    }
    if let Err(error) = result {
        op.phase = "failed".into();
        op.detail = error;
        if app.store.lock().unwrap().save_update(&op).is_err() {
            app.storage_failed();
            return;
        }
    }
    app.runner_runtime.lock().unwrap().observation_invalidated = true;
    app.pump_queue();
    start_checks(&app, false).await;
}

pub fn recover_updates(app: &App) -> Result<(), String> {
    for op in app
        .store
        .lock()
        .unwrap()
        .updates()?
        .into_iter()
        .filter(|op| op.holds() && op.phase != "failed")
    {
        let mut owner = app.clone();
        owner.project.clone_from(&op.project);
        tokio::spawn(work(owner, op, true));
    }
    Ok(())
}

pub(crate) fn selected_update_blocker(
    app: &App,
    store: &Store,
    target: &str,
) -> Result<Option<String>, String> {
    if matches!(target, "claude" | "agy")
        && let Some((path, _)) = store.waiting_runner_pin(target)?
    {
        return store.runner_update_blocker(&path);
    }
    let path = match target {
        "codex" => store
            .configuration_for(&app.project)?
            .runner
            .map(|b| PathBuf::from(b.path))
            .unwrap_or_else(|| app.binary.clone()),
        "claude" | "agy" => match crate::runner_management::path_tool(target) {
            Ok(path) => path,
            Err(_) => return Ok(None),
        },
        _ => return Ok(None),
    };
    store.runner_update_blocker(&path)
}

pub(crate) fn session_blocker(
    app: &App,
    store: &Store,
    session: &str,
) -> Result<Option<String>, String> {
    let session = store.session_by_id(session)?;
    let runner = session
        .contract
        .as_ref()
        .and_then(|contract| contract.members.get("lead"))
        .map(|lead| lead.runner_id.as_str())
        .unwrap_or("codex");
    let owner = App {
        inner: app.inner.clone(),
        project: session.project.root,
    };
    selected_update_blocker(&owner, store, runner)
}

#[cfg(test)]
#[path = "runner_updates_test.rs"]
mod tests;
