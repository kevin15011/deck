use std::{
    ffi::{OsStr, OsString},
    io,
    os::{
        fd::{FromRawFd, OwnedFd, RawFd},
        unix::process::{CommandExt, ExitStatusExt},
    },
    path::Path,
    process::{ExitStatus, Stdio},
    time::Duration,
};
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

pub(super) fn spawn(
    cwd: &Path,
    size: Size,
    action: Option<&str>,
) -> io::Result<(AsyncFd<OwnedFd>, Child)> {
    // Allocate descriptors with CLOEXEC at open time. Other host threads can
    // spawn children concurrently, so setting this flag afterward would race.
    let master_fd = checked(unsafe {
        libc::posix_openpt(libc::O_RDWR | libc::O_CLOEXEC | libc::O_NONBLOCK | libc::O_NOCTTY)
    })?;
    let master_owned = unsafe { OwnedFd::from_raw_fd(master_fd) };
    checked(unsafe { libc::grantpt(master_fd) })?;
    checked(unsafe { libc::unlockpt(master_fd) })?;
    let mut name = [0; 256];
    let result = unsafe { libc::ptsname_r(master_fd, name.as_mut_ptr(), name.len()) };
    if result != 0 {
        return Err(io::Error::from_raw_os_error(result));
    }
    let slave = checked(unsafe {
        libc::open(
            name.as_ptr(),
            libc::O_RDWR | libc::O_CLOEXEC | libc::O_NOCTTY,
        )
    })?;
    let slave = unsafe { OwnedFd::from_raw_fd(slave) };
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
    #[cfg(target_os = "linux")]
    checked(unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1) })?;
    #[cfg(target_os = "linux")]
    let parent = std::process::id() as libc::pid_t;
    // Only async-signal-safe syscalls may run between fork and exec.
    unsafe {
        command.pre_exec(move || {
            #[cfg(target_os = "linux")]
            {
                checked(libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGHUP))?;
                if libc::getppid() != parent {
                    return Err(io::Error::from_raw_os_error(libc::ESRCH));
                }
            }
            checked(libc::setsid())?;
            checked(libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY, 0))?;
            Ok(())
        });
    }
    let child = tokio::process::Command::from(command)
        .kill_on_drop(true)
        .spawn()?;
    Ok((master, child))
}

pub(super) fn resize(fd: RawFd, size: Size) -> io::Result<()> {
    checked(unsafe { libc::ioctl(fd, libc::TIOCSWINSZ, &size.winsize()) })?;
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

// Linux exposes the active syscall and its descriptor without reading PTY input.
#[cfg(target_os = "linux")]
pub(super) fn reading_terminal(master: RawFd, pid: libc::pid_t) -> bool {
    let mut number: libc::c_uint = 0;
    if unsafe { libc::ioctl(master, libc::TIOCGPTN, &mut number) } < 0 {
        return false;
    }
    let Ok(syscall) = std::fs::read_to_string(format!("/proc/{pid}/syscall")) else {
        return false;
    };
    let mut words = syscall.split_whitespace();
    let Some(call) = words
        .next()
        .and_then(|word| word.parse::<libc::c_long>().ok())
    else {
        return false;
    };
    if call != libc::SYS_read && call != libc::SYS_readv {
        return false;
    }
    let Some(fd) = words
        .next()
        .and_then(|word| u32::from_str_radix(word.trim_start_matches("0x"), 16).ok())
    else {
        return false;
    };
    let Ok(path) = std::fs::read_link(format!("/proc/{pid}/fd/{fd}")) else {
        return false;
    };
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let slave = std::fs::metadata(format!("/dev/pts/{number}"));
    let fd = std::fs::metadata(format!("/proc/{pid}/fd/{fd}"));
    // Device identity handles descriptors opened through /dev/tty as well.
    path == Path::new(&format!("/dev/pts/{number}"))
        || matches!((slave, fd), (Ok(a), Ok(b)) if b.file_type().is_char_device()
            && (a.rdev() == b.rdev() || path == Path::new("/dev/tty")))
}

#[cfg(not(target_os = "linux"))]
pub(super) fn reading_terminal(_: RawFd, _: libc::pid_t) -> bool {
    false
}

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
    #[cfg(target_os = "linux")]
    if let Ok(entries) = std::fs::read_dir("/proc") {
        for entry in entries.flatten() {
            if !entry
                .file_name()
                .as_encoded_bytes()
                .iter()
                .all(u8::is_ascii_digit)
            {
                continue;
            }
            let Ok(stat) = std::fs::read(entry.path().join("stat")) else {
                continue;
            };
            let Some(end) = stat.iter().rposition(|&b| b == b')') else {
                continue;
            };
            let Ok(fields) = std::str::from_utf8(&stat[end + 1..]) else {
                continue;
            };
            let mut fields = fields.split_whitespace().skip(2);
            if let (Some(group), Some(session)) = (fields.next(), fields.next())
                && session.parse::<libc::pid_t>() == Ok(pid)
                && let Ok(group) = group.parse::<libc::pid_t>()
            {
                kill(group);
            }
        }
    }
    groups.into_iter().collect()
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
