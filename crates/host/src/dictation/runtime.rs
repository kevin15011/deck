use super::*;
use std::process::Stdio;
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
};

async fn bounded(reader: impl AsyncRead + Unpin, limit: usize) -> Result<Vec<u8>> {
    let mut b = vec![];
    reader
        .take((limit + 1) as u64)
        .read_to_end(&mut b)
        .await
        .map_err(|_| "dictation-engine-failed")?;
    if b.len() > limit {
        return Err("dictation-engine-output-limit");
    }
    Ok(b)
}
#[allow(clippy::too_many_arguments)]
pub(super) async fn run(
    app: &App,
    path: &FsPath,
    args: &[String],
    cancel: &mut watch::Receiver<bool>,
    timeout: Duration,
    limit: usize,
    merge: bool,
    output: Option<PathBuf>,
) -> Result<String> {
    admitted(app)?;
    if *cancel.borrow() {
        return Err("dictation-cancelled");
    }
    let mut cmd = Command::new(path);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    crate::platform::child::own(cmd.as_std_mut(), libc::SIGKILL)
        .map_err(|_| "dictation-engine-unavailable")?;
    let mut child = crate::platform::child::spawn_async(&mut cmd)
        .map_err(|_| "dictation-engine-unavailable")?;
    let pid = child.id().ok_or("dictation-engine-unavailable")?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let monitor = async {
        loop {
            tokio::time::sleep(Duration::from_millis(25)).await;
            if admitted(app).is_err() {
                return "daemon-stopping";
            }
            if output
                .as_ref()
                .and_then(|p| std::fs::symlink_metadata(p).ok())
                .is_some_and(|m| m.len() > OUTPUT_LIMIT)
            {
                return "dictation-engine-output-limit";
            }
        }
    };
    let execute = async {
        let (out, err, status) =
            tokio::try_join!(bounded(stdout, limit), bounded(stderr, limit), async {
                child.wait().await.map_err(|_| "dictation-engine-failed")
            })?;
        if !status.success() {
            return Err("dictation-engine-failed");
        }
        if out.len() + err.len() > limit {
            return Err("dictation-engine-output-limit");
        }
        let mut out = out;
        if merge {
            out.extend(err);
        }
        Ok(String::from_utf8_lossy(&out).into_owned())
    };
    let result = tokio::select! {
        r=tokio::time::timeout(timeout,execute)=>r.unwrap_or(Err("dictation-engine-timeout")),
        _=cancel.changed()=>Err("dictation-cancelled"),
        code=monitor=>Err(code)
    };
    // Release neither the caller's lease nor transient audio until every descendant settles.
    unsafe {
        libc::kill(-(pid as i32), libc::SIGKILL);
    }
    #[cfg(test)]
    if let Some(service) = app.dictation.get() {
        let gate = service.cleanup_gate.lock().unwrap().take();
        if let Some((reached, resume)) = gate {
            reached.notify_one();
            resume.notified().await;
        }
    }
    loop {
        if child.wait().await.is_ok() && crate::native::reap_group(pid).await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    result
}
pub(super) struct Engine {
    path: PathBuf,
    pinned: Option<File>,
}
impl Engine {
    pub(super) fn command_path(&self) -> Result<PathBuf> {
        match &self.pinned {
            Some(file) => crate::platform::fs::exec_path(file, &self.path)
                .map_err(|_| "dictation-engine-unavailable"),
            None => Ok(self.path.clone()),
        }
    }
    pub(super) fn summary(&self) -> Value {
        let source = if self.pinned.is_some() {
            "managed"
        } else {
            "external"
        };
        json!({"state": "ready", "path": self.path, "source": source})
    }
}

fn publish_file(dir: &Directory, name: &str, bytes: &[u8], mode: u32) -> Result<()> {
    let stage = tempfile::NamedTempFile::new_in(dir.path().map_err(|_| "dictation-disk-full")?)
        .map_err(|_| "dictation-disk-full")?;
    stage
        .as_file()
        .write_all(bytes)
        .map_err(|_| "dictation-disk-full")?;
    stage
        .as_file()
        .set_permissions(std::fs::Permissions::from_mode(mode))
        .map_err(|_| "dictation-unsafe-path")?;
    stage
        .as_file()
        .sync_all()
        .map_err(|_| "dictation-disk-full")?;
    // Publish a fresh inode so the Apple Silicon executable retains its signature.
    stage
        .persist(dir.path().map_err(|_| "dictation-disk-full")?.join(name))
        .map_err(|_| "dictation-unsafe-path")?;
    dir.0.sync_all().map_err(|_| "dictation-disk-full")?;
    Ok(())
}

fn verified_binary(dir: &Directory, name: &str, expected: &[u8]) -> Option<File> {
    let file = dir.file(name, false).ok()?;
    let meta = file.metadata().ok()?;
    if meta.len() != expected.len() as u64 || meta.mode() & 0o700 != 0o700 {
        return None;
    }
    let mut actual = Vec::with_capacity(expected.len());
    (&file)
        .take(expected.len() as u64 + 1)
        .read_to_end(&mut actual)
        .ok()?;
    (actual == expected).then_some(file)
}

// Share the target-to-asset mapping with build.rs.
use crate::whisper_assets::engine_asset;

fn supports_avx2() -> bool {
    #[cfg(target_arch = "x86_64")]
    return std::arch::is_x86_feature_detected!("sse4.2")
        && std::arch::is_x86_feature_detected!("avx")
        && std::arch::is_x86_feature_detected!("avx2")
        && std::arch::is_x86_feature_detected!("bmi2")
        && std::arch::is_x86_feature_detected!("fma")
        && std::arch::is_x86_feature_detected!("f16c");
    #[cfg(not(target_arch = "x86_64"))]
    false
}

fn bundled_engine(root: &Directory) -> Result<Option<Engine>> {
    const LICENSE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/whisper-license"));
    let bytes: &[u8] = match engine_asset(crate::platform::catalog_key(), supports_avx2()) {
        #[cfg(target_os = "linux")]
        Some("whisper-cli-portable") => {
            include_bytes!(concat!(env!("OUT_DIR"), "/whisper-cli-portable"))
        }
        #[cfg(target_os = "linux")]
        Some("whisper-cli-avx2") => {
            let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/whisper-cli-avx2"));
            if bytes.is_empty() {
                include_bytes!(concat!(env!("OUT_DIR"), "/whisper-cli-portable"))
            } else {
                bytes
            }
        }
        #[cfg(target_os = "macos")]
        Some("whisper-cli-metal") => include_bytes!(concat!(env!("OUT_DIR"), "/whisper-cli-metal")),
        _ => return Ok(None),
    };
    if bytes.is_empty() || LICENSE.is_empty() {
        return Ok(None);
    }
    let dir = root
        .directory("engine", true)
        .map_err(|_| "dictation-unsafe-path")?;
    let license_name = "LICENSE.whisper.cpp";
    if dir
        .bytes(license_name, LICENSE.len() as u64)
        .ok()
        .as_deref()
        != Some(LICENSE)
    {
        publish_file(&dir, license_name, LICENSE, 0o600)?;
    }
    let name = "whisper-cli";
    let file = match verified_binary(&dir, name, bytes) {
        Some(file) => file,
        None => {
            publish_file(&dir, name, bytes, 0o700)?;
            verified_binary(&dir, name, bytes).ok_or("dictation-engine-unavailable")?
        }
    };
    let path = crate::platform::fs::real_path(&dir.0)
        .map_err(|_| "dictation-unsafe-path")?
        .join(name);
    Ok(Some(Engine {
        path,
        pinned: Some(file),
    }))
}

pub(super) async fn resolve(
    app: &App,
    cancel: &mut watch::Receiver<bool>,
    root: &Directory,
    override_path: Option<&FsPath>,
    cache: &Mutex<Option<(PathBuf, Identity)>>,
) -> Result<Option<Engine>> {
    if override_path.is_none() {
        if let Some(engine) = bundled_engine(root)? {
            return Ok(Some(engine));
        }
    }
    let candidates = if let Some(p) = override_path {
        vec![p.to_path_buf()]
    } else {
        std::env::var_os("PATH")
            .map(|p| {
                std::env::split_paths(&p)
                    .map(|p| p.join("whisper-cli"))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
            .into_iter()
            .chain([
                PathBuf::from("/opt/homebrew/bin/whisper-cli"),
                PathBuf::from("/usr/local/bin/whisper-cli"),
            ])
            .collect()
    };
    for candidate in candidates {
        let Ok(path) = std::fs::canonicalize(candidate) else {
            continue;
        };
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        let Ok(cpath) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else {
            continue;
        };
        if !meta.is_file() || unsafe { libc::access(cpath.as_ptr(), libc::X_OK) } != 0 {
            continue;
        }
        let identity = Identity::of(&meta);
        if cache.lock().unwrap().as_ref() == Some(&(path.clone(), identity.clone())) {
            return Ok(Some(Engine { path, pinned: None }));
        }
        let help = run(
            app,
            &path,
            &["-h".into()],
            cancel,
            Duration::from_secs(5),
            65536,
            true,
            None,
        )
        .await;
        if *cancel.borrow() {
            return Err("dictation-cancelled");
        }
        admitted(app)?;
        if let Ok(help) = help {
            let words = help
                .split_whitespace()
                .map(|s| s.trim_end_matches(','))
                .collect::<Vec<_>>();
            if [
                "-m", "-f", "-l", "-t", "-bs", "-bo", "-ac", "-nt", "-np", "-mc", "-sns", "-oj",
                "-of",
            ]
            .iter()
            .all(|f| words.contains(f))
            {
                if std::fs::metadata(&path).ok().map(|m| Identity::of(&m)) != Some(identity.clone())
                {
                    continue;
                }
                *cache.lock().unwrap() = Some((path.clone(), identity));
                return Ok(Some(Engine { path, pinned: None }));
            }
        }
    }
    *cache.lock().unwrap() = None;
    Ok(None)
}
