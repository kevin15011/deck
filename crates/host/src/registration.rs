//! Reconcile files for the next login. Never load, unload, start or stop a job.
use crate::transaction;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Write},
    os::unix::fs::{MetadataExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Clone, Copy, clap::ValueEnum, PartialEq)]
pub enum Action {
    Status,
    Enable,
    Disable,
    Repair,
}

#[derive(Clone, Copy)]
enum Manager {
    Launchd,
    Systemd,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    id: uuid::Uuid,
    executable: PathBuf,
    state: PathBuf,
    entry: PathBuf,
    enabled: bool,
    #[serde(default)]
    link_identity: Option<(u64, u64, i64, i64)>,
}

fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Ok(m) if m.is_file() && m.uid() == unsafe { libc::geteuid() } => fs::read(path).map(Some),
        Ok(_) => Err(io::Error::other(format!(
            "Foreign file at {}",
            path.display()
        ))),
        Err(e) => Err(e),
    }
}

fn path_text(path: &Path) -> io::Result<&str> {
    path.to_str()
        .filter(|s| path.is_absolute() && !s.chars().any(char::is_control))
        .ok_or_else(|| {
            io::Error::other("Login requires absolute UTF-8 paths without control characters")
        })
}

impl Manager {
    fn entry(self, home: &Path, config: &Path) -> PathBuf {
        match self {
            Self::Launchd => home.join("Library/LaunchAgents/com.kevin15011.deck.plist"),
            Self::Systemd => config.join("systemd/user/deck.service"),
        }
    }

    fn probe(self) -> Command {
        match self {
            Self::Launchd => {
                let mut cmd = Command::new("/bin/launchctl");
                cmd.arg("print")
                    .arg(format!("gui/{}", unsafe { libc::geteuid() }));
                cmd
            }
            Self::Systemd => {
                let mut cmd = Command::new("/usr/bin/systemctl");
                cmd.args(["--user", "show", "--property=Version"]);
                cmd
            }
        }
    }

    async fn available(self) -> bool {
        let mut command = tokio::process::Command::from(self.probe());
        let probe = command
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        tokio::time::timeout(std::time::Duration::from_secs(3), probe)
            .await
            .is_ok_and(|result| result.is_ok_and(|status| status.success()))
    }

    fn render(self, r: &Registration) -> io::Result<String> {
        let exe = path_text(&r.executable)?;
        let state = path_text(&r.state)?;
        Ok(match self {
            Self::Launchd => {
                let xml = |s: &str| {
                    s.replace('&', "&amp;")
                        .replace('<', "&lt;")
                        .replace('>', "&gt;")
                };
                format!(
                    r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- Deck {} -->
<plist version="1.0"><dict>
<key>Label</key><string>com.kevin15011.deck</string>
<key>ProgramArguments</key><array>
<string>{}</string><string>managed-host</string>
<string>--state-dir</string><string>{}</string>
</array>
<key>RunAtLoad</key><true/>
<key>KeepAlive</key><false/>
<key>ExitTimeOut</key><integer>90</integer>
</dict></plist>
"#,
                    r.id,
                    xml(exe),
                    xml(state)
                )
            }
            Self::Systemd => {
                // ':' disables environment expansion. Percent specifiers are separate.
                let escape = |s: &str| {
                    s.replace('\\', "\\\\")
                        .replace('"', "\\\"")
                        .replace('%', "%%")
                };
                format!(
                    r#"# Deck {}
[Unit]
Description=Deck host

[Service]
Type=simple
ExecStart=:"{}" managed-host --state-dir "{}"
Restart=no
KillMode=mixed
TimeoutStopSec=90

[Install]
WantedBy=default.target
"#,
                    r.id,
                    escape(exe),
                    escape(state)
                )
            }
        })
    }
}

impl Registration {
    fn link_identity(path: &Path) -> io::Result<(u64, u64, i64, i64)> {
        let m = fs::symlink_metadata(path)?;
        if !m.is_symlink() {
            return Err(io::Error::other("Expected a login link"));
        }
        Ok((m.dev(), m.ino(), m.ctime(), m.ctime_nsec()))
    }

    fn reconcile(
        &mut self,
        manager: Manager,
        owned: bool,
        preference: Option<&Path>,
        available: bool,
    ) -> io::Result<()> {
        let contents = manager.render(self)?;
        let entry = &self.entry;
        let present = match read(entry)? {
            Some(bytes) if owned && bytes == contents.as_bytes() => true,
            Some(_) => {
                return Err(io::Error::other(format!(
                    "Refusing to change unrecognized {}",
                    entry.display()
                )));
            }
            None => false,
        };
        let link = entry
            .with_file_name("default.target.wants")
            .join("deck.service");
        let linked = match manager {
            Manager::Launchd => true,
            Manager::Systemd => match fs::read_link(&link) {
                Ok(dest)
                    if owned
                        && dest == *entry
                        && self.link_identity == Some(Self::link_identity(&link)?) =>
                {
                    true
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => false,
                _ => {
                    return Err(io::Error::other(format!(
                        "Unrecognized login link {}",
                        link.display()
                    )));
                }
            },
        };
        let Some(pref) = preference else {
            println!(
                "Preference {}. Registration {}. User manager {}.\nExecutable {}\nState {}",
                if self.enabled { "enabled" } else { "disabled" },
                if present && linked {
                    "installed"
                } else {
                    "missing or incomplete"
                },
                if available {
                    "available"
                } else {
                    "unavailable"
                },
                self.executable.display(),
                self.state.display()
            );
            return Ok(());
        };
        // Validate both artifacts before recording any ownership or preference.
        if !linked {
            self.link_identity = None;
        }
        transaction::publish(pref, self)?;
        if !self.enabled {
            if matches!(manager, Manager::Systemd) && linked {
                fs::remove_file(link)?;
                self.link_identity = None;
                transaction::publish(pref, self)?;
            }
            if present {
                fs::remove_file(entry)?;
            }
            println!("Login startup disabled. Running hosts are unchanged.");
        } else {
            if !available {
                return Err(io::Error::other("User service manager unavailable"));
            }
            if !present {
                let dir = entry.parent().unwrap();
                fs::create_dir_all(dir)?;
                let mut file = tempfile::NamedTempFile::new_in(dir)?;
                file.write_all(contents.as_bytes())?;
                file.as_file().sync_all()?;
                file.persist_noclobber(entry).map_err(|e| e.error)?;
            }
            if !linked {
                fs::create_dir_all(link.parent().unwrap())?;
                symlink(entry, &link)?;
                self.link_identity = Some(Self::link_identity(&link)?);
                transaction::publish(pref, self)?;
            }
            println!("Deck registered for the next user login.");
        }
        Ok(())
    }
}

pub enum Operation {
    Install(bool),
    Setting(Action, Option<PathBuf>),
    Uninstall,
}

pub async fn run(operation: Operation) -> Result<(), String> {
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("Missing HOME")?);
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    let manager = if cfg!(target_os = "macos") {
        Manager::Launchd
    } else {
        Manager::Systemd
    };
    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    if cfg!(debug_assertions) && !matches!(operation, Operation::Setting(Action::Status, _)) {
        return Err("Login settings require an installed release build.".into());
    }
    let pinned = deck2::platform::process::current_exe_metadata().map_err(|e| e.to_string())?;
    // Do not hold the host transition or installation lock during a user-bus probe.
    let available = !matches!(
        operation,
        Operation::Install(true) | Operation::Setting(Action::Disable, _) | Operation::Uninstall
    ) && manager.available().await;
    execute(
        operation,
        &current,
        &home,
        &config,
        manager,
        crate::default_state(),
        pinned,
        available,
    )
    .map_err(|e| e.to_string())
}

fn execute(
    operation: Operation,
    current: &Path,
    home: &Path,
    config: &Path,
    manager: Manager,
    default_state: PathBuf,
    pinned: fs::Metadata,
    available: bool,
) -> io::Result<()> {
    let parent = current.parent().unwrap();
    let installing = matches!(operation, Operation::Install(_));
    let dir = if installing {
        if !parent
            .file_name()
            .unwrap_or_default()
            .as_encoded_bytes()
            .starts_with(b".deck-install.")
        {
            return Err(io::Error::other("Expected installer staging directory"));
        }
        parent.parent().unwrap()
    } else {
        parent
    };
    let executable = dir.join("deck");
    let pref = config.join("deck2/autostart.json");
    let entry = manager.entry(home, config);
    path_text(&pref)?;
    path_text(&entry)?;
    let _settings = if matches!(operation, Operation::Setting(Action::Status, _)) {
        None
    } else {
        fs::create_dir_all(pref.parent().unwrap())?;
        Some(transaction::installation_lock(pref.parent().unwrap())?)
    };
    let mut saved = read(&pref)?
        .map(|bytes| serde_json::from_slice::<Registration>(&bytes))
        .transpose()?;
    if let Some(r) = &mut saved {
        if r.entry != entry {
            return Err(io::Error::other("Conflicting user registration path"));
        }
        if r.executable != executable {
            // Uninstall preserves the preference. A subsequent verified install
            // may move to another directory only after the old files are gone.
            if installing
                && !r.enabled
                && read(&entry)?.is_none()
                && matches!(fs::symlink_metadata(&r.executable),Err(e) if e.kind()==io::ErrorKind::NotFound)
            {
                r.executable = executable.clone();
            } else {
                return Err(io::Error::other(format!(
                    "Login settings belong to {}",
                    r.executable.display()
                )));
            }
        }
    }
    let owned = saved.is_some();
    if matches!(operation, Operation::Setting(Action::Status, _)) {
        if let Some(mut r) = saved {
            return r.reconcile(manager, true, None, available);
        }
        if read(&entry)?.is_some() {
            return Err(io::Error::other(format!(
                "Unrecognized login entry at {}",
                entry.display()
            )));
        }
        println!("No login preference. Run deck autostart enable to enroll this installation.");
        return Ok(());
    }
    if current.file_name().unwrap_or_default() != "deck"
        || fs::metadata(current)?.uid() != unsafe { libc::geteuid() }
    {
        return Err(io::Error::other("Expected a user-owned Deck installation"));
    }
    if !owned
        && matches!(
            operation,
            Operation::Uninstall | Operation::Setting(Action::Repair, _)
        )
    {
        return Err(io::Error::other(
            "No installation record. Run deck autostart enable or disable first.",
        ));
    }
    let requested = match &operation {
        Operation::Setting(Action::Enable, state) => state.clone(),
        _ => None,
    };
    if let (Some(path), Some(r)) = (&requested, &saved)
        && path.canonicalize().ok().as_ref() != Some(&r.state)
    {
        return Err(io::Error::other("Conflicting Deck state directory"));
    }
    let state = crate::directory(
        requested
            .or_else(|| saved.as_ref().map(|r| r.state.clone()))
            .or(Some(default_state)),
    )
    .map_err(io::Error::other)?;
    if saved.as_ref().is_some_and(|r| r.state != state) {
        return Err(io::Error::other("Conflicting Deck state directory"));
    }
    let _transition =
        crate::update_supervisor::transition_lock(&state).map_err(io::Error::other)?;
    let _host = matches!(operation, Operation::Uninstall)
        .then(|| crate::lock(&state).map_err(io::Error::other))
        .transpose()?;
    let _install = transaction::installation_lock(dir)?;
    transaction::require_clear(dir)?;
    if state.join("activation.json").try_exists()? {
        return Err(io::Error::other(
            "Resolve the pending activation before changing this installation",
        ));
    }
    let existing = match fs::symlink_metadata(&executable) {
        Ok(m) if m.is_file() && m.uid() == unsafe { libc::geteuid() } => true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        _ => return Err(io::Error::other("Unsafe Deck destination")),
    };
    {
        let installed = fs::symlink_metadata(current)?;
        if !installed.is_file()
            || (pinned.dev(), pinned.ino()) != (installed.dev(), installed.ino())
        {
            return Err(io::Error::other("Installation changed"));
        }
    }
    let mut r = saved.unwrap_or(Registration {
        id: uuid::Uuid::new_v4(),
        executable,
        state,
        entry,
        enabled: !existing,
        link_identity: None,
    });
    let uninstall = matches!(operation, Operation::Uninstall);
    match operation {
        Operation::Install(disable) => {
            File::open(current)?.sync_all()?;
            fs::rename(current, &r.executable)?;
            File::open(dir)?.sync_all()?;
            if disable {
                r.enabled = false;
            } else if existing && !owned {
                println!(
                    "Existing manual installation retained. Run deck autostart enable to enroll."
                );
                return Ok(());
            }
        }
        Operation::Setting(Action::Enable, _) => r.enabled = true,
        Operation::Setting(Action::Disable, _) => r.enabled = false,
        Operation::Uninstall => r.enabled = false,
        Operation::Setting(Action::Repair, _) => (),
        Operation::Setting(Action::Status, _) => unreachable!(),
    }
    let result = r.reconcile(manager, owned, Some(&pref), r.enabled && available);
    if let Err(e) = result {
        let message =
            format!("{e}. Manual startup remains available. Retry with deck autostart repair.");
        if !installing {
            return Err(io::Error::other(message));
        }
        eprintln!("deck install: {message}");
    }
    if uninstall {
        fs::remove_file(&r.executable)?;
        File::open(dir)?.sync_all()?;
        println!("Removed Deck. User data and disabled preference retained.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use Operation::*;

    #[test]
    fn discovery_only_queries_the_user_manager() {
        for (manager, query) in [(Manager::Launchd, "print"), (Manager::Systemd, "show")] {
            let probe = manager.probe();
            let args: Vec<_> = probe.get_args().collect();
            match manager {
                Manager::Launchd => assert_eq!(
                    args,
                    [query, &format!("gui/{}", unsafe { libc::geteuid() })]
                ),
                Manager::Systemd => assert_eq!(args, ["--user", query, "--property=Version"]),
            }
        }
    }

    #[test]
    fn failed_enrollment_never_claims_foreign_link() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let config = home.join(".config");
        let exe = home.join("deck");
        fs::write(&exe, "existing").unwrap();
        let entry = Manager::Systemd.entry(&home, &config);
        let link = entry.with_file_name("default.target.wants/deck.service");
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(&entry, &link).unwrap();
        let run = |action| {
            execute(
                Setting(action, None),
                &exe,
                &home,
                &config,
                Manager::Systemd,
                home.join("state"),
                fs::metadata(&exe).unwrap(),
                true,
            )
        };
        assert!(run(Action::Enable).is_err());
        let _ = run(Action::Disable);
        assert!(link.is_symlink(), "foreign link removed");
        assert!(!config.join("deck2/autostart.json").exists());
        fs::remove_file(&link).unwrap();
        run(Action::Enable).unwrap();
        fs::rename(&link, home.join("original")).unwrap();
        symlink(&entry, &link).unwrap();
        assert!(run(Action::Disable).is_err());
        assert!(link.is_symlink() && entry.is_file());
    }

    fn exercise(manager: Manager, existing: bool) {
        // Keep the plist parser spawn out of the other fixture's lock probes.
        // A fork can briefly hold even CLOEXEC locks until the child execs.
        static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = SERIAL.lock().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let home = temp
            .path()
            .canonicalize()
            .unwrap()
            .join("Home $USER %n & <test> \"quote\"");
        let config = home.join(".config");
        let state = home.join("state space");
        let dir = home.join("bin");
        let stage = dir.join(".deck-install.mock/deck");
        let installed = dir.join("deck");
        fs::create_dir_all(stage.parent().unwrap()).unwrap();
        if existing {
            fs::write(&installed, "old").unwrap();
        }
        let entry = manager.entry(&home, &config);
        let run = |op: Operation, available: bool| {
            let path = if matches!(op, Install(_)) {
                fs::write(&stage, "verified").unwrap();
                &stage
            } else {
                &installed
            };
            execute(
                op,
                path,
                &home,
                &config,
                manager,
                state.clone(),
                fs::metadata(path).unwrap(),
                available,
            )
        };
        if !existing {
            // First install defaults to login startup on a supported manager.
            run(Install(false), true).unwrap();
            assert!(entry.exists());
            run(Setting(Action::Disable, None), true).unwrap();
            assert!(run(Setting(Action::Enable, None), false).is_err());
        }
        run(Install(false), false).unwrap();
        assert!(installed.is_file() && !entry.exists());
        if existing {
            assert!(run(Setting(Action::Repair, None), true).is_err());
        } else {
            run(Setting(Action::Repair, None), true).unwrap();
        }
        assert_eq!(entry.exists(), !existing);
        run(Setting(Action::Enable, None), true).unwrap();
        run(Setting(Action::Status, None), true).unwrap();
        let transition = crate::update_supervisor::transition_lock(&state).unwrap();
        assert!(run(Install(false), true).is_err());
        drop(transition);
        let other = home.join("different-state");
        assert!(run(Setting(Action::Enable, Some(other.clone())), true).is_err());
        assert!(!other.exists());
        let content = fs::read_to_string(&entry).unwrap();
        match manager {
            Manager::Launchd => {
                let parsed=Command::new("python3").args(["-c","import plistlib,sys; x=plistlib.load(open(sys.argv[1],'rb')); assert x['ProgramArguments']==[sys.argv[2],'managed-host','--state-dir',sys.argv[3]] and x['RunAtLoad'] and not x['KeepAlive']"])
                    .arg(&entry).arg(&installed).arg(&state).status().unwrap();
                assert!(parsed.success());
            }
            Manager::Systemd => {
                assert_eq!(
                    fs::read_link(entry.with_file_name("default.target.wants/deck.service"))
                        .unwrap(),
                    entry
                );
                assert!(
                    content.contains(r#"ExecStart=:""#)
                        && content.contains(r#"$USER %%n & <test> \"quote\""#)
                );
            }
        }
        fs::remove_file(&entry).unwrap();
        run(Setting(Action::Repair, None), true).unwrap();
        assert_eq!(fs::read_to_string(&entry).unwrap(), content);
        run(Install(true), true).unwrap();
        assert!(!entry.exists());
        run(Setting(Action::Enable, None), true).unwrap();
        let owner = crate::lock(&state).unwrap();
        run(Setting(Action::Disable, None), false).unwrap();
        assert!(!entry.exists());
        run(Install(false), true).unwrap();
        assert!(!entry.exists());
        assert!(run(Uninstall, true).is_err());
        drop(owner);
        let busy = transaction::installation_lock(&dir).unwrap();
        assert!(run(Install(false), true).is_err());
        drop(busy);
        fs::write(state.join("activation.json"), "pending").unwrap();
        assert!(run(Install(false), true).is_err());
        fs::remove_file(state.join("activation.json")).unwrap();
        let other = home.join("isolated");
        fs::create_dir(&other).unwrap();
        let candidate = tempfile::NamedTempFile::new_in(&dir).unwrap();
        let before = fs::metadata(&installed).unwrap().ino();
        let pending = transaction::Transaction::prepare(
            &other,
            &installed,
            &File::open(&installed).unwrap(),
            candidate.as_file(),
        )
        .unwrap();
        assert!(run(Install(false), true).is_err());
        assert!(run(Uninstall, true).is_err());
        assert_eq!(fs::metadata(&installed).unwrap().ino(), before);
        pending.finish(&other).unwrap();
        run(Setting(Action::Enable, None), true).unwrap();
        fs::write(&entry, "foreign").unwrap();
        assert!(run(Uninstall, true).is_err());
        assert_eq!(fs::read_to_string(&entry).unwrap(), "foreign");
        fs::write(&entry, content).unwrap();
        fs::write(state.join("history"), "keep").unwrap();
        run(Uninstall, true).unwrap();
        assert!(!entry.exists() && !installed.exists());
        assert_eq!(fs::read_to_string(state.join("history")).unwrap(), "keep");
        run(Install(false), true).unwrap();
        assert!(!entry.exists());
    }

    #[test]
    fn launchd_login_lifecycle() {
        exercise(Manager::Launchd, false);
        exercise(Manager::Launchd, true);
    }
    #[test]
    fn systemd_login_lifecycle() {
        exercise(Manager::Systemd, false);
        exercise(Manager::Systemd, true);
    }
}
