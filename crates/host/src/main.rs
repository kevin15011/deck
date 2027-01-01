mod registration;
mod managed;
mod transaction;
mod activation;
mod update_supervisor;

use clap::{Parser, Subcommand};
use deck2::{
    Store, launcher, native,
    server::{self, App},
};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::PathBuf,
};
#[derive(Parser)]
#[command(
    name = "deck",
    version,
    about = "Deck local workspace and canonical development team. Native authentication/cache remain runner-owned."
)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}
#[derive(Subcommand)]
enum Cmd {
    /// Manage startup at the next user login without stopping the current host.
    Autostart {
        #[arg(value_enum, default_value="status")]
        action: registration::Action,
        /// Select the state directory on first enrollment.
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
    /// Remove the registered user installation after stopping Deck. Keeps data.
    Uninstall,
    #[command(hide = true)]
    InstallVerified {
        #[arg(long)]
        no_autostart: bool,
    },
    #[command(hide = true)]
    ManagedHost {
        #[arg(long)]
        state_dir: PathBuf,
    },
    #[command(hide = true)]
    ManagedProtocol,
    /// Print immutable build identity as JSON.
    BuildInfo,
    #[command(hide = true)]
    CodebaseBridge,
    #[command(hide = true)]
    CbmSupervisor {
        #[arg(long)]
        store: PathBuf,
        #[arg(long)]
        service: String,
        #[arg(long,hide=true,value_parser=["intent","draining","prepared","migrated","restored-cache","candidate-selected","recovered","diagnostics"])]
        verification_pause_after: Option<String>,
    },
    /// Start the local host in the background.
    Serve {
        /// Keep the host attached to this terminal.
        #[arg(long)]
        foreground: bool,
        #[arg(long, hide = true, requires = "foreground")]
        managed_fd: Option<i32>,
        #[arg(long, hide = true)]
        background_child: bool,
        #[arg(long, hide = true)]
        restart_child: bool,
        #[arg(long, hide = true, requires = "foreground", conflicts_with_all = ["background_child", "restart_child", "verification_cbm_claims"])]
        activation_stdio: bool,
        #[arg(long, hide = true, requires = "activation_stdio")]
        update_activation: bool,
        #[arg(long)]
        project: Option<PathBuf>,
        #[arg(long)]
        state_dir: Option<PathBuf>,
        /// Enable DECK_FORGE_BIN for local development with a separate private Forge directory.
        #[arg(long)]
        forge_dev_state_dir: Option<PathBuf>,
        #[arg(long, default_value = "codex")]
        codex: PathBuf,
        #[arg(long)]
        no_open: bool,
        #[arg(long)]
        opencode: Option<PathBuf>,
        /// Compatibility option for legacy scoped read-only investigation. Canonical team roles use session assignments.
        #[arg(long, requires = "project", conflicts_with_all = ["opencode", "investigator_model"])]
        investigator_codex: bool,
        /// Private shared Deck-owned helper store, independent of project state.
        #[arg(long)]
        artifact_store: Option<PathBuf>,
        /// Compatibility flag directing users to explicit Deck 1 migration.
        #[arg(long)]
        history_root: Option<PathBuf>,
        /// Compatibility flag. Deck 2 always starts standalone.
        #[arg(long)]
        no_history: bool,
        #[arg(long, requires = "project")]
        investigator_model: Option<String>,
        #[arg(long, hide = true)]
        verification_cbm_claims: Option<PathBuf>,
    },
    /// Ask the running host to shut down gracefully.
    Stop {
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
    /// Manage Deck 2 browser devices through this host’s private launcher.
    Web {
        #[arg(long)] state_dir: Option<PathBuf>,
        #[command(subcommand)] command: WebCommand,
    },
    /// Inspect or refresh the project skill registry for one active runner.
    SkillRegistry {
        #[arg(value_enum)] operation: deck2::skill_registry::Operation,
        #[arg(long)] runner: String,
        #[arg(long, default_value = ".")] root: PathBuf,
        #[arg(long)] json: bool,
    },
    /// Open the current host with a fresh, one-use browser capability.
    Open {
        #[arg(long)]
        state_dir: Option<PathBuf>,
        /// Print a one-use private launch URL instead of using the desktop opener.
        #[arg(long)]
        print_url: bool,
    },
    /// Show launcher address without exposing credentials.
    Status {
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
    /// After inspecting native processes, acknowledge they are stopped. Never replay.
    Recover {
        #[arg(long)]
        state_dir: Option<PathBuf>,
        #[arg(long)]
        confirm_native_stopped: bool,
    },
}
#[derive(Subcommand)]
enum WebCommand {
    Devices,
    Pair,
    Revoke { device_id: String },
}
#[derive(Serialize, Deserialize)]
struct Launch {
    host: String,
    admin: String,
    project: String,
}
fn default_state() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state")
        })
        .join("deck2")
}
fn directory(path: Option<PathBuf>) -> Result<PathBuf, String> {
    let p = path.unwrap_or_else(default_state);
    if !p.exists() {
        fs::create_dir_all(&p).map_err(|_| "Cannot create state directory")?;
        fs::set_permissions(&p, fs::Permissions::from_mode(0o700))
            .map_err(|_| "Cannot protect state directory")?;
    }
    let m = fs::symlink_metadata(&p).map_err(|_| "Cannot inspect state directory")?;
    if !m.is_dir() || m.permissions().mode() & 0o077 != 0 {
        return Err("State directory must be a private directory (chmod 700); refusing shared or symlink state".into());
    }
    fs::canonicalize(p).map_err(|_| "Cannot resolve state directory".into())
}
const HOST_BUSY: &str = "Deck already owns this state directory; use deck open/status";
fn lock(p: &std::path::Path) -> Result<std::fs::File, String> {
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(p.join("host.lock"))
        .map_err(|_| "Cannot open host lock")?;
    f.try_lock_exclusive().map_err(|_| HOST_BUSY)?;
    Ok(f)
}
fn read_launch(p: &std::path::Path) -> Result<Launch, String> {
    serde_json::from_slice(
        &fs::read(p.join("launcher.json"))
            .map_err(|_| "No launcher found. Start deck serve")?,
    )
    .map_err(|_| "Invalid launcher record; inspect state before restart".into())
}
fn launch_url(p: &std::path::Path) -> Result<String, String> {
    let l = read_launch(p)?;
    if !l.host.starts_with("127.0.0.1:") {
        return Err("Invalid launcher address".into());
    }
    let mut stream = std::net::TcpStream::connect(&l.host).map_err(
        |_| "Host is not running. Restart deck serve with the same state directory.",
    )?;
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .map_err(|_| "Launcher timeout setup failed")?;
    write!(stream,"POST /launch HTTP/1.1\r\nHost: {}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",l.host,l.admin.len(),l.admin).map_err(|_|"Launcher request failed")?;
    let mut raw = String::new();
    stream
        .take(8192)
        .read_to_string(&mut raw)
        .map_err(|_| "Launcher response failed")?;
    if !raw.starts_with("HTTP/1.1 200") {
        return Err("Launcher rejected. Restart Deck to revoke stale launch records.".into());
    }
    let body = raw
        .split_once("\r\n\r\n")
        .ok_or("Invalid launcher response")?
        .1;
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|_| "Invalid launcher response")?;
    let url = v["url"].as_str().ok_or("Missing launch link")?;
    Ok(url.to_string())
}
fn open_browser(p: &std::path::Path) -> Result<(), String> {
    let url = launch_url(p).map_err(|e| format!("{e}\n{}", launcher::guidance(p)))?;
    launcher::open(&url)
        .map_err(|e| format!("{e}. Host remains running.\n{}", launcher::guidance(p)))?;
    eprintln!("Browser opener completed; browser authentication is not yet confirmed.");
    Ok(())
}
// Keep the launch path across atomic installs, including a symlink to a versioned binary.
fn installed_executable() -> Result<PathBuf, String> {
    let running = std::env::current_exe().map_err(|e| e.to_string())?;
    let running_identity = deck2::platform::process::current_exe_metadata().map_err(|e| e.to_string())?;
    if let Some(name) = std::env::args_os().next() {
        let name = PathBuf::from(name);
        let paths: Vec<_> = if name.components().count() == 1 {
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).map(|dir| dir.join(&name)).collect()
        } else {
            vec![name]
        };
        for candidate in paths {
            if let Ok(path) = std::path::absolute(candidate)
                && fs::metadata(&path).is_ok_and(|metadata|
                    metadata.dev() == running_identity.dev() && metadata.ino() == running_identity.ino()) {
                return Ok(path);
            }
        }
    }
    Ok(running)
}
fn take_startup_stdin() -> Result<std::os::fd::OwnedFd, String> {
    use std::os::fd::{AsFd, AsRawFd};
    let fd = std::io::stdin().as_fd().try_clone_to_owned().map_err(|e| e.to_string())?;
    let null = fs::File::open("/dev/null").map_err(|e| e.to_string())?;
    if unsafe { libc::dup2(null.as_raw_fd(), 0) } < 0 {
        return Err("Cannot detach stdin".into());
    }
    Ok(fd)
}

fn start_background(state: Option<PathBuf>) -> Result<(), String> {
    use std::os::unix::{net::UnixStream, process::CommandExt};
    use std::os::fd::OwnedFd;
    use std::process::{Command, Stdio};

    let state = directory(state)?;
    let log_path = state.join("host.log");
    let log = {
        let _startup = update_supervisor::transition_lock(&state)?;
        let _host = lock(&state)?;
        deck2::storage::open_background_log(&state).map_err(|e| format!("Cannot open host log: {e}"))?
    };
    let (mut receiver, sender) = UnixStream::pair().map_err(|e| e.to_string())?;
    let mut command = Command::new(installed_executable()?);
    command.args(std::env::args_os().skip(1)).arg("--background-child")
        .stdin(Stdio::from(OwnedFd::from(sender)))
        .stdout(log.try_clone().map_err(|e| e.to_string())?).stderr(log);
    // setsid is async-signal-safe between fork and exec.
    unsafe { command.pre_exec(|| {
        if libc::setsid() < 0 { return Err(std::io::Error::last_os_error()); }
        Ok(())
    }); }
    let mut child = command.spawn().map_err(|e| format!("Cannot start host: {e}"))?;
    drop(command);
    let mut ready = [0];
    if receiver.read_exact(&mut ready).is_err() || !matches!(ready, [1] | [2]) {
        let _ = child.wait();
        return Err(format!("Host failed to start. See {}", log_path.display()));
    }
    if ready == [2] {
        let mut warning = String::new();
        receiver.read_to_string(&mut warning).map_err(|e| e.to_string())?;
        eprintln!("{warning}");
    }
    println!("Deck is running in the background. Use deck open, deck status or deck stop.");
    Ok(())
}

struct DeferredRestart {
    launcher: PathBuf,
    candidate: std::fs::File,
    args: Vec<std::ffi::OsString>,
    cookie: Vec<u8>,
    _host_lock: std::fs::File,
}

// exec keeps the host PID but closes the previous lifeline socket. Its
// keeper exits asynchronously. Only at this point, before child::init and
// the runtime, do we have no child handles whose wait status could be stolen.
#[cfg(target_os = "macos")]
fn reap_pre_restart_children() {
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(100);
    loop {
        let pid = unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) };
        if pid > 0 {
            continue;
        }
        if pid < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return;
        }
        if std::time::Instant::now() >= deadline {
            return;
        }
        // A still-running child must never block a restart indefinitely.
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

fn main() {
    #[cfg(target_os = "macos")]
    if let Err(error) = deck2::platform::process::pin_startup_exe() {
        eprintln!("deck: cannot pin the startup executable: {error}");
        std::process::exit(1);
    }
    let cli = Cli::parse();
    if let Cmd::Serve {
        managed_fd: Some(fd),
        ..
    } = &cli.command
    {
        managed::receive(*fd).unwrap_or_else(|e| {
            eprintln!("Invalid managed socket: {e}");
            std::process::exit(1)
        });
    }
    if matches!(cli.command, Cmd::ManagedProtocol) {
        return managed::protocol();
    }
    #[cfg(target_os = "macos")]
    if matches!(&cli.command, Cmd::Serve { restart_child: true, .. }) {
        reap_pre_restart_children();
    }
    if matches!(&cli.command, Cmd::Serve { history_root: Some(_), background_child: false, restart_child: false, .. }) {
        eprintln!("--history-root is no longer used by serve. Use explicit Deck 1 migration to import history when available.");
    }
    let result = if let Cmd::Serve { foreground: false, background_child: false, restart_child: false, state_dir, .. } = &cli.command {
        start_background(state_dir.clone())
    } else if let Cmd::CbmSupervisor {
        store,
        service,
        verification_pause_after,
    } = &cli.command
    {
        deck2::cbm_runtime::supervisor(store, service, verification_pause_after.as_deref())
    } else {
        if let Err(error) = deck2::platform::child::init() {
            eprintln!("deck: cannot start process lifeline: {error}");
            std::process::exit(1);
        }
        let mut deferred = None;
        let runtime = tokio::runtime::Runtime::new().expect("host runtime");
        let result = runtime.block_on(run(cli, &mut deferred));
        if let Some(DeferredRestart { launcher, candidate, args, cookie, _host_lock }) = deferred {
            // A forced shutdown can outlast the drain deadline. Drop remaining
            // worker futures so their process guards run before replacing this image.
            runtime.shutdown_timeout(std::time::Duration::from_secs(3));
            result.and_then(|_| update_supervisor::restart(&launcher, &candidate, &args, &cookie))
        } else {
            result
        }
    };
    if let Err(e) = result {
        eprintln!("deck: {e}");
        std::process::exit(1)
    }
}
async fn run(cli: Cli, deferred: &mut Option<DeferredRestart>) -> Result<(), String> {
    match cli.command {
        Cmd::CbmSupervisor { .. } | Cmd::ManagedProtocol => unreachable!(),
        Cmd::ManagedHost { state_dir } => managed::parent(&directory(Some(state_dir))?)
            .await
            .map_err(|e| e.to_string()),
        Cmd::Autostart { action, state_dir } => {
            if state_dir.is_some() && action != registration::Action::Enable {
                return Err("--state-dir applies to first enrollment with enable".into());
            }
            registration::run(registration::Operation::Setting(action, state_dir)).await
        }
        Cmd::Uninstall => registration::run(registration::Operation::Uninstall).await,
        Cmd::InstallVerified { no_autostart } => registration::run(registration::Operation::Install(no_autostart)).await,
        Cmd::BuildInfo => {
            println!("{}", serde_json::to_string(&deck2::updater::BUILD).map_err(|e| e.to_string())?);
            Ok(())
        }
        Cmd::CodebaseBridge => codebase_bridge().await,
        Cmd::Stop { state_dir } => {
            let p = directory(state_dir)?;
            let launch = read_launch(&p)?;
            let addr = launch.host.parse::<std::net::SocketAddr>().map_err(|_| "Invalid launcher address")?;
            if !addr.ip().is_loopback() { return Err("Invalid launcher address".into()); }
            let response = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(5)).build().map_err(|e| e.to_string())?
                .post(format!("http://{addr}/web-control"))
                .json(&serde_json::json!({"admin":launch.admin,"command":"stop"}))
                .send().await.map_err(|_| "Host is not reachable")?;
            if response.status() == reqwest::StatusCode::CONFLICT {
                return Err("Deck is restarting or shutting down. Retry stop after the transition.".into());
            }
            if !response.status().is_success() { return Err("Host rejected shutdown".into()); }
            println!("Deck shutdown requested.");
            Ok(())
        }
        Cmd::Web {state_dir,command} => {
            let p=directory(state_dir)?; let l=read_launch(&p)?;
            let (name,id)=match command {WebCommand::Devices=>("devices",None),WebCommand::Pair=>("pair",None),WebCommand::Revoke{device_id}=>("revoke",Some(device_id))};
            let result=reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).build().map_err(|_|"Cannot create local client")?
                .post(format!("http://{}/web-control",l.host)).json(&serde_json::json!({"admin":l.admin,"command":name,"deviceId":id})).send().await.map_err(|_|"Local host unavailable")?;
            let success=result.status().is_success(); let body:serde_json::Value=result.json().await.map_err(|_|"Invalid local response")?;
            if !success {return Err(body["code"].as_str().unwrap_or("Device operation unavailable").to_string());}
            println!("{}",serde_json::to_string_pretty(&body).unwrap());Ok(())
        },
        Cmd::SkillRegistry { operation, runner, root, json } => {
            let result = deck2::skill_registry::run(operation, &root, &runner)?;
            let status = result["status"].as_str().unwrap_or("unknown");
            if json || matches!(operation, deck2::skill_registry::Operation::Discover) {
                println!("{}", serde_json::to_string_pretty(&result).map_err(|_| "Cannot encode registry result")?);
            } else {
                println!("Skill registry for {runner}: {status}");
            }
            Ok(())
        }
        Cmd::Open {
            state_dir,
            print_url,
        } => {
            let p = directory(state_dir)?;
            if print_url {
                println!(
                    "{}",
                    launch_url(&p).map_err(|e| format!("{e}\n{}", launcher::guidance(&p)))?
                );
                Ok(())
            } else {
                open_browser(&p)
            }
        }
        Cmd::Status { state_dir } => {
            let p = directory(state_dir)?;
            let l = read_launch(&p)?;
            let live = std::net::TcpStream::connect(&l.host).is_ok();
            println!(
                "Deck {} · {} · {}",
                if live {
                    "endpoint reachable (identity not verified)"
                } else {
                    "not reachable"
                },
                l.host,
                l.project
            );
            let db = rusqlite::Connection::open_with_flags(
                p.join("state.db"),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .map_err(|_| "Cannot inspect state database")?;
            let mut stmt = db
                .prepare("SELECT body FROM receipts ORDER BY rowid")
                .map_err(|_| "Cannot inspect receipts")?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|_| "Cannot inspect receipts")?;
            for row in rows {
                let r: deck2_shared::Receipt =
                    serde_json::from_str(&row.map_err(|_| "Receipt read failed")?)
                        .map_err(|_| "Corrupt receipt; preserve state for inspection")?;
                println!(
                    "{} · recorded {:?} · native process group {:?} · thread {}",
                    r.id,
                    r.phase,
                    r.native_pid,
                    r.thread.as_deref().unwrap_or("not created")
                );
            }
            let mut diagnostics = db
                .prepare("SELECT id,code,status,strftime('%Y-%m-%d %H:%M:%S',at_ms/1000,'unixepoch','localtime') FROM diagnostics ORDER BY rowid DESC LIMIT 8")
                .map_err(|_| "Cannot inspect bounded diagnostics")?;
            let rows = diagnostics
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, u16>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                })
                .map_err(|_| "Cannot inspect diagnostics")?;
            for row in rows {
                let (id, code, status, at) = row.map_err(|_| "Cannot read diagnostic")?;
                println!("{} · reference {id} · {code} · HTTP {status}", at.as_deref().unwrap_or("unknown time"));
            }
            Ok(())
        }
        Cmd::Recover {
            state_dir,
            confirm_native_stopped,
        } => {
            if !confirm_native_stopped {
                return Err("Inspect prior Codex processes first; then pass --confirm-native-stopped. This acknowledges unknown outcomes without replaying commands.".into());
            }
            let p = directory(state_dir)?;
            let _lock = lock(&p)?;
            let l = read_launch(&p)?;
            let mut s = Store::open(&p.join("state.db"), &l.project)?;
            println!(
                "Acknowledged {} uncertain receipts; no commands replayed",
                s.recover()?
            );
            Ok(())
        }
        Cmd::Serve {
            foreground: _,
            managed_fd: _,
            background_child,
            restart_child,
            activation_stdio,
            update_activation,
            project,
            state_dir,
            forge_dev_state_dir,
            codex,
            no_open,
            opencode,
            investigator_codex,
            artifact_store,
            history_root: _,
            no_history: _,
            investigator_model,
            verification_cbm_claims,
        } => {
            let boot_id = uuid::Uuid::new_v4();
            let activation = if activation_stdio { Some(activation::Activation::open(update_activation).await?) } else { None };
            let launcher_path = installed_executable()?;
            let browser_cookie = if restart_child {
                let mut bytes = [0u8; 64];
                std::io::stdin().read_exact(&mut bytes).map_err(|_| "Missing restart handoff")?;
                if !bytes.iter().all(u8::is_ascii_hexdigit) { return Err("Invalid restart handoff".into()); }
                String::from_utf8(bytes.to_vec()).map_err(|_| "Invalid restart handoff")?
            } else { activation.as_ref().and_then(activation::Activation::browser_cookie).unwrap_or_else(server::secret) };
            let startup_signal = if background_child {
                Some(fs::File::from(take_startup_stdin()?))
            } else { None };
            if let Some(path) = verification_cbm_claims.as_deref() {
                deck2::cbm_management::verification_claims(path)?;
            }
            let p = directory(state_dir)?;
            let identity = deck2::web_identity::Identity::discover(&p)?;
            let existing_state=p.join("state.db").is_file();
            let project = project.map(|path| -> Result<String, String> {
                let root = match fs::canonicalize(&path) {
                    Ok(root) => root,
                    Err(_) if existing_state && path.is_absolute() => path,
                    Err(_) => return Err("Project does not exist".into()),
                };
                if !root.is_dir() && !existing_state {
                    return Err("Project must be a directory".into());
                }
                root.into_os_string().into_string().map_err(|_| "Project path must be UTF-8".into())
            }).transpose()?;
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
            let (startup, host_lock) = loop {
                let attempt = if update_activation {
                    Ok(None)
                } else {
                    update_supervisor::transition_lock(&p).map(Some)
                };
                match attempt.and_then(|guard| lock(&p).map(|owner| (guard, owner))) {
                    Ok(locks) => break locks,
                    Err(e)
                        if managed::enabled()
                            && !update_activation
                            && tokio::time::Instant::now() < deadline =>
                    {
                        if e == HOST_BUSY && managed::serving(&p).await {
                            return Ok(());
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    }
                    Err(e) => return Err(e),
                }
            };
            if startup.is_some() && transaction::reconcile(&p, &launcher_path).map_err(|e| {
                format!("Keep {} and installation backups. Verify activation outcome before restarting: {e}", p.join("activation.json").display())
            })? {
                use std::os::unix::process::CommandExt;
                let mut command = std::process::Command::new(&launcher_path);
                command.args(std::env::args_os().skip(1)
                    .filter(|v| !v.as_encoded_bytes().starts_with(b"--managed-fd=")));
                managed::inherit(&mut command);
                if let Some(signal) = startup_signal {
                    command.stdin(signal);
                }
                return Err(command.exec().to_string());
            }
            drop(startup);
            let mut store = Store::open(&p.join("state.db"), project.as_deref().unwrap_or(""))?;
            store.init_runner_compaction()?;
            store.init_lead_personality()?;
            // Reuse this state's browser origin so scoped drafts survive restart.
            // Never silently move to another port if it is occupied.
            let address = if p.join("launcher.json").exists() {
                let previous = read_launch(&p)?;
                let addr: std::net::SocketAddr = previous
                    .host
                    .parse()
                    .map_err(|_| "Invalid saved loopback address")?;
                if addr.ip() != std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
                    || addr.port() == 0
                {
                    return Err("Saved host does not match this project/loopback boundary".into());
                }
                previous.host
            } else {
                format!("127.0.0.1:{}", identity.policy.port.unwrap_or(0))
            };
            let listener = tokio::net::TcpListener::bind(&address)
                .await
                .map_err(|_| "Cannot bind this state's loopback address. Another process may own it; stop that process before reopening. Saved browser drafts remain at this address.")?;
            let host = listener
                .local_addr()
                .map_err(|_| "Cannot read local address")?
                .to_string();
            // Until the private supervisor commits, no routes are served, no
            // launcher is published, and no runner or queue task is started.
            let activation = match activation {
                Some(activation) => Some(activation.wait_for_commit(&p, &store, boot_id).await?),
                None => None,
            };
            // A saved launcher can name a disconnected folder. Start the host
            // so the user can review it without adopting a replacement here.
            if let Some(root) = &project
                && std::path::Path::new(root).is_dir()
                && store.project_by_id(&deck2::projects::id(root)).is_err()
            {
                store.register_project(root)?;
            }
            let project = project.unwrap_or_else(|| store.project.clone());
            let launcher = if codex == std::path::Path::new("codex") {
                deck2::external_tools::runner_on_path(codex.as_os_str())
            } else {
                None
            };
            let codex = if codex == std::path::Path::new("codex") {
                launcher.clone().unwrap_or_else(|| p.join(".codex-unavailable"))
            } else if codex.is_file() && deck2::external_tools::native_executable(&codex).is_none() {
                p.join(".codex-unavailable")
            } else {
                codex
            };
            let availability = if store.runner_update_blocks_launcher(&codex)? {
                None
            } else {
                native::version(&codex).await.err()
            };
            let admin = server::secret();
            let l = Launch {
                host: host.clone(),
                admin: admin.clone(),
                project: project.clone(),
            };
            transaction::publish(&p.join("launcher.json"), &l)
                .map_err(|e| format!("Cannot persist launcher: {e}"))?;
            let app = App::with_browser_cookie(
                store,
                host.clone(),
                codex,
                availability,
                admin,
                launcher::recovery(&p),
                browser_cookie,
            );
            app.restart.enable(launcher_path.clone());
            if managed::enabled() {
                app.restart.enable_managed();
            }
            let app = app
                .project_context(&deck2::projects::id(&project))
                .unwrap_or(app);
            let remote_engine = deck2::remote_access::engine::Engine::production(
                identity.remote.clone(), p.clone(), listener.local_addr().map_err(|_| "Cannot read local address")?,
            );
            app.remote_engine(remote_engine.clone());
            app.browser_identity(identity);
            println!(
                "Deck host ready on {host} (boot {boot_id})\nRead-only project execution; Codex may refresh its own auth/cache.\n{}\nStop host: deck stop (use the same state directory). Browser closure keeps it running.",
                launcher::guidance(&p)
            );
            *app.artifact_store.lock().unwrap() = artifact_store;
            if investigator_codex {
                match deck2::opencode::Runner::prepare_codex(
                    &app.selected_binary()?,
                    &p,
                    std::path::Path::new(&project),
                    deck2::opencode::read_tools(),
                    None,
                )
                .await
                {
                    Ok(r) => {
                        app.store.lock().unwrap().register_assignment_for(&app.project,
                            deck2::configuration::assignment_from_runner(&r),
                        )?;
                        *app.team.lock().unwrap() = Some(r);
                        eprintln!("Codex Investigator prepared with scoped dynamic tools");
                    }
                    Err(e) => {
                        eprintln!("Codex Investigator unavailable: {e}");
                        *app.team_unavailable.lock().unwrap() = e;
                    }
                }
            }
            if let (Some(binary), Some(model)) =
                (opencode.as_deref(), investigator_model.as_deref())
            {
                match deck2::opencode::Runner::prepare(
                    binary,
                    model,
                    &p,
                    std::path::Path::new(&project),
                )
                .await
                {
                    Ok(r) => {
                        eprintln!(
                            "Investigator prepared in {} ms. Native authentication/logging remain runner-owned.",
                            r.preparation_ms
                        );
                        app.store.lock().unwrap().register_assignment_for(&app.project,
                            deck2::configuration::assignment_from_runner(&r),
                        )?;
                        *app.team.lock().unwrap() = Some(r);
                    }
                    Err(e) => {
                        eprintln!("Investigator unavailable: {e}");
                        *app.team_unavailable.lock().unwrap() = e;
                    }
                }
            }
            let transaction = activation.as_ref().map(|a| a.challenge.clone());
            if let Some(activation) = activation {
                activation.finish(&p).await?;
            }
            let managed::Admission::Serve(control) = managed::admit(boot_id, transaction).await
                .map_err(|e| format!("Cannot confirm managed startup before queue admission: {e}"))?
            else { return Ok(()); };
            let warning = if let Some(state) = forge_dev_state_dir {
                app.enable_forge_development(&p, &default_state(), &state).err()
                    .map(|reason| format!("Forge development launch refused. {reason}"))
            } else {
                app.enable_installed_forge(&p, &default_state());
                None
            };
            if let Some(message) = &warning {
                eprintln!("{message}");
            }
            if let Some(launcher) = launcher {
                let mut previous = None;
                if let Err(e) = deck2::runner_management::follow_codex_launcher(&app, &launcher, &mut previous).await {
                    eprintln!("Codex launcher discovery: {e}");
                }
                let host = app.clone();
                tokio::spawn(async move {
                    loop {
                        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                        let _ = deck2::runner_management::follow_codex_launcher(&host, &launcher, &mut previous).await;
                    }
                });
            }
            deck2::dictation::start(app.clone());
            deck2::web_push::start(app.clone(),p.clone());
            #[cfg(target_os = "linux")]
            deck2::native::start_zombie_reaper(app.clone());
            if let Ok(update) = app.update.get_or_init(|| deck2::updater::Update::open_standalone(&p, boot_id)) {
                update.start_background();
            }
            let cloned = app.clone();
            let remote_shutdown = remote_engine.clone();
            let mut terminate =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    .map_err(|e| format!("Cannot register host shutdown signal: {e}"))?;
            let (stop_forge, stopped) = tokio::sync::oneshot::channel();
            let server = axum::serve(
                listener,
                server::router(app.clone())
                    .into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .with_graceful_shutdown(async move {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {},
                    _ = terminate.recv() => {},
                    _ = managed::stop(control, &cloned) => {},
                    _ = cloned.stop_request.notified() => {},
                }
                let _ = stop_forge.send(());
                remote_shutdown.begin_shutdown();
                cloned.close_workspace_updates();
                cloned.shutdown();
                cloned.close_terminals().await;
                deck2::dictation::close(&cloned).await;
            });
            if !no_open && !restart_child && !activation_stdio {
                let path = p.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    let _ = tokio::task::spawn_blocking(move || {
                        if let Err(e) = open_browser(&path) {
                            eprintln!("deck: {e}")
                        }
                    })
                    .await;
                });
            }
            if let Some(mut ready) = startup_signal {
                // A ready host can also have a nonfatal Forge warning.
                if let Some(message) = warning {
                    ready.write_all(&[2]).and_then(|_| ready.write_all(message.as_bytes()))
                } else {
                    ready.write_all(&[1])
                }.map_err(|_| "Startup client disconnected")?;
            }
            deck2::runner_updates::recover_updates(&app)?;
            app.pump_queue();
            app.start_context_mode_lifecycle();
            let forge = tokio::spawn(app.clone().forge_loop(stopped));
            use std::future::{Future, IntoFuture};
            let mut server = Box::pin(server.into_future());
            let mut serving = false;
            let result = std::future::poll_fn(|cx| {
                let poll = server.as_mut().poll(cx);
                if !serving && poll.is_pending() {
                    serving = true;
                    remote_engine.start();
                }
                poll
            }).await.map_err(|_| "Local host transport failed".to_string());
            drop(server);
            let _ = forge.await;
            app.close_terminals().await;
            let remote_cleanup = remote_engine.shutdown().await;
            let plan = app.restart.take();
            if matches!(&plan, Some(deck2::application::RestartPlan::Forced { .. }))
                || (plan.is_none() && app.shutdown_requested.load(std::sync::atomic::Ordering::SeqCst))
            {
                app.drain_shutdown().await;
            }
            deck2::session_mcp::close_codebase().await;
            result?;
            finish_shutdown(remote_cleanup, plan, async |plan| {
                use deck2::application::RestartPlan;
                let mut cookie = Vec::new();
                app.write_restart_cookie(&mut cookie)
                    .map_err(|e| e.to_string())?;
                let args = std::env::args_os()
                    .skip(1)
                    .filter(|v| {
                        !v.as_encoded_bytes().starts_with(b"--managed-fd=")
                            && v != "--background-child"
                            && v != "--restart-child"
                            && v != "--activation-stdio"
                            && v != "--update-activation"
                    })
                    .collect::<Vec<_>>();
                match plan {
                    RestartPlan::Installed(candidate) => {
                        app.retire_native().await?;
                        update_supervisor::restart(&launcher_path, &candidate, &args, &cookie)
                    }
                    RestartPlan::Forced { candidate, interrupted } => {
                        if let Err(error) = app.reconcile_forced_restart(&interrupted) {
                            eprintln!("Deck shutdown: {error}. Restart will reconcile durable state.");
                        }
                        *deferred = Some(DeferredRestart { launcher: launcher_path, candidate, args, cookie, _host_lock: host_lock });
                        Ok(())
                    }
                    RestartPlan::Update(plan) => {
                        let retirement = app.retire_native().await;
                        let schema_revision = app.store.lock().unwrap().schema_identity()?.1;
                        let transition = update_supervisor::transition_lock(&p);
                        drop(app);
                        drop(host_lock);
                        update_supervisor::activate(plan, &launcher_path, &args, &cookie, &p,
                            boot_id, schema_revision, retirement.and(transition)).await
                    }
                }
            }).await
        }
    }
}

async fn finish_shutdown(
    remote_cleanup: Result<(), &'static str>,
    candidate: Option<deck2::application::RestartPlan>,
    restart: impl AsyncFnOnce(deck2::application::RestartPlan) -> Result<(), String>,
) -> Result<(), String> {
    let Some(candidate) = candidate else {
        return remote_cleanup.map_err(str::to_owned);
    };
    if let Err(warning) = remote_cleanup {
        eprintln!("deck: {warning} Continuing with restart.");
    }
    restart(candidate).await
}

#[cfg(test)]
mod shutdown_tests {
    use super::*;

    #[test]
    fn explicit_forge_launch_survives_host_handoff() {
        let args = [
            "deck", "serve", "--foreground", "--state-dir", "/deck",
            "--forge-dev-state-dir", "/forge",
        ];
        for handoff in [vec!["--restart-child"], vec!["--activation-stdio", "--update-activation"]] {
            Cli::try_parse_from(args.into_iter().chain(handoff)).unwrap();
        }
        // An installed Deck keeps its usual state and background launch.
        for handoff in [vec![], vec!["--background-child"], vec!["--restart-child"]] {
            Cli::try_parse_from(["deck", "serve", "--forge-dev-state-dir", "/forge"].into_iter().chain(handoff)).unwrap();
        }
    }

    #[tokio::test]
    async fn review_regression_restart_continues_after_remote_cleanup_timeout() {
        let candidate = tempfile::tempfile().unwrap();
        let mut restarted = false;
        let result = finish_shutdown(Err("Serve exit unconfirmed"), Some(deck2::application::RestartPlan::Installed(candidate)), async |_| {
            restarted = true;
            Ok(())
        })
        .await;
        assert_eq!(result, Ok(()));
        assert!(restarted);

        let result = finish_shutdown(Err("Serve exit unconfirmed"), None, async |_| {
            panic!("permanent shutdown cannot restart");
        })
        .await;
        assert!(result.is_err());
    }
}

async fn codebase_bridge() -> Result<(), String> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
    let endpoint = std::env::var("DECK_CBM_ENDPOINT").map_err(|_| "Codebase endpoint missing")?;
    let auth =
        std::env::var("DECK2_SESSION_AUTHORIZATION").map_err(|_| "Codebase credential missing")?;
    if !endpoint.starts_with("http://127.0.0.1:") || !endpoint.ends_with("/codebase") {
        return Err("Invalid codebase endpoint".into());
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(140))
        .build()
        .map_err(|_| "Codebase client unavailable")?;
    let mut input = tokio::io::BufReader::new(tokio::io::stdin());
    let mut output = tokio::io::stdout();
    loop {
        let mut line = Vec::new();
        let n = (&mut input)
            .take(65537)
            .read_until(b'\n', &mut line)
            .await
            .map_err(|_| "Codebase input failed")?;
        if n == 0 {
            return Ok(());
        }
        if n > 65536 {
            return Err("Codebase input overflow".into());
        }
        let v: serde_json::Value =
            serde_json::from_slice(&line).map_err(|_| "Invalid codebase request")?;
        if v.get("id").is_none() {
            continue;
        }
        let response = client
            .post(&endpoint)
            .header("authorization", &auth)
            // Preserve the wire object so the retained transport can reject
            // duplicate metadata before serde normalization could erase it.
            .header("content-type", "application/json")
            .body(line)
            .send()
            .await
            .map_err(|_| "Codebase transport unavailable")?;
        if !response.status().is_success() {
            return Err("Codebase authority unavailable".into());
        }
        let response: serde_json::Value = response
            .json()
            .await
            .map_err(|_| "Codebase response invalid")?;
        let mut bytes = serde_json::to_vec(&response).map_err(|_| "Codebase response invalid")?;
        bytes.push(b'\n');
        output
            .write_all(&bytes)
            .await
            .map_err(|_| "Codebase output failed")?;
        output.flush().await.map_err(|_| "Codebase output failed")?;
    }
}
