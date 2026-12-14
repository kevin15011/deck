//! Host-only executable discovery. Check every link and its target, including parents.
use super::*;
use std::{env, fs, path::Component};

const INVALID: &str = "dictation-invalid";
const MISSING: &str = "dictation-missing";

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Tool {
    pub path: PathBuf,
    pub source: &'static str,
    identity: Identity,
    #[cfg(target_os = "macos")]
    quarantined: bool,
}

fn resolve(path: &FsPath, depth: u8) -> Result<Tool> {
    if depth > 16 || !path.is_absolute() || path.to_str().is_none() {
        return Err(INVALID);
    }
    let mut current = PathBuf::new();
    let mut parts = path.components();
    while let Some(part) = parts.next() {
        if part == Component::ParentDir {
            // Only walk back through directories already checked in this link chain.
            if depth == 0 || !current.pop() {
                return Err(INVALID);
            }
            continue;
        }
        current.push(part);
        let m = fs::symlink_metadata(&current).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                MISSING
            } else {
                INVALID
            }
        })?;
        if m.uid() != 0 && m.uid() != unsafe { libc::geteuid() } {
            return Err(INVALID);
        }
        #[cfg(target_os = "macos")]
        crate::platform::fs::open_trust_candidate(&current).map_err(|_| INVALID)?;
        if m.is_symlink() {
            let target = fs::read_link(&current).map_err(|_| INVALID)?;
            let mut next = current.parent().ok_or(INVALID)?.to_owned();
            next.push(target);
            if !parts.as_path().as_os_str().is_empty() {
                next.push(parts.as_path());
            }
            return resolve(&next, depth + 1);
        }
        // Root-owned sticky directories protect the next owned component.
        let sticky = m.is_dir() && m.uid() == 0 && m.mode() & 0o1000 != 0;
        let applications = cfg!(target_os = "macos")
            && current == FsPath::new("/Applications")
            && m.uid() == 0
            && m.gid() == 80
            && m.mode() & 0o7777 == 0o775;
        if m.mode() & 0o022 != 0 && !sticky && !applications {
            return Err(INVALID);
        }
        if parts.as_path().as_os_str().is_empty() {
            if !m.is_file() || m.mode() & 0o111 == 0 || m.mode() & 0o6000 != 0 || m.nlink() != 1 {
                return Err(INVALID);
            }
            return Ok(Tool {
                #[cfg(target_os = "macos")]
                quarantined: quarantined(&current)?,
                path: current,
                source: "path",
                identity: Identity::of(&m),
            });
        }
        if !m.is_dir() {
            return Err(INVALID);
        }
    }
    Err(INVALID)
}

impl Tool {
    pub fn check(&self) -> Result<()> {
        let now = resolve(&self.path, 0).map_err(|_| "dictation-changed")?;
        #[cfg(target_os = "macos")]
        if now.quarantined != self.quarantined {
            return Err("dictation-changed");
        }
        if now.identity != self.identity || now.path != self.path {
            return Err("dictation-changed");
        }
        Ok(())
    }
}

pub(super) fn find(explicit: Option<&FsPath>) -> Result<Tool> {
    if let Some(path) = explicit {
        let mut tool = resolve(path, 0).map_err(|_| INVALID)?;
        tool.source = "override";
        return Ok(tool);
    }
    let mut candidates = Vec::new();
    #[cfg(target_os = "macos")]
    for base in env::var_os("HOME")
        .map(PathBuf::from)
        .into_iter()
        .chain([PathBuf::from("/")])
    {
        for name in ["handy", "Handy"] {
            candidates.push((
                base.join("Applications/Handy.app/Contents/MacOS")
                    .join(name),
                "bundle",
            ));
        }
    }
    if let Some(home) = env::var_os("HOME") {
        let home = PathBuf::from(home);
        candidates.push((home.join(".local/bin/handy"), "user"));
        #[cfg(target_os = "linux")]
        candidates.push((home.join("Applications/Handy.AppImage"), "user"));
    }
    for file in [
        "/opt/homebrew/bin/handy",
        "/usr/local/bin/handy",
        "/usr/bin/handy",
        "/opt/Handy/handy",
    ] {
        candidates.push((PathBuf::from(file), "system"));
    }
    if let Some(path) = env::var_os("PATH") {
        candidates.extend(
            env::split_paths(&path)
                .filter(|p| p.is_absolute())
                .take(128)
                .map(|p| (p.join("handy"), "path")),
        );
    }
    let mut error = MISSING;
    for (path, source) in candidates {
        if !path.is_absolute() || fs::symlink_metadata(&path).is_err() {
            continue;
        }
        match resolve(&path, 0) {
            Ok(mut tool) => {
                tool.source = source;
                return Ok(tool);
            }
            Err(_) => error = INVALID,
        }
    }
    Err(error)
}

pub(super) fn platform() -> &'static str {
    #[cfg(target_os = "linux")]
    if crate::platform::is_wsl() {
        return "wsl";
    }
    env::consts::OS
}

#[cfg(any(test, target_os = "linux"))]
fn socket(path: PathBuf) -> bool {
    use std::os::unix::{ffi::OsStrExt, fs::FileTypeExt};
    path.is_absolute()
        && path.metadata().is_ok_and(|m| m.file_type().is_socket())
        && std::ffi::CString::new(path.as_os_str().as_bytes())
            .is_ok_and(|p| unsafe { libc::access(p.as_ptr(), libc::W_OK) == 0 })
}

#[cfg(target_os = "linux")]
pub(super) fn graphical() -> bool {
    let runtime = env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_default();
    graphical_session(
        &runtime,
        env::var_os("WAYLAND_DISPLAY").as_deref(),
        env::var("DISPLAY").ok().as_deref(),
        FsPath::new("/tmp/.X11-unix"),
    )
}

#[cfg(any(test, target_os = "linux"))]
pub(super) fn graphical_session(
    runtime: &FsPath,
    wayland: Option<&std::ffi::OsStr>,
    display: Option<&str>,
    x11: &FsPath,
) -> bool {
    if wayland.is_some_and(|name| socket(runtime.join(name))) {
        return true;
    }
    let Some(display) = display else { return false };
    let Some(local) = display
        .strip_prefix(':')
        .or_else(|| display.strip_prefix("unix:"))
    else {
        return false;
    };
    local
        .split('.')
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .is_some_and(|n| socket(x11.join(format!("X{n}"))))
}

#[cfg(target_os = "macos")]
pub(super) fn graphical() -> bool {
    true
}

pub(super) fn environment(cmd: &mut tokio::process::Command) {
    cmd.env_clear()
        .env("PATH", "/usr/bin:/bin")
        .current_dir("/");
    for key in [
        "HOME",
        "USER",
        "LOGNAME",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "TMPDIR",
        "XDG_RUNTIME_DIR",
        "XDG_DATA_HOME",
        "XDG_CONFIG_HOME",
        "XDG_CACHE_HOME",
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "XAUTHORITY",
        "GDK_BACKEND",
        "HANDY_GDK_BACKEND",
        "DBUS_SESSION_BUS_ADDRESS",
        "CUDA_VISIBLE_DEVICES",
        "HIP_VISIBLE_DEVICES",
        "ROCR_VISIBLE_DEVICES",
        "DRI_PRIME",
        "MESA_VK_DEVICE_SELECT",
        "APPIMAGE_EXTRACT_AND_RUN",
    ] {
        if let Some(value) = env::var_os(key) {
            cmd.env(key, value);
        }
    }
}

#[cfg(target_os = "macos")]
fn bundle(path: &FsPath) -> Option<&FsPath> {
    path.ancestors()
        .find(|p| p.extension().is_some_and(|ext| ext == "app"))
}

#[cfg(target_os = "macos")]
fn quarantined(path: &FsPath) -> Result<bool> {
    use std::os::unix::ffi::OsStrExt;
    for target in std::iter::once(path).chain(bundle(path)) {
        let name = std::ffi::CString::new(target.as_os_str().as_bytes()).map_err(|_| INVALID)?;
        let size = unsafe {
            libc::getxattr(
                name.as_ptr(),
                c"com.apple.quarantine".as_ptr(),
                std::ptr::null_mut(),
                0,
                0,
                libc::XATTR_NOFOLLOW,
            )
        };
        if size >= 0 {
            return Ok(true);
        }
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::ENOATTR) {
            return Err(INVALID);
        }
    }
    Ok(false)
}

#[cfg(target_os = "macos")]
impl Tool {
    pub async fn bundle_version(
        &self,
        app: &App,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<Option<String>> {
        use tokio::process::Command;
        let bundle = bundle(&self.path);
        // A trusted local override may be a script. Downloaded tools and
        // automatically discovered binaries must satisfy the vendor requirement.
        if bundle.is_none() && self.source == "override" && !self.quarantined {
            use std::io::Read;
            let mut magic = [0; 2];
            fs::File::open(&self.path)
                .and_then(|mut file| file.read_exact(&mut magic))
                .map_err(|_| INVALID)?;
            if magic == *b"#!" {
                return Ok(None);
            }
        }
        let target = bundle.unwrap_or(&self.path);
        let mut verify = Command::new("/usr/bin/codesign");
        verify.args(["--verify", "--strict", "--deep",
            r#"-R=anchor apple generic and identifier "com.pais.handy" and certificate leaf[subject.OU] = "UWFLB4GC25""#])
            .arg(target);
        let mut checks = vec![verify];
        if self.quarantined {
            let mut assess = Command::new("/usr/sbin/spctl");
            assess.args(["--assess", "--type", "execute"]).arg(target);
            checks.push(assess);
        }
        for command in checks {
            match runtime::supervise(app, self, command, true, cancel, Duration::from_secs(5)).await
            {
                Ok(_) => (),
                Err(
                    code @ ("dictation-cancelled"
                    | "daemon-stopping"
                    | "device-required"
                    | "dictation-changed"),
                ) => return Err(code),
                Err(_) => return Err(INVALID),
            }
        }
        let Some(bundle) = bundle else {
            return Ok(None);
        };
        let mut read = Command::new("/usr/bin/plutil");
        read.args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"])
            .arg(bundle.join("Contents/Info.plist"));
        let output =
            match runtime::supervise(app, self, read, true, cancel, Duration::from_secs(1)).await {
                Ok(output) => output,
                Err(
                    code @ ("dictation-cancelled"
                    | "daemon-stopping"
                    | "device-required"
                    | "dictation-changed"),
                ) => return Err(code),
                Err(_) => return Ok(None),
            };
        let version = String::from_utf8_lossy(&output);
        let version = version.trim();
        Ok(
            (!version.is_empty() && version.len() <= 64 && !version.chars().any(char::is_control))
                .then(|| version.to_owned()),
        )
    }
}
