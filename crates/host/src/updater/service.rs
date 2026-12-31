use super::{BUILD, ReleaseManifest, ReleasePolicy, VerifiedRelease, inspect_release};
use crate::{
    application::RestartPlan,
    server::{App, problem},
};
use axum::{
    Json,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    error::Error as _,
    fs::{self, File},
    io::{self, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const MANIFEST_LIMIT: usize = 16 * 1024;
const BINARY_LIMIT: u64 = 512 * 1024 * 1024;
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Clone, Serialize, Deserialize)]
struct Release {
    metadata: ReleaseManifest,
    manifest: Vec<u8>,
    signature: Vec<u8>,
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct Saved {
    available: Option<Release>,
    staged: Option<Release>,
    deferred: bool,
    error: Option<String>,
    recovery: Option<String>,
    #[serde(default)]
    activating: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Operation {
    Checking,
    Downloading,
}

const DARWIN: &str = "aarch64-apple-darwin";
const DARWIN_MANIFEST: &str = "deck-update-aarch64-apple-darwin.json";

struct FetchError {
    status: Option<StatusCode>,
    message: String,
}

impl From<&str> for FetchError {
    fn from(message: &str) -> Self {
        Self {
            status: None,
            message: message.into(),
        }
    }
}

impl From<FetchError> for String {
    fn from(error: FetchError) -> Self {
        error.message
    }
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<GithubAsset>,
}

#[derive(Deserialize)]
struct GithubAsset {
    name: String,
}

impl GithubRelease {
    fn darwin_version(&self) -> Option<semver::Version> {
        let version = semver::Version::parse(self.tag_name.strip_prefix('v')?).ok()?;
        if self.draft
            || self.prerelease
            || version.major != 2
            || !version.pre.is_empty()
            || !version.build.is_empty()
        {
            return None;
        }
        let binary = format!("deck_{}_darwin-arm64", self.tag_name);
        [
            binary.as_str(),
            DARWIN_MANIFEST,
            &format!("{DARWIN_MANIFEST}.sig"),
            "checksums.txt",
        ]
        .iter()
        .all(|name| self.assets.iter().any(|a| a.name == *name))
        .then_some(version)
    }
}

struct Feed {
    discovery: Option<Url>,
    manifest: Url,
    signature: Url,
    key: [u8; 32],
    client: Client,
}

const OFFICIAL_PUBLIC_KEY: &str =
    "b574741f44902ff319d3fcb76ba83a664064e3f24eb9d0e57bed41f77bbe93f8";

fn setting(
    runtime: Option<std::ffi::OsString>,
    build: Option<&str>,
) -> Result<Option<String>, String> {
    match runtime {
        Some(value) => value
            .into_string()
            .map(Some)
            .map_err(|_| "Invalid update configuration encoding.".into()),
        None => Ok(build.map(str::to_owned)),
    }
}

impl Feed {
    fn configured(standalone: bool) -> Result<Option<Self>, String> {
        match std::env::var("DECK_UPDATE_DISABLED").as_deref() {
            Ok("1") => return Ok(None),
            Ok("0") | Err(std::env::VarError::NotPresent) => (),
            _ => return Err("DECK_UPDATE_DISABLED must be 0 or 1.".into()),
        }
        let key = setting(
            std::env::var_os("DECK_UPDATE_PUBLIC_KEY"),
            option_env!("DECK_UPDATE_PUBLIC_KEY"),
        )?;
        let url = setting(
            std::env::var_os("DECK_UPDATE_FEED_URL"),
            option_env!("DECK_UPDATE_FEED_URL"),
        )?;
        Self::resolve(standalone, key.as_deref(), url.as_deref())
    }

    fn resolve(
        standalone: bool,
        key: Option<&str>,
        url: Option<&str>,
    ) -> Result<Option<Self>, String> {
        let key = match key {
            Some(key) => key,
            None if standalone && url.is_none() => OFFICIAL_PUBLIC_KEY,
            None => return Ok(None),
        };
        let official_feed = format!(
            "https://github.com/kevin15011/deck/releases/latest/download/deck-update-{}.json",
            crate::platform::release_target()
        );

        let bytes = key.as_bytes();
        if bytes.len() != 64 || !bytes.iter().all(u8::is_ascii_hexdigit) {
            return Err(
                "The update publisher key must be a 32-byte hexadecimal Ed25519 key.".into(),
            );
        }
        let mut decoded = [0; 32];
        for (byte, pair) in decoded.iter_mut().zip(bytes.chunks_exact(2)) {
            *byte = u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap();
        }
        let mut feed = Self::new(url.unwrap_or(&official_feed), decoded)?;
        if standalone && url.is_none() && BUILD.target == DARWIN {
            feed.discovery =
                Some(Url::parse("https://api.github.com/repos/kevin15011/deck/releases").unwrap());
        }
        Ok(Some(feed))
    }

    fn new(url: &str, key: [u8; 32]) -> Result<Self, String> {
        // A configured endpoint must not be silently repaired by the URL parser.
        let malformed = std::cell::Cell::new(false);
        let manifest = Url::options()
            .syntax_violation_callback(Some(&|_| malformed.set(true)))
            .parse(url)
            .map_err(|_| "Invalid update feed URL.")?;
        if malformed.get() {
            return Err("Invalid update feed URL.".into());
        }
        if !safe_url(&manifest) {
            return Err("The update feed requires HTTPS or a local loopback URL.".into());
        }
        let mut signature = manifest.clone();
        signature.set_path(&format!("{}.sig", manifest.path()));
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(180))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() < 5
                    && attempt.url().scheme() == "https"
                    && safe_url(attempt.url())
                {
                    attempt.follow()
                } else {
                    attempt.error("Unsafe or excessive update redirects")
                }
            }))
            .build()
            .map_err(|_| "Cannot initialize the update client.")?;
        Ok(Self {
            discovery: None,
            manifest,
            signature,
            key,
            client,
        })
    }

    fn verify(&self, bytes: &[u8], signature: &[u8]) -> Result<Option<VerifiedRelease>, String> {
        let signature = signature
            .try_into()
            .map_err(|_| "Invalid detached signature length.")?;
        let running =
            semver::Version::parse(BUILD.version).map_err(|_| "Invalid running version.")?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "Invalid system clock.")?
            .as_secs();
        let release = inspect_release(
            bytes,
            signature,
            &self.key,
            &ReleasePolicy {
                running_version: &running,
                channel: "stable",
                target: BUILD.target,
                state_schema: crate::STATE_SCHEMA,
                earliest_publication: 1,
                latest_publication: now.saturating_add(300),
            },
            (self.manifest.scheme() == "http").then_some(&self.manifest),
        )?;
        if let Some(release) = &release {
            let metadata = release.manifest();
            let version = semver::Version::parse(&metadata.version)
                .map_err(|_| "Invalid release version.")?;
            if version.major != running.major
                || !version.pre.is_empty()
                || metadata.build_id == BUILD.build_id
            {
                return Err("The release is outside this stable update line.".into());
            }
        }
        Ok(release)
    }

    async fn response(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, FetchError> {
        request
            .header(reqwest::header::USER_AGENT, "Deck-Updater")
            .send()
            .await
            .map_err(|err| {
                let err = err.without_url();
                let mut message = format!("Could not contact the update server: {err}");
                // Source messages can contain URLs. Include only structured I/O details.
                let mut cause = err.source();
                while let Some(source) = cause {
                    if let Some(io_error) = source.downcast_ref::<io::Error>() {
                        message.push_str(&format!(" ({})", io_error.kind()));
                        break;
                    }
                    cause = source.source();
                }
                FetchError {
                    status: None,
                    message,
                }
            })?
            .error_for_status()
            .map_err(|e| FetchError {
                status: e.status(),
                message: format!("Update server returned {}.", e.status().unwrap()),
            })
    }

    async fn metadata(&self, url: Url, limit: usize) -> Result<Vec<u8>, FetchError> {
        let response = self.response(self.client.get(url)).await?;
        Self::bounded(response, limit).await
    }

    async fn bounded(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>, FetchError> {
        let mut result = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| "Update metadata download interrupted.")?
        {
            if chunk.len() > limit - result.len() {
                return Err("Update metadata exceeds the size limit.".into());
            }
            result.extend_from_slice(&chunk);
        }
        Ok(result)
    }

    async fn check(&self) -> Result<Option<Release>, String> {
        let manifest = self.metadata(self.manifest.clone(), MANIFEST_LIMIT);
        let signature = self.metadata(self.signature.clone(), 64);
        if let Some(api) = &self.discovery {
            let (manifest, signature) = tokio::join!(manifest, signature);
            if let (Err(m), Err(s)) = (&manifest, &signature)
                && m.status == Some(StatusCode::NOT_FOUND)
                && s.status == Some(StatusCode::NOT_FOUND)
            {
                return tokio::time::timeout(Duration::from_secs(30), self.discover(api))
                    .await
                    .map_err(|_| "Release discovery timed out.")?;
            }
            return self.authenticated(manifest?, signature?);
        }
        let (manifest, signature) = tokio::try_join!(manifest, signature)?;
        self.authenticated(manifest, signature)
    }

    async fn discover(&self, api: &Url) -> Result<Option<Release>, String> {
        let running =
            semver::Version::parse(BUILD.version).map_err(|_| "Invalid running version.")?;
        let mut best = None;
        for page in 1..=3 {
            let mut url = api.clone();
            url.set_query(Some(&format!("per_page=100&page={page}")));
            let response = self
                .response(
                    self.client
                        .get(url)
                        .header(reqwest::header::ACCEPT, "application/vnd.github+json"),
                )
                .await?;
            let has_next = response
                .headers()
                .get(reqwest::header::LINK)
                .and_then(|h| h.to_str().ok())
                .map(|link| link.contains("rel=\"next\""));
            let bytes = Self::bounded(response, 8 * 1024 * 1024).await?;
            let releases: Vec<GithubRelease> =
                serde_json::from_slice(&bytes).map_err(|_| "Invalid GitHub releases response.")?;
            if releases.len() > 100 {
                return Err("Oversized GitHub releases page.".into());
            }
            best = releases
                .iter()
                .filter_map(GithubRelease::darwin_version)
                .filter(|v| v.cmp_precedence(&running).is_gt())
                .chain(best)
                .max();
            if !has_next.unwrap_or(releases.len() == 100) {
                break;
            }
            if page == 3 && best.is_none() {
                return Err(
                    "Release discovery incomplete after 300 releases. Try again later.".into(),
                );
            }
        }
        let Some(version) = best else { return Ok(None) };
        // Only the implicit official feed can reach here. Never follow URLs from the listing.
        let base = self
            .manifest
            .join(&format!("../../download/v{version}/"))
            .map_err(|_| "Invalid release base URL.")?;
        let (bytes, signature) = tokio::try_join!(
            self.metadata(base.join(DARWIN_MANIFEST).unwrap(), MANIFEST_LIMIT),
            self.metadata(base.join(&format!("{DARWIN_MANIFEST}.sig")).unwrap(), 64),
        )?;
        let release = self
            .authenticated(bytes, signature)?
            .ok_or("Unexpected discovered release version.")?;
        if release.metadata.version != version.to_string()
            || release.metadata.url != format!("{base}deck_v{version}_darwin-arm64")
        {
            return Err("Signed release does not match the selected tag and binary.".into());
        }
        Ok(Some(release))
    }

    fn authenticated(
        &self,
        manifest: Vec<u8>,
        signature: Vec<u8>,
    ) -> Result<Option<Release>, String> {
        let Some(release) = self.verify(&manifest, &signature)? else {
            return Ok(None);
        };
        Ok(Some(Release {
            metadata: release.manifest().clone(),
            manifest,
            signature,
        }))
    }

    async fn download(&self, directory: &Path, release: &Release) -> Result<(), String> {
        let signed = self
            .verify(&release.manifest, &release.signature)?
            .ok_or("The staged release must be newer than the running build.")?;
        let url = Url::parse(&signed.manifest().url).map_err(|_| "Invalid signed artifact URL.")?;
        let mut response = self.response(self.client.get(url)).await?;
        if response
            .content_length()
            .is_some_and(|len| len > BINARY_LIMIT)
        {
            return Err("The update binary exceeds the size limit.".into());
        }
        let mut file = temporary(directory).map_err(storage)?;
        let mut remaining = BINARY_LIMIT;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| "Update download interrupted.")?
        {
            remaining = remaining
                .checked_sub(chunk.len() as u64)
                .ok_or("The update binary exceeds the size limit.")?;
            file.write_all(&chunk).map_err(storage)?;
        }
        let path = candidate_path(directory, signed.manifest())?;
        tokio::task::spawn_blocking(move || {
            signed.verify_binary(file.as_file_mut())?;
            file.as_file()
                .set_permissions(fs::Permissions::from_mode(0o500))
                .map_err(storage)?;
            publish(file, &path).map_err(storage)
        })
        .await
        .map_err(|_| "Could not finish update verification.")?
    }
}

fn candidate_path(directory: &Path, metadata: &ReleaseManifest) -> Result<PathBuf, String> {
    let id =
        uuid::Uuid::parse_str(&metadata.build_id).map_err(|_| "Invalid staged build identity.")?;
    Ok(directory.join(format!("candidate-{id}")))
}

fn safe_url(url: &Url) -> bool {
    url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && (url.scheme() == "https"
            || (url.scheme() == "http"
                && url
                    .host_str()
                    .and_then(|host| host.parse::<std::net::Ipv4Addr>().ok())
                    .is_some_and(|ip| ip.is_loopback())))
}

fn storage(error: io::Error) -> String {
    format!("Cannot write update storage: {error}")
}

fn temporary(directory: &Path) -> io::Result<tempfile::NamedTempFile> {
    tempfile::Builder::new()
        .prefix(".update-tmp-")
        .tempfile_in(directory)
}

fn publish(file: tempfile::NamedTempFile, path: &Path) -> io::Result<()> {
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    File::open(path.parent().unwrap())?.sync_all()
}

fn load(directory: &Path) -> Result<Saved, String> {
    match fs::read(directory.join("state.json")) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).map_err(|_| "Cannot read saved update state.".into())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Saved::default()),
        Err(e) => Err(format!("Cannot read saved update state: {e}")),
    }
}

fn save(directory: &Path, data: &Saved) -> Result<(), String> {
    let mut file = temporary(directory).map_err(storage)?;
    serde_json::to_writer(&mut file, data)
        .map_err(|e| format!("Cannot encode update state: {e}"))?;
    publish(file, &directory.join("state.json")).map_err(storage)
}

struct Runtime {
    operation: Option<Operation>,
    saved: Saved,
}

pub struct Update {
    directory: PathBuf,
    boot_id: uuid::Uuid,
    feed: Result<Option<Feed>, String>,
    runtime: Mutex<Runtime>,
}

impl Update {
    pub fn open(state: &Path, boot_id: uuid::Uuid) -> Result<Arc<Self>, String> {
        Self::open_with_feed(state, boot_id, Feed::configured(false))
    }

    /// Enable the official publisher default only for the standalone CLI.
    pub fn open_standalone(state: &Path, boot_id: uuid::Uuid) -> Result<Arc<Self>, String> {
        Self::open_with_feed(state, boot_id, Feed::configured(true))
    }

    fn open_with_feed(
        state: &Path,
        boot_id: uuid::Uuid,
        feed: Result<Option<Feed>, String>,
    ) -> Result<Arc<Self>, String> {
        let directory = state.join("update");
        match fs::create_dir(&directory) {
            Ok(()) => File::open(state)
                .and_then(|file| file.sync_all())
                .map_err(storage)?,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(storage(e)),
        }
        let mut saved = load(&directory)?;
        // A previous process can exit during a download without running destructors.
        if let Ok(entries) = fs::read_dir(&directory) {
            for entry in entries.flatten() {
                if entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".update-tmp-")
                {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        if saved.activating {
            saved.activating = false;
            saved.error = Some("Update activation was interrupted.".into());
            saved.recovery =
                Some("Check the installed Deck build and retry when it is ready.".into());
            save(&directory, &saved)?;
        }
        Ok(Arc::new(Self {
            directory,
            boot_id,
            feed,
            runtime: Mutex::new(Runtime {
                operation: None,
                saved,
            }),
        }))
    }

    pub fn start_background(self: &Arc<Self>) {
        if !matches!(self.feed, Ok(Some(_))) {
            return;
        }
        let update = self.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(CHECK_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                let _ = update.start_check();
            }
        });
    }

    fn feed(&self) -> Result<&Feed, String> {
        self.feed
            .as_ref()
            .map_err(Clone::clone)?
            .as_ref()
            .ok_or_else(|| "No signed update feed is configured for this installation.".into())
    }

    fn start_check(self: &Arc<Self>) -> Result<(), String> {
        self.feed()?;
        let mut runtime = self.runtime.lock().unwrap();
        if runtime.saved.activating {
            return Err("Deck is restarting.".into());
        }
        if runtime.operation == Some(Operation::Checking) {
            return Ok(());
        }
        if runtime.operation.is_some() {
            return Err("An update is already downloading.".into());
        }
        runtime.operation = Some(Operation::Checking);
        let update = self.clone();
        tokio::spawn(async move {
            let result = update.feed().unwrap().check().await;
            update.complete(
                result,
                |saved, release| saved.available = release,
                "Check your connection or release feed configuration, then check again.",
            );
        });
        Ok(())
    }

    fn start_stage(self: &Arc<Self>) -> Result<(), String> {
        self.feed()?;
        let mut runtime = self.runtime.lock().unwrap();
        if runtime.saved.activating {
            return Err("Deck is restarting.".into());
        }
        if runtime.operation == Some(Operation::Downloading) {
            return Ok(());
        }
        if runtime.operation.is_some() {
            return Err("Wait for the current release check to finish.".into());
        }
        let release = runtime
            .saved
            .available
            .clone()
            .ok_or("Check for an update first.")?;
        if runtime
            .saved
            .staged
            .as_ref()
            .is_some_and(|staged| staged.metadata.build_id == release.metadata.build_id)
        {
            return Ok(());
        }
        runtime.operation = Some(Operation::Downloading);
        let update = self.clone();
        tokio::spawn(async move {
            let result = update
                .feed()
                .unwrap()
                .download(&update.directory, &release)
                .await
                .map(|()| release);
            update.complete(
                result,
                |saved, release| {
                    saved.staged = Some(release);
                    saved.deferred = false;
                },
                "Check for a newer release or retry the download.",
            );
        });
        Ok(())
    }

    fn complete<T>(
        &self,
        result: Result<T, String>,
        success: impl FnOnce(&mut Saved, T),
        recovery: &str,
    ) {
        let mut runtime = self.runtime.lock().unwrap();
        let mut next = runtime.saved.clone();
        if runtime.operation != Some(Operation::Checking) || next.staged.is_none() {
            next.error = None;
            next.recovery = None;
        }
        match result {
            Ok(value) => success(&mut next, value),
            Err(error) => {
                next.error = Some(error);
                next.recovery = Some(recovery.into());
            }
        }
        match save(&self.directory, &next) {
            Ok(()) => {
                if let Some(old) = &runtime.saved.staged
                    && next
                        .staged
                        .as_ref()
                        .is_some_and(|r| r.metadata.build_id != old.metadata.build_id)
                    && let Ok(path) = candidate_path(&self.directory, &old.metadata)
                {
                    let _ = fs::remove_file(path);
                }
                runtime.saved = next;
            }
            Err(error) => {
                runtime.saved.error = Some(error);
                runtime.saved.recovery =
                    Some("Check free space and permissions in Deck’s state directory.".into());
            }
        }
        runtime.operation = None;
    }

    fn defer(&self) -> Result<(), String> {
        let mut runtime = self.runtime.lock().unwrap();
        if runtime.saved.staged.is_none() || runtime.saved.activating {
            return Err("There is no staged update to defer.".into());
        }
        let mut next = runtime.saved.clone();
        next.deferred = true;
        save(&self.directory, &next)?;
        runtime.saved = next;
        Ok(())
    }

    fn activation_plan(&self) -> Result<(VerifiedRelease, File), String> {
        let runtime = self.runtime.lock().unwrap();
        let release = runtime
            .saved
            .staged
            .as_ref()
            .ok_or("Download an update before restarting.")?;
        if self
            .directory
            .parent()
            .unwrap()
            .join("activation.json")
            .try_exists()
            .map_err(storage)?
        {
            return Err(
                "An earlier activation still needs recovery. Restart Deck before updating.".into(),
            );
        }
        let verified = self
            .feed()?
            .verify(&release.manifest, &release.signature)?
            .ok_or("The staged release is no longer newer than the running build.")?;
        let candidate = File::open(candidate_path(&self.directory, verified.manifest())?)
            .map_err(|e| format!("Cannot open the staged update: {e}"))?;
        Ok((verified, candidate))
    }

    fn activating(
        self: &Arc<Self>,
        release: VerifiedRelease,
        candidate: File,
    ) -> Result<UpdatePlan, String> {
        let mut runtime = self.runtime.lock().unwrap();
        if runtime.operation.is_some()
            || runtime
                .saved
                .staged
                .as_ref()
                .is_none_or(|staged| staged.metadata.build_id != release.manifest().build_id)
        {
            return Err(
                "The staged update changed. Refresh the update status and try again.".into(),
            );
        }
        let mut next = runtime.saved.clone();
        next.activating = true;
        next.error = None;
        next.recovery = None;
        save(&self.directory, &next)?;
        runtime.saved = next;
        Ok(UpdatePlan {
            release,
            candidate,
            update: self.clone(),
        })
    }
}

pub struct UpdatePlan {
    pub release: VerifiedRelease,
    pub candidate: File,
    update: Arc<Update>,
}

impl UpdatePlan {
    pub fn committed(&self) -> Result<(), String> {
        save(&self.update.directory, &Saved::default())
    }

    pub fn clean_up(&self) {
        if let Ok(path) = candidate_path(&self.update.directory, self.release.manifest()) {
            let _ = fs::remove_file(path);
        }
    }

    pub fn failed(&self, error: String, recovery: String) -> Result<(), String> {
        let mut runtime = self.update.runtime.lock().unwrap();
        let mut next = runtime.saved.clone();
        next.activating = false;
        next.error = Some(error);
        next.recovery = Some(recovery);
        save(&self.update.directory, &next)?;
        runtime.saved = next;
        Ok(())
    }
}

fn unavailable(app: &App) -> Result<&Arc<Update>, Response> {
    match app.update.get() {
        Some(Ok(update)) => Ok(update),
        Some(Err(error)) => Err(problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "update_storage",
            error,
        )),
        None => Err(problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "update_unavailable",
            "Update is unavailable for this host.",
        )),
    }
}

pub(crate) async fn status(State(app): State<App>) -> Response {
    if let Some(Err(error)) = app.update.get() {
        return Json(json!({
            "version": BUILD.version, "build_id": BUILD.build_id, "boot_id": app.restart.generation().to_string(),
            "status": "failed", "configured": false, "available": null, "staged": null,
            "deferred": false, "busy": false, "busy_sessions": [], "busyTerminals": 0, "last_error": error,
            "recovery": "Check permissions and available space in Deck’s state directory, then restart Deck.",
        })).into_response();
    }
    let update = match unavailable(&app) {
        Ok(update) => update,
        Err(resp) => return resp,
    };
    let busy = match crate::application::work_status(&app, false) {
        Ok(busy) => busy,
        Err(error) => return problem(StatusCode::SERVICE_UNAVAILABLE, "update_status", error),
    };
    let runtime = update.runtime.lock().unwrap();
    let saved = &runtime.saved;
    let parent_lost = app
        .restart
        .parent_lost
        .load(std::sync::atomic::Ordering::Acquire);
    let status = if saved.activating {
        "activating"
    } else if runtime.operation == Some(Operation::Checking) {
        "checking"
    } else if runtime.operation == Some(Operation::Downloading) {
        "downloading"
    } else if parent_lost || saved.error.is_some() || update.feed.is_err() {
        "failed"
    } else if saved.staged.is_some() {
        "staged"
    } else if saved.available.is_some() {
        "available"
    } else {
        "up_to_date"
    };
    let metadata = |r: &Release| {
        json!({
            "version": r.metadata.version, "build_id": r.metadata.build_id, "published_at": r.metadata.published_at,
        })
    };
    Json(json!({
        "version": BUILD.version, "build_id": BUILD.build_id, "boot_id": update.boot_id.to_string(),
        "status": status, "configured": matches!(update.feed, Ok(Some(_))),
        "available": saved.available.as_ref().map(metadata), "staged": saved.staged.as_ref().map(metadata),
        "deferred": saved.deferred, "busy": busy.busy, "busy_sessions": busy.sessions, "busyTerminals": busy.busy_terminals,
        "last_error": parent_lost.then_some("Service parent lost.").or(saved.error.as_deref()).or_else(|| update.feed.as_ref().err().map(String::as_str)),
        "recovery": parent_lost.then_some("Restart Deck manually before updating.").or(saved.recovery.as_deref()).or_else(|| update.feed.is_err().then_some("Review the signed update feed configuration and restart Deck.")),
    })).into_response()
}

fn action(app: &App, run: impl FnOnce(&Arc<Update>) -> Result<(), String>) -> Response {
    if let Some(response) = crate::web_identity::effect_denied() {
        return response;
    }
    let update = match unavailable(app) {
        Ok(update) => update,
        Err(resp) => return resp,
    };
    match run(update) {
        Ok(()) => (StatusCode::ACCEPTED, Json(json!({ "accepted": true }))).into_response(),
        Err(error) => problem(StatusCode::CONFLICT, "update_action", error),
    }
}

pub(crate) async fn check(State(app): State<App>) -> Response {
    action(&app, Update::start_check)
}
pub(crate) async fn stage(State(app): State<App>) -> Response {
    action(&app, Update::start_stage)
}
pub(crate) async fn defer(State(app): State<App>) -> Response {
    action(&app, |update| update.defer())
}

#[derive(serde::Deserialize)]
pub(crate) struct Activate {
    #[serde(default)]
    force: bool,
}

pub(crate) async fn activate(State(app): State<App>, axum::extract::Query(activation): axum::extract::Query<Activate>) -> Response {
    let update = match unavailable(&app) {
        Ok(update) => update,
        Err(resp) => return resp,
    };
    let (release, mut candidate) = match update.activation_plan() {
        Ok(plan) => plan,
        Err(error) => return problem(StatusCode::CONFLICT, "update_candidate", error),
    };
    let verified = tokio::task::spawn_blocking(move || {
        release.verify_binary(&mut candidate)?;
        Ok::<_, String>((release, candidate))
    })
    .await;
    let (release, candidate) = match verified {
        Ok(Ok(plan)) => plan,
        Ok(Err(error)) => return problem(StatusCode::CONFLICT, "update_candidate", error),
        Err(_) => {
            return problem(
                StatusCode::SERVICE_UNAVAILABLE,
                "update_candidate",
                "Could not verify the staged binary.",
            );
        }
    };
    let Ok(_admission) = app.restart.admission.try_write() else {
        return busy_response(&app);
    };
    if let Some(response) = crate::web_identity::effect_denied() {
        return response;
    }
    let active = app.active.lock().unwrap();
    let store = app.store.lock().unwrap();
    let busy = match crate::application::inspect_work(&app, &store, &active, false) {
        Ok(busy) => busy,
        Err(error) => return problem(StatusCode::SERVICE_UNAVAILABLE, "update_status", error),
    };
    if app
        .restart
        .parent_lost
        .load(std::sync::atomic::Ordering::Acquire)
    {
        return problem(
            StatusCode::CONFLICT,
            "parent_lost",
            "Service parent lost. Restart Deck manually before updating.",
        );
    }
    if busy.busy {
        return blocked(busy.sessions);
    }
    if let Some(response) = crate::application::terminal_restart_warning(&busy, activation.force) {
        return response;
    }
    if app
        .shutdown_requested
        .load(std::sync::atomic::Ordering::SeqCst)
    {
        return problem(
            StatusCode::CONFLICT,
            "shutting_down",
            "Deck is already shutting down.",
        );
    }
    let plan = match update.activating(release, candidate) {
        Ok(plan) => plan,
        Err(error) => return problem(StatusCode::SERVICE_UNAVAILABLE, "update_storage", error),
    };
    app.restart.request(&app, RestartPlan::Update(plan));
    (StatusCode::ACCEPTED, Json(json!({ "restarting": true }))).into_response()
}

fn busy_response(app: &App) -> Response {
    blocked(
        crate::application::work_status(app, false)
            .map(|status| status.sessions)
            .unwrap_or_default(),
    )
}

fn blocked(sessions: Vec<String>) -> Response {
    (
        StatusCode::CONFLICT,
        Json(json!({
            "api": deck2_shared::API,
            "code": "update_busy",
            "message": "Deck is working. Restart when the active work finishes.",
            "busy_sessions": sessions,
        })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;

    fn listed(tag: &str) -> serde_json::Value {
        json!({"tag_name":tag, "draft":false, "prerelease":false,
            "assets":[{"name":format!("deck_{tag}_darwin-arm64"), "browser_download_url":"https://invalid.example/evil"},
                {"name":"checksums.txt"},{"name":DARWIN_MANIFEST},{"name":format!("{DARWIN_MANIFEST}.sig")}]})
    }

    #[tokio::test]
    async fn discovery_requires_two_missing_files_and_authenticates_the_highest_tag() {
        use axum::{
            Router,
            http::{HeaderMap, Uri},
        };
        use openssl::{pkey::PKey, sign::Signer};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let key = PKey::generate_ed25519().unwrap();
        let mut feed = Feed::new(
            &format!("{origin}/latest/download/{DARWIN_MANIFEST}"),
            key.raw_public_key().unwrap().try_into().unwrap(),
        )
        .unwrap();
        let api = Url::parse(&format!("{origin}/api")).unwrap();
        let version = "2.1000000.0";
        let url = format!("{origin}/download/v{version}/deck_v{version}_darwin-arm64");
        let manifest = json!({"version":version,"target":BUILD.target,"channel":"stable",
            "url":url,"sha256":"f".repeat(64),"published_at":1,"min_compatible_schema":1,
            "build_id":uuid::Uuid::new_v4().to_string()});
        let signed = |value: &serde_json::Value| {
            let bytes = serde_json::to_vec(value).unwrap();
            let signature = Signer::new_without_digest(&key)
                .unwrap()
                .sign_oneshot_to_vec(&bytes)
                .unwrap();
            (bytes, signature)
        };
        let (bytes, sig) = signed(&manifest);
        let missing = (StatusCode::NOT_FOUND, Vec::new());
        type Responses = std::collections::HashMap<String, (StatusCode, Vec<u8>)>;
        let responses = Arc::new(Mutex::new(Responses::new()));
        let hits = Arc::new(Mutex::new(Vec::new()));
        let routes = responses.clone();
        let calls = hits.clone();
        let router = Router::new().fallback(move |uri: Uri, headers: HeaderMap| {
            let calls = calls.clone();
            let routes = routes.clone();
            async move {
                let path = uri.to_string();
                if path.starts_with("/api") {
                    assert_eq!(headers["user-agent"], "Deck-Updater");
                    assert_eq!(headers["accept"], "application/vnd.github+json");
                    calls.lock().unwrap().push(path.clone());
                }
                routes
                    .lock()
                    .unwrap()
                    .get(&path)
                    .cloned()
                    .unwrap_or((StatusCode::NOT_FOUND, Vec::new()))
            }
        });
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let set = |path: &str, response| {
            responses.lock().unwrap().insert(path.to_owned(), response);
        };
        let page = |n| format!("/api?per_page=100&page={n}");
        let ok = |data| (StatusCode::OK, data);
        let listing = |items| ok(serde_json::to_vec(&items).unwrap());
        set(&page(1), listing(Vec::<serde_json::Value>::new()));
        assert!(feed.check().await.is_err());
        feed.discovery = Some(api);
        let latest = feed.manifest.path();
        let signature = feed.signature.path();
        set(latest, ok(bytes.clone()));
        set(signature, ok(sig.clone()));
        assert_eq!(feed.check().await.unwrap().unwrap().metadata.url, url);
        let invalid = signed(&json!({"version": version}));
        for (m, s) in [
            (ok(invalid.0), ok(invalid.1)),
            (missing.clone(), ok(sig.clone())),
            (ok(bytes.clone()), missing.clone()),
            (ok(bytes.clone()), ok(vec![0; 64])),
            ((StatusCode::BAD_GATEWAY, vec![]), missing.clone()),
        ] {
            set(latest, m);
            set(signature, s);
            assert!(feed.check().await.is_err());
        }
        assert!(hits.lock().unwrap().is_empty());
        set(latest, missing.clone());
        set(signature, missing);
        assert!(feed.check().await.unwrap().is_none());
        for code in [StatusCode::FORBIDDEN, StatusCode::TOO_MANY_REQUESTS] {
            hits.lock().unwrap().clear();
            set(&page(1), (code, vec![]));
            assert!(feed.check().await.err().unwrap().contains(code.as_str()));
            assert_eq!(hits.lock().unwrap().len(), 1);
        }
        set(&page(1), ok(b"bad json".to_vec()));
        assert!(feed.check().await.is_err());
        hits.lock().unwrap().clear();
        for n in 1..=3 {
            set(&page(n), listing(vec![listed("v2.0.0"); 100]));
        }
        assert!(feed.check().await.is_err());
        assert_eq!(hits.lock().unwrap().len(), 3);
        set(&page(1), listing(vec![listed("v2.999999.0"); 100]));
        let mut candidates = vec![listed("v2.1000000.0"), listed("v2.01000001.0")];
        for field in ["draft", "prerelease", "assets"] {
            let mut excluded = listed("v2.1000002.0");
            excluded[field] = if field == "assets" {
                json!([])
            } else {
                json!(true)
            };
            candidates.push(excluded);
        }
        set(&page(2), listing(candidates));
        let selected = format!("/download/v{version}/{DARWIN_MANIFEST}");
        let detached = format!("{selected}.sig");
        set(&selected, ok(bytes));
        set(&detached, ok(sig));
        assert_eq!(feed.check().await.unwrap().unwrap().metadata.url, url);
        set(&detached, ok(vec![0; 64]));
        assert!(feed.check().await.is_err());
        for (field, value) in [
            ("version", "2.999999.0"),
            ("url", "https://invalid.example/evil"),
        ] {
            let mut wrong = manifest.clone();
            wrong[field] = json!(value);
            let (bytes, sig) = signed(&wrong);
            set(&selected, ok(bytes));
            set(&detached, ok(sig));
            assert!(feed.check().await.is_err());
        }
    }

    #[test]
    fn only_standalone_without_overrides_gets_official_trust() {
        assert!(Feed::resolve(false, None, None).unwrap().is_none());
        let feed = Feed::resolve(true, None, None).unwrap().unwrap();
        assert_eq!(
            feed.manifest.as_str(),
            format!(
                "https://github.com/kevin15011/deck/releases/latest/download/deck-update-{}.json",
                crate::platform::release_target()
            )
        );
        assert_eq!(feed.discovery.is_some(), BUILD.target == DARWIN);
        let explicit = Feed::resolve(
            true,
            Some(OFFICIAL_PUBLIC_KEY),
            Some(feed.manifest.as_str()),
        )
        .unwrap()
        .unwrap();
        assert!(explicit.discovery.is_none());
        let embedded = Feed::resolve(false, Some(OFFICIAL_PUBLIC_KEY), None)
            .unwrap()
            .unwrap();
        assert!(embedded.discovery.is_none());
        let url = "https://example.org/manifest";
        assert!(Feed::resolve(true, None, Some(url)).unwrap().is_none());
        let key = "ab".repeat(32);
        let custom = Feed::resolve(false, Some(&key), Some(url))
            .unwrap()
            .unwrap();
        assert_eq!(custom.manifest.as_str(), url);
        assert_eq!(custom.key, [0xab; 32]);
        let override_key = Feed::resolve(true, Some(&key), None).unwrap().unwrap();
        assert_eq!(override_key.manifest, feed.manifest);
        assert_eq!(override_key.key, custom.key);
        assert_ne!(feed.key, custom.key);
    }

    #[test]
    fn runtime_settings_override_build_settings_and_invalid_values_fail_closed() {
        let build = Some("build");
        assert_eq!(setting(None, build).unwrap().as_deref(), build);
        for value in ["runtime", ""] {
            assert_eq!(
                setting(Some(value.into()), build).unwrap().as_deref(),
                Some(value)
            );
        }
        assert!(setting(Some(std::ffi::OsString::from_vec(vec![255])), build).is_err());
        for key in ["", "bad", &"xx".repeat(32)] {
            assert!(Feed::resolve(true, Some(key), None).is_err());
        }
        for url in [
            "",
            "bad",
            "http://example.org",
            "https://example.org/\n",
            "https:////example.org/manifest",
        ] {
            assert!(Feed::resolve(true, Some(OFFICIAL_PUBLIC_KEY), Some(url)).is_err());
        }
    }
}
