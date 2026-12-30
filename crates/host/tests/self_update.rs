use axum::{Router, extract::State, routing::get};
use deck2::platform;
use deck2::updater::{BUILD, ReleaseManifest, ReleasePolicy, verify_release};
use openssl::{pkey::PKey, sign::Signer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Default)]
struct Artifacts {
    manifest: Vec<u8>,
    signature: Vec<u8>,
    binary: Vec<u8>,
}

#[test]
fn release_packaging_matches_the_updater_contract() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let tag = format!("v{}", BUILD.version);
    let asset_name = format!("deck_{tag}_{}", platform::catalog_key());
    let target = platform::release_target();
    let asset = path.join(&asset_name);
    fs::write(&asset, b"release binary").unwrap();
    let info = Command::new(env!("CARGO_BIN_EXE_deck"))
        .arg("build-info")
        .output()
        .unwrap();
    assert!(info.status.success());
    let info_path = path.join("build-info.json");
    fs::write(&info_path, &info.stdout).unwrap();
    let commit = serde_json::from_slice::<Value>(&info.stdout).unwrap();
    let commit = commit["git_sha"].as_str().unwrap();
    let key = PKey::generate_ed25519().unwrap();
    let public: [u8; 32] = key.raw_public_key().unwrap().try_into().unwrap();
    let public_hex = public
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let script = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../scripts/release-manifest.py"
    );
    let package = |publisher: &str| {
        Command::new("python3")
            .arg(script)
            .args(["package", "--target", target, &tag, commit])
            .arg(&info_path)
            .arg(path)
            .env(
                "DECK_RELEASE_SIGNING_KEY",
                String::from_utf8(key.private_key_to_pem_pkcs8().unwrap()).unwrap(),
            )
            .env("DECK_UPDATE_PUBLIC_KEY", publisher)
            .output()
            .unwrap()
    };
    let manifest_path = path.join(format!("deck-update-{target}.json"));
    assert!(!package(&"00".repeat(32)).status.success());
    assert!(!manifest_path.exists());
    let result = package(&public_hex);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );

    let manifest = fs::read(&manifest_path).unwrap();
    let signature: [u8; 64] = fs::read(manifest_path.with_extension("json.sig"))
        .unwrap()
        .try_into()
        .unwrap();
    let release = verify_release(
        &manifest,
        &signature,
        &public,
        &ReleasePolicy {
            running_version: &semver::Version::parse("2.0.0-rc.1").unwrap(),
            channel: "stable",
            target,
            state_schema: deck2::STATE_SCHEMA,
            earliest_publication: 1,
            latest_publication: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs(),
        },
    )
    .unwrap();
    let release_manifest = release.manifest();
    assert_eq!(release_manifest.build_id, BUILD.build_id);
    assert_eq!(
        release_manifest.url,
        format!("https://github.com/kevin15011/deck/releases/download/{tag}/{asset_name}")
    );
    let result = Command::new("python3")
        .arg(script)
        .args(["checksums", "--target", target, &tag])
        .arg(path)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        fs::read_to_string(path.join("checksums.txt")).unwrap(),
        format!("{}  {asset_name}\n", release_manifest.sha256)
    );
    release
        .verify_binary(&mut fs::File::open(&asset).unwrap())
        .unwrap();
}

struct Fixture {
    host: Child,
    _root: tempfile::TempDir,
    state: PathBuf,
    executable: PathBuf,
    client: reqwest::Client,
    origin: String,
    cookie: String,
    previous_inode: u64,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.host.kill();
        let _ = self.host.wait();
    }
}

impl Fixture {
    async fn start(key: &[u8], feed: &str) -> Self {
        Self::start_with_codex(key, feed, None).await
    }

    async fn start_with_codex(key: &[u8], feed: &str, mode: Option<&str>) -> Self {
        Self::launch(mode, |command| {
            command.env("DECK_UPDATE_FEED_URL", feed).env(
                "DECK_UPDATE_PUBLIC_KEY",
                key.iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>(),
            );
        })
        .await
    }

    async fn launch(mode: Option<&str>, configure: impl FnOnce(&mut Command)) -> Self {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let root = tempfile::tempdir().unwrap();
        let executable = root.path().join("deck");
        // The host canonicalizes state paths. On macOS /tmp is a symlink.
        let state = root.path().canonicalize().unwrap().join("s");
        fs::copy(env!("CARGO_BIN_EXE_deck"), &executable).unwrap();
        let previous_inode = fs::metadata(&executable).unwrap().ino();
        let codex = root.path().join("codex");
        if let Some(mode) = mode {
            fs::write(&codex, include_str!("fake_native.py")).unwrap();
            fs::set_permissions(&codex, fs::Permissions::from_mode(0o700)).unwrap();
            fs::write(root.path().join("mode"), mode).unwrap();
        }
        let mut command = Command::new(&executable);
        command
            .args(["serve", "--foreground", "--no-open", "--state-dir"])
            .arg(&state)
            .arg("--codex")
            .arg(codex);
        if mode.is_some() {
            let project = root.path().join("project");
            fs::create_dir(&project).unwrap();
            command.arg("--project").arg(project);
        }
        command
            .env_remove("DECK_UPDATE_DISABLED")
            .env_remove("DECK_UPDATE_PUBLIC_KEY")
            .env_remove("DECK_UPDATE_FEED_URL")
            .env("NO_PROXY", "127.0.0.1,localhost")
            .env_remove("no_proxy");
        configure(&mut command);
        let mut host = spawn_retrying_etxtbsy(
            command
                .env("HOME", root.path())
                .env("XDG_DATA_HOME", root.path())
                .stdout(Stdio::null()),
        );
        let deadline = Instant::now() + Duration::from_secs(15);
        let link = loop {
            assert!(Instant::now() < deadline, "Deck did not start");
            assert!(
                host.try_wait().unwrap().is_none(),
                "Deck exited during startup"
            );
            if state.join("launcher.json").exists() {
                let open = output_retrying_etxtbsy(
                    Command::new(&executable)
                        .args(["open", "--print-url", "--state-dir"])
                        .arg(&state),
                );
                if open.status.success() {
                    break reqwest::Url::parse(std::str::from_utf8(&open.stdout).unwrap().trim())
                        .unwrap();
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        };
        let origin = link.origin().ascii_serialization();
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let auth = client
            .post(format!("{origin}/auth"))
            .header("origin", &origin)
            .header("content-type", "text/plain")
            .body(link.fragment().unwrap().to_owned())
            .send()
            .await
            .unwrap();
        assert!(
            auth.status().is_success(),
            "private launch capability rejected"
        );
        let cookie = auth.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .into();
        Self {
            host,
            _root: root,
            state,
            executable,
            client,
            origin,
            cookie,
            previous_inode,
        }
    }

    async fn request(
        &self,
        action: Option<&str>,
        authenticated: bool,
    ) -> Result<reqwest::Response, reqwest::Error> {
        let builder = match action {
            Some(action) => self
                .client
                .post(format!("{}/api/update/{action}", self.origin))
                .header("origin", &self.origin)
                .json(&json!({})),
            None => self.client.get(format!("{}/api/update", self.origin)),
        };
        let builder = if authenticated {
            builder.header("cookie", &self.cookie)
        } else {
            builder
        };
        builder.send().await
    }

    async fn act(&self, action: &str) {
        let response = self.request(Some(action), true).await.unwrap();
        assert_eq!(
            response.status(),
            202,
            "{action} failed: {}",
            response.text().await.unwrap()
        );
    }

    async fn wait(&self, condition: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Ok(response) = self.request(None, true).await
                && response.status().is_success()
            {
                let value: Value = response.json().await.unwrap();
                if condition(&value) {
                    return value;
                }
            }
            assert!(
                Instant::now() < deadline,
                "Expected update state was not observed"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    async fn ordinary_restart(&self, prior_boot: &Value) {
        let url = format!("{}/api/application/restart", self.origin);
        let status: Value = self
            .client
            .get(&url)
            .header("cookie", &self.cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let result = self
            .client
            .post(url)
            .header("origin", &self.origin)
            .header("cookie", &self.cookie)
            .json(&json!({ "api": deck2_shared::API, "generation": status["generation"] }))
            .send()
            .await
            .unwrap();
        assert_eq!(
            result.status(),
            202,
            "ordinary restart: {}",
            result.text().await.unwrap()
        );
        self.wait(|value| value["boot_id"] != *prior_boot).await;
    }
}

// Protects in-place exec restarts. An old lifeline must not accumulate as
// a zombie under the surviving host PID once the next boot is serving.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn restart_reaps_previous_lifeline() {
    let deck = Fixture::launch(None, |_| {}).await;
    let parent = deck.host.id().to_string();
    for _ in 0..2 {
        let before = deck.wait(|_| true).await;
        deck.ordinary_restart(&before["boot_id"]).await;
        let output = Command::new("/bin/ps").args(["-A", "-o", "ppid=,state="]).output().unwrap();
        assert!(output.status.success());
        assert!(!String::from_utf8(output.stdout).unwrap().lines().any(|line| {
            let mut fields = line.split_whitespace();
            fields.next() == Some(parent.as_str()) && fields.next().is_some_and(|s| s.starts_with('Z'))
        }), "the restarted fixture host retained a dead child");
    }
}

#[tokio::test]
async fn standalone_source_build_checks_official_feed_at_startup() {
    use tokio::io::{AsyncBufReadExt, BufReader};
    if option_env!("DECK_UPDATE_PUBLIC_KEY").is_some()
        || option_env!("DECK_UPDATE_FEED_URL").is_some()
    {
        return; // This build has explicit configuration.
    }
    let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", proxy.local_addr().unwrap());
    let deck = Fixture::launch(None, |command| {
        command.env("HTTPS_PROXY", &url).env("https_proxy", &url);
    })
    .await;
    let status = deck.wait(|_| true).await;
    assert_eq!(status["configured"], true);
    tokio::time::timeout(Duration::from_secs(5), async {
        let (socket, _) = proxy.accept().await.unwrap();
        let mut line = String::new();
        BufReader::new(socket).read_line(&mut line).await.unwrap();
        assert!(line.starts_with("CONNECT github.com:443 "));
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn disabled_host_never_contacts_feed_on_startup_or_manual_check() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let feed = format!("http://{}/manifest", listener.local_addr().unwrap());
    let deck = Fixture::launch(None, |command| {
        command
            .env("DECK_UPDATE_DISABLED", "1")
            .env("DECK_UPDATE_PUBLIC_KEY", "ab".repeat(32))
            .env("DECK_UPDATE_FEED_URL", feed);
    })
    .await;
    assert_eq!(deck.wait(|_| true).await["configured"], false);
    assert_eq!(
        deck.request(Some("check"), true).await.unwrap().status(),
        409
    );
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[tokio::test]
async fn explicit_missing_metadata_stays_a_check_error() {
    let (origin, _) = release_server().await;
    let deck = Fixture::start(&[0xab; 32], &format!("{origin}/missing")).await;
    let status = deck.wait(|value| value["status"] == "failed").await;
    assert!(status["last_error"].as_str().unwrap().contains("404"));
    assert!(status["available"].is_null());
}

async fn release_server() -> (String, Arc<Mutex<Artifacts>>) {
    type FixtureState = State<Arc<Mutex<Artifacts>>>;
    let router = Router::new()
        .route(
            "/manifest",
            get(|State(a): FixtureState| async move { a.lock().unwrap().manifest.clone() }),
        )
        .route(
            "/manifest.sig",
            get(|State(a): FixtureState| async move { a.lock().unwrap().signature.clone() }),
        )
        .route(
            "/deck",
            get(|State(a): FixtureState| async move { a.lock().unwrap().binary.clone() }),
        );
    let a = Arc::new(Mutex::new(Artifacts::default()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let router = router.with_state(a.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (origin, a)
}

fn signed(
    origin: &str,
    binary: Vec<u8>,
    build_id: &str,
    version: &str,
    key: &PKey<openssl::pkey::Private>,
) -> Artifacts {
    let manifest = serde_json::to_vec(&ReleaseManifest {
        version: version.into(),
        build_id: build_id.into(),
        channel: "stable".into(),
        target: platform::release_target().into(),
        sha256: format!("{:x}", Sha256::digest(&binary)),
        url: format!("{origin}/deck"),
        min_compatible_schema: deck2::STATE_SCHEMA,
        published_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    })
    .unwrap();
    let signature = Signer::new_without_digest(key)
        .unwrap()
        .sign_oneshot_to_vec(&manifest)
        .unwrap();
    Artifacts {
        manifest,
        signature,
        binary,
    }
}

fn candidate(build: &str, version: &str, schema_revision: u32, behavior: &str) -> Vec<u8> {
    format!(
        r#"#!/usr/bin/python3
import json, pathlib, socket, sys, uuid
channel = socket.socket(fileno=0)
wire = channel.makefile("rw")
challenge, cookie = wire.readline().strip(), wire.readline().strip()
if {behavior:?} == "incomplete frame":
    wire.write("{{")
    wire.flush()
    sys.exit(0)
state = sys.argv[sys.argv.index("--state-dir") + 1]
identity = {build:?} if {behavior:?} != "bad readiness" else str(uuid.uuid4())
proof = dict(challenge=challenge, build_id=identity, boot_id=str(uuid.uuid4()),
    state_dir=state, version={version:?}, target={target:?}, schema={schema}, schema_revision={schema_revision},
    queue_ready=True, embedded_ui=True, embedded_bridge=True)
wire.write(("{{" if {behavior:?} == "malformed readiness" else json.dumps(proof)) + "\n")
wire.flush()
commit = json.loads(wire.readline())
assert commit == {{k: proof[k] for k in ("challenge", "build_id", "boot_id", "state_dir")}}
assert len(cookie) == 64
wire.write("ready\n")
wire.flush()
assert wire.readline() == "go\n"
pathlib.Path(state, "candidate-committed").write_text(identity)
"#,
        target = platform::release_target(),
        schema = deck2::STATE_SCHEMA
    )
    .into_bytes()
}

fn no_backup(path: &Path) -> bool {
    path.parent().unwrap().read_dir().unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".deck-previous-")
    })
}

fn spawn_retrying_etxtbsy(command: &mut Command) -> Child {
    for _ in 0..20 {
        match command.spawn() {
            Ok(child) => return child,
            Err(err) if err.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(err) => panic!("failed to spawn command: {err}"),
        }
    }
    command.spawn().unwrap()
}

fn output_retrying_etxtbsy(command: &mut Command) -> std::process::Output {
    for _ in 0..20 {
        match command.output() {
            Ok(output) => return output,
            Err(err) if err.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(err) => panic!("failed to run command: {err}"),
        }
    }
    command.output().unwrap()
}

fn next_minor_version(offset: u64) -> String {
    let mut version = semver::Version::parse(env!("CARGO_PKG_VERSION")).unwrap();
    version.minor += offset;
    version.patch = 0;
    version.pre = semver::Prerelease::EMPTY;
    version.build = semver::BuildMetadata::EMPTY;
    version.to_string()
}

#[tokio::test]
async fn update_download_authenticity_checksum_and_durable_later() {
    use std::os::unix::fs::MetadataExt;
    let (origin, artifacts) = release_server().await;
    let key = PKey::generate_ed25519().unwrap();
    let build = uuid::Uuid::new_v4().to_string();
    let next_v1 = next_minor_version(1);
    let valid = signed(
        &origin,
        b"verified update fixture".to_vec(),
        &build,
        &next_v1,
        &key,
    );
    let mut invalid = valid.clone();
    invalid.signature[5] ^= 1;
    *artifacts.lock().unwrap() = invalid;
    let deck = Fixture::start(
        &key.raw_public_key().unwrap(),
        &format!("{origin}/manifest"),
    )
    .await;

    assert_eq!(deck.request(None, false).await.unwrap().status(), 403);
    for action in ["check", "stage", "defer", "activate"] {
        assert_eq!(
            deck.request(Some(action), false).await.unwrap().status(),
            403
        );
    }
    let failed = deck.wait(|status| status["status"] == "failed").await;
    assert!(failed["last_error"].as_str().unwrap().contains("signature"));
    assert!(failed["available"].is_null());

    let mut corrupt = valid.clone();
    corrupt.binary = b"different binary".to_vec();
    *artifacts.lock().unwrap() = corrupt;
    deck.act("check").await;
    deck.wait(|status| status["status"] == "available").await;
    deck.act("stage").await;
    let failed = deck.wait(|status| status["status"] == "failed").await;
    assert!(failed["last_error"].as_str().unwrap().contains("checksum"));
    assert!(failed["staged"].is_null());

    *artifacts.lock().unwrap() = valid.clone();
    deck.act("stage").await;
    let staged = deck.wait(|status| status["status"] == "staged").await;
    assert_eq!(staged["staged"]["build_id"], build);
    assert_eq!(
        fs::metadata(&deck.executable).unwrap().ino(),
        deck.previous_inode
    );
    assert_eq!(
        fs::read(deck.state.join("update").join(format!("candidate-{build}"))).unwrap(),
        valid.binary
    );
    deck.act("defer").await;
    deck.wait(|status| status["deferred"] == true).await;
    artifacts.lock().unwrap().signature[0] ^= 1;
    deck.act("check").await;
    let failed = deck.wait(|status| status["status"] == "failed").await;
    assert_eq!(failed["available"]["build_id"], build);
    assert_eq!(failed["deferred"], true);
    assert_eq!(failed["staged"]["build_id"], build);
    deck.ordinary_restart(&staged["boot_id"]).await;
    let after = deck.wait(|status| status["deferred"] == true).await;
    assert_eq!(after["staged"]["build_id"], build);
}

#[tokio::test]
async fn supervised_activation_refuses_busy_work_and_rolls_back_crashes_and_bad_readiness() {
    use futures_util::{SinkExt, StreamExt};
    use std::os::unix::fs::MetadataExt;
    use tokio_tungstenite::{
        client_async,
        tungstenite::{Message, client::IntoClientRequest},
    };

    let (origin, artifacts) = release_server().await;
    let key = PKey::generate_ed25519().unwrap();
    let build = uuid::Uuid::new_v4().to_string();
    let next_v1 = next_minor_version(1);
    *artifacts.lock().unwrap() = signed(
        &origin,
        b"#!/usr/bin/python3\nraise SystemExit(42)\n".to_vec(),
        &build,
        &next_v1,
        &key,
    );
    let mut deck = Fixture::start(
        &key.raw_public_key().unwrap(),
        &format!("{origin}/manifest"),
    )
    .await;
    deck.wait(|status| status["status"] == "available").await;
    deck.act("stage").await;
    let staged = deck.wait(|status| status["status"] == "staged").await;

    let connection = rusqlite::Connection::open(deck.state.join("state.db")).unwrap();
    // Exercise the durable active-work gate without dispatching a runner.
    connection
        .execute(
            "INSERT INTO receipts(id,body) VALUES('fixture',?1)",
            [json!({
                "id":"fixture", "phase":"running", "session":"busy-session",
            })
            .to_string()],
        )
        .unwrap();
    let blocked = deck.request(Some("activate"), true).await.unwrap();
    assert_eq!(blocked.status(), 409);
    let body: Value = blocked.json().await.unwrap();
    assert_eq!(body["busy_sessions"], json!(["busy-session"]));
    assert_eq!(
        fs::metadata(&deck.executable).unwrap().ino(),
        deck.previous_inode
    );
    connection
        .execute("DELETE FROM receipts WHERE id='fixture'", [])
        .unwrap();
    // Capture the current revision before shutdown. The protocol fixture should
    // not need a platform Python SQLite reader during the host handoff.
    let schema_revision: u32 = connection
        .query_row(
            "SELECT COALESCE((SELECT value FROM meta WHERE key='schema_revision'), '0')",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap()
        .parse()
        .unwrap();
    drop(connection);

    let config = deck
        .client
        .put(format!("{}/api/terminals/config", deck.origin))
        .header("origin", &deck.origin)
        .header("cookie", &deck.cookie)
        .json(&json!({"enabled": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(config.status(), 200);
    let terminal = deck
        .client
        .post(format!("{}/api/terminals", deck.origin))
        .header("origin", &deck.origin)
        .header("cookie", &deck.cookie)
        .json(&json!({"cwd": deck.state}))
        .send()
        .await
        .unwrap();
    assert_eq!(terminal.status(), 201);
    let terminal_id: Value = terminal.json().await.unwrap();
    let address = deck.origin.strip_prefix("http://").unwrap();
    let url = format!(
        "ws://{address}/api/terminals/{}/ws",
        terminal_id["id"].as_str().unwrap()
    );
    let mut request = url.into_client_request().unwrap();
    request
        .headers_mut()
        .insert("origin", deck.origin.parse().unwrap());
    request
        .headers_mut()
        .insert("cookie", deck.cookie.parse().unwrap());
    let tcp = tokio::net::TcpStream::connect(address).await.unwrap();
    let (mut ws, _) = client_async(request, tcp).await.unwrap();
    let first = tokio::time::timeout(Duration::from_secs(3), ws.next())
        .await
        .unwrap();
    assert!(matches!(first, Some(Ok(Message::Text(_)))));
    ws.send(Message::Binary(b"sleep 30\n".as_slice().into()))
        .await
        .unwrap();
    deck.wait(|status| status["busyTerminals"] == 1).await;
    let warning = deck.request(Some("activate"), true).await.unwrap();
    assert_eq!(warning.status(), 409);
    let warning: Value = warning.json().await.unwrap();
    assert_eq!(warning["code"], "terminals_busy");
    assert_eq!(warning["busyTerminals"], 1);
    deck.act("activate?force=true").await;
    let crash = deck
        .wait(|status| status["status"] == "failed" && status["boot_id"] != staged["boot_id"])
        .await;
    assert_eq!(crash["build_id"], BUILD.build_id);
    assert_eq!(crash["busyTerminals"], 0);
    let listed: Value = deck
        .client
        .get(format!("{}/api/terminals", deck.origin))
        .header("cookie", &deck.cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(listed["terminals"], json!([]));
    assert!(crash["recovery"].as_str().unwrap().contains("restored"));
    assert_eq!(
        fs::metadata(&deck.executable).unwrap().ino(),
        deck.previous_inode
    );
    assert!(no_backup(&deck.executable));

    let marker = deck.state.join("candidate-committed");
    let mut prior_boot = crash["boot_id"].clone();
    for (behavior, expected_error) in [
        (
            "incomplete frame",
            "Incomplete or oversized activation frame",
        ),
        ("malformed readiness", "malformed readiness"),
        ("bad readiness", "readiness did not match"),
    ] {
        let build = uuid::Uuid::new_v4().to_string();
        let version = next_minor_version(2);
        *artifacts.lock().unwrap() = signed(
            &origin,
            candidate(&build, &version, schema_revision, behavior),
            &build,
            &version,
            &key,
        );
        deck.act("check").await;
        deck.wait(|status| {
            status["available"]["build_id"] == build && status["status"] != "checking"
        })
        .await;
        deck.act("stage").await;
        deck.wait(|status| status["status"] == "staged" && status["staged"]["build_id"] == build)
            .await;
        deck.act("activate").await;
        let bad = deck
            .wait(|status| status["status"] == "failed" && status["boot_id"] != prior_boot)
            .await;
        assert_eq!(bad["build_id"], BUILD.build_id);
        assert!(
            bad["last_error"].as_str().unwrap().contains(expected_error),
            "{behavior}: {bad}"
        );
        assert!(bad["recovery"].as_str().unwrap().contains("restored"));
        assert_eq!(
            fs::metadata(&deck.executable).unwrap().ino(),
            deck.previous_inode
        );
        assert!(no_backup(&deck.executable));
        assert!(!marker.exists());
        prior_boot = bad["boot_id"].clone();
    }

    let build = uuid::Uuid::new_v4().to_string();
    let next_v3 = next_minor_version(3);
    let binary = candidate(&build, &next_v3, schema_revision, "ready");
    *artifacts.lock().unwrap() = signed(&origin, binary.clone(), &build, &next_v3, &key);
    deck.act("check").await;
    deck.wait(|status| status["available"]["build_id"] == build && status["status"] != "checking")
        .await;
    deck.act("stage").await;
    deck.wait(|status| status["status"] == "staged" && status["staged"]["build_id"] == build)
        .await;
    deck.act("activate").await;
    let exit = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let Some(exit) = deck.host.try_wait().unwrap() {
                break exit;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert!(exit.success());
    let deadline = Instant::now() + Duration::from_secs(3);
    while !marker.exists() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(fs::read_to_string(marker).unwrap(), build);
    assert_eq!(fs::read(&deck.executable).unwrap(), binary);
    assert_ne!(
        fs::metadata(&deck.executable).unwrap().ino(),
        deck.previous_inode,
        "activation must replace the running executable with a fresh inode"
    );
    assert!(no_backup(&deck.executable));
}

#[tokio::test]
async fn forced_restart_reaps_busy_native_work_and_dispatches_only_the_waiting_input() {
    let (feed, _) = release_server().await;
    let deck = Fixture::start_with_codex(&[0; 32], &feed, Some("force-stuck")).await;
    let get = |path: &str| {
        deck.client
            .get(format!("{}{path}", deck.origin))
            .header("cookie", &deck.cookie)
            .send()
    };
    let post = |path: &str, value: Value| {
        deck.client
            .post(format!("{}{path}", deck.origin))
            .header("origin", &deck.origin)
            .header("cookie", &deck.cookie)
            .json(&value)
            .send()
    };
    let workspace = "/api/workspace";
    let endpoint = "/api/application/restart";
    let api = deck2_shared::API;
    let w: Value = get(workspace).await.unwrap().json().await.unwrap();
    let session = &w["session"];
    let input = |id, queue| json!({"api":api,"id":id,"session":session,"prompt":"Owned restart fixture","queue":queue,"fresh":false});
    assert!(post("/api/commands", input("interrupted", false)).await.unwrap().status().is_success());
    let deadline = Instant::now() + Duration::from_secs(8);
    let (pid, original_attempt) = loop {
        let w: Value = get(workspace).await.unwrap().json().await.unwrap();
        let r = &w["receipts"][0];
        if r["phase"] == "running" && r["text"] == "Retained partial output" {
            break (
                r["native_pid"].as_i64().unwrap() as i32,
                r["attempt"].clone(),
            );
        }
        assert!(Instant::now() < deadline, "Native fixture never entered its busy turn: {r}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    let admitted = post("/api/commands", input("queued-input", true)).await.unwrap();
    assert!(admitted.status().is_success(), "Queue admission failed: {}", admitted.text().await.unwrap());
    assert!(post("/api/queue", json!({"api":api,"paused":false})).await.unwrap().status().is_success());
    let status: Value = get(endpoint).await.unwrap().json().await.unwrap();
    assert_eq!(status["busySessions"], 1);
    assert_eq!(status["busy"], true);
    let generation = &status["generation"];
    let normal = post(endpoint, json!({"api":api,"generation":generation})).await.unwrap();
    assert_eq!(normal.status(), 409);
    let problem: Value = normal.json().await.unwrap();
    assert_eq!(problem["code"], "restart_busy");
    assert_eq!(problem["busySessions"], 1);
    assert_eq!(post(endpoint, json!({"api":api,"generation":"stale","force":true})).await.unwrap().status(), 409);

    fs::write(deck._root.path().join("mode"), "complete").unwrap();
    let forced = post(endpoint, json!({"api":api,"generation":generation,"force":true})).await.unwrap();
    assert_eq!(forced.status(), 202, "{}", forced.text().await.unwrap());
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        if let Ok(response) = get(endpoint).await
            && response.status().is_success()
            && let Ok(status) = response.json::<Value>().await
            && status["generation"] != *generation
        {
            break;
        }
        assert!(Instant::now() < deadline, "Deck did not reopen with a new generation");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let w: Value = get(workspace).await.unwrap().json().await.unwrap();
    let receipts = w["receipts"].as_array().unwrap();
    let interrupted = receipts.iter().find(|r| r["id"] == "interrupted").unwrap();
    let queued = receipts.iter().find(|r| r["id"] == "queued-input").unwrap();
    assert_eq!(
        interrupted["phase"], "failed",
        "Interrupted receipt still owns the queue: {interrupted}"
    );
    assert_eq!(interrupted["text"], "Retained partial output");
    assert!(
        interrupted["detail"].as_str().unwrap().contains("uncertain"),
        "Interrupted outcome must remain uncertain: {interrupted}"
    );
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
    assert_eq!(queued["phase"], "queued");
    // The legacy queue is paused on every boot. Resuming the original queue
    // must deliver the waiting input once and leave the interrupted one alone.
    assert!(post("/api/queue", json!({"api":api,"paused":false})).await.unwrap().status().is_success());
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let w: Value = get(workspace).await.unwrap().json().await.unwrap();
        let receipts = w["receipts"].as_array().unwrap();
        let interrupted = receipts.iter().find(|r| r["id"] == "interrupted").unwrap();
        let queued = receipts.iter().find(|r| r["id"] == "queued-input").unwrap();
        assert_eq!(interrupted["phase"], "failed", "Interrupted receipt: {interrupted}");
        assert_eq!(interrupted["attempt"], original_attempt);
        assert_eq!(interrupted["text"], "Retained partial output");
        if queued["phase"] == "completed" { break; }
        assert!(Instant::now() < deadline, "Waiting input did not complete after restart: {queued}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(fs::read_to_string(deck._root.path().join("dispatches")).unwrap().lines().count(), 2);
}
