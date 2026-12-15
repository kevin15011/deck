//! Deck2-owned remote browser authority. The transport controller publishes
//! verified observations against the desired revision it actually reconciled.
pub mod engine;
pub(crate) mod http;
mod system;

use crate::tasks::digest;
use crate::web_identity::{
    REMEMBER_SECONDS, atomic, equal, expiry, hex, host_of, now_iso, private_json, root, timestamp,
    token, valid_token,
};
use axum::http::{HeaderMap, Method, uri::Authority};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::{HashMap, HashSet},
    fmt::Write as _,
    fs::{self, File},
    io::ErrorKind,
    net::IpAddr,
    path::Path,
    sync::{Arc, Mutex},
};
use tokio::sync::watch;

const CONFIG: &str = "remote-access.json";
const DEVICES: &str = "remote-devices.json";
const STORE_LIMIT: usize = 1024 * 1024;
pub(crate) const COOKIE: &str = "__Host-deck2-remote";
const MANAGEMENT_COOKIE: &str = "deck2_remote_management";
const MANAGEMENT_SECONDS: u64 = 300;
const CHALLENGE_MS: u64 = 300_000;
const CODE_SPACE: u32 = 100_000_000;
pub(crate) type Result<T> = std::result::Result<T, &'static str>;
const STORE: &str = "remote-store-unavailable";
const UNAVAILABLE: &str = "remote-unavailable";

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    #[default]
    Managed,
    Manual,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Desired {
    version: u8,
    pub desired_enabled: bool,
    pub mode: Mode,
    pub backend: Option<String>,
    pub node_id: Option<String>,
    pub origin: Option<String>,
    pub public_port: Option<u16>,
}

impl Default for Desired {
    fn default() -> Self {
        Self {
            version: 1,
            desired_enabled: false,
            mode: Mode::Managed,
            backend: None,
            node_id: None,
            origin: None,
            public_port: None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VerifiedProxy {
    pub backend: String,
    pub peer: IpAddr,
    pub node_id: String,
    pub origin: String,
    pub verified_at: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TransportStatus {
    pub phase: String,
    pub issue: Option<String>,
    pub step: Option<String>,
    pub verified: Option<VerifiedProxy>,
}

pub trait Controller: Send + Sync {
    /// Return the display status while the engine has no current observation.
    fn pending(&self, desired: &Desired) -> TransportStatus;
}

struct UnconfiguredController;

impl Controller for UnconfiguredController {
    fn pending(&self, desired: &Desired) -> TransportStatus {
        TransportStatus {
            phase: if desired.desired_enabled {
                "waiting"
            } else {
                "disabled"
            }
            .into(),
            issue: None,
            step: None,
            verified: None,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    revision: u64,
    desired_enabled: bool,
    phase: String,
    issue: Option<String>,
    backend: Option<String>,
    mode: Mode,
    origin: Option<String>,
    public_port: Option<u16>,
    verified_at: Option<u64>,
    step: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    alternate_port: Option<u16>,
    default_port_available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    action_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    observed_origin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shell: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    manual_command: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PublicDevice {
    pub id: String,
    pub name: String,
    pub created_at: String,
    pub expires_at: String,
    pub revoked_at: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Device {
    id: String,
    name: String,
    created_at: String,
    expires_at: String,
    revoked_at: Option<String>,
    hash: String,
    node_id: String,
    origin: String,
    // A missing or null digest binds the credential to a request without Serve login.
    serve_login_digest: Option<String>,
}

impl Device {
    fn public(&self) -> PublicDevice {
        PublicDevice {
            id: self.id.clone(),
            name: self.name.clone(),
            created_at: self.created_at.clone(),
            expires_at: self.expires_at.clone(),
            revoked_at: self.revoked_at.clone(),
        }
    }

    fn active(&self) -> bool {
        self.revoked_at.is_none()
            && timestamp(&self.expires_at).is_ok_and(|end| end > crate::now() as i64)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Registry {
    version: u8,
    devices: Vec<Device>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            version: 1,
            devices: Vec::new(),
        }
    }
}

pub(crate) fn device_id(id: &str) -> bool {
    id.strip_prefix("remote-")
        .is_some_and(|v| uuid::Uuid::parse_str(v).is_ok_and(|id| id.to_string() == v))
}

fn remote_host(origin: &str) -> Option<String> {
    let host = host_of(origin)?;
    let url = reqwest::Url::parse(origin).ok()?;
    (url.scheme() == "https" && url.host_str().is_some_and(|name| name.ends_with(".ts.net")))
        .then_some(host)
}

fn serve_hostname(authority: &str) -> Option<String> {
    if authority.contains('@') {
        return None;
    }
    let authority: Authority = authority.parse().ok()?;
    let hostname = authority.host().trim_end_matches('.').to_ascii_lowercase();
    hostname.ends_with(".ts.net").then_some(hostname)
}

fn remote_port(origin: &str) -> Option<u16> {
    reqwest::Url::parse(origin).ok()?.port_or_known_default()
}

fn valid_node(node: &str) -> bool {
    !node.is_empty() && node.len() <= 256 && !node.chars().any(char::is_control)
}

fn read_or_default<T: DeserializeOwned + Default>(dir: &File, name: &str) -> Result<T> {
    let path = crate::platform::fs::child_path(dir, name).map_err(|_| STORE)?;
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(T::default()),
        Err(_) => Err(STORE),
        Ok(_) => private_json(dir, name).map_err(|_| STORE),
    }
}

fn read_desired(dir: &File) -> Result<Desired> {
    let desired: Desired = read_or_default(dir, CONFIG)?;
    if desired.version != 1
        || desired.public_port == Some(0)
        || desired
            .origin
            .as_deref()
            .is_some_and(|o| remote_host(o).is_none())
        || desired.node_id.as_deref().is_some_and(|n| !valid_node(n))
        || desired.backend.as_deref().is_some_and(|b| !valid_node(b))
        || desired.origin.is_some() != desired.node_id.is_some()
        || desired.origin.is_some() != desired.backend.is_some()
    {
        return Err(STORE);
    }
    Ok(desired)
}

fn read_registry(dir: &File) -> Result<Registry> {
    let registry: Registry = read_or_default(dir, DEVICES)?;
    let mut ids = HashSet::new();
    if registry.version != 1
        || registry.devices.iter().any(|d| {
            !device_id(&d.id)
                || !ids.insert(&d.id)
                || d.name.chars().count() > 80
                || !hex(&d.hash)
                || !valid_node(&d.node_id)
                || remote_host(&d.origin).is_none()
                || timestamp(&d.created_at).is_err()
                || timestamp(&d.expires_at).is_err()
                || d.revoked_at
                    .as_deref()
                    .is_some_and(|t| timestamp(t).is_err())
                || d.serve_login_digest.as_deref().is_some_and(|v| !hex(v))
        })
    {
        return Err(STORE);
    }
    Ok(registry)
}

fn write(dir: &File, name: &str, record: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(record).map_err(|_| STORE)?;
    if bytes.len() > STORE_LIMIT {
        return Err(STORE);
    }
    atomic(dir, name, &bytes).map_err(|_| STORE)
}

struct Challenge {
    token_hash: String,
    code_hash: String,
    expires_at: u64,
    attempts: u8,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Pairing {
    pub url: String,
    pub code: String,
    pub expires_at: u64,
    qr_svg_data_url: String,
}

pub(crate) fn pairing_qr(url: &str) -> Result<String> {
    let qr = qrcode::QrCode::new(url).map_err(|_| UNAVAILABLE)?;
    // Four modules of quiet zone on every side, independent of the page theme.
    let size = qr.width() + 8;
    let mut svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}" shape-rendering="crispEdges"><rect width="{size}" height="{size}" fill="white"/><g fill="black">"#
    );
    for y in 0..qr.width() {
        for x in 0..qr.width() {
            if qr[(x, y)] == qrcode::Color::Dark {
                write!(
                    svg,
                    r#"<rect x="{}" y="{}" width="1" height="1"/>"#,
                    x + 4,
                    y + 4
                )
                .expect("writing to a String succeeds");
            }
        }
    }
    svg.push_str("</g></svg>");
    Ok(format!(
        "data:image/svg+xml;base64,{}",
        STANDARD.encode(svg)
    ))
}

pub(crate) enum PairSecret<'a> {
    Token(&'a str),
    Code(&'a str),
}

struct ManagementGrant {
    host: String,
    browser_hash: String,
    expires_at: u64,
}

impl ManagementGrant {
    fn matches(&self, host: &str, browser_hash: &str) -> bool {
        self.expires_at > crate::now()
            && self.host == host
            && equal(&self.browser_hash, browser_hash)
    }
}

#[derive(Clone, Default)]
struct Observation {
    alternate_port: Option<u16>,
    default_port_available: bool,
    action_url: Option<String>,
    candidate: Option<VerifiedProxy>,
    reconfirm: bool,
    shell: Option<&'static str>,
    command: Option<String>,
    manual_command: Option<String>,
}

#[derive(Default)]
struct Live {
    revision: u64,
    gate: u64,
    desired: Option<Desired>,
    reserved_hostnames: HashSet<String>,
    status: Option<TransportStatus>,
    observation: Observation,
    lease: Option<watch::Receiver<system::LeaseState>>,
    suspended: bool,
    challenge: Option<Challenge>,
    management: HashMap<String, ManagementGrant>,
    recovery: bool,
    unknown_hosts: bool,
}

impl Live {
    fn close(&mut self) {
        self.gate = self.gate.wrapping_add(1);
        self.status = None;
        self.observation = Observation::default();
        self.lease = None;
        self.challenge = None;
    }

    fn proxy(&self) -> Option<&VerifiedProxy> {
        if self.suspended
            || self.lease.as_ref().is_some_and(|lease| {
                lease.has_changed().is_err() || *lease.borrow() != system::LeaseState::Running
            })
        {
            return None;
        }
        self.status.as_ref()?.verified.as_ref()
    }

    fn reserve(&mut self, desired: &Desired) {
        if let Some(host) = desired
            .origin
            .as_deref()
            .and_then(remote_host)
            .and_then(|host| serve_hostname(&host))
        {
            self.reserved_hostnames.insert(host);
        }
    }
}

struct Inner {
    live: Mutex<Live>,
    changes: watch::Sender<()>,
    terminals: Mutex<std::sync::Weak<crate::terminal::Inner>>,
    controller: Arc<dyn Controller>,
}

#[derive(Clone)]
pub struct RemoteAccess(Arc<Inner>);

impl Default for RemoteAccess {
    fn default() -> Self {
        Self::new(Arc::new(UnconfiguredController))
    }
}

impl RemoteAccess {
    pub fn new(controller: Arc<dyn Controller>) -> Self {
        Self(Arc::new(Inner {
            live: Mutex::new(Live::default()),
            changes: watch::channel(()).0,
            terminals: Default::default(),
            controller,
        }))
    }

    /// Each update wakes observers. A receiver must reread the current revision,
    /// since watch notifications can be coalesced.
    pub fn subscribe(&self) -> watch::Receiver<()> {
        self.0.changes.subscribe()
    }

    pub(crate) fn preview_gate(&self) -> Option<u64> {
        let live = self.0.live.lock().unwrap();
        live.proxy().map(|_| live.gate)
    }

    fn preview_transport(&self) -> Option<(u64, Option<watch::Receiver<system::LeaseState>>)> {
        let live = self.0.live.lock().unwrap();
        live.proxy().map(|_| (live.gate, live.lease.clone()))
    }

    fn notify(&self) {
        self.0.changes.send_replace(());
    }

    fn transact<T>(
        &self,
        path: Option<&Path>,
        f: impl FnOnce(&mut Live, &File, Desired, Registry) -> Result<T>,
    ) -> Result<T> {
        let mut live = self.0.live.lock().unwrap();
        let result = (|| {
            live.unknown_hosts = true;
            let dir = root(path.ok_or(STORE)?).map_err(|_| STORE)?;
            let desired = read_desired(&dir)?;
            live.unknown_hosts = false;
            live.reserve(&desired);
            if live
                .desired
                .as_ref()
                .is_some_and(|previous| previous != &desired)
            {
                live.close();
                live.revision = live.revision.wrapping_add(1);
                self.notify();
            }
            live.desired = Some(desired.clone());
            let registry = read_registry(&dir)?;
            live.recovery = false;
            f(&mut live, &dir, desired, registry)
        })();
        if result.as_ref().is_err_and(|&error| error == STORE) && !live.recovery {
            live.close();
            live.revision = live.revision.wrapping_add(1);
            live.recovery = true;
            self.notify();
        }
        result
    }

    pub fn desired(&self, path: Option<&Path>) -> Result<(u64, Desired)> {
        self.transact(path, |live, _, desired, _| Ok((live.revision, desired)))
    }

    pub fn status(&self, path: Option<&Path>) -> Result<Status> {
        let (revision, desired, status, observation, verified_at) =
            self.transact(path, |live, _, desired, _| {
                let verified_at = live.proxy().map(|p| p.verified_at);
                let mut status = live.status.clone();
                if let Some(status) = status.as_mut()
                    && status.verified.is_some()
                    && verified_at.is_none()
                {
                    status.phase = "drifted".into();
                    status.issue = Some("leaseEnded".into());
                }
                Ok((
                    live.revision,
                    desired,
                    status,
                    live.observation.clone(),
                    verified_at,
                ))
            })?;
        let status = status.unwrap_or_else(|| self.0.controller.pending(&desired));
        let candidate = observation.candidate.as_ref();
        let public_port = desired
            .public_port
            .or_else(|| desired.origin.as_deref().and_then(remote_port))
            .or_else(|| candidate.and_then(|p| remote_port(&p.origin)));
        Ok(Status {
            revision,
            desired_enabled: desired.desired_enabled,
            phase: status.phase,
            issue: status.issue,
            backend: candidate.map(|p| p.backend.clone()).or(desired.backend),
            mode: desired.mode,
            origin: desired
                .origin
                .or_else(|| candidate.map(|p| p.origin.clone())),
            public_port,
            verified_at,
            step: status.step,
            alternate_port: observation.alternate_port,
            default_port_available: observation.default_port_available,
            shell: observation.shell,
            command: observation.command,
            manual_command: observation.manual_command,
            action_url: observation.action_url,
            observed_origin: observation
                .reconfirm
                .then(|| candidate.map(|p| p.origin.clone()))
                .flatten(),
        })
    }

    pub fn update(
        &self,
        path: Option<&Path>,
        expected_revision: u64,
        enabled: bool,
        mode: Option<Mode>,
        public_port: Option<u16>,
    ) -> Result<()> {
        self.update_confirming(path, expected_revision, enabled, mode, public_port, false)
    }

    fn update_confirming(
        &self,
        path: Option<&Path>,
        expected_revision: u64,
        enabled: bool,
        mode: Option<Mode>,
        public_port: Option<u16>,
        confirm_identity: bool,
    ) -> Result<()> {
        self.transact(path, |live, dir, current, _| {
            if live.suspended {
                return Err("remote-stale");
            }
            if public_port == Some(0) || confirm_identity && !enabled {
                return Err("remote-invalid");
            }
            let mut desired = Desired {
                desired_enabled: enabled,
                mode: mode.unwrap_or(current.mode),
                public_port: public_port.or(current.public_port),
                ..current.clone()
            };
            if confirm_identity {
                let candidate = live
                    .observation
                    .candidate
                    .as_ref()
                    .filter(|_| live.observation.reconfirm)
                    .filter(|p| {
                        desired
                            .public_port
                            .is_none_or(|port| Some(port) == remote_port(&p.origin))
                    })
                    .ok_or("remote-stale")?;
                desired.backend = Some(candidate.backend.clone());
                desired.node_id = Some(candidate.node_id.clone());
                desired.origin = Some(candidate.origin.clone());
            }
            if desired == current {
                return Ok(());
            }
            if expected_revision != live.revision {
                return Err("remote-stale");
            }
            live.close();
            live.revision = live.revision.wrapping_add(1);
            self.notify();
            write(dir, CONFIG, &desired)?;
            live.desired = Some(desired);
            Ok(())
        })
    }

    pub fn publish(
        &self,
        path: Option<&Path>,
        expected_revision: u64,
        status: TransportStatus,
    ) -> Result<()> {
        self.publish_observation(
            path,
            expected_revision,
            true,
            status,
            Observation::default(),
            None,
        )
    }

    fn publish_observation(
        &self,
        path: Option<&Path>,
        expected_revision: u64,
        enabled: bool,
        status: TransportStatus,
        observation: Observation,
        lease: Option<watch::Receiver<system::LeaseState>>,
    ) -> Result<()> {
        self.transact(path, |live, dir, mut desired, _| {
            if live.suspended
                || expected_revision != live.revision
                || desired.desired_enabled != enabled
            {
                return Err("remote-stale");
            }
            if let Some(p) = &status.verified {
                if remote_host(&p.origin).is_none()
                    || !p.peer.is_loopback()
                    || !valid_node(&p.node_id)
                    || !valid_node(&p.backend)
                    || desired
                        .public_port
                        .is_some_and(|port| Some(port) != remote_port(&p.origin))
                {
                    live.close();
                    self.notify();
                    return Err(UNAVAILABLE);
                }
                let previous = desired.clone();
                desired.backend = Some(p.backend.clone());
                desired.node_id = Some(p.node_id.clone());
                desired.origin = Some(p.origin.clone());
                if desired != previous {
                    write(dir, CONFIG, &desired)?;
                    live.reserve(&desired);
                    live.desired = Some(desired);
                }
            }
            let route = |p: Option<&VerifiedProxy>| {
                p.map(|p| {
                    (
                        p.peer,
                        p.node_id.clone(),
                        p.origin.clone(),
                        p.backend.clone(),
                    )
                })
            };
            let previous_route = live.status.as_ref().and_then(|s| s.verified.as_ref());
            let new_confirmation = observation.reconfirm
                && (!live.observation.reconfirm
                    || observation.candidate != live.observation.candidate);
            if route(previous_route) != route(status.verified.as_ref()) {
                live.close();
            }
            if new_confirmation {
                // An approval must refer to the identity the local user saw.
                live.revision = live.revision.wrapping_add(1);
            }
            let changed = new_confirmation || live.status.as_ref() != Some(&status);
            live.status = Some(status);
            live.observation = observation;
            live.lease = lease;
            if changed {
                self.notify();
            }
            Ok(())
        })
    }

    fn reserve_candidate(&self, path: &Path, revision: u64, origin: &str) -> Result<()> {
        self.transact(Some(path), |live, _, desired, _| {
            if live.suspended || live.revision != revision || !desired.desired_enabled {
                return Err("remote-stale");
            }
            let host = remote_host(origin)
                .and_then(|host| serve_hostname(&host))
                .ok_or(UNAVAILABLE)?;
            live.reserved_hostnames.insert(host);
            Ok(())
        })
    }

    fn suspend(&self) {
        let mut live = self.0.live.lock().unwrap();
        live.suspended = true;
        live.close();
        self.notify();
    }

    pub(crate) fn claims(&self, authority: &str) -> bool {
        let Some(hostname) = serve_hostname(authority) else {
            return false;
        };
        let live = self.0.live.lock().unwrap();
        live.reserved_hostnames.contains(&hostname) || live.unknown_hosts
    }

    pub(crate) fn boundary(
        &self,
        headers: &HeaderMap,
        method: &Method,
        peer: Option<IpAddr>,
    ) -> Result<()> {
        validate_proxy(
            self.0.live.lock().unwrap().proxy().ok_or(UNAVAILABLE)?,
            headers,
            Some(method),
            peer,
        )
        .map(|_| ())
    }

    pub(crate) fn access(
        &self,
        path: Option<&Path>,
        headers: &HeaderMap,
        peer: Option<IpAddr>,
        expected_gate: Option<u64>,
    ) -> Result<(PublicDevice, String, u64)> {
        self.transact(path, |live, _, desired, registry| {
            let proxy = live
                .proxy()
                .filter(|_| desired.desired_enabled)
                .ok_or(UNAVAILABLE)?;
            if expected_gate.is_some_and(|expected| live.gate != expected) {
                return Err("device-required");
            }
            let binding = validate_proxy(proxy, headers, None, peer)?;
            let token = unique_cookie(headers, COOKIE)
                .filter(|t| valid_token(t))
                .ok_or("device-required")?;
            let hash = digest(token.as_bytes());
            let device = registry
                .devices
                .iter()
                .find(|d| {
                    equal(&d.hash, &hash)
                        && d.node_id == proxy.node_id
                        && d.origin == proxy.origin
                        && d.serve_login_digest == binding
                        && d.active()
                })
                .ok_or("device-required")?;
            Ok((device.public(), device.origin.clone(), live.gate))
        })
    }

    pub(crate) fn create_pairing(&self, path: Option<&Path>) -> Result<Pairing> {
        self.transact(path, |live, _, _, _| {
            let origin = live.proxy().ok_or(UNAVAILABLE)?.origin.clone();
            let token = token();
            let code = loop {
                let mut bytes = [0; 4];
                openssl::rand::rand_bytes(&mut bytes)
                    .map_err(|_| "remote-transport-unavailable")?;
                let candidate = u32::from_ne_bytes(bytes);
                if candidate < u32::MAX - u32::MAX % CODE_SPACE {
                    let code = format!("{:08}", candidate % CODE_SPACE);
                    if live
                        .challenge
                        .as_ref()
                        .is_none_or(|c| !equal(&c.code_hash, &digest(code.as_bytes())))
                    {
                        break code;
                    }
                }
            };
            let url = format!("{origin}/#pair={token}");
            let qr_svg_data_url = pairing_qr(&url)?;
            let expires_at = crate::now() + CHALLENGE_MS;
            live.challenge = Some(Challenge {
                token_hash: digest(token.as_bytes()),
                code_hash: digest(code.as_bytes()),
                expires_at,
                attempts: 0,
            });
            Ok(Pairing {
                url,
                code,
                expires_at,
                qr_svg_data_url,
            })
        })
    }

    pub(crate) fn redeem(
        &self,
        path: Option<&Path>,
        headers: &HeaderMap,
        peer: Option<IpAddr>,
        secret: PairSecret<'_>,
        name: &str,
    ) -> Result<(PublicDevice, String)> {
        self.transact(path, |live, dir, _, mut registry| {
            let proxy = live.proxy().ok_or(UNAVAILABLE)?;
            let binding = validate_proxy(proxy, headers, Some(&Method::POST), peer)?;
            let origin = proxy.origin.clone();
            let node_id = proxy.node_id.clone();
            let challenge = live.challenge.as_mut().ok_or("pairing-invalid")?;
            if crate::now() >= challenge.expires_at || challenge.attempts >= 5 {
                return Err("pairing-invalid");
            }
            challenge.attempts += 1;
            let (candidate, hash) = match secret {
                PairSecret::Token(token) => (token, &challenge.token_hash),
                PairSecret::Code(code) => (code, &challenge.code_hash),
            };
            if !equal(&digest(candidate.as_bytes()), hash) {
                return Err("pairing-invalid");
            }

            let token = token();
            let device = Device {
                id: format!("remote-{}", uuid::Uuid::new_v4()),
                name: name.chars().take(80).collect(),
                created_at: now_iso(),
                expires_at: expiry().map_err(|_| STORE)?,
                revoked_at: None,
                hash: digest(token.as_bytes()),
                node_id,
                origin,
                serve_login_digest: binding,
            };
            let public = device.public();
            registry.devices.push(device);
            // Consume even if a partial filesystem failure makes the outcome uncertain.
            live.challenge = None;
            write(dir, DEVICES, &registry)?;
            Ok((public, remote_cookie(&token, REMEMBER_SECONDS)))
        })
    }

    pub(crate) fn devices(&self, path: Option<&Path>) -> Result<Vec<PublicDevice>> {
        self.transact(path, |_, _, _, registry| {
            Ok(registry.devices.iter().map(Device::public).collect())
        })
    }

    pub(crate) fn active_device_ids(&self, path: Option<&Path>) -> Result<HashSet<String>> {
        // Delivery subscriptions survive a transport suspension and are still
        // removed on expiry or durable device revocation.
        self.transact(path, |_, _, _, registry| {
            Ok(registry
                .devices
                .into_iter()
                .filter(Device::active)
                .map(|d| d.id)
                .collect())
        })
    }

    pub(crate) fn delivery_allowed(&self, path: Option<&Path>, id: &str) -> bool {
        self.transact(path, |live, _, _, registry| {
            let proxy = live.proxy().ok_or(UNAVAILABLE)?;
            Ok(registry.devices.iter().any(|d| {
                d.id == id && d.origin == proxy.origin && d.node_id == proxy.node_id && d.active()
            }))
        })
        .unwrap_or(false)
    }

    pub(crate) fn bind_terminals(&self, terminals: std::sync::Weak<crate::terminal::Inner>) {
        *self.0.terminals.lock().unwrap() = terminals;
    }

    pub(crate) fn revoke(&self, path: Option<&Path>, id: &str) -> Result<()> {
        self.transact(path, |_, dir, _, mut registry| {
            let device = registry
                .devices
                .iter_mut()
                .find(|d| d.id == id)
                .ok_or("device-unknown")?;
            if device.revoked_at.is_none() {
                device.revoked_at = Some(now_iso());
                write(dir, DEVICES, &registry)?;
                self.notify();
            }
            Ok(())
        })?;
        // Run after leaving the registry transaction. Terminal admission can
        // safely re-check the device while holding the terminal manager lock.
        let terminals = self.0.terminals.lock().unwrap().clone();
        crate::terminal::Manager::revoke_remote(&terminals, id);
        Ok(())
    }

    pub(crate) fn issue_management(&self, host: &str, browser_token: &str) -> String {
        let key = token();
        let mut live = self.0.live.lock().unwrap();
        let now = crate::now();
        live.management.retain(|_, g| g.expires_at > now);
        if live.management.len() >= 128
            && let Some(oldest) = live
                .management
                .iter()
                .min_by_key(|(_, g)| g.expires_at)
                .map(|(k, _)| k.clone())
        {
            live.management.remove(&oldest);
        }
        live.management.insert(
            digest(key.as_bytes()),
            ManagementGrant {
                host: host.to_owned(),
                browser_hash: digest(browser_token.as_bytes()),
                expires_at: now + MANAGEMENT_SECONDS * 1000,
            },
        );
        format!(
            "{MANAGEMENT_COOKIE}={key}; Path=/api/remote-access; HttpOnly; SameSite=Strict; Max-Age={MANAGEMENT_SECONDS}"
        )
    }

    pub(crate) fn has_management_grant(&self, host: &str, headers: &HeaderMap) -> bool {
        let Some(browser) = unique_cookie(headers, crate::web_identity::PAIRED_COOKIE) else {
            return false;
        };
        let Some(grant) = unique_cookie(headers, MANAGEMENT_COOKIE) else {
            return false;
        };
        let browser_hash = digest(browser.as_bytes());
        self.0
            .live
            .lock()
            .unwrap()
            .management
            .get(&digest(grant.as_bytes()))
            .is_some_and(|g| g.matches(host, &browser_hash))
    }

    // The management cookie's restricted path excludes /api/browser-device.
    // This UI hint carries no authority at the management routes.
    pub(crate) fn management_hint(&self, host: &str, headers: &HeaderMap) -> bool {
        let Some(browser) = unique_cookie(headers, crate::web_identity::PAIRED_COOKIE) else {
            return false;
        };
        let browser_hash = digest(browser.as_bytes());
        self.0
            .live
            .lock()
            .unwrap()
            .management
            .values()
            .any(|g| g.matches(host, &browser_hash))
    }
}

pub(crate) fn remote_cookie(token: &str, seconds: u64) -> String {
    format!("{COOKIE}={token}; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age={seconds}")
}

pub(crate) fn single<'a>(headers: &'a HeaderMap, key: &str) -> Result<Option<&'a str>> {
    let mut values = headers.get_all(key).iter();
    let first = values.next();
    if values.next().is_some() {
        return Err("request-forbidden");
    }
    first
        .map(|v| v.to_str().map_err(|_| "request-forbidden"))
        .transpose()
}

pub(crate) fn unique_cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut matches = headers
        .get_all("cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';').map(str::trim))
        .filter_map(|c| {
            c.split_once('=')
                .filter(|(k, _)| *k == name)
                .map(|(_, v)| v)
        });
    let value = matches.next()?;
    matches.next().is_none().then_some(value)
}

pub(crate) fn funnel(headers: &HeaderMap) -> bool {
    headers.keys().any(|k| k.as_str().contains("funnel"))
}

pub(crate) fn direct_local<'a>(
    headers: &'a HeaderMap,
    method: &Method,
    host: &str,
    peer: Option<IpAddr>,
) -> Option<&'a str> {
    let request_host = single(headers, "host").ok()??;
    let port = host.rsplit_once(':')?.1;
    if !peer.is_some_and(|p| p.is_loopback())
        || !(request_host == format!("127.0.0.1:{port}")
            || request_host == format!("localhost:{port}"))
        || funnel(headers)
        || headers.keys().any(|k| {
            let k = k.as_str();
            matches!(k, "forwarded" | "via" | "x-real-ip" | "x-original-host")
                || k.starts_with("x-forwarded-")
                || k.starts_with("tailscale-")
                || k.starts_with("x-tailscale-")
        })
        || !origin_matches(headers, &format!("http://{request_host}"), Some(method)).ok()?
    {
        return None;
    }
    Some(request_host)
}

fn origin_matches(headers: &HeaderMap, origin: &str, method: Option<&Method>) -> Result<bool> {
    let upgrade = single(headers, "upgrade")?.is_some();
    let required = upgrade || method.is_some_and(|m| m != Method::GET && m != Method::HEAD);
    Ok(single(headers, "origin")?.map_or(!required, |supplied| origin == supplied))
}

fn validate_proxy(
    proxy: &VerifiedProxy,
    headers: &HeaderMap,
    method: Option<&Method>,
    peer: Option<IpAddr>,
) -> Result<Option<String>> {
    if peer != Some(proxy.peer) || funnel(headers) {
        return Err("request-forbidden");
    }
    let host = remote_host(&proxy.origin).ok_or("request-forbidden")?;
    if single(headers, "host")? != Some(host.as_str())
        || single(headers, "x-forwarded-host")? != Some(host.as_str())
        || single(headers, "x-forwarded-proto")? != Some("https")
        || headers.keys().any(|k| {
            let k = k.as_str();
            matches!(k, "forwarded" | "x-real-ip" | "x-original-host")
                || k.starts_with("x-forwarded-")
                    && !matches!(
                        k,
                        "x-forwarded-host" | "x-forwarded-proto" | "x-forwarded-for"
                    )
        })
        || !origin_matches(headers, &proxy.origin, method)?
    {
        return Err("request-forbidden");
    }
    single(headers, "x-forwarded-for")?;
    for name in [
        "tailscale-user-name",
        "tailscale-user-profile-pic",
        "tailscale-headers-info",
    ] {
        single(headers, name)?;
    }
    single(headers, "tailscale-user-login")?
        .map(|login| {
            if login.is_empty()
                || login.len() > 512
                || login
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control() || c == ',')
            {
                return Err("request-forbidden");
            }
            Ok(digest(
                serde_json::to_string(&[proxy.origin.as_str(), login])
                    .unwrap()
                    .as_bytes(),
            ))
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Store, server::App, web_identity::Identity};
    use axum::{
        Router,
        body::{Body, to_bytes},
        extract::ConnectInfo,
        http::{Request, StatusCode, header},
        response::Response,
    };
    use serde_json::{Value, json};
    use std::{net::SocketAddr, os::unix::fs::PermissionsExt, time::Duration};
    use tower::ServiceExt;

    const LOCAL: &str = "127.0.0.1:3333";
    const HOST: &str = "desktop.tailnet.ts.net:8443";
    const ORIGIN: &str = "https://desktop.tailnet.ts.net:8443";
    const PEER: &str = "127.0.0.1:45782";
    const OTHER_PEER: &str = "127.0.0.2:45782";

    struct Fixture {
        state: tempfile::TempDir,
        identity: Identity,
        router: Router,
        launcher: String,
        app: App,
    }

    fn local(method: Method, uri: &str, cookie: &str, body: impl Into<Body>) -> Request<Body> {
        Request::builder()
            .method(method)
            .uri(uri)
            .header("host", LOCAL)
            .header("origin", format!("http://{LOCAL}"))
            .header("content-type", "application/json")
            .header("cookie", cookie)
            .extension(ConnectInfo(PEER.parse::<SocketAddr>().unwrap()))
            .body(body.into())
            .unwrap()
    }

    fn phone(method: Method, uri: &str, cookie: &str, body: Option<Value>) -> Request<Body> {
        let mut request = local(
            method,
            uri,
            cookie,
            body.map_or_else(Body::empty, |b| Body::from(b.to_string())),
        );
        let headers = request.headers_mut();
        headers.insert("host", HOST.parse().unwrap());
        headers.insert("x-forwarded-host", HOST.parse().unwrap());
        headers.insert("x-forwarded-proto", "https".parse().unwrap());
        headers.insert("origin", ORIGIN.parse().unwrap());
        headers.insert("tailscale-user-login", "phone@example.com".parse().unwrap());
        request
    }

    async fn payload(response: Response) -> Value {
        serde_json::from_slice(&to_bytes(response.into_body(), 16_384).await.unwrap()).unwrap()
    }

    fn response_cookie(response: &Response) -> String {
        response.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .into()
    }

    fn verified() -> TransportStatus {
        TransportStatus {
            phase: "ready".into(),
            issue: None,
            step: None,
            verified: Some(VerifiedProxy {
                backend: "tailscale".into(),
                node_id: "stable-node".into(),
                peer: PEER.parse::<SocketAddr>().unwrap().ip(),
                origin: ORIGIN.into(),
                verified_at: crate::now(),
            }),
        }
    }

    impl Fixture {
        async fn new() -> Self {
            Self::with_storage(false).await
        }

        async fn with_storage(disk: bool) -> Self {
            let state = tempfile::tempdir().unwrap();
            fs::set_permissions(state.path(), fs::Permissions::from_mode(0o700)).unwrap();
            let project = state.path().to_str().unwrap();
            let store = if disk {
                Store::open(&state.path().join("state.db"), project).unwrap()
            } else {
                Store::open_memory(project).unwrap()
            };
            let app = App::new(
                store,
                LOCAL.into(),
                "/missing/native".into(),
                None,
                "admin".into(),
                "deck2 open".into(),
            );
            let identity = Identity::discover(state.path()).unwrap();
            app.browser_identity(identity.clone());
            app.storage.isolate_legacy();
            if disk {
                *app.artifact_store.lock().unwrap() = Some(state.path().join("managed"));
            }
            let router = crate::server::router(app.clone());
            let response = router
                .clone()
                .oneshot(local(Method::POST, "/auth", "", app.issue_launch()))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NO_CONTENT);
            let launcher = response_cookie(&response);
            Self {
                state,
                identity,
                router,
                launcher,
                app,
            }
        }

        async fn call(&self, request: Request<Body>) -> Response {
            let response = self.router.clone().oneshot(request).await.unwrap();
            assert_eq!(response.headers()["cache-control"], "no-store");
            response
        }

        async fn manage(&self, method: Method, path: &str, body: Option<Value>) -> Response {
            self.call(local(
                method,
                path,
                &self.launcher,
                body.map_or_else(Body::empty, |b| Body::from(b.to_string())),
            ))
            .await
        }

        async fn enable(&self) {
            let response = self
                .manage(
                    Method::PUT,
                    "/api/remote-access",
                    Some(json!({
                        "enabled": true, "expectedRevision": 0, "publicPort": 8443,
                    })),
                )
                .await;
            assert_eq!(response.status(), StatusCode::OK);
            let status = payload(response).await;
            assert_eq!(status["verifiedAt"], Value::Null);
            self.identity
                .remote
                .publish(
                    Some(self.state.path()),
                    status["revision"].as_u64().unwrap(),
                    verified(),
                )
                .unwrap();
        }

        async fn pair(&self) -> Value {
            let response = self
                .manage(Method::POST, "/api/remote-access/pairings", None)
                .await;
            assert_eq!(response.status(), StatusCode::OK);
            // Pairing responses include the complete SVG QR data URL.
            let body = to_bytes(response.into_body(), 256 * 1024).await.unwrap();
            serde_json::from_slice(&body).unwrap()
        }
    }

    fn pair_token(pairing: &Value) -> &str {
        pairing["url"]
            .as_str()
            .unwrap()
            .split_once("#pair=")
            .unwrap()
            .1
    }

    #[tokio::test]
    async fn storage_routes_keep_details_and_maintenance_on_the_host() {
        let f = Fixture::with_storage(true).await;
        f.enable().await;
        let pairing = f.pair().await;
        let redemption = f.call(phone(Method::POST, "/pair", "", Some(json!({
            "token": pair_token(&pairing), "name": "Phone",
        })))).await;
        assert_eq!(redemption.status(), StatusCode::OK);
        let cookie = response_cookie(&redemption);
        let body = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let aggregate = f.call(phone(Method::GET, "/api/storage", &cookie, None)).await;
                assert_eq!(aggregate.status(), StatusCode::OK);
                let body = payload(aggregate).await;
                assert_eq!(body["canViewDetails"], false);
                if body["complete"] == true { break body; }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        assert!(body["totalAllocatedBytes"].as_u64().unwrap() > 0);
        for private in ["paths", "topProjects", "topSessions", "databaseComponents", "eligibleLogArchives"] {
            assert!(body.get(private).is_none());
        }
        let generation = body["generation"].as_str().unwrap();
        let details = format!("/api/storage/details?generation={generation}");
        for (method, path) in [
            (Method::GET, details.as_str()),
            (Method::POST, "/api/storage/refresh"),
            (Method::POST, "/api/storage/clear-old-logs"),
        ] {
            let response = f.call(phone(method, path, &cookie, Some(json!({"generation":generation})))).await;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
        }
        let unauthenticated = f.call(phone(Method::GET, "/api/storage", "", None)).await;
        assert_eq!(unauthenticated.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn dictation_setup_denies_paired_remote_and_spoofed_launcher() {
        let f = Fixture::new().await;
        f.enable().await;
        let pairing = f.pair().await;
        let redemption = f.call(phone(Method::POST, "/pair", "", Some(json!({
            "token": pair_token(&pairing), "name": "Phone",
        })))).await;
        assert_eq!(redemption.status(), StatusCode::OK);
        let paired = response_cookie(&redemption);
        for cookie in [&paired, &f.launcher] {
            for (method, path) in [
                (Method::GET, "/api/dictation/setup"),
                (Method::POST, "/api/dictation/install"),
                (Method::POST, "/api/dictation/open"),
            ] {
                let request = phone(method, path, cookie, Some(json!({"confirm":true})));
                let response = f.call(request).await;
                assert_eq!(response.status(), StatusCode::FORBIDDEN);
                assert_eq!(payload(response).await["code"], "remote-control-required");
            }
        }
    }

    #[tokio::test]
    async fn migration_routes_use_direct_pc_management_authority() {
        let f = Fixture::new().await;
        f.enable().await;
        for (method, path) in [
            (Method::GET, "/api/migration/preview"),
            (Method::GET, "/api/migration/status"),
            (Method::POST, "/api/migration/run"),
        ] {
            let response = f.call(phone(method, path, &f.launcher, None)).await;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            assert_eq!(payload(response).await["code"], "request-forbidden");
        }
        assert_eq!(
            f.manage(Method::GET, "/api/migration/status", None).await.status(),
            StatusCode::OK
        );
    }

    #[tokio::test]
    async fn launcher_controls_desired_state_and_restart_requires_fresh_verification() {
        let f = Fixture::new().await;
        let status = payload(f.manage(Method::GET, "/api/remote-access", None).await).await;
        assert_eq!(status["desiredEnabled"], false);
        assert_eq!(status["revision"], 0);
        f.enable().await;
        let request = json!({"enabled":true,"expectedRevision":0,"publicPort":8443});
        assert_eq!(
            f.manage(Method::PUT, "/api/remote-access", Some(request))
                .await
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            f.manage(
                Method::PUT,
                "/api/remote-access",
                Some(json!({
                    "enabled":false,"expectedRevision":0,
                }))
            )
            .await
            .status(),
            StatusCode::CONFLICT
        );
        let before = payload(f.manage(Method::GET, "/api/remote-access", None).await).await;
        assert_eq!(before["origin"], ORIGIN);
        assert!(before["verifiedAt"].is_number());
        let restarted = Identity::discover(f.state.path()).unwrap();
        assert!(restarted.managed(phone(Method::GET, "/", "", None).headers()));
        let status = serde_json::to_value(
            restarted
                .remote
                .status(restarted.local_state.as_deref())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(status["desiredEnabled"], true);
        assert_eq!(status["verifiedAt"], Value::Null);
        assert!(matches!(
            restarted
                .remote
                .create_pairing(restarted.local_state.as_deref()),
            Err(UNAVAILABLE)
        ));
    }

    #[tokio::test]
    async fn pairing_svg_decodes_to_the_returned_url() {
        let fixture = Fixture::new().await;
        fixture.enable().await;
        let pairing = fixture.pair().await;
        let data = pairing["qrSvgDataUrl"].as_str().unwrap();
        let svg = String::from_utf8(
            STANDARD
                .decode(data.strip_prefix("data:image/svg+xml;base64,").unwrap())
                .unwrap(),
        )
        .unwrap();
        let viewbox = svg
            .split_once(r#"viewBox="0 0 "#)
            .unwrap()
            .1
            .split('"')
            .next()
            .unwrap();
        let (width, height) = viewbox.split_once(' ').unwrap();
        let size: usize = width.parse().unwrap();
        assert_eq!(width, height);
        let mut dark = HashSet::new();
        for rect in svg.split(r#"<rect x=""#).skip(1) {
            let (x, rest) = rect.split_once(r#"" y=""#).unwrap();
            let y = rest.split('"').next().unwrap();
            let (x, y): (usize, usize) = (x.parse().unwrap(), y.parse().unwrap());
            assert!((4..size - 4).contains(&x) && (4..size - 4).contains(&y));
            assert!(dark.insert((x, y)));
        }
        assert!(!dark.is_empty());
        assert!(svg.ends_with("</g></svg>"));
        let mut pixels = rqrr::PreparedImage::prepare_from_bitmap(size * 4, size * 4, |x, y| {
            dark.contains(&(x / 4, y / 4))
        });
        let grids = pixels.detect_grids();
        assert_eq!(grids.len(), 1);
        assert_eq!(
            grids[0].decode().unwrap().1,
            pairing["url"].as_str().unwrap()
        );
    }

    #[tokio::test]
    async fn verified_serve_terminal_access_cannot_enable_it_and_is_revoked() {
        use futures_util::StreamExt;
        use tokio_tungstenite::{client_async, tungstenite::{Message, client::IntoClientRequest}};

        let f = Fixture::new().await;
        f.enable().await;
        let pairing = f.pair().await;
        let response = f.call(phone(Method::POST, "/pair", "", Some(json!({
            "token": pair_token(&pairing), "name": "Terminal phone",
        })))).await;
        assert_eq!(response.status(), StatusCode::OK);
        let cookie = response_cookie(&response);
        let device = payload(response).await["device"]["id"].as_str().unwrap().to_owned();
        let config = "/api/terminals/config";
        let terminals = "/api/terminals";
        let enable = Some(json!({"enabled": true}));
        let response = f.call(phone(Method::PUT, config, &cookie, enable.clone())).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let response = f.call(phone(Method::GET, config, &cookie, None)).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let response = f.call(phone(Method::GET, terminals, &cookie, None)).await;
        assert_eq!(payload(response).await["code"], "terminals-disabled");
        assert_eq!(f.manage(Method::PUT, config, enable).await.status(), StatusCode::OK);

        let response = f.call(phone(Method::POST, terminals, &cookie,
            Some(json!({"cwd": f.state.path()})))).await;
        assert_eq!(response.status(), StatusCode::CREATED);
        let metadata = payload(response).await;
        let response = f.manage(Method::GET, terminals, None).await;
        let listing = payload(response).await;
        assert_eq!(listing["terminals"].as_array().unwrap().len(), 1);
        assert_eq!(listing["terminals"][0]["id"], metadata["id"]);

        // Serve supplies these headers to the backend. The test binds a real
        // listener so managed request authority must survive the actual upgrade.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let router = f.router.clone();
        let server = tokio::spawn(async move {
            axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>())
                .await.unwrap();
        });
        let url = format!("ws://{address}{terminals}/{}/ws", metadata["id"].as_str().unwrap());
        let mut upgrade = url.into_client_request().unwrap();
        for (key, value) in phone(Method::GET, terminals, &cookie, None).headers() {
            upgrade.headers_mut().insert(key, value.clone());
        }
        let stream = tokio::net::TcpStream::connect(address).await.unwrap();
        let (mut ws, _) = client_async(upgrade, stream).await.unwrap();
        let status = tokio::time::timeout(Duration::from_secs(3), ws.next()).await.unwrap();
        let Some(Ok(Message::Text(status))) = status else { panic!("missing terminal status"); };
        assert_eq!(serde_json::from_str::<Value>(status.as_str()).unwrap()["state"], "attached");

        // The underlying revoke operation must also work for callers outside
        // the browser management endpoint.
        f.identity.remote.revoke(Some(f.state.path()), &device).unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(Ok(Message::Binary(_))) = ws.next().await {}
        }).await.expect("revoked WebSocket disconnected");
        let response = f.call(phone(Method::GET, terminals, &cookie, None)).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let response = f.manage(Method::GET, terminals, None).await;
        assert_eq!(payload(response).await["terminals"], json!([]));
        f.app.close_terminals().await;
        server.abort();
    }

    #[tokio::test]
    async fn only_verified_phone_cookie_authorizes_and_serve_login_remains_bound() {
        let f = Fixture::new().await;
        f.enable().await;
        let pairing = f.pair().await;
        let response = f
            .call(phone(
                Method::POST,
                "/pair",
                "",
                Some(json!({
                    "token": pair_token(&pairing), "name": "Phone",
                })),
            ))
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        let cookie = response_cookie(&response);
        assert!(cookie.starts_with(&format!("{COOKIE}=")));
        let attrs = response.headers()["set-cookie"].to_str().unwrap();
        for attr in [
            "Secure",
            "HttpOnly",
            "SameSite=Strict",
            "Path=/",
            "Max-Age=15552000",
        ] {
            assert!(attrs.contains(attr));
        }
        assert!(!attrs.contains("Domain="));
        let device = payload(response).await["device"].clone();
        let listed = payload(
            f.manage(Method::GET, "/api/remote-access/devices", None)
                .await,
        )
        .await;
        let public = &listed["devices"][0];
        assert_eq!(public["id"], device["id"]);
        assert_eq!(public.as_object().unwrap().len(), 5);
        assert!(timestamp(public["expiresAt"].as_str().unwrap()).unwrap() > crate::now() as i64);

        // The correct phone cookie takes precedence even in a mixed browser jar.
        let both = format!("deck_device={}; {cookie}; {}", token(), f.launcher);
        let status = payload(
            f.call(phone(Method::GET, "/api/browser-device", &both, None))
                .await,
        )
        .await;
        assert_eq!(status["remembered"], true);
        assert_eq!(status["canManageRemoteAccess"], false);
        assert_eq!(
            f.call(phone(Method::GET, "/api/health", &f.launcher, None))
                .await
                .status(),
            StatusCode::FORBIDDEN
        );
        let response = f
            .call(phone(Method::POST, "/api/local-access", &f.launcher, None))
            .await;
        assert_eq!(payload(response).await["code"], "pairing-required");
        assert_eq!(
            f.call(phone(Method::POST, "/api/local-access", &cookie, None))
                .await
                .status(),
            StatusCode::OK
        );
        let mut wrong_login = phone(Method::GET, "/api/health", &cookie, None);
        wrong_login.headers_mut().remove("tailscale-user-login");
        assert_eq!(f.call(wrong_login).await.status(), StatusCode::FORBIDDEN);
        let mut wrong_login = phone(Method::GET, "/api/health", &cookie, None);
        wrong_login.headers_mut().insert(
            "tailscale-user-login",
            "another@example.com".parse().unwrap(),
        );
        assert_eq!(f.call(wrong_login).await.status(), StatusCode::FORBIDDEN);

        let path = format!(
            "/api/remote-access/devices/{}",
            device["id"].as_str().unwrap()
        );
        for _ in 0..2 {
            assert_eq!(
                f.manage(Method::DELETE, &path, None).await.status(),
                StatusCode::OK
            );
        }
        assert_eq!(
            f.call(phone(Method::GET, "/api/health", &cookie, None))
                .await
                .status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            f.manage(
                Method::DELETE,
                "/api/remote-access/devices/original-device",
                None
            )
            .await
            .status(),
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn review_regression_phone_paired_without_login_rejects_a_later_login() {
        let f = Fixture::new().await;
        f.enable().await;
        let pairing = f.pair().await;
        let mut request = phone(
            Method::POST,
            "/pair",
            "",
            Some(json!({"token": pair_token(&pairing)})),
        );
        request.headers_mut().remove("tailscale-user-login");
        let response = f.call(request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let cookie = response_cookie(&response);

        let mut no_login = phone(Method::GET, "/api/health", &cookie, None);
        no_login.headers_mut().remove("tailscale-user-login");
        assert_eq!(f.call(no_login).await.status(), StatusCode::OK);
        assert_eq!(
            f.call(phone(Method::GET, "/api/health", &cookie, None))
                .await
                .status(),
            StatusCode::FORBIDDEN
        );
    }

    #[tokio::test]
    async fn public_and_management_routes_enforce_request_scope() {
        let f = Fixture::new().await;
        f.enable().await;
        let mut wrong_peer = phone(Method::GET, "/", "", None);
        wrong_peer
            .extensions_mut()
            .insert(ConnectInfo(OTHER_PEER.parse::<SocketAddr>().unwrap()));
        assert_eq!(f.call(wrong_peer).await.status(), StatusCode::FORBIDDEN);
        let mut bad_origin = phone(Method::POST, "/pair", "", Some(json!({"code":"00000000"})));
        bad_origin
            .headers_mut()
            .insert("origin", "https://bad.example".parse().unwrap());
        assert_eq!(f.call(bad_origin).await.status(), StatusCode::FORBIDDEN);
        for header in [
            "host",
            "origin",
            "x-forwarded-host",
            "x-forwarded-proto",
            "tailscale-user-login",
        ] {
            let mut duplicate = phone(Method::GET, "/", "", None);
            let duplicate_value = duplicate.headers()[header].clone();
            duplicate.headers_mut().append(header, duplicate_value);
            assert_eq!(
                f.call(duplicate).await.status(),
                StatusCode::FORBIDDEN,
                "{header}"
            );
        }
        let mut funnel = phone(Method::GET, "/", "", None);
        funnel
            .headers_mut()
            .insert("tailscale-funnel-request", "1".parse().unwrap());
        assert_eq!(f.call(funnel).await.status(), StatusCode::FORBIDDEN);
        for path in ["/auth", "/launch", "/api/remote-access"] {
            assert_eq!(
                f.call(phone(Method::POST, path, &f.launcher, None))
                    .await
                    .status(),
                StatusCode::FORBIDDEN
            );
        }
        for header in [
            "forwarded",
            "x-forwarded-host",
            "tailscale-user-login",
            "tailscale-funnel-request",
        ] {
            let mut proxied = local(
                Method::GET,
                "/api/remote-access",
                &f.launcher,
                Body::empty(),
            );
            proxied.headers_mut().insert(header, "x".parse().unwrap());
            assert_eq!(
                f.call(proxied).await.status(),
                StatusCode::FORBIDDEN,
                "{header}"
            );
        }
        let mut no_origin = local(
            Method::PUT,
            "/api/remote-access",
            &f.launcher,
            Body::empty(),
        );
        no_origin.headers_mut().remove("origin");
        assert_eq!(f.call(no_origin).await.status(), StatusCode::FORBIDDEN);
        let no_peer = Request::builder()
            .uri("/api/remote-access")
            .header("host", LOCAL)
            .header("cookie", &f.launcher)
            .body(Body::empty())
            .unwrap();
        assert_eq!(f.call(no_peer).await.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn pairing_expiry_attempt_budget_and_shape_are_enforced() {
        let f = Fixture::new().await;
        f.enable().await;
        let expired = f.pair().await;
        f.identity
            .remote
            .0
            .live
            .lock()
            .unwrap()
            .challenge
            .as_mut()
            .unwrap()
            .expires_at = crate::now();
        assert_eq!(
            f.call(phone(
                Method::POST,
                "/pair",
                "",
                Some(json!({"code":expired["code"]}))
            ))
            .await
            .status(),
            StatusCode::UNAUTHORIZED
        );
        let latest = f.pair().await;
        for invalid in [
            json!({"code":42}),
            json!({"code":latest["code"],"token":pair_token(&latest)}),
        ] {
            assert_eq!(
                f.call(phone(Method::POST, "/pair", "", Some(invalid)))
                    .await
                    .status(),
                StatusCode::UNAUTHORIZED
            );
        }
        let wrong = if latest["code"] == "00000000" {
            "00000001"
        } else {
            "00000000"
        };
        for _ in 0..5 {
            assert_eq!(
                f.call(phone(
                    Method::POST,
                    "/pair",
                    "",
                    Some(json!({"code":wrong}))
                ))
                .await
                .status(),
                StatusCode::UNAUTHORIZED
            );
        }
        assert_eq!(
            f.call(phone(
                Method::POST,
                "/pair",
                "",
                Some(json!({"code":latest["code"]}))
            ))
            .await
            .status(),
            StatusCode::UNAUTHORIZED
        );

        let previous = f.pair().await;
        f.pair().await;
        assert_eq!(
            f.call(phone(
                Method::POST,
                "/pair",
                "",
                Some(json!({"token":pair_token(&previous)}))
            ))
            .await
            .status(),
            StatusCode::UNAUTHORIZED
        );
        f.identity
            .remote
            .0
            .live
            .lock()
            .unwrap()
            .challenge
            .as_mut()
            .unwrap()
            .code_hash = digest(b"00000042");
        assert_eq!(
            f.call(phone(
                Method::POST,
                "/pair",
                "",
                Some(json!({"code":"00000042"}))
            ))
            .await
            .status(),
            StatusCode::OK
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_redemption_commits_only_one_device() {
        let f = Fixture::new().await;
        f.enable().await;
        let pairing = f.pair().await;
        let redeem = || {
            phone(
                Method::POST,
                "/pair",
                "",
                Some(json!({"token":pair_token(&pairing)})),
            )
        };
        let a = tokio::spawn(f.router.clone().oneshot(redeem()));
        let b = tokio::spawn(f.router.clone().oneshot(redeem()));
        let mut statuses = [
            a.await.unwrap().unwrap().status(),
            b.await.unwrap().unwrap().status(),
        ];
        statuses.sort();
        assert_eq!(statuses, [StatusCode::OK, StatusCode::UNAUTHORIZED]);
        let entries = payload(
            f.manage(Method::GET, "/api/remote-access/devices", None)
                .await,
        )
        .await;
        assert_eq!(entries["devices"].as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn switching_to_default_port_preserves_loopback_and_requires_repairing() {
        let f = Fixture::new().await;
        f.enable().await;
        let pairing = f.pair().await;
        let response = f
            .call(phone(
                Method::POST,
                "/pair",
                "",
                Some(json!({"token": pair_token(&pairing)})),
            ))
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        let cookie = response_cookie(&response);
        let path = Some(f.state.path());
        let (revision, _) = f.identity.remote.desired(path).unwrap();
        let update = |port| {
            f.manage(
                Method::PUT,
                "/api/remote-access",
                Some(json!({"enabled": true, "expectedRevision": revision, "publicPort": port})),
            )
        };
        assert_eq!(update(0).await.status(), StatusCode::BAD_REQUEST);
        let response = update(443).await;
        assert_eq!(response.status(), StatusCode::OK);
        let status = payload(response).await;
        assert_eq!(status["publicPort"], 443);
        assert_eq!(status["verifiedAt"], Value::Null);

        let mut route = verified();
        let default_origin = "https://desktop.tailnet.ts.net";
        route.verified.as_mut().unwrap().origin = default_origin.into();
        f.identity
            .remote
            .publish(path, status["revision"].as_u64().unwrap(), route)
            .unwrap();
        let persisted: Value =
            serde_json::from_slice(&fs::read(f.state.path().join(CONFIG)).unwrap()).unwrap();
        assert_eq!(persisted["publicPort"], 443);
        assert_eq!(persisted["origin"], default_origin);
        assert_eq!(persisted["nodeId"], "stable-node");

        assert_eq!(
            f.manage(Method::GET, "/api/health", None).await.status(),
            StatusCode::OK
        );
        let mut request = phone(Method::GET, "/api/health", &cookie, None);
        for (header, value) in [
            ("host", "desktop.tailnet.ts.net"),
            ("x-forwarded-host", "desktop.tailnet.ts.net"),
            ("origin", default_origin),
        ] {
            request.headers_mut().insert(header, value.parse().unwrap());
        }
        assert_eq!(f.call(request).await.status(), StatusCode::FORBIDDEN);
        let pairing = f.pair().await;
        assert_eq!(
            reqwest::Url::parse(pairing["url"].as_str().unwrap())
                .unwrap()
                .origin()
                .ascii_serialization(),
            default_origin
        );
    }

    #[tokio::test]
    async fn unsafe_store_files_close_live_authority_and_leave_local_deck_working() {
        let f = Fixture::new().await;
        f.enable().await;
        let pairing = f.pair().await;
        let response = f
            .call(phone(
                Method::POST,
                "/pair",
                "",
                Some(json!({"token":pair_token(&pairing)})),
            ))
            .await;
        let cookie = response_cookie(&response);
        let registry = f.state.path().join(DEVICES);
        let saved = fs::read(&registry).unwrap();
        assert_eq!(
            fs::metadata(&registry).unwrap().permissions().mode() & 0o777,
            0o600
        );
        for invalid in [b"bad-json".to_vec(), vec![b' '; STORE_LIMIT + 1]] {
            fs::write(&registry, invalid).unwrap();
            let response = f
                .call(phone(Method::GET, "/api/health", &cookie, None))
                .await;
            assert!(matches!(
                response.status(),
                StatusCode::SERVICE_UNAVAILABLE | StatusCode::FORBIDDEN
            ));
            assert_eq!(
                f.manage(Method::GET, "/api/remote-access", None)
                    .await
                    .status(),
                StatusCode::SERVICE_UNAVAILABLE
            );
            assert_eq!(
                f.manage(Method::GET, "/api/health", None).await.status(),
                StatusCode::OK
            );
        }
        fs::write(&registry, &saved).unwrap();
        fs::set_permissions(&registry, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            f.manage(Method::GET, "/api/remote-access", None)
                .await
                .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        fs::remove_file(&registry).unwrap();
        let other = f.state.path().join("other");
        fs::write(&other, &saved).unwrap();
        std::os::unix::fs::symlink(&other, &registry).unwrap();
        assert_eq!(
            f.manage(Method::GET, "/api/remote-access/devices", None)
                .await
                .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(fs::read(&other).unwrap(), saved);
        fs::remove_file(&registry).unwrap();
        fs::write(&registry, saved).unwrap();
        fs::set_permissions(&registry, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            f.manage(Method::GET, "/api/remote-access", None)
                .await
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            f.call(phone(Method::GET, "/api/health", &cookie, None))
                .await
                .status(),
            StatusCode::FORBIDDEN
        );
    }

    #[tokio::test]
    async fn remembered_loopback_manages_remote_without_launcher_session() {
        let f = Fixture::new().await;
        let response = f
            .manage(
                Method::POST,
                "/api/browser-device",
                Some(json!({"remember":true})),
            )
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        let cookie = response_cookie(&response);
        assert!(cookie.starts_with("deck_device_3333="));
        let status = f
            .call(local(
                Method::GET,
                "/api/remote-access",
                &cookie,
                Body::empty(),
            ))
            .await;
        assert_eq!(status.status(), StatusCode::OK);
        let status = payload(
            f.call(local(
                Method::GET,
                "/api/browser-device",
                &cookie,
                Body::empty(),
            ))
            .await,
        )
        .await;
        assert_eq!(status["canManageRemoteAccess"], true);
    }

    #[tokio::test]
    async fn installed_pwa_cross_site_document_navigation_allowed_while_api_and_iframe_denied() {
        let f = Fixture::new().await;
        f.enable().await;

        let mut pwa_open = phone(Method::GET, "/", "", None);
        pwa_open
            .headers_mut()
            .insert("sec-fetch-site", header::HeaderValue::from_static("cross-site"));
        pwa_open
            .headers_mut()
            .insert("sec-fetch-mode", header::HeaderValue::from_static("navigate"));
        pwa_open
            .headers_mut()
            .insert("sec-fetch-dest", header::HeaderValue::from_static("document"));
        assert_eq!(f.call(pwa_open).await.status(), StatusCode::OK);

        let mut iframe_nav = phone(Method::GET, "/", "", None);
        iframe_nav
            .headers_mut()
            .insert("sec-fetch-site", header::HeaderValue::from_static("cross-site"));
        iframe_nav
            .headers_mut()
            .insert("sec-fetch-mode", header::HeaderValue::from_static("navigate"));
        iframe_nav
            .headers_mut()
            .insert("sec-fetch-dest", header::HeaderValue::from_static("iframe"));
        let denied_iframe = f.call(iframe_nav).await;
        assert_eq!(denied_iframe.status(), StatusCode::FORBIDDEN);
        assert_eq!(payload(denied_iframe).await["code"], "fetch_site_denied");

        let mut cross_api = phone(Method::GET, "/api/local-access", "", None);
        cross_api
            .headers_mut()
            .insert("sec-fetch-site", header::HeaderValue::from_static("cross-site"));
        cross_api
            .headers_mut()
            .insert("sec-fetch-mode", header::HeaderValue::from_static("navigate"));
        cross_api
            .headers_mut()
            .insert("sec-fetch-dest", header::HeaderValue::from_static("document"));
        let denied_api = f.call(cross_api).await;
        assert_eq!(denied_api.status(), StatusCode::FORBIDDEN);
        assert_eq!(payload(denied_api).await["code"], "fetch_site_denied");
    }
}
