use super::{Candidate, Mapping, Owned, Owner, Report};
use crate::remote_access::{
    Desired, remote_port,
    system::{
        Client, ClientOs, Fault, LeaseState, MACOS_APP_CLI, NodeStatus, Outcome,
        PlatformAndClients, RemoteSystem, ServeConfig, ServiceManager,
    },
    valid_node,
};
use std::{net::IpAddr, path::Path};

const MINIMUM_VERSION: (u64, u64, u64) = (1, 92, 0);
const DNS_SETTINGS: &str = "https://login.tailscale.com/admin/dns";
pub(super) fn https_origin(host: &str, port: u16) -> String {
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
        && is_login_endpoint(&url))
    .then_some(raw)
}

fn is_login_endpoint(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && matches!(
            url.host_str(),
            Some("login.tailscale.com" | "controlplane.tailscale.com")
        )
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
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

pub(super) fn fault(
    fault: Fault,
    os: ClientOs,
    service_manager: ServiceManager,
    path: Option<&Path>,
) -> Report {
    let cli = os.cli();
    match fault {
        Fault::Daemon => daemon_report(os, service_manager, path),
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

fn daemon_report(os: ClientOs, service_manager: ServiceManager, path: Option<&Path>) -> Report {
    match os {
        ClientOs::Windows => Report::issue(
            "daemonUnavailable",
            "daemonUnavailable",
            "Start the Tailscale service in elevated PowerShell.",
        )
        .command(os, "Start-Service Tailscale"),
        ClientOs::Macos => macos_daemon_report(os, path),
        _ if service_manager == ServiceManager::Systemd => Report::issue(
            "daemonUnavailable",
            "daemonUnavailable",
            "Start the Tailscale service.",
        )
        .command(os, "sudo systemctl enable --now tailscaled"),
        _ => Report::issue(
            "daemonUnavailable",
            "daemonUnavailable",
            "Start tailscaled using your distribution's service instructions.",
        )
        .shell(os),
    }
}

fn macos_daemon_report(os: ClientOs, path: Option<&Path>) -> Report {
    let report = Report::issue(
        "daemonUnavailable",
        "daemonUnavailable",
        "Start Tailscale on macOS.",
    )
    .shell(os)
    .action(MACOS_DOWNLOAD);
    let canonical = path.and_then(|path| path.canonicalize().ok());
    let paths = [path, canonical.as_deref()];
    if paths
        .iter()
        .flatten()
        .any(|path| *path == Path::new(MACOS_APP_CLI))
    {
        report.command(os, "open -a Tailscale")
    } else if paths
        .iter()
        .flatten()
        .any(|path| path.starts_with("/opt/homebrew") || path.starts_with("/usr/local"))
    {
        report.command(os, "sudo brew services start tailscale")
    } else {
        report
    }
}

fn evaluate_node(
    client: Client,
    node: NodeStatus,
    port: u16,
    service_manager: ServiceManager,
) -> Result<Candidate, Report> {
    let os = client.os;
    if let Some(report) = backend_report(&node, os, service_manager) {
        return Err(report);
    }
    let Some(own) = node.own_node.as_ref().filter(|own| valid_node(&own.id)) else {
        return Err(fault(Fault::Unsupported, os, service_manager, None));
    };
    let Some(dns) = dns_name(&own.dns_name).filter(|dns| belongs_to_tailnet(&node, dns)) else {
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
        node_id: own.id.clone(),
        origin: https_origin(&dns, port),
        dns,
        port,
    })
}

fn belongs_to_tailnet(node: &NodeStatus, dns: &str) -> bool {
    let Some(tailnet) = node
        .current_tailnet
        .as_ref()
        .filter(|tailnet| tailnet.magic_dns_enabled)
    else {
        return false;
    };
    dns_name(&tailnet.magic_dns_suffix)
        .and_then(|suffix| dns.strip_suffix(&suffix))
        .is_some_and(|prefix| prefix.ends_with('.'))
}

fn backend_report(
    node: &NodeStatus,
    os: ClientOs,
    service_manager: ServiceManager,
) -> Option<Report> {
    let cli = os.cli();
    let report = match node.backend_state.as_str() {
        "Running" => return None,
        "Starting" | "NoState" => Report::issue(
            "starting",
            "starting",
            format!(
                "Tailscale is starting. Wait briefly, then run {cli} status --json and Re-check."
            ),
        ),
        "InUseOtherUser" => Report::issue(
            "inUseOtherUser",
            "inUseOtherUser",
            "Tailscale is in use by a different Windows user. Open Tailscale as that user or select the appropriate user in the tray.",
        ),
        "NeedsLogin" | "Stopped" => login_report(node, os),
        "NeedsMachineAuth" => Report::issue(
            "approvalRequired",
            "approvalRequired",
            "Approve this device in the Tailscale admin console.",
        )
        .action("https://login.tailscale.com/admin/machines"),
        _ => fault(Fault::Unsupported, os, service_manager, None),
    };
    Some(report)
}

fn login_report(node: &NodeStatus, os: ClientOs) -> Report {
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
    match auth_url(&node.auth_url) {
        Some(url) => report.action(url),
        None => report,
    }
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

pub(super) async fn select_client(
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
    let (client, node) =
        preferred_client(windows, local).ok_or_else(|| missing_client(platform))?;
    let node =
        node.map_err(|err| fault(err, client.os, platform.service_manager, Some(&client.path)))?;
    Ok((client, node))
}

type ClientStatus = (Client, Outcome<NodeStatus>);

fn preferred_client(
    windows: Option<ClientStatus>,
    local: Option<ClientStatus>,
) -> Option<ClientStatus> {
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
    if running(&local) && !running(&windows) {
        local
    } else {
        windows.or(local)
    }
}

fn missing_client(platform: &PlatformAndClients) -> Report {
    let (os, url) = if platform.wsl {
        (ClientOs::Windows, "https://tailscale.com/download/windows")
    } else if platform.service_manager == ServiceManager::Launchd {
        (ClientOs::Macos, MACOS_DOWNLOAD)
    } else {
        (ClientOs::Linux, "https://tailscale.com/download/linux")
    };
    Report::issue(
        "missing",
        "missing",
        format!("Install Tailscale on {} and Re-check.", os.label()),
    )
    .shell(os)
    .action(url)
}

pub(super) struct ObservedRoute {
    pub(super) candidate: Candidate,
    pub(super) config: ServeConfig,
    public_port: u16,
    service_manager: ServiceManager,
}

pub(super) enum RouteDiscoveryError {
    Observation(Report),
    Version(Report),
}

impl ObservedRoute {
    pub(super) async fn discover(
        system: &dyn RemoteSystem,
        desired: &Desired,
    ) -> Result<Self, RouteDiscoveryError> {
        let platform = system.discover().await;
        let (client, node) = select_client(system, &platform)
            .await
            .map_err(RouteDiscoveryError::Observation)?;
        let public_port = desired
            .public_port
            .or_else(|| desired.origin.as_deref().and_then(remote_port))
            .unwrap_or(443);
        let candidate = evaluate_node(client, node, public_port, platform.service_manager)
            .map_err(RouteDiscoveryError::Observation)?;
        let report_fault = |err| {
            fault(
                err,
                candidate.client.os,
                platform.service_manager,
                Some(&candidate.client.path),
            )
        };
        system
            .client_version(&candidate.client)
            .await
            .and_then(|version| supported(&version).then_some(()).ok_or(Fault::Unsupported))
            .map_err(|err| RouteDiscoveryError::Version(report_fault(err)))?;
        let config = system
            .serve_status(&candidate.client)
            .await
            .map_err(|err| RouteDiscoveryError::Observation(report_fault(err)))?;
        Ok(Self {
            candidate,
            config,
            public_port,
            service_manager: platform.service_manager,
        })
    }

    pub(super) async fn confirm(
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
