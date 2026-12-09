//! The old host supervises the candidate after releasing its listener and state lock.
use deck2::updater::{ReleaseManifest, UpdatePlan};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::{
        fd::OwnedFd,
        unix::{
            fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
            net::UnixStream,
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use tokio::io::{AsyncWriteExt, BufReader};
use uuid::Uuid;

const STARTUP_TIMEOUT: Duration = Duration::from_secs(25);

#[derive(Deserialize, Serialize)]
struct Commit {
    challenge: String,
    build_id: String,
    boot_id: String,
    state_dir: PathBuf,
}

#[derive(Deserialize)]
struct Readiness {
    #[serde(flatten)]
    commit: Commit,
    version: String,
    target: String,
    schema: u32,
    schema_revision: u32,
    queue_ready: bool,
    embedded_ui: bool,
    embedded_bridge: bool,
}

struct Expected<'a> {
    release: &'a ReleaseManifest,
    state: &'a Path,
    previous_boot: Uuid,
    schema_revision: u32,
}

impl Expected<'_> {
    fn validate(&self, bytes: &[u8], challenge: Uuid) -> Result<Commit, String> {
        let ready: Readiness =
            serde_json::from_slice(bytes).map_err(|_| "Candidate returned malformed readiness.")?;
        let proof = ready.commit;
        let boot = Uuid::parse_str(&proof.boot_id)
            .map_err(|_| "Candidate returned an invalid boot ID.")?;
        if proof.challenge != challenge.to_string()
            || proof.build_id != self.release.build_id
            || boot.is_nil()
            || boot == self.previous_boot
            || proof.state_dir != self.state
            || ready.version != self.release.version
            || ready.target != self.release.target
            || ready.schema != deck2::STATE_SCHEMA
            || ready.schema_revision < self.schema_revision
            || !ready.queue_ready
            || !ready.embedded_ui
            || !ready.embedded_bridge
        {
            return Err(
                "Candidate readiness did not match the signed release or the current Deck state."
                    .into(),
            );
        }
        Ok(proof)
    }
}

pub fn transition_lock(state: &Path) -> Result<File, String> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(state.join("update-transition.lock"))
        .map_err(io_error)?;
    FileExt::try_lock_exclusive(&lock)
        .map_err(|_| "Deck is activating an update for this state directory.")?;
    Ok(lock)
}

pub fn restart(
    launcher: &Path,
    binary: &File,
    args: &[OsString],
    cookie: &[u8],
) -> Result<(), String> {
    let (reader, mut writer) = UnixStream::pair().map_err(io_error)?;
    writer.write_all(cookie).map_err(io_error)?;
    drop(writer);
    let error = Command::new(deck2::platform::fs::exec_path(binary, launcher).map_err(io_error)?)
        .arg0(launcher)
        .args(args)
        .arg("--restart-child")
        .stdin(Stdio::from(OwnedFd::from(reader)))
        .exec();
    Err(format!("Cannot restart Deck: {error}"))
}

pub async fn activate(
    mut plan: UpdatePlan,
    launcher: &Path,
    args: &[OsString],
    cookie: &[u8],
    state: &Path,
    previous_boot: Uuid,
    schema_revision: u32,
    transition: Result<File, String>,
) -> Result<(), String> {
    let previous = deck2::platform::process::current_exe_pinned().map_err(io_error)?;
    let result = match transition {
        Ok(_transition) => {
            install_and_start(
                &mut plan,
                launcher,
                &previous,
                args,
                cookie,
                state,
                previous_boot,
                schema_revision,
            )
            .await
        }
        Err(error) => Err((error, None)),
    };
    match result {
        Ok(()) => {
            plan.clean_up();
            Ok(())
        }
        Err((error, backup)) => {
            let recovery = match &backup {
                Some(path) => format!("Deck is restarting the previous build. Restore the installed binary from {} before the next ordinary restart.", path.display()),
                None => "Deck restored the previous build. Check the release or retry when you are ready.".into(),
            };
            if let Err(error) = plan.failed(error.clone(), recovery) {
                eprintln!("deck: {error}");
            }
            eprintln!("deck update: {error}");
            restart(backup.as_deref().unwrap_or(launcher), &previous, args, cookie)
        }
    }
}

type InstallFailure = (String, Option<PathBuf>);

async fn install_and_start(
    plan: &mut UpdatePlan,
    launcher: &Path,
    previous: &File,
    args: &[OsString],
    cookie: &[u8],
    state: &Path,
    previous_boot: Uuid,
    schema_revision: u32,
) -> Result<(), InstallFailure> {
    let before_swap = |error| (error, None);
    let target = launcher
        .canonicalize()
        .map_err(io_error)
        .map_err(before_swap)?;
    let directory = target.parent().expect("canonical executable parent");
    let install_lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(directory.join(".deck-update.lock"))
        .map_err(io_error)
        .map_err(before_swap)?;
    FileExt::try_lock_exclusive(&install_lock)
        .map_err(|_| before_swap("Another Deck host is updating this installation.".into()))?;
    let installed = fs::metadata(&target)
        .map_err(io_error)
        .map_err(before_swap)?;
    let running = previous.metadata().map_err(io_error).map_err(before_swap)?;
    if installed.ino() != running.ino() || installed.dev() != running.dev() {
        return Err(before_swap(
            "The installed binary changed while this host was running.".into(),
        ));
    }
    // Persist renames a fresh inode on the same filesystem. Writing over the
    // running inode can invalidate its cached code signature on macOS.
    let mut next = tempfile::NamedTempFile::new_in(directory)
        .map_err(io_error)
        .map_err(before_swap)?;
    io::copy(&mut plan.candidate, &mut next)
        .map_err(io_error)
        .map_err(before_swap)?;
    plan.release
        .verify_binary(next.as_file_mut())
        .map_err(before_swap)?;
    next.as_file()
        .set_permissions(fs::Permissions::from_mode(installed.mode() & 0o777))
        .and_then(|()| next.as_file().sync_all())
        .map_err(io_error)
        .map_err(before_swap)?;
    let parent = File::open(directory)
        .map_err(io_error)
        .map_err(before_swap)?;
    let backup = directory.join(format!(".deck-previous-{}", Uuid::new_v4()));
    fs::hard_link(&target, &backup)
        .map_err(io_error)
        .map_err(before_swap)?;
    let verify_backup = || -> io::Result<()> {
        let backup_identity = fs::symlink_metadata(&backup)?;
        if !backup_identity.is_file()
            || (backup_identity.dev(), backup_identity.ino()) != (running.dev(), running.ino())
        {
            return Err(io::Error::from_raw_os_error(libc::ESTALE));
        }
        Ok(())
    };
    if let Err(error) = parent
        .sync_all()
        .and_then(|()| verify_backup())
        .and_then(|()| next.persist(&target).map(|_| ()).map_err(|e| e.error))
    {
        let _ = fs::remove_file(&backup);
        return Err(before_swap(io_error(error)));
    }
    let result = match parent.sync_all() {
        Ok(()) => {
            try_candidate(
                plan,
                launcher,
                args,
                cookie,
                Expected {
                    release: plan.release.manifest(),
                    state,
                    previous_boot,
                    schema_revision,
                },
            )
            .await
        }
        Err(error) => Err(io_error(error)),
    };
    if let Err(error) = result {
        if let Err(restore) = verify_backup().and_then(|()| fs::rename(&backup, &target)) {
            return Err((
                format!("{error} Automatic binary restore failed: {restore}."),
                Some(backup),
            ));
        }
        if let Err(sync) = parent.sync_all() {
            return Err((
                format!("{error} Could not sync the restored installation: {sync}."),
                None,
            ));
        }
        return Err((error, None));
    }
    if let Err(error) = fs::remove_file(backup).and_then(|()| parent.sync_all()) {
        eprintln!("deck update: Could not remove previous binary backup: {error}");
    }
    Ok(())
}

async fn try_candidate(
    plan: &UpdatePlan,
    launcher: &Path,
    args: &[OsString],
    cookie: &[u8],
    expected: Expected<'_>,
) -> Result<(), String> {
    let (parent, child) = UnixStream::pair().map_err(io_error)?;
    parent.set_nonblocking(true).map_err(io_error)?;
    let mut channel = BufReader::new(tokio::net::UnixStream::from_std(parent).map_err(io_error)?);
    let mut command = tokio::process::Command::new(launcher);
    command
        .args(args)
        .args(["--activation-stdio", "--update-activation"]);
    for flag in ["--foreground", "--no-open"] {
        if !args.iter().any(|arg| arg == flag) {
            command.arg(flag);
        }
    }
    command.stdin(Stdio::from(OwnedFd::from(child)));
    let mut candidate = command.spawn().map_err(io_error)?;
    drop(command);
    let result = tokio::time::timeout(STARTUP_TIMEOUT, async {
        let challenge = Uuid::new_v4();
        channel
            .write_all(format!("{challenge}\n").as_bytes())
            .await
            .map_err(io_error)?;
        channel.write_all(cookie).await.map_err(io_error)?;
        channel.write_all(b"\n").await.map_err(io_error)?;
        let readiness = super::activation::frame(&mut channel, 32 * 1024).await?;
        let commit = expected.validate(&readiness, challenge)?;
        let mut message =
            serde_json::to_vec(&commit).map_err(|_| "Cannot encode activation commit.")?;
        message.push(b'\n');
        channel.write_all(&message).await.map_err(io_error)?;
        if super::activation::frame(&mut channel, 6).await? != b"ready" {
            return Err("Candidate did not acknowledge startup.".into());
        }
        if candidate.try_wait().map_err(io_error)?.is_some() {
            return Err("Candidate exited during startup.".into());
        }
        plan.committed()?;
        channel.write_all(b"go\n").await.map_err(io_error)
    })
    .await
    .unwrap_or_else(|_| Err("Candidate startup timed out.".into()));
    if result.is_err() {
        let _ = candidate.start_kill();
        candidate.wait().await.map_err(io_error)?;
    }
    result
}

fn io_error(error: io::Error) -> String {
    format!("Update activation I/O failed: {error}")
}
