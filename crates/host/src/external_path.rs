//! Explicit native targets outside the trusted project. No grant is created.
//! The provider still owns execution and may enforce stricter isolation.
use deck2_shared::ProjectBinding;
use std::{io::ErrorKind, os::unix::fs::MetadataExt, path::Path};

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) struct Target {
    pub path: String,
    access: Access,
    kind: Kind,
    device: u64,
    inode: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) enum Access {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) enum Kind {
    File,
    Directory,
    Create,
}

// The database directory also holds the launcher credentials and private
// runtime files. Compare both directions, including SQLite sidecars and
// directories that would enclose the state tree.
pub(crate) fn state_directory(conn: &rusqlite::Connection) -> Result<Option<std::path::PathBuf>, String> {
    let db = conn.path().ok_or("State location unavailable")?;
    if db.is_empty() {
        return Ok(None); // In-memory store
    }
    let db = Path::new(db).canonicalize().map_err(|_| "Cannot resolve state location")?;
    Ok(Some(db.parent().ok_or("Missing state directory")?.to_owned()))
}

fn outside_state(conn: &rusqlite::Connection, path: &str) -> bool {
    let path = Path::new(path);
    state_directory(conn).is_ok_and(|state| {
        state.is_none_or(|state| !path.starts_with(&state) && !state.starts_with(path))
    })
}

pub(crate) fn writable_member(role: &str) -> bool {
    matches!(role, "architect" | "apply-fast" | "apply-deep")
}

// Resolve only the missing suffix lexically. A dangling link is an
// existing entry whose canonicalization must fail.
pub(crate) fn canonical_with_missing(path: &Path) -> Option<std::path::PathBuf> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return None;
    }
    let path = path.components().collect::<std::path::PathBuf>();
    let mut existing = path.as_path();
    while let Err(e) = existing.symlink_metadata() {
        if e.kind() != ErrorKind::NotFound {
            return None;
        }
        existing = existing.parent()?;
    }
    let resolved = existing.canonicalize().ok()?;
    if existing == path {
        return Some(resolved);
    }
    if !resolved.is_dir() {
        return None;
    }
    Some(resolved.join(path.strip_prefix(existing).ok()?))
}

fn outside_root(target: &Path, root: &Path) -> bool {
    canonical_with_missing(root).is_some_and(|resolved| {
        !target.starts_with(root)
            && !root.starts_with(target)
            && !target.starts_with(&resolved)
            && !resolved.starts_with(target)
    })
}

fn public_location(target: &Path, home: Option<std::ffi::OsString>) -> Option<()> {
    public_location_with_state(target, home, std::env::var_os("XDG_STATE_HOME"))
}

fn public_location_with_state(
    target: &Path,
    home: Option<std::ffi::OsString>,
    state_home: Option<std::ffi::OsString>,
) -> Option<()> {
    let home = home?;
    if !Path::new(&home).is_absolute() {
        return None;
    }
    let home = Path::new(&home).canonicalize().ok()?;
    if !home.is_dir()
        || home.starts_with(target)
        || target.strip_prefix(&home).is_ok_and(|relative| {
            relative.iter().next().is_none_or(|first| {
                let name = first.to_string_lossy();
                name.starts_with('.') || name.eq_ignore_ascii_case("Library")
            })
        })
    {
        return None;
    }
    let temp = std::env::temp_dir().canonicalize().ok()?;
    if temp.starts_with(target)
        || (target.starts_with("/private/var") && !target.starts_with(&temp))
    {
        return None;
    }
    if target.strip_prefix(&temp).is_ok_and(|path| {
        path.iter()
            .next()
            .is_some_and(|part| part.to_string_lossy().starts_with("deck2-"))
    }) {
        return None;
    }
    if let Some(state) = state_home.filter(|s| !s.is_empty()) {
        let state = Path::new(&state).join("deck2");
        if !outside_root(target, &state) {
            return None;
        }
    }
    // Temporary provider profiles, credentials and executable bridges live
    // outside the database directory, sometimes in a platform-specific tmp.
    if target.iter().any(|part| {
        let name = part.to_string_lossy().to_ascii_lowercase();
        name.starts_with(".tmp") && name.ends_with(".mjs")
            || [
                "deck2-agy-",
                "deck2-images-",
                "deck2-opencode-scopes-",
                "deck2-candidate-",
                "deck-claude-tools-",
                "d2agy-",
                "d2tool-",
                "d2oc-",
                "d2c-",
                "d2cb-",
                "d2watch-",
                "d2fresh-",
                "d2-update-",
                "d2limits-",
                "d2install-",
            ]
            .iter()
            .any(|prefix| name.starts_with(prefix))
            || name
                .strip_prefix("deck-")
                .is_some_and(|id| id.parse::<u32>().is_ok())
    }) {
        return None;
    }
    Some(())
}

impl Target {
    pub fn read(project: &ProjectBinding, path: &str) -> Option<Self> {
        Self::resolve(project, path, Access::Read, Kind::File)
            .or_else(|| Self::resolve(project, path, Access::Read, Kind::Directory))
    }

    pub fn matches_metadata(&self, meta: &std::fs::Metadata) -> bool {
        meta.dev() == self.device
            && meta.ino() == self.inode
            && (meta.is_dir() || meta.nlink() == 1)
    }

    pub fn write(project: &ProjectBinding, path: &str, create: bool) -> Option<Self> {
        Self::resolve(project, path, Access::Write, Kind::File).or_else(|| {
            if create {
                Self::resolve(project, path, Access::Write, Kind::Create)
            } else {
                None
            }
        })
    }

    pub fn resolve(
        project: &ProjectBinding,
        path: &str,
        access: Access,
        kind: Kind,
    ) -> Option<Self> {
        let root = Path::new(&project.root);
        let path = if kind == Kind::Directory {
            path.strip_suffix('/').unwrap_or(path)
        } else {
            path
        };
        // Only ascend from the authenticated cwd. Never collapse a parent
        // component after a user-supplied segment (which could be a link).
        let absolute;
        let path = if Path::new(path).is_absolute() {
            path
        } else {
            let current = crate::projects::is_current(project).ok()?;
            if project.identity.is_some() && !current {
                return None;
            }
            let mut base = root;
            let mut rest = path.strip_prefix("./").unwrap_or(path);
            while let Some(tail) = rest.strip_prefix("../") {
                base = base.parent()?;
                rest = tail;
            }
            if base == root || rest.is_empty() || rest.starts_with('/') {
                return None;
            }
            absolute = base.join(rest);
            absolute.to_str()?
        };
        let target = Path::new(path);
        #[cfg(target_os = "linux")]
        {
            if target.starts_with("/proc") {
                return None;
            }
        }
        public_location(target, std::env::var_os("HOME"))?;
        if target.starts_with(root)
            || root.starts_with(target)
            || target.parent()?.parent().is_none()
            || path
                .chars()
                .any(|c| matches!(c,'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{2029}'|'\u{feff}'))
            || path.len() > 1024
            || path.contains(['%', ':', '@', '\\', '?', '#'])
            || path.chars().any(char::is_control)
            || path[1..].split('/').any(|part| {
                part.is_empty()
                    || part.to_ascii_lowercase().starts_with(".env.")
                    || part.trim() != part
                    || part == "."
                    || part == ".."
                    || matches!(
                        part.to_ascii_lowercase().as_str(),
                        ".git"
                            | ".gitconfig"
                            | ".git-credentials"
                            | ".gitmodules"
                            | ".envrc"
                            | ".zshenv"
                            | ".zshrc"
                            | ".zlogin"
                            | ".zprofile"
                            | ".bashrc"
                            | ".bash_profile"
                            | ".bash_login"
                            | ".profile"
                            | ".bash_history"
                            | ".zsh_history"
                            | ".cargo"
                            | ".pypirc"
                            | ".pgpass"
                            | ".my.cnf"
                            | ".deck"
                            | ".atl"
                            | ".tools"
                            | ".claude"
                            | ".gemini"
                            | ".ssh"
                            | ".aws"
                            | ".gnupg"
                            | ".codex"
                            | ".config"
                            | ".deck2"
                            | "deck2-managed-v1"
                            | ".local"
                            | ".kube"
                            | ".netrc"
                            | ".npmrc"
                            | ".docker"
                            | ".env"
                    )
            })
            || [
                "/dev",
                "/sys",
                "/etc",
                "/private/etc",
                "/System",
                "/root",
                "/boot",
                "/run",
                "/private/var/log",
                "/private/var/spool",
                "/private/var/at",
                "/private/var/tmp",
                "/private/var/db",
                "/private/var/root",
                "/private/var/run",
                "/Library",
                "/usr",
                "/var",
            ]
            .iter()
            .any(|p| target.starts_with(p))
            || matches!(target.parent()?.to_str()?, "/Users" | "/home" | "/Volumes")
            || matches!(
                path,
                "/private/tmp" | "/private/var" | "/private/var/folders" | "/Users/Shared"
            )
        {
            return None;
        }
        let (identity, metadata) = match target.symlink_metadata() {
            Ok(m) if kind == Kind::Directory && access == Access::Read && m.is_dir() => (target, m),
            Ok(m) if kind == Kind::File && m.is_file() && m.nlink() == 1 => (target, m),
            Err(e)
                if kind == Kind::Create
                    && access == Access::Write
                    && e.kind() == ErrorKind::NotFound =>
            {
                let parent = target.parent()?;
                let m = parent.symlink_metadata().ok()?;
                if !m.is_dir() {
                    return None;
                }
                (parent, m)
            }
            _ => return None,
        };
        if identity.canonicalize().ok()?.as_os_str() != identity.as_os_str() {
            return None;
        }
        Some(Self {
            path: path.into(),
            access,
            kind,
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }

    pub fn matches_path(&self, project: &ProjectBinding, path: &str) -> bool {
        Self::resolve(project, path, self.access, self.kind).as_ref() == Some(self)
    }

    pub fn current(&self, project: &ProjectBinding) -> bool {
        Self::resolve(project, &self.path, self.access, self.kind).as_ref() == Some(self)
    }

    pub fn allowed(&self, store: &crate::Store, project: &ProjectBinding) -> bool {
        // Share the configured artifact root with the running host. Do
        // not wait on another lock while the caller holds the store lock.
        let Ok(artifacts) = store.artifact_store.try_lock() else {
            return false;
        };
        if let Some(root) = artifacts.as_ref() {
            let path = Path::new(&self.path);
            if !outside_root(path, root) {
                return false;
            }
        }
        drop(artifacts);
        outside_state(&store.conn, &self.path)
            && store.authorized_binding(project).is_ok_and(|current| {
                crate::projects::validate(&current).is_ok() && self.current(&current)
            })
    }
}

#[cfg(test)]
pub(crate) fn external_tempdir() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;

    // Cargo defaults to /dev/shm on Linux, but external targets under /dev are protected.
    #[cfg(target_os = "linux")]
    let parent = Path::new("/tmp");
    #[cfg(not(target_os = "linux"))]
    let parent = std::env::temp_dir();
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn external_path_protects_private_files() {
        let tmp = external_tempdir();
        let base = tmp.path().canonicalize().unwrap();
        let project = ProjectBinding {
            root: base.join("project").to_str().unwrap().into(),
            id: "fixture".into(),
            identity: None,
        };
        fs::create_dir(&project.root).unwrap();
        assert!(public_location(&base.join("normal"), None).is_none());
        assert!(public_location(&base.join(".secret"), Some(base.clone().into())).is_none());
        assert!(public_location(&base.join("worktree"), Some(base.clone().into())).is_some());
        for name in [
            ".gitconfig",
            ".zshenv",
            ".bashrc",
            ".git-credentials",
            ".cargo/config.toml",
            "deck2-agy-root-123456/auth",
            "d2tool-123456/token",
            ".tmpAbcd01.mjs",
        ] {
            let path = base.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            assert!(
                Target::write(&project, path.to_str().unwrap(), true).is_none(),
                "{name}"
            );
            fs::write(&path, "private").unwrap();
            assert!(
                Target::resolve(&project, path.to_str().unwrap(), Access::Read, Kind::File)
                    .is_none(),
                "{name}"
            );
        }
    }

    #[test]
    fn external_path_state_ancestor() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let state = home.join("state");
        fs::create_dir(&state).unwrap();
        let alias = home.join("alias");
        symlink(&state, &alias).unwrap();
        let allowed = |path: &Path, root: &Path| {
            public_location_with_state(path, Some(home.clone().into()), Some(root.into())).is_some()
        };
        assert!(allowed(&home.join("worktree"), &alias));
        assert!(!allowed(&state, &alias.join("missing")));
        fs::create_dir(state.join("deck2")).unwrap();
        assert!(!allowed(&state.join("deck2/token"), &alias));
        assert!(!allowed(&home.join("worktree"), Path::new("relative")));
        symlink(home.join("absent"), home.join("dangling")).unwrap();
        assert!(!allowed(&home.join("worktree"), &home.join("dangling")));
    }

    #[tokio::test]
    async fn external_path_excludes_configured_artifacts() {
        let (_dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let root = external_tempdir();
        let root = root.path().canonicalize().unwrap();
        let artifact = root.join("managed");
        fs::create_dir(&artifact).unwrap();
        let file = artifact.join("token");
        fs::write(&file, "private").unwrap();
        let store = app.store.lock().unwrap();
        let project = store.execution_project("coordination-session").unwrap();
        let target = Target::read(&project, file.to_str().unwrap()).unwrap();
        assert!(target.allowed(&store, &project));
        *app.artifact_store.lock().unwrap() = Some(artifact.clone());
        assert!(!target.allowed(&store, &project));
        symlink(&artifact, root.join("alias")).unwrap();
        *app.artifact_store.lock().unwrap() = Some(root.join("alias/missing/leaf"));
        let parent = Target::resolve(
            &project,
            artifact.to_str().unwrap(),
            Access::Read,
            Kind::Directory,
        )
        .unwrap();
        assert!(target.allowed(&store, &project));
        assert!(!parent.allowed(&store, &project));
    }

    #[test]
    fn external_path_excludes_aliased_state() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let state = base.join("private/state");
        fs::create_dir_all(&state).unwrap();
        symlink(&state, base.join("alias")).unwrap();
        let conn = rusqlite::Connection::open(base.join("alias/state.db")).unwrap();
        conn.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE test(id INTEGER);")
            .unwrap();
        let outside = |p: &Path| outside_state(&conn, p.to_str().unwrap());
        assert!(outside(&base.join("sibling")));
        assert!(!outside(&state));
        assert!(state.join("state.db-wal").exists());
        assert!(state.join("state.db-shm").exists());
        assert_eq!(
            Path::new(conn.path().unwrap()).canonicalize().unwrap(),
            state.join("state.db")
        );
        assert!(!outside(state.parent().unwrap()));
        for name in [
            "state.db",
            "state.db-wal",
            "state.db-shm",
            "state.db-journal",
            "launcher.json",
        ] {
            assert!(!outside(&state.join(name)));
        }
    }

    #[test]
    fn external_path_is_exact_and_rechecks_identity() {
        let tmp = external_tempdir();
        let base = tmp.path().canonicalize().unwrap();
        assert_eq!(base.metadata().unwrap().mode() & 0o077, 0);
        let project = ProjectBinding {
            root: base.join("project").to_str().unwrap().into(),
            id: "fixture".into(),
            identity: None,
        };
        let folder = base.join("folder");
        let similar = base.join("folder-other");
        fs::create_dir(&folder).unwrap();
        fs::create_dir(&similar).unwrap();
        fs::create_dir(&project.root).unwrap();
        let path = folder.join("file");
        let sibling = folder.join("sibling");
        fs::write(&path, "one").unwrap();
        fs::write(&sibling, "two").unwrap();
        let resolve = |path: &Path, access, kind| {
            Target::resolve(&project, path.to_str().unwrap(), access, kind)
        };
        let read = |path: &Path| resolve(path, Access::Read, Kind::File);
        let file = read(&path).unwrap();
        let dir = resolve(&folder, Access::Read, Kind::Directory).unwrap();
        #[cfg(target_os = "linux")]
        {
            // Check a prospective child without creating anything under /dev/shm.
            let protected = Path::new("/dev/shm").join(base.file_name().unwrap());
            assert!(resolve(&protected, Access::Write, Kind::Create).is_none());
        }
        assert_eq!(
            resolve(Path::new("../folder/"), Access::Read, Kind::Directory),
            Some(dir.clone())
        );
        let alias = base.join("alias");
        symlink(&folder, &alias).unwrap();
        let replaced = ProjectBinding {
            root: alias.to_str().unwrap().into(),
            ..project.clone()
        };
        assert!(Target::resolve(&replaced, "../folder/file", Access::Read, Kind::File).is_none());
        assert_eq!(read(Path::new("../folder/file")), Some(file.clone()));
        assert_eq!(read(Path::new("./../folder/file")), Some(file.clone()));
        assert!(read(Path::new("../folder/../folder/file")).is_none());
        assert!(read(Path::new("..//folder/file")).is_none());
        symlink(&similar, folder.join("link")).unwrap();
        fs::write(similar.join("file"), "different").unwrap();
        assert!(read(&folder.join("link/file")).is_none());
        assert!(read(&folder.join("../folder/file")).is_none());
        assert!(read(Path::new("missing")).is_none());
        assert!(resolve(&folder.join("missing/new"), Access::Write, Kind::Create).is_none());
        let create = resolve(&folder.join("new"), Access::Write, Kind::Create).unwrap();
        fs::write(folder.join("new"), "appeared").unwrap();
        assert!(!create.current(&project));
        fs::rename(&path, folder.join("old")).unwrap();
        fs::write(&path, "replacement").unwrap();
        assert!(!file.current(&project));
        assert_ne!(file, read(&path).unwrap());
        fs::hard_link(&path, folder.join("alias")).unwrap();
        assert!(read(&path).is_none());
        fs::rename(&folder, base.join("moved")).unwrap();
        fs::create_dir(&folder).unwrap();
        assert!(!dir.current(&project));
    }

    // Protects sibling worktree and temporary external log access via both
    // absolute and relative paths, while preserving protected-path, link,
    // hardlink, and non-canonical alias rejections.
    #[test]
    fn external_path_sibling_worktree_and_temp_log_matrix() {
        let tmp = external_tempdir();
        let base = tmp.path().canonicalize().unwrap();
        let project = ProjectBinding {
            root: base.join("project").to_str().unwrap().into(),
            id: "fixture".into(),
            identity: None,
        };
        let worktree = base.join("sibling-worktree");
        let logs = base.join("logs");
        fs::create_dir(&project.root).unwrap();
        fs::create_dir(&worktree).unwrap();
        fs::create_dir(&logs).unwrap();
        fs::write(worktree.join(".git"), "gitdir: fixture").unwrap();
        let wt_file = worktree.join("change.rs");
        let wt_new = worktree.join("added.rs");
        let log_file = logs.join("app.log");
        let hardlink = logs.join("app-hardlink.log");
        fs::write(&wt_file, "before").unwrap();
        fs::write(&log_file, "entry").unwrap();
        fs::hard_link(&log_file, &hardlink).unwrap();
        let symlink_log = logs.join("app-link.log");
        symlink(&wt_file, &symlink_log).unwrap();

        // Sibling worktree reads/writes/creates work with absolute and relative paths.
        assert_eq!(
            Target::read(&project, wt_file.to_str().unwrap()).unwrap(),
            Target::read(&project, "../sibling-worktree/change.rs").unwrap()
        );
        assert_eq!(
            Target::resolve(&project, worktree.to_str().unwrap(), Access::Read, Kind::Directory).unwrap(),
            Target::resolve(&project, "../sibling-worktree/", Access::Read, Kind::Directory).unwrap()
        );
        assert_eq!(
            Target::write(&project, wt_file.to_str().unwrap(), false).unwrap(),
            Target::write(&project, "../sibling-worktree/change.rs", false).unwrap()
        );
        assert_eq!(
            Target::write(&project, wt_new.to_str().unwrap(), true).unwrap(),
            Target::write(&project, "../sibling-worktree/added.rs", true).unwrap()
        );
        assert!(Target::write(&project, wt_new.to_str().unwrap(), false).is_none());

        // Temporary external log resolves cleanly, while hardlinks, symlinks,
        // and sibling .git metadata remain blocked.
        let tmp_log = external_tempdir();
        let tmp_log_file = tmp_log.path().canonicalize().unwrap().join("external.log");
        fs::write(&tmp_log_file, "ok").unwrap();
        assert!(Target::read(&project, tmp_log_file.to_str().unwrap()).is_some());
        for denied in [
            worktree.join(".git"),
            hardlink,
            symlink_log,
        ] {
            assert!(Target::read(&project, denied.to_str().unwrap()).is_none(), "{denied:?}");
            assert!(Target::write(&project, denied.to_str().unwrap(), true).is_none(), "{denied:?}");
        }
        assert!(Target::read(&project, "../sibling-worktree/.git").is_none());
        #[cfg(target_os = "macos")]
        {
            // Symlinked /var or /tmp aliases must not bypass canonical path checks.
            let raw_log = tmp_log.path().join("external.log");
            if raw_log != tmp_log_file {
                assert!(Target::read(&project, raw_log.to_str().unwrap()).is_none());
            }
        }
    }

    #[test]
    fn agy_external_path_requires_consistent_evidence() {
        let tmp = external_tempdir();
        let base = tmp.path().canonicalize().unwrap();
        let project = ProjectBinding {
            root: base.join("project").to_str().unwrap().into(),
            id: "fixture".into(),
            identity: None,
        };
        fs::create_dir(&project.root).unwrap();
        let path = base.join("file");
        fs::write(&path, "one").unwrap();
        let valid = json!({"name":"view_file","kind":"read","rawInput":{"Path":path}});
        let classify = |tool: &serde_json::Value| {
            crate::agy_approval::external_target(tool, &project, false, "unused-bearer")
        };
        assert!(classify(&valid).is_some());
        let mut equivalent = valid.clone();
        equivalent["rawInput"]["Path"] = json!("../file");
        equivalent["args"] = json!({"Path":path});
        equivalent["locations"] = json!([{"path":path}]);
        assert_eq!(classify(&equivalent), classify(&valid));
        let search = |path: &Path| json!({"name":"grep_search","kind":"search","rawInput":{"SearchPath":path,"Query":"fixture"}});
        assert!(classify(&search(&base)).is_none());
        let short = base.join("folder");
        fs::create_dir(&short).unwrap();
        assert!(classify(&search(&short)).is_none());
        let tree = base.join("session-external-path-consent-2026");
        fs::create_dir(&tree).unwrap();
        fs::write(tree.join(".env"), "private").unwrap();
        assert!(classify(&search(&tree)).is_none());
        let child = tree.join(uuid::Uuid::new_v4().to_string());
        fs::write(&child, "fixture").unwrap();
        assert!(classify(&search(&child)).is_some());
        assert!(classify(&json!({"name":"view_file","kind":"read","rawInput":{"AbsolutePath":child,"StartLine":1,"EndLine":2}})).is_some());
        assert!(classify(&json!({"name":"grep_search","kind":"search","rawInput":{"SearchPath":child,"Query":"fixture","Includes":[".env"]}})).is_none());
        let offset =
            json!({"name":"read_file","kind":"read","rawInput":{"Path":child,"ByteOffset":128}});
        assert!(classify(&offset).is_some());
        for (name, input) in [
            (
                "write_file",
                json!({"Path":child,"Content":"more","Append":true}),
            ),
            (
                "edit_file",
                json!({"Path":child,"Target":"fixture","Replacement":"new"}),
            ),
            (
                "multi_replace_file_content",
                json!({"TargetFile":child,"ReplacementChunks":[{"TargetContent":"fixture","ReplacementContent":"new"}]}),
            ),
        ] {
            let mut edit = json!({"name":name,"kind":"edit","rawInput":input});
            let write = |tool: &serde_json::Value| {
                crate::agy_approval::external_target(tool, &project, true, "unused-bearer")
            };
            assert!(classify(&edit).is_none());
            assert!(write(&edit).is_some(), "{name}");
            edit["rawInput"]["Unknown"] = json!("other");
            assert!(write(&edit).is_none());
        }
        for (key, value) in [
            ("args", json!({"Path":"other"})),
            ("locations", json!([{"path":"other"}])),
            ("rawInput", json!({"Path":path,"AbsolutePath":"other"})),
            ("content", json!([{"type":"diff","path":"other"}])),
            ("kind", json!("execute")),
            ("name", json!("mcp_view_file")),
        ] {
            let mut invalid = valid.clone();
            invalid[key] = value;
            assert!(classify(&invalid).is_none(), "{key}");
        }
    }
}
