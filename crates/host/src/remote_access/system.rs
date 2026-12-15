use std::{
    ffi::{OsStr, OsString},
    future::Future,
    io,
    path::{Path, PathBuf},
    pin::Pin,
    process::Stdio,
    time::{Duration, Instant},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::Value;
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
    sync::{oneshot, watch},
    time::timeout,
};

pub(super) type Effect<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub(super) type Outcome<T> = std::result::Result<T, Fault>;

const DEADLINE: Duration = Duration::from_secs(5);
// A cold PowerShell invocation compiles the watchdog before it can start Serve.
pub(super) const WINDOWS_FOREGROUND_STARTUP: Duration = Duration::from_secs(15);
const STATUS_LIMIT: usize = 256 * 1024;
const STDERR_LIMIT: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Fault {
    Daemon,
    Interop,
    Operator,
    Conflict,
    Unsupported,
    Unknown,
    Unreaped,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ClientOs {
    Linux,
    Macos,
    Wsl,
    Windows,
}

impl ClientOs {
    pub fn label(self) -> &'static str {
        match self {
            Self::Linux => "Linux",
            Self::Macos => "macOS",
            Self::Wsl => "WSL",
            Self::Windows => "Windows",
        }
    }

    pub fn backend(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::Macos => "macos",
            Self::Wsl => "wsl",
            Self::Windows => "windows",
        }
    }

    pub fn cli(self) -> &'static str {
        if self == Self::Windows {
            "tailscale.exe"
        } else {
            "tailscale"
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Client {
    pub os: ClientOs,
    pub path: PathBuf,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum ServiceManager {
    Systemd,
    Launchd,
    #[default]
    Unknown,
}

#[derive(Default)]
pub(super) struct PlatformAndClients {
    pub wsl: bool,
    pub service_manager: ServiceManager,
    pub windows_uninspectable: bool,
    pub local_uninspectable: bool,
    pub windows: Option<Client>,
    pub local: Option<Client>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(super) struct NodeStatus {
    pub backend_state: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub have_node_key: bool,
    #[serde(rename = "AuthURL", default)]
    pub auth_url: String,
    #[serde(rename = "Self")]
    pub own_node: Option<Node>,
    pub current_tailnet: Option<Tailnet>,
    #[serde(default, deserialize_with = "null_list")]
    pub cert_domains: Vec<String>,
}

fn null_list<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    Ok(Option::deserialize(d)?.unwrap_or_default())
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(super) struct Node {
    #[serde(rename = "ID", default)]
    pub id: String,
    #[serde(rename = "DNSName", default)]
    pub dns_name: String,
    #[serde(default)]
    pub host_name: String,
}

#[derive(Deserialize)]
pub(super) struct Tailnet {
    #[serde(rename = "MagicDNSEnabled")]
    pub magic_dns_enabled: bool,
    #[serde(rename = "MagicDNSSuffix")]
    pub magic_dns_suffix: String,
}

#[derive(Clone)]
pub(super) struct ServeConfig(pub Value);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum LeaseState {
    Starting,
    Running,
    Stopping,
    Exited(Outcome<()>),
}

pub(super) struct OwnedServeLease {
    stop: Option<oneshot::Sender<()>>,
    pub state: watch::Receiver<LeaseState>,
}

impl OwnedServeLease {
    pub fn new(stop: oneshot::Sender<()>, state: watch::Receiver<LeaseState>) -> Self {
        Self {
            stop: Some(stop),
            state,
        }
    }

    pub fn state(&self) -> LeaseState {
        *self.state.borrow()
    }

    pub fn running(&self) -> bool {
        self.state.has_changed().is_ok() && self.state() == LeaseState::Running
    }

    fn request_stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ProbeResult {
    Proof,
    Unreachable,
}

pub(super) trait RemoteSystem: Send + Sync {
    fn discover(&self) -> Effect<'_, PlatformAndClients>;
    fn status<'a>(&'a self, client: &'a Client) -> Effect<'a, Outcome<NodeStatus>>;
    fn client_version<'a>(&'a self, client: &'a Client) -> Effect<'a, Outcome<String>>;
    fn serve_status<'a>(&'a self, client: &'a Client) -> Effect<'a, Outcome<ServeConfig>>;
    fn start_foreground<'a>(
        &'a self,
        client: &'a Client,
        public_port: u16,
        loopback_port: u16,
    ) -> Effect<'a, Outcome<OwnedServeLease>>;
    fn stop_owned<'a>(&'a self, lease: &'a mut OwnedServeLease) -> Effect<'a, Outcome<()>>;
    fn probe<'a>(
        &'a self,
        os: ClientOs,
        url: &'a str,
        expected_proof: &'a str,
    ) -> Effect<'a, ProbeResult>;
    fn now(&self) -> u64;
    fn monotonic(&self) -> Instant;
    fn secret(&self) -> String;
    fn sleep(&self, duration: Duration) -> Effect<'_, ()>;
}

pub(super) struct System {
    http: Option<reqwest::Client>,
}

impl System {
    pub fn new() -> Self {
        Self {
            http: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(DEADLINE)
                .build()
                .ok(),
        }
    }
}

fn resolve(name: &str, fallback: &[&str]) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH").unwrap_or_default();
    resolve_in(&paths, name, fallback, |path| path.is_file())
}

fn resolve_in(
    paths: &OsStr,
    name: &str,
    fallback: &[&str],
    mut is_file: impl FnMut(&Path) -> bool,
) -> Option<PathBuf> {
    std::env::split_paths(paths)
        .filter(|path| path.is_absolute())
        .map(|path| path.join(name))
        .chain(fallback.iter().map(PathBuf::from))
        .find(|path| is_file(path))
}

fn windows_tool(name: &str) -> Option<PathBuf> {
    let system = format!("/mnt/c/Windows/System32/{name}");
    resolve(name, &[&system])
}

fn command(path: &Path) -> Command {
    let mut cmd = Command::new(path);
    cmd.kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

async fn bounded(reader: impl AsyncRead + Unpin, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() > limit {
        return Err(io::Error::other("output exceeded limit"));
    }
    Ok(bytes)
}

fn classify(stderr: &[u8]) -> Fault {
    let text = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    if text.contains("config file is locked") || text.contains("unknown flag") {
        Fault::Unsupported
    } else if text.contains("exec format error") || text.contains("interop is disabled") {
        Fault::Interop
    } else if text.contains("listener already exists")
        || text.contains("already serving")
        || text.contains("foreground already exists")
        || text.contains("background configuration already exists")
        || text.contains("another client is changing the serve config")
        || text.contains("precondition failed")
    {
        Fault::Conflict
    } else if text.contains("permission denied")
        || text.contains("access is denied")
        || text.contains("access denied")
        || text.contains("not allowed to change")
        || text.contains("not an operator")
        || text.contains("serve config denied")
    {
        Fault::Operator
    } else if text.contains("failed to connect to local tailscaled")
        || text.contains("failed to connect to local tailscale")
        || text.contains("tailscale service is not running")
    {
        Fault::Daemon
    } else {
        Fault::Unknown
    }
}

fn spawn_fault(err: io::Error, os: ClientOs) -> Fault {
    if os == ClientOs::Windows
        && matches!(
            err.raw_os_error(),
            Some(libc::ENOEXEC | libc::ENOENT | libc::EIO)
        )
    {
        Fault::Interop
    } else {
        Fault::Unknown
    }
}

async fn capture(
    path: &Path,
    args: &[impl AsRef<OsStr>],
    limit: usize,
    os: ClientOs,
) -> Outcome<Vec<u8>> {
    let mut child = command(path)
        .args(args)
        .spawn()
        .map_err(|err| spawn_fault(err, os))?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let (stdout, stderr, status) = timeout(DEADLINE, async {
        tokio::try_join!(
            bounded(stdout, limit),
            bounded(stderr, STDERR_LIMIT),
            child.wait()
        )
    })
    .await
    .map_err(|_| Fault::Unknown)?
    .map_err(|_| Fault::Unknown)?;
    if status.success() {
        Ok(stdout)
    } else {
        Err(classify(&stderr))
    }
}

#[cfg(target_os = "linux")]
fn windows_text(bytes: &[u8]) -> String {
    if bytes.contains(&0) {
        let chars: Vec<_> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&chars).replace('\0', "")
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

#[cfg(target_os = "linux")]
async fn windows_tailscale(where_exe: &Path) -> Outcome<Option<PathBuf>> {
    if let Some(path) = resolve(
        "tailscale.exe",
        &["/mnt/c/Program Files/Tailscale/tailscale.exe"],
    ) {
        return Ok(Some(path));
    }
    let bytes = match capture(where_exe, &["tailscale.exe"], 8192, ClientOs::Windows).await {
        Ok(bytes) => bytes,
        // where.exe also exits 1 when the requested executable is absent.
        Err(Fault::Unknown) => {
            capture(where_exe, &["where.exe"], 8192, ClientOs::Windows).await?;
            return Ok(None);
        }
        Err(err) => return Err(err),
    };
    let Some(wslpath) = resolve("wslpath", &["/usr/bin/wslpath"]) else {
        return Err(Fault::Interop);
    };
    for line in windows_text(&bytes).lines() {
        let converted = capture(&wslpath, &["-u", line.trim()], 4096, ClientOs::Wsl).await?;
        let path = PathBuf::from(
            std::str::from_utf8(&converted)
                .map_err(|_| Fault::Interop)?
                .trim(),
        );
        if path.is_absolute() && path.is_file() {
            return Ok(Some(path));
        }
    }
    Err(Fault::Interop)
}

pub(super) const MACOS_APP_CLI: &str = "/Applications/Tailscale.app/Contents/MacOS/Tailscale";

// The known macOS wrapper runs the CLI without exec. Supervise the CLI itself
// so SIGINT reaches the foreground Serve owner when Deck shuts down.
#[cfg(any(target_os = "macos", test))]
fn macos_app_wrapper(path: &Path, app: &Path) -> io::Result<bool> {
    use std::io::Read;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    const SCRIPT: &[u8] =
        b"#!/bin/sh\n/Applications/Tailscale.app/Contents/MacOS/tailscale \"$@\"\n";
    let executable = |m: &std::fs::Metadata| m.is_file() && m.permissions().mode() & 0o111 != 0;
    let metadata = path.symlink_metadata()?;
    if !executable(&metadata) || metadata.len() != SCRIPT.len() as u64 {
        return Ok(false);
    }
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !executable(&file.metadata()?) {
        return Ok(false);
    }
    let mut bytes = [0; SCRIPT.len()];
    file.read_exact(&mut bytes)?;
    Ok(bytes == SCRIPT
        && file.metadata()?.len() == SCRIPT.len() as u64
        && executable(&app.symlink_metadata()?))
}

#[cfg(any(target_os = "macos", test))]
fn discover_macos(paths: &OsStr, candidates: [&str; 3]) -> PlatformAndClients {
    let [_, wrapper, app] = candidates;
    let local = resolve_in(paths, "tailscale", &candidates, Path::is_file).map(|path| Client {
        os: ClientOs::Macos,
        path: if path == Path::new(wrapper)
            && macos_app_wrapper(&path, Path::new(app)).unwrap_or(false)
        {
            PathBuf::from(app)
        } else {
            path
        },
    });
    PlatformAndClients {
        local,
        service_manager: ServiceManager::Launchd,
        ..PlatformAndClients::default()
    }
}

#[cfg(target_os = "macos")]
async fn discover() -> PlatformAndClients {
    discover_macos(
        &std::env::var_os("PATH").unwrap_or_default(),
        [
            "/opt/homebrew/bin/tailscale",
            "/usr/local/bin/tailscale",
            MACOS_APP_CLI,
        ],
    )
}

#[cfg(target_os = "linux")]
async fn discover() -> PlatformAndClients {
    let kernel = ["/proc/version", "/proc/sys/kernel/osrelease"]
        .iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    let distro = std::env::var("WSL_DISTRO_NAME").ok();
    let hinted = distro.is_some() || std::env::var_os("WSL_INTEROP").is_some();
    let mut platform = PlatformAndClients {
        wsl: hinted || kernel.contains("microsoft"),
        service_manager: if Path::new("/run/systemd/system").is_dir() {
            ServiceManager::Systemd
        } else {
            ServiceManager::Unknown
        },
        ..PlatformAndClients::default()
    };
    if platform.wsl
        && !kernel.contains("wsl2")
        && !kernel.contains("microsoft-standard")
        && let (Some(distro), Some(wsl)) = (distro, windows_tool("wsl.exe"))
        && let Ok(list) = capture(&wsl, &["--list", "--verbose"], 16_384, ClientOs::Windows).await
        && windows_text(&list).lines().any(|line| {
            let line = line.trim().trim_start_matches('*').trim();
            line.strip_prefix(&distro).is_some_and(|rest| {
                rest.starts_with(char::is_whitespace) && rest.split_whitespace().last() == Some("1")
            })
        })
    {
        // Treat WSL1 as unsupported for managed Windows interop.
        platform.windows_uninspectable = true;
        return platform;
    }
    platform.local = resolve(
        "tailscale",
        &["/usr/bin/tailscale", "/usr/local/bin/tailscale"],
    )
    .map(|path| Client {
        os: if platform.wsl {
            ClientOs::Wsl
        } else {
            ClientOs::Linux
        },
        path,
    });
    if platform.wsl {
        platform.local_uninspectable =
            platform.local.is_none() && Path::new("/run/tailscale/tailscaled.sock").exists();
        let result = match windows_tool("where.exe") {
            Some(path) => windows_tailscale(&path).await,
            None => Ok(resolve(
                "tailscale.exe",
                &["/mnt/c/Program Files/Tailscale/tailscale.exe"],
            )),
        };
        match result {
            Ok(Some(path)) => {
                platform.windows = Some(Client {
                    os: ClientOs::Windows,
                    path,
                })
            }
            Ok(None) => platform.windows_uninspectable = windows_tool("where.exe").is_none(),
            Err(_) => platform.windows_uninspectable = true,
        }
    }
    platform
}

fn windows_powershell() -> Option<PathBuf> {
    resolve(
        "powershell.exe",
        &["/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe"],
    )
}

// The Windows-side watchdog owns the Process handle, watches Deck's pipe for
// EOF, and acknowledges only after the Windows process itself has exited.
const WATCHDOG: &str = r#"
using System;
using System.Diagnostics;
using System.IO;
using System.Threading;
public static class DeckServe {
    static Thread Pump(Stream from, Stream to) {
        var thread = new Thread(() => {
            try { from.CopyTo(to, 4096); to.Flush(); }
            catch (IOException) { }
        });
        thread.IsBackground = true;
        thread.Start();
        return thread;
    }

    public static int Run(string exe, string args) {
        var info = new ProcessStartInfo(exe, args);
        info.UseShellExecute = false;
        info.CreateNoWindow = true;
        info.RedirectStandardInput = true;
        info.RedirectStandardOutput = true;
        info.RedirectStandardError = true;
        var p = new Process();
        p.StartInfo = info;
        try {
            if (!p.Start()) throw new InvalidOperationException();
        } catch {
            Console.WriteLine("DECK2-WINDOWS-NOT-STARTED");
            return 1;
        }
        p.StandardInput.Close();
        var output = Pump(p.StandardOutput.BaseStream, Console.OpenStandardOutput());
        var errors = Pump(p.StandardError.BaseStream, Console.OpenStandardError());
        var control = new Thread(() => {
            try { using (var stdin = Console.OpenStandardInput()) { while (stdin.ReadByte() >= 0) {} } }
            catch { }
            try { if (!p.HasExited) p.Kill(); }
            catch (InvalidOperationException) { }
            catch (System.ComponentModel.Win32Exception) { }
        });
        control.IsBackground = true;
        control.Start();
        p.WaitForExit();
        output.Join();
        errors.Join();
        Console.WriteLine("DECK2-WINDOWS-EXIT");
        return p.ExitCode;
    }
}
"#;

async fn drain_foreground(
    mut stdout: impl AsyncRead + Unpin,
    state: watch::Sender<LeaseState>,
) -> io::Result<(bool, bool)> {
    const READY: &[u8] = b"Press Ctrl+C to exit.";
    const END: &[u8] = b"DECK2-WINDOWS-EXIT";
    const NOT_STARTED: &[u8] = b"DECK2-WINDOWS-NOT-STARTED";
    let mut ack = false;
    let mut failed = false;
    let mut line = Vec::new();
    let mut chunk = [0; 1024];
    loop {
        let n = stdout.read(&mut chunk).await?;
        if n == 0 {
            return Ok((ack, failed));
        }
        for &byte in &chunk[..n] {
            if byte == b'\n' {
                let text = line.strip_suffix(b"\r").unwrap_or(&line);
                if text == READY {
                    state.send_if_modified(|value| {
                        if *value != LeaseState::Starting {
                            return false;
                        }
                        *value = LeaseState::Running;
                        true
                    });
                }
                ack |= text == END;
                failed |= text == NOT_STARTED;
                line.clear();
            } else if line.len() <= 128 {
                line.push(byte);
            }
        }
    }
}

async fn drain_errors(mut stderr: impl AsyncRead + Unpin) -> Vec<u8> {
    let mut prefix = Vec::new();
    let mut chunk = [0; 1024];
    while let Ok(n @ 1..) = stderr.read(&mut chunk).await {
        let used = n.min(STDERR_LIMIT - prefix.len());
        prefix.extend_from_slice(&chunk[..used]);
    }
    prefix
}

async fn supervise(
    mut child: Child,
    windows: bool,
    mut stop: oneshot::Receiver<()>,
    state: watch::Sender<LeaseState>,
) {
    let mut control = child.stdin.take();
    let stdout = tokio::spawn(drain_foreground(
        child.stdout.take().unwrap(),
        state.clone(),
    ));
    let stderr = tokio::spawn(drain_errors(child.stderr.take().unwrap()));
    let (exit, stopped) = tokio::select! {
        result = child.wait() => (result, false),
        _ = &mut stop => {
            drop(control.take());
            state.send_replace(LeaseState::Stopping);
            let result = if windows {
                child.wait().await
            } else {
                if let Some(pid) = child.id().and_then(|id| libc::pid_t::try_from(id).ok()) {
                    // The child is still ours and has not been reaped.
                    unsafe { libc::kill(pid, libc::SIGINT); }
                }
                match timeout(Duration::from_secs(2), child.wait()).await {
                    Ok(exit) => exit,
                    Err(_) => {
                        let _ = child.start_kill();
                        child.wait().await
                    }
                }
            };
            (result, true)
        }
    };
    state.send_replace(LeaseState::Stopping);
    let (ack, failed) = stdout.await.ok().and_then(Result::ok).unwrap_or_default();
    let error = stderr.await.unwrap_or_default();
    let result = if exit.is_err() || windows && !ack && !failed {
        Err(Fault::Unreaped)
    } else if failed {
        Err(Fault::Interop)
    } else if stopped || exit.is_ok_and(|status| status.success()) {
        Ok(())
    } else {
        Err(classify(&error))
    };
    state.send_replace(LeaseState::Exited(result));
}

async fn foreground(client: &Client, port: u16, loopback_port: u16) -> Outcome<OwnedServeLease> {
    let args = [
        format!("--https={port}"),
        "--set-path=/".into(),
        format!("http://127.0.0.1:{loopback_port}"),
    ];
    let windows = client.os == ClientOs::Windows;
    let mut cmd = if windows {
        let windows_path = windows_path(&client.path).await?;
        let script = format!(
            "try {{\nAdd-Type -TypeDefinition @'\n{WATCHDOG}\n'@ -ErrorAction Stop\n}} catch {{ [Console]::WriteLine('DECK2-WINDOWS-NOT-STARTED'); exit 1 }}\nexit ([DeckServe]::Run('{}', 'serve {}'))",
            windows_path.replace('\'', "''"),
            args.join(" ")
        );
        let encoded = STANDARD.encode(
            script
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>(),
        );
        let mut cmd = command(&windows_powershell().ok_or(Fault::Interop)?);
        cmd.args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded])
            .stdin(Stdio::piped())
            .kill_on_drop(false);
        cmd
    } else {
        let mut cmd = command(&client.path);
        cmd.arg("serve").args(args);
        cmd
    };
    let child = cmd.spawn().map_err(|err| spawn_fault(err, client.os))?;
    let (stop, request) = oneshot::channel();
    let (state, status) = watch::channel(LeaseState::Starting);
    tokio::spawn(supervise(child, windows, request, state));
    Ok(OwnedServeLease::new(stop, status))
}

async fn windows_path(path: &Path) -> Outcome<String> {
    let wslpath = resolve("wslpath", &["/usr/bin/wslpath"]).ok_or(Fault::Interop)?;
    let args = [OsStr::new("-w"), path.as_os_str()];
    let raw = capture(&wslpath, &args, 8192, ClientOs::Wsl)
        .await
        .map_err(|_| Fault::Interop)?;
    let windows_path = std::str::from_utf8(&raw)
        .map_err(|_| Fault::Interop)?
        .trim_end_matches(['\r', '\n']);
    let bytes = windows_path.as_bytes();
    if bytes.len() < 4
        || !bytes[0].is_ascii_alphabetic()
        || &bytes[1..3] != b":\\"
        || windows_path.chars().any(char::is_control)
    {
        return Err(Fault::Interop);
    }
    Ok(windows_path.to_owned())
}

impl RemoteSystem for System {
    fn discover(&self) -> Effect<'_, PlatformAndClients> {
        Box::pin(discover())
    }

    fn status<'a>(&'a self, client: &'a Client) -> Effect<'a, Outcome<NodeStatus>> {
        Box::pin(async move {
            let raw = capture(
                &client.path,
                &["status", "--json", "--peers=false"],
                STATUS_LIMIT,
                client.os,
            )
            .await?;
            serde_json::from_slice(&raw).map_err(|_| Fault::Unsupported)
        })
    }

    fn client_version<'a>(&'a self, client: &'a Client) -> Effect<'a, Outcome<String>> {
        Box::pin(async move {
            let raw = capture(&client.path, &["version"], 4096, client.os).await?;
            let raw = std::str::from_utf8(&raw).map_err(|_| Fault::Unsupported)?;
            raw.lines()
                .next()
                .map(str::to_owned)
                .ok_or(Fault::Unsupported)
        })
    }

    fn serve_status<'a>(&'a self, client: &'a Client) -> Effect<'a, Outcome<ServeConfig>> {
        Box::pin(async move {
            let raw = capture(
                &client.path,
                &["serve", "status", "--json"],
                STATUS_LIMIT,
                client.os,
            )
            .await?;
            serde_json::from_slice(&raw)
                .map(ServeConfig)
                .map_err(|_| Fault::Unsupported)
        })
    }

    fn start_foreground<'a>(
        &'a self,
        client: &'a Client,
        port: u16,
        loopback_port: u16,
    ) -> Effect<'a, Outcome<OwnedServeLease>> {
        Box::pin(foreground(client, port, loopback_port))
    }

    fn stop_owned<'a>(&'a self, lease: &'a mut OwnedServeLease) -> Effect<'a, Outcome<()>> {
        Box::pin(async move {
            lease.request_stop();
            let exit = timeout(
                DEADLINE,
                lease
                    .state
                    .wait_for(|state| matches!(state, LeaseState::Exited(_))),
            )
            .await
            .map_err(|_| Fault::Unknown)?
            .map_err(|_| Fault::Unknown)?;
            match *exit {
                LeaseState::Exited(result) if result != Err(Fault::Unreaped) => Ok(()),
                _ => Err(Fault::Unknown),
            }
        })
    }

    fn probe<'a>(
        &'a self,
        os: ClientOs,
        url: &'a str,
        expected_proof: &'a str,
    ) -> Effect<'a, ProbeResult> {
        Box::pin(async move {
            let success = if os == ClientOs::Windows {
                let Some(path) = windows_tool("curl.exe") else {
                    return ProbeResult::Unreachable;
                };
                let args: Vec<OsString> = [
                    "-q",
                    "--silent",
                    "--show-error",
                    "--fail",
                    "--noproxy",
                    "*",
                    "--max-time",
                    "4",
                    "--max-redirs",
                    "0",
                    "--max-filesize",
                    "128",
                    "--write-out",
                    "\n%{http_code}",
                    "--",
                    url,
                ]
                .into_iter()
                .map(OsString::from)
                .collect();
                capture(&path, &args, 128, os).await.is_ok_and(|bytes| {
                    bytes.strip_suffix(b"\n200") == Some(expected_proof.as_bytes())
                })
            } else {
                let Some(http) = &self.http else {
                    return ProbeResult::Unreachable;
                };
                native_probe(http, url, expected_proof).await
            };
            if success {
                ProbeResult::Proof
            } else {
                ProbeResult::Unreachable
            }
        })
    }

    fn now(&self) -> u64 {
        crate::now()
    }
    fn monotonic(&self) -> Instant {
        Instant::now()
    }
    fn secret(&self) -> String {
        crate::web_identity::token()
    }
    fn sleep(&self, duration: Duration) -> Effect<'_, ()> {
        Box::pin(tokio::time::sleep(duration))
    }
}

async fn native_probe(client: &reqwest::Client, url: &str, proof: &str) -> bool {
    let Ok(mut response) = client.get(url).send().await else {
        return false;
    };
    if response.status() != reqwest::StatusCode::OK {
        return false;
    }
    let mut result = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) if chunk.len() <= proof.len().saturating_sub(result.len()) => {
                result.extend_from_slice(&chunk);
            }
            Ok(None) => return result == proof.as_bytes(),
            _ => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn macos_discovery_prefers_path_then_homebrew_then_the_app() {
        let temp = tempfile::tempdir().unwrap();
        let paths = [
            "custom/tailscale",
            "brew/tailscale",
            "local/tailscale",
            "app/Tailscale",
        ]
        .map(|name| temp.path().join(name));
        for path in &paths {
            std::fs::create_dir(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"binary").unwrap();
        }
        let candidates = paths.each_ref().map(|p| p.to_str().unwrap());
        for first in 0..=candidates.len() {
            if first > 0 {
                std::fs::remove_file(&paths[first - 1]).unwrap();
            }
            let platform = discover_macos(
                paths[0].parent().unwrap().as_os_str(),
                [candidates[1], candidates[2], candidates[3]],
            );
            assert_eq!(platform.service_manager, ServiceManager::Launchd);
            assert_eq!(
                platform.local,
                candidates.get(first).map(|path| Client {
                    os: ClientOs::Macos,
                    path: PathBuf::from(path),
                }),
            );
        }
        assert_eq!(ClientOs::Macos.backend(), "macos");
    }

    #[tokio::test]
    async fn macos_wrapper_discovery_supervises_the_app_across_restarts() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let wrapper = dir.join("tailscale");
        let app = dir.join("bundled-cli");
        let discover = || {
            discover_macos(
                dir.as_os_str(),
                ["/missing", wrapper.to_str().unwrap(), app.to_str().unwrap()],
            )
            .local
            .unwrap()
        };
        let executable = |path: &Path| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap()
        };
        let script = "#!/bin/sh\n/Applications/Tailscale.app/Contents/MacOS/tailscale \"$@\"\n";
        std::fs::write(&wrapper, script).unwrap();
        executable(&wrapper);
        assert_eq!(discover().path, wrapper);
        std::fs::write(
            &app,
            r#"#!/bin/sh
cd "${0%/*}" || exit 1
mkdir active || exit 2
trap 'rmdir active; echo stopped >> stops; exit 0' INT
echo 'Press Ctrl+C to exit.'
for i in 1 2 3 4 5; do sleep 0.2; done
"#,
        )
        .unwrap();
        assert_eq!(discover().path, wrapper);
        executable(&app);
        for other in [
            format!("{script}# extra"),
            script.replace("$@", "$*"),
            "x".repeat(65536),
        ] {
            std::fs::write(&wrapper, other).unwrap();
            assert_eq!(discover().path, wrapper);
        }
        std::fs::write(&wrapper, script).unwrap();
        let custom = dir.join("custom");
        std::fs::create_dir(&custom).unwrap();
        let other = custom.join("tailscale");
        std::fs::rename(&wrapper, &other).unwrap();
        std::os::unix::fs::symlink(&other, &wrapper).unwrap();
        assert_eq!(discover().path, wrapper);
        std::fs::remove_file(&wrapper).unwrap();
        std::fs::copy(&other, &wrapper).unwrap();
        let selected = discover_macos(
            custom.as_os_str(),
            ["/missing", wrapper.to_str().unwrap(), app.to_str().unwrap()],
        );
        assert_eq!(selected.local.unwrap().path, other);
        let system = System::new();
        for count in 1..=2 {
            let client = discover();
            assert_eq!(client.path, app);
            let mut lease = system.start_foreground(&client, 8443, 12345).await.unwrap();
            timeout(
                DEADLINE,
                lease.state.wait_for(|state| *state != LeaseState::Starting),
            )
            .await
            .unwrap()
            .unwrap();
            assert!(lease.running());
            system.stop_owned(&mut lease).await.unwrap();
            assert_eq!(lease.state(), LeaseState::Exited(Ok(())));
            assert!(!dir.join("active").exists());
            assert_eq!(
                std::fs::read_to_string(dir.join("stops"))
                    .unwrap()
                    .lines()
                    .count(),
                count
            );
        }
    }

    #[tokio::test]
    async fn production_supervisor_runs_typed_foreground_command_and_reaps_owned_child() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("tailscale");
        std::fs::write(
            &path,
            "#!/bin/sh\n[ \"$#\" -eq 4 ] && [ \"$1\" = serve ] && [ \"$2\" = --https=8443 ] && [ \"$3\" = --set-path=/ ] && [ \"$4\" = http://127.0.0.1:12345 ] || exit 2\nprintf '%s\\n' 'Press Ctrl+C to exit.'\nexec /bin/sleep 30\n",
        ).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let client = Client {
            os: ClientOs::Linux,
            path,
        };
        let system = System::new();
        let mut lease = system.start_foreground(&client, 8443, 12345).await.unwrap();
        let seen = timeout(
            DEADLINE,
            lease.state.wait_for(|state| *state != LeaseState::Starting),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(*seen, LeaseState::Running);
        drop(seen);
        system.stop_owned(&mut lease).await.unwrap();
        assert_eq!(lease.state(), LeaseState::Exited(Ok(())));
    }
}
