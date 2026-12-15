use super::*;
use crate::{platform::fs, web_identity};
use serde::Deserialize;
use serde_json::json;
use std::{
    ffi::{CStr, CString, OsStr},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::PermissionsExt},
    },
};

pub(crate) const BODY_LIMIT: usize = document::DISPLAY * 6 + 32 * 1024;
const PATH: Error = Error::new(
    StatusCode::BAD_REQUEST,
    "review_path",
    "Invalid Review edit path",
);
const TARGET: Error = Error::unavailable(
    "review_target",
    "Only writable regular files owned by the Deck user without protected metadata can be edited",
);
const SIZE: Error = Error::new(
    StatusCode::PAYLOAD_TOO_LARGE,
    "review_size",
    "The file exceeds the Review display limit",
);
const TEXT: Error = Error::unavailable(
    "review_text",
    "Only UTF-8 text files without NUL bytes can be edited",
);
const TRUST: Error = Error::new(
    StatusCode::FORBIDDEN,
    "review_untrusted",
    "Trust the project before editing files",
);
const DEVICE: Error = Error::new(
    StatusCode::FORBIDDEN,
    "device-required",
    "Device access ended",
);
const WRITE: Error = Error::new(
    StatusCode::INTERNAL_SERVER_ERROR,
    "review_write",
    "The file could not be saved",
);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Edit {
    path: String,
    content: String,
    base_digest: String,
}

enum Saved {
    Written(String),
    Conflict(String),
    Recovery {
        message: String,
        digest: Option<String>,
    },
}

pub(crate) async fn save(
    State(app): State<App>,
    Path(session): Path<String>,
    Json(edit): Json<Edit>,
) -> Response {
    let mut response =
        match tokio::task::spawn_blocking(web_identity::inherit_blocking(move || {
            save_request(&app, &session, edit)
        }))
        .await
        .unwrap_or(Err(WRITE))
        {
            Ok(Saved::Written(digest)) => Json(json!({"digest":digest})).into_response(),
            Ok(Saved::Conflict(digest)) => (
                StatusCode::CONFLICT,
                Json(json!({
                    "code":"review_conflict",
                    "message":"The file changed on disk",
                    "currentDigest":digest,
                })),
            )
                .into_response(),
            // Ordinary conflicts open the digest-based conflict dialog. Recovery
            // needs the editor's error alert so the retained path stays visible.
            Ok(Saved::Recovery { message, digest }) => (
                StatusCode::CONFLICT,
                Json(json!({"code":"review_recovery", "message":message, "currentDigest":digest})),
            )
                .into_response(),
            Err(error) => error.into_response(),
        };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    response
}

fn trusted(store: &crate::Store, project: &ProjectBinding) -> Result<()> {
    if store.trusted_project(&project.root).unwrap_or(false) {
        Ok(())
    } else {
        Err(TRUST)
    }
}

pub(super) fn valid_path(path: &str) -> bool {
    path.len() <= 4096
        && !path.contains('\0')
        && path
            .split('/')
            .all(|part| !matches!(part, "" | "." | "..") && !part.eq_ignore_ascii_case(".git"))
}

fn save_request(app: &App, session: &str, edit: Edit) -> Result<Saved> {
    let runtime = &app.review_panel;
    let _permit = runtime.gate.clone().try_acquire_owned().map_err(|_| BUSY)?;
    let _save = runtime.saves.lock().unwrap();
    let project = bound_project(app, session)?;
    trusted(&app.store.lock().unwrap(), &project)?;
    let root = bound_root(&project)?;

    web_identity::authorize().map_err(|_| DEVICE)?;
    replace(app, session, &project, &root, edit)
}

fn validate_text(text: &str) -> Result<()> {
    if text.as_bytes().contains(&0) {
        return Err(TEXT);
    }
    if document::exceeds_display(text) {
        return Err(SIZE);
    }
    Ok(())
}

fn parent(root: &File, path: &FsPath) -> Result<File> {
    let mut dir = root.try_clone().map_err(|_| TARGET)?;
    for part in path.components() {
        let child = fs::open_beneath(
            &dir,
            part.as_os_str(),
            libc::O_RDONLY | libc::O_DIRECTORY,
            true,
        )
        .map_err(|_| TARGET)?;
        let entry = fs::EntryMetadata::from(&child.metadata().map_err(|_| TARGET)?);
        reject_git_entry(&dir, entry)?;
        dir = child;
        if !git_review::is_missing(&dir, FsPath::new(".git")) {
            return Err(TARGET);
        }
    }
    Ok(dir)
}

// The filesystem can resolve spellings of .git that ASCII case folding misses.
fn reject_git_entry(dir: &File, entry: fs::EntryMetadata) -> Result<()> {
    match fs::probe_entry(dir, OsStr::new(".git"), false) {
        Ok(git) if !same_inode(git, entry) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        _ => Err(TARGET),
    }
}

fn eligible(dir: &File, name: &CStr) -> Result<(File, fs::EntryMetadata)> {
    let pinned = fs::pin_entry(dir, name).map_err(|_| TARGET)?;
    let meta = fs::EntryMetadata::from(&pinned.metadata().map_err(|_| TARGET)?);
    reject_git_entry(dir, meta)?;
    if !meta.is_file()
        || meta.dev != dir.metadata().map_err(|_| TARGET)?.dev()
        || meta.uid != unsafe { libc::geteuid() }
        || meta.mode & 0o222 == 0
        || meta.mode & 0o7000 != 0
        || meta.links != 1
        || !can_write(dir, name, libc::W_OK)
        || !can_write(dir, c".", libc::W_OK | libc::X_OK)
    {
        return Err(TARGET);
    }
    if meta.len > document::DISPLAY as u64 {
        return Err(SIZE);
    }
    let file = fs::read_pinned(&pinned).map_err(|_| TARGET)?;
    if !plain_metadata(&file)? {
        return Err(TARGET);
    }
    let opened = fs::EntryMetadata::from(&file.metadata().map_err(|_| TARGET)?);
    if !same_revision(meta, opened) {
        return Err(STALE);
    }
    Ok((file, meta))
}

fn can_write(dir: &File, name: &CStr, mode: libc::c_int) -> bool {
    (unsafe {
        libc::faccessat(
            dir.as_raw_fd(),
            name.as_ptr(),
            mode,
            libc::AT_EACCESS | libc::AT_SYMLINK_NOFOLLOW,
        )
    }) == 0
}

fn plain_metadata(file: &File) -> Result<bool> {
    let fd = file.as_raw_fd();
    // Replacing the inode would otherwise drop attributes such as ACLs, file
    // capabilities, quarantine, and resource forks.
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt as _;
        let mut names = [0u8; b"com.apple.provenance\0".len()];
        let size = unsafe { libc::flistxattr(fd, names.as_mut_ptr().cast(), names.len(), 0) };
        Ok(
            (size == 0 || (size as usize == names.len() && names == *b"com.apple.provenance\0"))
                && file.metadata().map_err(|_| TARGET)?.st_flags() == 0
                && fs::has_empty_acl(file).map_err(|_| TARGET)?,
        )
    }
    #[cfg(target_os = "linux")]
    {
        Ok(unsafe { libc::flistxattr(fd, std::ptr::null_mut(), 0) } == 0)
    }
}

#[cfg(target_os = "macos")]
fn provenance(file: &File) -> Result<Option<Vec<u8>>> {
    // macOS may stamp both files automatically. Never replace an existing
    // provenance attribute with a missing or different stamp.
    let mut value = [0u8; 64];
    let length = unsafe {
        libc::fgetxattr(
            file.as_raw_fd(),
            c"com.apple.provenance".as_ptr(),
            value.as_mut_ptr().cast(),
            value.len(),
            0,
            0,
        )
    };
    if length >= 0 {
        Ok(Some(value[..length as usize].to_vec()))
    } else if std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOATTR) {
        Ok(None)
    } else {
        Err(TARGET)
    }
}

pub(super) fn editable(root: &File, path: &str) -> bool {
    let path = FsPath::new(path);
    let Some((relative, name)) = path.parent().zip(path.file_name()) else {
        return false;
    };
    let (Ok(dir), Ok(name)) = (parent(root, relative), fs::name(name)) else {
        return false;
    };
    eligible(&dir, &name).is_ok()
}

fn read(dir: &File, name: &CStr) -> Result<(String, fs::EntryMetadata, File)> {
    let (mut file, meta) = eligible(dir, name)?;
    let mut bytes = Vec::new();
    (&mut file)
        .take(document::DISPLAY as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| TARGET)?;
    if bytes.len() > document::DISPLAY {
        return Err(SIZE);
    }
    let after_metadata = file.metadata().map_err(|_| TARGET)?;
    let after = fs::EntryMetadata::from(&after_metadata);
    if !same_revision(meta, after) || after.len != bytes.len() as u64 {
        return Err(STALE);
    }
    let text = String::from_utf8(bytes).map_err(|_| TEXT)?;
    validate_text(&text)?;
    Ok((text, meta, file))
}

fn same_inode(a: fs::EntryMetadata, b: fs::EntryMetadata) -> bool {
    (a.dev, a.ino) == (b.dev, b.ino)
}

fn same_revision(a: fs::EntryMetadata, b: fs::EntryMetadata) -> bool {
    a.changed == b.changed && same_after_rename(a, b)
}

fn same_after_rename(a: fs::EntryMetadata, b: fs::EntryMetadata) -> bool {
    same_inode(a, b)
        && (a.mode, a.uid, a.links, a.len, a.modified)
            == (b.mode, b.uid, b.links, b.len, b.modified)
}

fn replace(
    app: &App,
    session: &str,
    project: &ProjectBinding,
    root: &File,
    edit: Edit,
) -> Result<Saved> {
    if !valid_path(&edit.path)
        || edit.base_digest.len() != 64
        || !edit
            .base_digest
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(PATH);
    }
    validate_text(&edit.content)?;
    let path = FsPath::new(&edit.path);
    let name = path.file_name().ok_or(PATH)?;
    let filename = fs::name(name).map_err(|_| PATH)?;
    let parent_path = path.parent().ok_or(PATH)?;
    let dir = parent(root, parent_path)?;
    let (current, meta, original) = read(&dir, &filename)?;
    let group = original.metadata().map_err(|_| TARGET)?.gid();
    let current = document::digest(&current);
    if current != edit.base_digest {
        return Ok(Saved::Conflict(current));
    }

    let mut temp = Temp::create(&dir)?;
    let file = &mut temp.file;
    file.write_all(edit.content.as_bytes()).map_err(|_| WRITE)?;
    if file.metadata().map_err(|_| WRITE)?.gid() != group
        && unsafe { libc::fchown(file.as_raw_fd(), !0, group) } != 0
    {
        return Err(TARGET);
    }
    file.set_permissions(std::fs::Permissions::from_mode(meta.mode & 0o7777))
        .map_err(|_| WRITE)?;
    file.sync_all().map_err(|_| WRITE)?;

    if !plain_metadata(file)? {
        return Err(TARGET);
    }
    #[cfg(target_os = "macos")]
    let original_stamp = provenance(&original)?;
    #[cfg(target_os = "macos")]
    if original_stamp.is_some() && provenance(file)? != original_stamp {
        return Err(TARGET);
    }
    let staged = fs::EntryMetadata::from(&file.metadata().map_err(|_| WRITE)?);
    let store = app.store.lock().unwrap();
    if &store.execution_project(session).map_err(|_| PROJECT)? != project {
        return Err(PROJECT);
    }
    trusted(&store, project)?;
    web_identity::admit().map_err(|_| DEVICE)?;

    // Check the current path and target after checking authority.
    let checked_dir = parent(root, parent_path)?;
    let dir_metadata = |dir: &File| {
        dir.metadata()
            .map(|m| fs::EntryMetadata::from(&m))
            .map_err(|_| TARGET)
    };
    if !same_inode(dir_metadata(&dir)?, dir_metadata(&checked_dir)?) {
        return Err(STALE);
    }
    let (base, checked, _) = read(&checked_dir, &filename)?;
    let current = document::digest(&base);
    if current != edit.base_digest {
        return Ok(Saved::Conflict(current));
    }
    let named_temp = fs::probe_entry(&dir, OsStr::from_bytes(temp.name.as_bytes()), true);
    let named_target = fs::probe_entry(&dir, name, true);
    if !same_revision(meta, checked)
        || !named_temp.is_ok_and(|entry| same_revision(staged, entry))
        || !named_target.is_ok_and(|entry| same_revision(checked, entry))
    {
        return Err(STALE);
    }
    let exchange = || {
        #[cfg(test)]
        Runtime::review_fault(&dir, "exchange", &temp.name)?;
        fs::exchange(&dir, &temp.name, &filename)
    };
    exchange().map_err(|_| WRITE)?;
    // The temporary name now belongs to the displaced entry. In particular,
    // no error or early return may let Drop unlink it.
    temp.unpublished = false;
    let matches = |name: &CStr, expected: fs::EntryMetadata, text: &str| {
        // Exchange can change ctime. Both original and staged inodes remain
        // pinned, and read checks a stable revision and protected metadata.
        let (actual, entry, file) = read(&dir, name).ok()?;
        if !same_after_rename(expected, entry)
            || file.metadata().ok()?.gid() != group
            || actual != text
        {
            return None;
        }
        #[cfg(target_os = "macos")]
        if same_inode(expected, checked) && provenance(&file).ok()? != original_stamp {
            return None;
        }
        Some(entry)
    };
    let displaced = matches(&temp.name, checked, &base);
    #[cfg(test)]
    Runtime::review_fault(&dir, "published", &temp.name).unwrap();
    let published = matches(&filename, staged, &edit.content);
    #[cfg(test)]
    Runtime::review_fault(&dir, "verified", &temp.name).unwrap();
    // Only a verified base is obsolete, even when another writer has
    // already replaced the draft. Otherwise attempt at most one rollback.
    let obsolete = if let Some(old) = displaced {
        Some(old)
    } else if let Some(draft) = published
        && fs::probe_entry(&dir, name, true).is_ok_and(|entry| same_revision(draft, entry))
        && exchange().is_ok()
    {
        // A writer can win between the probe and exchange. Never unlink
        // the result of rollback unless it really was our draft.
        matches(&temp.name, staged, &edit.content)
    } else {
        None
    };
    let retained = !obsolete.is_some_and(|entry| temp.cleanup_verified(entry));
    drop(store);
    // A failed post-rename sync cannot undo the write. Report it in the host
    // log while returning the actual publication result to the editor.
    if let Err(error) = dir.sync_all() {
        eprintln!("Review save could not sync the containing directory: {error}");
    }
    app.review_panel.invalidate(project);
    if retained {
        let sibling = parent_path.join(OsStr::from_bytes(temp.name.as_bytes()));
        let current = read(&dir, &filename).ok().map(|(text, _, _)| text);
        let state = match current.as_deref() {
            Some(text) if text == edit.content => "The target matched your draft.",
            Some(_) => "The target differed from your draft.",
            None => "Deck could not verify the target.",
        };
        return Ok(Saved::Recovery {
            message: format!(
                "Deck could not confirm a clean save. {state} Check the recovery file at {} before saving again.",
                sibling.display()
            ),
            digest: current.as_deref().map(document::digest),
        });
    }
    if displaced.is_some() && published.is_some() {
        Ok(Saved::Written(document::digest(&edit.content)))
    } else {
        let (current, _, _) = read(&dir, &filename)?;
        Ok(Saved::Conflict(document::digest(&current)))
    }
}

struct Temp<'a> {
    dir: &'a File,
    name: CString,
    file: File,
    unpublished: bool,
}

impl<'a> Temp<'a> {
    fn create(dir: &'a File) -> Result<Self> {
        let name = CString::new(format!(".deck-review-{}", uuid::Uuid::new_v4())).unwrap();
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                name.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            return Err(WRITE);
        }
        Ok(Self {
            dir,
            name,
            file: unsafe { File::from_raw_fd(fd) },
            unpublished: true,
        })
    }

    // Return whether the entry was verified obsolete. An unlink error
    // alone cannot change the outcome of a completed publication.
    fn cleanup_verified(&self, expected: fs::EntryMetadata) -> bool {
        let name = OsStr::from_bytes(self.name.as_bytes());
        if !fs::probe_entry(self.dir, name, true).is_ok_and(|entry| same_revision(expected, entry))
        {
            return false;
        }
        if let Err(error) = self.unlink() {
            eprintln!("Review save could not remove {:?}: {error}", self.name);
        }
        true
    }

    fn unlink(&self) -> std::io::Result<()> {
        #[cfg(test)]
        Runtime::review_fault(self.dir, "cleanup", &self.name)?;
        if unsafe { libc::unlinkat(self.dir.as_raw_fd(), self.name.as_ptr(), 0) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for Temp<'_> {
    fn drop(&mut self) {
        if self.unpublished
            && let Ok(meta) = self.file.metadata()
        {
            self.cleanup_verified(fs::EntryMetadata::from(&meta));
        }
    }
}
