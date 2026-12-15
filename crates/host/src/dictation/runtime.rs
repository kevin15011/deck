use super::*;
use std::process::Stdio;
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
};

async fn bounded(reader: impl AsyncRead + Unpin, limit: usize) -> Result<Vec<u8>> {
    let mut b = vec![];
    reader
        .take((limit + 1) as u64)
        .read_to_end(&mut b)
        .await
        .map_err(|_| "dictation-engine-failed")?;
    if b.len() > limit {
        return Err("dictation-engine-output-limit");
    }
    Ok(b)
}

fn failure(status: std::process::ExitStatus, stderr: &[u8], catalog: bool) -> &'static str {
    let diagnostic = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    if [
        "cannot open display",
        "failed to initialize gtk",
        "failed to init gtk",
        "could not connect to display",
        "gtk initialization failed",
    ]
    .iter()
    .any(|s| diagnostic.contains(s))
    {
        "dictation-display"
    } else if [
        "shared libraries",
        "library not loaded",
        "libfuse",
        "requires fuse",
        "error loading shared library",
    ]
    .iter()
    .any(|s| diagnostic.contains(s))
        || status.code() == Some(127)
    {
        "dictation-dependencies"
    } else if status.code().is_none() {
        "dictation-engine-signal"
    } else if status.code() == Some(2) {
        if catalog
            || [
                "usage:",
                "unexpected argument",
                "unknown option",
                "unrecognized option",
                "unknown argument",
                "invalid option",
            ]
            .iter()
            .any(|phrase| diagnostic.contains(phrase))
        {
            "dictation-incompatible"
        } else {
            "dictation-model-missing"
        }
    } else {
        "dictation-engine-failed"
    }
}

pub(super) async fn run(
    app: &App,
    tool: &discovery::Tool,
    args: &[&str],
    cancel: &mut watch::Receiver<bool>,
    timeout: Duration,
) -> Result<Vec<u8>> {
    let mut cmd = Command::new(&tool.path);
    cmd.args(args);
    supervise(
        app,
        tool,
        cmd,
        args.first() == Some(&"--list-models"),
        cancel,
        timeout,
    )
    .await
}

pub(super) async fn supervise(
    app: &App,
    tool: &discovery::Tool,
    mut cmd: Command,
    catalog: bool,
    cancel: &mut watch::Receiver<bool>,
    timeout: Duration,
) -> Result<Vec<u8>> {
    discovery::environment(&mut cmd);
    crate::platform::child::own(cmd.as_std_mut(), libc::SIGKILL)
        .map_err(|_| "dictation-engine-unavailable")?;
    supervised_command(
        app,
        cmd,
        Operation::Capture { catalog },
        cancel,
        timeout,
        || tool.check(),
    )
    .await
}

// Setup helpers must not acquire a controlling terminal for interactive prompts.
pub(super) async fn setup_command(
    app: &App,
    mut cmd: Command,
    cancel: &mut watch::Receiver<bool>,
    timeout: Duration,
    check: impl FnOnce() -> Result<()>,
) -> Result<()> {
    use crate::platform::child::{SessionOrder, own_session};
    own_session(
        cmd.as_std_mut(),
        libc::SIGKILL,
        SessionOrder::BeforeDeathSignal,
    )
    .map_err(|_| "dictation-engine-unavailable")?;
    supervised_command(app, cmd, Operation::Setup, cancel, timeout, check)
        .await
        .map(|_| ())
}

enum Operation {
    Capture { catalog: bool },
    Setup,
}

async fn supervised_command(
    app: &App,
    mut cmd: Command,
    operation: Operation,
    cancel: &mut watch::Receiver<bool>,
    timeout: Duration,
    check: impl FnOnce() -> Result<()>,
) -> Result<Vec<u8>> {
    admitted(app)?;
    if *cancel.borrow() {
        return Err("dictation-cancelled");
    }
    let output = match operation {
        Operation::Capture { .. } => Stdio::piped,
        Operation::Setup => Stdio::null,
    };
    cmd.stdin(Stdio::null())
        .stdout(output())
        .stderr(output())
        .kill_on_drop(true);
    check()?;
    admitted(app)?;
    if *cancel.borrow() {
        return Err("dictation-cancelled");
    }
    let mut child =
        crate::platform::child::spawn_async(&mut cmd).map_err(|e| match e.raw_os_error() {
            Some(libc::ENOEXEC) => "dictation-incompatible",
            Some(libc::ENOENT) => "dictation-dependencies",
            Some(libc::EACCES | libc::EPERM) => "dictation-invalid",
            _ => "dictation-engine-unavailable",
        })?;
    let pid = child.id().ok_or("dictation-engine-unavailable")?;
    let execute = async {
        let Operation::Capture { catalog } = operation else {
            return match child.wait().await {
                Ok(status) if status.success() => Ok(Vec::new()),
                _ => Err("dictation-engine-failed"),
            };
        };
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let (out, err, status) = tokio::try_join!(
            bounded(stdout, 1024 * 1024),
            bounded(stderr, 128 * 1024),
            async { child.wait().await.map_err(|_| "dictation-engine-failed") }
        )?;
        if !status.success() {
            return Err(failure(status, &err, catalog));
        }
        Ok(out)
    };
    let result = tokio::select! {
        biased;
        _=cancel.changed()=>Err("dictation-cancelled"),
        code=stopping(app)=>Err(code),
        r=tokio::time::timeout(timeout,execute)=>r.unwrap_or(Err("dictation-timeout")),
    };
    let mut settled = false;
    // Give setup helpers and their descendants time to unwind before escalation.
    if matches!(operation, Operation::Setup)
        && result.is_err()
        && unsafe { libc::kill(-(pid as i32), libc::SIGTERM) } == 0
    {
        settled = tokio::time::timeout(Duration::from_secs(2), async {
            let _ = child.wait().await;
            while !crate::platform::child::group_absent(pid as i32).unwrap_or(false) {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .is_ok();
    }
    // Release neither the caller's lease nor transient audio until every descendant settles.
    if !settled {
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
    }
    #[cfg(test)]
    if let Some(service) = app.dictation.get() {
        let gate = service.cleanup_gate.lock().unwrap().take();
        if let Some((reached, resume)) = gate {
            reached.notify_one();
            resume.notified().await;
        }
    }
    // reap_group already bounds group polling. Keep unresolved groups tracked
    // by the platform lifeline and never report success on uncertain cleanup.
    tokio::time::timeout(Duration::from_secs(2), child.wait())
        .await
        .map_err(|_| "dictation-timeout")?
        .map_err(|_| "dictation-engine-failed")?;
    crate::native::reap_group(pid)
        .await
        .map_err(|_| "dictation-engine-failed")?;
    result
}
