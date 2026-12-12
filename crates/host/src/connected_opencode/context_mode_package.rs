//! Deck publishes an npm package and selects it through a private pointer. OpenCode
//! loads its native plugin directly from that local package, without npm at launch.
use crate::managed_tools::Directory;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub(crate) const STORE: &str = "deck2-context-mode";
const POINTER: &str = "current.json";
const PACKAGE: &str = "node_modules/context-mode";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Selection {
    pub(crate) id: Uuid,
    digest: String,
}

pub(crate) struct Package {
    pub version: semver::Version,
    pub plugin: PathBuf,
    pub server: PathBuf,
}

pub(crate) fn inspect(path: &Path) -> Result<Package, String> {
    let file = |name| {
        let absolute = path.join(name);
        let absolute = crate::platform::fs::resolve_system_prefix(&absolute);
        if absolute.canonicalize().ok().as_deref() != Some(absolute.as_path()) {
            return Err("Context Mode entry point is missing or linked");
        }
        let meta = absolute
            .metadata()
            .map_err(|_| "Context Mode file unavailable")?;
        if !meta.is_file() || meta.nlink() != 1 || meta.mode() & 0o022 != 0 {
            return Err("Unsafe Context Mode package file");
        }
        Ok(absolute)
    };
    let manifest = file("package.json")?;
    let manifest: Value = serde_json::from_str(&crate::session_roles::read(&manifest, 64 * 1024)?)
        .map_err(|_| "Invalid Context Mode package metadata")?;
    if manifest["name"] != "context-mode" {
        return Err("Unexpected Context Mode package name".into());
    }
    let version = manifest["version"]
        .as_str()
        .and_then(|v| semver::Version::parse(v).ok())
        .ok_or("Missing Context Mode package version")?;
    // These are the published OpenCode 1.x and stdio entry points. Do not
    // execute an arbitrary script declared by an unexpected package layout.
    if manifest["main"] != "./opencode/plugin.js"
        || manifest["exports"]
            .get("./server")
            .is_some_and(|entry| entry != "./opencode/plugin.js")
    {
        return Err("Unsupported Context Mode OpenCode entry point".into());
    }
    Ok(Package {
        version,
        plugin: file("opencode/plugin.js")?,
        server: file("server.mjs")?,
    })
}

fn missing(path: &Path) -> Result<bool, String> {
    match path.symlink_metadata() {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(_) => Err("Cannot inspect Deck's OpenCode package selection".into()),
    }
}

pub(crate) fn current(root: &Path) -> Result<Option<Selection>, String> {
    let store = root.join(STORE);
    if missing(&store)? {
        return Ok(None);
    }
    let dir = Directory::existing_root(&store)?;
    if missing(&store.join(POINTER))? {
        return Ok(None);
    }
    let selection: Selection = serde_json::from_slice(&dir.bytes(POINTER, 4096)?)
        .map_err(|_| "Invalid Deck OpenCode package selection")?;
    if selection.digest.len() != 64 || !selection.digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid Deck OpenCode package seal".into());
    }
    Ok(Some(selection))
}

impl Selection {
    pub(crate) fn path(&self, root: &Path) -> PathBuf {
        root.join(STORE).join(self.id.to_string())
    }

    pub(crate) fn package(&self, root: &Path) -> Result<Package, String> {
        let path = self.path(root);
        Directory::existing_root(&path)?;
        inspect(&path.join(PACKAGE))
    }

    pub(crate) fn pristine(&self, root: &Path) -> Result<(), String> {
        let path = self.path(root);
        Directory::existing_root(&path)?;
        if self.digest != seal(&path, true)? {
            return Err(
                "Deck's OpenCode package files have changed. Preserve the customized installation."
                    .into(),
            );
        }
        Ok(())
    }
}

// Seal the entire private payload before publication and before removal. This
// includes npm-created metadata and detects extra files alongside the package.
fn seal(root: &Path, contents: bool) -> Result<String, String> {
    fn visit(
        root: &Path,
        path: &Path,
        hash: &mut Sha256,
        entries: &mut usize,
        bytes: &mut u64,
        contents: bool,
    ) -> Result<(), String> {
        let meta = fs::symlink_metadata(path).map_err(|_| "OpenCode package file disappeared")?;
        *entries += 1;
        if *entries > 2048 || meta.mode() & 0o022 != 0 || meta.uid() != unsafe { libc::geteuid() } {
            return Err("Unsafe or oversized OpenCode package tree".into());
        }
        let relative = path
            .strip_prefix(root)
            .unwrap()
            .as_os_str()
            .as_encoded_bytes();
        hash.update((relative.len() as u64).to_le_bytes());
        hash.update(relative);
        hash.update(meta.mode().to_le_bytes());
        if !contents {
            for number in [
                meta.dev(),
                meta.ino(),
                meta.len(),
                meta.ctime() as u64,
                meta.ctime_nsec() as u64,
                meta.mtime() as u64,
                meta.mtime_nsec() as u64,
            ] {
                hash.update(number.to_le_bytes());
            }
        }
        if meta.is_dir() {
            let children = fs::read_dir(path)
                .map_err(|_| "Cannot read OpenCode package directory")?
                .take(2049)
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<Result<std::collections::BTreeSet<_>, _>>()
                .map_err(|_| "Cannot read OpenCode package directory")?;
            for child in children {
                visit(root, &child, hash, entries, bytes, contents)?;
            }
        } else if meta.is_file() && meta.nlink() == 1 {
            *bytes = bytes.saturating_add(meta.len());
            if *bytes > 64 * 1024 * 1024 {
                return Err("OpenCode package exceeds its size limit".into());
            }
            if !contents {
                return Ok(());
            }
            use std::os::unix::fs::OpenOptionsExt;
            let file = fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(path)
                .map_err(|_| "Cannot read OpenCode package file")?;
            let opened = file
                .metadata()
                .map_err(|_| "Cannot inspect OpenCode package file")?;
            if (opened.dev(), opened.ino(), opened.len()) != (meta.dev(), meta.ino(), meta.len()) {
                return Err("OpenCode package file changed during inspection".into());
            }
            hash.update(meta.len().to_le_bytes());
            let count = io::copy(&mut io::Read::take(file, meta.len() + 1), hash)
                .map_err(|_| "Cannot fingerprint OpenCode package file")?;
            if count != meta.len() {
                return Err("OpenCode package file changed during inspection".into());
            }
        } else {
            return Err("OpenCode package contains links or special files".into());
        }
        Ok(())
    }

    let mut hash = Sha256::new();
    visit(root, root, &mut hash, &mut 0, &mut 0, contents)?;
    Ok(format!("{:x}", hash.finalize()))
}

pub(crate) fn stage(root: &Path) -> Result<tempfile::TempDir, String> {
    let store = root.join(STORE);
    Directory::open_root(&store)?;
    use std::os::unix::fs::PermissionsExt;
    tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .prefix(".stage-")
        .tempdir_in(store)
        .map_err(|_| "Cannot stage the OpenCode plugin".into())
}

pub(crate) fn staged_package(stage: &tempfile::TempDir) -> Result<Package, String> {
    inspect(&stage.path().join(PACKAGE))
}

#[cfg(test)]
pub(crate) fn publish(
    root: &Path,
    stage: tempfile::TempDir,
    before: Option<&Selection>,
) -> Result<bool, String> {
    publish_generation(root, stage, before, Uuid::new_v4())
}

pub(crate) fn publish_generation(
    root: &Path,
    stage: tempfile::TempDir,
    before: Option<&Selection>,
    id: Uuid,
) -> Result<bool, String> {
    let store = root.join(STORE);
    let dir = Directory::existing_root(&store)?;
    let next = Selection {
        id,
        digest: seal(stage.path(), true)?,
    };
    let mut pointer =
        tempfile::NamedTempFile::new_in(&store).map_err(|_| "Cannot stage OpenCode selection")?;
    serde_json::to_writer(&mut pointer, &next).map_err(|_| "Cannot write OpenCode selection")?;
    pointer
        .flush()
        .and_then(|_| pointer.as_file().sync_all())
        .map_err(|_| "Cannot sync OpenCode selection")?;
    if current(root)?.as_ref() != before {
        return Err("OpenCode package selection changed before publication".into());
    }
    if let Some(before) = before {
        before.pristine(root)?;
        if before.digest == next.digest {
            return Ok(false);
        }
    }
    let destination = next.path(root);
    fs::rename(stage.path(), &destination).map_err(|_| "Cannot publish OpenCode package files")?;
    if pointer.persist(store.join(POINTER)).is_err() {
        if next.pristine(root).is_ok() {
            let _ = fs::remove_dir_all(&destination);
        }
        return Err("Cannot publish the OpenCode package selection".into());
    }
    dir.0
        .sync_all()
        .map_err(|_| "Cannot sync the OpenCode package selection")?;
    if let Some(before) = before {
        if before.pristine(root).is_ok() {
            fs::remove_dir_all(before.path(root))
                .map_err(|_| "OpenCode update selected; old package cleanup failed")?;
        }
    }
    Ok(true)
}

pub(crate) fn unchanged(root: &Path, selection: &Selection) -> Result<(), String> {
    if current(root)?.as_ref() != Some(selection) {
        return Err("OpenCode package selection changed".into());
    }
    selection.pristine(root)
}

pub(crate) fn uninstall(root: &Path, selection: &Selection) -> Result<(), String> {
    let store = root.join(STORE);
    let dir = Directory::existing_root(&store)?;
    unchanged(root, selection)?;
    fs::remove_file(store.join(POINTER)).map_err(|_| "Cannot remove Deck's OpenCode selection")?;
    dir.0
        .sync_all()
        .map_err(|_| "Cannot sync Deck's OpenCode selection")?;
    selection.pristine(root)?;
    fs::remove_dir_all(selection.path(root))
        .map_err(|_| "Cannot remove Deck's OpenCode package files".into())
}

// The coordinator uses these identities to invalidate observations after a
// package replacement or same-version local edit, without reading its bytes.
pub(crate) fn generation(root: &Path) -> String {
    match current(root) {
        Ok(None) => "absent".into(),
        Ok(Some(selection)) => {
            let path = selection.path(root);
            let metadata = Directory::existing_root(&path)
                .and_then(|_| seal(&path, false))
                .unwrap_or_else(|_| "unsafe".into());
            format!("{}:{}:{metadata}", selection.id, selection.digest)
        }
        Err(_) => "unavailable".into(),
    }
}

pub(crate) fn verified(root: &Path, selected: &Selection) -> Result<Package, String> {
    use std::sync::{Mutex, OnceLock};
    static LAST: OnceLock<Mutex<Option<(PathBuf, String, Selection)>>> = OnceLock::new();
    let path = selected.path(root);
    Directory::existing_root(&path)?;
    let identity = seal(&path, false)?;
    let last = LAST.get_or_init(|| Mutex::new(None));
    let cached =
        last.lock()
            .unwrap()
            .as_ref()
            .is_some_and(|(old_path, old_identity, old_selection)| {
                old_path == &path && old_identity == &identity && old_selection == selected
            });
    if !cached {
        selected.pristine(root)?;
        if identity != seal(&path, false)? {
            return Err("OpenCode package changed while being verified".into());
        }
        *last.lock().unwrap() = Some((path, identity, selected.clone()));
    }
    selected.package(root)
}
