//! Local dictation. Browser values never choose paths, URLs or engine flags.
use crate::{
    managed_tools::Directory,
    platform::fs::{probe_entry, read_dir_fd},
    server::App,
};
use axum::{
    Json,
    extract::{Request, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{
    os::unix::fs::MetadataExt,
    path::{Path as FsPath, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{Mutex as AsyncMutex, watch};
mod discovery;
pub(crate) mod legacy;
mod protocol;
use protocol::{Model, Preferences};
mod runtime;
pub(crate) mod setup;
#[cfg(test)]
mod tests;
#[cfg(not(test))]
use crate::migration::fs::unlink_entry;
#[cfg(not(test))]
use std::fs::remove_dir_all;
#[cfg(test)]
use tests::{remove_dir_all, unlink_entry};
const MAX_BYTES: usize = 10 * 1024 * 1024;
type Result<T> = std::result::Result<T, &'static str>;
fn parse_wav(b: &[u8]) -> Result<u64> {
    if b.len() > MAX_BYTES {
        return Err("dictation-audio-too-large");
    }
    let fail = "dictation-audio-format";
    if b.len() < 44
        || &b[..4] != b"RIFF"
        || &b[8..12] != b"WAVE"
        || u32::from_le_bytes(b[4..8].try_into().unwrap()) as usize != b.len() - 8
    {
        return Err(fail);
    }
    let mut fmt = false;
    let mut data = None;
    let mut i = 12;
    while i < b.len() {
        if b.len() - i < 8 {
            return Err(fail);
        }
        let size = u32::from_le_bytes(b[i + 4..i + 8].try_into().unwrap()) as usize;
        let start = i + 8;
        let end = start
            .checked_add(size)
            .filter(|e| *e <= b.len())
            .ok_or(fail)?;
        if &b[i..i + 4] == b"fmt " {
            if fmt
                || size != 16
                || b[start..end] != [1, 0, 1, 0, 128, 62, 0, 0, 0, 125, 0, 0, 2, 0, 16, 0]
            {
                return Err(fail);
            }
            fmt = true;
        }
        if &b[i..i + 4] == b"data" {
            if data.is_some() || !size.is_multiple_of(2) {
                return Err(fail);
            }
            data = Some(size);
        }
        i = end + size % 2;
        if i > b.len() {
            return Err(fail);
        }
    }
    let size = data.filter(|_| fmt).ok_or(fail)?;
    // Compare samples before truncating fractional milliseconds at the duration boundary.
    if size < 9600 {
        return Err("dictation-audio-too-short");
    }
    if size > 9600000 {
        return Err("dictation-audio-too-long");
    }
    Ok(size as u64 / 32)
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Identity {
    dev: u64,
    ino: u64,
    size: u64,
    mtime: i64,
    mtime_ns: i64,
    ctime: i64,
    ctime_ns: i64,
    mode: u32,
    uid: u32,
    links: u64,
}
impl Identity {
    fn of(m: &std::fs::Metadata) -> Self {
        Self {
            dev: m.dev(),
            ino: m.ino(),
            size: m.len(),
            mtime: m.mtime(),
            mtime_ns: m.mtime_nsec(),
            ctime: m.ctime(),
            ctime_ns: m.ctime_nsec(),
            mode: m.mode(),
            uid: m.uid(),
            links: m.nlink(),
        }
    }
}

const SETTINGS: &str = "handy.json";
const UNSAFE: &str = "dictation-unsafe-path";
const BAD_SETTINGS: &str = "dictation-settings-invalid";

#[derive(Clone)]
struct LastRun {
    metadata: Value,
    cleanup_warning: Option<&'static str>,
}

#[derive(Default)]
struct Observation {
    prefs: Preferences,
    tool: Option<discovery::Tool>,
    version: Option<String>,
    #[cfg(target_os = "macos")]
    signature_checked: bool,
    models: Vec<Model>,
    checked: Option<Instant>,
    refreshed: bool,
    checked_at: u128,
    catalog_ok: bool,
    platform: &'static str,
    suspended: Option<(Vec<Model>, LastRun)>,
    graphical: bool,
    error: Option<&'static str>,
    last: Option<LastRun>,
}

impl Observation {
    fn installed(&self, id: &str) -> bool {
        self.models.iter().any(|m| m.ready() && m.id == id)
    }
    fn unavailable(&self) -> Option<&'static str> {
        if !self.prefs.enabled {
            return Some("dictation-disabled");
        }
        if !self.catalog_ok {
            return Some(self.error.unwrap_or("dictation-unavailable"));
        }
        if self
            .prefs
            .selected
            .as_deref()
            .is_some_and(|id| !self.installed(id))
        {
            return Some("dictation-model-missing");
        }
        if !self.models.iter().any(Model::ready) {
            return Some("dictation-no-models");
        }
        None
    }

    fn summary(&self, active: bool) -> Value {
        let unavailable = self.unavailable();
        let code = self.error.or(unavailable);
        let state = if !self.prefs.enabled {
            "disabled"
        } else {
            match code {
                Some("dictation-missing") => "missing",
                Some("dictation-invalid") => "invalid",
                Some("dictation-incompatible" | "dictation-engine-invalid-output") => {
                    "incompatible"
                }
                Some("dictation-display") => "display",
                Some("dictation-dependencies") => "dependencies",
                Some("dictation-no-models") => "no-models",
                Some("dictation-model-missing") => "model-missing",
                Some("dictation-changed") => "changed",
                Some("dictation-unavailable") if self.tool.is_some() => "discovered",
                Some(_) => "error",
                None if self.last.is_some() => "verified",
                None => "unverified",
            }
        };
        let mut value = json!({"enabled":self.prefs.enabled,"active":active,"available":unavailable.is_none(),
            "state":state,"selected":self.prefs.selected,"models":self.models,
            "platform":discovery::platform(),"arch":std::env::consts::ARCH});
        if let Some(tool) = &self.tool {
            value["path"] = json!(tool.path);
            value["source"] = json!(tool.source);
        }
        if let Some(version) = &self.version {
            value["version"] = json!(version);
        }
        if let Some(last) = &self.last {
            value["lastRun"] = last.metadata.clone();
            if let Some(code) = last.cleanup_warning {
                value["cleanupWarning"] = json!(code);
            }
        }
        if let Some(code) = code {
            value["code"] = json!(code)
        }
        if self.checked_at != 0 {
            value["checkedAt"] = json!(self.checked_at)
        }
        value
    }
}

pub(crate) struct Service {
    root: Directory,
    tmp: Directory,
    engine_override: Option<PathBuf>,
    info: Mutex<Observation>,
    // Cleared only by a complete read-only refresh under the lease.
    unresolved_audio: AtomicBool,
    serial: Arc<AsyncMutex<()>>,
    #[cfg(test)]
    cleanup_gate: Mutex<Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>>,
    #[cfg(test)]
    graphical: bool,
}
#[derive(Clone, Copy, PartialEq)]
enum ScratchScan {
    Recover,
    Inspect,
}
const REFRESH_ENTRY_LIMIT: usize = 256;
const LEGACY_OUTPUTS: &[&str] = &["result.json", "full.json"];

struct Lease {
    _file: crate::managed_tools::OwnedLock,
    _serial: tokio::sync::OwnedMutexGuard<()>,
}

impl Service {
    fn open(path: &FsPath) -> Result<Arc<Self>> {
        let root = Directory::open_root(path).map_err(|_| UNSAFE)?;
        let tmp = root.directory("tmp", true).map_err(|_| UNSAFE)?;
        let service = Arc::new(Self {
            root,
            tmp,
            info: Mutex::default(),
            unresolved_audio: AtomicBool::new(false),
            serial: Arc::default(),
            engine_override: std::env::var_os("DECK_HANDY_CLI").map(PathBuf::from),
            #[cfg(test)]
            cleanup_gate: Mutex::default(),
            #[cfg(test)]
            graphical: discovery::graphical(),
        });
        let _lease = service.lease()?;
        service.unresolved_audio.store(
            service.scan_scratch(ScratchScan::Recover)?,
            Ordering::Release,
        );
        service.info.lock().unwrap().prefs = service.read_settings()?;
        Ok(service)
    }
    // Both callers hold the lease. Only startup may remove abandoned files.
    fn scan_scratch(&self, mode: ScratchScan) -> Result<bool> {
        let inspect = mode == ScratchScan::Inspect;
        let stamp = || {
            self.tmp
                .0
                .metadata()
                .map(|m| Identity::of(&m))
                .map_err(|_| UNSAFE)
        };
        let before = if inspect { Some(stamp()?) } else { None };
        let entries = read_dir_fd(&self.tmp.0).map_err(|_| UNSAFE)?;
        let mut unresolved = false;
        for (index, entry) in entries.enumerate() {
            if inspect && index >= REFRESH_ENTRY_LIMIT {
                return Ok(true);
            }
            let entry = entry.map_err(|_| UNSAFE)?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let legacy = name.strip_prefix("clip-").is_some_and(|suffix| {
                suffix.len() == 6 && suffix.bytes().all(|c| c.is_ascii_alphanumeric())
            });
            if !legacy
                && !name.strip_prefix("handy-").is_some_and(|suffix| {
                    uuid::Uuid::try_parse(suffix).is_ok_and(|id| id.to_string() == suffix)
                })
            {
                continue;
            }
            let Ok(dir) = self.tmp.existing_dir(name) else {
                unresolved |=
                    legacy || inspect || !entry.file_type().is_ok_and(|kind| !kind.is_dir());
                continue;
            };
            let outputs = if legacy { LEGACY_OUTPUTS } else { &[] };
            let sensitive =
                || audio_may_remain(&dir) || outputs.iter().any(|file| may_exist(&dir, file));
            let trusted = || {
                matches_private(&self.root, "tmp", &self.tmp.0)
                    && matches_private(&self.tmp, name, &dir.0)
            };
            if inspect {
                if sensitive() || !trusted() {
                    return Ok(true);
                }
                continue;
            }
            if let Ok(audio) = dir.file("audio.wav", false) {
                // Legacy Deck created the WAV first. Pin all outputs before cleanup
                // and remove the WAV last so interrupted recovery retains that evidence.
                let mut files = Vec::new();
                for &file in outputs {
                    if may_exist(&dir, file) {
                        files.push((file, dir.file(file, false)));
                    }
                }
                #[cfg(test)]
                tests::before_unlink();
                let owned = || trusted() && matches_private(&dir, "audio.wav", &audio);
                let removed = files.into_iter().all(|(file, held)| {
                    held.is_ok_and(|held| {
                        owned()
                            && matches_private(&dir, file, &held)
                            && unlink_entry(&dir.0, file.as_ref(), false).is_ok()
                    })
                });
                if !removed
                    || !owned()
                    || unlink_entry(&dir.0, "audio.wav".as_ref(), false)
                        .is_err_and(|e| e.kind() != std::io::ErrorKind::NotFound)
                {
                    unresolved = true;
                    continue;
                }
            } else if legacy || audio_may_remain(&dir) {
                // An output name alone cannot establish ownership.
                unresolved |= sensitive();
                continue;
            }
            // Unknown contents stay in place. A late recording also prevents rmdir.
            if !trusted() {
                unresolved = true;
            } else if let Err(error) = unlink_entry(&self.tmp.0, name.as_ref(), true) {
                unresolved |= !matches!(error.raw_os_error(), Some(libc::ENOTEMPTY | libc::EEXIST))
                    || sensitive()
                    || !trusted();
            }
        }
        if let Some(before) = before {
            unresolved |= before != stamp()? || !matches_private(&self.root, "tmp", &self.tmp.0);
        }
        Ok(unresolved)
    }
    fn lease(&self) -> Result<Lease> {
        let serial = self
            .serial
            .clone()
            .try_lock_owned()
            .map_err(|_| "dictation-busy")?;
        let file = self
            .root
            .lock("operation.lock")
            .map_err(|_| "dictation-busy")?;
        Ok(Lease {
            _serial: serial,
            _file: crate::managed_tools::OwnedLock(file),
        })
    }

    fn read_settings(&self) -> Result<Preferences> {
        let path = self.root.path().map_err(|_| UNSAFE)?.join(SETTINGS);
        if path
            .symlink_metadata()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            return Ok(Preferences::default());
        }
        let bytes = self.root.bytes(SETTINGS, 4096).map_err(|_| BAD_SETTINGS)?;
        let prefs: Preferences = serde_json::from_slice(&bytes).map_err(|_| BAD_SETTINGS)?;
        if prefs
            .selected
            .as_deref()
            .is_some_and(|id| !protocol::valid_id(id))
        {
            return Err(BAD_SETTINGS);
        }
        Ok(prefs)
    }
    fn persist(&self, prefs: &Preferences) -> Result<()> {
        let bytes = serde_json::to_vec(prefs).map_err(|_| BAD_SETTINGS)?;
        let n = format!(".settings-{}", uuid::Uuid::new_v4());
        let root = self.root.path().map_err(|_| "dictation-unsafe-path")?;
        self.root
            .write(&n, &bytes)
            .map_err(|_| "dictation-disk-full")?;
        let result = std::fs::rename(root.join(&n), root.join(SETTINGS))
            .map_err(|_| "dictation-settings-invalid");
        let _ = std::fs::remove_file(root.join(n));
        result?;
        self.root.0.sync_all().map_err(|_| BAD_SETTINGS)
    }
}
// Compare the no-follow entry with the still-open validated object immediately
// before unlinkat. A rename must never redirect cleanup through a new parent.
fn matches_private(parent: &Directory, name: &str, held: &std::fs::File) -> bool {
    let Ok(meta) = held.metadata() else {
        return false;
    };
    probe_entry(&parent.0, name.as_ref(), false).is_ok_and(|entry| {
        (entry.dev, entry.ino) == (meta.dev(), meta.ino())
            && entry.uid == unsafe { libc::geteuid() }
            && entry.mode & 0o077 == 0
            && (entry.is_dir() || (entry.is_file() && entry.links == 1))
    })
}

// Only ENOENT through the original directory proves absence.
fn audio_may_remain(dir: &Directory) -> bool {
    may_exist(dir, "audio.wav")
}

fn may_exist(dir: &Directory, name: &str) -> bool {
    !probe_entry(&dir.0, name.as_ref(), false)
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

// Keep the lease through bounded cleanup. Startup recovers abandoned recordings.
async fn remove_owned(path: &FsPath) -> Result<()> {
    for _ in 0..5 {
        match remove_dir_all(path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
    Err(UNSAFE)
}

fn admitted(app: &App) -> Result<()> {
    crate::web_identity::authorize()?;
    if app.shutdown_requested.load(Ordering::SeqCst) || !app.persistence_available() {
        Err("daemon-stopping")
    } else {
        Ok(())
    }
}
async fn service(app: &App) -> Result<Arc<Service>> {
    admitted(app)?;
    app.dictation
        .get_or_try_init(|| async {
            let root = app
                .artifact_root()
                .map_err(|_| "dictation-unavailable")?
                .join("dictation");
            Service::open(&root)
        })
        .await
        .cloned()
}
struct RequestError {
    code: &'static str,
    cleanup_warning: Option<&'static str>,
}

impl From<&'static str> for RequestError {
    fn from(code: &'static str) -> Self {
        Self {
            code,
            cleanup_warning: None,
        }
    }
}

fn response(r: std::result::Result<Value, impl Into<RequestError>>) -> Response {
    match r {
        Ok(v) => Json(v).into_response(),
        Err(error) => {
            let RequestError {
                code,
                cleanup_warning,
            } = error.into();
            let status = match code {
                "device-required" => 403,
                "dictation-busy" => 429,
                "dictation-engine-unavailable" => 503,
                "dictation-timeout" => 504,
                "dictation-install-failed"
                | "dictation-open-failed"
                | "dictation-engine-failed"
                | "dictation-engine-invalid-output"
                | "dictation-engine-output-limit" => 502,
                "daemon-stopping" => 503,
                "dictation-audio-format" => 415,
                "dictation-audio-too-large" | "dictation-audio-too-long" => 413,
                "dictation-audio-too-short" => 422,
                "dictation-setup-invalid"
                | "dictation-settings-invalid"
                | "dictation-model-invalid" => 400,
                "dictation-cancelled" => 408,
                _ => 409,
            };
            let mut body = json!({"ok":false,"code":code});
            if let Some(warning) = cleanup_warning {
                body["cleanupWarning"] = json!(warning);
            }
            (StatusCode::from_u16(status).unwrap(), Json(body)).into_response()
        }
    }
}
struct CancelOnDrop(watch::Sender<bool>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        let _ = self.0.send(true);
    }
}
// The detached owner retains its lease and tempfiles through confirmed process cleanup.
async fn owned<F, Fut, E>(app: App, f: F) -> Response
where
    F: FnOnce(App, watch::Receiver<bool>) -> Fut + Send + 'static,
    Fut: Future<Output = std::result::Result<Value, E>> + Send + 'static,
    E: Into<RequestError> + Send + 'static,
{
    let (sender, receiver) = watch::channel(false);
    let _guard = CancelOnDrop(sender);
    let task = tokio::spawn(crate::web_identity::inherit(f(app, receiver)));
    match task.await {
        Ok(result) => response(result),
        Err(_) => response(Err("dictation-unavailable")),
    }
}
pub(crate) async fn transcribe(State(app): State<App>, request: Request) -> Response {
    if !request
        .headers()
        .get("content-type")
        .and_then(|s| s.to_str().ok())
        .is_some_and(|s| {
            s.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("audio/wav")
        })
    {
        return response(Err("dictation-audio-format"));
    }
    if ["x-deck-dictation-prompt", "x-deck-dictation-sequence"]
        .iter()
        .any(|name| request.headers().contains_key(*name))
    {
        return response(Err("dictation-upgrade-required"));
    }
    owned(app, move |app, mut cancel| async move {
        let s = service(&app).await?;
        let _lease = s.lease()?;
        admitted(&app)?;
        let read = axum::body::to_bytes(request.into_body(), MAX_BYTES);
        let bytes = tokio::select! {
            result = tokio::time::timeout(Duration::from_secs(90), read) =>
                result.map_err(|_| "dictation-audio-too-large")?.map_err(|_| "dictation-audio-too-large")?,
            _ = cancel.changed() => return Err("dictation-cancelled".into()),
            code = stopping(&app) => return Err(code.into()),
        };
        s.perform(&app, &bytes, &mut cancel).await
    }).await
}

async fn stopping(app: &App) -> &'static str {
    loop {
        if let Err(code) = admitted(app) {
            return code;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[derive(PartialEq)]
enum Probe {
    Passive,
    Refresh,
    Prepare(Duration),
    Recheck,
    Validate,
}

impl Observation {
    fn reusable(&self, probe: &Probe) -> bool {
        // A clip can last five minutes. Count catalog age at capture start
        // without extending the lifetime of the observation for later jobs.
        let ttl = match probe {
            Probe::Refresh if self.refreshed => Duration::from_millis(250),
            Probe::Passive if self.unavailable().is_some() => Duration::from_secs(10),
            Probe::Passive => Duration::from_secs(180),
            Probe::Prepare(audio) if self.unavailable().is_none() => {
                Duration::from_secs(180) + *audio
            }
            _ => return false,
        };
        self.checked.is_some_and(|t| t.elapsed() < ttl)
    }
}

impl Service {
    fn graphical(&self) -> bool {
        #[cfg(not(test))]
        return discovery::graphical();
        #[cfg(test)]
        return self.graphical;
    }

    fn snapshot(&self, active: bool) -> Result<Value> {
        let mut value = self.info.lock().unwrap().summary(active);
        if self.unresolved_audio.load(Ordering::Acquire) {
            value["cleanupWarning"] = json!(UNSAFE);
        }
        if let Some(language) = legacy::language_in(&self.root) {
            value["legacyLanguage"] = json!(language);
        }
        Ok(value)
    }

    // The lease serializes writers. Return true only when reusing the catalog,
    // so an unexpected default can trigger at most one fresh listing.
    async fn reconcile(
        &self,
        app: &App,
        prefs: Preferences,
        probe: Probe,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<bool> {
        if let Some(mut next) = self.observe(app, prefs, probe, cancel).await? {
            let current = self.read_settings()?;
            if current != next.prefs {
                *self.info.lock().unwrap() = Observation {
                    prefs: current,
                    ..Default::default()
                };
                return Err("dictation-changed");
            }
            if (next.catalog_ok || next.suspended.is_some())
                && next.tool.as_ref().is_some_and(|tool| tool.check().is_err())
            {
                next = Observation {
                    prefs: current,
                    error: Some("dictation-changed"),
                    ..Default::default()
                };
            }
            *self.info.lock().unwrap() = next;
            return Ok(false);
        }
        Ok(true)
    }
    async fn observe(
        &self,
        app: &App,
        prefs: Preferences,
        probe: Probe,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<Option<Observation>> {
        admitted(app)?;
        let found = discovery::find(self.engine_override.as_deref());
        let graphical = self.graphical();
        let tool = found.as_ref().ok();
        let error = found
            .as_ref()
            .err()
            .copied()
            .or_else(|| (!graphical).then_some("dictation-display"));
        let mut next = Observation {
            prefs,
            tool: tool.cloned(),
            refreshed: probe == Probe::Refresh,
            platform: discovery::platform(),
            graphical,
            error,
            ..Default::default()
        };
        {
            let mut prev = self.info.lock().unwrap();
            let same_inputs = prev.tool == next.tool
                && prev.platform == next.platform
                && prev.prefs.selected == next.prefs.selected
                && prev.graphical == graphical
                && (tool.is_some() || prev.error == error);
            let same = same_inputs && prev.prefs.enabled == next.prefs.enabled;
            if same && prev.reusable(&probe) {
                return Ok(None);
            }
            // The lease keeps the prior observation stable until a probe commits.
            // Publish changed inputs immediately so busy readers cannot see stale verification.
            if !same {
                // An enable toggle hides the run until a fresh catalog confirms it.
                let mut pending = Observation {
                    platform: next.platform,
                    prefs: next.prefs.clone(),
                    tool: next.tool.clone(),
                    graphical,
                    error,
                    ..Default::default()
                };
                if same_inputs {
                    pending.version = prev.version.clone();
                    pending.suspended = prev.suspended.take().or_else(|| {
                        prev.last
                            .take()
                            .map(|run| (std::mem::take(&mut prev.models), run))
                    });
                }
                *prev = pending;
            }
        }
        #[cfg(target_os = "macos")]
        if let Some(tool) = tool {
            match tool.bundle_version(app, cancel).await {
                Ok(version) => {
                    next.signature_checked = true;
                    next.version = version;
                }
                Err(code @ ("dictation-cancelled" | "daemon-stopping" | "device-required")) => {
                    return Err(code);
                }
                Err(code) => next.error = Some(code),
            }
        }
        let mut catalog_inconclusive = false;
        if next.prefs.enabled || probe == Probe::Validate {
            if let Some(tool) = tool.filter(|_| next.error.is_none()) {
                match runtime::run(
                    app,
                    tool,
                    &["--list-models", "--json"],
                    cancel,
                    Duration::from_secs(60),
                )
                .await
                .and_then(|out| protocol::catalog(&out))
                {
                    Ok(models) => {
                        next.models = models;
                        next.catalog_ok = true;
                    }
                    Err(code @ ("dictation-cancelled" | "daemon-stopping" | "device-required")) => {
                        return Err(code);
                    }
                    Err(code) => {
                        catalog_inconclusive = !matches!(
                            code,
                            "dictation-changed"
                                | "dictation-invalid"
                                | "dictation-incompatible"
                                | "dictation-dependencies"
                        );
                        next.error = Some(code);
                    }
                }
            }
        }
        {
            let previous = self.info.lock().unwrap();
            if (next.error.is_none() || catalog_inconclusive) && previous.version == next.version {
                if let Some((models, run)) = &previous.suspended {
                    // An inconclusive listing cannot confirm or disprove the suspended run.
                    if !next.catalog_ok || (!next.prefs.enabled && next.models == *models) {
                        next.suspended = previous.suspended.clone();
                    } else if next.prefs.enabled && next.models == *models {
                        next.last = Some(run.clone());
                    }
                } else if next.catalog_ok && previous.models == next.models {
                    next.last = previous.last.clone();
                }
            }
        }
        next.checked = Some(Instant::now());
        next.checked_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        Ok(Some(next))
    }

    fn cleanup_pending(&self) -> bool {
        let info = self.info.lock().unwrap();
        self.unresolved_audio.load(Ordering::Acquire)
            || info
                .last
                .as_ref()
                .is_some_and(|run| run.cleanup_warning.is_some())
            || info
                .suspended
                .as_ref()
                .is_some_and(|(_, run)| run.cleanup_warning.is_some())
    }

    async fn summary(
        &self,
        app: &App,
        cancel: &mut watch::Receiver<bool>,
        probe: Probe,
    ) -> Result<Value> {
        admitted(app)?;
        let Ok(_lease) = self.lease() else {
            return self.snapshot(true);
        };
        let refresh = probe == Probe::Refresh;
        self.reconcile(app, self.read_settings()?, probe, cancel)
            .await?;
        if refresh && self.cleanup_pending() && self.scan_scratch(ScratchScan::Inspect) == Ok(false)
        {
            let mut info = self.info.lock().unwrap();
            if let Some(last) = &mut info.last {
                last.cleanup_warning = None;
            }
            if let Some((_, run)) = &mut info.suspended {
                run.cleanup_warning = None;
            }
            self.unresolved_audio.store(false, Ordering::Release);
        }
        self.snapshot(false)
    }

    async fn perform(
        &self,
        app: &App,
        bytes: &[u8],
        cancel: &mut watch::Receiver<bool>,
    ) -> std::result::Result<Value, RequestError> {
        let audio_ms = parse_wav(bytes)?;
        let prefs = self.read_settings()?;
        let cached = self
            .reconcile(
                app,
                prefs.clone(),
                Probe::Prepare(Duration::from_millis(audio_ms)),
                cancel,
            )
            .await?;
        let tool = {
            let info = self.info.lock().unwrap();
            if let Some(code) = info.unavailable() {
                return Err(code.into());
            }
            info.tool.clone().ok_or("dictation-missing")?
        };
        let name = format!("handy-{}", uuid::Uuid::new_v4());
        let path = self.tmp.path().map_err(|_| UNSAFE)?.join(&name);
        let dir = self.tmp.directory(&name, true).map_err(|_| UNSAFE)?;
        let result = async {
            dir.write("audio.wav", bytes)
                .map_err(|_| "dictation-disk-full")?;
            let audio = dir.file("audio.wav", false).map_err(|_| UNSAFE)?;
            let file = crate::platform::fs::real_path(&audio).map_err(|_| UNSAFE)?;
            let expected = audio.metadata().map_err(|_| UNSAFE)?;
            let actual = file.symlink_metadata().map_err(|_| UNSAFE)?;
            if !file.is_absolute()
                || !file.ends_with(FsPath::new(&name).join("audio.wav"))
                || Identity::of(&actual) != Identity::of(&expected)
            {
                return Err(UNSAFE);
            }
            let mut args = vec!["--transcribe-file", file.to_str().ok_or(UNSAFE)?, "--json"];
            if let Some(id) = prefs.selected.as_deref() {
                args.extend(["--model", id]);
            }
            let start = Instant::now();
            let timeout = Duration::from_millis((audio_ms * 6).clamp(60_000, 600_000));
            let output = runtime::run(app, &tool, &args, cancel, timeout).await?;
            let result = protocol::transcript(&output, prefs.selected.as_deref())?;
            // Handy may have switched to a newly downloaded default. Confirm
            // membership once, without sending the recording a second time.
            if cached
                && prefs.selected.is_none()
                && !self.info.lock().unwrap().installed(&result.model)
            {
                tool.check()?;
                self.reconcile(app, prefs.clone(), Probe::Recheck, cancel)
                    .await?;
            }
            let info = self.info.lock().unwrap();
            if info.tool.as_ref() != Some(&tool) {
                return Err("dictation-changed");
            }
            if !info.catalog_ok {
                return Err(info.error.unwrap_or("dictation-unavailable"));
            }
            if !info.installed(&result.model) {
                return Err("dictation-engine-invalid-output");
            }
            let mut run = json!({
                "modelId": result.model,
                "audioMs": audio_ms,
                "elapsedMs": start.elapsed().as_millis()
            });
            if let Some(backend) = result.bound_backend {
                run["backend"] = json!(backend);
            }
            let metadata = run.clone();
            run["text"] = json!(result.text);
            run["ok"] = json!(true);
            Ok((metadata, run))
        }
        .await;
        if let Err(code) = result {
            if !matches!(
                code,
                "dictation-cancelled"
                    | "daemon-stopping"
                    | "device-required"
                    | "dictation-disk-full"
                    | UNSAFE
            ) {
                let mut info = self.info.lock().unwrap();
                info.error = Some(code);
                info.last = None;
                info.catalog_ok = false;
                info.checked = None;
            }
        }
        // Cleanup still owns the lease. Its failure must not invite a replay of valid audio.
        let cleanup_warning = remove_owned(&path).await.err();
        if cleanup_warning.is_some() && audio_may_remain(&dir) {
            self.unresolved_audio.store(true, Ordering::Release);
        }
        let failure = |code| RequestError {
            code,
            cleanup_warning,
        };
        let (metadata, mut run) = result.map_err(failure)?;
        self.info.lock().unwrap().last = Some(LastRun {
            metadata,
            cleanup_warning,
        });
        if let Some(code) = cleanup_warning {
            run["code"] = json!(code);
        }
        admitted(app).map_err(failure)?;
        if *cancel.borrow() {
            return Err(failure("dictation-cancelled"));
        }
        Ok(run)
    }
}

pub(crate) async fn summary(State(app): State<App>) -> Response {
    owned(app, |app, mut cancel| async move {
        service(&app)
            .await?
            .summary(&app, &mut cancel, Probe::Passive)
            .await
    })
    .await
}
pub(crate) async fn refresh(State(app): State<App>) -> Response {
    owned(app, |app, mut cancel| async move {
        service(&app)
            .await?
            .summary(&app, &mut cancel, Probe::Refresh)
            .await
    })
    .await
}
pub(crate) async fn test(State(app): State<App>) -> Response {
    owned(app, |app, mut cancel| async move {
        let s = service(&app).await?;
        let _lease = s.lease()?;
        s.perform(&app, &protocol::wav(16000), &mut cancel).await?;
        s.snapshot(false).map_err(RequestError::from)
    })
    .await
}
pub(crate) async fn settings(
    State(app): State<App>,
    body: std::result::Result<Json<Preferences>, axum::extract::rejection::JsonRejection>,
) -> Response {
    owned(app, move |app, mut cancel| async move {
        let Json(prefs) = body.map_err(|_| BAD_SETTINGS)?;
        let s = service(&app).await?;
        let _lease = s.lease()?;
        let current = s.read_settings()?;
        let mut validated = false;
        if let Some(id) = prefs
            .selected
            .as_deref()
            .filter(|_| prefs.selected != current.selected)
        {
            if !protocol::valid_id(id) || !prefs.enabled {
                return Err("dictation-model-invalid");
            }
            // Refresh the persisted selection first. A rejected choice can still
            // reveal a changed catalog or a provider failure.
            s.reconcile(&app, current.clone(), Probe::Validate, &mut cancel)
                .await?;
            let info = s.info.lock().unwrap();
            if !info.installed(id) {
                return Err(info.error.unwrap_or("dictation-model-invalid"));
            }
            validated = true;
        }
        admitted(&app)?;
        if *cancel.borrow() {
            return Err("dictation-cancelled");
        }
        if validated && s.read_settings()? != current {
            return Err("dictation-changed");
        }
        crate::web_identity::admit()?;
        s.persist(&prefs)?;
        if validated {
            let mut info = s.info.lock().unwrap();
            info.prefs = prefs;
            info.suspended = None;
            info.last = None;
        } else {
            let probe = if prefs.enabled && !current.enabled {
                Probe::Recheck
            } else {
                Probe::Passive
            };
            s.reconcile(&app, prefs, probe, &mut cancel).await?;
        }
        s.snapshot(false)
    })
    .await
}

pub fn start(app: App) {
    tokio::spawn(async move {
        let (_tx, mut cancel) = watch::channel(false);
        if let Ok(s) = service(&app).await {
            let _ = s.summary(&app, &mut cancel, Probe::Passive).await;
        }
    });
}
pub async fn close(app: &App) {
    if let Some(s) = app.dictation.get() {
        let _drained = s.serial.lock().await;
    }
}
