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
    for legacy in ["absent", "unreadable", "malformed"] {
        let fixture = tempfile::tempdir().unwrap();
        let home = fixture.path();
        let config = home.join("config");
        let state = home.join("state");
        let project = home.join("project");
        let deck1 = state.join("deck");
        let deck1_config = config.join("deck");
        let deck2 = state.join("deck2");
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

        let mut command = Command::new(env!("CARGO_BIN_EXE_deck2"));
        command
            .args(["serve", "--foreground", "--no-open", "--project"])
            .arg(&project)
            .arg("--codex")
            .arg(home.join("missing-codex"))
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", &config)
            .env("XDG_STATE_HOME", &state)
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
            let output = Command::new(env!("CARGO_BIN_EXE_deck2"))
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
        for endpoint in ["/api/push", "/api/dictation"] {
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
        }
        assert!(!deck2.join("original-history.db").exists());
        let stop = Command::new(env!("CARGO_BIN_EXE_deck2"))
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
        if legacy == "malformed" {
            let mut log = String::new();
            host.0
                .stderr
                .take()
                .unwrap()
                .read_to_string(&mut log)
                .unwrap();
            assert!(log.contains("explicit Deck 1 migration"));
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
