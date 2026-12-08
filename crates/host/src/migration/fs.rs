//! Descriptor-relative access for the confirmed migration inventory.
use crate::platform::fs::{self as platform, EntryMetadata, name};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    fs::{File, Metadata},
    io,
    os::fd::AsRawFd,
    path::{Component, Path},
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
        Self::of_entry(&EntryMetadata::from(meta))
    }
    pub fn of_entry(meta: &EntryMetadata) -> Self {
        Self {
            dev: meta.dev,
            ino: meta.ino,
            mode: meta.mode,
            uid: meta.uid,
            len: meta.len,
            modified: meta.modified,
            changed: meta.changed,
            links: meta.links,
            bytes: meta.blocks.saturating_mul(512),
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

pub(crate) use platform::current_path as fd_path;
pub(crate) use platform::open_beneath as open;

pub(crate) fn probe(path: &Path) -> io::Result<EntryMetadata> {
    let parent = directory(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let entry = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    platform::probe_entry(&parent, entry, true)
}

pub(crate) fn probe_walk(path: &Path) -> io::Result<(EntryMetadata, Option<File>)> {
    let parent = directory(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let entry = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    platform::probe_walk(&parent, entry, true)
}

pub(crate) fn directory(path: &Path) -> io::Result<File> {
    if !path.is_absolute() {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    let path = platform::resolve_system_prefix(path);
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
