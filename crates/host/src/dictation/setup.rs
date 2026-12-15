//! Local operator actions. Discovery never installs or launches the application.
use super::*;
use axum::{
    Router,
    routing::{get, post},
};
use std::fs;
use tokio::process::Command;
mod brew;

pub(crate) const SETUP: &str = "/api/dictation/setup";
const INSTALL: &str = "/api/dictation/install";
const OPEN: &str = "/api/dictation/open";
const INVALID: &str = "dictation-setup-invalid";
const NO_INSTALL: &str = "dictation-install-unavailable";
const NO_OPEN: &str = "dictation-open-unavailable";
const INSTALL_FAILED: &str = "dictation-install-failed";
const OPEN_FAILED: &str = "dictation-open-failed";

pub(crate) fn control_path(path: &str) -> bool {
    matches!(path, SETUP | INSTALL | OPEN)
}
pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route(SETUP, get(handle))
        .route(INSTALL, post(handle))
        .route(OPEN, post(handle))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirmation {
    confirm: bool,
}

async fn confirmed(request: Request) -> bool {
    if !request
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .eq_ignore_ascii_case("application/json")
        })
    {
        return false;
    }
    let Ok(Ok(bytes)) = tokio::time::timeout(
        Duration::from_secs(5),
        axum::body::to_bytes(request.into_body(), 1024),
    )
    .await
    else {
        return false;
    };
    // Serde also accepts positional structs. Require the object form.
    bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{')
        && serde_json::from_slice::<Confirmation>(&bytes).is_ok_and(|c| c.confirm)
}

async fn handle(State(app): State<App>, request: Request) -> Response {
    let path = request.uri().path();
    // Admission is attached to the exact canonical paths, including on alias hosts.
    if !control_path(path) || request.uri().query().is_some() {
        return response(Err(INVALID));
    }
    let inspect = path == SETUP;
    let install = path == INSTALL;
    if !inspect && !confirmed(request).await {
        return response(Err(INVALID));
    }
    owned(app, move |app, mut cancel| async move {
        let service = service(&app).await?;
        if inspect {
            let found = discovery::find(service.engine_override.as_deref());
            return Ok(capabilities(&service, account_home().as_deref(), &found));
        }
        let _lease = service.lease()?;
        let found = discovery::find(service.engine_override.as_deref());
        let home = account_home();
        let result = if install {
            let plan = brew::eligible(&service, home.as_deref(), &found).ok_or(NO_INSTALL)?;
            plan.run(
                &app,
                || {
                    let found = discovery::find(service.engine_override.as_deref());
                    brew::eligible(&service, account_home().as_deref(), &found)
                },
                &mut cancel,
            )
            .await
        } else {
            match application(&app, home.as_deref(), found, &mut cancel).await {
                Ok(tool) => launch(&app, &tool, &mut cancel).await,
                Err(code) => Err(code),
            }
        };
        let installed = rediscover(&service, home.as_deref());
        result?;
        if install && !installed {
            return Err(INSTALL_FAILED);
        }
        Ok(json!({"ok":true}))
    })
    .await
}

fn capabilities(
    service: &Service,
    home: Option<&FsPath>,
    found: &Result<discovery::Tool>,
) -> Value {
    let can_install = brew::eligible(service, home, found).is_some();
    let can_open = found.as_ref().is_ok_and(|tool| {
        if !launchable(tool, home) {
            return false;
        }
        #[cfg(target_os = "macos")]
        {
            let info = service.info.lock().unwrap();
            info.signature_checked && info.tool.as_ref() == Some(tool)
        }
        #[cfg(target_os = "linux")]
        true
    });
    json!({"canInstall":can_install,"canOpen":can_open})
}

// Reconcile even a failed or cancelled action without invoking Handy.
fn rediscover(service: &Service, home: Option<&FsPath>) -> bool {
    let after = discovery::find(service.engine_override.as_deref());
    let installed = after.as_ref().is_ok_and(|tool| user_app(tool, home));
    let prefs = service.read_settings();
    let graphical = service.graphical();
    let mut info = service.info.lock().unwrap();
    if after.as_ref().ok() != info.tool.as_ref()
        || prefs.as_ref().ok() != Some(&info.prefs)
        || graphical != info.graphical
        || (after.is_err() && after.as_ref().err().copied() != info.error)
    {
        *info = Observation {
            prefs: prefs.unwrap_or_else(|_| info.prefs.clone()),
            graphical,
            error: after.as_ref().err().copied(),
            tool: after.ok(),
            ..Default::default()
        };
    }
    installed
}

// HOME alone must not redirect a package manager to a different account.
fn account_home() -> Option<PathBuf> {
    let uid = unsafe { libc::geteuid() };
    if uid == 0 {
        return None;
    }
    let mut buf = [0; 16384];
    let mut entry = std::mem::MaybeUninit::uninit();
    let mut result = std::ptr::null_mut();
    // getpwuid_r keeps all returned strings in buf until copied below.
    let path = unsafe {
        if libc::getpwuid_r(
            uid,
            entry.as_mut_ptr(),
            buf.as_mut_ptr(),
            buf.len(),
            &mut result,
        ) != 0
            || result.is_null()
            || (*result).pw_dir.is_null()
        {
            return None;
        }
        PathBuf::from(std::ffi::CStr::from_ptr((*result).pw_dir).to_str().ok()?)
    };
    (path.is_absolute() && path.as_os_str() == std::env::var_os("HOME")?).then_some(path)
}

#[cfg(target_os = "macos")]
fn app_path(tool: &discovery::Tool) -> Option<&FsPath> {
    let bundle = tool.path.parent()?.parent()?.parent()?;
    (bundle.file_name()? == "Handy.app"
        && ["handy", "Handy"]
            .iter()
            .any(|name| bundle.join("Contents/MacOS").join(name) == tool.path))
    .then_some(bundle)
}
#[cfg(target_os = "macos")]
const NAME: &str = "Handy.app";
#[cfg(target_os = "linux")]
const NAME: &str = "Handy.AppImage";

fn user_app(tool: &discovery::Tool, home: Option<&FsPath>) -> bool {
    let Some(home) = home else { return false };
    let expected = home.join("Applications").join(NAME);
    #[cfg(target_os = "macos")]
    return app_path(tool) == Some(expected.as_path());
    #[cfg(target_os = "linux")]
    return tool.path == expected;
}

fn launchable(tool: &discovery::Tool, home: Option<&FsPath>) -> bool {
    #[cfg(target_os = "macos")]
    {
        (user_app(tool, home) || app_path(tool) == Some(FsPath::new("/Applications/Handy.app")))
            && fs::metadata("/dev/console").is_ok_and(|m| m.uid() == unsafe { libc::geteuid() })
    }
    #[cfg(target_os = "linux")]
    {
        use std::io::Read;
        let mut header = [0; 11];
        user_app(tool, home)
            && discovery::graphical()
            && fs::File::open(&tool.path)
                .and_then(|mut f| f.read_exact(&mut header))
                .is_ok()
            && &header[..4] == b"\x7fELF"
            && &header[8..] == b"AI\x02"
    }
}

async fn application(
    app: &App,
    home: Option<&FsPath>,
    found: Result<discovery::Tool>,
    cancel: &mut watch::Receiver<bool>,
) -> Result<discovery::Tool> {
    admitted(app)?;
    if *cancel.borrow() {
        return Err("dictation-cancelled");
    }
    let tool = found.map_err(|_| NO_OPEN)?;
    if !launchable(&tool, home) {
        return Err(NO_OPEN);
    }
    #[cfg(target_os = "macos")]
    tool.bundle_version(app, cancel)
        .await
        .map_err(|code| action_error(code, NO_OPEN))?;
    admitted(app)?;
    if *cancel.borrow() {
        return Err("dictation-cancelled");
    }
    tool.check().map_err(|_| NO_OPEN)?;
    Ok(tool)
}

fn action_error(code: &'static str, failed: &'static str) -> &'static str {
    match code {
        "dictation-timeout"
        | "device-required"
        | NO_INSTALL
        | NO_OPEN
        | "daemon-stopping"
        | "dictation-cancelled" => code,
        _ => failed,
    }
}

#[cfg(target_os = "macos")]
fn open_command(tool: &discovery::Tool) -> Result<Command> {
    let mut cmd = Command::new("/usr/bin/open");
    cmd.env_clear()
        .current_dir("/")
        .arg(app_path(tool).ok_or(NO_OPEN)?);
    Ok(cmd)
}

#[cfg(target_os = "macos")]
async fn launch(
    app: &App,
    tool: &discovery::Tool,
    cancel: &mut watch::Receiver<bool>,
) -> Result<()> {
    let cmd = open_command(tool)?;
    runtime::setup_command(app, cmd, cancel, Duration::from_secs(15), || {
        tool.check().map_err(|_| NO_OPEN)
    })
    .await
    .map_err(|code| action_error(code, OPEN_FAILED))
}

#[cfg(target_os = "linux")]
async fn launch(
    app: &App,
    tool: &discovery::Tool,
    cancel: &mut watch::Receiver<bool>,
) -> Result<()> {
    use std::process::Stdio;
    let mut cmd = Command::new(&tool.path);
    discovery::environment(&mut cmd);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    admitted(app)?;
    if *cancel.borrow() {
        return Err("dictation-cancelled");
    }
    if !discovery::graphical() {
        return Err(NO_OPEN);
    }
    tool.check().map_err(|_| NO_OPEN)?;
    // The explicitly opened desktop app belongs to the user. Reap it on
    // exit without tying its lifetime to the request or daemon shutdown.
    let mut child = crate::platform::child::spawn_async(&mut cmd).map_err(|_| OPEN_FAILED)?;
    match tokio::time::timeout(Duration::from_millis(400), child.wait()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(_) => Err(OPEN_FAILED),
        Err(_) => {
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
            Ok(())
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
#[tokio::test]
async fn open_targets_only_the_bundle_and_rejects_unsigned_apps() {
    let (temp, app, service) = crate::dictation::tests::fixture().await;
    let bundle = temp.path().join("Applications/Handy.app");
    let executable = bundle.join("Contents/MacOS/handy");
    fs::create_dir_all(executable.parent().unwrap()).unwrap();
    fs::copy(service.engine_override.as_ref().unwrap(), &executable).unwrap();
    let tool = discovery::find(Some(&executable)).unwrap();
    // A passive check can reuse a prior signature result even while the
    // lease is held. The action must still independently reject this fixture.
    let _lease = service.lease().unwrap();
    let inspect =
        || capabilities(&service, Some(temp.path()), &Ok(tool.clone()))["canOpen"].clone();
    assert_eq!(inspect(), false);
    {
        let mut info = service.info.lock().unwrap();
        info.tool = Some(tool.clone());
        info.signature_checked = true;
    }
    assert_eq!(inspect(), launchable(&tool, Some(temp.path())));
    let cmd = open_command(&tool).unwrap();
    assert_eq!(cmd.as_std().get_program(), "/usr/bin/open");
    assert!(cmd.as_std().get_args().eq([bundle.as_os_str()]));
    let (_tx, mut cancel) = watch::channel(false);
    assert!(matches!(
        application(&app, Some(temp.path()), Ok(tool), &mut cancel).await,
        Err(NO_OPEN)
    ));
    let (_tx, mut cancel) = watch::channel(true);
    let tool = discovery::find(Some(&executable)).unwrap();
    assert!(matches!(
        application(&app, Some(temp.path()), Ok(tool), &mut cancel).await,
        Err("dictation-cancelled")
    ));

    assert!(!temp.path().join("entered").exists());
}
