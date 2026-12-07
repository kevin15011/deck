use crate::server::App;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use super::ExecutableIdentity;

// Linux process groups plus subreaping let us terminate and reap probe
// descendants, including children orphaned by a probe which exits early.
// Scoped by maintenance only. Each running probe and its cleanup task retain
// the admission reservation independently of the requesting HTTP future.
tokio::task_local! {
    pub(crate) static PROBE_RESERVATION: std::sync::Arc<dyn Send + Sync>;
}
#[cfg(test)]
pub(crate) struct ProbeCleanupFault {
    pub unsettled: std::sync::atomic::AtomicBool,
    pub reached: tokio::sync::Notify,
    pub pause: bool,
    pub help_only: bool,
}
#[cfg(test)]
tokio::task_local! {
    pub(crate) static PROBE_CLEANUP_FAULT: std::sync::Arc<ProbeCleanupFault>;
}
struct ProbeGroup {
    pid: u32,
    armed: bool,
    reservation: Option<std::sync::Arc<dyn Send + Sync>>,
    #[cfg(test)]
    fault: Option<std::sync::Arc<ProbeCleanupFault>>,
}
impl ProbeGroup {
    async fn settle(&self) -> Result<(), String> {
        #[cfg(test)]
        if let Some(fault) = &self.fault {
            fault.reached.notify_one();
            if fault.unsettled.load(std::sync::atomic::Ordering::SeqCst) {
                return Err("Injected uncertain probe cleanup".into());
            }
        }
        reap_group(self.pid).await
    }
}
impl Drop for ProbeGroup {
    fn drop(&mut self) {
        if self.armed {
            unsafe {
                libc::kill(-(self.pid as i32), libc::SIGKILL);
            }
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                let retry = ProbeGroup {
                    pid: self.pid,
                    armed: false,
                    reservation: self.reservation.take(),
                    #[cfg(test)]
                    fault: self.fault.clone(),
                };
                runtime.spawn(async move {
                    loop {
                        if retry.settle().await.is_ok() || retry.reservation.is_none() {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                });
            }
        }
    }
}
async fn bounded_probe_output(
    reader: impl tokio::io::AsyncRead + Unpin,
) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader
        .take(4097)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| "Codex version pipe failed")?;
    if bytes.len() > 4096 {
        return Err("Codex version output exceeded 4 KiB".into());
    }
    Ok(bytes)
}
pub(crate) fn executable_identity(binary: &Path) -> Result<ExecutableIdentity, String> {
    use std::os::unix::fs::MetadataExt;
    let canonical = std::fs::canonicalize(binary)
        .map_err(|_| "Codex executable missing or cannot be identified")?;
    let m = std::fs::metadata(&canonical)
        .map_err(|_| "Codex executable missing or cannot be inspected")?;
    if !m.is_file() || m.mode() & 0o111 == 0 {
        return Err("Codex executable is not an executable file".into());
    }
    Ok(ExecutableIdentity {
        canonical,
        stat: [
            m.dev(),
            m.ino(),
            m.len(),
            m.mode() as u64,
            m.uid() as u64,
            m.gid() as u64,
            m.nlink(),
            m.mtime() as u64,
            m.mtime_nsec() as u64,
            m.ctime() as u64,
            m.ctime_nsec() as u64,
        ],
    })
}
#[derive(Default)]
struct Qualifications {
    epoch: u64,
    entries: std::collections::HashMap<PathBuf, (ExecutableIdentity, semver::Version)>,
}
static QUALIFICATIONS: std::sync::LazyLock<std::sync::Mutex<Qualifications>> =
    std::sync::LazyLock::new(Default::default);
pub(crate) fn invalidate_qualifications() {
    let mut cache = QUALIFICATIONS.lock().unwrap_or_else(|e| e.into_inner());
    cache.entries.clear();
    cache.epoch = cache.epoch.wrapping_add(1);
}
pub(crate) fn codex_version(output: &str) -> Option<semver::Version> {
    output.trim().strip_prefix("codex-cli ").and_then(|v| semver::Version::parse(v).ok())
}
pub(crate) async fn qualify_version(binary: &Path) -> Result<(bool, semver::Version), String> {
    let identity = executable_identity(binary);
    let epoch = {
        let mut cache = QUALIFICATIONS
            .lock()
            .map_err(|_| "Qualification cache unavailable")?;
        if let Ok(identity) = &identity {
            if let Some((cached, version)) = cache.entries.get(binary) {
                if identity == cached {
                    return Ok((true, version.clone()));
                }
            }
        }
        cache.entries.remove(binary);
        cache.epoch
    };
    let identity = identity?;
    let out = command_probe(binary, &["--version"]).await?;
    let version = codex_version(&String::from_utf8_lossy(&out))
        .ok_or("Selected executable did not report a Codex CLI version.")?;
    if executable_identity(binary)? != identity {
        return Err(
            "Codex executable changed during qualification; retry after maintenance settles".into(),
        );
    }
    let mut cache = QUALIFICATIONS
        .lock()
        .map_err(|_| "Qualification cache unavailable")?;
    if cache.epoch == epoch {
        // Bound host-lifetime memory even if operators select many executables.
        if cache.entries.len() >= 32 {
            cache.entries.clear();
        }
        cache.entries.insert(binary.to_path_buf(), (identity, version.clone()));
    }
    Ok((false, version))
}
pub async fn version(binary: &Path) -> Result<(), String> {
    qualify_version(binary).await.map(|_| ())
}
pub(crate) async fn command_probe(binary: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new(binary);
    cmd.args(args).env_remove("CODEX_REMOTE");
    read_command_probe(cmd, false, args == ["--version"]).await
}

pub(crate) async fn read_command_probe(cmd: Command, owns_descendants: bool, version: bool) -> Result<Vec<u8>, String> {
    probe(cmd, owns_descendants, ProbeExit::Success, version, PROBE_TIMEOUT)
        .await
        .map(|(_, output)| output)
}

pub(crate) async fn claude_auth_probe(cmd: Command) -> Result<(bool, Vec<u8>), String> {
    probe(cmd, false, ProbeExit::ClaudeAuth, false, PROBE_TIMEOUT).await
}

pub(crate) async fn agy_update_help(binary: &Path) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new(binary);
    cmd.args(["update", "--help"]);
    probe(cmd, false, ProbeExit::AgyUpdateHelp, false, PROBE_TIMEOUT)
        .await
        .map(|(_, output)| output)
}

pub(super) const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
pub(super) const CLAUDE_CATALOG_TIMEOUT: Duration = Duration::from_secs(20);
pub(crate) const PROBE_TIMED_OUT: &str = "Native command probe timed out";

pub(crate) async fn claude_catalog_probe(cmd: Command) -> Result<Vec<u8>, String> {
    probe(cmd, true, ProbeExit::Success, false, CLAUDE_CATALOG_TIMEOUT)
        .await
        .map(|(_, output)| output)
}

pub(crate) async fn claude_quota_probe(cmd: Command) -> Result<Vec<u8>, String> {
    probe(cmd, true, ProbeExit::Success, false, PROBE_TIMEOUT)
        .await
        .map(|(_, output)| output)
}

pub(crate) fn own_child(cmd: &mut Command) -> Result<(), String> {
    if unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1) } != 0 {
        return Err("Cannot establish native process ownership".into());
    }
    let parent = std::process::id() as i32;
    unsafe {
        cmd.pre_exec(move || {
            if libc::setpgid(0, 0) != 0 || libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                return Err(std::io::Error::other("Native process parent exited"));
            }
            Ok(())
        });
    }
    Ok(())
}

/// Reap reparented subreaper zombies that outlived their original parent without
/// touching live processes or any PID still owned by a parked/active Child handle.
pub fn start_zombie_reaper(app: App) {
    tokio::spawn(async move {
        let mut seen = std::collections::HashMap::<i32, u64>::new();
        let mut tick = tokio::time::interval(Duration::from_secs(10));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            if app.shutdown_requested.load(std::sync::atomic::Ordering::Acquire) {
                break;
            }
            let mut excluded = app.claude_reuse.owned_pids();
            excluded.extend(app.native_reuse.owned_pids());
            excluded.extend(app.terminals.owned_pids());
            let next = tokio::task::spawn_blocking(move || {
                reap_orphaned_zombies(&excluded, &mut seen);
                seen
            })
            .await;
            match next {
                Ok(updated) => seen = updated,
                Err(_) => break,
            }
        }
    });
}

fn direct_child_pids() -> Vec<i32> {
    let mut pids = std::collections::HashSet::new();
    let Ok(tasks) = std::fs::read_dir("/proc/self/task") else {
        return Vec::new();
    };
    for entry in tasks.flatten() {
        let Ok(raw) = std::fs::read_to_string(entry.path().join("children")) else {
            continue;
        };
        for token in raw.split_whitespace() {
            if let Ok(pid) = token.parse::<i32>()
                && pid > 1
            {
                pids.insert(pid);
            }
        }
    }
    pids.into_iter().collect()
}

pub(super) fn zombie_starttime(pid: i32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, fields) = stat.rsplit_once(") ")?;
    let mut parts = fields.split_whitespace();
    if parts.next()? != "Z" {
        return None;
    }
    // Field 3 is state (index 0); field 22 is starttime (index 19 -> nth(18) after state).
    parts.nth(18)?.parse::<u64>().ok()
}

pub(super) fn reap_orphaned_zombies(
    excluded: &std::collections::HashSet<i32>,
    seen: &mut std::collections::HashMap<i32, u64>,
) -> usize {
    let mut next_seen = std::collections::HashMap::new();
    let mut reaped = 0;
    for pid in direct_child_pids() {
        if excluded.contains(&pid) {
            continue;
        }
        let Some(start) = zombie_starttime(pid) else {
            continue;
        };
        if seen.get(&pid) == Some(&start) {
            let mut status = 0;
            if unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) } == pid {
                reaped += 1;
                continue;
            }
        }
        next_seen.insert(pid, start);
    }
    *seen = next_seen;
    reaped
}

#[derive(Clone, Copy)]
pub(super) enum ProbeExit {
    Success,
    ClaudeAuth,
    AgyUpdateHelp,
}

pub(super) async fn probe(
    mut cmd: Command,
    catalog: bool,
    exit: ProbeExit,
    _version: bool,
    timeout: Duration,
) -> Result<(bool, Vec<u8>), String> {
    own_child(&mut cmd)?;
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => "Selected native executable missing",
            std::io::ErrorKind::PermissionDenied => "Selected native executable permission denied",
            _ => "Selected native executable unavailable",
        })?;
    let mut group = ProbeGroup {
        pid: child.id().ok_or("Native probe identity unavailable")?,
        armed: true,
        reservation: PROBE_RESERVATION.try_with(Clone::clone).ok(),
        #[cfg(test)]
        fault: PROBE_CLEANUP_FAULT
            .try_with(Clone::clone)
            .ok()
            .filter(|f| !f.help_only || !_version),
    };
    let stdout = child
        .stdout
        .take()
        .ok_or("Native probe stdout unavailable")?;
    let stderr = child
        .stderr
        .take()
        .ok_or("Native probe stderr unavailable")?;
    let result = tokio::time::timeout(timeout, async {
        let (mut out, err, status) = tokio::try_join!(
            async {if catalog {let mut b=Vec::new();stdout.take(8*1024*1024+1).read_to_end(&mut b).await.map_err(|_|"Native catalog pipe failed".to_string())?;if b.len()>8*1024*1024{return Err("Native catalog exceeds bound".into());}Ok(b)}else{bounded_probe_output(stdout).await}},
            bounded_probe_output(stderr),
            async {
                child
                    .wait()
                    .await
                    .map_err(|_| "Native probe wait failed".to_string())
            }
        )?;
        let expected = match exit {
            ProbeExit::Success => None,
            ProbeExit::ClaudeAuth => Some(1),
            ProbeExit::AgyUpdateHelp => Some(2),
        };
        if !status.success() && (expected.is_none() || status.code() != expected) {
            return Err(
                "Native command probe failed; inspect the selected CLI in a terminal".into(),
            );
        }
        if matches!(exit, ProbeExit::AgyUpdateHelp) {
            out.extend_from_slice(&err);
        }
        Ok((status.success(), out))
    })
    .await
    .unwrap_or_else(|_| Err(PROBE_TIMED_OUT.into()));
    // Kill the entire group even when the direct child already exited.
    unsafe {
        libc::kill(-(group.pid as i32), libc::SIGKILL);
    }
    child
        .wait()
        .await
        .map_err(|_| "Cannot reap native command probe")?;
    #[cfg(test)]
    if let Some(fault) = &group.fault
        && fault.pause
    {
        fault.reached.notify_one();
        std::future::pending::<()>().await;
    }
    group.settle().await?;
    group.armed = false;
    result
}
#[cfg(test)]
type ImageCleanupGate = std::sync::Arc<(tokio::sync::Notify, tokio::sync::Notify, bool)>;
#[cfg(test)]
pub(super) static IMAGE_CLEANUP_GATES: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<u32, ImageCleanupGate>>,
> = std::sync::LazyLock::new(Default::default);
pub(crate) async fn reap_group(pid: u32) -> Result<(), String> {
    #[cfg(test)]
    let gate = IMAGE_CLEANUP_GATES.lock().unwrap().remove(&pid);
    #[cfg(test)]
    if let Some(gate) = gate {
        gate.0.notify_one();
        gate.1.notified().await;
        if gate.2 {
            return Err("Injected unobserved image cleanup".into());
        }
    }

    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            let reaped =
                unsafe { libc::waitpid(-(pid as i32), std::ptr::null_mut(), libc::WNOHANG) };
            if reaped < 0 {
                if std::io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD) {
                    return Ok(());
                }
                return Err("Cannot reap native probe descendants".to_string());
            }
            if reaped == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
    })
    .await
    .map_err(|_| "Native probe descendants did not settle")??;
    Ok(())
}
