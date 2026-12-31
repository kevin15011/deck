//! Deck 2 browser credentials, checked on admission and throughout long-lived requests.
use crate::{remote_access, server::{App, problem}};
use axum::http::{StatusCode, header};
use axum::{
    Json,
    http::{HeaderMap, Method},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    net::SocketAddr,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
// Per-request authority follows preparation workers explicitly; admitted native work
// keeps its existing resource owner. No credential is copied into durable state.
#[derive(Clone)]
pub(crate) struct RequestAuthority {
    identity: Identity,
    headers: HeaderMap,
    peer: Option<SocketAddr>,
    access: Access,
    accepted: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
tokio::task_local! { static REQUEST_AUTHORITY: Option<RequestAuthority>; }
impl RequestAuthority {
    pub(crate) fn new(identity: Identity, headers: HeaderMap, peer: Option<SocketAddr>, access: Access) -> Self {
        Self { identity, headers, peer, access, accepted: Default::default() }
    }
    pub(crate) fn current(&self) -> bool {
        if let CredentialSource::ManagedRemote { gate, .. } = self.access.source {
            self.identity.remote.access(
                self.identity.local_state.as_deref(), &self.headers, self.peer.map(|p| p.ip()), Some(gate),
            ).is_ok_and(|(d, _, _)| d.id == self.access.id)
        } else {
            self.identity.access(&self.headers, self.peer).is_ok_and(|d| {
                d.id == self.access.id && d.source == self.access.source
            })
        }
    }
    pub(crate) fn accepted(&self) -> bool { self.accepted.load(std::sync::atomic::Ordering::SeqCst) }
}
pub(crate) async fn request_scope<F: std::future::Future>(authority: Option<RequestAuthority>, future: F) -> F::Output {
    REQUEST_AUTHORITY.scope(authority, future).await
}
pub(crate) fn inherit<F: std::future::Future>(future: F) -> impl std::future::Future<Output=F::Output> {
    let authority = REQUEST_AUTHORITY.try_with(Clone::clone).ok().flatten();
    request_scope(authority, future)
}
pub(crate) fn inherit_blocking<F: FnOnce() -> R, R>(f: F) -> impl FnOnce() -> R {
    let authority = REQUEST_AUTHORITY.try_with(Clone::clone).ok().flatten();
    move || REQUEST_AUTHORITY.sync_scope(authority, f)
}
pub(crate) fn authorize() -> Result<()> {
    REQUEST_AUTHORITY.try_with(|a| match a {
        Some(a) if !a.current() => Err("device-required"),
        _ => Ok(()),
    }).unwrap_or(Ok(()))
}
// Call after extraction/preparation, immediately before the synchronous effect or
// durable acceptance. Subsequent work follows that admission, not a cached grant.
pub(crate) fn admit() -> Result<()> {
    authorize()?;
    let _ = REQUEST_AUTHORITY.try_with(|a| if let Some(a) = a { a.accepted.store(true, std::sync::atomic::Ordering::SeqCst); });
    Ok(())
}
pub(crate) fn effect_denied() -> Option<Response> {
    admit().err().map(|_| problem(StatusCode::FORBIDDEN,"device-required","Device access ended"))
}
type Result<T> = std::result::Result<T, &'static str>;
#[derive(Default, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Policy {
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub trusted_proxy: Option<String>,
    #[serde(default)]
    pub allowed_origins: Vec<String>,
    #[serde(default)]
    pub allow_funnel: bool,
    #[serde(default)]
    pub tailscale_serve_access: bool,
}
#[derive(Clone, Default)]
pub struct Identity {
    pub policy: Policy,
    pub local_state: Option<PathBuf>,
    pub remote: remote_access::RemoteAccess,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CredentialSource {
    Paired,
    RememberedLoopback,
    ManagedRemote { origin: String, gate: u64 },
}

#[derive(Clone)]
pub(crate) struct Access {
    pub source: CredentialSource,
    pub id: String,
    expires_at: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Device {
    id: String,
    name: String,
    created_at: String,
    hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    revoked_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tailscale_identity: Option<String>,
    #[serde(flatten)]
    extra: serde_json::Map<String, Value>,
}
fn fail() -> &'static str {
    "device-store-unavailable"
}
fn private(f: &File, dir: bool) -> Result<()> {
    let m = f.metadata().map_err(|_| fail())?;
    if m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o077 != 0
        || if dir { !m.is_dir() } else { !m.is_file() }
    {
        return Err(fail());
    }
    Ok(())
}
pub(crate) fn open_at(dir: &File, name: &str, directory: bool) -> Result<File> {
    use std::os::fd::{AsRawFd, FromRawFd};
    let name = std::ffi::CString::new(name).map_err(|_| fail())?;
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY
                | libc::O_NOFOLLOW
                | libc::O_CLOEXEC
                | libc::O_NONBLOCK
                | if directory { libc::O_DIRECTORY } else { 0 },
        )
    };
    if fd < 0 {
        return Err(fail());
    }
    let f = unsafe { File::from_raw_fd(fd) };
    private(&f, directory)?;
    Ok(f)
}
pub(crate) fn root(path: &Path) -> Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC)
        .open(crate::platform::fs::resolve_system_prefix(path))
        .map_err(|_| fail())?;
    private(&f, true)?;
    Ok(f)
}
pub(crate) fn value(dir: &File, name: &str) -> Result<Value> {
    private_json(dir, name)
}
pub(crate) fn private_json<T: serde::de::DeserializeOwned>(dir: &File, name: &str) -> Result<T> {
    let mut f = open_at(dir, name, false)?;
    if f.metadata().map_err(|_| fail())?.len() > 1024 * 1024 {
        return Err(fail());
    }
    let mut b = Vec::new();
    Read::by_ref(&mut f)
        .take(1024 * 1024 + 1)
        .read_to_end(&mut b)
        .map_err(|_| fail())?;
    if b.len() > 1024 * 1024 {
        return Err(fail());
    }
    serde_json::from_slice(&b).map_err(|_| fail())
}
pub(crate) fn hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(crate) fn equal(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.bytes().zip(b.bytes()).fold(0u8, |v, (a, b)| v | (a ^ b)) == 0
}
// Device timestamps accept ISO offsets as well as UTC.
// SQLite's date parser is already a production dependency; invalid dates fail closed.
pub(crate) fn timestamp(s: &str) -> Result<i64> {
    if s.len() < 10 || !s.as_bytes()[0..4].iter().all(u8::is_ascii_digit) || s.as_bytes()[4] != b'-'
    {
        return Err(fail());
    }
    let c = rusqlite::Connection::open_in_memory().map_err(|_| fail())?;
    c.query_row(
        "SELECT CAST((julianday(?1)-2440587.5)*86400000 AS INTEGER)",
        [s],
        |r| r.get::<_, Option<i64>>(0),
    )
    .map_err(|_| fail())?
    .ok_or_else(fail)
}
pub(crate) fn now_iso() -> String {
    let c = rusqlite::Connection::open_in_memory().unwrap();
    c.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')", [], |r| {
        r.get(0)
    })
    .unwrap()
}
pub(crate) const REMEMBER_SECONDS: u64 = 180 * 24 * 60 * 60;
const LOCAL_DEVICE_PREFIX: &str = "local-";

pub(crate) fn expiry() -> Result<String> {
    let c = rusqlite::Connection::open_in_memory().map_err(|_| fail())?;
    c.query_row(
        "SELECT strftime('%Y-%m-%dT%H:%M:%fZ',?1/1000.0,'unixepoch')",
        [(crate::now() + REMEMBER_SECONDS * 1000) as i64],
        |r| r.get(0),
    )
    .map_err(|_| fail())
}
pub(crate) fn host_of(origin: &str) -> Option<String> {
    let u = reqwest::Url::parse(origin).ok()?;
    if !["http", "https"].contains(&u.scheme())
        || !u.username().is_empty()
        || u.password().is_some()
        || u.origin().ascii_serialization() != origin
    {
        return None;
    }
    Some(origin.split_once("://")?.1.to_string())
}
fn h<'a>(headers: &'a HeaderMap, key: &str) -> Option<&'a str> {
    headers.get(key)?.to_str().ok()
}
pub fn cookie(headers: &HeaderMap) -> Option<&str> {
    credential(headers).map(|(_, token)| token)
}
fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    h(headers, "cookie")?
        .split(';')
        .map(str::trim)
        .find_map(|s| s.split_once('=').filter(|(key, _)| *key == name).map(|(_, value)| value))
}
fn local_cookie_name(headers: &HeaderMap) -> Option<String> {
    let (host, port) = h(headers, "host")?.split_once(':')?;
    (matches!(host, "127.0.0.1" | "localhost") && port.parse::<u16>().is_ok())
        .then(|| format!("deck_device_{port}"))
}
pub(crate) const PAIRED_COOKIE: &str = "deck2_paired_device";

fn credential(headers: &HeaderMap) -> Option<(bool, &str)> {
    if let Some(token) = cookie_value(headers, PAIRED_COOKIE) {
        return Some((false, token));
    }
    Some((true, cookie_value(headers, &local_cookie_name(headers)?)?))
}
fn direct_host(headers: &HeaderMap, peer: Option<SocketAddr>) -> Option<&str> {
    local_cookie_name(headers)?;
    let host = h(headers, "host")?;
    (peer.is_some_and(|p| p.ip().is_loopback())
        && h(headers, "origin").is_none_or(|o| o == format!("http://{host}"))
        && !headers.keys().any(|k| {
            k == "forwarded"
                || k.as_str().starts_with("x-forwarded-")
                || k.as_str().contains("funnel")
        }))
    .then_some(host)
}
// Cookies are host-only in browsers, but HTTP cookies do not isolate ports.
pub(crate) fn local_digest(token: &str, host: &str) -> String {
    crate::tasks::digest(format!("{host}/{token}").as_bytes())
}
fn local_device_id(id: &str) -> bool {
    id.strip_prefix(LOCAL_DEVICE_PREFIX)
        .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
}
fn set_cookie(headers: &mut HeaderMap, name: &str, token: &str, max_age: u64) {
    headers.append(
        header::SET_COOKIE,
        format!("{name}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}")
            .parse()
            .unwrap(),
    );
}
pub(crate) fn expire_cookie(headers: &mut HeaderMap, name: &str) {
    set_cookie(headers, name, "", 0);
}
pub(crate) fn clear_stale_device(
    identity: &Identity,
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
    response: &mut Response,
) {
    if direct_host(headers, peer).is_none() || identity.authorized(headers, peer) {
        return;
    }
    match credential(headers) {
        Some((true, _)) => expire_cookie(response.headers_mut(), &local_cookie_name(headers).unwrap()),
        Some((false, _)) => expire_cookie(response.headers_mut(), PAIRED_COOKIE),
        None => {}
    }
}
fn loopback(s: &str) -> bool {
    ["127.0.0.1", "::1", "::ffff:127.0.0.1"].contains(&s)
}
pub(crate) fn migration_repair_devices(web: &File) -> Result<Value> {
    let devices = Identity::read_devices(web, "devices.json")?;
    Ok(json!(devices.iter().map(|device| json!({"id":device.id,"requiresRepair":true}))
        .collect::<Vec<_>>()))
}

impl Identity {
    pub fn discover(state: &Path) -> Result<Self> {
        let dir = root(state)?;
        let config = state.join("web-config.json");
        let policy: Policy = match config.symlink_metadata() {
            Ok(_) => serde_json::from_value(value(&dir, "web-config.json")?)
                .map_err(|_| "web-config-invalid")?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Policy::default(),
            Err(_) => return Err("web-config-unavailable"),
        };
        for o in &policy.allowed_origins {
            if host_of(o).is_none() {
                return Err("web-config-invalid");
            }
        }
        if policy.port == Some(0)
            || policy
                .trusted_proxy
                .as_ref()
                .is_some_and(|p| p.trim() != p || p.is_empty())
            || policy.tailscale_serve_access
                && (!policy.trusted_proxy.as_deref().is_some_and(loopback)
                    || !policy.allowed_origins.iter().any(|o| {
                        o.starts_with("https://")
                            && reqwest::Url::parse(o)
                                .is_ok_and(|u| u.host_str().is_some_and(|s| s.ends_with(".ts.net")))
                    }))
        {
            return Err("web-config-invalid");
        }
        Ok(Self { policy, ..Self::default() }.with_local_state(state.to_path_buf()))
    }
    pub fn with_local_state(mut self, path: PathBuf) -> Self {
        self.local_state = Some(path);
        // Load the reserved public origin while keeping the live gate closed.
        let _ = self.remote.desired(self.local_state.as_deref());
        self
    }
    fn read_devices(dir: &File, filename: &str) -> Result<Vec<Device>> {
        let v = value(dir, filename)?;
        if !v.as_array().is_some_and(|ds| {
            ds.iter().all(|d| {
                ["expiresAt", "tailscaleIdentity"]
                    .iter()
                    .all(|key| d.get(key).is_none_or(Value::is_string))
            })
        }) {
            return Err(fail());
        }
        let devices: Vec<Device> = serde_json::from_value(v).map_err(|_| fail())?;
        let mut ids = std::collections::HashSet::new();
        if !devices.iter().all(|d| {
            !d.id.is_empty()
                && !remote_access::device_id(&d.id)
                && ids.insert(&d.id)
                && hex(&d.hash)
                && d.expires_at.as_deref().is_none_or(|s| timestamp(s).is_ok())
                && d.tailscale_identity.as_deref().is_none_or(hex)
        }) {
            return Err(fail());
        }
        Ok(devices)
    }
    pub fn host_allowed(&self, host: Option<&str>, local_host: &str) -> bool {
        let port = local_host.rsplit(':').next().unwrap_or("");
        host.is_some_and(|host| {
            host == format!("127.0.0.1:{port}")
                || host == format!("localhost:{port}")
                || self
                    .policy
                    .allowed_origins
                    .iter()
                    .any(|o| host_of(o).as_deref() == Some(host))
        })
    }
    pub fn boundary(
        &self,
        headers: &HeaderMap,
        method: &Method,
        local_host: &str,
        peer: Option<SocketAddr>,
    ) -> bool {
        let Some(host) = h(headers, "host") else {
            return false;
        };
        let origin = h(headers, "origin");
        let port = local_host.rsplit(':').next().unwrap_or("");
        let mut origins = vec![
            format!("http://127.0.0.1:{port}"),
            format!("http://localhost:{port}"),
        ];
        origins.extend(self.policy.allowed_origins.clone());
        if !origins.iter().any(|o| host_of(o).as_deref() == Some(host)) {
            return false;
        }
        let forwarded = headers
            .keys()
            .any(|k| k == "forwarded" || k.as_str().starts_with("x-forwarded-"));
        let funnel = headers.keys().any(|k| k.as_str().contains("funnel"));
        if forwarded || funnel {
            let ip = peer.map(|p| p.ip().to_string());
            if self.policy.trusted_proxy.is_none()
                || ip != self.policy.trusted_proxy
                || !self
                    .policy
                    .allowed_origins
                    .iter()
                    .any(|o| host_of(o).as_deref() == Some(host))
                || origin.is_some_and(|o| !self.policy.allowed_origins.iter().any(|s| s == o))
                || funnel && !self.policy.allow_funnel
            {
                return false;
            }
        }
        if (method != Method::GET
            || h(headers, "upgrade").is_some_and(|s| s.eq_ignore_ascii_case("websocket")))
            && !origin.is_some_and(|o| {
                origins.iter().any(|s| s == o) && host_of(o).as_deref() == Some(host)
            })
        {
            return false;
        }
        // Retain the existing Rust boundary's rejection for supplied cross-origin GETs.
        origin.is_none_or(|o| origins.iter().any(|s| s == o) && host_of(o).as_deref() == Some(host))
    }
    fn serve_identity(&self, headers: &HeaderMap, peer: Option<SocketAddr>) -> Option<String> {
        let ip = peer?.ip().to_string();
        if !self.policy.tailscale_serve_access
            || self.policy.trusted_proxy.as_deref() != Some(&ip)
            || !loopback(&ip)
            || headers.keys().any(|k| k.as_str().contains("funnel"))
        {
            return None;
        }
        let origin = self.policy.allowed_origins.iter().find(|o| {
            o.starts_with("https://")
                && reqwest::Url::parse(o)
                    .is_ok_and(|u| u.host_str().is_some_and(|s| s.ends_with(".ts.net")))
                && host_of(o).as_deref() == h(headers, "host")
        })?;
        if h(headers, "origin").is_some_and(|o| o != origin) {
            return None;
        }
        let login = h(headers, "tailscale-user-login")?;
        if login.is_empty()
            || login.len() > 512
            || login
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || c == ',')
        {
            return None;
        }
        Some(crate::tasks::digest(
            serde_json::to_string(&[origin.as_str(), login])
                .ok()?
                .as_bytes(),
        ))
    }
    fn active(d: &Device) -> bool {
        d.revoked_at.is_none()
            && d.expires_at.as_deref().is_none_or(|s| {
                timestamp(s).is_ok_and(|t| t > crate::now() as i64)
            })
    }

    pub(crate) fn managed(&self, headers: &HeaderMap) -> bool {
        let authorities = ["host", "x-forwarded-host"]
            .into_iter()
            .flat_map(|name| headers.get_all(name).iter())
            .filter_map(|value| value.to_str().ok());
        let origins = headers.get_all("origin").iter().filter_map(|value| {
            let (scheme, authority) = value.to_str().ok()?.split_once("://")?;
            (scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
                .then_some(authority)
        });
        authorities
            .chain(origins)
            .any(|host| self.remote.claims(host))
    }

    pub(crate) fn remote_access(&self, headers: &HeaderMap, peer: Option<SocketAddr>) -> Result<Access> {
        let (device, origin, gate) = self.remote.access(
            self.local_state.as_deref(), headers, peer.map(|p| p.ip()), None,
        )?;
        Ok(Access {
            source: CredentialSource::ManagedRemote { origin, gate },
            id: device.id,
            expires_at: Some(device.expires_at),
        })
    }

    pub(crate) fn terminal_serve_access(&self, headers: &HeaderMap, method: &Method, peer: Option<SocketAddr>) -> Result<Access> {
        if self.managed(headers) {
            self.remote.boundary(headers, method, peer.map(|p| p.ip()))?;
            return self.remote_access(headers, peer);
        }
        // A legacy paired cookie must have been bound to the verified Serve
        // identity at issuance. A generic paired browser cannot use a terminal.
        let host = remote_access::single(headers, "host")?.ok_or("request-forbidden")?;
        if self.serve_identity(headers, peer).is_none()
            || remote_access::single(headers, "x-forwarded-proto")? != Some("https")
            || remote_access::single(headers, "x-forwarded-host")? != Some(host)
            || remote_access::single(headers, "tailscale-user-login")?.is_none()
        {
            return Err("request-forbidden");
        }
        self.paired_access(headers, peer, true)
    }

    pub(crate) fn access(&self, headers: &HeaderMap, peer: Option<SocketAddr>) -> Result<Access> {
        if self.managed(headers) {
            return self.remote_access(headers, peer);
        }
        self.paired_access(headers, peer, false)
    }

    fn paired_access(&self, headers: &HeaderMap, peer: Option<SocketAddr>, require_serve: bool) -> Result<Access> {
        let (local, token) = credential(headers).ok_or("device-required")?;
        if !valid_token(token) {
            return Err("device-required");
        }
        let host = if local {
            direct_host(headers, peer)
        } else {
            h(headers, "host")
        }.ok_or("device-required")?;
        let hash = local_digest(token, host);
        let device = self.local_devices()?.into_iter().find(|d| {
            local_device_id(&d.id) == local
                && equal(&d.hash, &hash)
                && Self::active(d)
                && (!local || d.expires_at.is_some())
                && (!require_serve || (!local && d.tailscale_identity.is_some()))
                && d.tailscale_identity.as_ref().is_none_or(|id| {
                    self.serve_identity(headers, peer).as_ref() == Some(id)
                })
        }).ok_or("device-required")?;
        Ok(Access {
            source: if local { CredentialSource::RememberedLoopback } else { CredentialSource::Paired },
            id: device.id,
            expires_at: device.expires_at,
        })
    }
    pub(crate) fn remembered_paired(&self, headers: &HeaderMap, peer: Option<SocketAddr>) -> bool {
        self.access(headers, peer).is_ok_and(|d| d.source == CredentialSource::Paired && d.expires_at.is_some())
    }
    pub(crate) fn remembered_loopback(&self, headers: &HeaderMap, peer: Option<SocketAddr>) -> bool {
        self.access(headers, peer).is_ok_and(|d| d.source == CredentialSource::RememberedLoopback)
    }
    pub(crate) fn remembered(&self, headers: &HeaderMap, peer: Option<SocketAddr>) -> bool {
        self.access(headers, peer).is_ok_and(|d| d.expires_at.is_some())
    }
    pub fn authorized(&self, headers: &HeaderMap, peer: Option<SocketAddr>) -> bool {
        self.access(headers, peer).is_ok()
    }
    pub(crate) fn active_device_ids<'a>(&self, ids: impl Iterator<Item = &'a str>) -> Result<std::collections::HashSet<String>> {
        let (remote, local): (Vec<_>, Vec<_>) = ids.partition(|id| remote_access::device_id(id));
        let mut active = std::collections::HashSet::new();
        if !local.is_empty() {
            active.extend(self.local_devices()?.into_iter().filter(Self::active).map(|d| d.id));
        }
        if !remote.is_empty() {
            active.extend(self.remote.active_device_ids(self.local_state.as_deref())?);
        }
        Ok(active)
    }
    pub(crate) fn active_device(&self,id:&str)->bool {
        if remote_access::device_id(id) {
            return self.remote.delivery_allowed(self.local_state.as_deref(), id);
        }
        self.active_device_ids(std::iter::once(id)).is_ok_and(|ids| ids.contains(id))
    }
    pub(crate) fn renew_notification_device(&self, headers: &HeaderMap, peer: Option<SocketAddr>) -> Result<String> {
        let device = self.access(headers, peer).map_err(|_| "device-required")?;
        if matches!(device.source, CredentialSource::ManagedRemote { .. }) {
            let token = remote_access::unique_cookie(headers, remote_access::COOKIE).ok_or("device-required")?;
            let end = timestamp(device.expires_at.as_deref().ok_or("device-required")?)?;
            return Ok(remote_access::remote_cookie(token, (end - crate::now() as i64).max(0) as u64 / 1000));
        }
        let token = cookie(headers).ok_or("device-required")?;
        if device.source == CredentialSource::RememberedLoopback {
            let name = local_cookie_name(headers).ok_or("device-required")?;
            let end = timestamp(device.expires_at.as_deref().ok_or("device-required")?)?;
            let remaining = (end - crate::now() as i64).max(0) / 1000;
            return Ok(format!("{name}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={remaining}"));
        }
        let mut devices = self.local_devices()?;
        devices.iter_mut().find(|d| d.id == device.id).ok_or("device-required")?.expires_at = Some(expiry()?);
        self.save_local(&devices)?;
        Ok(format!("{PAIRED_COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={REMEMBER_SECONDS}{}",if h(headers,"origin").is_some_and(|o|o.starts_with("https://")){"; Secure"}else{""}))
    }
    fn local_devices(&self) -> Result<Vec<Device>> {
        let Some(path) = &self.local_state else { return Ok(vec![]); };
        let dir = root(path)?;
        self.devices_or_new_in(&dir, "local-devices.json")
    }
    fn save_local(&self, devices: &[Device]) -> Result<()> {
        let dir = root(self.local_state.as_deref().ok_or_else(fail)?)?;
        let bytes = serde_json::to_vec(devices).map_err(|_| fail())?;
        if bytes.len() > 1024 * 1024 {
            return Err(fail());
        }
        atomic(&dir, "local-devices.json", &bytes)
    }
    fn remember_local(&self, host: &str) -> Result<String> {
        let mut devices = self.local_devices()?;
        devices.retain(Self::active);
        let token = token();
        devices.push(Device {
            id: format!("{LOCAL_DEVICE_PREFIX}{}", uuid::Uuid::new_v4()),
            name: "Local browser".into(),
            created_at: now_iso(),
            hash: local_digest(&token, host),
            revoked_at: None,
            expires_at: Some(expiry()?),
            tailscale_identity: None,
            extra: Default::default(),
        });
        self.save_local(&devices)?;
        Ok(token)
    }
    fn revoke(&self, id: &str) -> Result<()> {
        if remote_access::device_id(id) {
            return self.remote.revoke(self.local_state.as_deref(), id);
        }
        let mut devices = self.local_devices()?;
        let device = devices.iter_mut().find(|d| d.id == id).ok_or("device-unknown")?;
        device.revoked_at.get_or_insert_with(now_iso);
        self.save_local(&devices)
    }
    fn issue(&self, headers: &HeaderMap, name: &str, peer: Option<SocketAddr>) -> Result<Response> {
        let host = h(headers, "host").ok_or("device-required")?;
        let mut ds = self.local_devices()?;
        let token = token();
        let id = uuid::Uuid::new_v4().to_string();
        let d = Device {
            id: id.clone(),
            name: name.chars().take(80).collect(),
            created_at: now_iso(),
            hash: local_digest(&token, host),
            revoked_at: None,
            expires_at: None,
            tailscale_identity: self.serve_identity(headers, peer),
            extra: Default::default(),
        };
        let public = json!({"id":d.id,"name":d.name,"createdAt":d.created_at});
        ds.push(d);
        self.save_local(&ds)?;
        let mut r = Json(json!({"ok":true,"device":public})).into_response();
        r.headers_mut().insert(
            header::SET_COOKIE,
            format!(
                "{PAIRED_COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict{}",
                if h(headers, "origin").is_some_and(|o| o.starts_with("https://")) {
                    "; Secure"
                } else {
                    ""
                }
            )
            .parse()
            .unwrap(),
        );
        Ok(r)
    }
    fn devices_or_new_in(&self, dir: &File, filename: &str) -> Result<Vec<Device>> {
        let p = crate::platform::fs::child_path(dir, filename).map_err(|_| fail())?;
        if fs::symlink_metadata(p).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
            Ok(vec![])
        } else {
            Self::read_devices(dir, filename)
        }
    }
}
pub(crate) fn atomic(dir: &File, name: &str, b: &[u8]) -> Result<()> {
    let dirpath = crate::platform::fs::current_path(dir).map_err(|_| fail())?;
    let tmp = dirpath.join(format!(".{name}.{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)
            .map_err(|_| fail())?;
        f.write_all(b)
            .and_then(|_| f.sync_all())
            .map_err(|_| fail())?;
        fs::rename(&tmp, dirpath.join(name)).map_err(|_| fail())?;
        dir.sync_all().map_err(|_| fail())
    })();
    let _ = fs::remove_file(tmp);
    result
}
pub(crate) fn valid_token(token: &str) -> bool {
    token.len() == 43
        && token.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
pub(crate) fn token() -> String {
    // 32 random bytes encoded as the original unpadded base64url token.
    let mut b = [0u8; 32];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .expect("Operating system randomness unavailable");
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut s = String::new();
    for c in b.chunks(3) {
        let n = ((c[0] as u32) << 16)
            | ((c.get(1).copied().unwrap_or(0) as u32) << 8)
            | c.get(2).copied().unwrap_or(0) as u32;
        s.push(A[((n >> 18) & 63) as usize] as char);
        s.push(A[((n >> 12) & 63) as usize] as char);
        if c.len() > 1 {
            s.push(A[((n >> 6) & 63) as usize] as char)
        }
        if c.len() > 2 {
            s.push(A[(n & 63) as usize] as char)
        }
    }
    s
}
struct Challenge {
    code: String,
    token: String,
    expires: u64,
    attempts: u8,
}
#[derive(Default)]
pub struct Runtime {
    pub identity: Identity,
    challenge: Option<Challenge>,
}
pub async fn browser_device_status(
    axum::extract::State(app): axum::extract::State<App>,
    headers: HeaderMap,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<SocketAddr>>>,
) -> Response {
    let runtime = app.web_identity.lock().unwrap();
    let identity = &runtime.identity;
    let peer = peer.map(|p| p.0.0);
    let device = identity.access(&headers, peer).ok();
    let can_manage = remote_access::http::can_manage(&app, identity, &headers, &Method::GET, peer)
        || remote_access::direct_local(&headers, &Method::GET, &app.host, peer.map(|p| p.ip()))
            .is_some_and(|host| identity.remote.management_hint(host, &headers)
                && identity.remembered_paired(&headers, peer));
    let available = direct_host(&headers, peer).is_some() && identity.local_state.is_some();
    let expires_at = device.and_then(|d| d.expires_at);
    Json(json!({"available": available, "remembered": expires_at.is_some(), "expiresAt": expires_at, "canManageRemoteAccess": can_manage})).into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowserDeviceChoice {
    remember: bool,
}

pub async fn change_browser_device(
    axum::extract::State(app): axum::extract::State<App>,
    headers: HeaderMap,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<SocketAddr>>>,
    Json(choice): Json<BrowserDeviceChoice>,
) -> Response {
    let peer = peer.map(|p| p.0.0);
    let Some(host) = direct_host(&headers, peer) else {
        return problem(StatusCode::FORBIDDEN, "request-forbidden", "Browser access can only be changed at this host’s loopback address");
    };
    let runtime = app.web_identity.lock().unwrap();
    let identity = &runtime.identity;
    let result = (|| -> Result<Response> {
        // Revalidate after body extraction and while identity writers are serialized.
        let device = credential(&headers).map(|_| identity.access(&headers, peer)).transpose()
            .map_err(|_| "device-required")?;
        admit()?;
        let mut response = Json(json!({"ok":true})).into_response();
        let response_headers = response.headers_mut();
        if choice.remember {
            match device {
                Some(d) if d.source == CredentialSource::RememberedLoopback => {}
                Some(d) if d.source == CredentialSource::Paired => {
                    let value = identity.renew_notification_device(&headers, peer)?;
                    response_headers.append(header::SET_COOKIE, value.parse().map_err(|_| fail())?);
                }
                Some(_) => return Err("device-required"),
                None => {
                    let token = identity.remember_local(host)?;
                    set_cookie(response_headers, &local_cookie_name(&headers).unwrap(), &token, REMEMBER_SECONDS);
                }
            }
        } else if let Some(device) = device {
            let local = match device.source {
                CredentialSource::Paired => false,
                CredentialSource::RememberedLoopback => true,
                CredentialSource::ManagedRemote { .. } => return Err("device-required"),
            };
            identity.revoke(&device.id)?;
            app.terminals.revoke_device(&device.id);
            let local_name = local_cookie_name(&headers).unwrap();
            expire_cookie(response_headers, if local { &local_name } else { PAIRED_COOKIE });
        }
        // Never leave a session grant that could mask expiry or revocation.
        app.expire_browser_session(response_headers);
        Ok(response)
    })();
    result.unwrap_or_else(|code| match code {
        "device-required" => problem(StatusCode::FORBIDDEN, code, "Device access ended"),
        _ => problem(StatusCode::SERVICE_UNAVAILABLE, code, "Browser access could not be updated"),
    })
}

pub async fn local_access(
    axum::extract::State(app): axum::extract::State<App>,
    peer: Option<axum::extract::Extension<axum::extract::ConnectInfo<SocketAddr>>>,
    request: axum::extract::Request,
) -> Response {
    use axum::extract::FromRequest;
    let identity = app.web_identity.lock().unwrap().identity.clone();
    let headers = request.headers().clone();
    let peer = peer.map(|p| p.0.0);
    if identity.managed(&headers) {
        return match identity.remote_access(&headers, peer) {
            Ok(_) => remote_access::http::no_store(Json(json!({"ok":true})).into_response()),
            Err("device-required") => remote_access::http::error("pairing-required"),
            Err(code) => remote_access::http::error(code),
        };
    }
    let Json(body) = match Json::<Value>::from_request(request, &app).await {
        Ok(body) => body,
        Err(error) => return error.into_response(),
    };
    let runtime = app.web_identity.lock().unwrap();
    let identity = &runtime.identity;
    if identity.managed(&headers) {
        return remote_access::http::error("pairing-required");
    }
    if identity.authorized(&headers, peer) {
        return Json(json!({"ok":true})).into_response();
    }
    if identity.serve_identity(&headers, peer).is_none() {
        return problem(
            StatusCode::FORBIDDEN,
            "request-forbidden",
            "Local access is unavailable",
        );
    }
    if cookie(&headers).is_some() {
        return problem(
            StatusCode::FORBIDDEN,
            "device-revoked",
            "Device access is unavailable",
        );
    }
    match identity.issue(&headers, body["name"].as_str().unwrap_or("Browser"), peer) {
        Ok(r) => r,
        Err(e) => problem(
            StatusCode::SERVICE_UNAVAILABLE,
            e,
            "Device storage is unavailable",
        ),
    }
}
pub async fn pair(
    axum::extract::State(app): axum::extract::State<App>,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<SocketAddr>>>,
    request: axum::extract::Request,
) -> Response {
    use axum::extract::FromRequest;
    let identity = app.web_identity.lock().unwrap().identity.clone();
    let headers = request.headers().clone();
    if identity.managed(&headers) {
        return remote_access::http::redeem(
            &identity, &headers, peer.map(|p| p.0.0), request, &app,
        ).await;
    }
    let Json(body) = match Json::<Value>::from_request(request, &app).await {
        Ok(body) => body,
        Err(error) => return error.into_response(),
    };
    let peer = peer.map(|p| p.0.0);
    let mut r = app.web_identity.lock().unwrap();
    if r.identity.managed(&headers) {
        return remote_access::http::error("pairing-invalid");
    }
    let valid = if let Some(c) = r.challenge.as_mut() {
        let v = body["code"]
            .as_str()
            .map(|v| (&c.code, v))
            .or_else(|| body["token"].as_str().map(|v| (&c.token, v)));
        let admitted = c.expires > crate::now() && c.attempts < 5;
        c.attempts = c.attempts.saturating_add(1);
        admitted && v.is_some_and(|(hash, v)| equal(hash, &crate::tasks::digest(v.as_bytes())))
    } else {
        false
    };
    if !valid {
        return problem(
            StatusCode::UNAUTHORIZED,
            "pairing-invalid",
            "Pairing is invalid or expired",
        );
    }
    r.challenge = None;
    match r
        .identity
        .issue(&headers, body["name"].as_str().unwrap_or("Browser"), peer)
    {
        Ok(r) => r,
        Err(e) => problem(
            StatusCode::SERVICE_UNAVAILABLE,
            e,
            "Device storage is unavailable",
        ),
    }
}
// Native-only management uses the existing launcher admin boundary, never a device cookie.
pub async fn control(
    axum::extract::State(app): axum::extract::State<App>,
    Json(body): Json<Value>,
) -> Response {
    if !app.native_admin(body["admin"].as_str().unwrap_or("")) {
        return problem(
            StatusCode::FORBIDDEN,
            "access_denied",
            "Native launcher authentication required",
        );
    }
    if body["command"] == "stop" {
        // Native control bypasses the API admission middleware. Exclude both
        // restart writers and latch shutdown under the queue admission lock.
        let conflict = || problem(
            StatusCode::CONFLICT,
            "shutting_down",
            "Deck is restarting or shutting down. Retry stop after the transition.",
        );
        let Ok(_admission) = app.restart.admission.try_read() else {
            return conflict();
        };
        let _active = app.active.lock().unwrap();
        if app.shutdown_requested.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return conflict();
        }
        app.stop_request.notify_one();
        return Json(json!({"stopping":true})).into_response();
    }
    #[cfg(test)]
    { let probe=app.device_history_probe.lock().unwrap().take(); if let Some(probe)=probe { probe(); } }
    let mut runtime = app.web_identity.lock().unwrap();
    let result = (|| -> Result<Value> {
        match body["command"].as_str() {
            Some("devices") => {
                let identity = &runtime.identity;
                let mut devices: Vec<Value> = identity.local_devices()?.into_iter().map(|device| {
                    json!({"id":device.id,"name":device.name,"createdAt":device.created_at,
                           "revokedAt":device.revoked_at,"expiresAt":device.expires_at})
                }).collect();
                for device in identity.remote.devices(identity.local_state.as_deref())? {
                    devices.push(serde_json::to_value(device).map_err(|_| fail())?);
                }
                Ok(json!({"devices":devices}))
            }
            Some("pair") => {
                let code = format!(
                    "{:08}",
                    u32::from_le_bytes(
                        *uuid::Uuid::new_v4().as_bytes().first_chunk::<4>().unwrap()
                    ) % 100000000
                );
                let token = token();
                runtime.challenge = Some(Challenge {
                    code: crate::tasks::digest(code.as_bytes()),
                    token: crate::tasks::digest(token.as_bytes()),
                    expires: crate::now() + 300000,
                    attempts: 0,
                });
                Ok(json!({"code":code,"url":format!("http://{}/#pair={token}",app.host)}))
            }
            Some("revoke") => {
                let id = body["deviceId"].as_str().ok_or("device-unknown")?;
                runtime.identity.revoke(id)?;
                if !remote_access::device_id(id) { app.terminals.revoke_device(id); }
                Ok(json!({"ok":true}))
            }
            _ => Err("query-unknown"),
        }
    })();
    match result {
        Ok(v) => Json(v).into_response(),
        Err(e) => problem(StatusCode::CONFLICT, e, "Device operation unavailable"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        body::{Body, to_bytes},
        extract::{ConnectInfo, State},
        http::Request,
        middleware,
        routing::get,
    };
    use std::{os::unix::fs::PermissionsExt, sync::Arc};
    use tower::ServiceExt;
    const TOKEN: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQ";
    struct Fixture {
        _dir: tempfile::TempDir,
        source: PathBuf,
        app: App,
    }
    impl Fixture {
        fn new() -> Self { Self::with_native(None) }
        fn with_native(script: Option<&str>) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let source = dir.path().join("state");
            fs::create_dir(&source).unwrap();
            fs::set_permissions(&source, fs::Permissions::from_mode(0o700)).unwrap();
            let binary = if let Some(script) = script {
                let path = dir.path().join("fake-native");
                let script = script.replace("FIXTURE_SOURCE", &source.to_string_lossy());
                fs::write(&path, script).unwrap();
                fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
                path
            } else { PathBuf::from("/missing/native") };
            let app = App::new(
                crate::Store::open_memory(dir.path().to_str().unwrap()).unwrap(),
                "127.0.0.1:3333".into(),
                binary,
                Some("unavailable".into()),
                "native-admin".into(),
                "deck2 open".into(),
            );
            *app.native_role_root.lock().unwrap() = dir.path().join("native");
            app.browser_identity(Identity {
                policy: Policy::default(),
                local_state: Some(source.clone()),
                remote: Default::default(),
            });
            let f = Self {
                _dir: dir,
                source,
                app,
            };
            f.write(json!([{"id":"paired-device","name":"Paired browser","createdAt":"2026-01-01T00:00:00Z","hash":local_digest(TOKEN, "127.0.0.1:3333"),"future":{"retained":true}}]));
            f
        }
        fn write(&self, v: Value) {
            let p = self.source.join("local-devices.json");
            fs::write(&p, serde_json::to_vec(&v).unwrap()).unwrap();
            fs::set_permissions(p, fs::Permissions::from_mode(0o600)).unwrap();
        }
        fn records(&self) -> Value {
            serde_json::from_slice(&fs::read(self.source.join("local-devices.json")).unwrap())
                .unwrap()
        }
        fn headers(&self) -> HeaderMap {
            let mut h = HeaderMap::new();
            h.insert("host", "127.0.0.1:3333".parse().unwrap());
            h.insert("origin", "http://127.0.0.1:3333".parse().unwrap());
            h.insert("cookie", format!("{PAIRED_COOKIE}={TOKEN}").parse().unwrap());
            h
        }
        fn req(&self, path: &str) -> Request<Body> {
            let mut r = Request::builder().uri(path).body(Body::empty()).unwrap();
            *r.headers_mut() = self.headers();
            r.extensions_mut()
                .insert(ConnectInfo("127.0.0.1:1234".parse::<SocketAddr>().unwrap()));
            r
        }
        fn identity(&self) -> Identity {
            self.app.web_identity.lock().unwrap().identity.clone()
        }
        fn remote_identity(&self) -> Identity {
            let identity = self.identity().with_local_state(self.source.clone());
            self.app.browser_identity(identity.clone());
            identity
        }
    }
    #[tokio::test]
    async fn paired_browser_requires_fresh_local_launch_to_manage_remote_access() {
        let f = Fixture::new();
        f.remote_identity();
        let mut records = f.records();
        records[0]["expiresAt"] = json!(expiry().unwrap());
        f.write(records);
        let router = crate::server::router(f.app.clone());
        let response = router.clone().oneshot(f.req("/api/remote-access")).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(response.headers()["cache-control"], "no-store");

        let mut auth = f.req("/auth");
        *auth.method_mut() = Method::POST;
        *auth.body_mut() = Body::from(f.app.issue_launch());
        let response = router.clone().oneshot(auth).await.unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        let grant = response.headers().get_all("set-cookie").iter()
            .filter_map(|v| v.to_str().ok())
            .find(|v| v.starts_with("deck2_remote_management=")).unwrap();
        assert!(grant.contains("Path=/api/remote-access;"));
        assert!(grant.contains("Max-Age=300"));
        let cookie = format!("{PAIRED_COOKIE}={TOKEN}; {}", grant.split(';').next().unwrap());
        let mut request = f.req("/api/remote-access");
        request.headers_mut().insert("cookie", cookie.parse().unwrap());
        let response = router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let status = router.clone().oneshot(f.req("/api/browser-device")).await.unwrap();
        let value: Value = serde_json::from_slice(&to_bytes(status.into_body(), 1024).await.unwrap()).unwrap();
        assert_eq!(value["canManageRemoteAccess"], true);

        f.write(json!([]));
        let mut request = f.req("/api/remote-access");
        request.headers_mut().insert("cookie", cookie.parse().unwrap());
        assert_eq!(router.oneshot(request).await.unwrap().status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn review_regression_managed_hostname_rejects_paired_cookie_on_other_ports() {
        use crate::remote_access::{TransportStatus, VerifiedProxy};

        let f = Fixture::new();
        let mut identity = f.remote_identity();
        let legacy_origin = "https://desktop.tailnet.ts.net";
        let managed_origin = "https://desktop.tailnet.ts.net:8443";
        identity.policy.allowed_origins = vec![legacy_origin.into(), "https://other.ts.net".into()];
        identity.policy.trusted_proxy = Some("127.0.0.1".into());
        let peer = "127.0.0.1".parse().unwrap();
        let legacy_request = || {
            let mut request = f.req("/api/health");
            let headers = request.headers_mut();
            headers.insert("host", "desktop.tailnet.ts.net".parse().unwrap());
            headers.insert(
                "x-forwarded-host",
                "desktop.tailnet.ts.net".parse().unwrap(),
            );
            headers.insert("x-forwarded-proto", "https".parse().unwrap());
            headers.insert("origin", legacy_origin.parse().unwrap());
            request
        };
        let mut records = f.records();
        for host in ["desktop.tailnet.ts.net", "other.ts.net"] {
            let mut device = records[0].clone();
            device["id"] = json!(host);
            device["hash"] = json!(local_digest(TOKEN, host));
            records.as_array_mut().unwrap().push(device);
        }
        f.write(records);
        f.app.browser_identity(identity.clone());
        let router = crate::server::router(f.app.clone());
        assert_eq!(
            router
                .clone()
                .oneshot(legacy_request())
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );

        let path = identity.local_state.as_deref();
        identity
            .remote
            .update(path, 0, true, None, Some(8443))
            .unwrap();
        identity
            .remote
            .publish(
                path,
                1,
                TransportStatus {
                    phase: "ready".into(),
                    issue: None,
                    step: None,
                    verified: Some(VerifiedProxy {
                        backend: "tailscale".into(),
                        peer,
                        origin: managed_origin.into(),
                        node_id: "stable-node".into(),
                        verified_at: crate::now(),
                    }),
                },
            )
            .unwrap();
        assert_eq!(
            router
                .clone()
                .oneshot(legacy_request())
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );

        let other_request = || {
            let mut request = f.req("/api/health");
            let headers = request.headers_mut();
            headers.insert("host", "other.ts.net".parse().unwrap());
            headers.insert("origin", "https://other.ts.net".parse().unwrap());
            headers.insert("x-forwarded-proto", "https".parse().unwrap());
            request
        };
        assert_eq!(
            router
                .clone()
                .oneshot(other_request())
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        let mut other = other_request();
        other.headers_mut().insert(
            "x-forwarded-host",
            "desktop.tailnet.ts.net:9443".parse().unwrap(),
        );
        assert_eq!(
            router.oneshot(other).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        for (name, value) in [
            ("host", "desktop.tailnet.ts.net:9443"),
            ("x-forwarded-host", "DESKTOP.TAILNET.TS.NET:9443"),
            ("origin", "https://desktop.tailnet.ts.net:9443"),
            ("origin", "http://desktop.tailnet.ts.net"),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(name, value.parse().unwrap());
            assert!(identity.managed(&headers), "{name}: {value}");
        }
    }

    #[tokio::test]
    async fn managed_pairing_preserves_active_original_identity_files() {
        use crate::remote_access::{PairSecret, TransportStatus, VerifiedProxy};
        let f = Fixture::new();
        let legacy = f._dir.path().join("deck");
        fs::create_dir(&legacy).unwrap();
        let holder = legacy.join("daemon.lock");
        fs::write(&holder, b"malformed Deck 1 lock").unwrap();
        let legacy_devices = legacy.join("devices.json");
        fs::write(&legacy_devices, b"malformed Deck 1 devices").unwrap();
        let before = [fs::read(&legacy_devices).unwrap(), fs::read(&holder).unwrap()];
        let identity = f.remote_identity();
        let path = identity.local_state.as_deref();
        identity.remote.update(path, 0, true, None, None).unwrap();
        let peer: SocketAddr = "127.0.0.1:1234".parse().unwrap();
        let origin = "https://desktop.tailnet.ts.net";
        let mut headers = f.headers();
        headers.insert("host", "desktop.tailnet.ts.net".parse().unwrap());
        headers.insert("x-forwarded-host", "desktop.tailnet.ts.net".parse().unwrap());
        headers.insert("x-forwarded-proto", "https".parse().unwrap());
        headers.insert("origin", origin.parse().unwrap());
        identity.remote.publish(path, 1, TransportStatus {
            phase: "ready".into(), issue: None, step: None,
            verified: Some(VerifiedProxy {
                backend: "tailscale".into(), peer: peer.ip(), origin: origin.into(),
                node_id: "stable-node".into(), verified_at: crate::now(),
            }),
        }).unwrap();
        let pairing = identity.remote.create_pairing(path).unwrap();
        assert!(!identity.authorized(&headers, Some(peer)));
        let (device, cookie) = identity.remote.redeem(path, &headers, Some(peer.ip()), PairSecret::Code(&pairing.code), "Phone").unwrap();
        headers.insert("cookie", format!("{PAIRED_COOKIE}={TOKEN}; {}", cookie.split(';').next().unwrap()).parse().unwrap());
        assert!(identity.authorized(&headers, Some(peer)));
        let local = f.req("/api/health");
        assert_eq!(crate::server::router(f.app.clone()).oneshot(local).await.unwrap().status(), StatusCode::OK);
        identity.remote.revoke(path, &device.id).unwrap();
        assert!(!identity.authorized(&headers, Some(peer)));
        assert_eq!([fs::read(legacy_devices).unwrap(), fs::read(holder).unwrap()], before);
    }
    // Device requests consult the current local registry on each admission.
    #[tokio::test]
    async fn paired_access_reloads_revocation_and_never_falls_back() {
        let f = Fixture::new();
        let router = crate::server::router(f.app.clone());
        assert_eq!(
            router
                .clone()
                .oneshot(f.req("/api/workspace"))
                .await
                .unwrap()
                .status(),
            200
        );
        let mut ds = f.records();
        ds[0]["revokedAt"] = json!(now_iso());
        f.write(ds);
        assert_eq!(
            router
                .clone()
                .oneshot(f.req("/api/workspace"))
                .await
                .unwrap()
                .status(),
            403
        );
        let mut auth = f.req("/auth");
        *auth.method_mut() = Method::POST;
        let cap = f.app.issue_launch();
        *auth.body_mut() = Body::from(cap);
        let r = router.clone().oneshot(auth).await.unwrap();
        let experimental = r.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        let mut request = f.req("/api/workspace");
        request.headers_mut().insert(
            "cookie",
            format!("{PAIRED_COOKIE}={TOKEN}; {experimental}")
                .parse()
                .unwrap(),
        );
        assert_eq!(router.oneshot(request).await.unwrap().status(), 403);
    }
    #[test]
    fn invalid_expired_missing_and_unsafe_records_fail_closed() {
        let f = Fixture::new();
        let original = f.records();
        let identity = f.identity();
        let h = f.headers();
        assert!(identity.authorized(&h, None));
        for value in [
            json!({}),
            json!([{}]),
            {
                let mut v = original.clone();
                v[0]["expiresAt"] = json!("2000-01-01T00:00:00Z");
                v
            },
            {
                let mut v = original.clone();
                v[0]["hash"] = json!("invalid");
                v
            },
            {
                let mut v = original.clone();
                v[0]["expiresAt"] = json!("broken");
                v
            },
            {
                let mut v = original.clone();
                v[0]["tailscaleIdentity"] = json!("broken");
                v
            },
            json!([]),
        ] {
            f.write(value);
            assert!(!identity.authorized(&h, None));
        }
        f.write(original);
        let p = f.source.join("local-devices.json");
        fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!identity.authorized(&h, None));
        fs::remove_file(&p).unwrap();
        assert!(!identity.authorized(&h, None));
        std::os::unix::fs::symlink(f.source.join("outside"), p).unwrap();
        assert!(!identity.authorized(&h, None));
    }
    #[test]
    fn exact_origin_proxy_and_serve_binding_rules() {
        let f = Fixture::new();
        let mut i = f.identity();
        let peer = Some("127.0.0.1:1234".parse().unwrap());
        let mut h = f.headers();
        assert!(i.boundary(&h, &Method::POST, "127.0.0.1:3333", peer));
        h.insert("x-forwarded-host", "attacker.example".parse().unwrap());
        assert!(!i.boundary(&h, &Method::POST, "127.0.0.1:3333", peer));
        h.remove("x-forwarded-host");
        i.policy = Policy {
            trusted_proxy: Some("127.0.0.1".into()),
            allowed_origins: vec!["https://deck.tail123.ts.net".into()],
            tailscale_serve_access: true,
            ..Default::default()
        };
        h.insert("host", "deck.tail123.ts.net".parse().unwrap());
        h.insert("origin", "https://deck.tail123.ts.net".parse().unwrap());
        h.insert("x-forwarded-proto", "https".parse().unwrap());
        h.insert(
            "tailscale-user-login",
            "person@example.test".parse().unwrap(),
        );
        assert!(i.boundary(&h, &Method::POST, "127.0.0.1:3333", peer));
        let binding = i.serve_identity(&h, peer).unwrap();
        let mut ds = f.records();
        ds[0]["tailscaleIdentity"] = json!(binding);
        ds[0]["hash"] = json!(local_digest(TOKEN, "deck.tail123.ts.net"));
        f.write(ds);
        assert!(i.authorized(&h, peer));
        assert!(!i.authorized(&h, Some("192.0.2.1:1234".parse().unwrap())));
        h.insert(
            "tailscale-user-login",
            "someone-else@example.test".parse().unwrap(),
        );
        assert!(!i.authorized(&h, peer));
        h.insert(
            "tailscale-user-login",
            "person@example.test".parse().unwrap(),
        );
        h.insert("x-tailscale-funnel", "true".parse().unwrap());
        assert!(!i.boundary(&h, &Method::GET, "127.0.0.1:3333", peer));
        assert!(!i.authorized(&h, peer));
        i.policy.allow_funnel = true;
        assert!(i.boundary(&h, &Method::GET, "127.0.0.1:3333", peer));
        assert!(!i.authorized(&h, peer));
        h.remove("x-tailscale-funnel");
        h.insert("origin", "https://other.test".parse().unwrap());
        assert!(!i.boundary(&h, &Method::POST, "127.0.0.1:3333", peer));
        h.remove("origin");
        assert!(!i.boundary(&h, &Method::POST, "127.0.0.1:3333", peer));
        assert!(i.boundary(&h, &Method::GET, "127.0.0.1:3333", peer));
    }
    #[tokio::test]
    async fn authenticated_stop_serializes_with_restart_admission() {
        use std::sync::atomic::Ordering;
        let f = Fixture::new();
        let router = crate::server::router(f.app.clone());
        let stop = |admin: &str| {
            let mut req = f.req("/web-control");
            *req.method_mut() = Method::POST;
            req.headers_mut()
                .insert("content-type", "application/json".parse().unwrap());
            *req.body_mut() = Body::from(json!({"admin":admin,"command":"stop"}).to_string());
            router.clone().oneshot(req)
        };
        assert_eq!(stop("wrong").await.unwrap().status(), StatusCode::FORBIDDEN);
        let admission = f.app.restart.admission.write().await;
        assert_eq!(
            stop("native-admin").await.unwrap().status(),
            StatusCode::CONFLICT
        );
        drop(admission);
        assert!(!f.app.shutdown_requested.load(Ordering::SeqCst));
        assert_eq!(stop("native-admin").await.unwrap().status(), StatusCode::OK);
        assert!(f.app.shutdown_requested.load(Ordering::SeqCst));
        assert!(!f.app.restart.pending());
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            f.app.stop_request.notified(),
        )
        .await
        .unwrap();

        let f = Fixture::new();
        let binary = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
        f.app
            .restart
            .request(&f.app, crate::application::RestartPlan::Installed(binary));
        let response = super::control(
            axum::extract::State(f.app.clone()),
            Json(json!({"admin":"native-admin","command":"stop"})),
        )
        .await;
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert!(f.app.restart.pending());
    }

    #[tokio::test]
    async fn native_pairing_lists_and_revokes_without_history() {
        let f = Fixture::new();
        let router = crate::server::router(f.app.clone());
        let command = |name, id: Option<&str>| {
            let mut req = f.req("/web-control");
            *req.method_mut() = Method::POST;
            req.headers_mut().insert("content-type", "application/json".parse().unwrap());
            *req.body_mut() = Body::from(json!({"admin":"native-admin","command":name,"deviceId":id}).to_string());
            req
        };
        let decode = |response: Response| async move {
            assert_eq!(response.status(), StatusCode::OK);
            serde_json::from_slice::<Value>(&to_bytes(response.into_body(), 8192).await.unwrap()).unwrap()
        };
        let challenge = decode(router.clone().oneshot(command("pair", None)).await.unwrap()).await;
        let mut req = f.req("/pair");
        *req.method_mut() = Method::POST;
        req.headers_mut().remove("cookie");
        req.headers_mut().insert("content-type", "application/json".parse().unwrap());
        *req.body_mut() = Body::from(json!({"code":challenge["code"]}).to_string());
        let paired = router.clone().oneshot(req).await.unwrap();
        let cookie = paired.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
        let device = decode(paired).await;
        let id = device["device"]["id"].as_str().unwrap();
        let listed = decode(router.clone().oneshot(command("devices", None)).await.unwrap()).await;
        assert!(listed["devices"].as_array().unwrap().iter().any(|d| d["id"] == id && d.get("hash").is_none()));
        let access = || {
            let mut req = f.req("/api/workspace");
            req.headers_mut().insert("cookie", cookie.parse().unwrap());
            req
        };
        assert_eq!(router.clone().oneshot(access()).await.unwrap().status(), StatusCode::OK);
        assert_eq!(router.clone().oneshot(command("revoke", Some(id))).await.unwrap().status(), StatusCode::OK);
        assert_eq!(router.oneshot(access()).await.unwrap().status(), StatusCode::FORBIDDEN);
    }
    // Real incomplete HTTP body exercises the production router's extraction path.
    #[tokio::test]
    async fn revocation_cancels_inflight_upload_before_effect() {
        let f = Fixture::new();
        let entered = Arc::new(tokio::sync::Notify::new());
        let signal = entered.clone();
        let body = futures_util::stream::once(async move {
            signal.notify_one();
            std::future::pending::<std::result::Result<Vec<u8>, std::io::Error>>().await
        });
        let mut req = f.req("/api/sessions");
        *req.method_mut() = Method::POST;
        req.headers_mut()
            .insert("content-type", "application/json".parse().unwrap());
        *req.body_mut() = Body::from_stream(body);
        let router = crate::server::router(f.app.clone());
        let call = tokio::spawn(router.oneshot(req));
        entered.notified().await;
        f.write(json!([]));
        let r = tokio::time::timeout(std::time::Duration::from_secs(2), call)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(r.status(), 403);
        assert_eq!(f.app.store.lock().unwrap().sessions().unwrap().len(), 1);
    }
    // Released valid JSON must not commit when the source is revoked while extracting it.
    #[tokio::test]
    async fn released_body_revalidates_before_session_commit() {
        let f = Fixture::new();
        let path = f.source.join("local-devices.json");
        let before = f.app.store.lock().unwrap().sessions().unwrap().len();
        let body = futures_util::stream::once(async move {
            fs::write(path, "[]").unwrap();
            Ok::<_, std::io::Error>(serde_json::to_vec(&json!({"api":deck2_shared::API,"id":"released-body-session","title":"Released upload"})).unwrap())
        });
        let mut req = f.req("/api/sessions");
        *req.method_mut() = Method::POST;
        req.headers_mut().insert("content-type", "application/json".parse().unwrap());
        *req.body_mut() = Body::from_stream(body);
        let response = crate::server::router(f.app.clone()).oneshot(req).await.unwrap();
        assert_eq!(response.status(), 403);
        assert_eq!(f.app.store.lock().unwrap().sessions().unwrap().len(), before, "revoked extraction must have no durable effect");
    }
    // Real asynchronous model preparation, followed by revocation at its external edge.
    #[tokio::test]
    async fn async_member_preparation_cannot_commit_after_revocation() {
        for (held, assignment) in [(false,false),(true,false),(true,true)] {
            let probe = if held {
                "pathlib.Path('FIXTURE_SOURCE/entered').write_text(str(os.getpid()));\n  while not pathlib.Path('FIXTURE_SOURCE/release').exists(): time.sleep(.005)\n  result"
            } else {
                "pathlib.Path('FIXTURE_SOURCE/entered').write_text(str(os.getpid()));pathlib.Path('FIXTURE_SOURCE/local-devices.json').write_text('[]');result"
            };
            let script = include_str!("../tests/fake_session_native.py").replace("elif m=='model/list':result", &format!("elif m=='model/list':\n  {probe}"));
            let f = Fixture::with_native(Some(&script));
                if assignment {
                let command=serde_json::from_value(json!({"api":deck2_shared::API,"id":"prepared-existing","title":"Existing","members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"}}})).unwrap();
                f.app.store.lock().unwrap().create_session(&command).unwrap();
            }
            let before = f.app.store.lock().unwrap().sessions().unwrap().len();
            let mut req = f.req(if assignment {"/api/sessions/prepared-existing/assignments"} else {"/api/sessions"});
            *req.method_mut() = Method::POST;
            req.headers_mut().insert("content-type", "application/json".parse().unwrap());
            *req.body_mut() = Body::from(if assignment {json!({"api":deck2_shared::API,"memberId":"lead","assignment":{"runnerId":"codex","modelId":"gpt-6.1-sol","thinking":"high"},"expectedRevision":1})} else {json!({"api":deck2_shared::API,"id":"prepared-session","title":"Prepared session","members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"}}})}.to_string());
            let call = tokio::spawn(crate::server::router(f.app.clone()).oneshot(req));
            let entered = f.source.join("entered");
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while !entered.exists() { tokio::time::sleep(std::time::Duration::from_millis(5)).await; }
            }).await.expect("real model preparation must be reached");
            if held {
                let revoked=super::control(State(f.app.clone()),Json(json!({"admin":"native-admin","command":"revoke","deviceId":"paired-device"}))).await;
                assert_eq!(revoked.status(),StatusCode::OK,"native revocation during held discovery must complete");
            }
            let response = tokio::time::timeout(std::time::Duration::from_secs(5),call).await.unwrap().unwrap().unwrap();
            assert_eq!(response.status(),403);
            assert_eq!(f.app.store.lock().unwrap().sessions().unwrap().len(),before);
            if assignment {assert_eq!(f.app.store.lock().unwrap().session_by_id("prepared-existing").unwrap().contract.unwrap().revision,1);}
            let pid: i32 = fs::read_to_string(entered).unwrap().parse().unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(5),async {
                while unsafe { libc::kill(pid,0) } == 0 { tokio::time::sleep(std::time::Duration::from_millis(5)).await; }
            }).await.expect("cancelled preparation child must be reaped");
            assert!(f.app.active.lock().unwrap().is_empty());
        }
    }
    // ASSIGN81-Q01: compose the actual assignment router and native device
    // control. Channels force the historical lock-cycle interleaving. The parent
    // process bounds a broken synchronous mutex cycle, which async timeout cannot.
    #[test]
    fn assignment_device_control_completes_without_deadlock() {
        use std::{process::Command, time::{Duration,Instant}};
        use std::os::unix::process::CommandExt;
        const CHILD: &str = "DECK2_ASSIGNMENT_LOCK_CHILD";
        if std::env::var_os(CHILD).is_none() {
            for operation in ["revoke","pair"] {
                let mut child=Command::new(std::env::current_exe().unwrap())
                    .args(["--exact","web_identity::tests::assignment_device_control_completes_without_deadlock","--nocapture"])
                    .env(CHILD,operation).process_group(0).spawn().unwrap();
                let deadline=Instant::now()+Duration::from_secs(12);
                loop {
                    if let Some(status)=child.try_wait().unwrap() { assert!(status.success(),"{operation}: composed child failed"); break; }
                    if Instant::now()>deadline {
                        unsafe { libc::kill(-(child.id() as i32),libc::SIGKILL); }
                        child.wait().unwrap();
                        panic!("{operation}: assignment/device control deadlocked at synchronized history/identity boundary");
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            return;
        }
        let operation=std::env::var(CHILD).unwrap();
        let script=include_str!("../tests/fake_session_native.py").replace("elif m=='model/list':result", "elif m=='model/list':\n  deadline=time.monotonic()+5\n  while not (root/'release-lock-discovery').exists():\n   if time.monotonic()>deadline: raise RuntimeError('discovery deadline')\n   time.sleep(.005)\n  result");
        let f=Fixture::with_native(Some(&script));
        let command=serde_json::from_value(json!({"api":deck2_shared::API,"id":"lock-session","title":"Lock boundary","members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"}}})).unwrap();
        f.app.store.lock().unwrap().create_session(&command).unwrap();
        let before=serde_json::to_value(f.app.store.lock().unwrap().session_by_id("lock-session").unwrap()).unwrap();
        let (held_tx,held_rx)=std::sync::mpsc::channel();
        let (resume_tx,resume_rx)=std::sync::mpsc::channel();
        let (control_tx,control_rx)=std::sync::mpsc::channel();
        *f.app.assignment_probe.lock().unwrap()=Some(Box::new(move || {held_tx.send(()).unwrap();resume_rx.recv().unwrap();}));
        *f.app.device_history_probe.lock().unwrap()=Some(Box::new(move || {control_tx.send(()).unwrap();}));
        let mut req=f.req("/api/sessions/lock-session/assignments");
        *req.method_mut()=Method::POST;
        req.headers_mut().insert("content-type","application/json".parse().unwrap());
        *req.body_mut()=Body::from(json!({"api":deck2_shared::API,"memberId":"lead","assignment":{"runnerId":"codex","modelId":"gpt-6.1-sol","thinking":"high"},"expectedRevision":1}).to_string());
        let router=crate::server::router(f.app.clone());
        // Each future owns one OS thread. Preserve the real concurrent lock
        // interleaving without two machine-sized worker pools in every child.
        let assignment = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(router.oneshot(req))
                .unwrap()
                .status()
        });
        held_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let app=f.app.clone();let op=operation.clone();
        let control = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(super::control(
                    State(app),
                    Json(json!({"admin":"native-admin","command":op,"deviceId":"paired-device"})),
                ))
                .status()
        });
        control_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        resume_tx.send(()).unwrap();
        assert_eq!(control.join().unwrap(),StatusCode::OK,"native device control must finish");
        fs::write(f._dir.path().join("release-lock-discovery"),"release").unwrap();
        let status=assignment.join().unwrap();
        let after=serde_json::to_value(f.app.store.lock().unwrap().session_by_id("lock-session").unwrap()).unwrap();
        if operation=="revoke" {
            assert_eq!(status,StatusCode::FORBIDDEN,"revoked discovery must not commit");
            assert_eq!(before,after,"revocation preserves assignment and generation");
            assert!(f.records()[0]["revokedAt"].is_string());
        } else {
            assert_eq!(status,StatusCode::OK,"pairing must not stall assignment");
            assert_eq!(after["contract"]["revision"],2);
        }
        assert!(!f._dir.path().join("wire").exists(),"discovery never dispatches a native turn");
    }
    // A synchronous durable acceptance must keep its truthful result even if
    // authority is revoked immediately after acceptance, before response delivery.
    #[tokio::test]
    async fn admitted_effect_retains_truthful_response_after_revocation() {
        let f = Fixture::new();
        let source = f.source.clone();
        let route = Router::new().route("/api/accepted", axum::routing::post(move || {
            let source = source.clone();
            async move {
                if let Some(r) = effect_denied() { return r; }
                fs::write(source.join("accepted"), "accepted").unwrap();
                fs::write(source.join("local-devices.json"), "[]").unwrap();
                Json(json!({"accepted":true})).into_response()
            }
        })).layer(middleware::from_fn_with_state(f.app.clone(),crate::server::boundary)).with_state(f.app.clone());
        let mut req=f.req("/api/accepted");*req.method_mut()=Method::POST;
        let response=route.oneshot(req).await.unwrap();assert_eq!(response.status(),200);
        assert_eq!(to_bytes(response.into_body(),100).await.unwrap(),"{\"accepted\":true}");
        assert!(f.source.join("accepted").exists());
        assert!(!f.identity().authorized(&f.headers(),None));
    }
    fn idle_stream_router(app: App, ready: Arc<tokio::sync::Notify>) -> Router {
        Router::new()
            .route(
                "/api/workspace/events",
                get(move |State(_): State<App>| {
                    let ready = ready.clone();
                    async move {
                        let stream = futures_util::stream::once(async {
                            Ok::<_, std::io::Error>("first")
                        })
                        .chain(futures_util::stream::once(async move {
                            ready.notify_one();
                            std::future::pending::<std::result::Result<&str, std::io::Error>>()
                                .await
                        }));
                        Body::from_stream(stream)
                    }
                }),
            )
            .layer(middleware::from_fn_with_state(app.clone(), crate::server::boundary))
            .with_state(app)
    }

    #[tokio::test]
    async fn revocation_ends_an_actual_response_stream() {
        let f = Fixture::new();
        let ready = Arc::new(tokio::sync::Notify::new());
        let route = idle_stream_router(f.app.clone(), ready.clone());
        // Local SSE retains the periodic registry recheck. Change the store
        // before that recheck while the original connection is idle.
        let response = route.oneshot(f.req("/api/workspace/events")).await.unwrap();
        let read = tokio::spawn(to_bytes(response.into_body(), 100));
        ready.notified().await;
        tokio::time::pause();
        f.write(json!([]));
        assert!(tokio::time::timeout(std::time::Duration::from_secs(6), read).await.unwrap().unwrap().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn remote_revocation_wakes_idle_streams_and_disable_closes_remaining_device() {
        use crate::remote_access::{PairSecret, TransportStatus, VerifiedProxy};
        let f = Fixture::new();
        let identity = f.remote_identity();
        let path = identity.local_state.as_deref();
        let peer: SocketAddr = "127.0.0.1:1234".parse().unwrap();
        identity.remote.update(path, 0, true, None, None).unwrap();
        let status = TransportStatus {
            phase: "ready".into(), issue: None, step: None,
            verified: Some(VerifiedProxy {
                backend: "tailscale".into(), peer: peer.ip(),
                origin: "https://desk.tailnet.ts.net".into(),
                node_id: "node".into(), verified_at: crate::now(),
            }),
        };
        identity.remote.publish(path, 1, status.clone()).unwrap();
        let ready = Arc::new(tokio::sync::Notify::new());
        let route = idle_stream_router(f.app.clone(), ready.clone());
        let mut streams = Vec::new();
        for name in ["Phone", "Tablet"] {
            let mut request = f.req("/api/workspace/events");
            let headers = request.headers_mut();
            headers.insert("host", "desk.tailnet.ts.net".parse().unwrap());
            headers.insert("x-forwarded-host", "desk.tailnet.ts.net".parse().unwrap());
            headers.insert("x-forwarded-proto", "https".parse().unwrap());
            headers.insert("origin", "https://desk.tailnet.ts.net".parse().unwrap());
            let pairing = identity.remote.create_pairing(path).unwrap();
            let (device, cookie) = identity.remote.redeem(path, headers, Some(peer.ip()), PairSecret::Code(&pairing.code), name).unwrap();
            headers.insert("cookie", cookie.split(';').next().unwrap().parse().unwrap());
            let authority = RequestAuthority::new(identity.clone(), headers.clone(), Some(peer), identity.access(headers, Some(peer)).unwrap());
            let response = route.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let read = tokio::spawn(to_bytes(response.into_body(), 100));
            ready.notified().await;
            streams.push((device.id, read, authority));
        }
        let (tablet, tablet_read, tablet_authority) = streams.pop().unwrap();
        let (phone, phone_read, phone_authority) = streams.pop().unwrap();
        let prompt = std::time::Duration::from_millis(200);
        identity.remote.revoke(path, &phone).unwrap();
        assert!(tokio::time::timeout(prompt, phone_read).await.unwrap().unwrap().is_err());
        assert!(request_scope(Some(phone_authority), async { admit() }).await.is_err());
        assert!(!tablet_read.is_finished());
        assert!(identity.active_device(&tablet));
        let pending = identity.remote.create_pairing(path).unwrap();
        identity.remote.update(path, 1, false, None, None).unwrap();
        assert!(tokio::time::timeout(prompt, tablet_read).await.unwrap().unwrap().is_err());
        assert!(!identity.active_device(&tablet));
        assert!(identity.active_device_ids([tablet.as_str()].into_iter()).unwrap().contains(&tablet));
        identity.remote.update(path, 2, true, None, None).unwrap();
        identity.remote.publish(path, 3, status).unwrap();
        assert!(request_scope(Some(tablet_authority.clone()), async { admit() }).await.is_err());
        assert!(matches!(identity.remote.redeem(path, &tablet_authority.headers, Some(peer.ip()), PairSecret::Code(&pending.code), "Unused"), Err("pairing-invalid")));
    }
    use futures_util::StreamExt;
}
