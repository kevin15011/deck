use std::{
    ffi::{OsStr, OsString},
    io,
    os::{fd::{AsRawFd, FromRawFd, OwnedFd, RawFd}, unix::process::ExitStatusExt},
    path::Path,
    process::{ExitStatus, Stdio},
    time::Duration,
};
use std::os::unix::process::CommandExt;
use tokio::{io::unix::AsyncFd, process::Child};

#[derive(Clone, Copy, serde::Deserialize)]
pub(super) struct Size {
    pub cols: u16,
    pub rows: u16,
}

impl Size {
    pub const DEFAULT: Self = Self { cols: 80, rows: 24 };

    pub fn valid(self) -> bool {
        (1..=500).contains(&self.cols) && (1..=500).contains(&self.rows)
    }

    fn winsize(self) -> libc::winsize {
        libc::winsize {
            ws_col: self.cols,
            ws_row: self.rows,
            ws_xpixel: 0,
            ws_ypixel: 0,
        }
    }
}

fn checked(result: libc::c_int) -> io::Result<libc::c_int> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

pub(super) fn shell_environment(
    source: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    let mut env: Vec<_> = source
        .into_iter()
        .filter(|(key, _)| {
            key.to_str().is_some_and(|key| {
                matches!(key, "HOME" | "USER" | "LOGNAME" | "SHELL" | "PATH" | "LANG")
                    || key.starts_with("LC_")
                    || key.starts_with("XDG_")
            })
        })
        .collect();
    env.push(("TERM".into(), "xterm-256color".into()));
    env.push(("COLORTERM".into(), "truecolor".into()));
    env
}

pub(crate) fn open_pty() -> io::Result<(OwnedFd, OwnedFd)> {
    // Use atomic close-on-exec where posix_openpt supports it.
    let flags = libc::O_RDWR | libc::O_NOCTTY;
    let master_fd = unsafe { libc::posix_openpt(flags | libc::O_CLOEXEC | libc::O_NONBLOCK) };
    #[cfg(target_os = "macos")]
    let master_fd = if master_fd < 0 && crate::platform::process::errno() == libc::EINVAL {
        unsafe { libc::posix_openpt(flags) }
    } else {
        master_fd
    };
    let master_fd = checked(master_fd)?;
    let master_owned = unsafe { OwnedFd::from_raw_fd(master_fd) };
    #[cfg(target_os = "macos")]
    {
        checked(unsafe { libc::fcntl(master_fd, libc::F_SETFD, libc::FD_CLOEXEC) })?;
        let flags = checked(unsafe { libc::fcntl(master_fd, libc::F_GETFL) })?;
        checked(unsafe { libc::fcntl(master_fd, libc::F_SETFL, flags | libc::O_NONBLOCK) })?;
    }
    checked(unsafe { libc::grantpt(master_fd) })?;
    checked(unsafe { libc::unlockpt(master_fd) })?;
    let name = crate::platform::process::pty_slave_name(master_fd)?;
    let slave = checked(unsafe {
        libc::open(
            name.as_ptr(),
            libc::O_RDWR | libc::O_CLOEXEC | libc::O_NOCTTY,
        )
    })?;
    let slave = unsafe { OwnedFd::from_raw_fd(slave) };
    Ok((master_owned, slave))
}

pub(super) fn spawn(
    cwd: &Path,
    size: Size,
    action: Option<&str>,
) -> io::Result<(AsyncFd<OwnedFd>, Child)> {
    let (master_owned, slave) = open_pty()?;
    let master_fd = master_owned.as_raw_fd();
    // The registered descriptor is owned by AsyncFd through deregistration.
    // No caller replaces or closes the raw descriptor out of band.
    let master = unsafe { AsyncFd::register(master_owned)? };
    resize(master_fd, size)?;

    let env = shell_environment(std::env::vars_os());
    let shell = env
        .iter()
        .find(|(k, v)| k == "SHELL" && Path::new(v).is_absolute())
        .map_or(OsStr::new("/bin/sh"), |(_, v)| v.as_os_str());
    let mut command = std::process::Command::new(shell);
    if let Some(action) = action {
        command.args(["-c", action]);
    } else {
        command.arg("-i");
    }
    command
        .current_dir(cwd)
        .env_clear()
        .envs(env)
        .stdin(Stdio::from(slave.try_clone()?))
        .stdout(Stdio::from(slave.try_clone()?))
        .stderr(Stdio::from(slave));
    crate::platform::child::own_session(
        &mut command,
        libc::SIGHUP,
        crate::platform::child::SessionOrder::AfterDeathSignal,
    )?;
    // Only async-signal-safe syscalls may run between fork and exec.
    unsafe {
        command.pre_exec(|| {
            checked(libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY as _, 0))?;
            Ok(())
        });
    }
    let mut command = tokio::process::Command::from(command);
    command.kill_on_drop(true);
    let child = crate::platform::child::spawn_async(&mut command)?;
    Ok((master, child))
}

pub(super) fn resize(fd: RawFd, size: Size) -> io::Result<()> {
    checked(unsafe { libc::ioctl(fd, libc::TIOCSWINSZ as _, &size.winsize()) })?;
    Ok(())
}

pub(super) fn foreground(fd: RawFd) -> libc::pid_t {
    unsafe { libc::tcgetpgrp(fd) }
}

// Observe exit without reaping so the session ID stays reserved during cleanup.
pub(super) fn exited(pid: libc::pid_t) -> bool {
    let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
    unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            info.as_mut_ptr(),
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        ) == 0
            && info.assume_init().si_pid() == pid
    }
}

pub(super) use crate::platform::process::reading_terminal;

pub(super) fn kill_session(fd: RawFd, pid: libc::pid_t) -> Vec<libc::pid_t> {
    let mut groups = std::collections::HashSet::new();
    let mut kill = |group: libc::pid_t| {
        if group > 1 && groups.insert(group) {
            unsafe {
                libc::kill(-group, libc::SIGKILL);
            }
        }
    };
    kill(foreground(fd));
    kill(pid);
    // Interactive shells place background jobs in separate process groups.
    // Only signal groups that belong to this PTY's session.
    crate::platform::process::session_groups(pid, kill);
    groups.into_iter().collect()
}

pub(crate) async fn reap_shell(master: RawFd, child: &mut Child) -> io::Result<ExitStatus> {
    #[cfg(target_os = "macos")]
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        // Darwin waits for pending output before exiting a controlling shell.
        // Once forwarding stops, discard output, including bytes queued while
        // the kill signals were being delivered. This also clears stopped output.
        unsafe { libc::tcflush(master, libc::TCOFLUSH) };
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = master;
        child.wait().await
    }
}

pub(super) fn read(fd: RawFd, bytes: &mut [u8]) -> io::Result<usize> {
    let n = unsafe { libc::read(fd, bytes.as_mut_ptr().cast(), bytes.len()) };
    checked(n as libc::c_int).map(|n| n as usize)
}

pub(super) fn write(fd: RawFd, bytes: &[u8]) -> io::Result<usize> {
    let n = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
    checked(n as libc::c_int).map(|n| n as usize)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Exit {
    code: Option<i32>,
    signal: Option<i32>,
    duration_ms: u64,
}

impl Exit {
    pub fn new(status: Option<ExitStatus>, duration: Duration) -> Self {
        Self {
            code: status.and_then(|status| status.code()),
            signal: status.and_then(|status| status.signal()),
            duration_ms: duration.as_millis() as u64,
        }
    }
}
