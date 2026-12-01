use super::bundle::{Bundle, Skill};
use crate::migration::fs as safe;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    ffi::{CString, OsStr},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        },
    },
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Snapshot {
    pub identity: (u64, u64),
    pub files: BTreeMap<PathBuf, (String, u32)>,
    directories: Vec<PathBuf>,
}

pub(super) fn root(path: &Path, create: bool) -> io::Result<File> {
    if !create {
        return safe::directory(path);
    }
    match safe::directory(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let parent = root(path.parent().ok_or(io::ErrorKind::InvalidInput)?, true)?;
            let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
            match fs::create_dir(safe::fd_path(&parent).join(name)) {
                Ok(()) => parent.sync_all()?,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            safe::open(&parent, name, libc::O_RDONLY | libc::O_DIRECTORY, false)
        }
        result => result,
    }
}

impl Snapshot {
    pub fn read(parent: &File, id: &OsStr) -> io::Result<Self> {
        let entry = safe::open(parent, id, libc::O_RDONLY | libc::O_DIRECTORY, true)?;
        let meta = entry.metadata()?;
        let mut snapshot = Self {
            identity: (meta.dev(), meta.ino()),
            files: BTreeMap::new(),
            directories: vec![],
        };
        let mut budget = 64 * 1024 * 1024;
        snapshot.walk(&entry, Path::new(""), &mut budget)?;
        snapshot.directories.sort_unstable();
        Ok(snapshot)
    }

    fn walk(&mut self, dir: &File, prefix: &Path, budget: &mut u64) -> io::Result<()> {
        for entry in fs::read_dir(safe::fd_path(dir))? {
            let name = entry?.file_name();
            let path = prefix.join(&name);
            if self.files.len() + self.directories.len() >= 2048 || path.components().count() > 32 {
                return Err(io::Error::other(
                    "Skill directory exceeds inspection limits",
                ));
            }
            let node = safe::open(dir, &name, libc::O_RDONLY, true)?;
            let meta = node.metadata()?;
            if meta.is_dir() {
                self.directories.push(path.clone());
                self.walk(&node, &path, budget)?;
            } else if meta.is_file() && meta.nlink() == 1 {
                let contents = read_stable(node, *budget)?;
                *budget -= contents.len() as u64;
                self.files.insert(
                    path,
                    (crate::tasks::digest(&contents), meta.mode() & 0o7777),
                );
            } else {
                return Err(io::Error::other(
                    "Skill directory contains a special or linked file",
                ));
            }
        }
        Ok(())
    }

    pub fn matches_legacy(&self, expected: &BTreeMap<PathBuf, String>) -> bool {
        self.files.len() == expected.len()
            && self
                .directories
                .iter()
                .all(|dir| expected.keys().any(|path| path.starts_with(dir)))
            && self
                .files
                .iter()
                .all(|(path, (hash, mode))| expected.get(path) == Some(hash) && mode & 0o7000 == 0)
    }

    pub fn matches_bundle(&self, skill: &Skill) -> bool {
        self.files.len() == skill.files.len()
            && self.directories.iter().all(|dir| {
                skill
                    .files
                    .keys()
                    .any(|path| Path::new(path).starts_with(dir))
            })
            && self.files.iter().all(|(path, (hash, mode))| {
                path.to_str()
                    .and_then(|p| skill.files.get(p))
                    .is_some_and(|file| file.sha256 == *hash && file.mode == *mode)
            })
    }
}

pub(super) fn read_stable(file: File, cap: u64) -> io::Result<Vec<u8>> {
    let before = file.metadata()?;
    if !before.is_file() || before.nlink() != 1 || before.len() > cap {
        return Err(io::Error::other("Unsafe or oversized skill file"));
    }
    let mut bytes = Vec::new();
    (&file).take(cap + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > cap || safe::Stamp::of(&before) != safe::Stamp::of(&file.metadata()?) {
        return Err(io::Error::other("Skill file changed during inspection"));
    }
    Ok(bytes)
}

pub(super) fn write_skill(target: &Path, id: &str, bundle: &Bundle) -> io::Result<()> {
    for (path, spec) in &bundle.manifest.skills[id].files {
        write_file(
            &target.join(path),
            &bundle.files[&format!("skills/{id}/{path}")],
            spec.mode,
        )?;
    }
    sync_directories(target)
}

pub(super) fn copy_snapshot(
    parent: &File,
    id: &OsStr,
    snapshot: &Snapshot,
    target: &Path,
) -> io::Result<()> {
    let entry = safe::open(parent, id, libc::O_RDONLY | libc::O_DIRECTORY, true)?;
    let metadata = entry.metadata()?;
    if (metadata.dev(), metadata.ino()) != snapshot.identity {
        return Err(io::Error::other("Installed skill was replaced"));
    }
    for (path, (hash, mode)) in &snapshot.files {
        let mut directory = entry.try_clone()?;
        for part in path.parent().unwrap().iter() {
            directory = safe::open(&directory, part, libc::O_RDONLY | libc::O_DIRECTORY, true)?;
        }
        let file = safe::open(&directory, path.file_name().unwrap(), libc::O_RDONLY, true)?;
        if file.metadata()?.mode() & 0o7777 != *mode {
            return Err(io::Error::other("Installed skill permissions changed"));
        }
        let contents = read_stable(file, 64 * 1024 * 1024)?;
        if crate::tasks::digest(&contents) != *hash {
            return Err(io::Error::other("Installed skill contents changed"));
        }
        write_file(&target.join(path), &contents, *mode)?;
    }
    Ok(())
}

fn write_file(target: &Path, contents: &[u8], mode: u32) -> io::Result<()> {
    fs::create_dir_all(target.parent().unwrap())?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(target)?;
    file.write_all(contents)?;
    file.set_permissions(fs::Permissions::from_mode(mode))?;
    file.sync_all()
}

fn sync_directories(dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            sync_directories(&entry.path())?;
        }
    }
    File::open(dir)?.sync_all()
}

pub(super) fn rename(from: &File, source: &OsStr, to: &File, target: &OsStr) -> io::Result<()> {
    let name =
        |value: &OsStr| CString::new(value.as_bytes()).map_err(|_| io::ErrorKind::InvalidInput);
    let source = name(source)?;
    let target = name(target)?;
    let renamed = unsafe {
        libc::renameat2(
            from.as_raw_fd(),
            source.as_ptr(),
            to.as_raw_fd(),
            target.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if renamed != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn quarantine_remove(
    parent: &File,
    id: &OsStr,
    expected: &Snapshot,
    quarantine_name: &str,
) -> io::Result<()> {
    let quarantine = safe::fd_path(parent).join(quarantine_name);
    match fs::DirBuilder::new().mode(0o700).create(&quarantine) {
        Ok(()) => parent.sync_all()?,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let held = safe::open(
        parent,
        quarantine_name.as_ref(),
        libc::O_RDONLY | libc::O_DIRECTORY,
        true,
    )?;
    let meta = held.metadata()?;
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(io::Error::other("Unsafe skill quarantine"));
    }
    let payload = OsStr::new("payload");
    match Snapshot::read(&held, payload) {
        Ok(snapshot) if &snapshot == expected => {}
        Ok(_) => {
            return Err(io::Error::other(
                "A quarantined skill changed and was preserved",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if &Snapshot::read(parent, id)? != expected {
                return Err(io::Error::other("Skill changed before removal"));
            }
            rename(parent, id, &held, payload)?;
            if !Snapshot::read(&held, payload).is_ok_and(|moved| &moved == expected) {
                rename(&held, payload, parent, id).map_err(|_| {
                    io::Error::other("Skill changed and was preserved in quarantine")
                })?;
                return Err(io::Error::other(
                    "Skill changed during removal and was restored",
                ));
            }
        }
        Err(error) => return Err(error),
    }
    held.sync_all()?;
    parent.sync_all()?;
    fs::remove_dir_all(safe::fd_path(&held).join(payload))?;
    safe::unlink(parent, quarantine_name.as_ref(), true)
}
