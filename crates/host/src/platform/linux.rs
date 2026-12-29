use super::{fs::EntryMetadata, process::Stat};
use std::{
    ffi::CStr,
    fs::{self, File},
    io,
    os::fd::{AsRawFd, FromRawFd, RawFd},
    path::{Path, PathBuf},
};

pub const PLATFORM: &str = "linux";
pub const SUN_PATH_MAX: usize = 108;
pub const fn catalog_key() -> &'static str {
    "linux-x64"
}

pub use std::fs::ReadDir;

pub fn current_path(file: &File) -> io::Result<PathBuf> {
    Ok(PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd())))
}

pub fn external_path(file: &File) -> io::Result<String> {
    Ok(format!(
        "/proc/{}/fd/{}",
        std::process::id(),
        file.as_raw_fd()
    ))
}

pub fn read_dir_fd(dir: &File) -> io::Result<ReadDir> {
    fs::read_dir(current_path(dir)?)
}

pub fn real_path(file: &File) -> io::Result<PathBuf> {
    fs::read_link(current_path(file)?)
}

pub fn exec_path(file: &File, _: &Path) -> io::Result<PathBuf> {
    current_path(file)
}

pub(super) fn rename_noreplace(
    old_dir: &File,
    old_name: &CStr,
    new_dir: &File,
    new_name: &CStr,
) -> io::Result<()> {
    if unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            old_dir.as_raw_fd(),
            old_name.as_ptr(),
            new_dir.as_raw_fd(),
            new_name.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn open_beneath(
    dir: &File,
    entry: &CStr,
    flags: i32,
    same_mount: bool,
) -> io::Result<File> {
    let flags = flags | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    let flags = if flags & libc::O_PATH == 0 {
        flags | libc::O_NONBLOCK
    } else {
        flags
    };
    let fd = if same_mount {
        // RESOLVE_NO_XDEV also rejects bind mounts on the same device.
        let how = [flags as u64, 0, 0x01_u64];
        unsafe {
            libc::syscall(
                libc::SYS_openat2,
                dir.as_raw_fd(),
                entry.as_ptr(),
                how.as_ptr(),
                size_of_val(&how),
            ) as i32
        }
    } else {
        unsafe { libc::openat(dir.as_raw_fd(), entry.as_ptr(), flags) }
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

pub(crate) fn pin_entry(dir: &File, entry: &CStr) -> io::Result<File> {
    open_beneath(dir, entry, libc::O_PATH, false)
}

pub(crate) fn read_pinned(file: &File) -> io::Result<File> {
    File::open(current_path(file)?)
}

pub(crate) fn read_pinned_link(_: &File, _: &CStr, file: &File) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0u8; 4096];
    let size = unsafe {
        libc::readlinkat(
            file.as_raw_fd(),
            c"".as_ptr(),
            bytes.as_mut_ptr().cast(),
            bytes.len(),
        )
    };
    if size < 0 {
        return Err(io::Error::last_os_error());
    }
    if size as usize == bytes.len() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    bytes.truncate(size as usize);
    Ok(bytes)
}

pub(super) fn probe_entry(dir: &File, entry: &CStr, same_mount: bool) -> io::Result<EntryMetadata> {
    let file = open_beneath(dir, entry, libc::O_PATH, same_mount)?;
    Ok(EntryMetadata::from(&file.metadata()?))
}

pub(super) fn probe_walk(
    dir: &File,
    entry: &CStr,
    same_mount: bool,
) -> io::Result<(EntryMetadata, Option<File>)> {
    let file = open_beneath(dir, entry, libc::O_PATH, same_mount)?;
    let meta = EntryMetadata::from(&file.metadata()?);
    Ok((meta, meta.is_dir().then_some(file)))
}

pub fn resolve_system_prefix(path: &Path) -> PathBuf {
    path.to_owned()
}

pub fn unix_socket_registered(socket: &Path) -> bool {
    let Ok(table) = fs::read_to_string("/proc/net/unix") else {
        return true;
    };
    table
        .lines()
        .filter_map(|line| line.splitn(8, ' ').nth(7))
        .any(|name| Path::new(name.trim()) == socket)
}

pub fn errno() -> i32 {
    unsafe { *libc::__errno_location() }
}

pub fn cloexec_socketpair() -> io::Result<[RawFd; 2]> {
    let mut pipe = [0; 2];
    if unsafe {
        libc::socketpair(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_CLOEXEC,
            0,
            pipe.as_mut_ptr(),
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(pipe)
}

/// # Safety
/// The caller must exclusively control all process descriptors outside `keep`.
pub unsafe fn close_all_except(keep: &[RawFd], bound: RawFd) {
    let mut first = 0;
    let mut fallback = false;
    loop {
        let next = keep.iter().copied().filter(|fd| *fd >= first).min();
        let last = next.map_or(i32::MAX, |fd| fd - 1);
        if first <= last
            && unsafe { libc::syscall(libc::SYS_close_range, first as u32, last as u32, 0u32) } != 0
        {
            fallback = true;
        }
        let Some(next) = next else { break };
        first = next + 1;
    }
    if fallback {
        for fd in 0..bound {
            if !keep.contains(&fd) {
                unsafe {
                    libc::close(fd);
                }
            }
        }
    }
}

pub fn current_exe_pinned() -> io::Result<File> {
    File::open("/proc/self/exe")
}

pub fn current_exe_metadata() -> io::Result<fs::Metadata> {
    fs::metadata("/proc/self/exe")
}

pub fn boot_id() -> io::Result<String> {
    fs::read_to_string("/proc/sys/kernel/random/boot_id")
}

pub fn stat(pid: libc::pid_t) -> io::Result<Stat> {
    let path = if pid == std::process::id() as libc::pid_t {
        "/proc/self/stat".into()
    } else {
        format!("/proc/{pid}/stat")
    };
    parse_stat(pid, &fs::read_to_string(path)?)
}

pub fn zombie_starttime(pid: libc::pid_t) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, fields) = stat.rsplit_once(") ")?;
    let mut parts = fields.split_whitespace();
    if parts.next()? != "Z" {
        return None;
    }
    // Field 3 is state and field 22 is starttime.
    parts.nth(18)?.parse::<u64>().ok()
}

fn parse_stat(pid: libc::pid_t, text: &str) -> io::Result<Stat> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    let (_, fields) = text.rsplit_once(')').ok_or_else(invalid)?;
    let mut fields = fields.split_whitespace();
    let zombie = matches!(fields.next().ok_or_else(invalid)?, "Z" | "X");
    let group = fields
        .nth(1)
        .ok_or_else(invalid)?
        .parse()
        .map_err(|_| invalid())?;
    let starttime = fields
        .nth(16)
        .ok_or_else(invalid)?
        .parse()
        .map_err(|_| invalid())?;
    Ok(Stat {
        pid,
        starttime,
        zombie,
        group,
    })
}

pub fn group_members(pgid: libc::pid_t) -> io::Result<Vec<Stat>> {
    let mut members = Vec::new();
    for entry in fs::read_dir("/proc")? {
        let entry = entry?;
        let Ok(pid) = entry.file_name().to_string_lossy().parse() else {
            continue;
        };
        match fs::read_to_string(entry.path().join("stat")).and_then(|text| parse_stat(pid, &text))
        {
            Ok(stat) if stat.group == pgid => members.push(stat),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(members)
}

pub fn session_groups(sid: libc::pid_t, mut visit: impl FnMut(libc::pid_t)) {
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
                && session.parse::<libc::pid_t>() == Ok(sid)
                && let Ok(group) = group.parse::<libc::pid_t>()
            {
                visit(group);
            }
        }
    }
}

pub fn physical_cores() -> Option<usize> {
    fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|info| parse_physical_cores(&info))
}

/// Distinct (physical id, core id) pairs; None when the kernel omits topology.
pub(crate) fn parse_physical_cores(cpuinfo: &str) -> Option<usize> {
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

pub(super) fn enable_subreaper() -> io::Result<()> {
    if unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

// Called in pre_exec after group setup.
pub(super) fn parent_death_signal(signal: libc::c_int) -> io::Result<()> {
    if unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, signal) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn direct_child_pids() -> Vec<i32> {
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

// Linux exposes the active syscall and its descriptor without reading PTY input.
pub(crate) fn reading_terminal(master: RawFd, pid: libc::pid_t) -> bool {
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

pub(crate) fn pty_slave_name(master: RawFd) -> io::Result<[libc::c_char; 256]> {
    let mut name = [0; 256];
    let result = unsafe { libc::ptsname_r(master, name.as_mut_ptr(), name.len()) };
    if result != 0 {
        return Err(io::Error::from_raw_os_error(result));
    }
    Ok(name)
}

// Preserve Command's exec-error pipe until exec, even when launch fails.
pub(super) fn private_stdio(bound: RawFd) -> io::Result<()> {
    if unsafe { libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, libc::CLOSE_RANGE_CLOEXEC) } == 0 {
        return Ok(());
    }
    // CLOSE_RANGE_CLOEXEC needs Linux 5.11.
    super::child::mark_private(bound)
}
