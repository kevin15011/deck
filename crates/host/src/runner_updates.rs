//! External runner maintenance. The Store lock serializes reservations and
//! dispatch claims. Package-manager work always runs outside that lock.
use crate::{
    Store, now,
    server::App,
    tasks::{digest, file_digest},
};
use deck2_shared::{AdmissionSnapshot, Phase, Receipt, RunnerBinding, Task, TaskAttempt};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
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
const SPAWN_FAILED: &str = "Cannot start runner updater";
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
    process_settled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    updater_error: Option<String>,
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
            || self.identity.path.canonicalize().ok().is_some_and(|resolved| resolved == path)
    }

    fn blocker_detail(&self) -> String {
        if self.requires_qualification && self.phase == "failed" {
            format!("Waiting for {} maintenance: {}", self.target, self.detail)
        } else {
            format!("Waiting for {} update", self.target)
        }
    }

    fn advance_pin(&self, pin: &mut RunnerBinding) -> bool {
        let Some(result) = &self.result else { return false; };
        let path = Path::new(&pin.path);
        if pin.ownership != "external_unknown" || pin.executable != self.identity.digest
            || !self.identity.matches_path(path) || result.path != self.identity.path
        {
            return false;
        }
        // Antigravity always admits the canonical executable, including
        // installations that only became symlinks during this update.
        if self.target == "agy"
            || path == self.identity.resolved && self.identity.resolved != self.identity.path
        {
            pin.path = result.resolved.to_string_lossy().into_owned();
        }
        pin.executable.clone_from(&result.digest);
        true
    }

    fn view(&self) -> serde_json::Value {
        serde_json::json!({"id":self.id,"target":self.target,"phase":self.phase,
            "detail":self.detail,"output":self.output,"installed":self.installed})
    }
}

pub(crate) fn lead_runner(snapshot: Option<&AdmissionSnapshot>) -> &str {
    snapshot.and_then(|s| s.session_contract.as_ref())
        .and_then(|c| c.members.get("lead")).map_or("codex", |a| a.runner_id.as_str())
}

pub(crate) fn member_runner<'a>(task: &Task, attempt: &'a TaskAttempt) -> &'a str {
    attempt.configuration.as_ref().and_then(|s| s.session_contract.as_ref())
        .and_then(|c| c.members.get(&task.owner)).map_or("", |a| a.runner_id.as_str())
}

pub(crate) fn undispatched_member(attempt: &TaskAttempt) -> bool {
    attempt.phase == Phase::Accepted && attempt.dispatch_ms.is_none()
        && attempt.native_pid.is_none() && attempt.native_session.is_none()
        && attempt.preparation_ms.is_none()
}

fn default_pin(path: Option<&Path>, executable: Option<&str>) -> Option<RunnerBinding> {
    Some(RunnerBinding {
        path: path?.to_str()?.to_owned(),
        executable: executable?.into(),
        ownership: "external_unknown".into(),
        model: None,
        qualification: crate::runner_management::QUALIFICATION.into(),
        catalog: None,
    })
}

// Runner maintenance tables are created independently by their first writes.
fn runner_table_exists(conn: &rusqlite::Connection, table: &str) -> rusqlite::Result<bool> {
    conn.prepare_cached(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",
    )?
    .query_row([table], |row| row.get(0))
}

fn qualified_updates(conn: &rusqlite::Connection, target: &str) -> Result<Vec<Update>, String> {
    if !runner_table_exists(conn, "runner_updates")
        .map_err(|_| "Cannot inspect runner maintenance history")?
    {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare_cached("SELECT body FROM runner_updates
        WHERE json_extract(body,'$.target')=?1 AND json_extract(body,'$.result_qualified')=1
        ORDER BY rowid").map_err(|_| "Cannot read qualified runner updates")?;
    stmt.query_map([target], |r| r.get::<_, String>(0)).map_err(|_| "Cannot read qualified runner updates")?
        .map(|row| serde_json::from_str(&row.map_err(|_| "Cannot read qualified runner update")?)
            .map_err(|_| "Invalid qualified runner update".into()))
        .collect()
}

pub(crate) fn matches_qualified_codex_pin(
    conn: &rusqlite::Connection,
    original: &RunnerBinding,
    actual: &RunnerBinding,
) -> Result<bool, String> {
    let mut pin = original.clone();
    for operation in qualified_updates(conn, "codex")? {
        if operation.advance_pin(&mut pin) && pin == *actual {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn original_runner_pin(
    conn: &rusqlite::Connection,
    id: &str,
) -> Result<Option<RunnerBinding>, String> {
    if !runner_table_exists(conn, "runner_update_queue_pins")
        .map_err(|_| "Cannot inspect original runner pins")?
    {
        return Ok(None);
    }
    conn.query_row("SELECT body FROM runner_update_queue_pins WHERE id=?1", [id],
        |row| row.get::<_, String>(0)).optional().map_err(|_| "Cannot read original runner pin")?
        .map(|body| serde_json::from_str(&body).map_err(|_| "Invalid original runner pin".into()))
        .transpose()
}

pub(crate) fn codex_configuration_transition(
    conn: &rusqlite::Connection,
    snapshot: &AdmissionSnapshot,
    config: &crate::configuration::Configuration,
    fallback: Option<&Path>,
) -> Result<bool, String> {
    if snapshot.native.is_some() || lead_runner(Some(snapshot)) != "codex" && snapshot.runner.is_none() {
        return Ok(false);
    }
    let (original, actual) = match (config.runner.as_ref(), snapshot.runner.as_ref()) {
        (Some(original), Some(actual)) => (original.clone(), actual.clone()),
        (None, None) => {
            let Some(original) = default_pin(fallback, config.codex_executable.as_deref()) else { return Ok(false); };
            let Some(actual) = default_pin(fallback, snapshot.codex_executable.as_deref()) else { return Ok(false); };
            (original, actual)
        }
        _ => return Ok(false),
    };
    if config.codex_executable.as_ref() != Some(&original.executable)
        || snapshot.codex_executable.as_ref() != Some(&actual.executable)
    {
        return Ok(false);
    }
    matches_qualified_codex_pin(conn, &original, &actual)
}

impl Store {
    fn update_checks(&self, id: &str) -> Result<Option<Installation>, String> {
        if !runner_table_exists(&self.conn, "runner_update_checks")
            .map_err(|_| "Cannot read runner check")?
        {
            return Ok(None);
        }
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
        self.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS runner_update_checks (id TEXT PRIMARY KEY, body TEXT NOT NULL)",
            )
            .map_err(|_| "Cannot initialize runner checks")?;
        self.conn.execute(
            "INSERT INTO runner_update_checks VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET body=excluded.body",
            params![check.id, serde_json::to_string(check).map_err(|_| "Cannot encode runner check")?],
        ).map_err(|_| "Cannot persist runner check")?;
        Ok(())
    }

    fn query_updates(&self, query: &str) -> Result<Vec<Update>, String> {
        if !runner_table_exists(&self.conn, "runner_updates")
            .map_err(|_| "Cannot read runner updates")?
        {
            return Ok(Vec::new());
        }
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
        // History is ordered by insertion rowid, including after an upsert.
        self.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS runner_updates (id TEXT PRIMARY KEY, body TEXT NOT NULL)",
            )
            .map_err(|_| "Cannot initialize runner updates")?;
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
            .map(|op| op.blocker_detail()))
    }

    pub(crate) fn update_blocker_for_snapshot(
        &self,
        snapshot: Option<&AdmissionSnapshot>,
        target: &str,
    ) -> Result<Option<String>, String> {
        let Some(path) = self.snapshot_runner_path(snapshot, target) else { return Ok(None); };
        let held = self.held_updates()?;
        if held.is_empty() {
            return Ok(None);
        }
        let mut refreshed = snapshot.cloned();
        if let Some(refreshed) = refreshed.as_mut() {
            self.refresh_runner_pin(refreshed, target)?;
        }
        let current = self.snapshot_runner_path(refreshed.as_ref(), target);
        Ok(held.into_iter().find(|op| op.holds() && (op.affects(path)
            || current.is_some_and(|path| op.affects(path))))
            .map(|op| op.blocker_detail()))
    }

    fn snapshot_runner_path<'a>(
        &'a self,
        snapshot: Option<&'a AdmissionSnapshot>,
        target: &str,
    ) -> Option<&'a Path> {
        snapshot.and_then(|s| s.runner.as_ref()).map(|b| Path::new(&b.path))
            .or_else(|| (target == "codex").then_some(self.default_codex.as_deref()).flatten())
    }

    pub fn runner_update_blocks_launcher(&self, path: &Path) -> Result<bool, String> {
        Ok(self.held_updates()?.iter()
            .any(|op| op.target == "codex" && op.holds() && op.affects(path)))
    }

    pub(crate) fn retain_runner_pin(&self, id: &str, original: &RunnerBinding) -> Result<(), String> {
        self.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS runner_update_queue_pins (id TEXT PRIMARY KEY, body TEXT NOT NULL)",
            )
            .map_err(|_| "Cannot initialize original runner pins")?;
        self.conn.execute(
            "INSERT OR IGNORE INTO runner_update_queue_pins VALUES (?1,?2)",
            params![id, serde_json::to_string(original).map_err(|_| "Cannot encode original runner identity")?],
        ).map_err(|_| "Cannot retain original runner identity")?;
        Ok(())
    }

    pub(crate) fn save_with_runner_pin(&mut self, receipt: &mut Receipt, original: Option<RunnerBinding>) -> Result<(), String> {
        let Some(pin) = original else { return self.save(receipt); };
        self.conn.execute_batch("SAVEPOINT runner_receipt_pin")
            .map_err(|_| "Cannot begin runner receipt pin")?;
        let saved = self.retain_runner_pin(&receipt.id, &pin).and_then(|_| self.save(receipt));
        if let Err(error) = saved {
            let _ = self.conn.execute_batch("ROLLBACK TO runner_receipt_pin; RELEASE runner_receipt_pin");
            return Err(error);
        }
        self.conn.execute_batch("RELEASE runner_receipt_pin")
            .map_err(|_| "Cannot commit runner receipt pin".into())
    }

    pub(crate) fn refresh_undispatched_runner(&self, receipt: &mut Receipt) -> Result<Option<RunnerBinding>, String> {
        if receipt.phase != Phase::Queued || receipt.dispatch_ms.is_some() || receipt.native_pid.is_some() {
            return Ok(None);
        }
        let target = lead_runner(receipt.configuration.as_ref()).to_owned();
        receipt.configuration.as_mut().map_or(Ok(None), |s| self.refresh_runner_pin(s, &target))
    }

    pub(crate) fn refresh_undispatched_member(&self, task: &mut Task, index: usize) -> Result<Option<RunnerBinding>, String> {
        let target = member_runner(task, &task.attempts[index]).to_owned();
        let attempt = &mut task.attempts[index];
        if !undispatched_member(attempt) {
            return Ok(None);
        }
        let Some(snapshot) = attempt.configuration.as_mut() else { return Ok(None); };
        let original = self.refresh_runner_pin(snapshot, &target)?;
        if original.is_some() {
            if let Some(executable) = snapshot.runner.as_ref().map(|b| &b.executable).or(snapshot.codex_executable.as_ref()) {
                attempt.provenance.executable.clone_from(executable);
            }
        }
        Ok(original)
    }

    pub(crate) fn refresh_runner_pin(&self, snapshot: &mut AdmissionSnapshot, target: &str) -> Result<Option<RunnerBinding>, String> {
        if !matches!(target, "codex" | "claude" | "agy") {
            return Ok(None);
        }
        let original = match snapshot.runner.clone() {
            Some(binding) => binding,
            None if target == "codex" => {
                let Some(binding) = default_pin(self.default_codex.as_deref(), snapshot.codex_executable.as_deref()) else {
                    return Ok(None);
                };
                binding
            }
            None => return Ok(None),
        };
        let mut binding = original.clone();
        for operation in qualified_updates(&self.conn, target)? {
            operation.advance_pin(&mut binding);
        }
        if binding == original {
            return Ok(None);
        }
        if target == "codex" {
            snapshot.codex_executable = Some(binding.executable.clone());
        }
        if snapshot.runner.is_some() {
            if let Some(native) = snapshot.native.as_mut() {
                native.executable = binding.clone();
            }
            snapshot.runner = Some(binding);
        }
        Ok(Some(original))
    }

    pub(crate) fn qualified_runner_transition(
        &self,
        target: &str,
        path: &Path,
        before: &str,
        after: &str,
    ) -> Result<bool, String> {
        let mut witnessed = std::collections::HashMap::new();
        for op in qualified_updates(&self.conn, target)? {
            let Some(result) = op.result else { continue; };
            if result.path != op.identity.path
                || op.identity.digest != before && witnessed.get(&op.identity.path) != Some(&op.identity.digest)
            {
                continue;
            }
            if result.digest == after && result.matches_path(path) {
                return Ok(true);
            }
            witnessed.insert(op.identity.path, result.digest);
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
            .find(|op| op.target == target && op.holds()
                && crate::runner_management::path_tool(target).map_or(true, |selected| op.affects(&selected)))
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
    let mut child = command.spawn().map_err(|_| SPAWN_FAILED)?;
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
        if runner_table_exists(&store.conn, "runner_update_checks")
            .map_err(|_| "Cannot invalidate stale update check")?
        {
            store
                .conn
                .execute(
                    "DELETE FROM runner_update_checks WHERE id=?1",
                    [installation_id(target, &identity.path)],
                )
                .map_err(|_| "Cannot invalidate stale update check")?;
        }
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

pub(crate) fn start_checks(app: &App, force: bool) {
    if force && app.persistence_available() {
        let pending = {
            let _admission = app.active.lock().unwrap();
            let store = app.store.lock().unwrap();
            store.updates().unwrap_or_default().into_iter()
                .filter(|op| op.project == app.project && op.phase == "failed" && op.requires_qualification)
                .filter_map(|mut op| {
                    op.phase = "recovering".into();
                    store.save_update(&op).ok()?;
                    Some(op)
                })
                .collect::<Vec<_>>()
        };
        for op in pending {
            tokio::spawn(work(app.clone(), op, true));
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
    let same = |snapshot: Option<&AdmissionSnapshot>, target: &str| store.snapshot_runner_path(snapshot, target)
        .is_some_and(|path| op.affects(path));
    let pending = store.pending_receipts()?;
    for row in &pending {
        if same(row.configuration.as_ref(), lead_runner(row.configuration.as_ref())) && (row.phase.active() || row.phase == Phase::Uncertain)
        {
            return Ok(true);
        }
    }
    for task in store.tasks()? {
        for attempt in &task.attempts {
            if same(attempt.configuration.as_ref(), member_runner(&task, attempt))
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
            Some(row) if same(row.configuration.as_ref(), lead_runner(row.configuration.as_ref())) => return Ok(true),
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
            process_settled: false,
            updater_error: None,
        };
        store.save_update(&op)?;
        op
    };
    let view = op.view();
    tokio::spawn(work(app.clone(), op, false));
    Ok(view)
}

// A missing exit result means recovery. Never infer updater success from
// readiness, even when the launcher has not changed.
async fn qualify(app: &App, op: &mut Update, exit: Option<Result<(), String>>) -> Result<(), String> {
    op.pid = None;
    op.process_settled = true;
    op.requires_qualification = true;
    op.phase = "qualifying".into();
    op.detail = "Checking runner readiness before allowing dispatch".into();
    let interrupted = exit.is_none();
    if let Some(result) = exit {
        op.updater_error = result.err();
    }
    app.store.lock().unwrap().save_update(op)?;

    // Keep the qualifying claim across the short backoff. Check now can
    // reclaim a failed hold once this worker exhausts its probes.
    let mut delays = [1, 2].into_iter();
    let actual = loop {
        if !app.persistence_available()
            || app.shutdown_requested.load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err("Deck stopped before verifying runner readiness".into());
        }
        match verify_runner(app, op).await {
            Ok(actual) => break actual,
            Err(error) => {
                let Some(seconds) = delays.next().filter(|_| app.persistence_available()) else {
                    return Err(error);
                };
                op.detail = format!("Readiness check failed: {error}. Retrying in {seconds}s.");
                app.store.lock().unwrap().save_update(op)?;
                tokio::time::sleep(Duration::from_secs(seconds)).await;
            }
        }
    };
    let store = app.store.lock().unwrap();
    // Qualification owns the outer transaction. A nested savepoint could
    // report success before the shared connection has committed.
    let tx = store
        .conn
        .unchecked_transaction()
        .map_err(|_| "Cannot begin runner qualification")?;
    let result = (|| {
        if op.target == "codex" {
            crate::runner_management::publish_qualified_update(
                &store, &op.identity.path, &op.identity.resolved, &op.identity.digest, &actual.digest,
            )?;
        }
        let mut qualified = op.clone();
        if let Some(error) = &op.updater_error {
            qualified.phase = "failed".into();
            qualified.detail.clone_from(error);
        } else if interrupted {
            qualified.phase = "interrupted".into();
            qualified.detail =
                "Updater outcome was interrupted. Deck verified the installed runner is ready.".into();
        } else {
            qualified.phase = "applied".into();
            qualified.detail = "Runner update and Deck readiness check completed".into();
        }
        qualified.requires_qualification = false;
        qualified.result_qualified = true;
        store.save_update(&qualified)?;
        Ok::<_, String>(qualified)
    })();
    let qualified = match result {
        Ok(qualified) => qualified,
        Err(error) => {
            if tx.rollback().is_err() || !store.conn.is_autocommit() {
                app.storage_failed();
            }
            return Err(error);
        }
    };
    // rusqlite rolls back on drop if COMMIT fails. Treat any uncertainty
    // as a storage failure before another worker can acquire the store.
    if tx.commit().is_err() || !store.conn.is_autocommit() {
        app.storage_failed();
        return Err("Cannot commit runner qualification".into());
    }
    *op = qualified;
    Ok(())
}

async fn verify_runner(app: &App, op: &mut Update) -> Result<Identity, String> {
    let actual = identify(app, &op.target).await?;
    if op.identity.path != actual.path {
        return Err("The selected runner path changed during maintenance".into());
    }
    op.result = Some(actual.clone());
    op.installed = Some(version(&actual).await?);
    app.store.lock().unwrap().save_update(op).inspect_err(|_| app.storage_failed())?;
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
    Ok(actual)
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
    match op.target.as_str() {
        "codex" => app.retire_codex_installation(|path| op.identity.matches_path(path)).await?,
        "claude" => app.claude_reuse.retire_all().await?,
        "opencode" => app.opencode_reuse.retire_all().await?,
        _ => {}
    }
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
        op.boot =
            Some(crate::platform::process::boot_id().map_err(|_| "Cannot identify host boot")?);
        op.phase = "spawning".into();
        op.requires_qualification = true;
        op.recovery_deadline_ms = Some(now() + TIMEOUT.as_millis() as u64);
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
    if result.as_ref().is_err_and(|error| error == SPAWN_FAILED) {
        op.requires_qualification = false;
        return result;
    }
    if result
        .as_ref()
        .err()
        .is_some_and(|error| error == "Runner updater process cleanup is unresolved")
    {
        op.phase = "recovering".into();
        return result;
    }
    qualify(app, op, Some(result)).await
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
        let file = dir.file(&op.id, false)
            .map_err(|_| "Updater process record is unavailable. Use Check now to recheck.")?;
        if fs2::FileExt::try_lock_shared(&file).is_ok() {
            let mut record = Vec::new();
            file.take(5).read_to_end(&mut record)
                .map_err(|_| "Cannot read updater process identity")?;
            if record.is_empty() {
                return Ok(None);
            }
            let bytes = record.try_into().map_err(|_| "Invalid updater process identity")?;
            let pid = i32::from_ne_bytes(bytes);
            if pid <= 1 {
                return Err("Invalid updater process identity".into());
            }
            return Ok(Some(pid));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

const RECOVERY_RECHECK: Duration = Duration::from_secs(2);

async fn recover(app: &App, op: &mut Update) -> Result<(), String> {
    if op.phase == "waiting" {
        op.phase = "interrupted".into();
        op.detail = "Deck restarted before the updater started".into();
        return app.store.lock().unwrap().save_update(op);
    }
    let new_boot = op.boot.as_ref().zip(crate::platform::process::boot_id().ok().as_ref())
        .is_some_and(|(previous, current)| previous != current);
    if !op.process_settled && !new_boot {
        op.requires_qualification = true;
        let pid = match op.pid {
            Some(pid) if pid > 1 => Some(pid),
            Some(_) => return Err("Invalid updater process identity. Check now to recheck.".into()),
            None => tokio::time::timeout(RECOVERY_RECHECK, previous_pid(app, op)).await
                .map_err(|_| "Updater process record is still locked. Check now to recheck.")??,
        };
        if let Some(pid) = pid {
            op.phase = "recovering".into();
            op.pid = Some(pid);
            op.detail = "Waiting for the previous updater process group to stop".into();
            app.store.lock().unwrap().save_update(op)?;
            // A persisted PID can be recycled and the leader can exit before its
            // children. Only observe the group after restart. Never signal it.
            let wait = op.recovery_deadline_ms
                .map(|deadline| Duration::from_millis(deadline.saturating_sub(now())))
                .unwrap_or(RECOVERY_RECHECK).min(RECOVERY_RECHECK);
            let deadline = tokio::time::Instant::now() + wait;
            while !crate::claude::process_group_stopped(pid) {
                if tokio::time::Instant::now() >= deadline {
                    return Err(format!("Updater process or group {pid} is still active or unverifiable. Use Check now to recheck."));
                }
                tokio::time::sleep_until(deadline.min(tokio::time::Instant::now() + Duration::from_millis(100))).await;
            }
        }
    }
    qualify(app, op, None).await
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
        op.detail = if op.requires_qualification && !op.process_settled {
            format!("Updater settlement unconfirmed. {error}")
        } else if let Some(failure) = &op.updater_error {
            format!("{failure}. Readiness check failed: {error}")
        } else {
            error
        };
        let store = app.store.lock().unwrap();
        if !app.persistence_available()
            || !store.conn.is_autocommit()
            || store.save_update(&op).is_err()
        {
            app.storage_failed();
            return;
        }
    }
    app.runner_runtime.lock().unwrap().observation_invalidated = true;
    app.pump_queue();
    start_checks(&app, false);
}

pub fn recover_updates(app: &App) -> Result<(), String> {
    let pending = {
        let store = app.store.lock().unwrap();
        let pending = store.held_updates()?;
        let mut claimed = Vec::new();
        for mut op in pending {
            // A startup check and Check now must not both claim a failed receipt.
            if op.phase == "failed" {
                op.phase = "recovering".into();
                store.save_update(&op)?;
            }
            claimed.push(op);
        }
        claimed
    };
    for op in pending {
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
