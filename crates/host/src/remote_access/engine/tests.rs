use super::super::system::{
    Effect, MACOS_APP_CLI, NodeStatus, PlatformAndClients, ProbeResult, ServiceManager,
};
use super::observed::{fault, select_client};
use super::*;
use crate::{Store, server::App, web_identity::Identity};
use axum::{
    body::{Body, to_bytes},
    extract::ConnectInfo,
    http::{Method, Request, StatusCode},
};
use serde_json::json;
use std::{
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::{Mutex, Weak, atomic::Ordering},
};
use tower::ServiceExt;

const HOST: &str = "127.0.0.1:3333";
const ORIGIN: &str = "https://box.tailnet.ts.net";
const TARGET: &str = "http://127.0.0.1:3333";

#[test]
fn macos_daemon_guidance_matches_the_tailscale_installation() {
    for (path, command) in [
        (MACOS_APP_CLI, "open -a Tailscale"),
        (
            "/opt/homebrew/bin/tailscale",
            "sudo brew services start tailscale",
        ),
        (
            "/usr/local/bin/tailscale",
            "sudo brew services start tailscale",
        ),
    ] {
        let report = fault(
            Fault::Daemon,
            ClientOs::Macos,
            ServiceManager::Launchd,
            Some(Path::new(path)),
        );
        assert_eq!(report.status.issue.as_deref(), Some("daemonUnavailable"));
        assert_eq!(report.info.shell, Some("macOS"));
        assert_eq!(report.info.command.as_deref(), Some(command));
        assert_eq!(
            report.info.action_url.as_deref(),
            Some("https://tailscale.com/download/mac")
        );
    }
}

#[tokio::test]
async fn reports_default_port_availability_and_switches_back_to_443() {
    let fixture = Fixture::new(Model {
        config: Ok(mapping(443, TARGET)),
        ..Model::default()
    });
    let path = Some(fixture.path.as_path());
    let (revision, _) = fixture.remote.desired(path).unwrap();
    fixture
        .remote
        .update(path, revision, true, Some(Mode::Managed), Some(8443))
        .unwrap();
    let status = fixture.tick().await;
    assert_eq!(status["phase"], "ready");
    assert_eq!(status["defaultPortAvailable"], false);
    assert_eq!(
        fixture.system.model.lock().unwrap().owned,
        Some(mapping(8443, TARGET))
    );

    for occupied in [
        json!({"Foreground": {"external": mapping(443, TARGET)}}),
        json!({"AllowFunnel": {"box.tailnet.ts.net:443": true}}),
        json!({"TCP": {"443": {"TCPForward": "127.0.0.1:9999"}}}),
    ] {
        fixture.system.model.lock().unwrap().config = Ok(occupied);
        assert_eq!(fixture.tick().await["defaultPortAvailable"], false);
    }

    fixture.system.model.lock().unwrap().config = Ok(json!({}));
    let status = fixture.tick().await;
    assert_eq!(status["defaultPortAvailable"], true);
    fixture
        .remote
        .update(
            path,
            status["revision"].as_u64().unwrap(),
            true,
            None,
            Some(443),
        )
        .unwrap();
    let status = fixture.tick().await;
    assert_eq!(status["phase"], "ready");
    assert_eq!(status["publicPort"], 443);
    assert_eq!(status["origin"], "https://box.tailnet.ts.net");
    assert_eq!(status["defaultPortAvailable"], false);
    let (_, desired) = fixture.remote.desired(path).unwrap();
    assert_eq!(desired.public_port, Some(443));
    assert_eq!(
        desired.origin.as_deref(),
        Some("https://box.tailnet.ts.net")
    );
    let model = fixture.system.model.lock().unwrap();
    assert_eq!(model.stops, 1);
    assert_eq!(model.starts, 2);
    assert_eq!(model.owned, Some(mapping(443, TARGET)));
}

#[tokio::test]
async fn missing_macos_client_points_to_the_mac_download() {
    let system = Fake::with(Model::default());
    let platform = PlatformAndClients {
        service_manager: ServiceManager::Launchd,
        ..PlatformAndClients::default()
    };
    let Err(report) = select_client(system.as_ref(), &platform).await else {
        panic!("missing client must return installation guidance");
    };
    assert_eq!(report.status.issue.as_deref(), Some("missing"));
    assert_eq!(report.info.shell, Some("macOS"));
    assert_eq!(
        report.info.action_url.as_deref(),
        Some("https://tailscale.com/download/mac")
    );
}

fn node(state: &str) -> Value {
    json!({
        "Version": "1.92.3-t123-g123",
        "BackendState": state,
        "Self": {"ID": "node-one", "DNSName": "box.tailnet.ts.net.", "HostName": "box"},
        "CurrentTailnet": {"MagicDNSEnabled": true, "MagicDNSSuffix": "tailnet.ts.net"},
        "CertDomains": ["box.tailnet.ts.net"],
    })
}

fn mapping(port: u16, target: &str) -> Value {
    json!({
        "TCP": {port.to_string(): {"HTTPS": true}},
        "Web": {format!("box.tailnet.ts.net:{port}"): {"Handlers": {"/": {"Proxy": target}}}}
    })
}

#[derive(Clone, Copy, Default)]
enum Launch {
    #[default]
    Success,
    Race,
    Operator,
    ColdWindows,
}

#[derive(Clone, Copy, Default)]
enum ProbeFailure {
    #[default]
    None,
    Local,
    Https,
    Relay,
    MissingPeer,
}

struct PreviewLease {
    owner: String,
    config: Value,
    local: u16,
    state: watch::Sender<LeaseState>,
}

struct Model {
    macos: bool,
    local: Option<Outcome<Value>>,
    windows: Option<Outcome<Value>>,
    wsl: bool,
    interop: bool,
    client_version: String,
    config: Outcome<Value>,
    owned: Option<Value>,
    lease_state: Option<watch::Sender<LeaseState>>,
    previews: std::collections::HashMap<u16, PreviewLease>,
    launch: Launch,
    cleanup_fails: bool,
    probes: Vec<(ClientOs, String)>,
    failure: ProbeFailure,
    starts: u32,
    stops: u32,
}

impl Default for Model {
    fn default() -> Self {
        Self {
            macos: false,
            local: Some(Ok(node("Running"))),
            windows: None,
            wsl: false,
            interop: false,
            client_version: "1.92.3".into(),
            config: Ok(json!({})),
            owned: None,
            lease_state: None,
            previews: Default::default(),
            launch: Launch::Success,
            cleanup_fails: false,
            probes: Vec::new(),
            failure: ProbeFailure::None,
            starts: 0,
            stops: 0,
        }
    }
}

struct Fake {
    model: Mutex<Model>,
    engine: Mutex<Weak<Engine>>,
    nonce: AtomicU64,
    elapsed: AtomicU64,
    start: Instant,
}

impl Fake {
    fn with(model: Model) -> Arc<Self> {
        Arc::new(Self {
            model: Mutex::new(model),
            engine: Mutex::new(Weak::new()),
            nonce: AtomicU64::new(0),
            elapsed: AtomicU64::new(0),
            start: Instant::now(),
        })
    }

    fn change(&self, edit: impl FnOnce(&mut Model)) {
        edit(&mut self.model.lock().unwrap());
    }
}

fn client(os: ClientOs) -> Client {
    Client {
        os,
        path: PathBuf::from(format!("/tools/{}", os.cli())),
    }
}

impl RemoteSystem for Fake {
    fn discover(&self) -> Effect<'_, PlatformAndClients> {
        Box::pin(async move {
            let model = self.model.lock().unwrap();
            PlatformAndClients {
                wsl: model.wsl,
                service_manager: if model.macos {
                    ServiceManager::Launchd
                } else {
                    ServiceManager::Systemd
                },
                windows_uninspectable: model.interop,
                local_uninspectable: false,
                windows: model.windows.as_ref().map(|_| client(ClientOs::Windows)),
                local: model.local.as_ref().map(|_| {
                    client(if model.macos {
                        ClientOs::Macos
                    } else if model.wsl {
                        ClientOs::Wsl
                    } else {
                        ClientOs::Linux
                    })
                }),
            }
        })
    }

    fn status<'a>(&'a self, client: &'a Client) -> Effect<'a, Outcome<NodeStatus>> {
        Box::pin(async move {
            let model = self.model.lock().unwrap();
            let status = if client.os == ClientOs::Windows {
                &model.windows
            } else {
                &model.local
            };
            serde_json::from_value(status.clone().unwrap()?).map_err(|_| Fault::Unsupported)
        })
    }

    fn client_version<'a>(&'a self, _: &'a Client) -> Effect<'a, Outcome<String>> {
        Box::pin(async move { Ok(self.model.lock().unwrap().client_version.clone()) })
    }

    fn serve_status<'a>(&'a self, _: &'a Client) -> Effect<'a, Outcome<ServeConfig>> {
        Box::pin(async move {
            let model = self.model.lock().unwrap();
            let mut config = model.config.clone()?;
            if let Some(own) = model.owned.clone() {
                if config.get("Foreground").is_none() {
                    config["Foreground"] = json!({});
                }
                config["Foreground"]["owned"] = own;
            }
            for preview in model.previews.values() {
                config["Foreground"][&preview.owner] = preview.config.clone();
            }
            Ok(ServeConfig(config))
        })
    }

    fn start_foreground<'a>(
        &'a self,
        _: &'a Client,
        port: u16,
        local: u16,
    ) -> Effect<'a, Outcome<OwnedServeLease>> {
        Box::pin(async move {
            let mut model = self.model.lock().unwrap();
            model.starts += 1;
            if local != HOST.parse::<SocketAddr>().unwrap().port() {
                let (state, receiver) = watch::channel(LeaseState::Running);
                let owner = format!("preview-{}", model.starts);
                model.previews.insert(
                    port,
                    PreviewLease {
                        owner,
                        config: mapping(port, &format!("http://127.0.0.1:{local}")),
                        local,
                        state,
                    },
                );
                let (stop, _) = tokio::sync::oneshot::channel();
                return Ok(OwnedServeLease::new(stop, receiver));
            }
            let state = match model.launch {
                Launch::Success | Launch::ColdWindows => {
                    model.owned = Some(mapping(port, &format!("http://127.0.0.1:{local}")));
                    if matches!(model.launch, Launch::ColdWindows) {
                        LeaseState::Starting
                    } else {
                        LeaseState::Running
                    }
                }
                Launch::Race => {
                    model.config = Ok(mapping(port, TARGET));
                    LeaseState::Exited(Err(Fault::Conflict))
                }
                Launch::Operator => LeaseState::Exited(Err(Fault::Operator)),
            };
            let (sender, receiver) = watch::channel(state);
            if matches!(model.launch, Launch::ColdWindows) {
                let sender = sender.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(8)).await;
                    sender.send_replace(LeaseState::Running);
                });
            }
            model.lease_state = Some(sender);
            let (stop, _) = tokio::sync::oneshot::channel();
            Ok(OwnedServeLease::new(stop, receiver))
        })
    }

    fn stop_owned<'a>(&'a self, lease: &'a mut OwnedServeLease) -> Effect<'a, Outcome<()>> {
        Box::pin(async move {
            let mut model = self.model.lock().unwrap();
            model.stops += 1;
            if model.cleanup_fails {
                return Err(Fault::Unreaped);
            }
            let preview_port = model.previews.iter().find_map(|(&port, preview)| {
                preview
                    .state
                    .subscribe()
                    .same_channel(&lease.state)
                    .then_some(port)
            });
            if let Some(port) = preview_port {
                let preview = model.previews.remove(&port).unwrap();
                preview.state.send_replace(LeaseState::Exited(Ok(())));
                return Ok(());
            }
            model.owned = None;
            if let Some(sender) = model.lease_state.take() {
                sender.send_replace(LeaseState::Exited(Ok(())));
            }
            Ok(())
        })
    }

    fn probe<'a>(&'a self, os: ClientOs, url: &'a str, proof: &'a str) -> Effect<'a, ProbeResult> {
        Box::pin(async move {
            let failure = {
                let mut model = self.model.lock().unwrap();
                model.probes.push((os, url.to_owned()));
                model.failure
            };
            let engine = self.engine.lock().unwrap().upgrade().unwrap();
            let (origin, id) = url.split_once(PROBE_PREFIX).unwrap();
            let host = origin.split_once("://").unwrap().1;
            let https = origin.starts_with("https://");
            assert_ne!(id, proof);
            if !https {
                // Enrollment remains closed while verification is in progress.
                if engine
                    .remote
                    .status(Some(&engine.path))
                    .unwrap()
                    .verified_at
                    .is_none()
                {
                    assert!(engine.remote.create_pairing(Some(&engine.path)).is_err());
                }
            }
            if matches!(
                (https, failure),
                (false, ProbeFailure::Local) | (true, ProbeFailure::Https)
            ) {
                return ProbeResult::Unreachable;
            }
            if https && matches!(failure, ProbeFailure::MissingPeer) {
                return ProbeResult::Proof;
            }
            let mut headers = HeaderMap::new();
            headers.insert("host", host.parse().unwrap());
            if https {
                headers.insert("x-forwarded-host", host.parse().unwrap());
                headers.insert("x-forwarded-proto", "https".parse().unwrap());
            }
            let peer = if https && matches!(failure, ProbeFailure::Relay) {
                "172.18.0.3:46310"
            } else if https {
                "127.0.0.2:46310"
            } else {
                "127.0.0.1:46310"
            }
            .parse()
            .unwrap();
            assert_eq!(
                engine.probe_response("wrong-challenge-id", &headers, Some(peer)),
                None
            );
            if engine.probe_response(id, &headers, Some(peer)).as_deref() == Some(proof) {
                ProbeResult::Proof
            } else {
                ProbeResult::Unreachable
            }
        })
    }

    fn now(&self) -> u64 {
        12_000 + self.elapsed.load(Ordering::Relaxed)
    }
    fn monotonic(&self) -> Instant {
        self.start + Duration::from_millis(self.elapsed.load(Ordering::Relaxed))
    }
    fn secret(&self) -> String {
        format!("{:043}", self.nonce.fetch_add(1, Ordering::Relaxed))
    }
    fn sleep(&self, delay: Duration) -> Effect<'_, ()> {
        Box::pin(async move {
            let use_timer = {
                let model = self.model.lock().unwrap();
                model.macos || matches!(model.launch, Launch::ColdWindows)
            };
            if use_timer {
                tokio::time::sleep(delay).await;
            } else {
                tokio::task::yield_now().await;
            }
            self.elapsed
                .fetch_add(delay.as_millis() as u64, Ordering::Relaxed);
        })
    }
}

struct Fixture {
    _temp: tempfile::TempDir,
    path: PathBuf,
    system: Arc<Fake>,
    engine: Arc<Engine>,
    remote: RemoteAccess,
}

impl Fixture {
    fn new(model: Model) -> Self {
        let temp = tempfile::tempdir().unwrap();
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = temp.path().to_owned();
        let system = Fake::with(model);
        let remote = RemoteAccess::default();
        let engine = Engine::new(
            system.clone(),
            remote.clone(),
            path.clone(),
            HOST.parse().unwrap(),
        );
        *system.engine.lock().unwrap() = Arc::downgrade(&engine);
        Self {
            _temp: temp,
            path,
            system,
            engine,
            remote,
        }
    }

    fn set(&self, enabled: bool, mode: Mode) {
        let (revision, _) = self.remote.desired(Some(&self.path)).unwrap();
        self.remote
            .update(Some(&self.path), revision, enabled, Some(mode), None)
            .unwrap();
    }

    async fn tick(&self) -> Value {
        let mut state = self.engine.state.lock().await;
        self.engine.reconcile(&mut state).await;
        serde_json::to_value(self.remote.status(Some(&self.path)).unwrap()).unwrap()
    }

    fn paired_allowed(&self) -> bool {
        self.remote.create_pairing(Some(&self.path)).is_ok()
    }

    fn foreign(&self) -> Value {
        self.system.model.lock().unwrap().config.clone().unwrap()
    }
}

fn preview_options(port: u16) -> crate::previews::Options {
    crate::previews::Options {
        target_port: port,
        path: Some("/docs?mode=mobile".into()),
        label: Some("Dev server".into()),
        rewrite_host: None,
    }
}

#[tokio::test]
async fn previews_allocate_only_free_ports_and_enforce_host_wide_limits() {
    use crate::previews::{Actor, Error, MAX_PREVIEWS};
    let fixture = Fixture::new(Model {
        config: Ok(json!({
            "TCP": {"10443": {"TCPForward": "127.0.0.1:5555"}},
            "Web": {"other.tailnet.ts.net:10444": {"Handlers": {"/": {"Text": "external"}}}},
            "AllowFunnel": {"box.tailnet.ts.net:10445": false},
            "Foreground": {"external": mapping(10446, "http://127.0.0.1:5556")},
        })),
        ..Model::default()
    });
    let (revision, _) = fixture.remote.desired(Some(&fixture.path)).unwrap();
    fixture
        .remote
        .update(
            Some(&fixture.path),
            revision,
            true,
            Some(Mode::Managed),
            Some(10447),
        )
        .unwrap();
    assert_eq!(fixture.tick().await["phase"], "ready");
    let engine = &fixture.engine;
    for port in [80, 3333] {
        assert!(matches!(
            engine
                .expose_preview(None, preview_options(port), Actor::Local, || true)
                .await,
            Err(Error::Invalid)
        ));
    }
    let mut invalid_path = preview_options(5000);
    invalid_path.path = Some("//outside.example".into());
    assert!(matches!(
        engine
            .expose_preview(None, invalid_path, Actor::Local, || true)
            .await,
        Err(Error::Invalid)
    ));
    assert!(matches!(
        engine
            .expose_preview(None, preview_options(5000), Actor::Local, || false)
            .await,
        Err(Error::Denied)
    ));

    for index in 0..MAX_PREVIEWS as u16 {
        let record = engine
            .expose_preview(
                Some(format!("project-{index}")),
                preview_options(5000 + index),
                Actor::Local,
                || true,
            )
            .await
            .unwrap();
        assert_eq!(record.public_port, 10448 + index);
        assert_eq!(
            record.url,
            format!(
                "https://box.tailnet.ts.net:{}/docs?mode=mobile",
                10448 + index
            )
        );
        assert!(record.rewrite_host);
        assert!(
            record
                .qr_svg_data_url
                .starts_with("data:image/svg+xml;base64,")
        );
    }
    assert!(matches!(
        engine
            .expose_preview(None, preview_options(7000), Actor::Local, || true)
            .await,
        Err(Error::Capacity)
    ));
    let (_, all) = engine.list_previews(None, || true).await.unwrap();
    assert_eq!(all.len(), MAX_PREVIEWS);
    assert!(matches!(
        engine
            .stop_preview(
                all[0].id.clone(),
                Some("different-project".into()),
                Actor::Local,
                || true
            )
            .await,
        Err(Error::Missing)
    ));
    assert_eq!(
        engine
            .list_previews(Some("project-0"), || true)
            .await
            .unwrap()
            .1
            .len(),
        1
    );
    engine.shutdown().await.unwrap();
    assert!(fixture.system.model.lock().unwrap().previews.is_empty());
}

#[tokio::test]
async fn previews_disable_on_drift_and_keep_the_failed_cleanup_route_closed() {
    use crate::previews::{Actor, Error};
    let fixture = Fixture::new(Model::default());
    assert!(matches!(
        fixture
            .engine
            .expose_preview(None, preview_options(5173), Actor::Local, || true)
            .await,
        Err(Error::Transport)
    ));
    fixture.set(true, Mode::Managed);
    assert_eq!(fixture.tick().await["phase"], "ready");
    let entry = fixture
        .engine
        .expose_preview(None, preview_options(5173), Actor::Local, || true)
        .await
        .unwrap();
    let local = fixture.system.model.lock().unwrap().previews[&entry.public_port].local;
    fixture.system.change(|model| model.cleanup_fails = true);
    fixture.set(false, Mode::Managed);
    fixture.tick().await;
    let reply = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("http://127.0.0.1:{local}/"))
        .send()
        .await
        .unwrap();
    assert_eq!(reply.status(), StatusCode::SERVICE_UNAVAILABLE);
    let (ready, records) = fixture.engine.list_previews(None, || true).await.unwrap();
    assert!(!ready);
    assert_eq!(records[0].status, "error");
    assert!(fixture.engine.shutdown().await.is_err());
    fixture.system.change(|model| model.cleanup_fails = false);
    fixture.engine.shutdown().await.unwrap();
    assert!(fixture.system.model.lock().unwrap().previews.is_empty());
}

#[tokio::test]
async fn previews_stop_forwarding_when_deck_lease_exits_before_recheck() {
    use crate::previews::Actor;
    let fixture = Fixture::new(Model::default());
    fixture.set(true, Mode::Managed);
    assert_eq!(fixture.tick().await["phase"], "ready");
    let upstream = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = upstream.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        axum::serve(
            upstream,
            axum::Router::new().fallback(|| async { StatusCode::NO_CONTENT }),
        )
        .await
        .unwrap();
    });
    let entry = fixture
        .engine
        .expose_preview(None, preview_options(port), Actor::Local, || true)
        .await
        .unwrap();
    let local = fixture.system.model.lock().unwrap().previews[&entry.public_port].local;
    let client = reqwest::Client::builder()
        .no_proxy()
        .pool_max_idle_per_host(0)
        .build()
        .unwrap();
    let url = format!("http://127.0.0.1:{local}/");
    assert_eq!(
        client.get(&url).send().await.unwrap().status(),
        StatusCode::NO_CONTENT
    );

    fixture.system.change(|model| {
        model
            .lease_state
            .as_ref()
            .unwrap()
            .send_replace(LeaseState::Exited(Err(Fault::Daemon)));
    });
    // The fixture only reconciles when explicitly ticked.
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if client
                .get(&url)
                .send()
                .await
                .is_ok_and(|reply| reply.status() == StatusCode::SERVICE_UNAVAILABLE)
            {
                break;
            }
        }
    })
    .await
    .expect("the shim must close even while the engine is busy");
    fixture.engine.shutdown().await.unwrap();
    server.abort();
}

#[tokio::test]
async fn previews_http_routes_allow_host_and_paired_device_and_deny_revoked_device() {
    let fixture = Fixture::new(Model::default());
    let app = App::with_browser_cookie(
        Store::open_memory(fixture.path.to_str().unwrap()).unwrap(),
        HOST.into(),
        "/missing".into(),
        None,
        "admin".into(),
        "recover".into(),
        "local-preview-fixture".into(),
    );
    app.browser_identity(Identity {
        remote: fixture.remote.clone(),
        local_state: Some(fixture.path.clone()),
        ..Identity::default()
    });
    app.remote_engine(fixture.engine.clone());
    let router = crate::server::router(app);
    let route = "/api/previews";
    let request = |method: Method, path: &str, device: Option<&str>, body: Option<Value>| {
        let peer = if device.is_some() {
            "127.0.0.2:46310"
        } else {
            "127.0.0.1:46310"
        };
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .extension(ConnectInfo(peer.parse::<SocketAddr>().unwrap()))
            .header("content-type", "application/json");
        if let Some(cookie) = device {
            req = req
                .header("host", "box.tailnet.ts.net")
                .header("origin", ORIGIN)
                .header("x-forwarded-host", "box.tailnet.ts.net")
                .header("x-forwarded-proto", "https")
                .header("tailscale-user-login", "phone@example.com")
                .header("cookie", cookie);
        } else {
            req = req
                .header("host", HOST)
                .header("origin", format!("http://{HOST}"))
                .header("cookie", "deck2_3333=local-preview-fixture");
        }
        req.body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
            .unwrap()
    };
    let call = |req| router.clone().oneshot(req);
    async fn payload(reply: axum::response::Response) -> Value {
        serde_json::from_slice(&to_bytes(reply.into_body(), 256 * 1024).await.unwrap()).unwrap()
    }
    let body = json!({"targetPort": 5173});
    let before = call(request(Method::POST, route, None, Some(body.clone())))
        .await
        .unwrap();
    let status = before.status();
    assert_eq!(before.headers()["cache-control"], "no-store");
    let denied = payload(before).await;
    assert_eq!(status, StatusCode::CONFLICT, "{denied}");
    assert_eq!(denied["code"], "preview-transport-unavailable");
    fixture.set(true, Mode::Managed);
    assert_eq!(fixture.tick().await["phase"], "ready");
    let denied = call(request(Method::GET, route, Some(""), None))
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    assert_eq!(denied.headers()["cache-control"], "no-store");

    let pairing = fixture.remote.create_pairing(Some(&fixture.path)).unwrap();
    let (device, cookie) = fixture
        .remote
        .redeem(
            Some(&fixture.path),
            request(Method::POST, "/pair", Some(""), None).headers(),
            Some("127.0.0.2".parse().unwrap()),
            super::super::PairSecret::Token(pairing.url.split_once("#pair=").unwrap().1),
            "Phone",
        )
        .unwrap();
    let cookie = cookie.split(';').next().unwrap();
    let local = call(request(Method::POST, route, None, Some(body.clone())))
        .await
        .unwrap();
    assert_eq!(local.status(), StatusCode::CREATED);
    let local_record = payload(local).await;
    assert_eq!(local_record["createdBy"], "local");
    let phone = call(request(
        Method::POST,
        route,
        Some(cookie),
        Some(body.clone()),
    ))
    .await
    .unwrap();
    assert_eq!(phone.status(), StatusCode::CREATED);
    let phone_record = payload(phone).await;
    assert_eq!(phone_record["createdBy"], device.id);
    assert_ne!(local_record["publicPort"], phone_record["publicPort"]);
    let list = call(request(Method::GET, route, Some(cookie), None))
        .await
        .unwrap();
    assert_eq!(list.status(), StatusCode::OK);
    assert_eq!(payload(list).await["previews"].as_array().unwrap().len(), 2);

    let phone_route = format!("{route}/{}", phone_record["id"].as_str().unwrap());
    let stop = call(request(Method::DELETE, &phone_route, Some(cookie), None))
        .await
        .unwrap();
    assert_eq!(stop.status(), StatusCode::OK);
    fixture
        .remote
        .revoke(Some(&fixture.path), &device.id)
        .unwrap();
    let local_route = format!("{route}/{}", local_record["id"].as_str().unwrap());
    for (method, path, body) in [
        (Method::GET, route, None),
        (Method::POST, route, Some(body)),
        (Method::DELETE, &local_route, None),
    ] {
        assert_eq!(
            call(request(method, path, Some(cookie), body))
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        call(request(Method::DELETE, &local_route, None, None))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    fixture.engine.shutdown().await.unwrap();
}

#[tokio::test]
async fn previews_mcp_dispatch_enforces_session_project_and_attempt_authority() {
    let fixture = Fixture::new(Model::default());
    let (_temp, app, bridge) = crate::session_mcp::tests::fixture().await;
    app.remote_engine(fixture.engine.clone());
    fixture.set(true, Mode::Managed);
    assert_eq!(fixture.tick().await["phase"], "ready");
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let call = |name, args| {
        client.post(bridge.config["url"].as_str().unwrap())
                .header("authorization", bridge.config["http_headers"]["Authorization"].as_str().unwrap())
                .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}}))
                .send()
    };
    let text = |value: &Value| {
        value["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let post = call(
        "deck_preview_expose",
        json!({"targetPort": 5173, "path": "/demo", "rewriteHost": false}),
    )
    .await
    .unwrap()
    .json::<Value>()
    .await
    .unwrap();
    assert_eq!(post["result"]["isError"], false, "{post}");
    let record: Value = serde_json::from_str(&text(&post)).unwrap();
    assert_eq!(record["url"], "https://box.tailnet.ts.net:10443/demo");
    assert_eq!(record["rewriteHost"], false);
    let other = fixture
        .engine
        .expose_preview(
            Some("other-project".into()),
            preview_options(6006),
            crate::previews::Actor::Local,
            || true,
        )
        .await
        .unwrap();
    let list = call("deck_preview_list", json!({}))
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let list: Value = serde_json::from_str(&text(&list)).unwrap();
    assert_eq!(list["previews"].as_array().unwrap().len(), 1);
    assert_eq!(list["previews"][0]["id"], record["id"]);
    let foreign = call("deck_preview_stop", json!({"id": other.id}))
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(foreign["result"]["isError"], true);
    assert!(text(&foreign).starts_with("preview-missing"));
    let stop = call("deck_preview_stop", json!({"id": record["id"]}))
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(stop["result"]["isError"], false);
    app.session_credentials.lock().unwrap().clear();
    let revoked = call("deck_preview_expose", json!({"targetPort": 5173}))
        .await
        .unwrap();
    assert_eq!(revoked.status(), StatusCode::FORBIDDEN);
    fixture.engine.shutdown().await.unwrap();
}

#[tokio::test]
async fn detection_and_node_state_table() {
    let scenarios = [
        (
            "missing",
            Model {
                local: None,
                ..Model::default()
            },
        ),
        (
            "interopUnavailable",
            Model {
                local: None,
                wsl: true,
                interop: true,
                ..Model::default()
            },
        ),
        (
            "daemonUnavailable",
            Model {
                local: Some(Err(Fault::Daemon)),
                ..Model::default()
            },
        ),
        (
            "starting",
            Model {
                local: Some(Ok(node("NoState"))),
                ..Model::default()
            },
        ),
        (
            "starting",
            Model {
                local: Some(Ok(node("Starting"))),
                ..Model::default()
            },
        ),
        (
            "stopped",
            Model {
                local: Some(Ok(node("Stopped"))),
                ..Model::default()
            },
        ),
        (
            "loginRequired",
            Model {
                local: Some(Ok(node("NeedsLogin"))),
                ..Model::default()
            },
        ),
        (
            "inUseOtherUser",
            Model {
                local: Some(Ok(node("InUseOtherUser"))),
                ..Model::default()
            },
        ),
        (
            "approvalRequired",
            Model {
                local: Some(Ok(node("NeedsMachineAuth"))),
                ..Model::default()
            },
        ),
        (
            "unsupported",
            Model {
                local: Some(Ok(node("UnknownFutureState"))),
                ..Model::default()
            },
        ),
        (
            "unsupported",
            Model {
                local: Some(Ok(json!({"unexpected":"shape"}))),
                ..Model::default()
            },
        ),
        (
            "unsupported",
            Model {
                client_version: "1.90.9".into(),
                ..Model::default()
            },
        ),
        (
            "unsupported",
            Model {
                config: Err(Fault::Unsupported),
                ..Model::default()
            },
        ),
        (
            "probeUnknown",
            Model {
                config: Err(Fault::Unknown),
                ..Model::default()
            },
        ),
        ("available", Model::default()),
    ];
    for (phase, model) in scenarios {
        let fixture = Fixture::new(model);
        assert_eq!(fixture.tick().await["phase"], phase);
        assert!(!fixture.paired_allowed());
        assert_eq!(fixture.system.model.lock().unwrap().starts, 0);
    }

    for (name, value, phase) in [
        (
            "CurrentTailnet",
            json!({"MagicDNSEnabled":false,"MagicDNSSuffix":"tailnet.ts.net"}),
            "dnsRequired",
        ),
        (
            "CurrentTailnet",
            json!({"MagicDNSEnabled":true,"MagicDNSSuffix":"different.ts.net"}),
            "dnsRequired",
        ),
        (
            "CertDomains",
            json!(["different.tailnet.ts.net"]),
            "httpsRequired",
        ),
        ("Version", json!("1.90.9"), "unsupported"),
    ] {
        let mut status = node("Running");
        status[name] = value;
        let fixture = Fixture::new(Model {
            local: Some(Ok(status)),
            ..Model::default()
        });
        assert_eq!(fixture.tick().await["phase"], phase);
    }

    for (url, valid) in [
        ("https://login.tailscale.com/a/token", true),
        ("https://login.tailscale.com.attacker.test/a/token", false),
        ("https://login.tailscale.com@attacker.test/a/token", false),
    ] {
        let mut status = node("NeedsLogin");
        status["AuthURL"] = json!(url);
        let fixture = Fixture::new(Model {
            local: Some(Ok(status)),
            ..Model::default()
        });
        assert_eq!(
            fixture
                .tick()
                .await
                .get("actionUrl")
                .and_then(Value::as_str),
            valid.then_some(url)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn review_regression_windows_watchdog_can_acknowledge_after_five_seconds() {
    let fixture = Fixture::new(Model {
        wsl: true,
        local: None,
        windows: Some(Ok(node("Running"))),
        launch: Launch::ColdWindows,
        ..Model::default()
    });
    fixture.set(true, Mode::Managed);
    assert_eq!(fixture.tick().await["phase"], "ready");
    assert!(fixture.paired_allowed());
}

#[tokio::test]
async fn windows_preference_and_uninspectable_nested_client() {
    for second in [
        Ok(node("Running")),
        Ok(node("Starting")),
        Err(Fault::Unknown),
    ] {
        let fixture = Fixture::new(Model {
            wsl: true,
            windows: Some(second),
            ..Model::default()
        });
        fixture.set(true, Mode::Managed);
        assert_eq!(fixture.tick().await["phase"], "nestedClients");
        assert!(!fixture.paired_allowed());
        assert_eq!(fixture.system.model.lock().unwrap().starts, 0);
    }
    let blocked = Fixture::new(Model {
        wsl: true,
        interop: true,
        ..Model::default()
    });
    assert_eq!(blocked.tick().await["phase"], "nestedClients");

    for (local, windows, backend) in [
        (
            Some(Ok(node("Stopped"))),
            Some(Ok(node("Running"))),
            "windows",
        ),
        (Some(Ok(node("Running"))), Some(Err(Fault::Daemon)), "wsl"),
        (Some(Ok(node("Running"))), None, "wsl"),
    ] {
        let fixture = Fixture::new(Model {
            wsl: true,
            local,
            windows,
            ..Model::default()
        });
        fixture.set(true, Mode::Managed);
        let status = fixture.tick().await;
        assert_eq!(status["phase"], "ready");
        assert_eq!(status["backend"], backend);
    }
}

#[tokio::test]
async fn foreground_acquisition_and_mutation_race_preserve_foreign_configuration() {
    let mut subpaths = mapping(443, TARGET);
    subpaths["Web"]["box.tailnet.ts.net:443"]["Handlers"]["/other"] =
        json!({"Proxy":"http://127.0.0.1:9999"});
    let mut overlapping = mapping(443, TARGET);
    overlapping["Foreground"]["exact"] = mapping(443, TARGET);
    let mut with_funnel = overlapping.clone();
    with_funnel["Foreground"]["funnel"] = json!({
        "AllowFunnel": {"box.tailnet.ts.net:443": true}
    });
    let mut unreadable = with_funnel.clone();
    unreadable["Foreground"]["invalid"] = json!({"UnknownField": true});
    for (foreign, issue, alternate) in [
        (mapping(443, TARGET), "portConflict", Some(8443)),
        (overlapping, "probeUnknown", None),
        (with_funnel, "funnelConflict", Some(8443)),
        (unreadable, "probeUnknown", None),
        (
            json!({"Foreground":{"deck-one":subpaths}}),
            "portConflict",
            Some(8443),
        ),
        (
            json!({"AllowFunnel":{"box.tailnet.ts.net:443":true},"TCP":{"8443":{"HTTP":true}}}),
            "funnelConflict",
            None,
        ),
        (
            json!({"TCP":{"443":{"NewProtocol":true}}}),
            "probeUnknown",
            None,
        ),
    ] {
        let fixture = Fixture::new(Model {
            config: Ok(foreign.clone()),
            ..Model::default()
        });
        fixture.set(true, Mode::Managed);
        let status = fixture.tick().await;
        assert_eq!(status["phase"], issue);
        assert_eq!(
            status.get("alternatePort").and_then(Value::as_u64),
            alternate
        );
        assert_eq!(fixture.foreign(), foreign);
        assert!(!fixture.paired_allowed());
        assert_eq!(fixture.system.model.lock().unwrap().starts, 0);
    }
    let fixture = Fixture::new(Model {
        launch: Launch::Race,
        ..Model::default()
    });
    fixture.set(true, Mode::Managed);
    assert_eq!(fixture.tick().await["phase"], "portConflict");
    assert_eq!(fixture.foreign(), mapping(443, TARGET));
    assert!(!fixture.paired_allowed());
    assert!(fixture.system.model.lock().unwrap().owned.is_none());

    let fixture = Fixture::new(Model {
        launch: Launch::Operator,
        ..Model::default()
    });
    fixture.set(true, Mode::Managed);
    assert_eq!(fixture.tick().await["phase"], "operatorRequired");
    assert!(!fixture.paired_allowed());
}

#[tokio::test]
async fn windows_hops_are_independent_and_require_axum_peer() {
    for (failure, issue, count) in [
        (ProbeFailure::Local, "loopbackHop", 1),
        (ProbeFailure::Https, "httpsHop", 2),
        (ProbeFailure::MissingPeer, "httpsHop", 2),
        (ProbeFailure::Relay, "nonLoopbackRelay", 2),
    ] {
        let fixture = Fixture::new(Model {
            local: None,
            windows: Some(Ok(node("Running"))),
            wsl: true,
            failure,
            ..Model::default()
        });
        fixture.set(true, Mode::Managed);
        let status = fixture.tick().await;
        assert_eq!(status["phase"], "unreachable");
        assert_eq!(status["issue"], issue);
        assert!(!fixture.paired_allowed());
        let model = fixture.system.model.lock().unwrap();
        assert_eq!(model.probes.len(), count);
        assert!(model.probes.iter().all(|(os, _)| *os == ClientOs::Windows));
        assert!(model.probes[0].1.starts_with(TARGET));
        if count == 2 {
            assert!(model.probes[1].1.starts_with(ORIGIN));
        }
    }
}

#[tokio::test]
async fn cleanup_fences_reacquisition_and_manual_is_never_owned() {
    let fixture = Fixture::new(Model::default());
    fixture.set(true, Mode::Managed);
    assert_eq!(fixture.tick().await["phase"], "ready");
    assert!(fixture.paired_allowed());
    fixture.system.change(|model| model.cleanup_fails = true);
    fixture.set(false, Mode::Managed);
    assert!(!fixture.paired_allowed());
    assert_eq!(fixture.tick().await["phase"], "cleanupPending");
    fixture.set(true, Mode::Managed);
    assert_eq!(fixture.tick().await["phase"], "cleanupPending");
    assert_eq!(fixture.system.model.lock().unwrap().starts, 1);
    fixture.system.change(|model| model.cleanup_fails = false);
    assert_eq!(fixture.tick().await["phase"], "ready");

    let manual = Fixture::new(Model {
        config: Ok(mapping(443, TARGET)),
        ..Model::default()
    });
    manual.set(true, Mode::Manual);
    assert_eq!(manual.tick().await["phase"], "ready");
    assert!(manual.paired_allowed());
    manual.set(false, Mode::Manual);
    assert_eq!(manual.tick().await["phase"], "disabled");
    assert!(!manual.paired_allowed());
    assert_eq!(manual.foreign(), mapping(443, TARGET));
    manual.engine.shutdown().await.unwrap();
    let manual = manual.system.model.lock().unwrap();
    assert_eq!((manual.starts, manual.stops), (0, 0));
}

#[tokio::test]
async fn restart_reacquires_and_node_change_requires_fresh_local_confirmation() {
    let fixture = Fixture::new(Model::default());
    fixture.set(true, Mode::Managed);
    assert_eq!(fixture.tick().await["phase"], "ready");
    fixture.engine.shutdown().await.unwrap();
    assert!(!fixture.paired_allowed());
    assert!(fixture.system.model.lock().unwrap().owned.is_none());

    let remote = RemoteAccess::default();
    let engine = Engine::new(
        fixture.system.clone(),
        remote.clone(),
        fixture.path.clone(),
        HOST.parse().unwrap(),
    );
    *fixture.system.engine.lock().unwrap() = Arc::downgrade(&engine);
    let fixture = Fixture {
        engine,
        remote,
        ..fixture
    };
    assert!(!fixture.paired_allowed());
    assert_eq!(fixture.tick().await["phase"], "ready");
    assert_eq!(fixture.system.model.lock().unwrap().starts, 2);
    fixture.system.change(|model| {
        model.local.as_mut().unwrap().as_mut().unwrap()["Self"]["ID"] = json!("node-two")
    });
    let drift = fixture.tick().await;
    assert_eq!(drift["issue"], "identityChanged");
    assert!(!fixture.paired_allowed());
    assert!(fixture.system.model.lock().unwrap().owned.is_none());
    fixture.system.change(|model| {
        model.local.as_mut().unwrap().as_mut().unwrap()["Self"]["ID"] = json!("node-three");
    });
    let newer = fixture.tick().await;
    assert_eq!(newer["issue"], "identityChanged");
    assert_ne!(newer["revision"], drift["revision"]);
    assert_eq!(
        fixture.remote.update_confirming(
            Some(&fixture.path),
            drift["revision"].as_u64().unwrap(),
            true,
            None,
            None,
            true
        ),
        Err("remote-stale")
    );
    assert!(!fixture.paired_allowed());
    fixture
        .remote
        .update_confirming(
            Some(&fixture.path),
            newer["revision"].as_u64().unwrap(),
            true,
            None,
            None,
            true,
        )
        .unwrap();
    assert_eq!(fixture.tick().await["phase"], "ready");
    assert!(fixture.paired_allowed());
}

#[tokio::test]
async fn lease_exit_closes_admission_before_next_reconcile() {
    let fixture = Fixture::new(Model::default());
    fixture.set(true, Mode::Managed);
    assert_eq!(fixture.tick().await["phase"], "ready");
    assert!(fixture.paired_allowed());
    fixture.system.change(|model| {
        model
            .lease_state
            .as_ref()
            .unwrap()
            .send_replace(LeaseState::Stopping);
    });
    assert!(!fixture.paired_allowed());
    let status = serde_json::to_value(fixture.remote.status(Some(&fixture.path)).unwrap()).unwrap();
    assert_eq!(status["phase"], "drifted");
    assert!(status["verifiedAt"].is_null());
}

#[tokio::test]
async fn probe_route_is_narrow_no_store_and_captures_real_peer() {
    let fixture = Fixture::new(Model::default());
    fixture.set(true, Mode::Managed);
    let identity = Identity {
        remote: fixture.remote.clone(),
        local_state: Some(fixture.path.clone()),
        ..Identity::default()
    };
    let app = App::new(
        Store::open(&fixture.path.join("test.db"), "remote-test").unwrap(),
        HOST.into(),
        "/bin/false".into(),
        None,
        "admin".into(),
        "recovery".into(),
    );
    app.remote_engine(fixture.engine.clone());
    app.browser_identity(identity);
    let router = crate::server::router(app);
    let revision = fixture.remote.desired(Some(&fixture.path)).unwrap().0;
    let id = "I".repeat(43);
    let request = |uri: &str| {
        Request::builder()
            .uri(uri)
            .header("host", "box.tailnet.ts.net")
            .header("x-forwarded-host", "box.tailnet.ts.net")
            .header("x-forwarded-proto", "https")
            .extension(ConnectInfo(
                "127.0.0.2:44310".parse::<SocketAddr>().unwrap(),
            ))
            .body(Body::empty())
            .unwrap()
    };
    let uri = format!("{PROBE_PREFIX}{id}");
    assert_eq!(
        router
            .clone()
            .oneshot(request(&uri))
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    let proof = "P".repeat(43);
    fixture.engine.probe.expect_https(
        revision,
        id.clone(),
        proof.clone(),
        fixture.system.monotonic(),
        VerifiedProxy {
            backend: "windows".into(),
            peer: Ipv4Addr::LOCALHOST.into(),
            node_id: "node-one".into(),
            origin: ORIGIN.into(),
            verified_at: 0,
        },
    );
    assert_eq!(
        router
            .clone()
            .oneshot(request(&format!("{uri}/sibling")))
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    let response = router.clone().oneshot(request(&uri)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(
        to_bytes(response.into_body(), 64).await.unwrap().as_ref(),
        proof.as_bytes()
    );
    assert_eq!(
        fixture.engine.probe.captured_peer(),
        Some("127.0.0.2".parse().unwrap())
    );
    assert!(!fixture.paired_allowed());
    fixture.set(false, Mode::Managed);
    assert_eq!(
        router.oneshot(request(&uri)).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
}

impl Fixture {
    fn mac_worker(local: Option<Outcome<Value>>) -> (Self, watch::Receiver<()>) {
        let fixture = Self::new(Model {
            macos: true,
            local,
            ..Model::default()
        });
        fixture.set(true, Mode::Managed);
        let checks = fixture.engine.checked.subscribe();
        fixture.engine.start();
        fixture.engine.start();
        (fixture, checks)
    }

    fn assert_processes(&self, starts: u32, stops: u32) {
        let model = self.system.model.lock().unwrap();
        assert_eq!((model.starts, model.stops), (starts, stops));
    }
}

async fn next_check(checks: &mut watch::Receiver<()>) {
    tokio::time::timeout(Duration::from_secs(31), checks.changed())
        .await
        .expect("worker parked")
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn mac_worker_recovers_after_prolonged_discovery_failures() {
    let mut dns = node("Running");
    dns["Self"]["DNSName"] = json!("");
    let mut https = node("Running");
    https["CertDomains"] = json!([]);
    for local in [
        Some(Ok(node("Starting"))),
        Some(Err(Fault::Daemon)),
        None,
        Some(Ok(node("Stopped"))),
        Some(Ok(node("NeedsLogin"))),
        Some(Ok(node("NeedsMachineAuth"))),
        Some(Ok(dns)),
        Some(Ok(https)),
    ] {
        let (fixture, mut checks) = Fixture::mac_worker(local);
        next_check(&mut checks).await;
        for delay in [1, 2, 4, 8, 16, 30, 30] {
            let before = tokio::time::Instant::now();
            next_check(&mut checks).await;
            assert_eq!(before.elapsed(), Duration::from_secs(delay));
        }
        fixture.assert_processes(0, 0);
        fixture
            .system
            .change(|model| model.local = Some(Ok(node("Running"))));
        next_check(&mut checks).await;
        assert!(fixture.paired_allowed());
        next_check(&mut checks).await;
        fixture.assert_processes(1, 0);
        fixture.engine.shutdown().await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn mac_worker_rechecks_network_and_replaces_only_lost_listeners() {
    let (fixture, mut checks) = Fixture::mac_worker(Some(Ok(node("Running"))));
    next_check(&mut checks).await;
    assert!(fixture.paired_allowed());
    fixture
        .system
        .change(|model| model.failure = ProbeFailure::Https);
    for _ in 0..7 {
        next_check(&mut checks).await;
        assert!(!fixture.paired_allowed());
    }
    fixture
        .system
        .change(|model| model.failure = ProbeFailure::None);
    next_check(&mut checks).await;
    assert!(fixture.paired_allowed());
    fixture.assert_processes(1, 0);
    fixture.system.change(|model| model.owned = None);
    next_check(&mut checks).await;
    assert!(!fixture.paired_allowed());
    fixture.assert_processes(1, 1);
    next_check(&mut checks).await;
    assert!(fixture.paired_allowed());
    fixture.assert_processes(2, 1);
    fixture.system.change(|model| {
        model.local = Some(Err(Fault::Daemon));
        model
            .lease_state
            .as_ref()
            .unwrap()
            .send_replace(LeaseState::Exited(Ok(())));
    });
    for _ in 0..7 {
        next_check(&mut checks).await;
        assert!(!fixture.paired_allowed());
    }
    fixture
        .system
        .change(|model| model.local = Some(Ok(node("Running"))));
    next_check(&mut checks).await;
    assert!(fixture.paired_allowed());
    fixture.assert_processes(3, 2);
    fixture.engine.shutdown().await.unwrap();
}

async fn assert_parked(checks: &mut watch::Receiver<()>) {
    assert!(
        tokio::time::timeout(Duration::from_secs(65), checks.changed())
            .await
            .is_err()
    );
}

#[tokio::test(start_paused = true)]
async fn mac_worker_respects_foreign_routes_and_identity_confirmation() {
    let (fixture, mut checks) = Fixture::mac_worker(Some(Err(Fault::Daemon)));
    next_check(&mut checks).await;
    for config in [
        json!({"Foreground": {"external": mapping(443, TARGET), "other": mapping(8443, TARGET)}}),
        mapping(443, "http://127.0.0.1:9999"),
        json!({"AllowFunnel": {"box.tailnet.ts.net:443": true}}),
    ] {
        fixture.system.change(|model| {
            model.local = Some(Ok(node("Running")));
            model.config = Ok(config.clone());
        });
        next_check(&mut checks).await;
        assert!(!fixture.paired_allowed());
        fixture.assert_processes(0, 0);
        assert_eq!(fixture.foreign(), config);
    }
    fixture.system.change(|model| model.config = Ok(json!({})));
    next_check(&mut checks).await;
    assert!(fixture.paired_allowed());
    let mut replacement = node("Running");
    replacement["Self"]["ID"] = json!("node-two");
    fixture
        .system
        .change(|model| model.local = Some(Ok(replacement)));
    next_check(&mut checks).await;
    assert!(!fixture.paired_allowed());
    assert_parked(&mut checks).await;
    fixture.assert_processes(1, 1);
    fixture.engine.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn mac_worker_stays_disabled_after_reconnect() {
    let (fixture, mut checks) = Fixture::mac_worker(Some(Ok(node("Stopped"))));
    next_check(&mut checks).await;
    fixture.set(false, Mode::Managed);
    fixture.engine.refresh();
    next_check(&mut checks).await;
    fixture
        .system
        .change(|model| model.local = Some(Ok(node("Running"))));
    assert_parked(&mut checks).await;
    fixture.assert_processes(0, 0);
    fixture.engine.shutdown().await.unwrap();
}
