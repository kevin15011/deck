use super::{
    fs::{EntryMetadata, PrefixEntry, resolve_prefix_with},
    process::Stat,
};
use std::{
    ffi::{CStr, CString, OsString},
    fs::{self, File, OpenOptions},
    io,
    mem::{MaybeUninit, size_of},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
        },
    },
    path::{Path, PathBuf},
    ptr,
    sync::OnceLock,
};

pub const PLATFORM: &str = "darwin";
pub const SUN_PATH_MAX: usize = 104;
pub const fn catalog_key() -> &'static str {
    "darwin-arm64"
}

pub struct ReadDir {
    stream: ptr::NonNull<libc::DIR>,
    done: bool,
}

pub struct DirEntry {
    name: OsString,
    mode: io::Result<EntryType>,
}

pub struct EntryType(u8);

impl EntryType {
    pub fn is_dir(&self) -> bool {
        self.0 == libc::DT_DIR
    }
    pub fn is_file(&self) -> bool {
        self.0 == libc::DT_REG
    }
    pub fn is_symlink(&self) -> bool {
        self.0 == libc::DT_LNK
    }
}

impl DirEntry {
    pub fn file_name(&self) -> OsString {
        self.name.clone()
    }
    pub fn file_type(&self) -> io::Result<EntryType> {
        match &self.mode {
            Ok(mode) => Ok(EntryType(mode.0)),
            Err(error) => Err(io::Error::from_raw_os_error(
                error.raw_os_error().unwrap_or(libc::EIO),
            )),
        }
    }
}

pub fn read_dir_fd(dir: &File) -> io::Result<ReadDir> {
    // Open a fresh file description so independent enumerations have their own offsets.
    let directory = open_beneath(dir, c".", libc::O_RDONLY | libc::O_DIRECTORY, false)?;
    let duplicate = unsafe { libc::fcntl(directory.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
    if duplicate < 0 {
        return Err(io::Error::last_os_error());
    }
    let stream = unsafe { libc::fdopendir(duplicate) };
    let Some(stream) = ptr::NonNull::new(stream) else {
        let error = io::Error::last_os_error();
        unsafe {
            libc::close(duplicate);
        }
        return Err(error);
    };
    Ok(ReadDir {
        stream,
        done: false,
    })
}

impl Iterator for ReadDir {
    type Item = io::Result<DirEntry>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        loop {
            let entry = unsafe {
                *libc::__error() = 0;
                libc::readdir(self.stream.as_ptr())
            };
            if entry.is_null() {
                self.done = true;
                let error = errno();
                return (error != 0).then(|| Err(io::Error::from_raw_os_error(error)));
            }
            let entry = unsafe { &*entry };
            let name = unsafe { CStr::from_ptr(entry.d_name.as_ptr()) };
            if matches!(name.to_bytes(), b"." | b"..") {
                continue;
            }
            let mode = if entry.d_type != libc::DT_UNKNOWN {
                Ok(EntryType(entry.d_type))
            } else {
                stat_at(unsafe { libc::dirfd(self.stream.as_ptr()) }, name)
                    .map(|meta| EntryType(((meta.st_mode & libc::S_IFMT) >> 12) as u8))
            };
            return Some(Ok(DirEntry {
                name: OsString::from_vec(name.to_bytes().to_vec()),
                mode,
            }));
        }
    }
}

impl Drop for ReadDir {
    fn drop(&mut self) {
        unsafe {
            libc::closedir(self.stream.as_ptr());
        }
    }
}

pub fn real_path(file: &File) -> io::Result<PathBuf> {
    let mut path = [0; libc::PATH_MAX as usize];
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, path.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let path = CStr::from_bytes_until_nul(&path).map_err(|_| io::ErrorKind::InvalidData)?;
    Ok(OsString::from_vec(path.to_bytes().to_vec()).into())
}

pub fn current_path(file: &File) -> io::Result<PathBuf> {
    let path = real_path(file)?;
    let expected = file.metadata()?;
    let current = fs::symlink_metadata(&path)?;
    if (expected.dev(), expected.ino()) != (current.dev(), current.ino()) {
        return Err(io::Error::from_raw_os_error(libc::ESTALE));
    }
    Ok(path)
}

pub fn external_path(file: &File) -> io::Result<String> {
    real_path(file)?
        .into_os_string()
        .into_string()
        .map_err(|_| io::ErrorKind::InvalidData.into())
}

pub fn exec_path(file: &File, verified: &Path) -> io::Result<PathBuf> {
    let pinned = file.metadata()?;
    // A hard-linked rollback backup can survive when the original name has
    // been replaced. Verify and execute the supplied name for that inode.
    let path = verified.canonicalize()?;
    let target = fs::symlink_metadata(&path)?;
    let identity = |meta: &fs::Metadata| (meta.dev(), meta.ino(), meta.uid());
    if !pinned.is_file()
        || pinned.mode() & 0o022 != 0
        || pinned.uid() != 0 && pinned.uid() != unsafe { libc::geteuid() }
        || identity(&pinned) != identity(&target)
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(path)
}

pub(super) fn rename_noreplace(
    old_dir: &File,
    old_name: &CStr,
    new_dir: &File,
    new_name: &CStr,
) -> io::Result<()> {
    if unsafe {
        libc::renameatx_np(
            old_dir.as_raw_fd(),
            old_name.as_ptr(),
            new_dir.as_raw_fd(),
            new_name.as_ptr(),
            libc::RENAME_EXCL,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn open_beneath(
    dir: &File,
    name: &CStr,
    flags: i32,
    same_mount: bool,
) -> io::Result<File> {
    // O_SYMLINK opens the link inode itself. O_NOFOLLOW rejects links.
    let no_follow = if flags & libc::O_SYMLINK == 0 {
        libc::O_NOFOLLOW
    } else {
        0
    };
    let flags = flags | no_follow | libc::O_CLOEXEC | libc::O_NONBLOCK;
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    if same_mount {
        check_mount(dir, file.metadata()?.dev(), true)?;
    }
    Ok(file)
}

fn check_mount(dir: &File, device: u64, same_mount: bool) -> io::Result<()> {
    if same_mount && dir.metadata()?.dev() != device {
        return Err(io::Error::from_raw_os_error(libc::EXDEV));
    }
    Ok(())
}

fn stat_at(dir: RawFd, name: &CStr) -> io::Result<libc::stat> {
    let mut meta = MaybeUninit::uninit();
    if unsafe {
        libc::fstatat(
            dir,
            name.as_ptr(),
            meta.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { meta.assume_init() })
}

pub(super) fn probe_entry(dir: &File, name: &CStr, same_mount: bool) -> io::Result<EntryMetadata> {
    let stat = stat_at(dir.as_raw_fd(), name)?;
    let meta = EntryMetadata {
        dev: stat.st_dev as u64,
        ino: stat.st_ino,
        mode: u32::from(stat.st_mode),
        uid: stat.st_uid,
        len: stat.st_size as u64,
        modified: (stat.st_mtime, stat.st_mtime_nsec),
        changed: (stat.st_ctime, stat.st_ctime_nsec),
        links: u64::from(stat.st_nlink),
        blocks: stat.st_blocks as u64,
    };
    check_mount(dir, meta.dev, same_mount)?;
    Ok(meta)
}

pub(super) fn probe_walk(
    dir: &File,
    name: &CStr,
    same_mount: bool,
) -> io::Result<(EntryMetadata, Option<File>)> {
    let meta = probe_entry(dir, name, same_mount)?;
    let directory = if meta.is_dir() {
        let entry = open_beneath(dir, name, libc::O_RDONLY | libc::O_DIRECTORY, same_mount)?;
        let current = entry.metadata()?;
        if (current.dev(), current.ino()) != (meta.dev, meta.ino) {
            return Err(io::Error::from_raw_os_error(libc::ESTALE));
        }
        Some(entry)
    } else {
        None
    };
    Ok((meta, directory))
}

fn entry_open_flags(mode: libc::mode_t) -> io::Result<i32> {
    match mode & libc::S_IFMT {
        libc::S_IFREG => Ok(libc::O_RDONLY | libc::O_NOFOLLOW),
        libc::S_IFDIR => Ok(libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW),
        libc::S_IFLNK => Ok(libc::O_SYMLINK),
        _ => Err(io::ErrorKind::Unsupported.into()),
    }
}

fn verify_entry(expected: &libc::stat, opened: &fs::Metadata) -> io::Result<()> {
    if (
        expected.st_dev as u64,
        expected.st_ino,
        expected.st_mode & libc::S_IFMT,
    ) != (
        opened.dev(),
        opened.ino(),
        opened.mode() as libc::mode_t & libc::S_IFMT,
    ) {
        return Err(io::Error::from_raw_os_error(libc::ESTALE));
    }
    Ok(())
}

pub(crate) fn pin_entry(dir: &File, name: &CStr) -> io::Result<File> {
    let expected = stat_at(dir.as_raw_fd(), name)?;
    let file = open_beneath(dir, name, entry_open_flags(expected.st_mode)?, false)?;
    verify_entry(&expected, &file.metadata()?)?;
    Ok(file)
}

pub(crate) fn read_pinned(file: &File) -> io::Result<File> {
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    file.try_clone()
}

pub(crate) fn read_pinned_link(dir: &File, name: &CStr, file: &File) -> io::Result<Vec<u8>> {
    let pinned = file.metadata()?;
    if !pinned.is_symlink() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let stamp = |meta: &fs::Metadata| {
        (
            meta.mtime(),
            meta.mtime_nsec(),
            meta.ctime(),
            meta.ctime_nsec(),
        )
    };
    let before = stamp(&dir.metadata()?);
    let fd = dir.as_raw_fd();
    verify_entry(&stat_at(fd, name)?, &pinned)?;
    let mut bytes = vec![0u8; libc::PATH_MAX as usize];
    // Darwin readlinkat resolves a name relative to a directory, so verify
    // the link and parent around the read to detect replacement or rename.
    let size =
        unsafe { libc::readlinkat(fd, name.as_ptr(), bytes.as_mut_ptr().cast(), bytes.len()) };
    if size < 0 {
        return Err(io::Error::last_os_error());
    }
    verify_entry(&stat_at(fd, name)?, &pinned)?;
    if before != stamp(&dir.metadata()?) {
        return Err(io::Error::from_raw_os_error(libc::ESTALE));
    }
    if size as usize == bytes.len() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    bytes.truncate(size as usize);
    Ok(bytes)
}

pub(crate) fn has_empty_acl(file: &File) -> io::Result<bool> {
    acceptable_acl(file, false)
}

fn acceptable_acl(file: &File, allow_deny: bool) -> io::Result<bool> {
    const ACL_TYPE_EXTENDED: libc::c_int = 0x00000100;
    const ACL_FIRST_ENTRY: libc::c_int = 0;
    const ACL_NEXT_ENTRY: libc::c_int = -1;
    const ACL_EXTENDED_DENY: libc::c_int = 2;
    unsafe extern "C" {
        fn acl_get_fd_np(fd: libc::c_int, acl_type: libc::c_int) -> *mut libc::c_void;
        fn acl_get_entry(
            acl: *mut libc::c_void,
            id: libc::c_int,
            entry: *mut *mut libc::c_void,
        ) -> libc::c_int;
        fn acl_get_tag_type(entry: *mut libc::c_void, tag: *mut libc::c_int) -> libc::c_int;
        fn acl_free(object: *mut libc::c_void) -> libc::c_int;
    }
    let acl = unsafe {
        *libc::__error() = 0;
        acl_get_fd_np(file.as_raw_fd(), ACL_TYPE_EXTENDED)
    };
    if acl.is_null() {
        return match errno() {
            0 | libc::ENOENT => Ok(true),
            error => Err(io::Error::from_raw_os_error(error)),
        };
    }
    let mut id = ACL_FIRST_ENTRY;
    let result = loop {
        let mut entry = ptr::null_mut();
        if unsafe { acl_get_entry(acl, id, &mut entry) } != 0 {
            // Darwin returns -1/EINVAL at the end, including for an empty ACL.
            break match errno() {
                libc::EINVAL => Ok(true),
                error => Err(io::Error::from_raw_os_error(error)),
            };
        }
        let mut tag = 0;
        if unsafe { acl_get_tag_type(entry, &mut tag) } != 0 {
            break Err(io::Error::last_os_error());
        }
        // A deny entry only restricts access. Reject allow and unknown tags.
        if !allow_deny || tag != ACL_EXTENDED_DENY {
            break Ok(false);
        }
        id = ACL_NEXT_ENTRY;
    };
    unsafe { acl_free(acl) };
    result
}

pub(crate) fn open_trust_candidate(path: &Path) -> io::Result<File> {
    let expected = fs::symlink_metadata(path)?;
    let flags = entry_open_flags(expected.mode() as libc::mode_t)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)?;
    let opened = file.metadata()?;
    if (expected.dev(), expected.ino(), expected.file_type())
        != (opened.dev(), opened.ino(), opened.file_type())
        || !acceptable_acl(&file, true)?
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

pub fn resolve_system_prefix(path: &Path) -> PathBuf {
    resolve_prefix_with(path, |prefix| {
        let pinned = open_trust_candidate(prefix).ok()?;
        let meta = pinned.metadata().ok()?;
        if meta.is_dir() {
            Some(PrefixEntry::Directory {
                uid: meta.uid(),
                mode: meta.mode(),
            })
        } else if meta.is_symlink() {
            let parent = open_trust_candidate(prefix.parent()?).ok()?;
            let name = CString::new(prefix.file_name()?.as_bytes()).ok()?;
            Some(PrefixEntry::Symlink {
                uid: meta.uid(),
                target: OsString::from_vec(read_pinned_link(&parent, &name, &pinned).ok()?).into(),
            })
        } else {
            None
        }
    })
}

pub fn unix_socket_registered(socket: &Path) -> bool {
    match fs::symlink_metadata(socket) {
        Ok(meta) if !meta.file_type().is_socket() => return false,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return false,
        Err(_) => return true,
        Ok(_) => {}
    }
    let path = socket.as_os_str().as_bytes();
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if path.len() >= addr.sun_path.len() || path.contains(&0) {
        return true;
    }
    let len = std::mem::offset_of!(libc::sockaddr_un, sun_path) + path.len();
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    addr.sun_len = len as u8;
    for (dest, &byte) in addr.sun_path.iter_mut().zip(path) {
        *dest = byte as libc::c_char;
    }
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
    if fd < 0 {
        return true;
    }
    let stream = unsafe { OwnedFd::from_raw_fd(fd) };
    let fd = stream.as_raw_fd();
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0
        || unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } < 0
    {
        return true;
    }
    if unsafe {
        libc::connect(
            fd,
            (&addr as *const libc::sockaddr_un).cast(),
            len as libc::socklen_t,
        )
    } == 0
    {
        return true;
    }
    !matches!(errno(), libc::ENOENT | libc::ECONNREFUSED)
}

pub fn errno() -> i32 {
    unsafe { *libc::__error() }
}

pub fn cloexec_socketpair() -> io::Result<[RawFd; 2]> {
    let mut pair = [0; 2];
    if unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, pair.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    for fd in pair {
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            let error = io::Error::last_os_error();
            for fd in pair {
                unsafe {
                    libc::close(fd);
                }
            }
            return Err(error);
        }
    }
    Ok(pair)
}

/// # Safety
/// The caller must exclusively control all process descriptors outside `keep`.
pub unsafe fn close_all_except(keep: &[RawFd], bound: RawFd) {
    for fd in 0..bound {
        if !keep.contains(&fd) {
            unsafe {
                libc::close(fd);
            }
        }
    }
}

static STARTUP_EXE: OnceLock<File> = OnceLock::new();

pub fn pin_startup_exe() -> io::Result<()> {
    let file = File::open(std::env::current_exe()?)?;
    STARTUP_EXE
        .set(file)
        .map_err(|_| io::Error::from_raw_os_error(libc::EALREADY))
}

pub fn current_exe_pinned() -> io::Result<File> {
    STARTUP_EXE
        .get()
        .ok_or_else(|| io::Error::other("Startup executable was not pinned"))?
        .try_clone()
}

pub fn current_exe_metadata() -> io::Result<fs::Metadata> {
    current_exe_pinned()?.metadata()
}

pub fn boot_id() -> io::Result<String> {
    let mut bytes = [0u8; 64];
    let mut len = bytes.len();
    if unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            bytes.as_mut_ptr().cast(),
            &mut len,
            ptr::null_mut(),
            0,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    let uuid = CStr::from_bytes_with_nul(&bytes[..len]).map_err(|_| io::ErrorKind::InvalidData)?;
    uuid.to_str()
        .map(str::to_owned)
        .map_err(|_| io::ErrorKind::InvalidData.into())
}

// Darwin LP64 kinfo_proc from XNU's sys/proc.h and sys/sysctl.h.
// Opaque ranges cover fields this module does not read. The offsets are
// p_starttime = 0, p_stat = 36, p_pid = 40 and e_pgid = 564.
#[repr(C)]
struct KinfoProc {
    start: libc::timeval,
    _proc_prefix: [u8; 20],
    state: u8,
    pid: libc::pid_t,
    _proc_and_eproc: [u8; 520],
    pgid: libc::pid_t,
    _eproc_tail: [u8; 80],
}

const _: () = {
    use std::mem::offset_of;
    assert!(size_of::<KinfoProc>() == 648);
    assert!(offset_of!(KinfoProc, state) == 36);
    assert!(offset_of!(KinfoProc, pid) == 40);
    assert!(offset_of!(KinfoProc, pgid) == 564);
};

impl KinfoProc {
    fn stat(&self) -> Stat {
        Stat {
            pid: self.pid,
            starttime: (self.start.tv_sec as u64) * 1_000_000 + self.start.tv_usec as u64,
            zombie: u32::from(self.state) == libc::SZOMB,
            group: self.pgid,
        }
    }
}

fn processes(kind: libc::c_int, id: Option<libc::pid_t>) -> io::Result<Vec<Stat>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, kind, id.unwrap_or(0)];
    let count = if id.is_some() { 4 } else { 3 };
    for _ in 0..4 {
        let mut len = 0;
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                count,
                ptr::null_mut(),
                &mut len,
                ptr::null_mut(),
                0,
            )
        } < 0
        {
            return Err(io::Error::last_os_error());
        }
        if len == 0 {
            return Ok(Vec::new());
        }
        let mut rows: Vec<MaybeUninit<KinfoProc>> =
            Vec::with_capacity(len.div_ceil(size_of::<KinfoProc>()) + 16);
        len = rows.capacity() * size_of::<KinfoProc>();
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                count,
                rows.as_mut_ptr().cast(),
                &mut len,
                ptr::null_mut(),
                0,
            )
        } == 0
        {
            if len > rows.capacity() * size_of::<KinfoProc>() || len % size_of::<KinfoProc>() != 0 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            unsafe {
                rows.set_len(len / size_of::<KinfoProc>());
            }
            return Ok(rows
                .iter()
                .map(|row| unsafe { row.assume_init_ref() }.stat())
                .collect());
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ENOMEM) {
            return Err(error);
        }
    }
    Err(io::Error::from_raw_os_error(libc::ENOMEM))
}

pub fn stat(pid: libc::pid_t) -> io::Result<Stat> {
    stat_noalloc(pid)
}

// A KERN_PROC_PID request returns at most one row. Keep this usable in an
// already-forked process without accessing the allocator or process locks.
pub(super) fn stat_noalloc(pid: libc::pid_t) -> io::Result<Stat> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, pid];
    let mut row = MaybeUninit::<KinfoProc>::uninit();
    let mut len = size_of::<KinfoProc>();
    if unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            4,
            row.as_mut_ptr().cast(),
            &mut len,
            ptr::null_mut(),
            0,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    if len == 0 {
        return Err(io::ErrorKind::NotFound.into());
    }
    if len != size_of::<KinfoProc>() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let stat = unsafe { row.assume_init_ref() }.stat();
    if stat.pid != pid {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(stat)
}

pub fn zombie_starttime(pid: libc::pid_t) -> Option<u64> {
    let stat = stat(pid).ok()?;
    stat.zombie.then_some(stat.starttime)
}

pub fn group_members(pgid: libc::pid_t) -> io::Result<Vec<Stat>> {
    processes(libc::KERN_PROC_PGRP, Some(pgid))
}

// The lifeline runs after fork and cannot use the process allocator.
pub(super) fn group_has_live_members_since(pgid: libc::pid_t, start: u64) -> io::Result<bool> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PGRP, pgid];
    let row_size = size_of::<KinfoProc>();
    for _ in 0..4 {
        let mut len = 0;
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                4,
                ptr::null_mut(),
                &mut len,
                ptr::null_mut(),
                0,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        if len == 0 {
            return Ok(false);
        }
        let capacity = len;
        let buffer = unsafe {
            libc::mmap(
                ptr::null_mut(),
                capacity,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            )
        };
        if buffer == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let result =
            if unsafe { libc::sysctl(mib.as_mut_ptr(), 4, buffer, &mut len, ptr::null_mut(), 0) }
                != 0
            {
                Err(io::Error::last_os_error())
            } else if len > capacity || len % row_size != 0 {
                Err(io::ErrorKind::InvalidData.into())
            } else {
                // The kernel wrote len bytes of these fixed-width rows. All fields
                // are integers or byte arrays, which admit any bit pattern.
                let rows = unsafe {
                    std::slice::from_raw_parts(buffer.cast::<KinfoProc>(), len / row_size)
                };
                let mut live = false;
                let mut foreign = false;
                for member in rows.iter().map(KinfoProc::stat) {
                    if !member.zombie {
                        live = true;
                        foreign |= member.group != pgid
                            || member.starttime < start
                            || member.pid == pgid && member.starttime != start;
                    }
                }
                Ok(live && !foreign)
            };
        unsafe { libc::munmap(buffer, capacity) };
        if !matches!(&result, Err(error) if error.raw_os_error() == Some(libc::ENOMEM)) {
            return result;
        }
    }
    Err(io::Error::from_raw_os_error(libc::ENOMEM))
}

pub fn session_groups(sid: libc::pid_t, mut visit: impl FnMut(libc::pid_t)) {
    for stat in processes(libc::KERN_PROC_ALL, None).unwrap_or_default() {
        if stat.pid > 0 && unsafe { libc::getsid(stat.pid) } == sid {
            visit(stat.group);
        }
    }
}

pub fn physical_cores() -> Option<usize> {
    [c"hw.perflevel0.physicalcpu", c"hw.physicalcpu"]
        .into_iter()
        .find_map(|name| {
            let mut cores = 0i32;
            let mut len = size_of::<i32>();
            let status = unsafe {
                libc::sysctlbyname(
                    name.as_ptr(),
                    (&mut cores as *mut i32).cast(),
                    &mut len,
                    ptr::null_mut(),
                    0,
                )
            };
            (status == 0 && len == size_of::<i32>() && cores > 0).then_some(cores as usize)
        })
}

// _IOC(IOC_OUT, 't', 83, 128) from Darwin sys/ttycom.h.
// libc 0.2.191 does not expose this ioctl.
const TIOCPTYGNAME: libc::c_ulong = 0x4080_7453;

pub(crate) fn pty_slave_name(master: RawFd) -> io::Result<[libc::c_char; 128]> {
    let mut name = [0; 128];
    if unsafe { libc::ioctl(master, TIOCPTYGNAME, name.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(name)
}

// Darwin does not expose the active syscall and fd here. Sleeping in the
// foreground is a weaker indication than observing a read from the slave.
pub(crate) fn reading_terminal(master: RawFd, pid: libc::pid_t) -> bool {
    if unsafe { libc::tcgetpgrp(master) } != pid {
        return false;
    }
    let mut info = MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let read = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    read == size && unsafe { info.assume_init_ref() }.pbi_status == libc::SSLEEP
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn system_temp_alias_resolves_through_trusted_prefixes() {
        for path in ["/", "/private", "/tmp"] {
            open_trust_candidate(Path::new(path)).unwrap_or_else(|error| panic!("{path}: {error}"));
        }
        assert_eq!(
            resolve_system_prefix(Path::new("/tmp/deck-test")),
            Path::new("/private/tmp/deck-test")
        );
    }

    #[test]
    fn trust_candidates_reject_extended_permissions_on_the_open_inode() {
        struct ClearAcl<'a>(&'a Path);

        impl Drop for ClearAcl<'_> {
            fn drop(&mut self) {
                let status = Command::new("/bin/chmod").arg("-N").arg(self.0).status();
                if !std::thread::panicking() {
                    assert!(status.unwrap().success(), "failed to clear fixture ACL");
                }
            }
        }

        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("directory");
        fs::create_dir(&path).unwrap();
        let pinned = open_trust_candidate(&path).unwrap();
        let clear_acl = ClearAcl(&path);
        assert!(
            Command::new("/bin/chmod")
                .args(["+a", "everyone deny delete"])
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        assert!(acceptable_acl(&pinned, true).unwrap());
        assert!(
            Command::new("/bin/chmod")
                .args(["+a#", "1", "everyone allow add_file"])
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        assert!(!acceptable_acl(&pinned, true).unwrap());
        assert_eq!(
            open_trust_candidate(&path).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        drop(clear_acl);
        temp.close().unwrap();
    }

    #[test]
    fn pinned_executable_can_restart_from_a_verified_backup_name() {
        let temp = tempfile::tempdir().unwrap();
        let launcher = temp.path().join("deck");
        let backup = temp.path().join("backup");
        let replacement = temp.path().join("candidate");
        fs::write(&launcher, b"running").unwrap();
        let pinned = File::open(&launcher).unwrap();
        fs::hard_link(&launcher, &backup).unwrap();
        fs::write(&replacement, b"update").unwrap();
        fs::rename(replacement, &launcher).unwrap();
        assert!(exec_path(&pinned, &launcher).is_err());
        assert_eq!(
            exec_path(&pinned, &backup).unwrap(),
            backup.canonicalize().unwrap()
        );
    }

    #[test]
    fn pin_entry_refuses_fifos_before_opening_them() {
        let temp = tempfile::tempdir().unwrap();
        let dir = File::open(temp.path()).unwrap();
        assert_eq!(
            unsafe { libc::mkfifoat(dir.as_raw_fd(), c"fifo".as_ptr(), 0o600) },
            0
        );
        assert_eq!(
            pin_entry(&dir, c"fifo").unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
    }
}

pub(super) fn private_stdio(bound: RawFd) -> io::Result<()> {
    super::child::mark_private(bound)
}
