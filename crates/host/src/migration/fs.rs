//! Descriptor-relative access for the confirmed migration inventory.
use serde::{Deserialize, Serialize};
use std::{
    ffi::{CString, OsStr},
    fs::{File, Metadata},
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Stamp {
    dev: u64,
    ino: u64,
    mode: u32,
    uid: u32,
    len: u64,
    modified: (i64, i64),
    changed: (i64, i64),
    pub links: u64,
    pub bytes: u64,
}
impl Stamp {
    pub fn of(meta: &Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            mode: meta.mode(),
            uid: meta.uid(),
            len: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
            links: meta.nlink(),
            bytes: meta.blocks().saturating_mul(512),
        }
    }
    pub fn identity(&self) -> (u64, u64) {
        (self.dev, self.ino)
    }
    pub fn matches_deletion(&self, current: &Self, directory: bool) -> bool {
        self.identity() == current.identity()
            && self.mode == current.mode
            && self.uid == current.uid
            && (directory
                || self.len == current.len
                    && self.modified == current.modified
                    && (self.changed == current.changed || current.links < self.links))
    }
}

pub(crate) fn fd_path(fd: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", fd.as_raw_fd()))
}

fn name(value: &OsStr) -> io::Result<CString> {
    if !matches!(
        Path::new(value).components().collect::<Vec<_>>().as_slice(),
        [Component::Normal(_)]
    ) || value.as_bytes().contains(&b'/')
    {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    CString::new(value.as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
}

pub(crate) fn open(dir: &File, entry: &OsStr, flags: i32, same_mount: bool) -> io::Result<File> {
    let entry = name(entry)?;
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

pub(crate) fn directory(path: &Path) -> io::Result<File> {
    if !path.is_absolute() {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    let mut dir = File::open("/")?;
    for part in path.components().skip(1) {
        let Component::Normal(entry) = part else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        };
        dir = open(&dir, entry, libc::O_RDONLY | libc::O_DIRECTORY, false)?;
    }
    Ok(dir)
}

pub(crate) fn entry(path: &Path, flags: i32) -> io::Result<File> {
    let parent = directory(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    open(
        &parent,
        path.file_name().ok_or(io::ErrorKind::InvalidInput)?,
        flags,
        true,
    )
}

pub(crate) fn unlink_entry(parent: &File, entry: &OsStr, directory: bool) -> io::Result<()> {
    let entry = name(entry)?;
    let flags = if directory { libc::AT_REMOVEDIR } else { 0 };
    if unsafe { libc::unlinkat(parent.as_raw_fd(), entry.as_ptr(), flags) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn unlink(parent: &File, entry: &OsStr, directory: bool) -> io::Result<()> {
    unlink_entry(parent, entry, directory)?;
    parent.sync_all()
}
