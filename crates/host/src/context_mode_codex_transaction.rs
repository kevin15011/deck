//! Recover a local Codex edit using staged siblings and a durable preimage journal.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    ffi::{CStr, CString},
    fs::{File, Metadata},
    io::{ErrorKind, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Component, Path},
};

pub(super) const JOURNAL: &str = ".deck-context-mode-recovery.json";
const RECEIPT: &str = ".deck-context-mode-install.json";
const LIMIT: u64 = 1024 * 1024;
const JOURNAL_LIMIT: u64 = 16 * LIMIT;
const CONFLICT: &str =
    "Codex files changed during Context Mode repair. Review the pending recovery before retrying.";

#[derive(Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
pub(super) enum Target {
    Config,
    Hooks,
}

impl Target {
    fn name(self) -> &'static str {
        match self {
            Self::Config => "config.toml",
            Self::Hooks => "hooks.json",
        }
    }
}

#[derive(Debug, Eq, PartialEq, Serialize, Deserialize)]
struct Identity {
    device: u64,
    inode: u64,
    mode: u32,
    modified: i64,
    modified_ns: i64,
    hash: String,
}

impl Identity {
    fn new(meta: &Metadata, data: &[u8]) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            mode: meta.mode(),
            modified: meta.mtime(),
            modified_ns: meta.mtime_nsec(),
            hash: format!("{:x}", Sha256::digest(data)),
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Snapshot {
    pub(super) body: String,
    identity: Identity,
}

#[derive(Serialize, Deserialize)]
struct Edit {
    target: Target,
    before: Snapshot,
    stage: String,
    after: Identity,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Journal {
    pub(super) bundle: String,
    edits: Vec<Edit>,
    #[serde(default)]
    explicit_repair: bool,
}

impl Journal {
    pub(super) fn permits_refresh(&self, root: &Path) -> bool {
        if self.explicit_repair {
            return true;
        }
        // A prior projection-only edit can recover from its recorded preimage.
        // Older two-file journals could have been started by Refresh.
        let [
            Edit {
                target: Target::Config,
                before,
                ..
            },
        ] = self.edits.as_slice()
        else {
            return false;
        };
        let Ok(config) = toml::from_str::<serde_json::Value>(&before.body) else {
            return false;
        };
        super::incident::projection(root, &before.body, &config["mcp_servers"][super::MARKET])
            .is_some()
    }
}

pub(super) struct Home(File);

fn open_flags() -> i32 {
    libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK
}

fn open_at(parent: &File, name: &CStr, flags: i32) -> std::io::Result<File> {
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | open_flags(),
            0o600,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

impl Home {
    pub(super) fn open(root: &Path) -> Result<Option<Self>, String> {
        if !root.is_absolute() || root.components().any(|part| part == Component::ParentDir) {
            return Err("Invalid Codex home path".into());
        }
        // macOS system paths such as /var are aliases into /private.
        let root = crate::platform::fs::resolve_system_prefix(root);
        let mut dir = File::open("/").map_err(|_| "Cannot open the filesystem root")?;
        for part in root.components().filter_map(|part| match part {
            Component::Normal(name) => Some(name),
            _ => None,
        }) {
            let name = CString::new(part.as_bytes()).map_err(|_| "Invalid Codex home path")?;
            dir = match open_at(&dir, &name, libc::O_RDONLY | libc::O_DIRECTORY) {
                Ok(dir) => dir,
                Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
                Err(_) => {
                    return Err("Cannot open the Codex home without following symlinks".into());
                }
            };
        }
        let meta = dir
            .metadata()
            .map_err(|_| "Cannot inspect the Codex home")?;
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o022 != 0 {
            return Err("The Codex home is not safely owned".into());
        }
        Ok(Some(Self(dir)))
    }

    fn read(&self, name: &str, limit: u64, private: bool) -> Result<Option<Snapshot>, String> {
        let entry = CString::new(name).map_err(|_| CONFLICT)?;
        let file = match open_at(&self.0, &entry, libc::O_RDONLY) {
            Ok(file) => file,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err("Cannot safely open a Codex repair file".into()),
        };
        let meta = file.metadata().map_err(|_| CONFLICT)?;
        if !meta.is_file()
            || meta.len() > limit
            || meta.nlink() != 1
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.mode() & (if private { 0o077 } else { 0o022 }) != 0
        {
            return Err(
                "A Codex repair file has unsafe ownership, type, permissions or size".into(),
            );
        }
        let mut body = String::new();
        file.take(limit + 1)
            .read_to_string(&mut body)
            .map_err(|_| "Cannot read a Codex repair file")?;
        if body.len() as u64 > limit {
            return Err("A Codex repair file exceeds the size limit".into());
        }
        Ok(Some(Snapshot {
            identity: Identity::new(&meta, body.as_bytes()),
            body,
        }))
    }

    pub(super) fn snapshot(&self, target: Target) -> Result<Option<Snapshot>, String> {
        self.read(target.name(), LIMIT, false)
    }

    pub(super) fn pending(&self) -> Result<Option<Journal>, String> {
        self.read(JOURNAL, JOURNAL_LIMIT, true)?
            .map(|file| {
                let journal: Journal = serde_json::from_str(&file.body).map_err(|_| CONFLICT)?;
                if journal.edits.is_empty()
                    || journal.edits.len() > 2
                    || (journal.edits.len() == 2
                        && journal.edits[0].target == journal.edits[1].target)
                    || journal.edits.iter().any(|edit| !valid_stage(&edit.stage))
                {
                    return Err(CONFLICT.into());
                }
                Ok(journal)
            })
            .transpose()
    }

    pub(super) fn receipt(&self) -> Result<Option<String>, String> {
        Ok(self.read(RECEIPT, LIMIT, true)?.map(|file| file.body))
    }

    pub(super) fn save_receipt(&self, evidence: &str) -> Result<(), String> {
        let stage = stage_name();
        self.write_stage(&stage, evidence, 0o600)?;
        self.rename(&stage, RECEIPT)
    }

    pub(super) fn remove_receipt(&self) -> Result<(), String> {
        if self.receipt()?.is_some() {
            self.unlink(RECEIPT)?;
            self.sync()?;
        }
        Ok(())
    }

    fn write_stage(&self, name: &str, body: &str, mode: u32) -> Result<Identity, String> {
        let name = CString::new(name).map_err(|_| CONFLICT)?;
        let mut file = open_at(
            &self.0,
            &name,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
        )
        .map_err(|_| "Cannot stage a Context Mode repair file")?;
        file.write_all(body.as_bytes())
            .map_err(|_| "Cannot stage a Context Mode repair file")?;
        if unsafe { libc::fchmod(file.as_raw_fd(), (mode & 0o777) as libc::mode_t) } != 0 {
            return Err("Cannot preserve Codex file permissions".into());
        }
        file.sync_all()
            .map_err(|_| "Cannot persist a Context Mode repair file")?;
        Ok(Identity::new(
            &file.metadata().map_err(|_| CONFLICT)?,
            body.as_bytes(),
        ))
    }

    fn atomic_rename(&self, source: &str, target: &str, exchange: bool) -> Result<(), String> {
        let source = CString::new(source).map_err(|_| CONFLICT)?;
        let target = CString::new(target).map_err(|_| CONFLICT)?;
        let fd = self.0.as_raw_fd();
        #[cfg(target_os = "linux")]
        let result = unsafe {
            let flags = if exchange {
                libc::RENAME_EXCHANGE
            } else {
                libc::RENAME_NOREPLACE
            };
            libc::renameat2(fd, source.as_ptr(), fd, target.as_ptr(), flags)
        };
        #[cfg(target_os = "macos")]
        let result = unsafe {
            let flags = if exchange {
                libc::RENAME_SWAP
            } else {
                libc::RENAME_EXCL
            };
            libc::renameatx_np(fd, source.as_ptr(), fd, target.as_ptr(), flags)
        };
        if result != 0 {
            return Err(CONFLICT.into());
        }
        self.sync()
    }

    fn unlink(&self, name: &str) -> Result<(), String> {
        let name = CString::new(name).map_err(|_| CONFLICT)?;
        if unsafe { libc::unlinkat(self.0.as_raw_fd(), name.as_ptr(), 0) } != 0 {
            return Err(CONFLICT.into());
        }
        Ok(())
    }

    fn rename(&self, source: &str, target: &str) -> Result<(), String> {
        let source = CString::new(source).map_err(|_| CONFLICT)?;
        let target = CString::new(target).map_err(|_| CONFLICT)?;
        let fd = self.0.as_raw_fd();
        if unsafe { libc::renameat(fd, source.as_ptr(), fd, target.as_ptr()) } != 0 {
            return Err(CONFLICT.into());
        }
        self.sync()
    }

    fn sync(&self) -> Result<(), String> {
        self.0
            .sync_all()
            .map_err(|_| "Cannot persist Codex repair directory".into())
    }

    pub(super) fn prepare(
        &self,
        bundle: String,
        changes: Vec<(Target, Snapshot, String)>,
        explicit_repair: bool,
    ) -> Result<Journal, String> {
        let mut journal = Journal {
            bundle,
            edits: Vec::new(),
            explicit_repair,
        };
        let mut cleanup = Vec::new();
        let result = (|| {
            for (target, before, body) in changes {
                if body.len() as u64 > LIMIT {
                    return Err("A proposed Codex repair exceeds the size limit".into());
                }
                let stage = stage_name();
                cleanup.push(stage.clone());
                let after = self.write_stage(&stage, &body, before.identity.mode)?;
                journal.edits.push(Edit {
                    target,
                    before,
                    stage,
                    after,
                });
            }
            self.check(&journal, false)?;
            let body =
                serde_json::to_string(&journal).map_err(|_| "Cannot encode Codex recovery data")?;
            let pending = stage_name();
            cleanup.push(pending.clone());
            self.write_stage(&pending, &body, 0o600)?;
            // Keep staged files once the journal is published, even if syncing
            // the directory reports a failure.
            let result = self.atomic_rename(&pending, JOURNAL, false);
            if result.is_ok()
                || self.pending()?.is_some_and(|saved| {
                    saved.edits.first().map(|edit| &edit.stage)
                        == journal.edits.first().map(|edit| &edit.stage)
                })
            {
                cleanup.clear();
            }
            result
        })();
        for stage in cleanup {
            let _ = self.unlink(&stage);
        }
        result?;
        Ok(journal)
    }

    fn check(&self, journal: &Journal, published: bool) -> Result<(), String> {
        for edit in &journal.edits {
            let current = self.snapshot(edit.target)?.ok_or(CONFLICT)?;
            let stage = self.read(&edit.stage, LIMIT, false)?.ok_or(CONFLICT)?;
            if (published
                || current.identity != edit.before.identity
                || stage.identity != edit.after)
                && (current.identity != edit.after || stage.identity != edit.before.identity)
            {
                return Err(CONFLICT.into());
            }
        }
        Ok(())
    }

    fn publish(&self, edit: &Edit) -> Result<(), String> {
        let current = self.snapshot(edit.target)?.ok_or(CONFLICT)?;
        let stage = self.read(&edit.stage, LIMIT, false)?.ok_or(CONFLICT)?;
        if current.identity == edit.after && stage.identity == edit.before.identity {
            return Ok(());
        }
        if current.identity != edit.before.identity || stage.identity != edit.after {
            return Err(CONFLICT.into());
        }
        self.atomic_rename(&edit.stage, edit.target.name(), true)?;
        if self
            .read(&edit.stage, LIMIT, false)?
            .is_some_and(|file| file.identity == edit.before.identity)
        {
            return Ok(());
        }
        // The native writer can race the final comparison. Exchange preserves
        // its version as the displaced sibling, so it is never discarded.
        if self
            .snapshot(edit.target)?
            .is_some_and(|file| file.identity == edit.after)
        {
            self.atomic_rename(&edit.stage, edit.target.name(), true)?;
        }
        Err(CONFLICT.into())
    }

    #[cfg(test)]
    pub(super) fn publish_first(&self, journal: &Journal) -> Result<(), String> {
        self.publish(&journal.edits[0])
    }

    // After an exchange the stage holds the original file. Only abandon a
    // transaction if *every* stage still holds its unpublished candidate.
    pub(super) fn discard_unpublished(&self, journal: &Journal) -> Result<bool, String> {
        for edit in &journal.edits {
            if !self
                .read(&edit.stage, LIMIT, false)?
                .is_some_and(|file| file.identity == edit.after)
            {
                return Ok(false);
            }
        }
        let pending = self.pending()?.ok_or(CONFLICT)?;
        if serde_json::to_vec(&pending).map_err(|_| CONFLICT)?
            != serde_json::to_vec(journal).map_err(|_| CONFLICT)?
        {
            return Err(CONFLICT.into());
        }
        self.unlink(JOURNAL)?;
        self.sync()?;
        for edit in &journal.edits {
            if self
                .read(&edit.stage, LIMIT, false)?
                .is_some_and(|file| file.identity == edit.after)
            {
                self.unlink(&edit.stage)?;
            }
        }
        self.sync()?;
        Ok(true)
    }

    pub(super) fn finish(&self, journal: &Journal) -> Result<(), String> {
        self.check(journal, false)?;
        for edit in &journal.edits {
            self.publish(edit)?;
        }
        self.check(journal, true)?;
        self.unlink(JOURNAL)?;
        self.sync()?;
        for edit in &journal.edits {
            if self
                .read(&edit.stage, LIMIT, false)?
                .is_some_and(|file| file.identity == edit.before.identity)
            {
                self.unlink(&edit.stage)?;
            }
        }
        self.sync()
    }
}

fn stage_name() -> String {
    format!(".deck-context-mode-{}", crate::server::secret())
}

fn valid_stage(name: &str) -> bool {
    name.strip_prefix(".deck-context-mode-")
        .is_some_and(|suffix| {
            !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn prepare(root: &Path) -> (Home, Journal) {
        fs::write(root.join("config.toml"), "original config").unwrap();
        fs::write(root.join("hooks.json"), "original hooks").unwrap();
        let home = Home::open(root).unwrap().unwrap();
        let edits = [
            (Target::Config, "repaired config"),
            (Target::Hooks, "repaired hooks"),
        ]
        .into_iter()
        .map(|(target, after)| {
            (
                target,
                home.snapshot(target).unwrap().unwrap(),
                after.to_owned(),
            )
        })
        .collect();
        let journal = home.prepare("replacement".into(), edits, true).unwrap();
        (home, journal)
    }

    #[test]
    fn restart_finishes_only_the_missing_half_of_a_repair() {
        let dir = tempfile::tempdir().unwrap();
        let (home, journal) = prepare(dir.path());
        home.publish(&journal.edits[0]).unwrap();
        drop(home);
        let attempted = Home::open(dir.path()).unwrap().unwrap();
        let pending = attempted.pending().unwrap().unwrap();
        attempted.finish(&pending).unwrap();
        assert!(attempted.pending().unwrap().is_none());
        assert_eq!(
            fs::read_to_string(dir.path().join("config.toml")).unwrap(),
            "repaired config"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("hooks.json")).unwrap(),
            "repaired hooks"
        );
    }

    #[test]
    fn unpublished_repair_can_restart_from_new_user_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let (home, journal) = prepare(dir.path());
        fs::write(dir.path().join("hooks.json"), "user replacement").unwrap();
        assert!(home.discard_unpublished(&journal).unwrap());
        assert!(home.pending().unwrap().is_none());
        assert_eq!(
            fs::read_to_string(dir.path().join("hooks.json")).unwrap(),
            "user replacement"
        );
    }

    #[test]
    fn competing_replacement_retains_user_bytes_and_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let (home, journal) = prepare(dir.path());
        home.publish(&journal.edits[0]).unwrap();
        let replacement = dir.path().join("new-hooks");
        fs::write(&replacement, "user hooks").unwrap();
        fs::rename(replacement, dir.path().join("hooks.json")).unwrap();
        assert!(!home.discard_unpublished(&journal).unwrap());
        assert!(home.finish(&journal).is_err());
        assert!(home.pending().unwrap().is_some());
        assert_eq!(
            fs::read_to_string(dir.path().join("hooks.json")).unwrap(),
            "user hooks"
        );
    }

    #[test]
    fn symlink_target_is_never_read_or_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("personal");
        let config = dir.path().join("config.toml");
        fs::write(&target, "personal config").unwrap();
        std::os::unix::fs::symlink(&target, &config).unwrap();
        let home = Home::open(dir.path()).unwrap().unwrap();
        assert!(home.snapshot(Target::Config).is_err());
        assert_eq!(fs::read_to_string(target).unwrap(), "personal config");
        assert!(config.is_symlink());
    }
}
