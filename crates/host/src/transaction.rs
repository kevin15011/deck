//! Supervisor writes through Intent. Only the challenged candidate writes Ack.
//! Cold recovery holds transition, host and installation locks, in that order.
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use uuid::Uuid;

const RECORD: &str = "activation.json";
const PENDING: &str = ".deck-activation.json";

// A state-local journal cannot fence a second state using the same executable.
// Writers hold the installation lock until both records are durable.
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Pending {
    id: Uuid,
    state: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    settled: Option<Settlement>,
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Settlement {
    state_identity: (u64, u64),
    transaction: Transaction,
}

fn state_identity(state: &Path) -> io::Result<(u64, u64)> {
    let m = fs::symlink_metadata(state)?;
    if !m.is_dir() {
        return Err(mismatch());
    }
    Ok((m.dev(), m.ino()))
}

fn read_record<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    let m = file.metadata()?;
    if !m.is_file() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o022 != 0 {
        return Err(mismatch());
    }
    Ok(Some(serde_json::from_reader(file)?))
}

fn pending(dir: &Path) -> io::Result<Option<Pending>> {
    read_record(&dir.join(PENDING))
}

fn blocked(owner: &Pending) -> io::Error {
    io::Error::other(format!(
        "Resolve activation {} in {} before using this installation.",
        owner.id,
        owner.state.display()
    ))
}

pub fn require_clear(dir: &Path) -> io::Result<()> {
    if let Some(owner) = pending(dir)? {
        return Err(blocked(&owner));
    }
    Ok(())
}

pub fn publish(path: &Path, data: &impl Serialize) -> io::Result<()> {
    let dir = path.parent().unwrap();
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(&serde_json::to_vec(data)?)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|e| e.error)?;
    File::open(dir)?.sync_all()
}

pub fn installation_lock(directory: &Path) -> io::Result<File> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(directory.join(".deck-update.lock"))?;
    fs2::FileExt::try_lock_exclusive(&lock)?;
    Ok(lock)
}

#[derive(Serialize, Deserialize, PartialEq, Eq, Clone, Copy)]
pub enum Phase {
    Prepared,
    Replaced,
    Ready,
    Intent,
    Ack,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Transaction {
    version: u8,
    pub id: Uuid,
    target: PathBuf,
    previous: (u64, u64),
    candidate: (u64, u64),
    phase: Phase,
}

fn identity(m: Metadata) -> io::Result<(u64, u64)> {
    if !m.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((m.dev(), m.ino()))
}

fn mismatch() -> io::Error {
    io::Error::other("activation identity mismatch")
}

impl Transaction {
    pub fn prepare(state: &Path, target: &Path, previous: &File, next: &File) -> io::Result<Self> {
        let tx = Self::record_prepared(state, target, previous, next)?;
        publish(&target.parent().unwrap().join(PENDING), &tx.owner(state))?;
        let backup = tx.backup();
        fs::hard_link(target, &backup)?;
        File::open(target.parent().unwrap())?.sync_all()?;
        if identity(fs::symlink_metadata(&backup)?)? != tx.previous {
            return Err(mismatch());
        }
        Ok(tx)
    }

    fn record_prepared(
        state: &Path,
        target: &Path,
        previous: &File,
        next: &File,
    ) -> io::Result<Self> {
        let dir = target.parent().unwrap();
        require_clear(dir)?;
        let tx = Self {
            version: 1,
            id: Uuid::new_v4(),
            target: target.to_owned(),
            previous: identity(previous.metadata()?)?,
            candidate: identity(next.metadata()?)?,
            phase: Phase::Prepared,
        };
        if state.join(RECORD).try_exists()? {
            return Err(mismatch());
        }
        // Fence other states before publishing Prepared. Until the owner marker
        // replaces this proof, the original inode is installed and no backup
        // exists, so owner recovery is safe with or without the journal.
        publish(&dir.join(PENDING), &tx.settled_marker(state)?)?;
        publish(&state.join(RECORD), &tx)?;
        Ok(tx)
    }

    fn owner(&self, state: &Path) -> Pending {
        Pending {
            id: self.id,
            state: state.to_owned(),
            settled: None,
        }
    }

    fn validate(&self) -> io::Result<()> {
        if self.version != 1 || self.id.is_nil() || self.previous == self.candidate {
            return Err(mismatch());
        }
        Ok(())
    }

    fn settled_marker(&self, state: &Path) -> io::Result<Pending> {
        self.validate()?;
        let expected = match self.phase {
            Phase::Intent => return Err(io::Error::other("commit outcome unknown")),
            Phase::Ack => self.candidate,
            _ => self.previous,
        };
        if identity(fs::symlink_metadata(&self.target)?)? != expected
            || !matches!(fs::symlink_metadata(self.backup()), Err(e) if e.kind() == io::ErrorKind::NotFound)
        {
            return Err(mismatch());
        }
        Ok(Pending {
            settled: Some(Settlement {
                state_identity: state_identity(state)?,
                transaction: self.clone(),
            }),
            ..self.owner(state)
        })
    }

    // Derive the only permissible backup name from the transaction UUID.
    fn backup(&self) -> PathBuf {
        self.target
            .with_file_name(format!(".deck-previous-{}", self.id))
    }

    pub fn advance(&mut self, state: &Path, phase: Phase) -> io::Result<()> {
        self.phase = phase;
        publish(&state.join(RECORD), self)
    }

    fn load(state: &Path) -> io::Result<Option<Self>> {
        let Some(tx) = read_record::<Self>(&state.join(RECORD))? else {
            return Ok(None);
        };
        tx.validate()?;
        Ok(Some(tx))
    }

    pub fn finish(&self, state: &Path) -> io::Result<()> {
        if self.settle(state)? {
            let dir = self.target.parent().unwrap();
            remove_synced(dir, PENDING)?;
        }
        Ok(())
    }

    fn settle(&self, state: &Path) -> io::Result<bool> {
        let current = identity(fs::symlink_metadata(&self.target)?)?;
        let dir = self.target.parent().unwrap();
        let marker = pending(dir)?;
        if Self::load(state)?.as_ref() != Some(self) {
            return Err(mismatch());
        }
        if marker.as_ref().is_some_and(|m| m.settled.is_some()) {
            // Crash after publishing the settlement but before dropping the journal.
            if marker != Some(self.settled_marker(state)?) {
                return Err(mismatch());
            }
            remove_synced(state, RECORD)?;
            return Ok(true);
        }
        if marker.as_ref() != Some(&self.owner(state))
            && !(marker.is_none() && self.phase == Phase::Prepared && current == self.previous)
        {
            return Err(mismatch());
        }
        let backup = self.backup();
        let saved = match fs::symlink_metadata(&backup) {
            Ok(m) if identity(m.clone())? == self.previous => true,
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            _ => return Err(mismatch()),
        };
        match self.phase {
            Phase::Intent => return Err(io::Error::other("commit outcome unknown")),
            Phase::Ack if current == self.candidate => (),
            Phase::Ack => return Err(mismatch()),
            _ if current == self.candidate && saved => fs::rename(&backup, &self.target)?,
            _ if current == self.previous => (),
            _ => return Err(mismatch()),
        }
        if saved && (current == self.previous || self.phase == Phase::Ack) {
            fs::remove_file(backup)?;
        }
        File::open(dir)?.sync_all()?;
        // Keep the installation fenced until removal of the state journal is
        // durable. The marker must independently prove settlement in that gap.
        if marker.is_some() {
            publish(&dir.join(PENDING), &self.settled_marker(state)?)?;
        }
        remove_synced(state, RECORD)?;
        Ok(marker.is_some())
    }

    pub fn commit_possible(&self) -> bool {
        matches!(self.phase, Phase::Intent | Phase::Ack)
    }

    pub fn confirmed(&mut self, state: &Path) -> io::Result<()> {
        self.phase = Phase::Ack;
        if Self::load(state)?.as_ref() != Some(self) {
            return Err(mismatch());
        }
        Ok(())
    }
}

pub fn acknowledge(state: &Path, challenge: &str, required: bool) -> io::Result<()> {
    // Upgrades initiated by the previous (journal-less) supervisor.
    let Some(mut tx) = Transaction::load(state)? else {
        return if required { Err(mismatch()) } else { Ok(()) };
    };
    if !required
        || tx.id.to_string() != challenge
        || tx.phase != Phase::Intent
        || pending(tx.target.parent().ok_or_else(mismatch)?)? != Some(tx.owner(state))
        || identity(deck2::platform::process::current_exe_metadata()?)? != tx.candidate
        || identity(fs::symlink_metadata(&tx.target)?)? != tx.candidate
        || identity(fs::symlink_metadata(tx.backup())?)? != tx.previous
    {
        return Err(mismatch());
    }
    tx.advance(state, Phase::Ack)
}

fn remove_synced(dir: &Path, name: &str) -> io::Result<()> {
    fs::remove_file(dir.join(name))?;
    File::open(dir)?.sync_all()
}

pub fn reconcile(state: &Path, launcher: &Path) -> io::Result<bool> {
    let target = launcher.canonicalize()?;
    let dir = target.parent().ok_or_else(mismatch)?;
    let journal = Transaction::load(state)?;
    if journal.is_none() && pending(dir)?.is_none() {
        return Ok(false);
    }
    let _lock = installation_lock(dir)?;
    if let Some(tx) = journal {
        if tx.target != target {
            return Err(mismatch());
        }
        tx.finish(state)?;
    } else {
        // Re-read under lock. A bare owner marker cannot authorize cleanup.
        let Some(marker) = pending(dir)? else {
            return Ok(false);
        };
        let Some(settled) = &marker.settled else {
            return Err(blocked(&marker));
        };
        let tx = &settled.transaction;
        if Transaction::load(state)?.is_some()
            || tx.target != target
            || marker != tx.settled_marker(state)?
        {
            return Err(mismatch());
        }
        File::open(state)?.sync_all()?;
        remove_synced(dir, PENDING)?;
    }
    Ok(identity(deck2::platform::process::current_exe_metadata()?)?
        != identity(fs::symlink_metadata(&target)?)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn pin_exe() {
        #[cfg(target_os = "macos")]
        {
            static INIT: std::sync::Once = std::sync::Once::new();
            INIT.call_once(|| deck2::platform::process::pin_startup_exe().unwrap());
        }
    }

    #[test]
    fn crash_boundaries_restore_only_proven_precommit() {
        pin_exe();
        for (phase, swapped) in [
            (Phase::Prepared, false),
            (Phase::Prepared, true),
            (Phase::Replaced, true),
            (Phase::Ready, true),
            (Phase::Intent, true),
            (Phase::Ack, true),
        ] {
            let root = tempfile::tempdir().unwrap();
            let state = root.path().canonicalize().unwrap();
            let path = state.join("deck");
            fs::write(&path, "previous").unwrap();
            let old = File::open(&path).unwrap();
            let next = tempfile::NamedTempFile::new_in(&state).unwrap();
            let mut tx = Transaction::prepare(&state, &path, &old, next.as_file()).unwrap();
            if swapped {
                next.persist(&path).unwrap();
            }
            tx.advance(&state, phase).unwrap();
            assert_eq!(
                fs::metadata(state.join(RECORD))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o077,
                0
            );
            let result = reconcile(&state, &path);
            if phase == Phase::Intent {
                assert!(result.is_err());
                assert!(tx.backup().exists() && state.join(RECORD).exists());
            } else {
                result.unwrap();
                assert!(!tx.backup().exists() && !state.join(RECORD).exists());
                assert!(!reconcile(&state, &path).unwrap());
            }
            let expected = if matches!(phase, Phase::Intent | Phase::Ack) {
                tx.candidate
            } else {
                tx.previous
            };
            assert_eq!(identity(fs::metadata(path).unwrap()).unwrap(), expected);
        }
    }

    fn interrupted_cleanup(phase: Phase) {
        pin_exe();
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().canonicalize().unwrap();
        let state = dir.join("owner");
        let other = dir.join("other");
        fs::create_dir(&state).unwrap();
        fs::create_dir(&other).unwrap();
        let target = dir.join("deck");
        fs::write(&target, "old").unwrap();
        let previous = File::open(&target).unwrap();
        let next = tempfile::NamedTempFile::new_in(&dir).unwrap();
        let expected = if phase == Phase::Ack {
            next.as_file()
        } else {
            &previous
        };
        let expected = identity(expected.metadata().unwrap()).unwrap();
        let mut tx = Transaction::prepare(&state, &target, &previous, next.as_file()).unwrap();
        next.persist(&target).unwrap();
        tx.advance(&state, phase).unwrap();
        assert!(tx.settle(&state).unwrap());
        assert!(!state.join(RECORD).exists() && !tx.backup().exists());
        assert!(require_clear(&dir).is_err());
        let evidence = fs::read(dir.join(PENDING)).unwrap();
        assert!(reconcile(&other, &target).is_err());
        let moved = dir.join("moved");
        fs::rename(&state, &moved).unwrap();
        fs::create_dir(&state).unwrap();
        assert!(reconcile(&state, &target).is_err());
        fs::remove_dir(&state).unwrap();
        fs::rename(&moved, &state).unwrap();
        let saved = dir.join("saved");
        fs::rename(&target, &saved).unwrap();
        fs::write(&target, "foreign").unwrap();
        assert!(reconcile(&state, &target).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"foreign");
        fs::rename(&saved, &target).unwrap();
        assert_eq!(fs::read(dir.join(PENDING)).unwrap(), evidence);
        // Recreate the earlier boundary with both files present. Conflicting
        // evidence must remain untouched, even at the correct state path.
        let mut conflict = tx.clone();
        conflict.id = Uuid::new_v4();
        publish(&state.join(RECORD), &conflict).unwrap();
        assert!(reconcile(&state, &target).is_err());
        assert!(Transaction::load(&state).unwrap() == Some(conflict));
        assert_eq!(fs::read(dir.join(PENDING)).unwrap(), evidence);
        publish(&state.join(RECORD), &tx).unwrap();
        assert!(tx.settle(&state).unwrap());
        assert!(!state.join(RECORD).exists());
        reconcile(&state, &target).unwrap();
        require_clear(&dir).unwrap();
        assert!(!reconcile(&state, &target).unwrap());
        assert_eq!(identity(fs::metadata(&target).unwrap()).unwrap(), expected);
    }

    #[test]
    fn interrupted_rollback_cleanup_is_idempotent() {
        interrupted_cleanup(Phase::Ready);
    }

    #[test]
    fn interrupted_commit_cleanup_is_idempotent() {
        interrupted_cleanup(Phase::Ack);
    }

    #[test]
    fn missing_journal_without_settlement_preserves_the_fence() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().canonicalize().unwrap();
        let target = dir.join("deck");
        fs::write(&target, "old").unwrap();
        let next = tempfile::NamedTempFile::new_in(&dir).unwrap();
        let mut tx =
            Transaction::prepare(&dir, &target, &File::open(&target).unwrap(), next.as_file())
                .unwrap();
        next.persist(&target).unwrap();
        tx.advance(&dir, Phase::Intent).unwrap();
        fs::remove_file(dir.join(RECORD)).unwrap();
        assert!(reconcile(&dir, &target).is_err());
        assert!(tx.backup().exists() && dir.join(PENDING).exists());
    }

    #[test]
    fn prepared_journal_already_fences_foreign_state() {
        pin_exe();
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().canonicalize().unwrap();
        let target = dir.join("deck");
        let other = dir.join("other");
        fs::create_dir(&other).unwrap();
        fs::write(&target, "old").unwrap();
        let old = File::open(&target).unwrap();
        let next = tempfile::NamedTempFile::new_in(&dir).unwrap();
        let tx = Transaction::record_prepared(&dir, &target, &old, next.as_file()).unwrap();
        assert!(reconcile(&other, &target).is_err());
        assert!(Transaction::prepare(&other, &target, &old, next.as_file()).is_err());
        assert!(!other.join(RECORD).exists());
        reconcile(&dir, &target).unwrap();
        assert!(!reconcile(&dir, &target).unwrap());
        assert!(!tx.backup().exists());
        require_clear(&dir).unwrap();

        // Also model interruption between the fence and the journal.
        Transaction::record_prepared(&dir, &target, &old, next.as_file()).unwrap();
        remove_synced(&dir, RECORD).unwrap();
        assert!(reconcile(&other, &target).is_err());
        reconcile(&dir, &target).unwrap();
        require_clear(&dir).unwrap();
    }

    #[test]
    fn another_state_cannot_start_or_replace_a_pending_installation() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().canonicalize().unwrap();
        let target = dir.join("deck");
        let other = dir.join("other");
        fs::create_dir(&other).unwrap();
        fs::write(&target, "old").unwrap();
        let next = tempfile::NamedTempFile::new_in(&dir).unwrap();
        let tx = Transaction::prepare(&dir, &target, &File::open(&target).unwrap(), next.as_file())
            .unwrap();
        next.persist(&target).unwrap();
        assert!(reconcile(&other, &target).is_err());
        let another = tempfile::NamedTempFile::new_in(&dir).unwrap();
        assert!(
            Transaction::prepare(
                &other,
                &target,
                &File::open(&target).unwrap(),
                another.as_file()
            )
            .is_err()
        );
        assert!(tx.backup().exists());
        assert!(!other.join(RECORD).exists());
    }

    #[test]
    fn foreign_backup_blocks_recovery_without_changing_installation() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().canonicalize().unwrap();
        let path = state.join("deck");
        fs::write(&path, "previous").unwrap();
        let old = File::open(&path).unwrap();
        let next = tempfile::NamedTempFile::new_in(&state).unwrap();
        let tx = Transaction::prepare(&state, &path, &old, next.as_file()).unwrap();
        next.persist(&path).unwrap();
        fs::rename(tx.backup(), state.join("saved")).unwrap();
        fs::write(tx.backup(), "foreign").unwrap();
        assert!(reconcile(&state, &path).is_err());
        assert!(state.join(RECORD).exists());
        assert_eq!(identity(fs::metadata(path).unwrap()).unwrap(), tx.candidate);
        assert_eq!(fs::read(tx.backup()).unwrap(), b"foreign");
    }
}
