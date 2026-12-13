//! Reconciles the locally approved transport with observed Tailscale state.
use super::{
    Desired, Mode, Observation, RemoteAccess, TransportStatus, VerifiedProxy, remote_port,
    system::{
        Client, ClientOs, Fault, LeaseState, Outcome, OwnedServeLease, RemoteSystem, ServeConfig,
        ServiceManager, System, WINDOWS_FOREGROUND_STARTUP,
    },
};
use axum::http::HeaderMap;
use serde_json::Value;
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{Notify, watch};

mod observed;
mod preview;
mod probe;
mod serve;

use observed::{ObservedRoute, RouteDiscoveryError, https_origin};
use probe::RouteProbe;
use serve::{Mapping, Owned, Owner, available, map, parse_host_port};

pub(crate) const PROBE_PREFIX: &str = "/_deck2/remote-probe/";
const NORMAL_POLL: Duration = Duration::from_secs(5);
const REFRESH_WINDOW: Duration = Duration::from_secs(1);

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

#[derive(Default)]
struct State {
    owned: Option<Owned>,
    retry: u32,
    starting: u8,
    macos: bool,
    manual_disabled: bool,
    last_check: Option<Instant>,
    revision: Option<u64>,
    ready: bool,
    preview_route: Option<Candidate>,
    previews: Vec<preview::Entry>,
}

impl State {
    fn begin_check(&mut self, revision: u64, now: Instant) {
        self.last_check = Some(now);
        if self.revision != Some(revision) {
            self.revision = Some(revision);
            self.reset_retry();
            self.ready = false;
        }
    }

    fn reset_retry(&mut self) {
        self.retry = 0;
        self.starting = 0;
    }

    fn next_delay(
        &mut self,
        enabled: bool,
        report: &Report,
        previews_settled: bool,
    ) -> Option<Duration> {
        if !previews_settled {
            return Some(NORMAL_POLL);
        }
        let phase = report.status.phase.as_str();
        if !enabled && phase != "cleanupPending" {
            return None;
        }
        if self.ready {
            self.reset_retry();
            return Some(NORMAL_POLL);
        }
        if !self.should_retry(phase) {
            return None;
        }
        if report.info.reconfirm {
            return None;
        }
        let seconds = (1u64 << self.retry.min(5)).min(30);
        self.retry = self.retry.saturating_add(1);
        Some(Duration::from_secs(seconds))
    }

    fn should_retry(&mut self, phase: &str) -> bool {
        // On macOS, installation, login, approval and reconnect can all happen
        // outside Deck. Keep observing without attempting to fix those prerequisites.
        if self.macos {
            return !matches!(phase, "disabled" | "operatorRequired");
        }
        match phase {
            "starting" => {
                self.starting = self.starting.saturating_add(1);
                if self.starting > 4 {
                    return false;
                }
            }
            "probeUnknown" | "unreachable" | "cleanupPending" | "drifted" | "portConflict"
            | "available" => {}
            _ => return false,
        }
        true
    }

    fn ready_lease(&self) -> Option<watch::Receiver<LeaseState>> {
        self.owned
            .as_ref()
            .filter(|_| self.ready)
            .map(|owned| owned.lease.state.clone())
    }
}

enum Wake {
    Refresh,
    RemoteChanged,
    Scheduled,
}

async fn wait_until(system: &dyn RemoteSystem, deadline: Option<Instant>) {
    match deadline {
        Some(at) => {
            system
                .sleep(at.saturating_duration_since(system.monotonic()))
                .await
        }
        None => std::future::pending().await,
    }
}

async fn wait_for_lease_change(lease: Option<&mut watch::Receiver<LeaseState>>) {
    match lease {
        Some(lease) => {
            let _ = lease.changed().await;
        }
        None => std::future::pending().await,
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
            let wake = tokio::select! {
                _ = self.wake.notified() => Wake::Refresh,
                _ = remote_changes.changed() => Wake::RemoteChanged,
                _ = wait_until(&*self.system, next_check) => Wake::Scheduled,
                _ = wait_for_lease_change(lease.as_mut()) => Wake::Scheduled,
            };
            if self.closing.load(Ordering::Acquire) {
                return;
            }
            let mut state = self.state.lock().await;
            match wake {
                Wake::RemoteChanged => {
                    if !self.sync_previews(&mut state, None).await && next_check.is_none() {
                        next_check = Some(self.system.monotonic() + NORMAL_POLL);
                    }
                    continue;
                }
                Wake::Refresh if self.recent(&state) => continue,
                Wake::Refresh if state.starting > 4 => state.starting = 0,
                Wake::Refresh | Wake::Scheduled => {}
            }
            (next_check, lease) = self.poll(&mut state).await;
        }
    }

    async fn poll(
        &self,
        state: &mut State,
    ) -> (Option<Instant>, Option<watch::Receiver<LeaseState>>) {
        let delay = self.reconcile(state).await;
        let now = self.system.monotonic();
        state.last_check = Some(now);
        self.checked.send_replace(());
        let mut lease = state.ready_lease();
        if lease
            .as_mut()
            .is_some_and(|receiver| *receiver.borrow_and_update() != LeaseState::Running)
        {
            return (Some(now), None);
        }
        (delay.map(|delay| now + delay), lease)
    }

    pub fn begin_shutdown(&self) {
        if !self.closing.swap(true, Ordering::AcqRel) {
            self.remote.suspend();
            self.probe.clear();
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
            return (self.cleanup(state).await.is_err() || !previews_settled)
                .then_some(NORMAL_POLL);
        };
        state.begin_check(revision, self.system.monotonic());
        let enabled = desired.desired_enabled;
        if self.remote.preview_gate().is_none() {
            self.sync_previews(state, None).await;
        }
        let mut report = self.observe(state, revision, &desired).await;
        let preview_route = report.preview_route.take();
        let ready = report.status.verified.is_some();
        if !ready {
            report = self
                .publish_unverified(state, revision, enabled, report)
                .await;
        }
        let lease = state
            .owned
            .as_ref()
            .filter(|_| ready)
            .map(|owned| owned.lease.state.clone());
        self.publish(revision, enabled, report.clone(), lease);
        state.ready = ready;
        let (candidate, config) = preview_route.map_or((None, None), |(candidate, config)| {
            (Some(candidate), Some(config))
        });
        state.preview_route = candidate;
        let previews_settled = self.sync_previews(state, config.as_ref()).await;

        state.next_delay(enabled, &report, previews_settled)
    }

    async fn publish_unverified(
        &self,
        state: &mut State,
        revision: u64,
        enabled: bool,
        mut report: Report,
    ) -> Report {
        if enabled
            && state.ready
            && !matches!(
                report.status.phase.as_str(),
                "cleanupPending" | "unreachable" | "drifted"
            )
        {
            report.status.issue = Some(std::mem::replace(
                &mut report.status.phase,
                "drifted".into(),
            ));
        }
        // Revoke authority and pairing before waiting on child cleanup.
        self.publish(revision, enabled, report.clone(), None);
        // A failed network probe closes admission, but does not invalidate
        // the exact owned mapping just checked. Revalidate it on every retry.
        let keep_listener = state.macos
            && matches!(
                report.status.issue.as_deref(),
                Some("httpsHop" | "loopbackHop")
            )
            && state
                .owned
                .as_ref()
                .is_some_and(|owned| owned.lease.state() == LeaseState::Running)
            && self.current(revision, true);
        if enabled
            && !keep_listener
            && report.status.phase != "cleanupPending"
            && state.owned.is_some()
            && self.cleanup(state).await.is_err()
        {
            return cleanup_pending();
        }
        report
    }

    async fn observe(&self, state: &mut State, revision: u64, desired: &Desired) -> Report {
        let enabled = desired.desired_enabled;
        let stale_lease = state
            .owned
            .as_ref()
            .is_some_and(|owned| owned.revision != revision);
        if (!enabled || stale_lease) && self.cleanup(state).await.is_err() {
            return cleanup_pending();
        }
        if self.closing.load(Ordering::Acquire) {
            return Report::phase("disabled", "Deck is stopping.");
        }
        let platform = self.system.discover().await;
        state.macos = platform.service_manager == ServiceManager::Launchd;
        let route = match ObservedRoute::discover(&*self.system, &platform, desired).await {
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
            self.verify_enabled_route(state, revision, desired, &route, &target, mapping)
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

    async fn verify_enabled_route(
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

        self.verify_route(state, revision, desired.mode, route, target, mapping)
            .await
            .unwrap_or_else(|report| report)
    }

    async fn verify_route(
        &self,
        state: &mut State,
        revision: u64,
        mode: Mode,
        route: &ObservedRoute,
        target: &str,
        mapping: Mapping,
    ) -> Result<Report, Report> {
        let owner = self
            .route_owner(state, revision, mode, route, target, mapping)
            .await?;
        let peer = self
            .probe
            .verify(
                &*self.system,
                self.host,
                &self.remote,
                |revision| self.current(revision, true),
                revision,
                &route.candidate,
                state.owned.as_ref(),
            )
            .await?;
        Ok(route
            .confirm(&*self.system, target, owner, state.owned.as_ref(), peer)
            .await)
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

#[cfg(test)]
mod tests;
