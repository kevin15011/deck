//! Reconciles the locally approved transport with observed Tailscale state.
use super::{
    Desired, Mode, Observation, RemoteAccess, TransportStatus, VerifiedProxy, direct_local,
    remote_port,
    system::{
        Client, ClientOs, Fault, LeaseState, MACOS_APP_CLI, NodeStatus, Outcome, OwnedServeLease,
        PlatformAndClients, ProbeResult, RemoteSystem, ServeConfig, ServiceManager, System,
        WINDOWS_FOREGROUND_STARTUP,
    },
    valid_node, validate_proxy,
};
use axum::http::{HeaderMap, Method};
use serde_json::Value;
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{Notify, watch};

mod preview;

pub(crate) const PROBE_PREFIX: &str = "/_deck2/remote-probe/";
const MINIMUM_VERSION: (u64, u64, u64) = (1, 92, 0);
const NORMAL_POLL: Duration = Duration::from_secs(5);
const REFRESH_WINDOW: Duration = Duration::from_secs(1);
const PROBE_TTL: Duration = Duration::from_secs(12);
const ALTERNATE_PORT: u16 = 8443;
const DNS_SETTINGS: &str = "https://login.tailscale.com/admin/dns";

#[derive(Clone)]
struct Report {
    status: TransportStatus,
    info: Observation,
    preview_route: Option<(Candidate, ServeConfig)>,
}

impl Report {
    fn phase(phase: &str, step: impl Into<String>) -> Self {
        Self {
            status: TransportStatus {
                phase: phase.into(),
                issue: None,
                step: Some(step.into()),
                verified: None,
            },
            info: Observation::default(),
            preview_route: None,
        }
    }

    fn issue(phase: &str, issue: &str, step: impl Into<String>) -> Self {
        let mut report = Self::phase(phase, step);
        report.status.issue = Some(issue.into());
        report
    }

    fn action(mut self, url: &str) -> Self {
        self.info.action_url = Some(url.to_owned());
        self
    }

    fn shell(mut self, os: ClientOs) -> Self {
        self.info.shell = Some(if os == ClientOs::Windows {
            "PowerShell"
        } else {
            os.label()
        });
        self
    }

    fn command(mut self, os: ClientOs, command: impl Into<String>) -> Self {
        self.info.command = Some(command.into());
        self.shell(os)
    }

    fn candidate(mut self, candidate: &Candidate) -> Self {
        self.info.candidate = Some(candidate.proxy(Ipv4Addr::LOCALHOST.into(), 0));
        self
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Candidate {
    client: Client,
    node_id: String,
    origin: String,
    dns: String,
    port: u16,
}

impl Candidate {
    fn proxy(&self, peer: IpAddr, verified_at: u64) -> VerifiedProxy {
        VerifiedProxy {
            backend: self.client.os.backend().into(),
            peer,
            node_id: self.node_id.clone(),
            origin: self.origin.clone(),
            verified_at,
        }
    }

    fn command(&self, local_port: u16) -> String {
        let prefix = if self.client.os == ClientOs::Windows {
            ""
        } else {
            "sudo "
        };
        format!(
            "{prefix}{} serve --https={} --set-path=/ http://127.0.0.1:{local_port}",
            self.client.os.cli(),
            self.port
        )
    }

    fn matches_binding(&self, desired: &Desired) -> bool {
        let Some(origin) = desired.origin.as_ref() else {
            return true;
        };
        if desired.node_id.as_deref() != Some(&self.node_id)
            || desired.backend.as_deref() != Some(self.client.os.backend())
        {
            return false;
        }
        if origin == &self.origin {
            return true;
        }
        // A local publicPort change authorizes a different port on the same node and DNS name.
        desired.public_port == Some(self.port)
            && remote_port(origin) != Some(self.port)
            && reqwest::Url::parse(origin).is_ok_and(|url| url.host_str() == Some(&self.dns))
    }
}

fn https_origin(host: &str, port: u16) -> String {
    if port == 443 {
        format!("https://{host}")
    } else {
        format!("https://{host}:{port}")
    }
}

fn dns_name(raw: &str) -> Option<String> {
    let host = raw.strip_suffix('.').unwrap_or(raw).to_ascii_lowercase();
    (host.len() <= 253
        && host.ends_with(".ts.net")
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        }))
    .then_some(host)
}

fn auth_url(raw: &str) -> Option<&str> {
    let url = reqwest::Url::parse(raw).ok()?;
    (raw.len() <= 2048
        && !raw.chars().any(|c| c.is_whitespace() || c.is_control())
        && raw.starts_with("https://")
        && url.scheme() == "https"
        && matches!(
            url.host_str(),
            Some("login.tailscale.com" | "controlplane.tailscale.com")
        )
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(raw)
}

fn supported(raw: &str) -> bool {
    // Tailscale long versions add git/build identifiers with '-' or '+'.
    let Some(core) = raw.trim().split(['-', '+']).next() else {
        return false;
    };
    semver::Version::parse(core).is_ok_and(|v| {
        v.minor % 2 == 0 && v.major == 1 && (v.major, v.minor, v.patch) >= MINIMUM_VERSION
    })
}

const MACOS_DOWNLOAD: &str = "https://tailscale.com/download/mac";

fn fault(
    fault: Fault,
    os: ClientOs,
    service_manager: ServiceManager,
    path: Option<&Path>,
) -> Report {
    let cli = os.cli();
    match fault {
        Fault::Daemon => {
            match os {
                ClientOs::Windows => Report::issue("daemonUnavailable", "daemonUnavailable", "Start the Tailscale service in elevated PowerShell.")
                    .command(os, "Start-Service Tailscale"),
                ClientOs::Macos => {
                    let report = Report::issue("daemonUnavailable", "daemonUnavailable", "Start Tailscale on macOS.")
                        .shell(os)
                        .action(MACOS_DOWNLOAD);
                    let canonical = path.and_then(|path| path.canonicalize().ok());
                    let paths = [path, canonical.as_deref()];
                    if paths.iter().flatten().any(|path| *path == Path::new(MACOS_APP_CLI)) {
                        report.command(os, "open -a Tailscale")
                    } else if paths.iter().flatten().any(|path| path.starts_with("/opt/homebrew") || path.starts_with("/usr/local")) {
                        report.command(os, "sudo brew services start tailscale")
                    } else {
                        report
                    }
                }
                _ if service_manager == ServiceManager::Systemd => Report::issue("daemonUnavailable", "daemonUnavailable", "Start the Tailscale service.")
                    .command(os, "sudo systemctl enable --now tailscaled"),
                _ => Report::issue("daemonUnavailable", "daemonUnavailable", "Start tailscaled using your distribution's service instructions.").shell(os),
            }
        }
        Fault::Interop => Report::issue("interopUnavailable", "interopUnavailable",
            "Check the Windows Tailscale client and restore Windows interop for this WSL distribution.")
            .command(ClientOs::Windows, "tailscale.exe status --json")
            .action("https://tailscale.com/download/windows"),
        Fault::Unsupported => Report::issue("unsupported", "unsupported",
            "Check that both Tailscale CLI and daemon support foreground Serve, and that Serve configuration is writable.")
            .command(os, format!("{cli} status --json")),
        Fault::Conflict => Report::issue("portConflict", "portConflict",
            "Serve changed while Deck was configuring the port.")
            .command(os, format!("{cli} serve status --json")),
        _ => Report::issue("probeUnknown", "probeUnknown",
            "Tailscale returned an unreadable response or timed out.")
            .command(os, format!("{cli} status --json")),
    }
}

fn evaluate_node(
    client: Client,
    node: NodeStatus,
    port: u16,
    service_manager: ServiceManager,
) -> Result<Candidate, Report> {
    let os = client.os;
    let cli = os.cli();
    match node.backend_state.as_str() {
        "Running" => {}
        "Starting" | "NoState" => {
            return Err(Report::issue(
                "starting",
                "starting",
                format!(
                    "Tailscale is starting. Wait briefly, then run {cli} status --json and Re-check."
                ),
            ));
        }
        "InUseOtherUser" => {
            return Err(Report::issue(
                "inUseOtherUser",
                "inUseOtherUser",
                "Tailscale is in use by a different Windows user. Open Tailscale as that user or select the appropriate user in the tray.",
            ));
        }
        "NeedsLogin" | "Stopped" => {
            let phase = if node.backend_state == "Stopped" {
                "stopped"
            } else {
                "loginRequired"
            };
            let (step, command) = match os {
                ClientOs::Windows => (
                    "Start Tailscale in PowerShell or sign in from the tray.",
                    "tailscale.exe up",
                ),
                _ if node.have_node_key || phase == "stopped" => {
                    ("Start Tailscale in your terminal.", "tailscale up")
                }
                _ => (
                    "Start Tailscale and grant your user operator access.",
                    r#"sudo tailscale up --operator="$USER""#,
                ),
            };
            let report = Report::issue(phase, phase, step).command(os, command);
            return Err(auth_url(&node.auth_url)
                .map_or_else(|| report.clone(), |url| report.clone().action(url)));
        }
        "NeedsMachineAuth" => {
            return Err(Report::issue(
                "approvalRequired",
                "approvalRequired",
                "Approve this device in the Tailscale admin console.",
            )
            .action("https://login.tailscale.com/admin/machines"));
        }
        _ => return Err(fault(Fault::Unsupported, os, service_manager, None)),
    }
    let Some(own) = node.own_node.filter(|own| valid_node(&own.id)) else {
        return Err(fault(Fault::Unsupported, os, service_manager, None));
    };
    let Some(dns) = dns_name(&own.dns_name).filter(|dns| {
        node.current_tailnet.as_ref().is_some_and(|tailnet| {
            tailnet.magic_dns_enabled
                && dns_name(&tailnet.magic_dns_suffix).is_some_and(|suffix| {
                    dns.strip_suffix(&suffix)
                        .is_some_and(|prefix| prefix.ends_with('.'))
                })
        })
    }) else {
        return Err(Report::issue(
            "dnsRequired",
            "dnsRequired",
            "Enable MagicDNS and confirm that this device has a DNS name in this tailnet.",
        )
        .action(DNS_SETTINGS));
    };
    if !node
        .cert_domains
        .iter()
        .any(|name| dns_name(name).as_ref() == Some(&dns))
    {
        return Err(Report::issue(
            "httpsRequired",
            "httpsRequired",
            "Enable HTTPS certificates in the Tailscale admin console.",
        )
        .action(DNS_SETTINGS));
    }
    if !supported(&node.version) {
        return Err(fault(Fault::Unsupported, os, service_manager, None));
    }
    Ok(Candidate {
        client,
        node_id: own.id,
        origin: https_origin(&dns, port),
        dns,
        port,
    })
}

fn possibly_live(status: &Outcome<NodeStatus>) -> bool {
    match status {
        Ok(node) => !matches!(
            node.backend_state.as_str(),
            "Stopped" | "NeedsLogin" | "NeedsMachineAuth"
        ),
        Err(Fault::Daemon) => false,
        Err(_) => true,
    }
}

fn client_location(client: &Client, status: &Outcome<NodeStatus>) -> String {
    let name = status
        .as_ref()
        .ok()
        .and_then(|node| node.own_node.as_ref())
        .and_then(|node| {
            dns_name(&node.dns_name).or_else(|| {
                (node.host_name.len() <= 63
                    && !node.host_name.is_empty()
                    && node
                        .host_name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-'))
                .then(|| node.host_name.clone())
            })
        });
    let location: String = client
        .path
        .to_string_lossy()
        .chars()
        .filter(|c| !c.is_control())
        .take(256)
        .collect();
    match name {
        Some(name) => format!("{} ({location}, {name})", client.os.label()),
        None => format!("{} ({location})", client.os.label()),
    }
}

async fn select_client(
    system: &dyn RemoteSystem,
    platform: &PlatformAndClients,
) -> Result<(Client, NodeStatus), Report> {
    let inspect = |client: Option<&Client>| {
        let client = client.cloned();
        async move {
            let client = client?;
            let status = system.status(&client).await;
            Some((client, status))
        }
    };
    let (windows, local) = tokio::join!(
        inspect(platform.windows.as_ref()),
        inspect(platform.local.as_ref())
    );
    let might_run = |value: &Option<(Client, Outcome<NodeStatus>)>| {
        value
            .as_ref()
            .is_some_and(|(_, status)| possibly_live(status))
    };
    if (platform.windows_uninspectable || might_run(&windows))
        && (platform.local_uninspectable || might_run(&local))
    {
        let local = local.as_ref().map_or_else(
            || "WSL (local daemon socket present, CLI unavailable)".into(),
            |(client, status)| client_location(client, status),
        );
        let windows = windows.as_ref().map_or_else(
            || "Windows (uninspectable)".into(),
            |(client, status)| client_location(client, status),
        );
        return Err(Report::issue(
            "nestedClients",
            "nestedClients",
            format!(
                "{windows} and {local} may both be active. To use Windows, run sudo tailscale down in WSL, then Re-check."
            ),
        ));
    }
    let running = |value: &Option<(Client, Outcome<NodeStatus>)>| {
        value.as_ref().is_some_and(|(_, status)| {
            status.as_ref().is_ok_and(|node| {
                matches!(
                    node.backend_state.as_str(),
                    "Running" | "Starting" | "NoState"
                )
            })
        })
    };
    let selected = if running(&local) && !running(&windows) {
        local
    } else {
        windows.or(local)
    };
    if platform.windows_uninspectable {
        return Err(fault(
            Fault::Interop,
            ClientOs::Windows,
            platform.service_manager,
            None,
        ));
    }
    if platform.local_uninspectable {
        return Err(fault(
            Fault::Unknown,
            ClientOs::Wsl,
            platform.service_manager,
            None,
        ));
    }
    let Some((client, node)) = selected else {
        let (os, url) = if platform.wsl {
            (ClientOs::Windows, "https://tailscale.com/download/windows")
        } else if platform.service_manager == ServiceManager::Launchd {
            (ClientOs::Macos, MACOS_DOWNLOAD)
        } else {
            (ClientOs::Linux, "https://tailscale.com/download/linux")
        };
        return Err(Report::issue(
            "missing",
            "missing",
            format!("Install Tailscale on {} and Re-check.", os.label()),
        )
        .shell(os)
        .action(url));
    };
    let node =
        node.map_err(|err| fault(err, client.os, platform.service_manager, Some(&client.path)))?;
    Ok((client, node))
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Mapping {
    Free,
    Exact(Owner),
    Conflict(Owner),
    Funnel(Owner),
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Owner {
    Background,
    Foreground(String),
}

impl Owner {
    fn label(&self) -> &'static str {
        match self {
            Self::Background => "background",
            Self::Foreground(_) => "foreground",
        }
    }
}

fn map(value: Option<&Value>) -> Result<Option<&serde_json::Map<String, Value>>, ()> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_object().map(Some).ok_or(()),
    }
}

fn parse_host_port(value: &str) -> Result<(String, u16), ()> {
    let (host, port) = value.rsplit_once(':').ok_or(())?;
    let port = port
        .parse::<u16>()
        .ok()
        .filter(|port| *port > 0)
        .ok_or(())?;
    if host.is_empty() {
        return Err(());
    }
    Ok((host.trim_end_matches('.').to_ascii_lowercase(), port))
}

fn inspect_config(
    config: &Value,
    owner: &Owner,
    candidate: &Candidate,
    target: &str,
) -> Result<Mapping, ()> {
    let Some(config) = map(Some(config))? else {
        return Ok(Mapping::Free);
    };
    if config.keys().any(|key| {
        !matches!(
            key.as_str(),
            "TCP" | "Web" | "AllowFunnel" | "Foreground" | "Services"
        )
    }) {
        return Err(());
    }
    if owner != &Owner::Background
        && map(config.get("Foreground"))?.is_some_and(|nested| !nested.is_empty())
    {
        return Err(());
    }
    // Tailnet Service VIPs are separate from node Serve listeners.
    map(config.get("Services"))?;
    if let Some(funnel) = map(config.get("AllowFunnel"))? {
        for (key, enabled) in funnel {
            if parse_host_port(key)?.1 == candidate.port && enabled.as_bool().ok_or(())? {
                return Ok(Mapping::Funnel(owner.clone()));
            }
        }
    }
    let mut tcp = None;
    if let Some(ports) = map(config.get("TCP"))? {
        for (key, handler) in ports {
            let port = key.parse::<u16>().ok().filter(|port| *port > 0).ok_or(())?;
            if port == candidate.port && tcp.replace(handler).is_some() {
                return Err(());
            }
        }
    }
    let mut web = Vec::new();
    if let Some(hosts) = map(config.get("Web"))? {
        for (key, handler) in hosts {
            let (host, port) = parse_host_port(key)?;
            if port == candidate.port {
                web.push((host, handler));
            }
        }
    }
    let Some(tcp) = tcp else {
        return Ok(if web.is_empty() {
            Mapping::Free
        } else {
            Mapping::Unknown
        });
    };
    let tcp = tcp.as_object().ok_or(())?;
    if tcp.keys().any(|key| {
        !matches!(
            key.as_str(),
            "HTTPS" | "HTTP" | "TCPForward" | "TerminateTLS" | "ProxyProtocol"
        )
    }) {
        return Err(());
    }
    if tcp.len() != 1 || tcp.get("HTTPS") != Some(&Value::Bool(true)) {
        return Ok(Mapping::Conflict(owner.clone()));
    }
    let [(host, web)] = web.as_slice() else {
        return Ok(Mapping::Conflict(owner.clone()));
    };
    let web = web.as_object().ok_or(())?;
    if web.keys().any(|k| k != "Handlers") {
        return Err(());
    }
    let handlers = map(web.get("Handlers"))?.ok_or(())?;
    let exact = match handlers.get("/").and_then(Value::as_object) {
        Some(root) if host == &candidate.dns && handlers.len() == 1 => {
            if root
                .keys()
                .any(|k| !matches!(k.as_str(), "Proxy" | "Path" | "Text" | "AcceptAppCaps"))
            {
                return Err(());
            }
            root.len() == 1
                && root
                    .get("Proxy")
                    .and_then(Value::as_str)
                    .is_some_and(|proxy| proxy == target || proxy.strip_suffix('/') == Some(target))
        }
        _ => false,
    };
    Ok(if exact {
        Mapping::Exact(owner.clone())
    } else {
        Mapping::Conflict(owner.clone())
    })
}

impl ServeConfig {
    fn mapping(&self, candidate: &Candidate, target: &str) -> Mapping {
        let result: Result<Mapping, ()> = (|| {
            let mut mappings = vec![inspect_config(
                &self.0,
                &Owner::Background,
                candidate,
                target,
            )?];
            if let Some(entries) = map(self.0.get("Foreground"))? {
                for (key, config) in entries {
                    mappings.push(inspect_config(
                        config,
                        &Owner::Foreground(key.clone()),
                        candidate,
                        target,
                    )?);
                }
            }
            if let Some(funnel) = mappings.iter().find(|m| matches!(m, Mapping::Funnel(_))) {
                return Ok(funnel.clone());
            }
            let mut occupied = mappings.into_iter().filter(|m| *m != Mapping::Free);
            let first = occupied.next().unwrap_or(Mapping::Free);
            Ok(if occupied.next().is_none() {
                first
            } else {
                Mapping::Unknown
            })
        })();
        result.unwrap_or(Mapping::Unknown)
    }

    fn foreground_ids(&self) -> Result<Vec<String>, ()> {
        Ok(map(self.0.get("Foreground"))?
            .into_iter()
            .flatten()
            .map(|(key, _)| key.clone())
            .collect())
    }
}

struct Owned {
    candidate: Candidate,
    revision: u64,
    lease: OwnedServeLease,
    before: Vec<String>,
    owner: Option<String>,
}

#[derive(Default)]
struct State {
    owned: Option<Owned>,
    retry: u32,
    starting: u8,
    manual_disabled: bool,
    last_check: Option<Instant>,
    revision: Option<u64>,
    ready: bool,
    preview_route: Option<Candidate>,
    previews: Vec<preview::Entry>,
}

#[derive(PartialEq)]
enum Hop {
    Local,
    Https,
}

struct PendingProbe {
    revision: u64,
    id: String,
    proof: String,
    deadline: Instant,
    proxy: VerifiedProxy,
    hop: Hop,
    peer: Option<IpAddr>,
    relay_seen: bool,
}

struct ProbeScope<'a>(&'a Mutex<Option<PendingProbe>>);

impl Drop for ProbeScope<'_> {
    fn drop(&mut self) {
        *self.0.lock().unwrap() = None;
    }
}

struct ObservedRoute {
    candidate: Candidate,
    config: ServeConfig,
    public_port: u16,
    service_manager: ServiceManager,
}

enum RouteDiscoveryError {
    Observation(Report),
    Version(Report),
}

impl ObservedRoute {
    async fn discover(
        system: &dyn RemoteSystem,
        desired: &Desired,
    ) -> Result<Self, RouteDiscoveryError> {
        let platform = system.discover().await;
        let (client, node) = match select_client(system, &platform).await {
            Ok(selected) => selected,
            Err(report) => return Err(RouteDiscoveryError::Observation(report)),
        };
        let public_port = desired
            .public_port
            .or_else(|| desired.origin.as_deref().and_then(remote_port))
            .unwrap_or(443);
        let candidate = match evaluate_node(client, node, public_port, platform.service_manager) {
            Ok(candidate) => candidate,
            Err(report) => return Err(RouteDiscoveryError::Observation(report)),
        };
        match system.client_version(&candidate.client).await {
            Ok(version) if supported(&version) => {}
            Ok(_) => {
                return Err(RouteDiscoveryError::Version(fault(
                    Fault::Unsupported,
                    candidate.client.os,
                    platform.service_manager,
                    Some(&candidate.client.path),
                )));
            }
            Err(err) => {
                return Err(RouteDiscoveryError::Version(fault(
                    err,
                    candidate.client.os,
                    platform.service_manager,
                    Some(&candidate.client.path),
                )));
            }
        }
        let config = match system.serve_status(&candidate.client).await {
            Ok(config) => config,
            Err(err) => {
                return Err(RouteDiscoveryError::Observation(fault(
                    err,
                    candidate.client.os,
                    platform.service_manager,
                    Some(&candidate.client.path),
                )));
            }
        };
        Ok(Self {
            candidate,
            config,
            public_port,
            service_manager: platform.service_manager,
        })
    }

    async fn confirm(
        &self,
        system: &dyn RemoteSystem,
        target: &str,
        owner: Owner,
        owned: Option<&Owned>,
        peer: IpAddr,
    ) -> Report {
        let candidate = &self.candidate;
        let final_node = match system.status(&candidate.client).await {
            Ok(node) => node,
            Err(err) => {
                return fault(
                    err,
                    candidate.client.os,
                    self.service_manager,
                    Some(&candidate.client.path),
                );
            }
        };
        match evaluate_node(
            candidate.client.clone(),
            final_node,
            self.public_port,
            self.service_manager,
        ) {
            Ok(observed) if observed == *candidate => {}
            Ok(_) => {
                return Report::issue(
                    "drifted",
                    "identityChanged",
                    "The Tailscale identity changed during verification. Re-check.",
                )
                .candidate(candidate);
            }
            Err(report) => return report,
        }
        // Verify the route remains the one just probed, even in manual mode.
        let final_config = match system.serve_status(&candidate.client).await {
            Ok(config) => config,
            Err(err) => {
                return fault(
                    err,
                    candidate.client.os,
                    self.service_manager,
                    Some(&candidate.client.path),
                );
            }
        };
        if final_config.mapping(candidate, target) != Mapping::Exact(owner)
            || owned.is_some_and(|owned| owned.lease.state() != LeaseState::Running)
        {
            return Report::issue(
                "drifted",
                "mappingChanged",
                "The Serve mapping changed during the HTTPS check. Re-check.",
            )
            .candidate(candidate);
        }
        let mut ready = Report::phase("ready", "HTTPS was verified through Tailscale Serve.")
            .candidate(candidate);
        ready.status.verified = Some(candidate.proxy(peer, system.now()));
        ready.preview_route = Some((candidate.clone(), final_config));
        ready
    }
}

#[derive(Default)]
struct RouteProbe {
    pending: Mutex<Option<PendingProbe>>,
}

impl RouteProbe {
    async fn verify(
        &self,
        system: &dyn RemoteSystem,
        host: SocketAddr,
        remote: &RemoteAccess,
        current: impl Fn(u64) -> bool,
        revision: u64,
        candidate: &Candidate,
        owned: Option<&Owned>,
    ) -> Result<IpAddr, Report> {
        if !current(revision) {
            return Err(Report::phase(
                "disabled",
                "Remote settings changed. Re-check.",
            ));
        }
        let id = system.secret();
        let proof = system.secret();
        let _scope = ProbeScope(&self.pending);
        *self.pending.lock().unwrap() = Some(PendingProbe {
            revision,
            id: id.clone(),
            proof: proof.clone(),
            deadline: system.monotonic() + PROBE_TTL,
            proxy: candidate.proxy(Ipv4Addr::LOCALHOST.into(), 0),
            hop: Hop::Local,
            peer: None,
            relay_seen: false,
        });
        let path = format!("{PROBE_PREFIX}{id}");
        let loopback = format!("http://{}{path}", host);
        let https = format!("{}{path}", candidate.origin);
        let probe = async {
            let os = candidate.client.os;
            if system.probe(os, &loopback, &proof).await != ProbeResult::Proof {
                let guide = if os == ClientOs::Windows {
                    "Windows could not reach Deck's WSL loopback listener. Check WSL localhost forwarding."
                } else {
                    "The local client could not reach Deck's loopback listener."
                };
                return Err(Report::issue("unreachable", "loopbackHop", guide).candidate(candidate));
            }
            {
                let mut pending = self.pending.lock().unwrap();
                let Some(current) = pending.as_mut() else {
                    return Err(probe_cancelled());
                };
                current.hop = Hop::Https;
            }
            let result = system.probe(os, &https, &proof).await;
            let pending = self.pending.lock().unwrap();
            let Some(pending) = pending.as_ref() else {
                return Err(probe_cancelled());
            };
            if pending.relay_seen {
                return Err(Report::issue("unreachable", "nonLoopbackRelay",
                    "The HTTPS request reached Deck through a non-loopback relay. Configure WSL localhost forwarding so Serve reaches Deck from loopback.").candidate(candidate));
            }
            if result == ProbeResult::Proof
                && let Some(peer) = pending.peer
            {
                return Ok(peer);
            }
            Err(Report::issue("unreachable", "httpsHop",
                "Tailscale's HTTPS endpoint did not return Deck's verification proof. Check MagicDNS, certificates and the Serve route.").candidate(candidate))
        };
        let stopped = async {
            if let Some(owned) = owned {
                let mut lease = owned.lease.state.clone();
                let _ = lease.wait_for(|state| *state != LeaseState::Running).await;
            } else {
                std::future::pending().await
            }
        };
        let settings_changed = async {
            let mut changes = remote.subscribe();
            while current(revision) && changes.changed().await.is_ok() {}
        };
        tokio::select! {
            result = probe => result,
            _ = settings_changed => Err(probe_cancelled()),
            _ = stopped => Err(Report::issue("drifted", "leaseEnded", "The foreground listener stopped during verification.").candidate(candidate)),
        }
    }

    fn response(
        &self,
        system: &dyn RemoteSystem,
        host: SocketAddr,
        id: &str,
        headers: &HeaderMap,
        peer: Option<SocketAddr>,
        current: impl FnOnce(u64) -> bool,
    ) -> Option<String> {
        let mut pending = self.pending.lock().unwrap();
        let probe = pending.as_mut()?;
        if !crate::web_identity::equal(id, &probe.id)
            || system.monotonic() >= probe.deadline
            || !current(probe.revision)
        {
            return None;
        }
        let peer = peer?.ip();
        if probe.hop == Hop::Local {
            // Windows localhost forwarding can reach the loopback listener
            // through a non-loopback peer. The HTTPS leg independently checks it.
            direct_local(
                headers,
                &Method::GET,
                &host.to_string(),
                Some(Ipv4Addr::LOCALHOST.into()),
            )?;
        } else {
            let mut proxy = probe.proxy.clone();
            proxy.peer = peer;
            validate_proxy(&proxy, headers, Some(&Method::GET), Some(peer)).ok()?;
            if !peer.is_loopback() {
                probe.relay_seen = true;
                return None;
            }
            probe.peer = Some(peer);
        }
        Some(probe.proof.clone())
    }
}

pub struct Engine {
    system: Arc<dyn RemoteSystem>,
    remote: RemoteAccess,
    path: PathBuf,
    host: SocketAddr,
    state: tokio::sync::Mutex<State>,
    probe: RouteProbe,
    wake: Notify,
    checked: watch::Sender<()>,
    closing: AtomicBool,
    started: AtomicBool,
    preview_revision: AtomicU64,
    preview_available: AtomicBool,
    preview_updates: std::sync::OnceLock<crate::workspace_events::Updates>,
}

impl Engine {
    pub fn production(remote: RemoteAccess, path: PathBuf, host: SocketAddr) -> Arc<Self> {
        Self::new(Arc::new(System::new()), remote, path, host)
    }

    fn new(
        system: Arc<dyn RemoteSystem>,
        remote: RemoteAccess,
        path: PathBuf,
        host: SocketAddr,
    ) -> Arc<Self> {
        Arc::new(Self {
            system,
            remote,
            path,
            host,
            state: tokio::sync::Mutex::new(State::default()),
            probe: RouteProbe::default(),
            wake: Notify::new(),
            checked: watch::channel(()).0,
            closing: AtomicBool::new(false),
            started: AtomicBool::new(false),
            preview_revision: AtomicU64::new(0),
            preview_available: AtomicBool::new(false),
            preview_updates: Default::default(),
        })
    }

    pub fn start(self: &Arc<Self>) {
        if !self.started.swap(true, Ordering::AcqRel) {
            let engine = self.clone();
            tokio::spawn(async move { engine.run().await });
        }
    }

    pub(crate) fn refresh(&self) {
        self.wake.notify_one();
    }

    pub(crate) async fn recheck(&self) {
        let mut checked = self.checked.subscribe();
        if !self.started.load(Ordering::Acquire) || self.closing.load(Ordering::Acquire) {
            return;
        }
        if self.state.try_lock().is_ok_and(|state| self.recent(&state)) {
            return;
        }
        self.refresh();
        let _ = tokio::time::timeout(Duration::from_secs(2), checked.changed()).await;
    }

    fn recent(&self, state: &State) -> bool {
        self.remote
            .desired(Some(&self.path))
            .is_ok_and(|(revision, _)| {
                state.revision == Some(revision)
                    && state.last_check.is_some_and(|last| {
                        self.system.monotonic().saturating_duration_since(last) < REFRESH_WINDOW
                    })
            })
    }

    fn current(&self, revision: u64, enabled: bool) -> bool {
        !self.closing.load(Ordering::Acquire)
            && self
                .remote
                .desired(Some(&self.path))
                .is_ok_and(|(v, desired)| v == revision && desired.desired_enabled == enabled)
    }

    fn publish(
        &self,
        revision: u64,
        enabled: bool,
        report: Report,
        lease: Option<watch::Receiver<LeaseState>>,
    ) {
        let _ = self.remote.publish_observation(
            Some(&self.path),
            revision,
            enabled,
            report.status,
            report.info,
            lease,
        );
    }

    // The worker owns all transport effects for this state directory. Requests
    // update the in-memory gate and durable intent before signaling the worker.
    async fn run(self: Arc<Self>) {
        let mut next_check = self
            .remote
            .desired(Some(&self.path))
            .is_ok_and(|(_, desired)| desired.desired_enabled)
            .then(|| self.system.monotonic());
        let mut lease: Option<watch::Receiver<LeaseState>> = None;
        let mut remote_changes = self.remote.subscribe();
        loop {
            let force = tokio::select! {
                _ = self.wake.notified() => false,
                _ = remote_changes.changed() => {
                    if self.closing.load(Ordering::Acquire) {
                        return;
                    }
                    let mut state = self.state.lock().await;
                    if !self.sync_previews(&mut state, None).await && next_check.is_none() {
                        next_check = Some(self.system.monotonic() + NORMAL_POLL);
                    }
                    continue;
                },
                _ = async {
                    if let Some(at) = next_check {
                        self.system.sleep(at.saturating_duration_since(self.system.monotonic())).await
                    } else {
                        std::future::pending().await
                    }
                } => true,
                _ = async {
                    if let Some(lease) = &mut lease { let _ = lease.changed().await; } else { std::future::pending().await }
                } => true,
            };
            if self.closing.load(Ordering::Acquire) {
                return;
            }
            let mut state = self.state.lock().await;
            if !force && self.recent(&state) {
                continue;
            }
            if !force && state.starting > 4 {
                state.starting = 0;
            }
            let delay = self.reconcile(&mut state).await;
            let now = self.system.monotonic();
            state.last_check = Some(now);
            self.checked.send_replace(());
            next_check = delay.map(|delay| now + delay);
            lease = state.owned.as_ref().and_then(|owned| {
                if !state.ready {
                    return None;
                }
                let mut receiver = owned.lease.state.clone();
                if *receiver.borrow_and_update() != LeaseState::Running {
                    next_check = Some(now);
                    return None;
                }
                Some(receiver)
            });
        }
    }

    pub fn begin_shutdown(&self) {
        if !self.closing.swap(true, Ordering::AcqRel) {
            self.remote.suspend();
            *self.probe.pending.lock().unwrap() = None;
            self.refresh();
            self.checked.send_replace(());
        }
    }

    pub async fn shutdown(&self) -> Result<(), &'static str> {
        self.begin_shutdown();
        let mut state = self.state.lock().await;
        let previews_settled = self.sync_previews(&mut state, None).await;
        if let Some(owned) = state.owned.as_mut() {
            self.system.stop_owned(&mut owned.lease).await.map_err(
                |_| "Deck remote access could not confirm that its foreground Serve listener stopped.",
            )?;
            state.owned = None;
        }
        if !previews_settled {
            return Err("Deck could not confirm that all foreground preview listeners stopped.");
        }
        Ok(())
    }

    async fn cleanup(&self, state: &mut State) -> Outcome<()> {
        let Some(owned) = state.owned.as_mut() else {
            return Ok(());
        };
        self.system.stop_owned(&mut owned.lease).await?;
        let config = self.system.serve_status(&owned.candidate.client).await;
        if let Some(owner) = &owned.owner
            && config?
                .foreground_ids()
                .map_err(|_| Fault::Unknown)?
                .contains(owner)
        {
            return Err(Fault::Unknown);
        }
        state.owned = None;
        Ok(())
    }

    async fn reconcile(&self, state: &mut State) -> Option<Duration> {
        let Ok((revision, desired)) = self.remote.desired(Some(&self.path)) else {
            let previews_settled = self.sync_previews(state, None).await;
            return (self.cleanup(state).await.is_err() || !previews_settled).then_some(NORMAL_POLL);
        };
        state.last_check = Some(self.system.monotonic());
        if state.revision != Some(revision) {
            state.revision = Some(revision);
            state.retry = 0;
            state.starting = 0;
            state.ready = false;
        }
        let enabled = desired.desired_enabled;
        if self.remote.preview_gate().is_none() {
            self.sync_previews(state, None).await;
        }
        let mut report = self.observe(state, revision, &desired).await;
        let preview_route = report.preview_route.take();
        let ready = report.status.verified.is_some();
        if !ready {
            if enabled
                && state.ready
                && report.status.phase != "cleanupPending"
                && report.status.phase != "unreachable"
                && report.status.phase != "drifted"
            {
                let reason = report.status.phase.clone();
                report.status.phase = "drifted".into();
                report.status.issue = Some(reason);
            }
            // Revoke authority and pairing before waiting on child cleanup.
            self.publish(revision, enabled, report.clone(), None);
            if enabled
                && report.status.phase != "cleanupPending"
                && state.owned.is_some()
                && self.cleanup(state).await.is_err()
            {
                report = cleanup_pending();
            }
        }
        let lease = ready
            .then(|| state.owned.as_ref().map(|owned| owned.lease.state.clone()))
            .flatten();
        self.publish(revision, enabled, report.clone(), lease);
        state.ready = ready;
        let (candidate, config) = preview_route
            .map_or((None, None), |(candidate, config)| (Some(candidate), Some(config)));
        state.preview_route = candidate;
        let previews_settled = self.sync_previews(state, config.as_ref()).await;

        let phase = report.status.phase.as_str();
        if !previews_settled {
            return Some(NORMAL_POLL);
        }
        if !enabled && phase != "cleanupPending" {
            return None;
        }
        if ready {
            state.retry = 0;
            state.starting = 0;
            return Some(NORMAL_POLL);
        }
        if phase == "starting" {
            state.starting = state.starting.saturating_add(1);
            if state.starting > 4 {
                return None;
            }
        } else if !matches!(
            phase,
            "probeUnknown"
                | "unreachable"
                | "cleanupPending"
                | "drifted"
                | "portConflict"
                | "available"
        ) {
            return None;
        }
        if report.info.reconfirm {
            return None;
        }
        let seconds = (1u64 << state.retry.min(5)).min(30);
        state.retry = state.retry.saturating_add(1);
        Some(Duration::from_secs(seconds))
    }

    async fn observe(&self, state: &mut State, revision: u64, desired: &Desired) -> Report {
        let enabled = desired.desired_enabled;
        if !enabled
            || state
                .owned
                .as_ref()
                .is_some_and(|owned| owned.revision != revision)
        {
            if self.cleanup(state).await.is_err() {
                return cleanup_pending();
            }
        }
        if self.closing.load(Ordering::Acquire) {
            return Report::phase("disabled", "Deck is stopping.");
        }
        let route = match ObservedRoute::discover(&*self.system, desired).await {
            Ok(route) => route,
            Err(RouteDiscoveryError::Observation(report)) => {
                return disabled_manual(state, desired, report);
            }
            Err(RouteDiscoveryError::Version(report)) => return report,
        };
        let candidate = &route.candidate;
        let config = &route.config;
        if !self.current(revision, enabled) {
            return Report::phase("disabled", "Remote settings changed. Re-check.");
        }
        let target = format!("http://{}", self.host);
        let mapping = config.mapping(candidate, &target);
        let mut report = if enabled {
            self.observe_enabled(state, revision, desired, &route, &target, mapping)
                .await
        } else {
            disabled_manual(
                state,
                desired,
                available(config, candidate, &target, &mapping, desired.mode),
            )
        };
        if candidate.port != 443 {
            let default = Candidate {
                port: 443,
                origin: https_origin(&candidate.dns, 443),
                ..candidate.clone()
            };
            report.info.default_port_available = config.mapping(&default, &target) == Mapping::Free;
        }
        report
    }

    async fn observe_enabled(
        &self,
        state: &mut State,
        revision: u64,
        desired: &Desired,
        route: &ObservedRoute,
        target: &str,
        mapping: Mapping,
    ) -> Report {
        let candidate = &route.candidate;
        state.manual_disabled = desired.mode == Mode::Manual;
        if !candidate.matches_binding(desired) {
            let mut report = Report::issue("drifted", "identityChanged",
                "Tailscale reported a different node or HTTPS origin. Confirm the observed origin on this computer to continue.")
                .candidate(candidate);
            report.info.reconfirm = true;
            return report;
        }
        if self
            .remote
            .reserve_candidate(&self.path, revision, &candidate.origin)
            .is_err()
        {
            return Report::phase("disabled", "Remote settings changed. Re-check.");
        }
        if !state.ready {
            self.publish(
                revision,
                true,
                Report::phase(
                    "verifying",
                    "Checking the foreground listener and HTTPS route.",
                )
                .candidate(candidate),
                None,
            );
        }

        let owner = match self
            .route_owner(state, revision, desired.mode, route, target, mapping)
            .await
        {
            Ok(owner) => owner,
            Err(report) => return report,
        };

        let peer = match self
            .probe
            .verify(
                &*self.system,
                self.host,
                &self.remote,
                |revision| self.current(revision, true),
                revision,
                candidate,
                state.owned.as_ref(),
            )
            .await
        {
            Ok(peer) => peer,
            Err(report) => return report,
        };
        route
            .confirm(&*self.system, target, owner, state.owned.as_ref(), peer)
            .await
    }

    async fn route_owner(
        &self,
        state: &mut State,
        revision: u64,
        mode: Mode,
        route: &ObservedRoute,
        target: &str,
        mapping: Mapping,
    ) -> Result<Owner, Report> {
        let candidate = &route.candidate;
        let config = &route.config;
        let owner = if mode == Mode::Managed {
            if let Some(owned) = &state.owned {
                let valid = &owned.candidate == candidate
                    && owned.lease.state() == LeaseState::Running
                    && matches!(&mapping, Mapping::Exact(Owner::Foreground(key)) if owned.owner.as_ref() == Some(key));
                if !valid {
                    return Err(match mapping {
                        Mapping::Funnel(_) => available(config, candidate, target, &mapping, mode),
                        Mapping::Unknown => unknown_mapping(candidate),
                        _ => Report::issue(
                            "drifted",
                            "leaseEnded",
                            "Deck's foreground Serve listener changed. Re-check.",
                        )
                        .candidate(candidate),
                    });
                }
                owned.owner.clone().map(Owner::Foreground).unwrap()
            } else {
                if mapping != Mapping::Free {
                    return Err(available(config, candidate, target, &mapping, mode));
                }
                match self
                    .acquire(state, revision, candidate, config, target)
                    .await
                {
                    Ok(owner) => owner,
                    Err(report) => return Err(report),
                }
            }
        } else {
            match mapping {
                Mapping::Exact(owner) => owner,
                _ => return Err(available(config, candidate, target, &mapping, mode)),
            }
        };

        Ok(owner)
    }

    async fn acquire(
        &self,
        state: &mut State,
        revision: u64,
        candidate: &Candidate,
        before: &ServeConfig,
        target: &str,
    ) -> Result<Owner, Report> {
        let ids = before
            .foreground_ids()
            .map_err(|_| unknown_mapping(candidate))?;
        if !self.current(revision, true) {
            return Err(Report::phase(
                "disabled",
                "Remote settings changed. Re-check.",
            ));
        }
        let lease = self
            .system
            .start_foreground(&candidate.client, candidate.port, self.host.port())
            .await
            .map_err(|err| mutation_fault(err, candidate, self.host.port()))?;
        state.owned = Some(Owned {
            candidate: candidate.clone(),
            revision,
            lease,
            before: ids,
            owner: None,
        });
        let owned = state.owned.as_mut().unwrap();
        // The CLI emits its foreground acknowledgment only after the daemon
        // accepts the conflict-checked configuration update.
        let mut running = owned.lease.state.clone();
        let startup_timeout = if candidate.client.os == ClientOs::Windows {
            WINDOWS_FOREGROUND_STARTUP
        } else {
            Duration::from_secs(5)
        };
        let ack = tokio::select! {
            result = running.wait_for(|value| matches!(value, LeaseState::Running | LeaseState::Exited(_))) => result.ok().map(|value| *value),
            _ = self.system.sleep(startup_timeout) => None,
        };
        match ack {
            Some(LeaseState::Running) => {}
            Some(LeaseState::Exited(Err(Fault::Conflict))) => {
                if let Ok(config) = self.system.serve_status(&candidate.client).await {
                    let mapping = config.mapping(candidate, target);
                    if mapping != Mapping::Free {
                        return Err(available(
                            &config,
                            candidate,
                            target,
                            &mapping,
                            Mode::Managed,
                        ));
                    }
                    let mut report = mutation_fault(Fault::Conflict, candidate, self.host.port());
                    check_alternate(&mut report, &config, candidate, target);
                    return Err(report);
                }
                return Err(mutation_fault(Fault::Conflict, candidate, self.host.port()));
            }
            Some(LeaseState::Exited(Err(err))) => {
                return Err(mutation_fault(err, candidate, self.host.port()));
            }
            _ => return Err(mutation_fault(Fault::Unknown, candidate, self.host.port())),
        }
        let config = self
            .system
            .serve_status(&candidate.client)
            .await
            .map_err(|err| mutation_fault(err, candidate, self.host.port()))?;
        let mapping = config.mapping(candidate, target);
        if let Mapping::Exact(Owner::Foreground(key)) = &mapping
            && !owned.before.contains(key)
            && owned.lease.state() == LeaseState::Running
        {
            owned.owner = Some(key.clone());
            return Ok(Owner::Foreground(key.clone()));
        }
        if matches!(&mapping, Mapping::Conflict(_) | Mapping::Funnel(_)) {
            return Err(available(
                &config,
                candidate,
                target,
                &mapping,
                Mode::Managed,
            ));
        }
        Err(Report::issue(
            "drifted",
            "mappingChanged",
            "Deck could not confirm ownership of the exact foreground Serve mapping. Re-check.",
        )
        .candidate(candidate))
    }

    pub(crate) fn probe_response(
        &self,
        id: &str,
        headers: &HeaderMap,
        peer: Option<SocketAddr>,
    ) -> Option<String> {
        if self.closing.load(Ordering::Acquire) {
            return None;
        }
        self.probe
            .response(&*self.system, self.host, id, headers, peer, |revision| {
                self.current(revision, true)
            })
    }
}


fn check_alternate(report: &mut Report, config: &ServeConfig, candidate: &Candidate, target: &str) {
    let mut alternate = candidate.clone();
    alternate.port = ALTERNATE_PORT;
    if candidate.port != alternate.port && config.mapping(&alternate, target) == Mapping::Free {
        report.info.alternate_port = Some(alternate.port);
    }
}

fn available(
    config: &ServeConfig,
    candidate: &Candidate,
    target: &str,
    mapping: &Mapping,
    mode: Mode,
) -> Report {
    let report = match mapping {
        Mapping::Free if mode == Mode::Manual => {
            let port = target
                .rsplit_once(':')
                .and_then(|(_, port)| port.parse().ok())
                .unwrap_or(0);
            Report::phase(
                "available",
                "Run the manual Serve command and leave it running.",
            )
            .command(candidate.client.os, candidate.command(port))
        }
        Mapping::Free | Mapping::Exact(_) if mode == Mode::Manual => Report::phase(
            "available",
            "The exact Serve mapping is available for verification.",
        ),
        Mapping::Free => Report::phase(
            "available",
            "Enable remote access to start and verify a foreground Tailscale Serve listener.",
        ),
        Mapping::Funnel(owner) | Mapping::Exact(owner) | Mapping::Conflict(owner) => {
            let funnel = matches!(mapping, Mapping::Funnel(_));
            let issue = if funnel {
                "funnelConflict"
            } else {
                "portConflict"
            };
            let service = if funnel {
                "Tailscale Funnel"
            } else {
                "Tailscale Serve"
            };
            let mut report = Report::issue(
                issue,
                issue,
                format!(
                    "{service} already uses port {} in a {} configuration. Choose another checked port or change the mapping in its owning terminal.",
                    candidate.port,
                    owner.label()
                ),
            );
            check_alternate(&mut report, config, candidate, target);
            report
        }
        Mapping::Unknown => unknown_mapping(candidate),
    };
    report.candidate(candidate)
}

fn mutation_fault(err: Fault, candidate: &Candidate, port: u16) -> Report {
    if err == Fault::Operator {
        let os = candidate.client.os;
        let (step, command) = if os == ClientOs::Windows {
            (
                "Open an elevated PowerShell to check Serve access or use manual mode in that terminal.",
                "Start-Process powershell.exe -Verb RunAs",
            )
        } else {
            (
                "Grant your user operator access or use manual mode.",
                r#"sudo tailscale set --operator="$USER""#,
            )
        };
        let mut report = Report::issue("operatorRequired", "operatorRequired", step)
            .command(os, command)
            .candidate(candidate);
        report.info.manual_command = Some(candidate.command(port));
        report
    } else {
        fault(
            err,
            candidate.client.os,
            ServiceManager::Unknown,
            Some(&candidate.client.path),
        )
        .candidate(candidate)
    }
}

fn unknown_mapping(candidate: &Candidate) -> Report {
    Report::issue(
        "probeUnknown",
        "unknownServeConfig",
        format!("Deck could not determine who owns port {}.", candidate.port),
    )
    .command(
        candidate.client.os,
        format!("{} serve status --json", candidate.client.os.cli()),
    )
    .candidate(candidate)
}

fn cleanup_pending() -> Report {
    Report::issue(
        "cleanupPending",
        "cleanupPending",
        "Deck has closed remote access and is waiting to confirm that its foreground listener stopped. Re-check after it exits.",
    )
}

fn disabled_manual(state: &mut State, desired: &Desired, mut report: Report) -> Report {
    if !desired.desired_enabled && (state.manual_disabled || desired.mode == Mode::Manual) {
        state.manual_disabled = true;
        let step = "Deck remote access is disabled. To stop the manual Serve listener, press Ctrl+C in its owning terminal.";
        if report.status.phase == "available" || report.status.phase == "disabled" {
            return Report::phase("disabled", step);
        }
        report.status.step = Some(format!(
            "{step} {}",
            report.status.step.as_deref().unwrap_or_default()
        ));
    }
    report
}

fn probe_cancelled() -> Report {
    Report::phase("disabled", "Remote verification was cancelled. Re-check.")
}

#[cfg(test)]
mod tests {
    use super::super::system::Effect;
    use super::*;
    use crate::{Store, server::App, web_identity::Identity};
    use axum::{
        body::{Body, to_bytes},
        extract::ConnectInfo,
        http::{Request, StatusCode},
    };
    use serde_json::json;
    use std::{
        os::unix::fs::PermissionsExt,
        sync::{
            Weak,
            atomic::Ordering,
        },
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
                    service_manager: ServiceManager::Systemd,
                    windows_uninspectable: model.interop,
                    local_uninspectable: false,
                    windows: model.windows.as_ref().map(|_| client(ClientOs::Windows)),
                    local: model.local.as_ref().map(|_| {
                        client(if model.wsl {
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
                    model.previews.insert(port, PreviewLease {
                        owner, config: mapping(port, &format!("http://127.0.0.1:{local}")), local, state,
                    });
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
                    preview.state.subscribe().same_channel(&lease.state).then_some(port)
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

        fn probe<'a>(
            &'a self,
            os: ClientOs,
            url: &'a str,
            proof: &'a str,
        ) -> Effect<'a, ProbeResult> {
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
                let cold_start = matches!(self.model.lock().unwrap().launch, Launch::ColdWindows);
                if cold_start {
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
        assert_eq!(desired.origin.as_deref(), Some("https://box.tailnet.ts.net"));
        let model = fixture.system.model.lock().unwrap();
        assert_eq!(model.stops, 1);
        assert_eq!(model.starts, 2);
        assert_eq!(model.owned, Some(mapping(443, TARGET)));
    }

    #[tokio::test]
    async fn foreground_acquisition_and_mutation_race_preserve_foreign_configuration() {
        let mut subpaths = mapping(443, TARGET);
        subpaths["Web"]["box.tailnet.ts.net:443"]["Handlers"]["/other"] =
            json!({"Proxy":"http://127.0.0.1:9999"});
        for (foreign, issue, alternate) in [
            (mapping(443, TARGET), "portConflict", Some(8443)),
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
        let status =
            serde_json::to_value(fixture.remote.status(Some(&fixture.path)).unwrap()).unwrap();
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
        *fixture.engine.probe.pending.lock().unwrap() = Some(PendingProbe {
            revision,
            id: id.clone(),
            proof: proof.clone(),
            deadline: fixture.system.monotonic() + PROBE_TTL,
            proxy: VerifiedProxy {
                backend: "windows".into(),
                peer: Ipv4Addr::LOCALHOST.into(),
                node_id: "node-one".into(),
                origin: ORIGIN.into(),
                verified_at: 0,
            },
            hop: Hop::Https,
            peer: None,
            relay_seen: false,
        });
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
            fixture
                .engine
                .probe
                .pending
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .peer,
            Some("127.0.0.2".parse().unwrap())
        );
        assert!(!fixture.paired_allowed());
        fixture.set(false, Mode::Managed);
        assert_eq!(
            router.oneshot(request(&uri)).await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
    }
}
