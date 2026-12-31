//! The service tracks this parent. Only the serving boot reads commands.
//! The socket survives exec and signed handoffs, including overlapping children.
use std::{
    io::{self, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{net::UnixStream, process::CommandExt},
    },
    path::Path,
    process::Command,
    sync::OnceLock,
    time::Duration,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use uuid::Uuid;

static LINK: OnceLock<UnixStream> = OnceLock::new();
use deck2::application::MANAGED_PROTOCOL as VERSION;

pub fn protocol() {
    println!("{VERSION}");
}

pub fn receive(fd: i32) -> io::Result<()> {
    if fd < 3 || unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // The launcher transfers ownership of this descriptor before runtime init.
    let socket = unsafe { UnixStream::from_raw_fd(fd) };
    socket.peer_addr()?;
    socket.set_nonblocking(true)?;
    LINK.set(socket)
        .map_err(|_| io::Error::other("duplicate lifecycle link"))
}

pub fn enabled() -> bool {
    LINK.get().is_some()
}

fn pass(command: &mut Command, socket: &UnixStream) {
    let fd = socket.as_raw_fd();
    command.arg(format!("--managed-fd={fd}"));
    // Only the designated child clears CLOEXEC, never the spawning process.
    unsafe {
        command.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

pub fn inherit(command: &mut Command) {
    if let Some(link) = LINK.get() {
        pass(command, link);
    }
}

pub async fn compatible(path: &Path) -> Result<(), String> {
    if let Some(mut link) = LINK.get() {
        writeln!(link, "{VERSION} preparing")
            .map_err(|_| "Service parent lost. Restart manually before updating.")?;
    }
    if !deck2::application::supports_managed(path).await {
        return Err("Replacement does not support Deck's activation recovery protocol.".into());
    }
    Ok(())
}

// Called only after host.lock is contended. Never send the real credential
// to a possibly stale listener or rotate the owner's pending browser link.
pub async fn serving(state: &Path) -> bool {
    let Ok(launch) = super::read_launch(state) else {
        return false;
    };
    let Ok(addr) = launch.host.parse::<std::net::SocketAddrV4>() else {
        return false;
    };
    if *addr.ip() != std::net::Ipv4Addr::LOCALHOST {
        return false;
    }
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(1))
        .build()
    else {
        return false;
    };
    let Ok(response) = client
        .post(format!("http://{addr}/launch"))
        .body("")
        .send()
        .await
    else {
        return false;
    };
    response.status() == reqwest::StatusCode::FORBIDDEN
        && response.content_length().is_some_and(|len| len < 4096)
        && response
            .json::<serde_json::Value>()
            .await
            .is_ok_and(|v| v["code"] == "access_denied")
}

pub async fn parent(state: &Path) -> io::Result<()> {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
    let (parent, child) = UnixStream::pair()?;
    parent.set_nonblocking(true)?;
    let mut wire = BufReader::new(tokio::net::UnixStream::from_std(parent)?).lines();
    let mut command =
        tokio::process::Command::new(super::installed_executable().map_err(io::Error::other)?);
    command
        .args(["serve", "--foreground", "--no-open", "--state-dir"])
        .arg(state);
    pass(command.as_std_mut(), &child);
    let mut host = command.spawn()?;
    drop(child);
    let mut exit = None;
    let mut stopping = false;
    let mut current = None;
    let prefix = format!("{VERSION} serving ");
    loop {
        tokio::select! {
            biased;
            status=host.wait(),if exit.is_none()=>{exit=Some(status?);continue;}
            _=term.recv(), if !stopping=>stopping=true,
            _=interrupt.recv(), if !stopping=>stopping=true,
            line=wire.next_line()=>{
                let Some(message)=line? else {break};
                if let Some(id)=message.strip_prefix(&prefix) {
                    current=Some(id.to_owned());
                } else {
                    if let Some(id)=&current && message==format!("{VERSION} stopping {id}") {
                        current=None;
                    }
                    continue;
                }
            }
        }
        // A stop stays pending across a rollback or a newly committed boot.
        if let Some(id) = &current {
            let action = if stopping { "stop" } else { "continue" };
            wire.get_mut()
                .write_all(format!("{action} {id}\n").as_bytes())
                .await?;
        }
    }
    let status = match exit {
        Some(status) => status,
        None => host.wait().await?,
    };
    if !status.success() {
        return Err(io::Error::other(format!("Managed Deck exited: {status}")));
    }
    Ok(())
}

pub enum Admission {
    Stop,
    Serve(Option<Control>),
}

pub struct Control {
    wire: BufReader<tokio::net::UnixStream>,
    id: String,
}

// The updater has authorized this boot. Resolve stops already held by the
// parent before starting any workers. Keep buffered later stops on this reader.
pub async fn admit(boot: Uuid, transaction: Option<String>) -> io::Result<Admission> {
    let Some(socket) = LINK.get() else {
        return Ok(Admission::Serve(None));
    };
    let id = format!("{} {boot}", transaction.as_deref().unwrap_or("-"));
    let mut wire = BufReader::new(tokio::net::UnixStream::from_std(socket.try_clone()?)?);
    wire.write_all(format!("{VERSION} serving {id}\n").as_bytes())
        .await?;
    let mut control = Control { wire, id };
    if tokio::time::timeout(Duration::from_secs(5), control.decision()).await?? {
        Ok(Admission::Stop)
    } else {
        Ok(Admission::Serve(Some(control)))
    }
}

impl Control {
    async fn decision(&mut self) -> io::Result<bool> {
        let mut line = String::new();
        loop {
            if self.wire.read_line(&mut line).await? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            if line == format!("stop {}\n", self.id) {
                self.wire
                    .write_all(format!("{VERSION} stopping {}\n", self.id).as_bytes())
                    .await?;
                return Ok(true);
            }
            if line == format!("continue {}\n", self.id) {
                return Ok(false);
            }
            // A superseded boot may have left its own stop unread.
            line.clear();
        }
    }
}

pub async fn stop(control: Option<Control>, app: &deck2::server::App) {
    if let Some(mut control) = control {
        match control.decision().await {
            Ok(true) => return,
            _ => {
                app.restart
                    .parent_lost
                    .store(true, std::sync::atomic::Ordering::Release);
                eprintln!(
                    "Deck service parent lost. Continuing current work. Restart manually before updating."
                );
            }
        }
    }
    std::future::pending::<()>().await;
}
