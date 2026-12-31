use super::*;
use crate::{
    Store,
    server::App,
    web_identity::{Identity, Policy},
};
use axum::{
    body::{Body, to_bytes},
    extract::ConnectInfo,
    http::{Method, Request, StatusCode},
};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use std::{
    future::IntoFuture,
    net::{IpAddr, SocketAddr},
};
use tokio::{
    net::{TcpListener, TcpStream},
    time::timeout,
};
use tokio_tungstenite::{
    WebSocketStream, client_async,
    tungstenite::{Message, client::IntoClientRequest},
};
use tower::ServiceExt;

const LIMIT: Duration = Duration::from_secs(8);
const COOKIE_VALUE: &str = "local-test-browser";

fn enabled(dir: &Path) -> Manager {
    let manager = Manager::default();
    manager.load(Some(dir));
    manager
}

async fn wait_until(condition: &str, mut check: impl FnMut() -> bool) {
    timeout(LIMIT, async {
        while !check() {
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out after {LIMIT:?} waiting for {condition}"));
}

async fn wait_for_foreground_job(manager: &Manager, lease: &mut Attachment) -> usize {
    // Interactive shells can fill the writer queue with prompt and line editor output.
    let mut consumed = 0;
    wait_until("the foreground job to become busy", || {
        if manager.busy_count() == 1 {
            return true;
        }
        if let Ok(bytes) = lease.output.try_recv() {
            consumed += bytes.len();
        }
        false
    })
    .await;
    consumed
}

#[test]
fn shell_environment_is_an_allow_list() {
    let permitted = [
        "HOME",
        "USER",
        "LOGNAME",
        "SHELL",
        "PATH",
        "LANG",
        "LC_ALL",
        "XDG_CONFIG_HOME",
    ];
    let forbidden = [
        "DECK_TEST",
        "DECK2_TOKEN",
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
        "CODEX_HOME",
        "CLAUDE_CONFIG_DIR",
        "AWS_SECRET_ACCESS_KEY",
        "TERM",
        "COLORTERM",
    ];
    let result: HashMap<_, _> = pty::shell_environment(
        permitted
            .into_iter()
            .chain(forbidden)
            .map(|key| (key.into(), "inherited".into())),
    )
    .into_iter()
    .collect();
    for key in permitted {
        assert_eq!(result[std::ffi::OsStr::new(key)], "inherited");
    }
    for key in &forbidden[..7] {
        assert!(!result.contains_key(std::ffi::OsStr::new(key)));
    }
    assert_eq!(result[std::ffi::OsStr::new("TERM")], "xterm-256color");
    assert_eq!(result[std::ffi::OsStr::new("COLORTERM")], "truecolor");
}

#[test]
fn scrollback_keeps_only_the_latest_bytes() {
    let mut ring = VecDeque::new();
    retain(&mut ring, &vec![1; SCROLLBACK]);
    retain(&mut ring, &[2, 3]);
    assert_eq!(ring.len(), SCROLLBACK);
    assert_eq!(
        ring.into_iter().skip(SCROLLBACK - 2).collect::<Vec<_>>(),
        [2, 3]
    );
}

#[test]
fn terminal_availability_ignores_legacy_choices_without_rewriting_them() {
    let dir = tempfile::tempdir().unwrap();
    let manager = Manager::default();
    assert!(matches!(manager.list(), Err(Error::Disabled)));
    manager.load(Some(dir.path()));
    assert!(manager.list().is_ok_and(|list| list.is_empty()));
    assert!(!dir.path().join(CONFIG_FILE).try_exists().unwrap());

    for enabled in [false, true] {
        let path = dir.path().join(CONFIG_FILE);
        let old = serde_json::to_vec(&Config { enabled }).unwrap();
        std::fs::write(&path, &old).unwrap();
        let restarted = Manager::default();
        restarted.load(Some(dir.path()));
        assert!(restarted.list().is_ok_and(|list| list.is_empty()));
        assert_eq!(std::fs::read(path).unwrap(), old);
    }
}

#[test]
fn terminal_preference_fails_closed_on_unavailable_or_invalid_state() {
    let dir = tempfile::tempdir().unwrap();
    let manager = Manager::default();
    let check = |path: Option<&Path>| {
        manager.load(path);
        assert!(matches!(manager.list(), Err(Error::Disabled)));
    };
    check(None);
    check(Some(&dir.path().join("missing")));
    let path = dir.path().join(CONFIG_FILE);
    std::os::unix::fs::symlink("missing", &path).unwrap();
    check(Some(dir.path()));
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    check(Some(dir.path()));
    std::fs::remove_dir(&path).unwrap();
    for invalid in ["{", "{}", "[true]"] {
        std::fs::write(&path, invalid).unwrap();
        check(Some(dir.path()));
    }
    let mut truncated = br#"{"enabled":true}"#.to_vec();
    truncated.resize(4096, b' ');
    truncated.push(b'!');
    std::fs::write(&path, truncated).unwrap();
    check(Some(dir.path()));
}

#[tokio::test]
async fn pty_echo_round_trip_and_session_kill() {
    let cwd = std::env::current_dir().unwrap();
    let (master, mut child) = pty::spawn(
        &cwd,
        Size::DEFAULT,
        Some(r#"stty -echo; printf 'ready\n'; IFS= read -r message; printf 'received:%s\n' "$message"; exec sleep 30"#),
    ).unwrap();
    let pid = child.id().unwrap() as libc::pid_t;
    let read_until = |needle: &'static [u8]| {
        let master = &master;
        async move {
            timeout(LIMIT, async {
                let mut bytes = Vec::new();
                while !bytes.windows(needle.len()).any(|window| window == needle) {
                    let mut buffer = [0; 256];
                    let n = master.async_io(tokio::io::Interest::READABLE, |fd| {
                        pty::read(fd.as_raw_fd(), &mut buffer)
                    }).await.unwrap();
                    assert_ne!(n, 0);
                    bytes.extend_from_slice(&buffer[..n]);
                }
            }).await.unwrap();
        }
    };
    read_until(b"ready").await;
    let input = b"slice-two\n";
    let written = master.async_io(tokio::io::Interest::WRITABLE, |fd| {
        pty::write(fd.as_raw_fd(), input)
    }).await.unwrap();
    assert_eq!(written, input.len());
    read_until(b"received:slice-two").await;
    assert!(pty::kill_session(master.as_raw_fd(), pid).contains(&pid));
    use std::os::unix::process::ExitStatusExt;
    assert_eq!(timeout(LIMIT, child.wait()).await.unwrap().unwrap().signal(), Some(libc::SIGKILL));
    crate::native::reap_group(pid as u32).await.unwrap();
}

#[tokio::test]
async fn foreground_work_and_revocation_end_only_the_affected_work() {
    let dir = tempfile::tempdir().unwrap();
    let manager = enabled(dir.path());
    let id = manager
        .create(
            dir.path().into(),
            None,
            Size::DEFAULT,
            Some("creator".into()),
            || true,
        )
        .unwrap_or_else(|_| panic!("shell opens"))
        .id;
    let second = manager
        .create(dir.path().into(), None, Size::DEFAULT, None, || true)
        .unwrap_or_else(|_| panic!("second shell opens"))
        .id;
    let (terminal, mut lease) = manager
        .attach(id, Some("other".into()), false, || true)
        .unwrap_or_else(|_| panic!("lease attaches"));
    let (_, mut other_lease) = manager
        .attach(second, Some("creator".into()), false, || true)
        .unwrap_or_else(|_| panic!("second lease attaches"));
    assert_eq!(manager.busy_count(), 0);
    timeout(LIMIT, terminal.input(lease.id, b"sleep 60 & sleep 60\n"))
        .await
        .expect("timed out writing jobs to the shell")
        .unwrap();
    wait_for_foreground_job(&manager, &mut lease).await;
    let foreground = pty::foreground(terminal.master.as_raw_fd());
    assert_ne!(foreground, terminal.pid);
    manager.revoke_device("other");
    assert_eq!(
        *timeout(LIMIT, lease.cancelled.wait_for(Option::is_some))
            .await
            .expect("timed out revoking the attached writer")
            .unwrap(),
        Some(Disconnect::Silent)
    );
    assert_eq!(
        manager.busy_count(),
        1,
        "a writer revocation leaves someone else's shell running"
    );
    manager.revoke_device("creator");
    assert_eq!(
        *timeout(LIMIT, other_lease.cancelled.wait_for(Option::is_some))
            .await
            .expect("timed out revoking the creator's other lease")
            .unwrap(),
        Some(Disconnect::Silent)
    );
    timeout(LIMIT, terminal.wait())
        .await
        .expect("timed out reaping the revoked shell");
    assert!(!manager.owned_pids().is_empty(), "host-owned PTY survives");
    assert_eq!(manager.busy_count(), 0);
    assert_eq!(
        unsafe { libc::kill(terminal.pid, 0) },
        -1,
        "shell was reaped"
    );
    wait_until("the foreground process group to disappear", || unsafe {
        libc::kill(-foreground, 0) == -1
    })
    .await;
    manager.shutdown();
    timeout(LIMIT, manager.drain()).await.unwrap();
}

#[tokio::test]
async fn a_slow_writer_backpressures_the_pty_until_it_detaches() {
    let dir = tempfile::tempdir().unwrap();
    let manager = enabled(dir.path());
    let id = manager
        .create(dir.path().into(), None, Size::DEFAULT, None, || true)
        .unwrap_or_else(|_| panic!("shell opens"))
        .id;
    let (terminal, mut lease) = manager
        .attach(id, None, false, || true)
        .unwrap_or_else(|_| panic!("shell attaches"));
    terminal
        .input(lease.id, b"head -c 1048576 /dev/zero\n")
        .await
        .unwrap();
    let consumed = wait_for_foreground_job(&manager, &mut lease).await;
    wait_until("the attached writer to backpressure the foreground job", || {
        lease.output.capacity() == 0 && manager.busy_count() == 1
    })
    .await;
    assert!(terminal.state.lock().unwrap().scrollback.len() <= consumed + 8 * CHUNK);
    terminal.detach_lease(lease.id);
    wait_until("the detached terminal to drain its output", || manager.busy_count() == 0).await;
    assert_eq!(terminal.state.lock().unwrap().scrollback.len(), SCROLLBACK);
    manager.shutdown();
    timeout(LIMIT, manager.drain()).await.unwrap();
}

#[tokio::test]
async fn revocation_reaps_a_shell_with_pending_output() {
    let dir = tempfile::tempdir().unwrap();
    let manager = enabled(dir.path());
    let id = manager
        .create(
            dir.path().into(),
            None,
            Size::DEFAULT,
            Some("creator".into()),
            || true,
        )
        .unwrap_or_else(|_| panic!("shell opens"))
        .id;
    let (terminal, mut lease) = manager
        .attach(id, Some("creator".into()), false, || true)
        .unwrap_or_else(|_| panic!("shell attaches"));
    timeout(LIMIT, terminal.input(lease.id, b"head -c 1048576 /dev/zero\n"))
        .await
        .expect("timed out starting the output producer")
        .unwrap();
    wait_for_foreground_job(&manager, &mut lease).await;
    wait_until("the writer queue to fill", || {
        lease.output.capacity() == 0 && manager.busy_count() == 1
    })
    .await;
    #[cfg(target_os = "macos")]
    wait_until("the kernel PTY output queue to contain unread bytes", || {
        let mut bytes = 0;
        let result =
            unsafe { libc::ioctl(terminal.master.as_raw_fd(), libc::TIOCOUTQ, &mut bytes) };
        assert_eq!(result, 0, "{}", std::io::Error::last_os_error());
        bytes > 0
    })
    .await;
    manager.revoke_device("creator");
    timeout(LIMIT, terminal.wait())
        .await
        .expect("timed out reaping the revoked shell with pending PTY output");
    assert!(manager.owned_pids().is_empty());
}

fn app(addr: SocketAddr, dir: &Path, policy: Policy) -> App {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let app = App::with_browser_cookie(
        Store::open_memory(dir.to_str().unwrap()).unwrap(),
        addr.to_string(),
        "/missing/runner".into(),
        None,
        "admin".into(),
        "deck open".into(),
        COOKIE_VALUE.into(),
    );
    let mut identity = Identity::discover(dir).unwrap();
    identity.policy = policy;
    app.browser_identity(identity);
    app
}

fn cookie(addr: SocketAddr) -> String {
    format!("deck2_{}={COOKIE_VALUE}", addr.port())
}

async fn json_body(response: axum::response::Response) -> Value {
    serde_json::from_slice(&to_bytes(response.into_body(), 32 * 1024).await.unwrap()).unwrap()
}

#[tokio::test]
async fn local_settings_can_repair_a_dangling_preference_without_following_it() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("missing");
    std::os::unix::fs::symlink(&target, dir.path().join(CONFIG_FILE)).unwrap();
    let addr: SocketAddr = "127.0.0.1:3333".parse().unwrap();
    let router = crate::server::router(app(addr, dir.path(), Policy::default()));
    let request = |method, uri, body| {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", addr.to_string())
            .header("cookie", cookie(addr))
            .header("origin", format!("http://{addr}"))
            .header("content-type", "application/json")
            .extension(ConnectInfo(addr))
            .body(Body::from(body))
            .unwrap();
        router.clone().oneshot(request)
    };
    let config = "/api/terminals/config";
    let response = request(Method::GET, config, "").await.unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(json_body(response).await["code"], "terminal-config");
    let response = request(Method::GET, "/api/terminals", "").await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(json_body(response).await["code"], "terminals-disabled");

    let response = request(Method::PUT, config, r#"{"enabled":false}"#)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let response = request(Method::PUT, config, r#"{"enabled":true}"#).await.unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(dir.path().join(CONFIG_FILE).is_symlink());
    let response = request(Method::PUT, config, r#"{"enabled":true,"repair":true}"#).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let response = request(Method::GET, config, "").await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await["enabled"], true);
    assert!(Config::load(dir.path()).unwrap().enabled);
    let response = request(Method::GET, "/api/terminals", "").await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(!target.try_exists().unwrap());
}

#[tokio::test]
async fn config_and_transport_are_guarded_through_the_production_router() {
    let dir = tempfile::tempdir().unwrap();
    let addr: SocketAddr = "127.0.0.1:3333".parse().unwrap();
    let proxy = "https://deck.test.ts.net";
    let app = app(
        addr,
        dir.path(),
        Policy {
            trusted_proxy: Some(addr.ip().to_string()),
            allowed_origins: vec![proxy.into()],
            allow_funnel: true,
            ..Policy::default()
        },
    );
    let router = crate::server::router(app.clone());
    let request = |method, uri, ip: IpAddr, funnel: bool, body| {
        let host = if funnel {
            "deck.test.ts.net".into()
        } else {
            addr.to_string()
        };
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", host)
            .header("cookie", cookie(addr))
            .header(
                "origin",
                if funnel {
                    proxy.into()
                } else {
                    format!("http://{addr}")
                },
            )
            .header("content-type", "application/json")
            .extension(ConnectInfo(SocketAddr::new(ip, 4321)));
        if funnel {
            request = request
                .header("x-forwarded-host", "deck.test.ts.net")
                .header("tailscale-funnel-request", "1");
        }
        router
            .clone()
            .oneshot(request.body(Body::from(body)).unwrap())
    };
    let local = addr.ip();
    let remote = "192.0.2.10".parse().unwrap();
    let response = request(Method::GET, "/api/terminals/config", local, false, "")
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await["enabled"], true);
    let response = request(Method::GET, "/api/terminals", local, false, "")
        .await
        .unwrap();
    assert_eq!(json_body(response).await["terminals"], serde_json::json!([]));
    for (ip, funnel) in [(local, true), (remote, false)] {
        let response = request(Method::GET, "/api/terminals", ip, funnel, "")
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            json_body(response).await["code"],
            "terminal-access-required"
        );
    }
    let response = request(
        Method::PUT,
        "/api/terminals/config",
        remote,
        false,
        r#"{"enabled":false}"#,
    )
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = request(
        Method::PUT,
        "/api/terminals/config",
        local,
        false,
        r#"{"enabled":false}"#,
    )
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let response = request(Method::GET, "/api/terminals", local, false, "")
        .await
        .unwrap();
    assert_eq!(json_body(response).await["terminals"], serde_json::json!([]));
}

type Socket = WebSocketStream<TcpStream>;

async fn connect(addr: SocketAddr, id: &str) -> Socket {
    let mut request = format!("ws://{addr}/api/terminals/{id}/ws")
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("cookie", cookie(addr).parse().unwrap());
    request
        .headers_mut()
        .insert("origin", format!("http://{addr}").parse().unwrap());
    client_async(request, TcpStream::connect(addr).await.unwrap())
        .await
        .unwrap()
        .0
}

async fn next_control(ws: &mut Socket) -> Value {
    loop {
        if let Message::Text(text) = ws.next().await.unwrap().unwrap() {
            return serde_json::from_str(text.as_str()).unwrap();
        }
    }
}

async fn expect_bytes(ws: &mut Socket, needle: &[u8]) {
    let mut seen = Vec::new();
    while !seen.windows(needle.len()).any(|bytes| bytes == needle) {
        if let Message::Binary(chunk) = ws.next().await.unwrap().unwrap() {
            seen.extend_from_slice(&chunk);
        }
    }
}

#[tokio::test]
async fn legacy_disable_preserves_idle_shells() {
    disable_web_terminals(false).await;
}

#[tokio::test]
async fn legacy_force_disable_preserves_foreground_work() {
    disable_web_terminals(true).await;
}

async fn disable_web_terminals(busy: bool) {
    timeout(LIMIT, async {
        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = app(addr, dir.path(), Policy::default());
        let manager = &app.terminals;
        manager.load(Some(dir.path()));
        let id = manager
            .create(dir.path().into(), None, Size::DEFAULT, None, || true)
            .unwrap_or_else(|_| panic!("shell opens"))
            .id;
        let terminal = manager
            .get(id, || true)
            .unwrap_or_else(|_| panic!("shell exists"));
        let server = tokio::spawn(
            axum::serve(
                listener,
                crate::server::router(app.clone())
                    .into_make_service_with_connect_info::<SocketAddr>(),
            )
            .into_future(),
        );
        let mut socket = connect(addr, &id.to_string()).await;
        assert_eq!(next_control(&mut socket).await["state"], "attached");
        let mut occupied = connect(addr, &id.to_string()).await;
        assert_eq!(next_control(&mut occupied).await["state"], "occupied");

        let client = reqwest::Client::new();
        let disable = |body: &'static str| {
            client
                .put(format!("http://{addr}/api/terminals/config"))
                .header("cookie", cookie(addr))
                .header("origin", format!("http://{addr}"))
                .header("content-type", "application/json")
                .body(body)
                .send()
        };
        if busy {
            socket
                .send(Message::Binary(b"sleep 60\n".as_slice().into()))
                .await
                .unwrap();
            wait_until("the foreground job to become busy", || manager.busy_count() == 1).await;
        }
        let foreground = pty::foreground(terminal.master.as_raw_fd());
        let response = disable(r#"{"enabled":false}"#).await.unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert!(manager.list().is_ok());
        if busy {
            let forced = disable(r#"{"enabled":false,"force":true}"#).await.unwrap();
            assert_eq!(forced.status(), StatusCode::CONFLICT);
            assert_eq!(manager.busy_count(), 1);
        }
        assert_eq!(unsafe { libc::kill(terminal.pid, 0) }, 0);
        manager.shutdown();
        manager.drain().await;
        assert_eq!(
            unsafe { libc::kill(terminal.pid, 0) },
            -1,
            "shell was reaped"
        );
        if busy {
            assert_eq!(
                unsafe { libc::kill(-foreground, 0) },
                -1,
                "foreground group was reaped"
            );
        }
        for socket in [&mut socket, &mut occupied] {
            while let Some(Ok(message)) = socket.next().await {
                if matches!(message, Message::Close(_)) {
                    break;
                }
            }
        }
        let persisted = Manager::default();
        persisted.load(Some(dir.path()));
        assert!(persisted.list().is_ok());
        server.abort();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn production_websocket_resizes_replays_takes_over_clears_and_reports_exit() {
    timeout(LIMIT, async {
        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = app(addr, dir.path(), Policy::default());
        let server = tokio::spawn(
            axum::serve(
                listener,
                crate::server::router(app.clone())
                    .into_make_service_with_connect_info::<SocketAddr>(),
            )
            .into_future(),
        );
        let post = reqwest::Client::new()
            .post(format!("http://{addr}/api/terminals"))
            .header("cookie", cookie(addr))
            .header("origin", format!("http://{addr}"))
            .header("content-type", "application/json")
            .body(r#"{"cwd":"/tmp"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(post.status(), StatusCode::CREATED);
        let metadata: Value = serde_json::from_slice(&post.bytes().await.unwrap()).unwrap();
        let id = metadata["id"].as_str().unwrap();
        let mut first = connect(addr, id).await;
        assert_eq!(next_control(&mut first).await["state"], "attached");
        first
            .send(Message::Text(
                r#"{"type":"resize","cols":97,"rows":43}"#.into(),
            ))
            .await
            .unwrap();
        first
            .send(Message::Binary(
                b"stty size; printf '%s%s\n' sample -output\n"
                    .as_slice()
                    .into(),
            ))
            .await
            .unwrap();
        expect_bytes(&mut first, b"43 97\r\nsample-output").await;

        let mut second = connect(addr, id).await;
        assert_eq!(next_control(&mut second).await["state"], "occupied");
        second
            .send(Message::Text(r#"{"type":"takeover"}"#.into()))
            .await
            .unwrap();
        assert_eq!(next_control(&mut second).await["state"], "attached");
        assert_eq!(next_control(&mut first).await["state"], "taken_over");
        expect_bytes(&mut second, b"sample-output").await;
        drop(first);
        drop(second);
        let id = Uuid::parse_str(id).unwrap();
        let terminal = app
            .terminals
            .get(id, || true)
            .unwrap_or_else(|_| panic!("shell survives socket drop"));
        wait_until("the disconnected writer to detach", || {
            terminal.state.lock().unwrap().writer.is_none()
        })
        .await;
        let clear = reqwest::Client::new()
            .post(format!("http://{addr}/api/terminals/{id}/clear"))
            .header("cookie", cookie(addr))
            .header("origin", format!("http://{addr}"))
            .send()
            .await
            .unwrap();
        assert_eq!(clear.status(), StatusCode::OK);
        assert!(terminal.state.lock().unwrap().scrollback.is_empty());

        let mut oversized = connect(addr, &id.to_string()).await;
        assert_eq!(next_control(&mut oversized).await["state"], "attached");
        oversized
            .send(Message::Binary(vec![b'a'; 16 * 1024 + 1].into()))
            .await
            .unwrap();
        wait_until("the oversized input writer to detach", || {
            terminal.state.lock().unwrap().writer.is_none()
        })
        .await;

        let mut third = connect(addr, &id.to_string()).await;
        assert_eq!(next_control(&mut third).await["state"], "attached");
        third
            .send(Message::Binary(b"exit 7\n".as_slice().into()))
            .await
            .unwrap();
        let exit = next_control(&mut third).await;
        assert_eq!(exit["type"], "exit");
        assert_eq!(exit["status"]["code"], 7);

        let closed_id = app
            .terminals
            .create(dir.path().into(), None, Size::DEFAULT, None, || true)
            .unwrap_or_else(|_| panic!("shell opens"))
            .id;
        let mut closed = connect(addr, &closed_id.to_string()).await;
        assert_eq!(next_control(&mut closed).await["state"], "attached");
        let response = reqwest::Client::new()
            .delete(format!("http://{addr}/api/terminals/{closed_id}"))
            .header("cookie", cookie(addr))
            .header("origin", format!("http://{addr}"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(next_control(&mut closed).await["state"], "closed");
        app.close_terminals().await;
        server.abort();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn restart_warns_for_foreground_work_and_an_accepted_restart_reaps_it() {
    use crate::application::{RestartPlan, terminal_restart_warning, work_status};

    let dir = tempfile::tempdir().unwrap();
    let addr: SocketAddr = "127.0.0.1:3333".parse().unwrap();
    let app = app(addr, dir.path(), Policy::default());
    app.terminals.load(Some(dir.path()));
    let router = crate::server::router(app.clone());
    let request = |method, body: Body| {
        router.clone().oneshot(
            Request::builder()
                .method(method)
                .uri("/api/application/restart")
                .header("host", addr.to_string())
                .header("origin", format!("http://{addr}"))
                .header("cookie", cookie(addr))
                .header("content-type", "application/json")
                .extension(ConnectInfo(addr))
                .body(body)
                .unwrap(),
        )
    };
    let id = app
        .terminals
        .create(dir.path().into(), None, Size::DEFAULT, None, || true)
        .unwrap_or_else(|_| panic!("shell opens"))
        .id;
    let (terminal, mut lease) = app
        .terminals
        .attach(id, None, false, || true)
        .unwrap_or_else(|_| panic!("shell attaches"));
    let idle = json_body(request(Method::GET, Body::empty()).await.unwrap()).await;
    assert_eq!(idle["busyTerminals"], 0);
    terminal.input(lease.id, b"sleep 60\n").await.unwrap();
    wait_for_foreground_job(&app.terminals, &mut lease).await;
    let active = json_body(request(Method::GET, Body::empty()).await.unwrap()).await;
    assert_eq!(active["busyTerminals"], 1);
    assert_eq!(active["busy"], false);
    let work = work_status(&app, true).unwrap();
    let warning = terminal_restart_warning(&work, false).unwrap();
    assert_eq!(warning.status(), StatusCode::CONFLICT);
    assert_eq!(json_body(warning).await["code"], "terminals_busy");
    assert!(!app.restart.pending());
    assert!(terminal_restart_warning(&work, true).is_none());
    let installed = File::open(std::env::current_exe().unwrap()).unwrap();
    app.restart.request(&app, RestartPlan::Installed(installed));
    assert!(app.restart.pending());
    timeout(LIMIT, app.terminals.drain()).await.unwrap();
    assert_eq!(unsafe { libc::kill(terminal.pid, 0) }, -1);
}

#[tokio::test]
async fn saved_actions_are_guarded_and_replay_result_from_the_project_root() {
    let temp = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = app(addr, temp.path(), Policy::default());
    app.terminals.load(Some(temp.path()));
    let server = tokio::spawn(
        axum::serve(
            listener,
            crate::server::router(app.clone()).into_make_service_with_connect_info::<SocketAddr>(),
        )
        .into_future(),
    );
    let client = reqwest::Client::new();
    let url = format!("http://{addr}");
    let request = |method, path: &str| {
        client
            .request(method, format!("{url}{path}"))
            .header("cookie", cookie(addr))
            .header("origin", &url)
    };
    let project = app
        .store
        .lock()
        .unwrap()
        .projects()
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    let body = serde_json::json!({
        "name": "Check location",
        "command": "stty size; printf 'action-result:'; pwd; exit 7",
        "projectId": project.id,
    });
    let denied = client
        .post(format!("{url}/api/terminals/actions"))
        .header("origin", &url)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert!(matches!(
        denied.status(),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
    ));
    let response = request(Method::POST, "/api/terminals/actions")
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let action: Value = response.json().await.unwrap();
    assert_eq!(
        actions::Action::load(temp.path()).unwrap()[0].command,
        body["command"]
    );

    let response = request(Method::POST, "/api/terminals")
        .json(&serde_json::json!({"actionId": action["id"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let response = request(Method::POST, "/api/terminals")
        .json(&serde_json::json!({
            "actionId": action["id"], "projectId": project.id, "cwd": "/",
            "cols": 97, "rows": 43,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let terminal: Value = response.json().await.unwrap();
    let id = terminal["id"].as_str().unwrap();
    wait_until("the saved action to finish and become replayable", || {
        app.terminals
            .replay(Uuid::parse_str(id).unwrap(), || true)
            .is_ok()
    })
    .await;
    let mut socket = connect(addr, id).await;
    expect_bytes(
        &mut socket,
        format!("43 97\r\naction-result:{}\r\n", project.root).as_bytes(),
    )
    .await;
    let exit = &next_control(&mut socket).await["status"];
    assert_eq!(exit["code"], 7);
    assert!(exit["durationMs"].is_u64());
    let inventory = request(Method::GET, "/api/terminals").send().await.unwrap();
    let inventory: Value = inventory.json().await.unwrap();
    assert_eq!(inventory["terminals"][0]["exit"], *exit);
    let response = request(Method::DELETE, &format!("/api/terminals/{id}"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        app.terminals
            .list()
            .unwrap_or_else(|_| panic!("inventory available"))
            .is_empty()
    );
    server.abort();
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn terminal_waiting_requires_a_quiet_foreground_tty_read() {
    let dir = tempfile::tempdir().unwrap();
    let manager = enabled(dir.path());
    let metadata = manager
        .create(
            dir.path().into(),
            None,
            Size::DEFAULT,
            Some("device".into()),
            || true,
        )
        .unwrap_or_else(|_| panic!("shell opens"));
    let (terminal, attachment) = manager
        .attach(metadata.id, None, false, || true)
        .unwrap_or_else(|_| panic!("terminal attaches"));
    terminal
        .input(
            attachment.id,
            b"sh -c 'printf ready; read answer; exit 0'\n",
        )
        .await
        .unwrap();
    wait_until("the terminal to report waiting for input", || {
        terminal.metadata().is_some_and(|meta| meta.waiting)
    })
    .await;
    let notice = manager.take_notices().pop().unwrap();
    assert!(notice.kind == NoticeKind::Waiting);
    assert!(manager.notice_current(notice.id, notice.kind, notice.occurrence));
    terminal.input(attachment.id, b"done\n").await.unwrap();
    assert!(!manager.notice_current(notice.id, notice.kind, notice.occurrence));
    wait_until("the terminal to become idle", || {
        terminal
            .metadata()
            .is_some_and(|meta| !meta.busy && !meta.waiting)
    })
    .await;
    manager.shutdown();
    timeout(LIMIT, manager.drain()).await.unwrap();
}
