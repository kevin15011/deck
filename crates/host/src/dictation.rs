//! Local dictation. Browser values never choose paths, URLs or engine flags.
use crate::{managed_tools::Directory, server::App};
use axum::{
    Json,
    extract::{Path, Request, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, PermissionsExt},
    },
    path::{Path as FsPath, PathBuf},
    sync::{Arc, Mutex, atomic::Ordering},
    time::{Duration, Instant},
};
use tokio::sync::{Mutex as AsyncMutex, watch};
mod runtime;
#[cfg(test)]
mod tests;
const ID: &str = "large-v3-turbo-q5_0";
const MAX_BYTES: usize = 10 * 1024 * 1024;
const OUTPUT_LIMIT: u64 = 1024 * 1024;
#[derive(Clone)]
struct Artifact {
    bytes: u64,
    sha: String,
    url: String,
}
fn catalog() -> Artifact {
    Artifact {
        bytes: 574041195,
        sha: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2".into(),
        url: format!(
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-{ID}.bin"
        ),
    }
}
const MODEL: &str = "ggml-large-v3-turbo-q5_0.bin";
type Result<T> = std::result::Result<T, &'static str>;

/// Whisper's encoder always processes a 30 s window (1500 positions, 20 ms each), so a
/// short dictation pays for 30 s of audio. Size the window to the clip plus a margin,
/// with a floor that keeps very short clips stable; 0 keeps whisper's full window.
fn audio_context(audio_ms: u64) -> u64 {
    const FULL: u64 = 1500;
    const MARGIN: u64 = 128;
    const FLOOR: u64 = 384;
    let positions = audio_ms.div_ceil(20) + MARGIN;
    let rounded = positions.div_ceil(64) * 64;
    if rounded >= FULL { 0 } else { rounded.max(FLOOR) }
}

// Detect whole-transcript loops without assuming that punctuation or casing repeats.
fn repeated_transcript(text: &str) -> bool {
    let words: Vec<_> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    if words.len() < 6 {
        return false;
    }
    // The longest matching prefix and suffix gives the shortest period.
    let mut prefix = vec![0; words.len()];
    for i in 1..words.len() {
        let mut length = prefix[i - 1];
        while length > 0 && words[i] != words[length] {
            length = prefix[length - 1];
        }
        prefix[i] = length + usize::from(words[i] == words[length]);
    }
    let period = words.len() - prefix[words.len() - 1];
    period >= 3 && period <= words.len() / 2 && words.len() % period == 0
}

/// whisper.cpp scales with physical cores; SMT siblings add little and can slow it.
fn dictation_threads() -> usize {
    let logical = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|info| physical_cores(&info))
        .map(|cores| cores.clamp(1, 8))
        .unwrap_or_else(|| logical.saturating_sub(1).clamp(1, 8))
}

/// Distinct (physical id, core id) pairs; None when the kernel omits topology.
fn physical_cores(cpuinfo: &str) -> Option<usize> {
    let mut cores = std::collections::HashSet::new();
    for block in cpuinfo.split("\n\n") {
        let field = |name: &str| {
            block.lines().find_map(|line| {
                let (key, value) = line.split_once(':')?;
                (key.trim() == name).then(|| value.trim().to_owned())
            })
        };
        if let Some(core) = field("core id") {
            cores.insert((field("physical id").unwrap_or_default(), core));
        }
    }
    (!cores.is_empty()).then_some(cores.len())
}
fn settings_value(value: &Value) -> Result<(bool, &str)> {
    let language = value["language"].as_str()
        .filter(|lang| matches!(*lang,"es"|"en"|"auto"))
        .ok_or("dictation-settings-invalid")?;
    if !value.is_object() || !(value["selected"].is_null() || value["selected"] == ID) {
        return Err("dictation-settings-invalid");
    }
    Ok((value["selected"]==ID,language))
}

fn copy_model(source: &mut File, mut destination: impl Write, artifact: &Artifact) -> Result<()> {
    use sha2::{Digest,Sha256};
    if source.metadata().map_err(|_|"dictation-model-invalid")?.len()!=artifact.bytes {
        return Err("dictation-model-invalid");
    }
    let mut digest=Sha256::new();
    let mut bytes=0u64;
    let mut buffer=[0;64*1024];
    loop {
        let n=source.read(&mut buffer).map_err(|_|"dictation-model-invalid")?;
        if n==0 {break;}
        bytes+=n as u64;
        if bytes>artifact.bytes {return Err("dictation-model-invalid");}
        digest.update(&buffer[..n]);
        destination.write_all(&buffer[..n]).map_err(|_|"dictation-disk-full")?;
    }
    if bytes!=artifact.bytes || format!("{:x}",digest.finalize())!=artifact.sha {
        return Err("dictation-model-invalid");
    }
    Ok(())
}

pub(crate) fn import_deck1(source: &FsPath, destination: &FsPath) -> Result<Value> {
    import_with_catalog(source,destination,catalog())
}

fn import_with_catalog(source: &FsPath, destination: &FsPath, artifact: Artifact) -> Result<Value> {
    use crate::history::migration_input as input;
    let directory=input::private_root(source).map_err(|_|"dictation-unsafe-path")?;
    let from = if input::optional_entry(&directory,"settings.json").map_err(|_|"dictation-unsafe-path")? {
        let file=input::source_file(&directory,FsPath::new("settings.json")).map_err(|_|"dictation-settings-invalid")?;
        let bytes=input::bounded(file,4096).map_err(|_|"dictation-settings-invalid")?;
        let value:Value=serde_json::from_slice(&bytes).map_err(|_|"dictation-settings-invalid")?;
        settings_value(&value)?;
        Some(value)
    } else { None };
    let source_has_model=match source.join("models").join(MODEL).symlink_metadata() {
        Ok(_) => true,
        Err(e) if e.kind()==std::io::ErrorKind::NotFound => false,
        Err(_) => return Err("dictation-unsafe-path"),
    };
    if from.as_ref().is_some_and(|value|value["selected"]==ID) && !source_has_model {
        return Err("dictation-model-not-installed");
    }
    let service=Service::open(destination,artifact)?;
    let _lease=service.lease()?;
    if source_has_model {
        let mut source=input::source_file(&directory,&FsPath::new("models").join(MODEL)).map_err(|_|"dictation-model-invalid")?;
        if !service.model_present() {
            let mut temporary=tempfile::NamedTempFile::new_in(service.models.path()).map_err(|_|"dictation-disk-full")?;
            copy_model(&mut source,temporary.as_file_mut(),&service.artifact)?;
            temporary.as_file().sync_all().map_err(|_|"dictation-disk-full")?;
            temporary.persist_noclobber(service.models.path().join(MODEL)).map_err(|_|"dictation-model-invalid")?;
            service.models.0.sync_all().map_err(|_|"dictation-disk-full")?;
        } else {
            copy_model(&mut source,std::io::sink(),&service.artifact)?;
        }
    }
    if let Some(from)=from
        && !input::optional_entry(&service.root.0,"settings.json").map_err(|_|"dictation-unsafe-path")?
    {
        let (selected,language)=settings_value(&from)?;
        service.persist(selected,language)?;
    }
    service.migration_detail()
}

pub(crate) fn verify_migrated(path: &FsPath) -> Result<Value> {
    let service=Service::open(path,catalog())?;
    let _lease=service.lease()?;
    service.migration_detail()
}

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
// Readiness is a metadata observation, never an integrity decision for selection/use.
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
struct Info {
    selected: bool,
    language: String,
    model_state: &'static str,
    received: u64,
    error: Option<&'static str>,
    engine: Option<Value>,
    last: Option<Value>,
    download: Option<(watch::Sender<bool>, watch::Receiver<bool>)>,
}
pub(crate) struct Service {
    root: Directory,
    models: Directory,
    tmp: Directory,
    artifact: Artifact,
    engine_override: Option<PathBuf>,
    info: Mutex<Info>,
    verified_model: Mutex<Option<Identity>>,
    verified_engine: Mutex<Option<(PathBuf, Identity)>>,
    serial: Arc<AsyncMutex<()>>,
    #[cfg(test)]
    verification_gate: Mutex<Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>>,
    #[cfg(test)]
    cleanup_gate: Mutex<Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>>,
}
struct Lease {
    _file: crate::managed_tools::OwnedLock,
    _serial: tokio::sync::OwnedMutexGuard<()>,
}
// Both names were used by Deck 2. Promote an owned compatibility file only
// when there is no canonical file. The operation lock serializes this with writers.
fn promote_compatible(dir: &Directory, legacy: &str, canonical: &str) -> Result<()> {
    if !matches!(dir.path().join(canonical).symlink_metadata(), Err(error) if error.kind() == std::io::ErrorKind::NotFound) {
        return Ok(());
    }
    match dir.path().join(legacy).symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err("dictation-unsafe-path"),
        Ok(_) => {}
    }
    dir.file(legacy, false).map_err(|_| "dictation-unsafe-path")?;
    std::fs::rename(dir.path().join(legacy), dir.path().join(canonical))
        .and_then(|_| dir.0.sync_all())
        .map_err(|_| "dictation-unsafe-path")
}

impl Service {
    pub(crate) fn downloading(&self) -> bool {
        self.info.lock().unwrap().download.is_some()
    }
    fn open(path: &FsPath, artifact: Artifact) -> Result<Arc<Self>> {
        let root = Directory::open_root(path).map_err(|_| "dictation-unsafe-path")?;
        let models = root
            .directory("models", true)
            .map_err(|_| "dictation-unsafe-path")?;
        let tmp = root
            .directory("tmp", true)
            .map_err(|_| "dictation-unsafe-path")?;
        let service = Arc::new(Self {
            root,
            models,
            tmp,
            artifact,
            engine_override: std::env::var_os("DECK_WHISPER_CLI")
                .filter(|s| !s.is_empty())
                .map(PathBuf::from),
            serial: Arc::new(AsyncMutex::new(())),
            #[cfg(test)]
            cleanup_gate: Mutex::new(None),
            #[cfg(test)]
            verification_gate: Mutex::new(None),
            verified_model: Mutex::new(None),
            verified_engine: Mutex::new(None),
            info: Mutex::new(Info {
                selected: false,
                language: "es".into(),
                model_state: "absent",
                received: 0,
                error: None,
                engine: None,
                last: None,
                download: None,
            }),
        });
        // One lock covers startup recovery and all native/model effects across project hosts.
        let _lease = service.lease()?;
        promote_compatible(&service.root, "settings-compatible.json", "settings.json")?;
        promote_compatible(&service.models, "compatible-model.bin", MODEL)?;
        service.read_settings()?;
        for dir in [&service.models, &service.tmp] {
            for entry in std::fs::read_dir(dir.path()).map_err(|_| "dictation-unsafe-path")? {
                let e = entry.map_err(|_| "dictation-unsafe-path")?;
                let name = e.file_name();
                let n = name.to_string_lossy();
                if (std::ptr::eq(dir, &service.models) && n.starts_with(".partial-"))
                    || (std::ptr::eq(dir, &service.tmp) && n.starts_with("clip-"))
                {
                    let meta = e.file_type().map_err(|_| "dictation-unsafe-path")?;
                    if meta.is_dir() {
                        std::fs::remove_dir_all(e.path()).map_err(|_| "dictation-unsafe-path")?;
                    } else {
                        std::fs::remove_file(e.path()).map_err(|_| "dictation-unsafe-path")?;
                    }
                }
            }
        }
        Ok(service)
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
    fn read_settings(&self) -> Result<()> {
        let name = "settings.json";
        match self.root.path().join(name).symlink_metadata() {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err("dictation-settings-invalid"),
            Ok(_) => {}
        }
        let b = self.root.bytes(name, 4096).map_err(|_| "dictation-settings-invalid")?;
        let v: Value = serde_json::from_slice(&b).map_err(|_| "dictation-settings-invalid")?;
        let (selected,language)=settings_value(&v)?;
        let mut i = self.info.lock().unwrap();
        i.selected = selected;
        i.language = language.into();
        Ok(())
    }
    fn migration_detail(&self) -> Result<Value> {
        self.read_settings()?;
        let installed=self.model_present();
        if installed {
            copy_model(&mut self.model_file()?,std::io::sink(),&self.artifact)?;
        }
        let info=self.info.lock().unwrap();
        if info.selected && !installed { return Err("dictation-model-not-installed"); }
        Ok(json!({"selected":info.selected.then_some(ID),"language":info.language,
            "modelDigest":installed.then_some(&self.artifact.sha)}))
    }

    fn persist(&self, selected: bool, language: &str) -> Result<()> {
        let bytes =
            serde_json::to_vec(&json!({"selected":selected.then_some(ID),"language":language}))
                .unwrap();
        let n = format!(".settings-{}", uuid::Uuid::new_v4());
        self.root
            .write(&n, &bytes)
            .map_err(|_| "dictation-disk-full")?;
        let result = std::fs::rename(
            self.root.path().join(&n),
            self.root.path().join("settings.json"),
        )
        .map_err(|_| "dictation-settings-invalid");
        let _ = std::fs::remove_file(self.root.path().join(n));
        result?;
        self.root
            .0
            .sync_all()
            .map_err(|_| "dictation-settings-invalid")
    }
    fn model_file(&self) -> Result<File> {
        self.models.file(MODEL, false).map_err(|_| "dictation-model-not-installed")
    }
    fn model_present(&self) -> bool {
        self.models.path().join(MODEL).symlink_metadata().is_ok()
    }
    async fn verify(&self) -> Result<File> {
        *self.verified_model.lock().unwrap() = None;
        #[cfg(test)]
        {
            let gate = self.verification_gate.lock().unwrap().take();
            if let Some((reached, resume)) = gate {
                reached.notify_one();
                resume.notified().await;
            }
        }

        let file = self.model_file()?;
        let artifact = self.artifact.clone();
        let clone = file
            .try_clone()
            .map_err(|_| "dictation-model-not-installed")?;
        let identity = tokio::task::spawn_blocking(move || {
            use sha2::{Digest, Sha256};
            if clone
                .metadata()
                .map_err(|_| "dictation-model-not-installed")?
                .len()
                != artifact.bytes
            {
                return Err("dictation-model-not-installed");
            };
            let before = clone
                .metadata()
                .map_err(|_| "dictation-model-not-installed")?;
            let mut reader = clone;
            let mut hash = Sha256::new();
            let mut count = 0;
            let mut b = [0; 65536];
            loop {
                let n = reader
                    .read(&mut b)
                    .map_err(|_| "dictation-model-not-installed")?;
                if n == 0 {
                    break;
                }
                count += n as u64;
                if count > artifact.bytes {
                    return Err("dictation-model-not-installed");
                }
                hash.update(&b[..n]);
            }
            let after = reader
                .metadata()
                .map_err(|_| "dictation-model-not-installed")?;
            if Identity::of(&before) != Identity::of(&after) || after.nlink() != 1 {
                return Err("dictation-model-not-installed");
            }
            if count != artifact.bytes || format!("{:x}", hash.finalize()) != artifact.sha {
                return Err("dictation-model-not-installed");
            }
            Ok(Identity::of(&after))
        })
        .await
        .map_err(|_| "dictation-model-not-installed")??;
        let current = self
            .model_file()?
            .metadata()
            .map_err(|_| "dictation-model-not-installed")?;
        if Identity::of(&current) != identity {
            return Err("dictation-model-not-installed");
        }
        *self.verified_model.lock().unwrap() = Some(identity);
        Ok(file)
    }
    async fn summary(&self, app: &App, cancel: &mut watch::Receiver<bool>) -> Result<Value> {
        if let Ok(_lease) = self.lease() {
            self.read_settings()?;
            let identity = self
                .model_file()
                .ok()
                .and_then(|f| f.metadata().ok())
                .map(|m| Identity::of(&m));
            let cached = identity.is_some() && identity == *self.verified_model.lock().unwrap();
            let installed = cached || self.verify().await.is_ok();
            let state = if installed {
                "installed"
            } else if self.model_present() {
                "corrupt"
            } else {
                "absent"
            };
            let path = runtime::resolve(
                app,
                cancel,
                &self.root,
                self.engine_override.as_deref(),
                &self.verified_engine,
            )
            .await?;
            let mut i = self.info.lock().unwrap();
            i.model_state = state;
            i.engine = path.map(|engine| engine.summary());
        }
        admitted(app)?;
        let i = self.info.lock().unwrap();
        Ok(
            json!({"ok":true,"available":i.engine.is_some()&&i.selected&&i.model_state=="installed","runtime":i.engine.clone().unwrap_or_else(||json!({"state":"missing"})),"models":[{"id":ID,"label":"Large v3 Turbo · Q5_0","bytes":self.artifact.bytes,"state":i.model_state,"source":"deck2","received":i.received,"error":i.error}],"selected":i.selected.then_some(ID),"language":i.language,"active":self.serial.try_lock().is_err(),"lastRun":i.last}),
        )
    }
    async fn perform(
        &self,
        app: &App,
        b: Vec<u8>,
        audio_ms: u64,
        phrase: Option<Phrase>,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<Value> {
        let started = Instant::now();
        self.read_settings()?;
        let language = {
            let i = self.info.lock().unwrap();
            if !i.selected {
                return Err("dictation-model-not-installed");
            }
            i.language.clone()
        };
        let model = self.verify().await?;
        let engine = runtime::resolve(
            app,
            cancel,
            &self.root,
            self.engine_override.as_deref(),
            &self.verified_engine,
        )
        .await?
        .ok_or("dictation-engine-missing")?;
        admitted(app)?;
        if *cancel.borrow() {
            return Err("dictation-cancelled");
        }
        crate::web_identity::admit()?;
        let temp = tempfile::Builder::new()
            .prefix("clip-")
            .tempdir_in(self.tmp.path())
            .map_err(|_| "dictation-disk-full")?;
        let result = async {
            std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700))
                .map_err(|_| "dictation-unsafe-path")?;
            let dir = Directory::open_root(
                &temp
                    .path()
                    .canonicalize()
                    .map_err(|_| "dictation-unsafe-path")?,
            )
            .map_err(|_| "dictation-unsafe-path")?;
            dir.write("audio.wav", &b)
                .map_err(|_| "dictation-disk-full")?;
            // Descriptor paths keep model/audio identity pinned even if pathnames change.
            let base = format!("/proc/{}/fd/{}", std::process::id(), dir.0.as_raw_fd());
            let model_path = format!("/proc/{}/fd/{}", std::process::id(), model.as_raw_fd());
            let threads = dictation_threads().to_string();
            let initial_context = audio_context(audio_ms);
            let mut context = initial_context;
            let prompt = phrase.as_ref().map(|phrase| phrase.prompt.as_str())
                .filter(|prompt| !prompt.is_empty());
            let text = loop {
                let output_name = if context == 0 { "full" } else { "result" };
                let output_file = format!("{output_name}.json");
                dir.write(&output_file, b"")
                    .map_err(|_| "dictation-disk-full")?;
                let mut args = [
                    "-m",
                    &model_path,
                    "-f",
                    &format!("{base}/audio.wav"),
                    "-l",
                    &language,
                    "-t",
                    &threads,
                    // Greedy decoding: whisper-cli defaults to beam search (5/5), which is
                    // markedly slower on CPU-only hosts for little dictation accuracy gain.
                    "-bs",
                    "1",
                    "-bo",
                    "1",
                    "-ac",
                    &context.to_string(),
                    "-nt",
                    "-np",
                    "-mc",
                    if prompt.is_some() { "128" } else { "0" },
                    "-sns",
                    "-oj",
                    "-of",
                    &format!("{base}/{output_name}"),
                ]
                .map(String::from)
                .to_vec();
                if let Some(prompt) = prompt {
                    args.extend(["--prompt".into(), prompt.into()]);
                }
                runtime::run(
                    app,
                    &engine.command_path(),
                    &args,
                    cancel,
                    Duration::from_millis((audio_ms * 6).clamp(
                        if context == initial_context { 60_000 } else { 180_000 },
                        600_000,
                    )),
                    OUTPUT_LIMIT as usize,
                    false,
                    Some(dir.path().join(&output_file)),
                )
                .await?;
                admitted(app)?;
                if *cancel.borrow() {
                    return Err("dictation-cancelled");
                }
                let output = dir
                    .bytes(&output_file, OUTPUT_LIMIT)
                    .map_err(|_| "dictation-engine-output-limit")?;
                let v: Value =
                    serde_json::from_slice(&output).map_err(|_| "dictation-engine-invalid-output")?;
                let segments = v["transcription"]
                    .as_array()
                    .filter(|s| s.len() <= 10000)
                    .ok_or("dictation-engine-invalid-output")?;
                let mut text = String::new();
                for s in segments {
                    let t = s["text"]
                        .as_str()
                        .ok_or("dictation-engine-invalid-output")?;
                    text.push_str(t);
                    if text.chars().count() > 100000 {
                        return Err("dictation-engine-output-limit");
                    }
                }
                if context == 0 || !repeated_transcript(&text) {
                    break text;
                }
                // A full-window retry keeps genuine repetition if Whisper confirms it.
                context = 0;
            };
            let last = json!({"modelId":ID,"audioMs":audio_ms,"elapsedMs":started.elapsed().as_millis()as u64});
            self.info.lock().unwrap().last = Some(last.clone());
            let mut result = json!({
                "ok": true, "text": text.trim(), "modelId": ID,
                "audioMs": audio_ms, "elapsedMs": last["elapsedMs"]
            });
            if let Some(phrase) = phrase {
                result["sequence"] = json!(phrase.sequence);
            }
            Ok(result)
        }
        .await;
        remove_owned(temp.path(), true).await;
        result
    }
    async fn acquire(&self, app: &App, cancel: &mut watch::Receiver<bool>) -> Result<()> {
        use sha2::{Digest, Sha256};
        let name = format!(".partial-{}", uuid::Uuid::new_v4());
        let path = self.models.path().join(&name);
        let observed = cancel.clone();
        let effect = async {
            let client = reqwest::Client::builder()
                .https_only(!cfg!(test))
                .timeout(Duration::from_secs(1800))
                .build()
                .map_err(|_| "dictation-download-failed")?;
            let mut response = client
                .get(&self.artifact.url)
                .send()
                .await
                .map_err(|_| "dictation-download-failed")?;
            if !response.status().is_success()
                || response
                    .content_length()
                    .is_some_and(|n| n != self.artifact.bytes)
            {
                return Err("dictation-download-integrity");
            }
            let mut file = self
                .models
                .file(&name, true)
                .map_err(|_| "dictation-disk-full")?;
            let mut hash = Sha256::new();
            let mut size = 0;
            while let Some(b) = response
                .chunk()
                .await
                .map_err(|_| "dictation-download-failed")?
            {
                admitted(app)?;
                if *observed.borrow() {
                    return Err("dictation-cancelled");
                }
                size += b.len() as u64;
                if size > self.artifact.bytes {
                    return Err("dictation-download-integrity");
                }
                file.write_all(&b).map_err(|_| "dictation-disk-full")?;
                hash.update(&b);
                self.info.lock().unwrap().received = size;
            }
            self.info.lock().unwrap().model_state = "verifying";
            if size != self.artifact.bytes || format!("{:x}", hash.finalize()) != self.artifact.sha
            {
                return Err("dictation-download-integrity");
            }
            file.sync_all().map_err(|_| "dictation-disk-full")?;
            admitted(app)?;
            if *observed.borrow() {
                return Err("dictation-cancelled");
            }
            std::fs::rename(&path, self.models.path().join(MODEL))
                .map_err(|_| "dictation-download-failed")?;
            self.models
                .0
                .sync_all()
                .map_err(|_| "dictation-download-failed")?;
            Ok(())
        };
        let shutdown = async {
            while admitted(app).is_ok() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        };
        let result = tokio::select! {r=effect=>r,_=cancel.changed()=>Err("dictation-cancelled"),_=shutdown=>Err("daemon-stopping")};
        remove_owned(&path, false).await;
        result
    }
}
// Keep the caller's lease until removal is observed, including aborted HTTP observers.
async fn remove_owned(path: &FsPath, directory: bool) {
    loop {
        let result = if directory {
            std::fs::remove_dir_all(path)
        } else {
            std::fs::remove_file(path)
        };
        match result {
            Ok(()) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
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
    app.dictation
        .get_or_try_init(|| async {
            let root = app
                .artifact_root()
                .map_err(|_| "dictation-unavailable")?
                .join("dictation");
            Service::open(&root, catalog())
        })
        .await
        .cloned()
}
fn response(r: Result<Value>) -> Response {
    match r {
        Ok(v) => Json(v).into_response(),
        Err(code) => {
            let status = match code {
                "dictation-busy" => 429,
                "dictation-engine-unavailable" => 503,
                "dictation-engine-timeout" => 504,
                "dictation-engine-failed"
                | "dictation-engine-invalid-output"
                | "dictation-engine-output-limit" => 502,
                "daemon-stopping" => 503,
                "dictation-audio-format" => 415,
                "dictation-audio-too-large" | "dictation-audio-too-long" => 413,
                "dictation-audio-too-short" => 422,
                "dictation-settings-invalid"
                | "dictation-model-invalid"
                | "dictation-phrase-invalid"
                | "dictation-language-invalid" => 400,
                "dictation-cancelled" => 408,
                _ => 409,
            };
            (
                StatusCode::from_u16(status).unwrap(),
                Json(json!({"ok":false,"code":code})),
            )
                .into_response()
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
async fn owned<F, Fut>(app: App, f: F) -> Response
where
    F: FnOnce(App, watch::Receiver<bool>) -> Fut + Send + 'static,
    Fut: Future<Output = Result<Value>> + Send + 'static,
{
    let (sender, receiver) = watch::channel(false);
    let _guard = CancelOnDrop(sender);
    let task = tokio::spawn(crate::web_identity::inherit(f(app, receiver)));
    response(task.await.unwrap_or(Err("dictation-unavailable")))
}
pub(crate) async fn summary(State(app): State<App>) -> Response {
    owned(app, |app, mut cancel| async move {
        service(&app).await?.summary(&app, &mut cancel).await
    })
    .await
}
struct Phrase {
    sequence: u32,
    prompt: String,
}

fn phrase_headers(headers: &axum::http::HeaderMap) -> Result<Option<Phrase>> {
    const INVALID: &str = "dictation-phrase-invalid";
    let prompt = headers.get("x-deck-dictation-prompt");
    let Some(sequence) = headers.get("x-deck-dictation-sequence") else {
        return if prompt.is_none() { Ok(None) } else { Err(INVALID) };
    };
    let sequence = sequence.to_str().ok().and_then(|value| value.parse::<u32>().ok())
        .filter(|sequence| *sequence < 1000).ok_or(INVALID)?;
    let prompt = match prompt {
        Some(value) if value.len() <= 1024 => {
            let bytes = STANDARD.decode(value.as_bytes()).map_err(|_| INVALID)?;
            String::from_utf8(bytes).map_err(|_| INVALID)?
        }
        Some(_) => return Err(INVALID),
        None => String::new(),
    };
    if prompt.contains('\0') {
        return Err(INVALID);
    }
    Ok(Some(Phrase { sequence, prompt }))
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
    let phrase = match phrase_headers(request.headers()) {
        Ok(phrase) => phrase,
        Err(error) => return response(Err(error)),
    };
    let service = match service(&app).await {
        Ok(s) => s,
        Err(e) => return response(Err(e)),
    };
    let lease = match service.lease() {
        Ok(l) => l,
        Err(e) => return response(Err(e)),
    };
    owned(app, move |app, mut cancel| async move {
        let _lease = lease;
        admitted(&app)?;
        let bytes = tokio::select! {
            result = tokio::time::timeout(
                Duration::from_secs(90),
                axum::body::to_bytes(request.into_body(), MAX_BYTES),
            ) => result.map_err(|_| "dictation-audio-too-large")?
                .map_err(|_| "dictation-audio-too-large")?,
            _ = cancel.changed() => return Err("dictation-cancelled"),
        };
        admitted(&app)?;
        let ms = parse_wav(&bytes)?;
        if phrase.is_some() && ms > 21_000 {
            return Err("dictation-phrase-invalid");
        }
        service.perform(&app, bytes.to_vec(), ms, phrase, &mut cancel).await
    }).await
}
pub(crate) async fn settings(State(app): State<App>, Json(body): Json<Value>) -> Response {
    owned(app, move |app, mut cancel| async move {
        let s = service(&app).await?;
        let _lease = s.lease()?;
        s.read_settings()?;
        let object = body
            .as_object()
            .filter(|o| {
                o.keys()
                    .all(|k| matches!(k.as_str(), "selected" | "language"))
            })
            .ok_or("dictation-settings-invalid")?;
        let selected = object.get("selected");
        let language = object.get("language");
        if selected.is_some_and(|v| !v.is_null() && v != ID) {
            return Err("dictation-model-invalid");
        }
        if language.is_some_and(|v| !matches!(v.as_str(), Some("es" | "en" | "auto"))) {
            return Err("dictation-language-invalid");
        }
        if selected.is_some_and(|v| v == ID) {
            s.verify().await?;
        }
        admitted(&app)?;
        if *cancel.borrow_and_update() {
            return Err("dictation-cancelled");
        }
        let mut i = s.info.lock().unwrap();
        let selected = selected.map(|v| v == ID).unwrap_or(i.selected);
        let language = language
            .and_then(Value::as_str)
            .unwrap_or(&i.language)
            .to_owned();
        crate::web_identity::admit()?;
        s.persist(selected, &language)?;
        i.selected = selected;
        i.language = language;
        Ok(json!({"ok":true}))
    })
    .await
}
pub(crate) async fn download(State(app): State<App>, Path(id): Path<String>) -> Response {
    if id != ID {
        return response(Err("dictation-model-invalid"));
    }
    let s = match service(&app).await {
        Ok(s) => s,
        Err(e) => return response(Err(e)),
    };
    let lease = match s.lease() {
        Ok(l) => l,
        Err(e) => return response(Err(e)),
    };
    if s.verify().await.is_ok() {
        return response(Err("dictation-model-installed"));
    }
    if let Err(e) = admitted(&app) {
        return response(Err(e));
    }
    if let Some(r) = crate::web_identity::effect_denied() { return r; }
    let (tx, mut rx) = watch::channel(false);
    let (done, finished) = watch::channel(false);
    {
        let mut i = s.info.lock().unwrap();
        i.model_state = "downloading";
        i.received = 0;
        i.error = None;
        i.download = Some((tx, finished));
    }
    tokio::spawn(async move {
        let _lease = lease;
        let result = s.acquire(&app, &mut rx).await;
        let mut i = s.info.lock().unwrap();
        i.model_state = if result.is_ok() {
            "installed"
        } else if *rx.borrow() {
            "absent"
        } else {
            "failed"
        };
        i.error = result.err().filter(|e| *e != "dictation-cancelled");
        i.download = None;
        let _ = done.send(true);
    });
    (StatusCode::ACCEPTED, Json(json!({"ok":true}))).into_response()
}
pub(crate) async fn cancel_download(State(app): State<App>, Path(id): Path<String>) -> Response {
    if id != ID {
        return response(Err("dictation-model-invalid"));
    }
    let s = match service(&app).await {
        Ok(s) => s,
        Err(e) => return response(Err(e)),
    };
    if let Some(r) = crate::web_identity::effect_denied() { return r; }
    let job = s.info.lock().unwrap().download.clone();
    if let Some((cancel, mut done)) = job {
        let _ = cancel.send(true);
        if !*done.borrow() {
            let _ = done.changed().await;
        }
    }
    response(Ok(json!({"ok":true})))
}
pub(crate) async fn delete(State(app): State<App>, Path(id): Path<String>) -> Response {
    if id != ID {
        return response(Err("dictation-model-invalid"));
    }
    owned(app, |app, _| async move {
        let s = service(&app).await?;
        let _lease = s.lease()?;
        s.read_settings()?;
        admitted(&app)?;
        crate::web_identity::admit()?;
        // Remove the old alias first so a subsequent open cannot restore the model.
        for name in ["compatible-model.bin", MODEL] {
            match std::fs::remove_file(s.models.path().join(name)) {
                Ok(()) => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(_) => return Err("dictation-unsafe-path"),
            }
        }
        let language = s.info.lock().unwrap().language.clone();
        s.persist(false, &language)?;
        let mut i = s.info.lock().unwrap();
        i.selected = false;
        i.model_state = "absent";
        Ok(json!({"ok":true}))
    })
    .await
}

/// Drain the same owned native/model lifecycle before the host runtime exits.
pub async fn close(app: &App) {
    if let Some(service) = app.dictation.get() {
        let job = service.info.lock().unwrap().download.clone();
        if let Some((cancel, mut done)) = job {
            let _ = cancel.send(true);
            if !*done.borrow() {
                let _ = done.changed().await;
            }
        }
        let _drained = service.serial.lock().await;
    }
}
