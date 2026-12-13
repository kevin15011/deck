use super::*;
use crate::{platform::fs, web_identity};
use serde::Deserialize;
use serde_json::json;
use std::{
    ffi::{CString, OsStr},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::PermissionsExt,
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
    "Only existing regular working-tree files can be edited",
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
    replace(&root, edit, |temp, name| {
        let store = app.store.lock().unwrap();
        if store.execution_project(session).map_err(|_| PROJECT)? != project {
            return Err(PROJECT);
        }
        trusted(&store, &project)?;
        web_identity::admit().map_err(|_| DEVICE)?;
        temp.publish(name)?;
        runtime.invalidate(&project);
        Ok(())
    })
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
        dir = fs::open_beneath(
            &dir,
            part.as_os_str(),
            libc::O_RDONLY | libc::O_DIRECTORY,
            true,
        )
        .map_err(|_| TARGET)?;
        if !git_review::is_missing(&dir, FsPath::new(".git")) {
            return Err(TARGET);
        }
    }
    Ok(dir)
}

fn read(dir: &File, name: &OsStr) -> Result<(String, fs::EntryMetadata)> {
    let name = fs::name(name).map_err(|_| PATH)?;
    let pinned = fs::pin_entry(dir, &name).map_err(|_| TARGET)?;
    let meta = fs::EntryMetadata::from(&pinned.metadata().map_err(|_| TARGET)?);
    if !meta.is_file() || meta.dev != dir.metadata().map_err(|_| TARGET)?.dev() {
        return Err(TARGET);
    }
    if meta.len > document::DISPLAY as u64 {
        return Err(SIZE);
    }
    let mut file = fs::read_pinned(&pinned).map_err(|_| TARGET)?;
    let opened = fs::EntryMetadata::from(&file.metadata().map_err(|_| TARGET)?);
    if !same_revision(meta, opened) {
        return Err(STALE);
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(document::DISPLAY as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| TARGET)?;
    if bytes.len() > document::DISPLAY {
        return Err(SIZE);
    }
    let after = fs::EntryMetadata::from(&file.metadata().map_err(|_| TARGET)?);
    if !same_revision(opened, after) || after.len != bytes.len() as u64 {
        return Err(STALE);
    }
    let text = String::from_utf8(bytes).map_err(|_| TEXT)?;
    validate_text(&text)?;
    Ok((text, meta))
}

fn same_inode(a: fs::EntryMetadata, b: fs::EntryMetadata) -> bool {
    (a.dev, a.ino) == (b.dev, b.ino)
}

fn same_revision(a: fs::EntryMetadata, b: fs::EntryMetadata) -> bool {
    same_inode(a, b)
        && (a.mode, a.len, a.modified, a.changed) == (b.mode, b.len, b.modified, b.changed)
}

fn replace(
    root: &File,
    edit: Edit,
    publish: impl FnOnce(&Temp<'_>, &CString) -> Result<()>,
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
    let parent_path = path.parent().ok_or(PATH)?;
    let dir = parent(root, parent_path)?;
    let (current, meta) = read(&dir, name)?;
    let current = document::digest(&current);
    if current != edit.base_digest {
        return Ok(Saved::Conflict(current));
    }

    let (temp, mut file) = Temp::create(&dir)?;
    file.write_all(edit.content.as_bytes()).map_err(|_| WRITE)?;
    file.set_permissions(std::fs::Permissions::from_mode(meta.mode & 0o7777))
        .map_err(|_| WRITE)?;
    file.sync_all().map_err(|_| WRITE)?;

    // Rewalk the parent and re-read the target after staging the new bytes.
    let checked_dir = parent(root, parent_path)?;
    let dir_metadata = |dir: &File| {
        dir.metadata()
            .map(|m| fs::EntryMetadata::from(&m))
            .map_err(|_| TARGET)
    };
    if !same_inode(dir_metadata(&dir)?, dir_metadata(&checked_dir)?) {
        return Err(STALE);
    }
    let (current, checked) = read(&checked_dir, name)?;
    let current = document::digest(&current);
    if current != edit.base_digest {
        return Ok(Saved::Conflict(current));
    }
    if !same_revision(meta, checked) {
        return Err(STALE);
    }
    let name = fs::name(name).map_err(|_| PATH)?;
    publish(&temp, &name)?;
    Ok(Saved::Written(document::digest(&edit.content)))
}

struct Temp<'a> {
    dir: &'a File,
    name: CString,
    published: std::cell::Cell<bool>,
}

impl<'a> Temp<'a> {
    fn create(dir: &'a File) -> Result<(Self, File)> {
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
        Ok((
            Self {
                dir,
                name,
                published: false.into(),
            },
            unsafe { File::from_raw_fd(fd) },
        ))
    }

    fn publish(&self, name: &CString) -> Result<()> {
        let fd = self.dir.as_raw_fd();
        if unsafe { libc::renameat(fd, self.name.as_ptr(), fd, name.as_ptr()) } != 0 {
            return Err(WRITE);
        }
        self.published.set(true);
        Ok(())
    }
}

impl Drop for Temp<'_> {
    fn drop(&mut self) {
        if !self.published.get() {
            unsafe { libc::unlinkat(self.dir.as_raw_fd(), self.name.as_ptr(), 0) };
        }
    }
}
