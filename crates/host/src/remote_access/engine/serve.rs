use super::{Candidate, Engine, Report, State, observed::fault};
use crate::remote_access::{
    Mode,
    system::{
        ClientOs, Fault, LeaseState, Outcome, OwnedServeLease, ServeConfig, ServiceManager,
        WINDOWS_FOREGROUND_STARTUP,
    },
};
use serde_json::Value;
use std::time::Duration;

use super::observed::ObservedRoute;

const ALTERNATE_PORT: u16 = 8443;
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Mapping {
    Free,
    Exact(Owner),
    Conflict(Owner),
    Funnel(Owner),
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Owner {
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

pub(super) fn map(value: Option<&Value>) -> Result<Option<&serde_json::Map<String, Value>>, ()> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_object().map(Some).ok_or(()),
    }
}

pub(super) fn parse_host_port(value: &str) -> Result<(String, u16), ()> {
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
    validate_config_fields(config, owner)?;
    let port = candidate.port;
    if allows_funnel(config.get("AllowFunnel"), port)? {
        return Ok(Mapping::Funnel(owner.clone()));
    }
    let tcp = tcp_at_port(config.get("TCP"), port)?;
    let web = web_at_port(config.get("Web"), port)?;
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
    Ok(if exact_web_route(web, host, &candidate.dns, target)? {
        Mapping::Exact(owner.clone())
    } else {
        Mapping::Conflict(owner.clone())
    })
}

fn validate_config_fields(
    config: &serde_json::Map<String, Value>,
    owner: &Owner,
) -> Result<(), ()> {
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
    Ok(())
}

fn allows_funnel(value: Option<&Value>, port: u16) -> Result<bool, ()> {
    for (key, enabled) in map(value)?.into_iter().flatten() {
        if parse_host_port(key)?.1 == port && enabled.as_bool().ok_or(())? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn tcp_at_port(value: Option<&Value>, port: u16) -> Result<Option<&Value>, ()> {
    let mut tcp = None;
    for (key, handler) in map(value)?.into_iter().flatten() {
        let entry_port = key.parse::<u16>().ok().filter(|port| *port > 0).ok_or(())?;
        if entry_port == port && tcp.replace(handler).is_some() {
            return Err(());
        }
    }
    Ok(tcp)
}

fn web_at_port(value: Option<&Value>, port: u16) -> Result<Vec<(String, &Value)>, ()> {
    let mut web = Vec::new();
    for (key, handler) in map(value)?.into_iter().flatten() {
        let (host, entry_port) = parse_host_port(key)?;
        if entry_port == port {
            web.push((host, handler));
        }
    }
    Ok(web)
}

fn exact_web_route(web: &Value, host: &str, dns: &str, target: &str) -> Result<bool, ()> {
    let web = web.as_object().ok_or(())?;
    if web.keys().any(|key| key != "Handlers") {
        return Err(());
    }
    let handlers = map(web.get("Handlers"))?.ok_or(())?;
    let Some(root) = handlers.get("/").and_then(Value::as_object) else {
        return Ok(false);
    };
    if host != dns || handlers.len() != 1 {
        return Ok(false);
    }
    if root
        .keys()
        .any(|key| !matches!(key.as_str(), "Proxy" | "Path" | "Text" | "AcceptAppCaps"))
    {
        return Err(());
    }
    Ok(root.len() == 1
        && root
            .get("Proxy")
            .and_then(Value::as_str)
            .is_some_and(|proxy| proxy == target || proxy.strip_suffix('/') == Some(target)))
}

impl Mapping {
    // Every configuration is checked before using the answer. A Funnel entry
    // takes priority over other known occupants of this port.
    fn merge(self, next: Self) -> Self {
        match (self, next) {
            (first @ Self::Funnel(_), _) => first,
            (_, funnel @ Self::Funnel(_)) => funnel,
            (Self::Free, next) => next,
            (first, Self::Free) => first,
            _ => Self::Unknown,
        }
    }
}

impl ServeConfig {
    pub(super) fn mapping(&self, candidate: &Candidate, target: &str) -> Mapping {
        self.inspect_mapping(candidate, target)
            .unwrap_or(Mapping::Unknown)
    }

    fn inspect_mapping(&self, candidate: &Candidate, target: &str) -> Result<Mapping, ()> {
        let mut mapping = inspect_config(&self.0, &Owner::Background, candidate, target)?;
        for (key, config) in map(self.0.get("Foreground"))?.into_iter().flatten() {
            let next = inspect_config(config, &Owner::Foreground(key.clone()), candidate, target)?;
            mapping = mapping.merge(next);
        }
        Ok(mapping)
    }

    pub(super) fn foreground_ids(&self) -> Result<Vec<String>, ()> {
        Ok(map(self.0.get("Foreground"))?
            .into_iter()
            .flatten()
            .map(|(key, _)| key.clone())
            .collect())
    }
}

pub(super) struct Owned {
    pub(super) candidate: Candidate,
    pub(super) revision: u64,
    pub(super) lease: OwnedServeLease,
    pub(super) owner: Option<String>,
}

impl Owned {
    fn confirm_mapping(
        &self,
        candidate: &Candidate,
        config: &ServeConfig,
        target: &str,
        mapping: Mapping,
    ) -> Result<Owner, Report> {
        match mapping {
            Mapping::Exact(Owner::Foreground(key))
                if &self.candidate == candidate
                    && self.lease.state() == LeaseState::Running
                    && self.owner.as_ref() == Some(&key) =>
            {
                Ok(Owner::Foreground(key))
            }
            Mapping::Funnel(_) => Err(available(
                config,
                candidate,
                target,
                &mapping,
                Mode::Managed,
            )),
            Mapping::Unknown => Err(unknown_mapping(candidate)),
            _ => Err(Report::issue(
                "drifted",
                "leaseEnded",
                "Deck's foreground Serve listener changed. Re-check.",
            )
            .candidate(candidate)),
        }
    }
}

impl Engine {
    pub(super) async fn route_owner(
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
        if let Mode::Manual = mode {
            return match mapping {
                Mapping::Exact(owner) => Ok(owner),
                _ => Err(available(config, candidate, target, &mapping, mode)),
            };
        }
        if let Some(owned) = &state.owned {
            return owned.confirm_mapping(candidate, config, target, mapping);
        }
        if mapping != Mapping::Free {
            return Err(available(config, candidate, target, &mapping, mode));
        }
        self.acquire(state, revision, candidate, config, target)
            .await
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
            owner: None,
        });
        let owned = state.owned.as_mut().unwrap();
        match self.wait_for_acknowledgment(owned).await {
            Ok(()) => {}
            Err(Fault::Conflict) => return Err(self.acquisition_conflict(candidate, target).await),
            Err(err) => return Err(mutation_fault(err, candidate, self.host.port())),
        }
        let config = self
            .system
            .serve_status(&candidate.client)
            .await
            .map_err(|err| mutation_fault(err, candidate, self.host.port()))?;
        let mapping = config.mapping(candidate, target);
        if let Mapping::Exact(Owner::Foreground(key)) = &mapping
            && !ids.contains(key)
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

    async fn wait_for_acknowledgment(&self, owned: &Owned) -> Outcome<()> {
        // The CLI emits its foreground acknowledgment only after the daemon
        // accepts the conflict-checked configuration update.
        let mut running = owned.lease.state.clone();
        let startup_timeout = if owned.candidate.client.os == ClientOs::Windows {
            WINDOWS_FOREGROUND_STARTUP
        } else {
            Duration::from_secs(5)
        };
        let ack = tokio::select! {
            result = running.wait_for(|value| matches!(value, LeaseState::Running | LeaseState::Exited(_))) => result.ok().map(|value| *value),
            _ = self.system.sleep(startup_timeout) => None,
        };
        match ack {
            Some(LeaseState::Running) => Ok(()),
            Some(LeaseState::Exited(Err(err))) => Err(err),
            _ => Err(Fault::Unknown),
        }
    }

    async fn acquisition_conflict(&self, candidate: &Candidate, target: &str) -> Report {
        let mut report = mutation_fault(Fault::Conflict, candidate, self.host.port());
        let Ok(config) = self.system.serve_status(&candidate.client).await else {
            return report;
        };
        let mapping = config.mapping(candidate, target);
        if mapping != Mapping::Free {
            return available(&config, candidate, target, &mapping, Mode::Managed);
        }
        check_alternate(&mut report, &config, candidate, target);
        report
    }
}

fn check_alternate(report: &mut Report, config: &ServeConfig, candidate: &Candidate, target: &str) {
    let mut alternate = candidate.clone();
    alternate.port = ALTERNATE_PORT;
    if candidate.port != alternate.port && config.mapping(&alternate, target) == Mapping::Free {
        report.info.alternate_port = Some(alternate.port);
    }
}

pub(super) fn available(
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
        Mapping::Exact(_) if mode == Mode::Manual => Report::phase(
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
