use std::{
    fs,
    io::Read,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Host(Child);
impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn mode(path: &Path, permissions: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(permissions)).unwrap();
}

// A real serve process must initialize and answer even when the Deck 1 lock
// and config cannot be read. Its own state is the only persistence destination.
#[tokio::test]
async fn serve_is_standalone_for_all_deck1_root_states() {
    for legacy in ["absent", "unreadable", "malformed", "development", "installed"] {
        let development = legacy == "development";
        let installed = legacy == "installed";
        let fixture = tempfile::tempdir().unwrap();
        let home = fixture.path();
        let config = home.join("config");
        let state = home.join("state");
        let project = home.join("project");
        let deck1 = state.join("deck");
        let deck1_config = config.join("deck");
        let deck2 = state.join(if development { "dev" } else { "deck2" });
        fs::create_dir(&project).unwrap();
        fs::create_dir(&state).unwrap();
        fs::create_dir(&config).unwrap();
        fs::create_dir(project.join(".deck")).unwrap();
        fs::write(
            project.join(".deck/config.json"),
            b"malformed legacy project configuration",
        )
        .unwrap();
        if legacy != "absent" {
            fs::create_dir_all(deck1.join("daemon")).unwrap();
            fs::create_dir(&deck1_config).unwrap();
            mode(&deck1, 0o700);
            mode(&deck1_config, 0o700);
            fs::write(deck1.join("daemon/daemon.lock"), b"malformed lock").unwrap();
            fs::write(deck1_config.join("config.json"), b"malformed config").unwrap();
            fs::create_dir(deck1.join("dictation")).unwrap();
            mode(&deck1.join("dictation"), 0o700);
            fs::write(deck1.join("dictation/settings.json"), b"malformed settings").unwrap();
            mode(&deck1_config.join("config.json"), 0o600);
        }
        if legacy == "unreadable" {
            mode(&deck1, 0);
            mode(&deck1_config, 0);
        }

        let mut command = Command::new(env!("CARGO_BIN_EXE_deck"));
        command.env("DECK_UPDATE_DISABLED", "1");
        // Identical executable override everywhere. Only the explicit launch reads it.
        let tools = tempfile::tempdir_in("/tmp").unwrap();
        let fake = tools.path().join("forge");
        fs::write(&fake, include_bytes!("fake_forge.py")).unwrap();
        mode(&fake, 0o700);
        command.env("DECK_FORGE_BIN", fake);
        let forge = state.join(if development { "forge" } else { "deck-forge" });
        let data = home.join("data");
        if development || installed {
            fs::create_dir(&forge).unwrap();
            mode(&forge, 0o700);
            fs::write(forge.join("mode"), "status").unwrap();
        }
        if installed {
            let binary = data.join("deck-forge/deck-forge");
            fs::create_dir_all(binary.parent().unwrap()).unwrap();
            fs::write(&binary, include_bytes!("fake_forge.py")).unwrap();
            mode(&binary, 0o700);
        }
        if development {
            command.arg("serve").arg("--state-dir").arg(&deck2)
                .arg("--forge-dev-state-dir").arg(&forge);
        } else {
            command.arg("serve");
        }
        command
            .args(["--foreground", "--no-open", "--project"])
            .arg(&project)
            .arg("--codex")
            .arg(home.join("missing-codex"))
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", &config)
            .env("XDG_STATE_HOME", &state)
            .env("XDG_DATA_HOME", &data)
            .env("CODEX_HOME", home.join("codex"))
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if legacy == "malformed" {
            command
                .arg("--history-root")
                .arg(&deck1)
                .arg("--no-history");
        }
        let mut host = Host(command.spawn().unwrap());
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if deck2.join("notifications/push.json").is_file() {
                break;
            }
            assert!(
                host.0.try_wait().unwrap().is_none(),
                "serve exited with {legacy} Deck 1 state"
            );
            assert!(
                Instant::now() < deadline,
                "serve did not initialize notifications with {legacy} Deck 1 state"
            );
            thread::sleep(Duration::from_millis(20));
        }
        let web = |command: &str| {
            let output = Command::new(env!("CARGO_BIN_EXE_deck"))
                .args(["web", "--state-dir"])
                .arg(&deck2)
                .arg(command)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "web {command} failed with {legacy} Deck 1 state"
            );
            serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
        };
        assert_eq!(web("devices")["devices"], serde_json::json!([]));
        let pair = web("pair");
        let pairing_url = reqwest::Url::parse(pair["url"].as_str().unwrap()).unwrap();
        let origin = pairing_url.origin().ascii_serialization();
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let response = client
            .post(format!("{origin}/pair"))
            .header("origin", &origin)
            .json(&serde_json::json!({"code":pair["code"],"name":"Fixture"}))
            .send()
            .await
            .unwrap();
        assert!(
            response.status().is_success(),
            "pairing failed with {legacy} Deck 1 state"
        );
        let cookie = response.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let trusted = client.post(format!("{origin}/api/project/trust"))
            .header("origin", &origin)
            .header("cookie", &cookie)
            .json(&serde_json::json!({"api":deck2_shared::API,
                "project":project.canonicalize().unwrap(),"trusted":true}))
            .send().await.unwrap();
        assert!(trusted.status().is_success());
        for endpoint in ["/api/forge/status", "/api/push", "/api/dictation"] {
            let response = client
                .get(format!("{origin}{endpoint}"))
                .header("cookie", &cookie)
                .send()
                .await
                .unwrap();
            assert!(
                response.status().is_success(),
                "{endpoint} failed with {legacy} Deck 1 state"
            );
            if endpoint == "/api/forge/status" {
                let summary: serde_json::Value = response.json().await.unwrap();
                if development || installed {
                    assert_eq!(summary["status"], "ok");
                    assert_eq!(summary["page"]["items"][0]["id"], "w");
                } else {
                    assert_eq!(summary["status"], "unavailable");
                    assert!(!forge.exists());
                }
            } else if endpoint == "/api/dictation" {
                let summary: serde_json::Value =
                    serde_json::from_slice(&response.bytes().await.unwrap()).unwrap();
                assert_eq!(summary["enabled"], false);
                assert_eq!(summary["available"], false);
                assert_eq!(summary["state"], "disabled");
            }
        }
        assert!(!deck2.join("original-history.db").exists());
        let stop = Command::new(env!("CARGO_BIN_EXE_deck"))
            .args(["stop", "--state-dir"])
            .arg(&deck2)
            .status()
            .unwrap();
        assert!(stop.success());
        let deadline = Instant::now() + Duration::from_secs(10);
        while host.0.try_wait().unwrap().is_none() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(host.0.try_wait().unwrap().is_some_and(|s| s.success()));
        if legacy == "malformed" || development || installed {
            let mut log = String::new();
            host.0
                .stderr
                .take()
                .unwrap()
                .read_to_string(&mut log)
                .unwrap();
            assert!(!log.contains("forge-secret:"));
            if legacy == "malformed" {
                assert!(log.contains("explicit Deck 1 migration"));
            }
        }
        if legacy == "absent" {
            assert!(!deck1.exists());
            assert!(!deck1_config.exists());
        } else {
            if legacy == "unreadable" {
                mode(&deck1, 0o700);
                mode(&deck1_config, 0o700);
            }
            assert_eq!(
                fs::read(deck1.join("daemon/daemon.lock")).unwrap(),
                b"malformed lock"
            );
            assert_eq!(
                fs::read(deck1_config.join("config.json")).unwrap(),
                b"malformed config"
            );
        }
    }
}

// The real CLI must keep startup work behind the private supervisor commit.
// SessionV1 work is pumpable even when the legacy queue is paused.
#[test]
fn activation_holds_queued_dispatch_until_the_current_boot_commits() {
    use deck2::Store;
    use deck2_shared::{API, Phase, ScopedSubmit, SessionCommand};
    use serde_json::{Value, json};
    use std::{
        io::{BufRead, BufReader, Write},
        os::{fd::OwnedFd, unix::net::UnixStream},
    };

    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let state = root.join("state");
    let project = root.join("project");
    let native = root.join("codex");
    fs::create_dir(&state).unwrap();
    mode(&state, 0o700);
    fs::create_dir_all(project.join(".deck2")).unwrap();
    fs::write(
        project.join(".deck2/config.json"),
        br#"{"capabilities":{"codebase-memory":{"enabled":false}}}"#,
    )
    .unwrap();
    fs::write(&native, include_bytes!("fake_session_native.py")).unwrap();
    mode(&native, 0o700);
    fs::write(root.join("startup-fixture"), "").unwrap();
    let db = state.join("state.db");
    let store = Store::open(&db, project.to_str().unwrap()).unwrap();
    let app = deck2::server::App::new(
        store,
        "127.0.0.1:0".into(),
        native.clone(),
        None,
        "fixture".into(),
        "fixture".into(),
    );
    let session: SessionCommand = serde_json::from_value(json!({
        "api": API, "id": "activation-fixture", "title": "Activation fixture",
        "members": {"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"}}
    }))
    .unwrap();
    let submit: ScopedSubmit = serde_json::from_value(json!({
        "api": API, "id": "queued-activation", "session": session.id, "prompt": "Activation fixture",
        "mode": "session_v1", "queue": true,
    })).unwrap();
    {
        let mut store = app.store.lock().unwrap();
        store.create_session(&session).unwrap();
        assert_eq!(store.admit(&submit).unwrap().phase, Phase::Queued);
    }
    drop(app);

    let read_phase = || -> String {
        let conn =
            rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        conn.query_row(
            "SELECT json_extract(body,'$.phase') FROM receipts WHERE id=?1",
            [&submit.id],
            |row| row.get(0),
        )
        .unwrap()
    };

    let target = root.join("candidate");
    fs::copy(env!("CARGO_BIN_EXE_deck"), &target).unwrap();
    let challenge = uuid::Uuid::new_v4().to_string();
    let start = |supervised: bool| {
        let (mut parent, child) = UnixStream::pair().unwrap();
        parent
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        let mut command = Command::new(&target);
        command.env("DECK_UPDATE_DISABLED", "1");
        if supervised {
            command.args(["serve", "--activation-stdio", "--update-activation"]);
        } else {
            command.args(["serve", "--activation-stdio"]);
        }
        let host = Host(
            command
                .args(["--foreground", "--no-open", "--state-dir"])
                .arg(&state)
                .arg("--codex")
                .arg(&native)
                .env("HOME", root)
                .env("XDG_DATA_HOME", root)
                .env("CODEX_HOME", root.join("codex-home"))
                .stdin(Stdio::from(OwnedFd::from(child)))
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        );
        writeln!(parent, "{challenge}").unwrap();
        if supervised {
            writeln!(parent, "{}", "ab".repeat(32)).unwrap();
        }
        let mut ready = String::new();
        BufReader::new(&parent).read_line(&mut ready).unwrap();
        let ready: Value = serde_json::from_str(&ready).expect("private candidate readiness");
        assert_eq!(ready["challenge"], challenge);
        assert_eq!(
            ready["state_dir"],
            fs::canonicalize(&state).unwrap().to_str().unwrap()
        );
        assert_eq!(ready["schema"], deck2::STATE_SCHEMA);
        for key in ["queue_ready", "embedded_ui", "embedded_bridge"] {
            assert_eq!(ready[key], true);
        }
        let info = Command::new(env!("CARGO_BIN_EXE_deck"))
            .arg("build-info")
            .output()
            .unwrap();
        assert!(info.status.success());
        let build: Value = serde_json::from_slice(&info.stdout).unwrap();
        for key in ["build_id", "version", "target", "git_sha"] {
            assert_eq!(ready[key], build[key]);
        }
        assert!(uuid::Uuid::parse_str(ready["boot_id"].as_str().unwrap()).is_ok());
        assert!(!state.join("launcher.json").exists());
        assert!(!root.join("startup-wire").exists());
        assert_eq!(read_phase(), "queued");
        (host, parent, ready)
    };
    let commit = |channel: &mut UnixStream, ready: &Value| {
        let commit = json!({
            "challenge": ready["challenge"], "boot_id": ready["boot_id"],
            "build_id": ready["build_id"], "state_dir": ready["state_dir"],
        });
        writeln!(channel, "{commit}").unwrap();
    };

    let (mut disconnected, channel, first) = start(false);
    drop(channel);
    assert!(!disconnected.0.wait().unwrap().success());

    let (mut stale, mut channel, second) = start(false);
    assert_ne!(first["boot_id"], second["boot_id"]);
    commit(&mut channel, &first);
    assert!(!stale.0.wait().unwrap().success());

    let (mut active, mut channel, ready) = start(true);
    let commit = json!({
        "activation_protocol":1,
        "challenge": ready["challenge"], "boot_id": ready["boot_id"],
        "build_id": ready["build_id"], "state_dir": ready["state_dir"],
    });
    writeln!(channel, "{commit}").unwrap();
    let mut ack = String::new();
    BufReader::new(&channel).read_line(&mut ack).unwrap();
    assert_eq!(ack, "ready\n");
    assert_eq!(read_phase(), "queued");
    let probes = fs::read_to_string(root.join("startup-wire")).unwrap_or_default();
    assert!(probes.lines().all(|line| {
        let event: Value = serde_json::from_str(line).unwrap();
        event["method"] == "spawn" && event["version"] == true
    }));
    use std::os::unix::fs::MetadataExt;
    let target = fs::canonicalize(target).unwrap();
    let previous = root.join(format!(".deck-previous-{challenge}"));
    fs::write(&previous, b"previous").unwrap();
    let previous = fs::metadata(previous).unwrap();
    let binary = fs::metadata(&target).unwrap();
    let journal = state.join("activation.json");
    fs::write(
        &journal,
        json!({
            "version":1,"id":challenge,"phase":"Intent","target":target,
            "previous":[previous.dev(),previous.ino()],"candidate":[binary.dev(),binary.ino()]
        })
        .to_string(),
    )
    .unwrap();
    fs::write(root.join(".deck-activation.json"),json!({"id":challenge,"state":fs::canonicalize(&state).unwrap()}).to_string()).unwrap();
    writeln!(channel, "go").unwrap();
    let mut receipt = String::new();
    BufReader::new(&channel).read_line(&mut receipt).unwrap();
    assert_eq!(receipt, "ack\n");
    let tx: Value = serde_json::from_slice(&fs::read(journal).unwrap()).unwrap();
    assert_eq!(tx["id"], challenge);
    assert_eq!(tx["phase"], "Ack");
    let deadline = Instant::now() + Duration::from_secs(15);
    while read_phase() != "completed" {
        assert!(
            active.0.try_wait().unwrap().is_none(),
            "candidate exited after commit"
        );
        assert!(
            Instant::now() < deadline,
            "queued message did not complete after commit"
        );
        thread::sleep(Duration::from_millis(25));
    }
    let log = fs::read_to_string(root.join("startup-wire")).unwrap();
    assert_eq!(
        log.lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|entry| entry["method"] == "turn/start")
            .count(),
        1
    );
    assert!(state.join("launcher.json").exists());
    assert!(
        Command::new(env!("CARGO_BIN_EXE_deck"))
            .arg("stop")
            .arg("--state-dir")
            .arg(&state)
            .status()
            .unwrap()
            .success()
    );
    assert!(active.0.wait().unwrap().success());
}
