//! A fixed Homebrew installation, independent of PATH and shell configuration.
use super::*;
use std::io::ErrorKind;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
const PREFIX: &str = "/opt/homebrew";
#[cfg(all(target_os = "macos", not(target_arch = "aarch64")))]
const PREFIX: &str = "/usr/local";
#[cfg(target_os = "linux")]
const PREFIX: &str = "/home/linuxbrew/.linuxbrew";

#[derive(PartialEq)]
pub(super) struct Plan {
    home: PathBuf,
    executable: PathBuf,
    identity: Identity,
}

fn absent(path: impl AsRef<FsPath>) -> bool {
    fs::symlink_metadata(path).is_err_and(|e| e.kind() == ErrorKind::NotFound)
}

fn trusted(path: &FsPath, prefix: &FsPath) -> Option<fs::Metadata> {
    let m = fs::symlink_metadata(path).ok()?;
    if m.is_symlink() || (m.uid() != 0 && m.uid() != unsafe { libc::geteuid() }) {
        return None;
    }
    #[cfg(target_os = "macos")]
    crate::platform::fs::open_trust_candidate(path).ok()?;
    let admin = cfg!(target_os = "macos")
        && m.is_dir()
        && m.gid() == 80
        && m.mode() & 0o7777 == 0o775
        && (path == prefix || path == prefix.join("bin") || path == prefix.join("Caskroom"));
    let sticky = m.uid() == 0
        && m.is_dir()
        && m.mode() & 0o1000 != 0
        && matches!(path.to_str(), Some("/tmp" | "/private/tmp"));
    (m.mode() & 0o022 == 0 || admin || sticky).then_some(m)
}

fn directory(path: &FsPath, prefix: &FsPath) -> bool {
    path.is_absolute()
        && path
            .ancestors()
            .all(|p| trusted(p, prefix).is_some_and(|m| m.is_dir()))
}

fn writable(path: &FsPath, prefix: &FsPath) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    let target = if absent(path) { parent } else { path };
    directory(target, prefix)
        && fs::metadata(target)
            .is_ok_and(|m| m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o300 == 0o300)
}

pub(super) fn eligible(
    service: &Service,
    home: Option<&FsPath>,
    found: &Result<discovery::Tool>,
) -> Option<Plan> {
    if service.engine_override.is_some()
        || std::env::var_os("DECK_HANDY_CLI").is_some()
        || !matches!(found, Err("dictation-missing"))
        || !absent("/etc/homebrew/brew.env")
        || (cfg!(target_os = "macos") && !absent("/Applications/Handy.app"))
    {
        return None;
    }
    Plan::check(FsPath::new(PREFIX), home?)
}

fn component(path: &FsPath, prefix: &FsPath) -> Option<fs::Metadata> {
    let m = trusted(path, prefix)?;
    (m.is_file() && m.nlink() == 1 && m.mode() & 0o6000 == 0).then_some(m)
}

fn supports(library: &FsPath, prefix: &FsPath, file: &str, markers: &[&[&str]]) -> bool {
    let path = library.join(file);
    if !component(&path, prefix).is_some_and(|m| m.len() <= 512 * 1024) {
        return false;
    }
    fs::read_to_string(path).is_ok_and(|source| {
        markers.iter().all(|terms| {
            source.lines().any(|line| {
                let code = line.split('#').next().unwrap_or_default();
                terms.iter().all(|term| code.contains(term))
            })
        })
    })
}

#[cfg(target_os = "linux")]
fn restrict_install(cmd: &mut Command) {
    // Only the child and its descendants lose privilege elevation on exec.
    unsafe {
        cmd.pre_exec(|| {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

impl Plan {
    fn check(prefix: &FsPath, home: &FsPath) -> Option<Self> {
        let apps = home.join("Applications");
        let room = prefix.join("Caskroom");
        if !directory(home, prefix)
            || !fs::metadata(home).is_ok_and(|m| m.uid() == unsafe { libc::geteuid() })
            || !writable(&apps, prefix)
            || !absent(apps.join(NAME))
            || !writable(&room, prefix)
            || !absent(room.join("handy"))
            || !absent(home.join(".homebrew/brew.env"))
            || !absent(prefix.join("etc/homebrew/brew.env"))
            || !directory(&prefix.join("bin"), prefix)
        {
            return None;
        }
        // Intel Macs and Linux use a checkout below the prefix.
        let repo = if prefix == FsPath::new("/opt/homebrew") {
            prefix.to_owned()
        } else {
            prefix.join("Homebrew")
        };
        let executable = prefix.join("bin/brew");
        if repo != prefix {
            let owner = fs::symlink_metadata(&executable).ok()?.uid();
            if owner != 0 && owner != unsafe { libc::geteuid() } {
                return None;
            }
            let link = fs::read_link(&executable).ok()?;
            if link != FsPath::new("../Homebrew/bin/brew") && link != repo.join("bin/brew") {
                return None;
            }
        }
        let real = repo.join("bin/brew");
        if !directory(real.parent()?, prefix) {
            return None;
        }
        let m = component(&real, prefix)?;
        if m.mode() & 0o111 == 0 {
            return None;
        }
        // A version string alone is insufficient for older or patched installations.
        let library = repo.join("Library/Homebrew");
        let taps = repo.join("Library/Taps");
        let official = taps.join("homebrew");
        if !directory(&library.join("cmd"), prefix)
            || (!absent(&taps) && !directory(&taps, prefix))
            || (!absent(&official) && !directory(&official, prefix))
            || !absent(official.join("homebrew-cask"))
            || !absent(official.join("linuxbrew-cask"))
        {
            return None;
        }
        component(&library.join("brew.sh"), prefix)?;
        component(&library.join("brew.rb"), prefix)?;
        if !supports(
            &library,
            prefix,
            "env_config.rb",
            &[&["HOMEBREW_NO_SUDO:"], &["HOMEBREW_NO_INSTALL_UPGRADE:"]],
        ) || !supports(
            &library,
            prefix,
            "system_command.rb",
            &[&["return false", "Homebrew::EnvConfig.no_sudo?"]],
        ) || !supports(
            &library,
            prefix,
            "cmd/install.rb",
            &[&[
                "!Homebrew::EnvConfig.no_install_upgrade?",
                "installed_casks",
            ]],
        ) {
            return None;
        }
        // Older Linux casks symlink into a versioned Caskroom. Discovery
        // and launch require the real file in the user's Applications directory.
        if cfg!(target_os = "linux")
            && (!directory(&library.join("cli"), prefix)
                || !directory(&library.join("cask/artifact"), prefix)
                || !supports(&library, prefix, "cli/parser.rb", &[&["--appimagedir="]])
                || !supports(
                    &library,
                    prefix,
                    "cask/artifact/appimage.rb",
                    &[&["AppImage < Moved"], &["config.appimagedir"]],
                ))
        {
            return None;
        }
        Some(Self {
            home: home.to_owned(),
            executable,
            identity: Identity::of(&m),
        })
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.executable);
        #[cfg(target_os = "linux")]
        restrict_install(&mut cmd);
        let flag = if cfg!(target_os = "macos") {
            "--appdir"
        } else {
            "--appimagedir"
        };
        cmd.current_dir("/")
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("LANG", "en_US.UTF-8")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(["install", "--cask", "--require-sha"])
            .arg(format!(
                "{flag}={}",
                self.home.join("Applications").display()
            ))
            .arg("homebrew/cask/handy");
        for key in [
            "NONINTERACTIVE",
            "HOMEBREW_NO_ASK",
            "HOMEBREW_NO_SUDO",
            "HOMEBREW_NO_AUTO_UPDATE",
            "HOMEBREW_NO_INSTALL_CLEANUP",
            "HOMEBREW_NO_INSTALL_UPGRADE",
            "HOMEBREW_NO_ANALYTICS",
        ] {
            cmd.env(key, "1");
        }
        cmd
    }

    pub(super) async fn run(
        &self,
        app: &App,
        recheck: impl FnOnce() -> Option<Plan>,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<()> {
        runtime::setup_command(
            app,
            self.command(),
            cancel,
            Duration::from_secs(300),
            || {
                if recheck().as_ref() != Some(self) {
                    return Err(NO_INSTALL);
                }
                Ok(())
            },
        )
        .await
        .map_err(|code| action_error(code, INSTALL_FAILED))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn fixture(root: &FsPath) -> PathBuf {
        let prefix = root.join("brew");
        let repo = prefix.join("Homebrew");
        let library = repo.join("Library/Homebrew");
        fs::create_dir_all(library.join("cmd")).unwrap();
        fs::create_dir_all(library.join("cli")).unwrap();
        fs::create_dir_all(library.join("cask/artifact")).unwrap();
        fs::create_dir_all(repo.join("bin")).unwrap();
        fs::create_dir_all(prefix.join("bin")).unwrap();
        symlink("../Homebrew/bin/brew", prefix.join("bin/brew")).unwrap();
        for (file, guard) in [
            ("brew.sh", ""),
            ("brew.rb", ""),
            ("cli/parser.rb", "--appimagedir="),
            (
                "cask/artifact/appimage.rb",
                "class AppImage < Moved\nconfig.appimagedir",
            ),
            (
                "env_config.rb",
                "HOMEBREW_NO_SUDO:\nHOMEBREW_NO_INSTALL_UPGRADE:",
            ),
            (
                "system_command.rb",
                "return false if Homebrew::EnvConfig.no_sudo?\nHOMEBREW_NO_SUDO",
            ),
            (
                "cmd/install.rb",
                "!Homebrew::EnvConfig.no_install_upgrade? && installed_casks.any?",
            ),
        ] {
            fs::write(library.join(file), guard).unwrap();
        }
        let executable = repo.join("bin/brew");
        fs::write(&executable,r#"#!/usr/bin/python3
import os,sys,pathlib,time
home=pathlib.Path.home()
assert os.getsid(0)==os.getpid()
assert sys.stdin.read()==''
assert os.getcwd()=='/'
assert os.environ['PATH']=='/usr/bin:/bin:/usr/sbin:/sbin'
assert not {'DECK_HANDY_CLI','SHELL','CARGO_HOME','HOMEBREW_CASK_OPTS','HOMEBREW_API_DOMAIN','BASH_ENV'} & os.environ.keys()
for key in ['NONINTERACTIVE','HOMEBREW_NO_ASK','HOMEBREW_NO_SUDO','HOMEBREW_NO_AUTO_UPDATE','HOMEBREW_NO_INSTALL_CLEANUP','HOMEBREW_NO_INSTALL_UPGRADE']:
 assert os.environ[key]=='1'
flag='--appdir' if sys.platform=='darwin' else '--appimagedir'
assert sys.argv[1:]==['install','--cask','--require-sha',flag+'='+str(home/'Applications'),'homebrew/cask/handy']
import signal
def terminate(*args):
 time.sleep(.1)
 (home/'terminated').touch()
 if (home/'ignore').exists(): return
 sys.exit(1)
signal.signal(signal.SIGTERM,terminate)
if (home/'verbose').exists():
 print('x'*2000000)
 print('y'*300000,file=sys.stderr)
(home/'executed').touch()
if (home/'fail').exists():
 print('private material',file=sys.stderr)
 sys.exit(1)
if (home/'hold').exists(): time.sleep(30)
"#).unwrap();
        fs::set_permissions(executable, fs::Permissions::from_mode(0o755)).unwrap();
        prefix
    }

    #[tokio::test]
    async fn install_uses_only_guarded_cask_and_rechecks_under_lease() {
        let (temp, app, service) = crate::dictation::tests::fixture().await;
        let home = temp.path();
        let prefix = fixture(home);
        let check = || Plan::check(&prefix, home);
        let plan = check().unwrap();
        let (_tx, mut cancel) = watch::channel(false);
        let _lease = service.lease().unwrap();
        for conflict in [
            home.join("Applications").join(NAME),
            prefix.join("Caskroom/handy"),
            home.join(".homebrew/brew.env"),
            prefix.join("Homebrew/Library/Taps/homebrew/homebrew-cask"),
        ] {
            fs::create_dir_all(conflict.parent().unwrap()).unwrap();
            symlink("missing", &conflict).unwrap();
            assert_eq!(plan.run(&app, check, &mut cancel).await, Err(NO_INSTALL));
            fs::remove_file(conflict).unwrap();
        }
        assert!(!home.join("executed").exists());
        fs::write(home.join("verbose"), "").unwrap();
        plan.run(&app, check, &mut cancel).await.unwrap();
        assert!(home.join("executed").exists());
        let library = prefix.join("Homebrew/Library/Homebrew");
        for file in ["brew.rb", "brew.sh"] {
            let path = library.join(file);
            fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
            assert!(check().is_none());
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        }
        let executable = prefix.join("Homebrew/bin/brew");
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(check().is_none());
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
        let plan = check().unwrap();
        fs::write(home.join("fail"), "").unwrap();
        assert_eq!(
            plan.run(&app, check, &mut cancel).await,
            Err(INSTALL_FAILED)
        );
        fs::write(
            prefix.join("Homebrew/Library/Homebrew/system_command.rb"),
            "warn if Homebrew::EnvConfig.no_sudo? # return false\nHOMEBREW_NO_SUDO",
        )
        .unwrap();
        assert!(check().is_none());
    }

    #[tokio::test]
    async fn installation_drains_on_disconnect_and_shutdown() {
        for (shutdown, ignore) in [(false, false), (true, false), (false, true)] {
            let (temp, app, service) = crate::dictation::tests::fixture().await;
            let home = temp.path();
            let prefix = fixture(home);
            fs::write(home.join("hold"), "").unwrap();
            if ignore {
                fs::write(home.join("ignore"), "").unwrap();
            }
            let check = || Plan::check(&prefix, home);
            let plan = check().unwrap();
            let (tx, mut cancel) = watch::channel(false);
            let run = async {
                let _lease = service.lease().unwrap();
                plan.run(&app, check, &mut cancel).await
            };
            let stop = async {
                while !home.join("executed").exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                assert!(service.lease().is_err());
                if shutdown {
                    app.shutdown_requested.store(true, Ordering::SeqCst);
                } else {
                    tx.send(true).unwrap();
                }
                close(&app).await;
            };
            let (result, ()) =
                tokio::time::timeout(Duration::from_secs(6), async { tokio::join!(run, stop) })
                    .await
                    .unwrap();
            assert_eq!(
                result,
                Err(if shutdown {
                    "daemon-stopping"
                } else {
                    "dictation-cancelled"
                })
            );
            assert!(home.join("terminated").exists());
            assert!(service.lease().is_ok());
        }
    }
}
