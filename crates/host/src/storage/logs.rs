//! Rotation is coordinated by the host lock and a lease on the active log
//! inherited by stdout and stderr. Only a closed, recorded inode can become
//! an archive. The archive directory is private to the daemon user.
use crate::migration::fs as safe;
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{
    ffi::{CString, OsStr},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::Path,
};

pub(super) const ARCHIVES: &str = "host-log-archives";
const ACTIVE: &str = "host.log";
const OWNER: &str = ".deck2-host-log-owner";
const ROTATE_AT: u64 = 8 * 1024 * 1024;
const MAX_ARCHIVES: usize = 128;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Identity {
    dev: u64,
    ino: u64,
    uid: u32,
    mode: u32,
}

impl Identity {
    fn of(meta: &fs::Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            uid: meta.uid(),
            mode: meta.mode(),
        }
    }
}

fn protected(meta: &fs::Metadata) -> bool {
    meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0
}

fn directory(state: &Path) -> io::Result<File> {
    let dir = safe::directory(state)?;
    if !protected(&dir.metadata()?) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(dir)
}

fn archive_directory(state: &File) -> io::Result<File> {
    let dir = safe::open(
        state,
        OsStr::new(ARCHIVES),
        libc::O_RDONLY | libc::O_DIRECTORY,
        true,
    )?;
    if !protected(&dir.metadata()?) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(dir)
}

fn identity(dir: &File, name: &OsStr) -> Option<Identity> {
    let file = safe::open(dir, name, libc::O_RDONLY, true).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || !protected(&meta) || meta.nlink() != 1 || meta.len() > 512 {
        return None;
    }
    let mut value = Vec::new();
    file.take(513).read_to_end(&mut value).ok()?;
    serde_json::from_slice(&value).ok()
}

fn record(dir: &File, name: &OsStr, id: Identity) -> io::Result<()> {
    let path = safe::fd_path(dir);
    let mut temp = tempfile::NamedTempFile::new_in(&path)?;
    serde_json::to_writer(&mut temp, &id)?;
    temp.flush()?;
    temp.as_file().sync_all()?;
    temp.persist(path.join(name)).map_err(|err| err.error)?;
    dir.sync_all()
}

fn rename_archive(state: &File, archives: &File, name: &str) -> io::Result<()> {
    let name = CString::new(name)?;
    if unsafe {
        libc::renameat2(
            state.as_raw_fd(),
            c"host.log".as_ptr(),
            archives.as_raw_fd(),
            name.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    archives.sync_all()?;
    state.sync_all()
}

pub(crate) fn prepare(state: &Path) -> io::Result<File> {
    prepare_at_size(state, ROTATE_AT)
}

pub(super) fn prepare_at_size(state: &Path, threshold: u64) -> io::Result<File> {
    let dir = directory(state)?;
    let path = safe::fd_path(&dir).join(ACTIVE);
    let existing = OpenOptions::new()
        .append(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path);
    match existing {
        Ok(log) => {
            let meta = log.metadata()?;
            if !meta.is_file() || !protected(&meta) || meta.nlink() != 1 {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            FileExt::try_lock_exclusive(&log)?;
            let id = Identity::of(&meta);
            if meta.len() < threshold || identity(&dir, OsStr::new(OWNER)) != Some(id) {
                // Existing logs without an ownership record can still be used
                // for diagnostics. They never become eligible for deletion.
                return Ok(log);
            }
            match fs::DirBuilder::new()
                .mode(0o700)
                .create(safe::fd_path(&dir).join(ARCHIVES))
            {
                Ok(()) => {}
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err),
            }
            let archives = archive_directory(&dir)?;
            let current = safe::open(&dir, OsStr::new(ACTIVE), libc::O_PATH, true)?.metadata()?;
            if Identity::of(&current) != id || current.nlink() != 1 {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            let name = format!("{}-{}", crate::now(), uuid::Uuid::new_v4());
            record(&archives, OsStr::new(&format!("{name}.json")), id)?;
            rename_archive(&dir, &archives, &format!("{name}.log"))?;
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    let log = OpenOptions::new()
        .append(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    FileExt::try_lock_exclusive(&log)?;
    record(&dir, OsStr::new(OWNER), Identity::of(&log.metadata()?))?;
    Ok(log)
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Archive {
    path: String,
    allocated_bytes: u64,
    #[serde(skip)]
    name: String,
    #[serde(skip)]
    stamp: safe::Stamp,
    #[serde(skip)]
    directory: (u64, u64),
}

fn open_archive(dir: &File, name: &str, id: Identity) -> Option<(File, safe::Stamp)> {
    let file = safe::open(dir, OsStr::new(name), libc::O_RDONLY, true).ok()?;
    let meta = file.metadata().ok()?;
    if meta.is_file() && meta.nlink() == 1 && protected(&meta) && Identity::of(&meta) == id {
        // Rotation owns this lease before renaming. A still-running writer
        // holding the active lease makes a file ineligible even after rename.
        FileExt::try_lock_exclusive(&file).ok()?;
        Some((file, safe::Stamp::of(&meta)))
    } else {
        None
    }
}

pub(super) fn eligible(state: &Path) -> io::Result<Vec<Archive>> {
    let dir = directory(state)?;
    let archives = match archive_directory(&dir) {
        Ok(dir) => dir,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    let dir_id = safe::Stamp::of(&archives.metadata()?).identity();
    let mut found = Vec::new();
    for entry in fs::read_dir(safe::fd_path(&archives))? {
        let name = entry?.file_name();
        let Some(stem) = name.to_str().and_then(|n| n.strip_suffix(".json")) else {
            continue;
        };
        let Some((ms, nonce)) = stem.split_once('-') else {
            continue;
        };
        if ms.parse::<u64>().is_err() || uuid::Uuid::parse_str(nonce).is_err() {
            continue;
        }
        let Some(id) = identity(&archives, &name) else {
            continue;
        };
        let name = format!("{stem}.log");
        if let Some((_file, stamp)) = open_archive(&archives, &name, id) {
            found.push(Archive {
                path: state.join(ARCHIVES).join(&name).display().to_string(),
                allocated_bytes: stamp.bytes,
                name,
                stamp,
                directory: dir_id,
            });
            if found.len() == MAX_ARCHIVES {
                break;
            }
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(found)
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Cleared {
    released_bytes: u64,
    deleted_count: usize,
    skipped_count: usize,
}

pub(super) fn clear(state: &Path, eligible: &[Archive]) -> Cleared {
    let Ok(archives) = directory(state).and_then(|dir| archive_directory(&dir)) else {
        return Cleared {
            skipped_count: eligible.len(),
            ..Default::default()
        };
    };
    let mut result = Cleared::default();
    let directory = archives
        .metadata()
        .ok()
        .map(|m| safe::Stamp::of(&m).identity());
    for archive in eligible {
        let entry = OsStr::new(&archive.name);
        let record = Path::new(&archive.name).with_extension("json");
        let current = identity(&archives, record.as_os_str())
            .and_then(|id| open_archive(&archives, &archive.name, id));
        let Some((file, stamp)) = current.filter(|(_, stamp)| {
            directory == Some(archive.directory) && stamp.matches_deletion(&archive.stamp, false)
        }) else {
            result.skipped_count += 1;
            continue;
        };
        // Check the directory entry again while holding the archive lease.
        let still_current = safe::open(&archives, entry, libc::O_PATH, true)
            .and_then(|entry| entry.metadata())
            .is_ok_and(|meta| safe::Stamp::of(&meta) == stamp);
        if !still_current || safe::unlink_entry(&archives, entry, false).is_err() {
            result.skipped_count += 1;
            continue;
        }
        if let Ok(meta) = file.metadata()
            && meta.nlink() == 0
        {
            result.released_bytes += stamp.bytes;
        }
        result.deleted_count += 1;
        let _ = safe::unlink_entry(&archives, record.as_os_str(), false);
    }
    let _ = archives.sync_all();
    result
}
