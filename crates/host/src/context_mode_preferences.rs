use super::{Desired, Path, PathBuf, supported};
use crate::managed_tools::{Directory, OwnedLock};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, io::ErrorKind, os::fd::AsRawFd};

const LIMIT: u64 = 16 * 1024;

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Policy {
    #[serde(default)]
    pub(super) desired: Desired,
    #[serde(default)]
    owners: BTreeSet<String>,
    #[serde(default)]
    packages: std::collections::BTreeMap<String, Vec<uuid::Uuid>>,
}

fn scope(root: &Path) -> String {
    let canonical = root.canonicalize().unwrap_or_else(|_| root.into());
    crate::tasks::digest(canonical.as_os_str().as_encoded_bytes())
}

impl Policy {
    pub(super) fn owns(&self, root: &Path) -> bool {
        self.owners.contains(&scope(root))
    }

    pub(super) fn owns_package(&self, root: &Path, id: uuid::Uuid) -> bool {
        self.packages
            .get(&scope(root))
            .is_some_and(|ids| ids.contains(&id))
    }

    // Record both possible selections *before* the adapter commits its pointer.
    // A crash on either side of that rename preserves exactly the applicable ID.
    pub(super) fn reserve_package(
        &mut self,
        root: &Path,
        current: Option<uuid::Uuid>,
    ) -> Result<uuid::Uuid, String> {
        if current.is_some_and(|id| !self.owns_package(root, id)) {
            return Err("The selected Context Mode package is not owned by Deck.".into());
        }
        let candidate = uuid::Uuid::new_v4();
        self.packages.insert(
            scope(root),
            current.into_iter().chain([candidate]).collect(),
        );
        Ok(candidate)
    }

    pub(super) fn record_install(&mut self, root: &Path) {
        self.owners.insert(scope(root));
    }

    pub(super) fn remove_install(&mut self, root: &Path) {
        self.owners.remove(&scope(root));
        self.packages.remove(&scope(root));
    }
}

pub(super) fn root(home: &Path) -> PathBuf {
    home.join(".local/share/deck2-context-mode-v1")
}

pub(super) fn lock(root: &Path) -> Result<(Directory, OwnedLock), String> {
    let directory = Directory::open_root(root)?;
    let lock = OwnedLock(directory.lock("lifecycle.lock")?);
    Ok((directory, lock))
}

fn file_name(runner: &str) -> Result<String, String> {
    if !supported(runner) {
        return Err("Unsupported Context Mode runner".into());
    }
    Ok(format!("{runner}.json"))
}

pub(super) fn read(root: &Path, runner: &str) -> Result<Policy, String> {
    let name = file_name(runner)?;
    match std::fs::symlink_metadata(root) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Policy::default()),
        Err(_) => return Err("Cannot inspect Context Mode preferences".into()),
        Ok(_) => {}
    }

    let parent = Directory::existing_root(root)?;
    let c_name = std::ffi::CString::new(name.as_str()).unwrap();
    let mut info = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            parent.0.as_raw_fd(),
            c_name.as_ptr(),
            info.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        if std::io::Error::last_os_error().kind() == ErrorKind::NotFound {
            return Ok(Policy::default());
        }
        return Err("Cannot inspect Context Mode preferences".into());
    }
    serde_json::from_slice(&parent.bytes(&name, LIMIT)?)
        .map_err(|_| "Cannot read Context Mode preferences".into())
}

pub(super) fn write(parent: &Directory, runner: &str, policy: &Policy) -> Result<(), String> {
    let name = std::ffi::CString::new(file_name(runner)?).unwrap();
    let bytes = serde_json::to_vec(policy).map_err(|_| "Cannot encode Context Mode preferences")?;
    if bytes.len() as u64 > LIMIT {
        return Err("Context Mode preferences exceed their size limit".into());
    }
    let staged_name = format!(".stage-{}", crate::server::secret());
    let staged = std::ffi::CString::new(staged_name.as_str()).unwrap();
    let fd = parent.0.as_raw_fd();
    parent.write(&staged_name, &bytes)?;
    // Both names are relative to the checked private directory descriptor.
    if unsafe { libc::renameat(fd, staged.as_ptr(), fd, name.as_ptr()) } != 0 {
        unsafe { libc::unlinkat(fd, staged.as_ptr(), 0) };
        return Err("Cannot publish Context Mode preferences".into());
    }
    parent
        .0
        .sync_all()
        .map_err(|_| "Cannot persist Context Mode preferences".into())
}
