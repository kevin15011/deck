//! Seatbelt for the packaged CBM clients and their foreground daemon.
use super::*;
use crate::{
    cbm_artifacts::Verified,
    cbm_service::{Snapshot, SupervisorIdentity, macos_runtime_directory},
    managed_tools::Directory,
    platform::{
        child,
        fs::exec_path,
        sandbox::{self, seatbelt::Profile},
    },
};
use std::{
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        process::CommandExt,
    },
    sync::{Arc, Mutex, OnceLock, atomic::AtomicBool},
};

struct Layout {
    source: PathBuf,
    state: PathBuf,
    private: PathBuf,
    home: PathBuf,
    tmp: PathBuf,
    old: Verified,
    new: Option<Verified>,
    daemon: Mutex<Option<(&'static str, Process)>>,
}

static LAYOUT: OnceLock<Layout> = OnceLock::new();

fn layout() -> &'static Layout {
    LAYOUT
        .get()
        .expect("managed supervisor initialized before serving")
}

pub(super) fn state() -> &'static Path {
    &layout().state
}
pub(super) fn source() -> &'static Path {
    &layout().source
}

fn rendezvous_in(private: &Path) -> PathBuf {
    private.join(format!("cbm-daemon-{}", unsafe { libc::geteuid() }))
}

pub(super) fn rendezvous() -> PathBuf {
    rendezvous_in(&layout().private)
}

pub(super) fn verify_source(snapshot: &Snapshot) -> Result<(), String> {
    snapshot.verify_materialized(source())
}

pub fn supervisor(
    root: &Path,
    id: &str,
    verification_pause_after: Option<&str>,
) -> Result<(), String> {
    sandbox::available().map_err(|error| error.to_string())?;
    child::init().map_err(io)?;
    let home = std::env::var_os("HOME").ok_or("Inherited home unavailable")?;
    let home = fs::canonicalize(home).map_err(io)?;
    let uid = unsafe { libc::geteuid() };
    if uid == 0
        || !home.starts_with("/Users")
        || home == Path::new("/Users")
        || fs::metadata(&home).map_err(io)?.uid() != uid
    {
        return Err("Managed Seatbelt requires a non-root home under /Users".into());
    }

    let service = Service::open(root, id)?;
    let _singleton = service.directory.lock("supervisor.lock")?;
    service.record()?;
    let artifacts = Artifacts::open(root)?;
    let old = artifacts.verify(&release("0.12.0")?)?;
    let new = artifacts.verify(&release("0.12.1")?).ok();
    let snapshot = service.snapshot()?;
    let source = service
        .directory
        .existing_dir(&snapshot.digest)?
        .existing_dir("source")?
        .path()?;
    snapshot.verify_materialized(&source)?;
    let private = macos_runtime_directory(&service.directory, true)?.path()?;
    let owned = service.directory.existing_dir("runtime")?;
    let state = service.directory.existing_dir("state")?.path()?;
    let layout = Layout {
        source,
        state,
        private: private.clone(),
        home: owned.directory("home", true)?.path()?,
        tmp: owned.directory("tmp", true)?.path()?,
        old,
        new,
        daemon: Mutex::new(None),
    };
    LAYOUT
        .set(layout)
        .map_err(|_| "Supervisor layout already installed")?;
    let _ = VERIFICATION_PAUSE.set(verification_pause_after.map(str::to_owned));

    let socket = private.join("control.sock");
    match socket.symlink_metadata() {
        Ok(metadata) if metadata.file_type().is_socket() && metadata.uid() == uid => {
            fs::remove_file(&socket).map_err(io)?;
        }
        Ok(_) => return Err("Foreign control endpoint preserved".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(io(error)),
    }
    let listener = UnixListener::bind(&socket).map_err(io)?;
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).map_err(io)?;
    {
        let _gate = service.gate()?;
        let mut record = service.record()?;
        record.supervisor = Some(SupervisorIdentity::current()?);
        service.save(&record)?;
    }
    let mut pins = vec![&self::layout().old];
    pins.extend(self::layout().new.iter());
    let result = serve(listener, &service, &home, &pins);
    let stopped = settled();
    let removed = fs::remove_file(socket).map_err(io);
    result.and(stopped).and(removed)
}

fn worker_profile(executable: &Path, owned: &Layout, daemon: bool) -> std::io::Result<Profile> {
    let mut profile = Profile::new();
    profile.system_runtime()?;
    profile.execute(executable)?;
    profile.read_tree(&owned.source)?;
    // The pinned daemon opens each existing ancestor before checking owner and ACL.
    let parents: std::collections::BTreeSet<_> = [
        &owned.source,
        &owned.state,
        &owned.private,
        &owned.tmp,
        &owned.home,
    ]
    .into_iter()
    .flat_map(|dir| dir.ancestors().skip(1))
    .collect();
    for parent in parents {
        profile.read_directory(parent)?;
    }
    for dir in [&owned.state, &owned.home, &owned.tmp] {
        profile.read_tree(dir)?;
        profile.write_tree(dir)?;
    }
    control_socket_policy(&mut profile, &owned.private)?;
    if daemon {
        profile.allow_fork();
        profile.allow_sandbox_signals();
    }
    Ok(profile)
}

fn control_socket_policy(profile: &mut Profile, private: &Path) -> std::io::Result<()> {
    let socket_dir = rendezvous_in(private);
    profile.read_directory(private)?;
    profile.read_tree(&socket_dir)?;
    profile.write_tree(&socket_dir)?;
    profile.link_tree(&socket_dir)?;
    // Upstream binds an anchor and publishes its stable name in this private directory.
    // The Deck supervisor's own control endpoint lives outside this Native CBM allowance.
    profile.unix_sockets_in(&socket_dir)
}

pub(super) fn command(exe: &str, daemon: bool) -> Result<Command, String> {
    let owned = layout();
    let verified = match exe {
        "/cbm" => &owned.old,
        "/cbm-other" => owned
            .new
            .as_ref()
            .ok_or("Selected CBM artifact unavailable")?,
        _ => return Err("Invalid managed CBM executable".into()),
    };
    verified.check()?;
    let path = crate::platform::fs::real_path(&verified.file).map_err(io)?;
    let executable = exec_path(&verified.file, &path).map_err(io)?;
    let profile = worker_profile(&executable, owned, daemon).map_err(io)?;
    let mut command = sandbox::command(&profile, &executable).map_err(|e| e.to_string())?;
    command
        .current_dir(&owned.source)
        .env_clear()
        .env("HOME", &owned.home)
        .env("PATH", "/nonexistent")
        .env("LANG", "C")
        .env("CBM_ALLOWED_ROOT", &owned.source)
        .env("CBM_RUNTIME_DIR", &owned.private)
        .env("CBM_CACHE_DIR", owned.state.join("cache"))
        .env("XDG_CONFIG_HOME", owned.state.join("config"))
        .env("TMPDIR", &owned.tmp);
    child::own(&mut command, libc::SIGKILL).map_err(io)?;
    unsafe {
        command.pre_exec(|| {
            // Darwin does not enforce RLIMIT_AS. These hard limits are inherited
            // across sandbox-exec and all native worker launches.
            for (resource, maximum) in [
                (libc::RLIMIT_NOFILE, 256),
                (libc::RLIMIT_FSIZE, 256 * 1024 * 1024),
                (libc::RLIMIT_CORE, 0),
            ] {
                let limit = libc::rlimit {
                    rlim_cur: maximum,
                    rlim_max: maximum,
                };
                if libc::setrlimit(resource, &limit) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            libc::umask(0o077);
            Ok(())
        });
    }
    Ok(command)
}

pub(super) fn ensure_daemon(exe: &str) -> Result<(), String> {
    let owned = layout();
    let mut daemon = owned
        .daemon
        .lock()
        .map_err(|_| "CBM daemon ownership unavailable")?;
    if let Some((active, process)) = daemon.as_mut() {
        return if active == &exe && process.try_wait().map_err(io)?.is_none() {
            Ok(())
        } else {
            Err("Previous CBM daemon must settle before launch".into())
        };
    }
    mkdir(&owned.state.join("cache"))?;
    mkdir(&owned.state.join("config"))?;
    Directory::open_root(&rendezvous())?;
    // Start the pinned daemon in the foreground. Its normal automatic bootstrap
    // uses POSIX_SPAWN_SETSID, which would put it outside the client process group.
    let mut command = command(exe, true)?;
    command
        .args(["--cbm-daemon-internal", "--cbm-daemon-permanent"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let spawned = child::spawn(&mut command).map_err(io)?;
    let mut process = Process::new(spawned, true, Arc::new(AtomicBool::new(true)));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if process.try_wait().map_err(io)?.is_some() {
            return Err("Managed CBM foreground daemon exited before readiness".into());
        }
        for entry in fs::read_dir(rendezvous()).map_err(io)? {
            let entry = entry.map_err(io)?;
            if entry.path().extension().is_some_and(|ext| ext == "sock")
                && entry.file_type().map_err(io)?.is_socket()
                && UnixStream::connect(entry.path()).is_ok()
            {
                *daemon = Some((if exe == "/cbm" { "/cbm" } else { "/cbm-other" }, process));
                return Ok(());
            }
        }
        if Instant::now() >= deadline {
            return Err("Managed CBM foreground daemon readiness deadline".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub(super) fn configure(_home: &Path, version: &str) -> Result<(), String> {
    let exe = exe_for(version);
    ensure_daemon(exe)?;
    for key in ["auto_index", "auto_watch"] {
        let mut attempt = command(exe, false)?;
        attempt
            .args(["config", "set", key, "false"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let child = child::spawn(&mut attempt).map_err(io)?;
        let mut process = Process::new(child, true, Arc::new(AtomicBool::new(true)));
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(status) = process.try_wait().map_err(io)? {
                if !status.success() {
                    return Err("Cannot disable owned auto indexing/watch".into());
                }
                break;
            }
            if Instant::now() >= deadline {
                return Err("CBM config deadline".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    Ok(())
}

pub(super) fn settled() -> Result<(), String> {
    let Some(owned) = LAYOUT.get() else {
        return Ok(());
    };
    let mut daemon = owned
        .daemon
        .lock()
        .map_err(|_| "CBM daemon ownership unavailable")?;
    if let Some((_, process)) = daemon.as_mut() {
        if process.try_wait().map_err(io)?.is_none() {
            let pid = process.id() as libc::pid_t;
            if unsafe { libc::kill(pid, libc::SIGTERM) } != 0 {
                return Err(io(std::io::Error::last_os_error()));
            }
            let deadline = Instant::now() + Duration::from_secs(10);
            while process.try_wait().map_err(io)?.is_none() {
                if Instant::now() >= deadline {
                    return Err("Managed CBM daemon settlement unconfirmed".into());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        process.settle()?;
        daemon.take();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn cbm_seatbelt_denies_tcp_and_other_unix_sockets() {
        let dir = tempfile::tempdir_in("/private/tmp").unwrap();
        let rendezvous = rendezvous_in(dir.path());
        fs::create_dir(&rendezvous).unwrap();
        let owned = rendezvous.join("owned.sock");
        let foreign = dir.path().join("foreign.sock");
        let owned_listener = UnixListener::bind(&owned).unwrap();
        let accept_owned = std::thread::spawn(move || {
            let _ = owned_listener.accept();
        });
        let _foreign = UnixListener::bind(&foreign).unwrap();
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = tcp.local_addr().unwrap().port().to_string();
        let nc = Path::new("/usr/bin/nc");
        let mut profile = Profile::new();
        profile.system_runtime().unwrap();
        profile.execute(nc).unwrap();
        profile.read_file(dir.path()).unwrap();
        profile.read_file(&owned).unwrap();
        profile.read_file(&foreign).unwrap();
        control_socket_policy(&mut profile, dir.path()).unwrap();
        let output = |args: &[&str]| {
            sandbox::command(&profile, nc)
                .unwrap()
                .args(args)
                .current_dir(dir.path())
                .env_clear()
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .output()
                .unwrap()
        };
        // Apple's nc returns failure for -z in Unix socket mode and waits for
        // peer EOF after connect; accept once and close so connect returns 0.
        let allowed = output(&["-d", "-w", "1", "-U", owned.to_str().unwrap()]);
        if !allowed.status.success() {
            let _ = std::os::unix::net::UnixStream::connect(&owned);
        }
        let _ = accept_owned.join();
        assert!(
            allowed.status.success(),
            "{}",
            String::from_utf8_lossy(&allowed.stderr)
        );
        assert!(
            !output(&["-d", "-w", "1", "-U", foreign.to_str().unwrap()])
                .status
                .success()
        );
        assert!(
            !output(&["-n", "-z", "-w", "1", "127.0.0.1", &port])
                .status
                .success()
        );
    }
}
