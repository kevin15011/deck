//! The member runs in its own Seatbelt policy and retains only task-owned state.
use crate::{
    managed_tools::Directory,
    platform::sandbox::{self, seatbelt::Profile},
    server::App,
};
use serde_json::Value;
use std::{
    fs::{self, OpenOptions},
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::process::Command;

const AUTH_FILE: &str = "antigravity-oauth-token";

pub(super) fn parse_identity(text: Option<&str>) -> Result<(u64, u64), String> {
    text.and_then(|text| text.split_once(':'))
        .and_then(|(device, inode)| Some((device.parse().ok()?, inode.parse().ok()?)))
        .ok_or_else(|| "Project identity unavailable".into())
}

pub(super) struct Sandbox {
    _lock: std::fs::File,
    home: tempfile::TempDir,
    scratch: tempfile::TempDir,
    _skills: tempfile::TempDir,
    binary: PathBuf,
    cwd: PathBuf,
    node_path: Option<PathBuf>,
    profile: Profile,
}

fn io(error: io::Error) -> String {
    format!("Cannot prepare Antigravity member Seatbelt: {error}")
}

fn private_link(target: &Path, destination: &Path) -> Result<(), String> {
    match fs::read_link(destination) {
        Ok(existing) if existing == target => Ok(()),
        Ok(_) => Err("Antigravity member profile link changed".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            symlink(target, destination).map_err(io)
        }
        Err(error) => Err(io(error)),
    }
}

impl Sandbox {
    pub(super) fn state_root(app: &App) -> Result<Directory, String> {
        Directory::open_root(&app.artifact_root()?)?.directory("agy-members", true)
    }

    pub(super) fn prepare(
        owners: &Directory,
        owner: &str,
        shared_profile: &Path,
        binary: &Path,
        cwd: &Path,
        project: Option<(&Path, (u64, u64), bool)>,
        external: &Value,
        bridge_port: u16,
    ) -> Result<Self, String> {
        sandbox::available().map_err(|e| e.to_string())?;
        let root = owners.path()?;
        let owner = owners.directory(owner, true)?;
        let lock = owner.lock("execution.lock")?;
        let state = owner.directory("profile", true)?.path()?;
        let home = tempfile::Builder::new()
            .prefix("home-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(owner.path()?)
            .map_err(io)?;
        // Use a short private path for MCP applications that create Unix sockets.
        let scratch = tempfile::Builder::new()
            .prefix("d2agy-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in("/private/tmp")
            .map_err(io)?;
        let skills = tempfile::Builder::new()
            .prefix("skills-")
            .tempdir_in(owner.path()?)
            .map_err(io)?;
        let binary = binary.canonicalize().map_err(io)?;
        let mut profile = Profile::new();
        profile.system_runtime().map_err(io)?;
        profile.allow_fork();
        profile.loopback_connect(bridge_port);
        profile.provider_egress().map_err(io)?;
        profile.execute(&binary).map_err(io)?;
        // The macOS test runner launches a Python script in place of the native binary.
        #[cfg(test)]
        if std::env::var_os("DECK2_AGY_FIXTURE")
            .is_some_and(|root| binary.parent() == Some(Path::new(&root)))
        {
            let python = std::env::var_os("DECK2_AGY_FIXTURE_PYTHON")
                .ok_or("Antigravity fixture interpreter unavailable")?;
            let prefix = std::env::var_os("DECK2_AGY_FIXTURE_PYTHON_PREFIX")
                .ok_or("Antigravity fixture interpreter libraries unavailable")?;
            profile.execute(Path::new(&python)).map_err(io)?;
            let canonical_python = Path::new(&python).canonicalize().map_err(io)?;
            profile.execute(&canonical_python).map_err(io)?;
            profile.read_test_runtime(Path::new(&prefix)).map_err(io)?;
            for extra in [
                Path::new(&python).parent().and_then(Path::parent),
                canonical_python.parent().and_then(Path::parent),
                Some(Path::new("/Library/Frameworks/Python.framework")),
                Some(Path::new("/opt/homebrew")),
                Some(Path::new("/usr/local")),
            ]
            .into_iter()
            .flatten()
            {
                if extra.is_dir() {
                    profile.read_test_runtime(extra).map_err(io)?;
                    profile
                        .read_test_runtime(&extra.canonicalize().map_err(io)?)
                        .map_err(io)?;
                }
            }
            profile.execute(Path::new("/bin/sleep")).map_err(io)?;
        }
        for tool in [
            "/bin/sh",
            "/bin/bash",
            "/bin/cat",
            "/bin/ls",
            "/bin/mkdir",
            "/bin/mv",
            "/bin/rm",
            "/usr/bin/env",
            "/usr/bin/find",
            "/usr/bin/grep",
            "/usr/bin/sed",
            "/usr/bin/sort",
            "/usr/bin/head",
            "/usr/bin/wc",
            "/usr/bin/diff",
        ] {
            profile
                .execute(&Path::new(tool).canonicalize().map_err(io)?)
                .map_err(io)?;
        }
        profile.read_file(Path::new("/dev/random")).map_err(io)?;
        for dir in [home.path(), scratch.path(), &state] {
            profile.read_tree(dir).map_err(io)?;
            profile.write_tree(dir).map_err(io)?;
        }
        let mut node_path = None;
        for (label, spec) in external.as_object().into_iter().flatten() {
            if spec["enabled"] != true {
                continue;
            }
            let executable = Path::new(spec["command"].as_str().ok_or("Missing MCP executable")?)
                .canonicalize()
                .map_err(io)?;
            profile.execute(&executable).map_err(io)?;
            if label == "deck-context7"
                && let Some(package) = executable.parent().and_then(Path::parent)
                && package
                    .file_name()
                    .is_some_and(|name| name == "context7-mcp")
            {
                profile.read_tree(package).map_err(io)?;
                let node = crate::runner_management::path_tool("node")?
                    .canonicalize()
                    .map_err(io)?;
                profile.execute(&node).map_err(io)?;
                node_path = node.parent().map(Path::to_owned);
            }
            if label == "deck-codebase-memory" {
                profile.unix_sockets_in(scratch.path()).map_err(io)?;
            }
        }
        let cwd = if let Some((project, identity, readonly)) = project {
            let canonical = project.canonicalize().map_err(io)?;
            let meta = fs::symlink_metadata(project).map_err(io)?;
            if !meta.is_dir() || (meta.dev(), meta.ino()) != identity || cwd != project {
                return Err("Recorded project root changed before Seatbelt launch".into());
            }
            let overlaps =
                |left: &Path, right: &Path| left.starts_with(right) || right.starts_with(left);
            if [
                &root,
                scratch.path(),
                shared_profile,
                &binary,
                Path::new("/System"),
                Path::new("/usr"),
                Path::new("/bin"),
                Path::new("/dev"),
            ]
            .into_iter()
            .any(|path| overlaps(&canonical, path))
            {
                return Err("Antigravity member scope overlaps private or system state".into());
            }
            profile.read_tree(&canonical).map_err(io)?;
            if !readonly {
                profile.write_tree(&canonical).map_err(io)?;
            }
            canonical
        } else {
            scratch.path().to_owned()
        };

        Directory::existing_root(home.path())?.directory("runtime", true)?;
        let gemini = home.path().join(".gemini");
        fs::create_dir(&gemini).map_err(io)?;
        private_link(&state, &gemini.join("antigravity-cli"))?;
        let auth_path = shared_profile.join(AUTH_FILE);
        match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&auth_path)
        {
            Ok(auth) => {
                let metadata = auth.metadata().map_err(io)?;
                if !metadata.is_file()
                    || metadata.uid() != unsafe { libc::geteuid() }
                    || metadata.mode() & 0o077 != 0
                    || metadata.nlink() != 1
                {
                    return Err("Unsafe Antigravity account file".into());
                }
                profile.read_file(&auth_path).map_err(io)?;
                private_link(&auth_path, &state.join(AUTH_FILE))?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(io(error)),
        }
        if crate::standalone_skills::snapshot_for_agy(shared_profile, skills.path())? {
            // The target is outside the writable profile and survives through process settlement.
            profile.read_tree(skills.path()).map_err(io)?;
            let link = state.join("skills");
            if fs::symlink_metadata(&link).is_ok_and(|m| m.is_symlink()) {
                fs::remove_file(&link).map_err(io)?;
            }
            private_link(skills.path(), &link)?;
        }
        Ok(Self {
            _lock: lock,
            home,
            scratch,
            _skills: skills,
            binary,
            cwd,
            node_path,
            profile,
        })
    }

    pub(super) fn cwd(&self) -> &Path {
        &self.cwd
    }
    pub(super) fn scratch(&self) -> &Path {
        self.scratch.path()
    }

    pub(super) fn command(&self) -> Result<Command, String> {
        let mut command =
            sandbox::command(&self.profile, &self.binary).map_err(|e| e.to_string())?;
        command
            .args(["acp", "--stdio", "--disable-telemetry", "--sandbox"])
            .current_dir(&self.cwd)
            .env_clear()
            .env("HOME", self.home.path())
            .env(
                "PATH",
                std::env::join_paths(
                    self.node_path
                        .iter()
                        .map(PathBuf::as_path)
                        .chain([Path::new("/usr/bin"), Path::new("/bin")]),
                )
                .map_err(|_| "Invalid member PATH")?,
            )
            .env("TMPDIR", self.scratch.path())
            .env("XDG_RUNTIME_DIR", self.home.path().join("runtime"))
            .env("XDG_CACHE_HOME", self.home.path().join("cache"))
            .env("XDG_CONFIG_HOME", self.home.path().join("config"))
            .env("XDG_DATA_HOME", self.home.path().join("data"))
            .env("XDG_STATE_HOME", self.home.path().join("state"))
            .env("LANG", "C.UTF-8")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr({
                #[cfg(test)]
                {
                    if std::env::var_os("DECK2_AGY_FIXTURE").is_some() {
                        Stdio::inherit()
                    } else {
                        Stdio::null()
                    }
                }
                #[cfg(not(test))]
                {
                    Stdio::null()
                }
            });
        for name in ["GEMINI_API_KEY", "GOOGLE_API_KEY"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        crate::platform::child::own(&mut command, libc::SIGKILL).map_err(io)?;
        let mut command = Command::from(command);
        command.kill_on_drop(true);
        Ok(command)
    }
}
