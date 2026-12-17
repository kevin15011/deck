use super::*;
use protocol::wav;
// Oracle: original WAV contract accepts only bounded mono PCM16 at 16kHz.
#[test]
fn wav_contract() {
    assert_eq!(parse_wav(&wav(4800)), Ok(300));
    assert_eq!(parse_wav(&wav(16000 * 300)), Ok(300000));
    assert!(parse_wav(&wav(4799)).is_err());
    assert!(parse_wav(&wav(16000 * 300 + 1)).is_err());
    let mut b = wav(4800);
    b[22] = 2;
    assert!(parse_wav(&b).is_err());
    let mut b = wav(4800);
    b.push(0);
    assert!(parse_wav(&b).is_err());
}
use axum::{
    body::{Body, to_bytes},
    http::{Request as HttpRequest, header},
};
use std::os::unix::fs::PermissionsExt;
use tower::ServiceExt;
pub(super) async fn fixture() -> (tempfile::TempDir, App, Arc<Service>) {
    // Cargo's Linux TMPDIR can be a noexec /dev/shm. This fixture runs a CLI.
    #[cfg(target_os = "linux")]
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    #[cfg(target_os = "macos")]
    let temp = tempfile::tempdir().unwrap();
    let app = App::new(
        crate::Store::open_memory("/fixture").unwrap(),
        "127.0.0.1:1234".into(),
        "/missing".into(),
        None,
        "admin".into(),
        "recover".into(),
    );

    let mut service = Service::open(&temp.path().join("dictation")).unwrap();
    let engine = temp.path().join("Fake Handy");
    std::fs::write(
        &engine,
        r#"#!/usr/bin/python3
import sys,json,pathlib,os,time,subprocess
root=pathlib.Path(__file__).parent

assert '--json' in sys.argv
if '--list-models' in sys.argv:
 with (root/'probes').open('a') as log: log.write('1')
 while (root/'slow').exists(): time.sleep(.01)
 if (root/'catalog-exit').exists(): sys.exit(int((root/'catalog-exit').read_text()))
 if (root/'display').exists(): print('cannot open display',file=sys.stderr);sys.exit(1)
 if (root/'catalog').exists(): print((root/'catalog').read_text())
 else: print(json.dumps([dict(id='local',name='Local',is_downloaded=True,is_downloading=False,supported_languages=['es','en'],secret='hidden')]))
 sys.exit(0)
audio=pathlib.Path(sys.argv[sys.argv.index('--transcribe-file')+1])
with (root/'runs').open('a') as log: log.write('1')
assert audio == audio.resolve() and audio.parent.parent == root.resolve() / "dictation" / "tmp"
assert audio.stat().st_mode & 0o777 == 0o600
assert audio.parent.stat().st_mode & 0o777 == 0o700
assert audio.read_bytes()[:4]==b'RIFF'
assert '--prompt' not in sys.argv
(root/'invocation.json').write_text(json.dumps(sys.argv[1:]))
(root/'entered').write_text(str(os.getpid()))
if (root/'hold').exists():
 child=subprocess.Popen(['/bin/sleep','600']);(root/'descendant.tmp').write_text(str(child.pid));os.replace(root/'descendant.tmp',root/'descendant')
 while (root/'hold').exists():time.sleep(.01)

if (root/'strand').exists(): (audio.parent/'deny-unlink').touch()
if (root/'block-cleanup').exists():
 audio.unlink()
 audio.parent.rmdir()
 audio.parent.touch()
if (root/'flood').exists(): print('X'*1100000);sys.exit(0)
if (root/'stderr').exists(): print('X'*140000,file=sys.stderr);sys.exit(0)
if (root/'usage').exists(): print('Usage: handy [OPTIONS]',file=sys.stderr);sys.exit(2)
if (root/'missing').exists(): sys.exit(2)
if (root/'fail').exists(): print('private material',file=sys.stderr);sys.exit(1)
model = sys.argv[sys.argv.index('--model')+1] if '--model' in sys.argv else 'local'
if (root/'default').exists() and '--model' not in sys.argv: model=(root/'default').read_text()
print(json.dumps(dict(model=model,text='' if (root/'silence').exists() else '¡Hola! ¡Hola!',bound_backend='CPU',extra=1)))
"#,
    )
    .unwrap();
    std::fs::set_permissions(&engine, std::fs::Permissions::from_mode(0o700)).unwrap();
    Arc::get_mut(&mut service).unwrap().engine_override = Some(engine);

    Arc::get_mut(&mut service).unwrap().graphical = true;
    service
        .persist(&Preferences {
            enabled: true,
            selected: None,
        })
        .unwrap();
    app.dictation
        .set(service.clone())
        .unwrap_or_else(|_| panic!("fixture already initialized"));
    (temp, app, service)
}
async fn cookie(app: &App) -> String {
    let token = app.issue_launch();
    let r = crate::server::router(app.clone())
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/auth")
                .header("host", &app.host)
                .header("origin", format!("http://{}", app.host))
                .body(Body::from(token))
                .unwrap(),
        )
        .await
        .unwrap();
    r.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .into()
}
async fn call(
    app: &App,
    cookie: &str,
    method: &str,
    path: &str,
    kind: &str,
    b: Vec<u8>,
) -> (u16, Value) {
    let r = crate::server::router(app.clone())
        .oneshot(
            HttpRequest::builder()
                .method(method)
                .uri(path)
                .header("host", &app.host)
                .header("origin", format!("http://{}", app.host))
                .header("cookie", cookie)
                .header("content-type", kind)
                .body(Body::from(b))
                .unwrap(),
        )
        .await
        .unwrap();
    let code = r.status().as_u16();
    let bytes = to_bytes(r.into_body(), 2 * 1024 * 1024).await.unwrap();
    (code, serde_json::from_slice(&bytes).unwrap())
}
#[tokio::test]
async fn default_router_auth_settings_and_transcription() {
    let (_temp, app, s) = fixture().await;
    let c = cookie(&app).await;
    assert_eq!(
        call(&app, "", "GET", "/api/dictation", "", vec![]).await.0,
        403
    );
    let (status, summary) = call(&app, &c, "GET", "/api/dictation", "", vec![]).await;
    assert_eq!(status, 200);
    assert_eq!(summary["available"], true);
    let (status, result) = call(
        &app,
        &c,
        "POST",
        "/api/dictation/transcriptions",
        "audio/wav",
        wav(16000),
    )
    .await;
    assert_eq!(status, 200, "{result}");
    assert_eq!(result["text"], "¡Hola! ¡Hola!");
    assert_eq!(result["audioMs"], 1000);
    assert_eq!(std::fs::read_dir(s.tmp.path().unwrap()).unwrap().count(), 0);
    assert_eq!(
        call(
            &app,
            &c,
            "PUT",
            "/api/dictation/settings",
            "application/json",
            br#"{"path":"/tmp/evil"}"#.to_vec()
        )
        .await
        .0,
        400
    );
    assert_eq!(
        call(
            &app,
            &c,
            "POST",
            "/api/dictation/transcriptions",
            "audio/wav",
            vec![0; MAX_BYTES + 1]
        )
        .await
        .0,
        413
    );
    assert_eq!(
        call(
            &app,
            &c,
            "POST",
            "/api/dictation/transcriptions",
            "text/plain",
            wav(4800)
        )
        .await
        .0,
        415
    );
}
async fn exists(p: &FsPath) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !p.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|e| panic!("Fixture did not create {}: {e}", p.display()));
}
#[tokio::test]
async fn http_abort_owns_cleanup_and_cross_host_exclusion() {
    let (temp, app, s) = fixture().await;
    let c = cookie(&app).await;
    std::fs::write(temp.path().join("hold"), b"").unwrap();
    let a = app.clone();
    let task = tokio::spawn(async move {
        call(
            &a,
            &c,
            "POST",
            "/api/dictation/transcriptions",
            "audio/wav",
            wav(16000),
        )
        .await
    });
    exists(&temp.path().join("descendant")).await;
    // An unrelated host cannot reconcile transient audio or change the shared model.
    assert!(matches!(
        Service::open(&temp.path().join("dictation")),
        Err("dictation-busy")
    ));
    assert!(s.lease().is_err());
    let pid: libc::pid_t = std::fs::read_to_string(temp.path().join("descendant"))
        .unwrap()
        .parse()
        .unwrap();
    let reached = Arc::new(tokio::sync::Notify::new());
    let resume = Arc::new(tokio::sync::Notify::new());
    *s.cleanup_gate.lock().unwrap() = Some((reached.clone(), resume.clone()));
    task.abort();
    let _ = task.await;
    tokio::time::timeout(Duration::from_secs(5), reached.notified())
        .await
        .unwrap();
    assert!(
        s.lease().is_err(),
        "HTTP abort must retain model/process ownership during cleanup"
    );
    assert_eq!(
        std::fs::read_dir(s.tmp.path().unwrap()).unwrap().count(),
        1,
        "Audio is retained until cleanup confirms settlement"
    );
    resume.notify_one();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(lease) = s.lease() {
                drop(lease);
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    assert_eq!(std::fs::read_dir(s.tmp.path().unwrap()).unwrap().count(), 0);
    assert!(Service::open(&temp.path().join("dictation")).is_ok());
}
#[tokio::test]
async fn failed_temp_removal_retains_ownership_until_confirmed() {
    let (_temp, _app, s) = fixture().await;
    let path = s.tmp.path().unwrap().join("blocked");
    std::fs::create_dir(&path).unwrap();
    std::fs::write(path.join("audio.wav"), b"private audio fixture").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o0)).unwrap();
    let operation = async {
        let _lease = s.lease().unwrap();
        remove_owned(&path).await.unwrap();
    };
    tokio::pin!(operation);
    // Biased polling reaches the real failed removal before yielding, without a timing race.
    tokio::select! {biased;_= &mut operation=>panic!("Unconfirmed cleanup released ownership"),_=tokio::task::yield_now()=>{}}
    assert!(s.lease().is_err());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    operation.await;
    assert!(!path.exists());
    assert!(s.lease().is_ok());
}
// Exercise Hyper's actual socket cancellation and shutdown admission, not oneshot Drop.
#[tokio::test]
async fn real_http_disconnect_and_shutdown_settle_descendants_and_audio() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for shutdown in [false, true] {
        let (temp, app, s) = fixture().await;
        let c = cookie(&app).await;
        // Qualification has its own bounded probe. Do not charge that separate
        // stage against the deadline for observing the cancellable transcription.
        let (_tx, mut cancel) = watch::channel(false);
        assert_eq!(
            s.summary(&app, &mut cancel, Probe::Passive).await.unwrap()["available"],
            true
        );
        std::fs::write(temp.path().join("hold"), b"").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = crate::server::router(app.clone());
        let stop = Arc::new(tokio::sync::Notify::new());
        let stopped = stop.clone();
        let server = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(async move { stopped.notified().await })
                .await
                .unwrap()
        });
        let mut socket = tokio::net::TcpStream::connect(addr).await.unwrap();
        let b = wav(16000);
        socket.write_all(format!("POST /api/dictation/transcriptions HTTP/1.1\r\nHost: {}\r\nOrigin: http://{}\r\nCookie: {}\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\n\r\n",app.host,app.host,c,b.len()).as_bytes()).await.unwrap();
        socket.write_all(&b).await.unwrap();
        // HTTP admission, body collection and model verification precede the
        // engine's cancellation fixture. Synchronize with engine entry first;
        // the five-second descendant/cleanup assertions start after that point.
        let entry = temp.path().join("entered");
        let setup = tokio::time::timeout(Duration::from_secs(30), async {
            let mut response = [0; 4096];
            loop {
                if entry.exists() {
                    return Ok(());
                }
                tokio::select! {
                    read = socket.read(&mut response) => {
                        let n = read.map_err(|e| format!("Fixture HTTP read failed: {e}"))?;
                        let text = String::from_utf8_lossy(&response[..n]);
                        // Status and error code are synthetic; never print cookies.
                        let status = text.lines().next().unwrap_or("connection closed");
                        return Err(format!("Transcription ended before engine entry: {status}"));
                    }
                    _ = tokio::time::sleep(Duration::from_millis(10)) => {}
                }
            }
        })
        .await;
        if !matches!(setup, Ok(Ok(()))) {
            drop(socket);
            app.shutdown_requested.store(true, Ordering::SeqCst);
            let _ = tokio::time::timeout(Duration::from_secs(5), close(&app)).await;
            stop.notify_one();
            let _ = tokio::time::timeout(Duration::from_secs(5), server).await;
            panic!("HTTP/engine preparation failed before cancellation fixture: {setup:?}");
        }
        exists(&temp.path().join("descendant")).await;
        let pid: libc::pid_t = std::fs::read_to_string(temp.path().join("descendant"))
            .unwrap()
            .parse()
            .unwrap();
        if shutdown {
            app.shutdown_requested.store(true, Ordering::SeqCst);
            tokio::time::timeout(Duration::from_secs(5), close(&app))
                .await
                .unwrap();
        }
        drop(socket);
        let settled = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(l) = s.lease() {
                    drop(l);
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        // Always settle the disposable fixture even when a transport regression is observed.
        if settled.is_err() {
            app.shutdown_requested.store(true, Ordering::SeqCst);
            close(&app).await;
        }
        stop.notify_one();
        server.await.unwrap();
        assert!(
            settled.is_ok(),
            "Socket disconnect must cancel owned transcription"
        );
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        assert_eq!(std::fs::read_dir(s.tmp.path().unwrap()).unwrap().count(), 0);
    }
}
#[tokio::test]
async fn settled_lease_releases_inherited_description() {
    let (_temp, _app, service) = fixture().await;
    let lease = service.lease().unwrap();
    let inherited = lease._file.0.try_clone().unwrap();
    assert!(service.lease().is_err());
    drop(lease);
    assert!(
        service.lease().is_ok(),
        "settled lease retained by inherited descriptor"
    );
    drop(inherited);
}

#[tokio::test]
async fn handy_settings_reject_browser_commands() {
    let (_temp, app, _) = fixture().await;
    let c = cookie(&app).await;
    let (status, body) = call(
        &app,
        &c,
        "PUT",
        "/api/dictation/settings",
        "application/json",
        br#"{"enabled":true,"selected":null,"path":"/bin/sh"}"#.to_vec(),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(body["code"], "dictation-settings-invalid");
}
#[tokio::test]
async fn handy_refresh_is_authenticated_and_distinguishes_catalog_from_inference() {
    let (_temp, app, _) = fixture().await;
    let c = cookie(&app).await;
    let (status, body) = call(
        &app,
        &c,
        "POST",
        "/api/dictation/refresh",
        "application/json",
        vec![],
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["state"], "unverified");
}

async fn post(app: &App, c: &str, action: &str) -> (u16, Value) {
    call(
        app,
        c,
        "POST",
        &format!("/api/dictation/{action}"),
        "",
        vec![],
    )
    .await
}
async fn save(app: &App, c: &str, prefs: Value) -> (u16, Value) {
    call(
        app,
        c,
        "PUT",
        "/api/dictation/settings",
        "application/json",
        serde_json::to_vec(&prefs).unwrap(),
    )
    .await
}

fn age_catalog(s: &Service, seconds: u64) {
    let mut info = s.info.lock().unwrap();
    *info.checked.as_mut().unwrap() -= Duration::from_secs(seconds);
}

#[tokio::test]
async fn one_catalog_covers_status_test_and_a_full_recording() {
    let (temp, app, s) = fixture().await;
    let c = cookie(&app).await;
    let probes = || std::fs::read(temp.path().join("probes")).unwrap();
    assert_eq!(
        call(&app, &c, "GET", "/api/dictation", "", vec![]).await.1["state"],
        "unverified"
    );
    age_catalog(&s, 90);
    assert_eq!(post(&app, &c, "test").await.1["state"], "verified");
    assert_eq!(
        call(&app, &c, "GET", "/api/dictation", "", vec![]).await.1["state"],
        "verified"
    );
    assert_eq!(
        call(
            &app,
            &c,
            "POST",
            "/api/dictation/transcriptions",
            "audio/wav",
            vec![]
        )
        .await
        .0,
        415
    );
    assert_eq!(s.snapshot(false).unwrap()["state"], "verified");
    age_catalog(&s, 305);
    assert_eq!(
        call(
            &app,
            &c,
            "POST",
            "/api/dictation/transcriptions",
            "audio/wav",
            wav(16000 * 300)
        )
        .await
        .0,
        200
    );
    assert_eq!(probes(), b"1");
    assert_eq!(post(&app, &c, "refresh").await.0, 200);
    assert_eq!(probes(), b"11");
    for enabled in [false, true] {
        assert_eq!(
            save(&app, &c, json!({"enabled":enabled,"selected":null}))
                .await
                .1["available"],
            enabled
        );
    }
    assert_eq!(probes(), b"111");
}

#[tokio::test]
async fn changed_default_requires_catalog_confirmation_without_repeating_inference() {
    let (temp, app, _) = fixture().await;
    let c = cookie(&app).await;
    assert_eq!(post(&app, &c, "refresh").await.0, 200);
    std::fs::write(temp.path().join("default"), "new").unwrap();
    std::fs::write(
        temp.path().join("catalog"),
        br#"[{"id":"new","name":"New","is_downloaded":true,"is_downloading":false}]"#,
    )
    .unwrap();
    let (_, summary) = post(&app, &c, "test").await;
    assert_eq!(summary["lastRun"]["modelId"], "new");
    assert_eq!(std::fs::read(temp.path().join("runs")).unwrap(), b"1");
    assert_eq!(summary["models"][0]["id"], "new");
    assert_eq!(std::fs::read(temp.path().join("probes")).unwrap(), b"11");
    std::fs::write(temp.path().join("default"), "unknown").unwrap();
    assert_eq!(
        post(&app, &c, "test").await.1["code"],
        "dictation-engine-invalid-output"
    );
}

#[tokio::test]
async fn external_deletion_during_cache_lifetime_invalidates_selection_without_fallback() {
    let (temp, app, s) = fixture().await;
    let c = cookie(&app).await;
    assert_eq!(
        save(&app, &c, json!({"enabled":true,"selected":"local"}))
            .await
            .0,
        200
    );
    std::fs::write(temp.path().join("missing"), []).unwrap();
    std::fs::write(temp.path().join("catalog"), b"[]").unwrap();
    assert_eq!(
        post(&app, &c, "test").await.1["code"],
        "dictation-model-missing"
    );
    assert_eq!(std::fs::read(temp.path().join("probes")).unwrap(), b"1");
    assert_eq!(
        s.read_settings().unwrap().selected.as_deref(),
        Some("local")
    );
    assert_eq!(
        call(&app, &c, "GET", "/api/dictation", "", vec![]).await.1["state"],
        "model-missing"
    );
    assert_eq!(std::fs::read(temp.path().join("probes")).unwrap(), b"11");
}

#[tokio::test]
async fn saved_selection_controls_one_shot_argv_and_missing_weights_never_fall_back() {
    let (temp, app, s) = fixture().await;
    let c = cookie(&app).await;
    let argv = || {
        serde_json::from_slice::<Vec<String>>(
            &std::fs::read(temp.path().join("invocation.json")).unwrap(),
        )
        .unwrap()
    };
    std::fs::write(temp.path().join("silence"), []).unwrap();
    let (status, body) = post(&app, &c, "test").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["state"], "verified");
    assert_eq!(body["lastRun"]["backend"], "CPU");
    assert!(body["lastRun"].get("text").is_none());
    assert!(body["models"][0].get("secret").is_none());
    assert_eq!(body["models"][0]["languages"], json!(["es", "en"]));
    assert!(!argv().iter().any(|s| s == "--model"));
    for bad in [
        json!({"enabled":true}),
        json!({"enabled":true,"selected":"--help"}),
        json!({"enabled":true,"selected":"unknown"}),
    ] {
        assert_eq!(save(&app, &c, bad).await.0, 400);
        assert!(s.read_settings().unwrap().selected.is_none());
    }
    let id = "org/model/weights.gguf";
    std::fs::write(temp.path().join("catalog"),br#"[{"id":"org/model/weights.gguf","name":"Local","is_downloaded":true,"is_downloading":false}]"#).unwrap();
    age_catalog(&s, 600);
    assert_eq!(
        post(&app, &c, "test").await.1["code"],
        "dictation-engine-invalid-output"
    );
    let (_, summary) = save(&app, &c, json!({"enabled":true,"selected":id})).await;
    assert_eq!(summary["state"], "unverified");
    assert_eq!(post(&app, &c, "test").await.0, 200);
    assert!(argv().windows(2).any(|p| p == ["--model", id]));
    std::fs::remove_file(temp.path().join("invocation.json")).unwrap();
    std::fs::write(
        temp.path().join("catalog"),
        br#"[{"id":"org/model/weights.gguf","name":"Local","is_downloaded":true,"is_downloading":true}]"#,
    )
    .unwrap();
    age_catalog(&s, 600);
    assert_eq!(
        post(&app, &c, "test").await.1["code"],
        "dictation-model-missing"
    );
    assert!(!temp.path().join("invocation.json").exists());
    assert_eq!(
        save(&app, &c, json!({"enabled":true,"selected":null}))
            .await
            .1["state"],
        "no-models"
    );
}

#[tokio::test]
async fn disabled_and_legacy_clients_never_launch_and_shutdown_denies_effects() {
    let (temp, app, _) = fixture().await;
    let c = cookie(&app).await;
    assert_eq!(
        save(&app, &c, json!({"enabled":false,"selected":null}))
            .await
            .1["state"],
        "disabled"
    );
    assert_eq!(post(&app, &c, "test").await.1["code"], "dictation-disabled");
    for name in ["x-deck-dictation-sequence", "x-deck-dictation-prompt"] {
        let r = crate::server::router(app.clone())
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/dictation/transcriptions")
                    .header("host", &app.host)
                    .header("origin", format!("http://{}", app.host))
                    .header("cookie", &c)
                    .header("content-type", "audio/wav")
                    .header(name, "1")
                    .body(Body::from(wav(16000)))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), 409);
        let body: Value =
            serde_json::from_slice(&to_bytes(r.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(body["code"], "dictation-upgrade-required");
    }
    app.shutdown_requested.store(true, Ordering::SeqCst);
    assert_eq!(post(&app, &c, "test").await.1["code"], "daemon-stopping");
    assert!(!temp.path().join("probes").exists());
}

#[tokio::test]
async fn passive_catalog_is_cached_until_executable_replacement_or_permission_change() {
    let (temp, app, s) = fixture().await;
    let (_tx, mut cancel) = watch::channel(false);
    for _ in 0..2 {
        assert_eq!(
            s.summary(&app, &mut cancel, Probe::Passive).await.unwrap()["state"],
            "unverified"
        );
    }
    assert_eq!(std::fs::read(temp.path().join("probes")).unwrap(), b"1");
    let path = temp.path().join("Fake Handy");
    let pinned = discovery::find(Some(&path)).unwrap();
    let replacement = temp.path().join("replacement");
    std::fs::copy(&path, &replacement).unwrap();
    std::fs::rename(replacement, &path).unwrap();
    assert_eq!(pinned.check(), Err("dictation-changed"));
    s.summary(&app, &mut cancel, Probe::Passive).await.unwrap();
    assert_eq!(std::fs::read(temp.path().join("probes")).unwrap(), b"11");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o777)).unwrap();
    assert_eq!(
        s.summary(&app, &mut cancel, Probe::Passive).await.unwrap()["state"],
        "invalid"
    );
    assert!(discovery::find(Some(FsPath::new("handy"))).is_err());
    let link = temp.path().join("link");
    std::os::unix::fs::symlink(path, &link).unwrap();
    assert!(discovery::find(Some(&link)).is_err());
}

#[tokio::test]
async fn failure_bounds_and_recovery_keep_diagnostics_private() {
    let (temp, app, s) = fixture().await;
    let c = cookie(&app).await;
    for (marker, code) in [
        ("flood", "dictation-engine-output-limit"),
        ("stderr", "dictation-engine-output-limit"),
        ("fail", "dictation-engine-failed"),
    ] {
        std::fs::write(temp.path().join(marker), []).unwrap();
        let (status, body) = post(&app, &c, "test").await;
        assert_eq!(status, 502);
        assert_eq!(body, json!({"ok":false,"code":code}));
        assert_eq!(s.snapshot(false).unwrap()["state"], "error");
        std::fs::remove_file(temp.path().join(marker)).unwrap();
    }
    assert_eq!(post(&app, &c, "test").await.1["state"], "verified");
    let tool = discovery::find(s.engine_override.as_deref()).unwrap();
    let (_tx, mut cancel) = watch::channel(false);
    assert_eq!(
        runtime::run(
            &app,
            &tool,
            &["--list-models", "--json"],
            &mut cancel,
            Duration::from_millis(1)
        )
        .await,
        Err("dictation-timeout")
    );
    assert_eq!(std::fs::read_dir(s.tmp.path().unwrap()).unwrap().count(), 0);
}

#[test]
fn ambiguous_protocol_is_rejected() {
    let model = json!({"id":"a","name":"A","is_downloaded":true,"is_downloading":false});
    assert!(protocol::catalog(&serde_json::to_vec(&[&model, &model]).unwrap()).is_err());
    for body in [
        r#"{"model":"a","text":"a","text":"b"}"#,
        r#"{"model":"b","text":"b"}"#,
        r#"{"model":"a"}"#,
        r#"{"model":"a","text":"ok"}{}"#,
    ] {
        assert!(protocol::transcript(body.as_bytes(), Some("a")).is_err());
    }
}

// Inject EACCES at the filesystem boundary even when CI can bypass mode bits.
pub(super) fn unlink_entry(
    parent: &std::fs::File,
    name: &std::ffi::OsStr,
    directory: bool,
) -> std::io::Result<()> {
    if directory && let Some(insert) = BEFORE_RMDIR.take() {
        insert();
    }
    if !directory && probe_entry(parent, "deny-unlink".as_ref(), false).is_ok() {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    crate::migration::fs::unlink_entry(parent, name, directory)
}

pub(super) fn before_unlink() {
    if let Some(swap) = BEFORE_UNLINK.take() {
        swap();
    }
}

thread_local! {
    static BEFORE_RMDIR: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
    static BEFORE_UNLINK: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
}

#[tokio::test]
async fn stranded_audio_recovery_skips_replacements() {
    for directory in [true, false] {
        let (temp, _, s) = fixture().await;
        let name = format!("handy-{}", uuid::Uuid::new_v4());
        let dir = s.tmp.directory(&name, true).unwrap();
        dir.write("audio.wav", b"owned").unwrap();
        let scratch = s.tmp.path().unwrap().join(name);
        let audio = scratch.join("audio.wav");
        let replacement = audio.clone();
        BEFORE_UNLINK.set(Some(Box::new(move || {
            if directory {
                std::fs::rename(&scratch, scratch.with_file_name("moved")).unwrap();
                std::fs::create_dir(&scratch).unwrap();
                std::fs::set_permissions(&scratch, std::fs::Permissions::from_mode(0o700)).unwrap();
            } else {
                std::fs::rename(&replacement, scratch.join("moved")).unwrap();
            }
            std::fs::write(&replacement, b"preserve").unwrap();
            std::fs::set_permissions(replacement, std::fs::Permissions::from_mode(0o600)).unwrap();
        })));
        let reopened = Service::open(&temp.path().join("dictation")).unwrap();
        assert_eq!(std::fs::read(audio).unwrap(), b"preserve");
        assert_eq!(reopened.snapshot(false).unwrap()["cleanupWarning"], UNSAFE);
    }
}

#[tokio::test]
async fn stranded_audio_recovers_legacy_clips_only_with_private_recording() {
    let (temp, _, s) = fixture().await;
    let root = temp.path().join("dictation");
    let tmp = root.join("tmp");
    let clip = s.tmp.directory("clip-aB3dE9", true).unwrap();
    clip.write("audio.wav", &wav(4800)).unwrap();
    clip.write("result.json", br#"{"transcription":[]}"#)
        .unwrap();
    clip.write("full.json", b"").unwrap();
    let mixed = s.tmp.directory("clip-123456", true).unwrap();
    mixed.write("audio.wav", &wav(4800)).unwrap();
    mixed.write("notes.json", b"preserve").unwrap();
    let malformed = ["clip-short", "clip-1234567", "clip-aB3d_9", "clip-abcdé"];
    for name in malformed {
        let other = s.tmp.directory(name, true).unwrap();
        other.write("audio.wav", b"preserve").unwrap();
        other.write("result.json", b"preserve").unwrap();
    }
    let reopened = Service::open(&root).unwrap();
    assert!(!tmp.join("clip-aB3dE9").exists());
    assert!(!tmp.join("clip-123456/audio.wav").exists());
    assert_eq!(mixed.bytes("notes.json", 32).unwrap(), b"preserve");
    assert!(!reopened.cleanup_pending());
    for name in malformed {
        for file in ["audio.wav", "result.json"] {
            assert_eq!(
                std::fs::read(tmp.join(name).join(file)).unwrap(),
                b"preserve"
            );
        }
    }
}

#[tokio::test]
async fn stranded_audio_preserves_ambiguous_legacy_outputs_and_links() {
    let (temp, app, s) = fixture().await;
    let root = temp.path().join("dictation");
    let tmp = root.join("tmp");
    let orphan = s.tmp.directory("clip-orphan", true).unwrap();
    orphan.write("result.json", b"preserve").unwrap();
    let mut reopened = Service::open(&root).unwrap();
    Arc::get_mut(&mut reopened).unwrap().engine_override = s.engine_override.clone();
    assert_eq!(reopened.snapshot(false).unwrap()["cleanupWarning"], UNSAFE);
    let (_sender, cancel) = watch::channel(false);
    let refresh = || async {
        reopened
            .summary(&app, &mut cancel.clone(), Probe::Refresh)
            .await
            .unwrap()
    };
    assert_eq!(refresh().await["cleanupWarning"], UNSAFE);
    assert_eq!(orphan.bytes("result.json", 32).unwrap(), b"preserve");
    std::fs::remove_file(tmp.join("clip-orphan/result.json")).unwrap();
    assert!(refresh().await.get("cleanupWarning").is_none());
    assert!(tmp.join("clip-orphan").is_dir());

    for name in ["clip-unsafe", "clip-linked", "clip-public"] {
        let dir = s.tmp.directory(name, true).unwrap();
        dir.write("audio.wav", &wav(4800)).unwrap();
        dir.write("full.json", b"preserve").unwrap();
    }
    std::fs::set_permissions(
        tmp.join("clip-unsafe"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    std::fs::set_permissions(
        tmp.join("clip-public/audio.wav"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    std::fs::hard_link(tmp.join("clip-linked/audio.wav"), tmp.join("alias")).unwrap();
    std::os::unix::fs::symlink("clip-linked", tmp.join("clip-symdir")).unwrap();
    let dir = s.tmp.directory("clip-output", true).unwrap();
    dir.write("audio.wav", &wav(4800)).unwrap();
    let link = tmp.join("clip-output/result.json");
    std::os::unix::fs::symlink("../clip-linked/full.json", &link).unwrap();
    assert!(Service::open(&root).unwrap().cleanup_pending());
    assert!(link.is_symlink());
    assert!(tmp.join("clip-symdir").is_symlink());
    for name in ["clip-unsafe", "clip-linked", "clip-public"] {
        assert!(tmp.join(name).join("audio.wav").is_file());
        assert_eq!(
            std::fs::read(tmp.join(name).join("full.json")).unwrap(),
            b"preserve"
        );
    }
}

#[tokio::test]
async fn stranded_audio_preserves_replaced_legacy_output() {
    for replaced in ["full.json", "audio.wav"] {
        let (temp, _, s) = fixture().await;
        let dir = s.tmp.directory("clip-old123", true).unwrap();
        dir.write("audio.wav", &wav(4800)).unwrap();
        dir.write("full.json", b"owned").unwrap();
        let path = dir.path().unwrap();
        BEFORE_UNLINK.set(Some(Box::new(move || {
            std::fs::rename(path.join(replaced), path.join("moved")).unwrap();
            dir.write(replaced, b"preserve").unwrap();
        })));
        let reopened = Service::open(&temp.path().join("dictation")).unwrap();
        assert!(reopened.cleanup_pending());
        let path = s.tmp.path().unwrap().join("clip-old123");
        assert_eq!(std::fs::read(path.join(replaced)).unwrap(), b"preserve");
        assert!(path.join("full.json").is_file());
    }
}

#[tokio::test]
async fn stranded_audio_rechecks_failed_directory_removal() {
    for (name, late) in [
        (format!("handy-{}", uuid::Uuid::new_v4()), "audio.wav"),
        ("clip-late42".into(), "full.json"),
    ] {
        let (temp, _, s) = fixture().await;
        let dir = s.tmp.directory(&name, true).unwrap();
        dir.write("audio.wav", &wav(4800)).unwrap();
        BEFORE_RMDIR.set(Some(Box::new(move || dir.write(late, b"late").unwrap())));
        let reopened = Service::open(&temp.path().join("dictation")).unwrap();
        assert_eq!(reopened.snapshot(false).unwrap()["cleanupWarning"], UNSAFE);
        assert_eq!(reopened.scan_scratch(ScratchScan::Inspect), Ok(true));
        let path = s.tmp.path().unwrap().join(name).join(late);
        assert_eq!(std::fs::read(&path).unwrap(), b"late");
        std::fs::remove_file(path).unwrap();
        assert_eq!(reopened.scan_scratch(ScratchScan::Inspect), Ok(false));
    }
}

fn scratch_path(s: &Service) -> std::path::PathBuf {
    std::fs::read_dir(s.tmp.path().unwrap())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
}

#[tokio::test]
async fn stranded_audio_refresh_while_disabled_preserves_verified_run() {
    let (temp, app, s) = fixture().await;
    let c = cookie(&app).await;
    std::fs::write(temp.path().join("strand"), []).unwrap();
    let warned = post(&app, &c, "test").await.1;
    assert_eq!(warned["cleanupWarning"], UNSAFE);
    let off = json!({"enabled":false,"selected":null});
    assert_eq!(save(&app, &c, off).await.1["state"], "disabled");
    std::fs::remove_file(scratch_path(&s).join("audio.wav")).unwrap();
    let refreshed = post(&app, &c, "refresh").await.1;
    assert_eq!(refreshed["state"], "disabled");
    assert!(refreshed.get("cleanupWarning").is_none());
    let on = json!({"enabled":true,"selected":null});
    let restored = save(&app, &c, on).await.1;
    assert_eq!(restored["state"], "verified");
    assert_eq!(restored["lastRun"], warned["lastRun"]);
    assert!(restored.get("cleanupWarning").is_none());
    assert_eq!(std::fs::read(temp.path().join("runs")).unwrap(), b"1");
}

#[tokio::test]
async fn stranded_audio_refresh_clears_run_only_warning_after_safe_inspection() {
    let (temp, app, s) = fixture().await;
    let c = cookie(&app).await;
    std::fs::write(temp.path().join("block-cleanup"), []).unwrap();
    let warned = post(&app, &c, "test").await.1;
    assert_eq!(warned["cleanupWarning"], UNSAFE);
    assert_eq!(post(&app, &c, "refresh").await.1["cleanupWarning"], UNSAFE);
    std::fs::remove_file(scratch_path(&s)).unwrap();
    let refreshed = post(&app, &c, "refresh").await.1;
    assert!(refreshed.get("cleanupWarning").is_none());
    assert_eq!(refreshed["lastRun"], warned["lastRun"]);
}

#[tokio::test]
async fn stranded_audio_refresh_only_clears_after_confirmed_removal() {
    let (temp, app, s) = fixture().await;
    let c = cookie(&app).await;
    std::fs::write(temp.path().join("strand"), []).unwrap();
    let warned = post(&app, &c, "test").await.1;
    assert_eq!(warned["cleanupWarning"], UNSAFE);
    let scratch = scratch_path(&s);
    let audio = scratch.join("audio.wav");
    std::fs::remove_file(scratch.join("deny-unlink")).unwrap();
    assert_eq!(post(&app, &c, "refresh").await.1["cleanupWarning"], UNSAFE);
    assert!(audio.is_file());
    std::fs::remove_file(&audio).unwrap();
    std::os::unix::fs::symlink("missing", &audio).unwrap();
    assert_eq!(post(&app, &c, "refresh").await.1["cleanupWarning"], UNSAFE);
    assert!(audio.is_symlink());
    std::fs::remove_file(audio).unwrap();
    let passive = call(&app, &c, "GET", "/api/dictation", "", vec![]).await.1;
    assert_eq!(passive["cleanupWarning"], UNSAFE);
    let tmp = s.tmp.path().unwrap();
    for i in 0..REFRESH_ENTRY_LIMIT {
        std::fs::write(tmp.join(i.to_string()), []).unwrap();
    }
    assert_eq!(post(&app, &c, "refresh").await.1["cleanupWarning"], UNSAFE);
    std::fs::remove_file(tmp.join("0")).unwrap();
    let refreshed = post(&app, &c, "refresh").await.1;
    assert!(refreshed.get("cleanupWarning").is_none());
    assert_eq!(refreshed["lastRun"], warned["lastRun"]);
    assert!(scratch.is_dir());
}

pub(super) fn remove_dir_all(path: &FsPath) -> std::io::Result<()> {
    if path.join("deny-unlink").exists() {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    std::fs::remove_dir_all(path)
}

#[tokio::test]
async fn stranded_audio_does_not_block_restart_or_other_recovery() {
    let (temp, _, s) = fixture().await;
    let root = temp.path().join("dictation");
    let abandoned = || {
        let name = format!("handy-{}", uuid::Uuid::new_v4());
        let dir = s.tmp.directory(&name, true).unwrap();
        dir.write("audio.wav", b"owned").unwrap();
        s.tmp.path().unwrap().join(name)
    };
    let blocked = abandoned();
    let other = abandoned();
    std::fs::write(blocked.join("deny-unlink"), []).unwrap();
    let reopened = Service::open(&root).unwrap();
    assert_eq!(reopened.snapshot(false).unwrap()["cleanupWarning"], UNSAFE);
    assert!(blocked.join("audio.wav").is_file());
    assert!(!other.exists());
}

#[tokio::test]
async fn stranded_audio_outlives_provider_state_and_clean_runs() {
    for fail in [false, true] {
        let (temp, app, s) = fixture().await;
        let c = cookie(&app).await;
        let strand = temp.path().join("strand");
        let failure = temp.path().join("fail");
        std::fs::write(&strand, []).unwrap();
        if fail {
            std::fs::write(&failure, []).unwrap();
        }
        let (status, body) = post(&app, &c, "test").await;
        assert_eq!(status, if fail { 502 } else { 200 });
        assert_eq!(body["cleanupWarning"], UNSAFE);
        if fail {
            assert_eq!(body["code"], "dictation-engine-failed");
            std::fs::remove_file(failure).unwrap();
        }
        std::fs::remove_file(strand).unwrap();
        let scratch = scratch_path(&s);
        assert!(scratch.join("audio.wav").is_file());
        for enabled in [true, false, true] {
            let (status, summary) =
                save(&app, &c, json!({"enabled":enabled,"selected":"local"})).await;
            assert_eq!(status, 200);
            assert_eq!(summary["cleanupWarning"], UNSAFE);
        }
        assert_eq!(post(&app, &c, "refresh").await.1["cleanupWarning"], UNSAFE);
        let clean = post(&app, &c, "test").await.1;
        assert_eq!(clean["state"], "verified");
        assert_eq!(clean["cleanupWarning"], UNSAFE);
        let summary = call(&app, &c, "GET", "/api/dictation", "", vec![]).await.1;
        assert_eq!(summary["cleanupWarning"], UNSAFE);
        assert!(scratch.join("audio.wav").is_file());
        std::fs::remove_file(scratch.join("deny-unlink")).unwrap();
        let recovered = Service::open(&temp.path().join("dictation")).unwrap();
        assert!(!scratch.exists());
        assert!(
            recovered
                .snapshot(false)
                .unwrap()
                .get("cleanupWarning")
                .is_none()
        );
    }
}

#[tokio::test]
async fn restart_recovers_only_private_scratch_and_retains_legacy_data() {
    let (temp, _app, s) = fixture().await;
    let root = temp.path().join("dictation");
    let name = format!("handy-{}", uuid::Uuid::new_v4());
    let scratch = s.tmp.directory(&name, true).unwrap();
    scratch.write("audio.wav", b"owned").unwrap();
    let scratch_path = root.join("tmp").join(name);
    assert!(scratch_path.join("audio.wav").is_file());
    let unrelated = s.tmp.directory("handy-other", true).unwrap();
    unrelated.write("audio.wav", b"unrelated").unwrap();
    let linked = s
        .tmp
        .directory(&format!("handy-{}", uuid::Uuid::new_v4()), true)
        .unwrap();
    std::os::unix::fs::symlink(
        unrelated.path().unwrap().join("audio.wav"),
        linked.path().unwrap().join("audio.wav"),
    )
    .unwrap();
    let models = s.root.directory("models", true).unwrap();
    models.write("compatible-model.bin", b"preserve").unwrap();
    s.root
        .write(
            "settings-compatible.json",
            br#"{"selected":null,"language":"en"}"#,
        )
        .unwrap();
    drop(scratch);
    let reopened = Service::open(&root).unwrap();
    assert!(!scratch_path.exists());
    assert_eq!(unrelated.bytes("audio.wav", 32).unwrap(), b"unrelated");
    assert!(linked.path().unwrap().join("audio.wav").is_symlink());
    assert_eq!(
        models.bytes("compatible-model.bin", 32).unwrap(),
        b"preserve"
    );
    assert_eq!(reopened.snapshot(false).unwrap()["legacyLanguage"], "en");
    assert!(reopened.read_settings().unwrap().enabled);
    assert!(!root.join("settings.json").exists());
}

#[test]
fn readiness_requires_safe_parents_and_rejects_untrusted_links() {
    let temp = tempfile::tempdir().unwrap();
    let parent = temp.path().join("unsafe");
    std::fs::create_dir(&parent).unwrap();
    let path = parent.join("handy");
    std::fs::write(&path, []).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    let bin = temp.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let link = bin.join("link");
    std::os::unix::fs::symlink("../unsafe/handy", &link).unwrap();
    assert!(discovery::find(Some(&link)).is_ok());
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o770)).unwrap();
    assert!(discovery::find(Some(&link)).is_err());
    assert!(discovery::find(Some(&path)).is_err());
}

#[test]
fn local_graphics_require_a_session_and_a_socket() {
    use std::os::unix::net::UnixListener;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let graphical = |wayland, display| discovery::graphical_session(dir, wayland, display, dir);
    let _wayland = UnixListener::bind(dir.join("wayland-1")).unwrap();
    let _x11 = UnixListener::bind(dir.join("X7")).unwrap();
    std::fs::write(dir.join("X8"), []).unwrap();
    assert!(!graphical(None, None));
    assert!(!graphical(None, Some(":8")));
    assert!(!graphical(None, Some("remote:7")));
    assert!(graphical(None, Some(":7.0")));
    assert!(graphical(Some("wayland-1".as_ref()), None));
    assert!(graphical(Some(dir.join("wayland-1").as_os_str()), None));
}

#[tokio::test]
async fn refresh_reconciles_after_a_cached_probe_and_repeated_requests_are_throttled() {
    let (temp, app, _) = fixture().await;
    let c = cookie(&app).await;
    assert_eq!(post(&app, "", "refresh").await.0, 403);
    let (_, initial) = call(&app, &c, "GET", "/api/dictation", "", vec![]).await;
    assert_eq!(initial["available"], true);
    std::fs::write(temp.path().join("catalog"), b"[]").unwrap();
    assert_eq!(post(&app, &c, "refresh").await.1["state"], "no-models");
    assert_eq!(post(&app, &c, "refresh").await.1["available"], false);
    assert_eq!(std::fs::read(temp.path().join("probes")).unwrap(), b"11");
    assert!(!temp.path().join("entered").exists());
}

#[test]
fn opaque_catalog_id_roundtrips_exactly() {
    let id = "handy-computer/parakeet-ultra-gguf/parakeet-ultra-Q8_0.gguf";
    let model = json!({"id":id,"name":"Ultra","is_downloaded":true,"is_downloading":false});
    let models = protocol::catalog(&serde_json::to_vec(&[model]).unwrap()).unwrap();
    let output = serde_json::to_vec(&json!({"model":id,"text":"ok"})).unwrap();
    assert!(protocol::transcript(&output, Some(&models[0].id)).is_ok());
    assert!(protocol::transcript(&output, Some("parakeet-ultra-Q8_0.gguf")).is_err());
    for bad in [
        "--help", "/a", "a//b", "a/", "a/../b", "./a", "a/./b", "a\nb", "C:/a", r"a\b",
    ] {
        assert!(!protocol::valid_id(bad));
    }
}

#[tokio::test]
async fn disabling_during_slow_preparation_prevents_inference() {
    let (temp, app, s) = fixture().await;
    let c = cookie(&app).await;
    let slow = temp.path().join("slow");
    std::fs::write(&slow, []).unwrap();
    let job = tokio::spawn(async move { post(&app, &c, "test").await });
    exists(&temp.path().join("probes")).await;
    s.persist(&Preferences::default()).unwrap();
    std::fs::remove_file(slow).unwrap();
    assert_eq!(job.await.unwrap().1["code"], "dictation-changed");
    assert_eq!(s.snapshot(false).unwrap()["state"], "disabled");
    assert!(!temp.path().join("entered").exists());
}

#[tokio::test]
async fn cleanup_warning_preserves_validated_transcript_once() {
    let (temp, app, _) = fixture().await;
    let c = cookie(&app).await;
    std::fs::write(temp.path().join("block-cleanup"), []).unwrap();
    let (status, body) = call(
        &app,
        &c,
        "POST",
        "/api/dictation/transcriptions",
        "audio/wav",
        wav(16000),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["ok"], true);
    assert_eq!(body["text"], "¡Hola! ¡Hola!");
    assert_eq!(body["code"], UNSAFE);
    let summary = call(&app, &c, "GET", "/api/dictation", "", vec![]).await.1;
    assert_eq!(summary["state"], "verified");
    assert_eq!(summary["available"], true);
    assert!(summary.get("code").is_none());
    assert_eq!(summary["cleanupWarning"], UNSAFE);
    assert_eq!(summary["lastRun"]["backend"], "CPU");
    assert!(!summary.to_string().contains("¡Hola!"));
    assert_eq!(std::fs::read(temp.path().join("runs")).unwrap(), b"1");

    let (status, warned) = post(&app, &c, "test").await;
    assert_eq!(status, 200);
    assert_eq!(warned["state"], "verified");
    assert_eq!(warned["cleanupWarning"], UNSAFE);
    assert!(warned.get("code").is_none());
    assert!(!warned.to_string().contains("¡Hola!"));

    std::fs::remove_file(temp.path().join("block-cleanup")).unwrap();
    let (status, clean) = post(&app, &c, "test").await;
    assert_eq!(status, 200);
    assert_eq!(clean["state"], "verified");
    assert_eq!(clean["available"], true);
    assert!(clean.get("cleanupWarning").is_none());
    assert!(clean.get("code").is_none());
    assert_eq!(std::fs::read(temp.path().join("probes")).unwrap(), b"1");

    std::fs::write(temp.path().join("block-cleanup"), []).unwrap();
    std::fs::write(temp.path().join("fail"), []).unwrap();
    for (status, failed) in [
        post(&app, &c, "test").await,
        call(
            &app,
            &c,
            "POST",
            "/api/dictation/transcriptions",
            "audio/wav",
            wav(16000),
        )
        .await,
    ] {
        assert_eq!(status, 502, "{failed}");
        assert_eq!(
            failed,
            json!({"ok":false,"code":"dictation-engine-failed","cleanupWarning":UNSAFE})
        );
    }
}

#[tokio::test]
async fn catalog_rejection_invalidates_suspended_verification() {
    for (exit, code) in [
        ("2", "dictation-incompatible"),
        ("127", "dictation-dependencies"),
    ] {
        let (temp, app, _) = fixture().await;
        let c = cookie(&app).await;
        assert_eq!(post(&app, &c, "test").await.1["state"], "verified");
        let off = json!({"enabled":false,"selected":null});
        assert_eq!(save(&app, &c, off).await.1["state"], "disabled");
        let marker = temp.path().join("catalog-exit");
        std::fs::write(&marker, exit).unwrap();
        let on = json!({"enabled":true,"selected":null});
        let failed = save(&app, &c, on).await.1;
        assert_eq!(failed["code"], code);
        assert!(failed.get("lastRun").is_none());
        std::fs::remove_file(marker).unwrap();
        let recovered = post(&app, &c, "refresh").await.1;
        assert_eq!(recovered["state"], "unverified", "{code}");
        assert!(recovered.get("lastRun").is_none());
        assert_eq!(std::fs::read(temp.path().join("runs")).unwrap(), b"1");
    }
}

#[tokio::test]
async fn reenabling_requires_a_fresh_matching_catalog_to_restore_verification() {
    let (temp, app, _) = fixture().await;
    let c = cookie(&app).await;
    let verified = post(&app, &c, "test").await.1;
    assert_eq!(verified["state"], "verified");
    let probes = temp.path().join("probes");
    std::fs::remove_file(&probes).unwrap();
    let off = json!({"enabled":false,"selected":null});
    let on = json!({"enabled":true,"selected":null});
    let disabled = save(&app, &c, off.clone()).await.1;
    assert_eq!(disabled["state"], "disabled");
    assert!(disabled.get("lastRun").is_none());
    assert_eq!(post(&app, &c, "refresh").await.1["state"], "disabled");
    assert!(!probes.exists());

    let restored = save(&app, &c, on.clone()).await.1;
    assert!(probes.exists());
    assert_eq!(restored["lastRun"], verified["lastRun"]);
    assert_eq!(restored["state"], "verified");

    let catalog = temp.path().join("catalog");
    assert_eq!(save(&app, &c, off.clone()).await.1["state"], "disabled");
    std::fs::write(&catalog, "{").unwrap();
    let failed = save(&app, &c, on.clone()).await.1;
    assert_eq!(failed["state"], "incompatible");
    assert!(failed.get("lastRun").is_none());
    std::fs::remove_file(&catalog).unwrap();
    let recovered = post(&app, &c, "refresh").await.1;
    assert_eq!(recovered["lastRun"], verified["lastRun"]);
    assert_eq!(recovered["state"], "verified");
    assert_eq!(std::fs::read(temp.path().join("runs")).unwrap(), b"1");

    assert_eq!(save(&app, &c, off).await.1["state"], "disabled");
    std::fs::write(&catalog, "[]").unwrap();
    let changed = save(&app, &c, on).await.1;
    assert_eq!(changed["state"], "no-models");
    assert!(changed.get("lastRun").is_none());
    std::fs::remove_file(&catalog).unwrap();
    let reverted = post(&app, &c, "refresh").await.1;
    assert_eq!(reverted["state"], "unverified");
    assert!(reverted.get("lastRun").is_none());
}

#[tokio::test]
async fn cancelled_probes_preserve_verified_observation() {
    let (temp, app, s) = fixture().await;
    let c = cookie(&app).await;
    let verified = post(&app, &c, "test").await.1;
    assert_eq!(verified["state"], "verified");
    std::fs::write(temp.path().join("slow"), []).unwrap();
    for action in ["refresh", "settings", "transcriptions"] {
        if action == "transcriptions" {
            age_catalog(&s, 200);
        }
        let probes = temp.path().join("probes");
        std::fs::remove_file(&probes).unwrap();
        let a = app.clone();
        let cookie = c.clone();
        let job = tokio::spawn(async move {
            match action {
                "settings" => save(&a, &cookie, json!({"enabled":true,"selected":"local"})).await,
                "transcriptions" => {
                    call(
                        &a,
                        &cookie,
                        "POST",
                        "/api/dictation/transcriptions",
                        "audio/wav",
                        wav(16000),
                    )
                    .await
                }
                _ => post(&a, &cookie, action).await,
            }
        });
        exists(&probes).await;
        job.abort();
        assert!(job.await.unwrap_err().is_cancelled());
        tokio::time::timeout(Duration::from_secs(5), async {
            while s.lease().is_err() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let snapshot = s.snapshot(false).unwrap();
        assert_eq!(snapshot["state"], "verified", "{action}");
        assert_eq!(snapshot["lastRun"], verified["lastRun"]);
        assert_eq!(s.read_settings().unwrap().selected, None);
    }
}

#[tokio::test]
async fn rejected_selection_preserves_verification_only_for_same_catalog() {
    let (temp, app, s) = fixture().await;
    let c = cookie(&app).await;
    let verified = post(&app, &c, "test").await.1;
    assert_eq!(verified["state"], "verified");
    let invalid = json!({"enabled":true,"selected":"other"});
    assert_eq!(save(&app, &c, invalid.clone()).await.0, 400);
    assert_eq!(s.snapshot(false).unwrap()["lastRun"], verified["lastRun"]);
    std::fs::write(temp.path().join("catalog"), "[]").unwrap();
    assert_eq!(save(&app, &c, invalid).await.0, 400);
    assert!(s.snapshot(false).unwrap().get("lastRun").is_none());
}

#[tokio::test]
async fn replacement_cannot_report_previous_verification_while_probing() {
    let (temp, app, s) = fixture().await;
    let c = cookie(&app).await;
    assert_eq!(post(&app, &c, "test").await.1["state"], "verified");
    let path = temp.path().join("Fake Handy");
    let replacement = temp.path().join("replacement");
    std::fs::copy(&path, &replacement).unwrap();
    std::fs::rename(replacement, path).unwrap();
    std::fs::remove_file(temp.path().join("probes")).unwrap();
    let slow = temp.path().join("slow");
    std::fs::write(&slow, []).unwrap();
    start(app.clone());
    exists(&temp.path().join("probes")).await;
    let (_, snapshot) = call(&app, &c, "GET", "/api/dictation", "", vec![]).await;
    std::fs::remove_file(slow).unwrap();
    close(&app).await;
    assert_eq!(snapshot["active"], true);
    assert_eq!(snapshot["available"], false);
    assert!(snapshot.get("lastRun").is_none());
    assert_eq!(s.snapshot(false).unwrap()["state"], "unverified");
}

#[tokio::test]
async fn startup_exposes_preferences_during_slow_catalog() {
    let (temp, app, s) = fixture().await;
    let c = cookie(&app).await;
    s.persist(&Preferences {
        enabled: true,
        selected: Some("local".into()),
    })
    .unwrap();
    let slow = temp.path().join("slow");
    std::fs::write(&slow, []).unwrap();
    start(app.clone());
    exists(&temp.path().join("probes")).await;
    // Cold Apple Silicon startup can spend almost 22 seconds compiling Metal.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(22)).await;
    tokio::time::resume();
    let response = tokio::time::timeout(
        Duration::from_secs(2),
        call(&app, &c, "GET", "/api/dictation", "", vec![]),
    )
    .await;
    std::fs::remove_file(slow).unwrap();
    close(&app).await;
    let (status, body) = response.unwrap();
    assert_eq!(status, 200);
    assert_eq!(body["enabled"], true);
    assert_eq!(body["active"], true);
    assert_eq!(body["selected"], "local");
    assert_eq!(body["state"], "discovered");
    assert_eq!(s.snapshot(false).unwrap()["state"], "unverified");
}

#[tokio::test(start_paused = true)]
async fn failed_scratch_removal_does_not_wait_forever() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("unexpected-file");
    std::fs::write(&path, []).unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), remove_owned(&path))
            .await
            .unwrap(),
        Err(UNSAFE)
    );
    assert!(path.is_file());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn unsigned_bundle_is_rejected_before_launch() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("Handy.app/Contents/MacOS/handy");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"#!/bin/sh\nexit 0").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    let tool = discovery::find(Some(&path)).unwrap();
    let (_temp, app, _s) = fixture().await;
    let (_tx, mut cancel) = watch::channel(false);
    assert_eq!(
        tool.bundle_version(&app, &mut cancel).await,
        Err("dictation-invalid")
    );
}

#[tokio::test]
async fn service_publishes_persisted_preferences_before_first_probe() {
    let (temp, _, _) = fixture().await;
    let reopened = Service::open(&temp.path().join("dictation")).unwrap();
    assert_eq!(reopened.snapshot(true).unwrap()["enabled"], true);
}

#[tokio::test]
async fn cli_display_failure_is_cached_and_failed_validation_clears_verification() {
    let (temp, app, s) = fixture().await;
    let c = cookie(&app).await;
    assert_eq!(post(&app, &c, "test").await.1["state"], "verified");
    std::fs::write(temp.path().join("display"), []).unwrap();
    let failure = save(&app, &c, json!({"enabled":true,"selected":"other"}))
        .await
        .1;
    assert_eq!(failure["code"], "dictation-display");
    let snapshot = s.snapshot(true).unwrap();
    assert_eq!(snapshot["state"], "display");
    assert!(snapshot.get("lastRun").is_none());
    assert_eq!(s.read_settings().unwrap().selected, None);
    assert_eq!(
        call(&app, &c, "GET", "/api/dictation", "", vec![]).await.1["state"],
        "display"
    );
    assert_eq!(std::fs::read(temp.path().join("probes")).unwrap(), b"11");
}

#[tokio::test]
async fn usage_error_is_incompatible_and_shutdown_precedes_busy() {
    let (temp, app, s) = fixture().await;
    let c = cookie(&app).await;
    std::fs::write(temp.path().join("usage"), []).unwrap();
    assert_eq!(
        post(&app, &c, "test").await.1["code"],
        "dictation-incompatible"
    );
    let _lease = s.lease().unwrap();
    app.shutdown_requested.store(true, Ordering::SeqCst);
    assert_eq!(post(&app, &c, "test").await.1["code"], "daemon-stopping");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn only_explicit_unquarantined_local_scripts_skip_vendor_checks() {
    let (temp, app, s) = fixture().await;
    let path = temp.path().join("Fake Handy");
    let mut auto = discovery::find(Some(&path)).unwrap();
    auto.source = "path";
    let (_tx, mut cancel) = watch::channel(false);
    assert_eq!(
        auto.bundle_version(&app, &mut cancel).await,
        Err("dictation-invalid")
    );
    let status = std::process::Command::new("/usr/bin/xattr")
        .args(["-w", "com.apple.quarantine", "0083;00000000;Fixture;"])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    let c = cookie(&app).await;
    assert_eq!(post(&app, &c, "test").await.1["code"], "dictation-invalid");
    assert_eq!(s.snapshot(false).unwrap()["available"], false);
    assert!(!temp.path().join("probes").exists());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn helper_cancellation_settles_running_child() {
    let (temp, app, s) = fixture().await;
    let tool = discovery::find(s.engine_override.as_deref()).unwrap();
    let (tx, mut cancel) = watch::channel(false);
    let mut cmd = tokio::process::Command::new(&tool.path);
    cmd.args(["--list-models", "--json"]);
    std::fs::write(temp.path().join("slow"), []).unwrap();
    let cancel_running = async {
        exists(&temp.path().join("probes")).await;
        tx.send(true).unwrap();
    };
    let (result, ()) = tokio::join!(
        runtime::supervise(&app, &tool, cmd, true, &mut cancel, Duration::from_secs(5)),
        cancel_running
    );
    assert_eq!(result, Err("dictation-cancelled"));
}

#[tokio::test]
async fn setup_management_and_confirmation_precede_any_effect() {
    use axum::extract::ConnectInfo;
    let (_temp, app, service) = fixture().await;
    let cookie = cookie(&app).await;
    let router = crate::server::router(app.clone());
    let request = |action: &str, peer: &str, proxy: bool, body: &'static str| {
        let mut req = HttpRequest::builder()
            .method(if action == "setup" { "GET" } else { "POST" })
            .uri(format!("/api/dictation/{action}"))
            .header("host", &app.host)
            .header("origin", format!("http://{}", app.host))
            .header("cookie", &cookie)
            .header("content-type", "application/json")
            .extension(ConnectInfo(peer.parse::<std::net::SocketAddr>().unwrap()));
        if proxy {
            req = req.header("x-forwarded-for", "127.0.0.1");
        }
        let r = router.clone().oneshot(req.body(Body::from(body)).unwrap());
        async move {
            let response = r.await.unwrap();
            let status = response.status().as_u16();
            let data = to_bytes(response.into_body(), 8192).await.unwrap();
            (
                status,
                serde_json::from_slice::<Value>(&data).unwrap_or_default(),
            )
        }
    };
    let local = "127.0.0.1:1235";
    let yes = r#"{"confirm":true}"#;
    let diagnostics = || {
        app.store
            .lock()
            .unwrap()
            .conn
            .query_row("SELECT count(*) FROM diagnostics", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
    };
    for action in ["setup", "install", "open"] {
        let before = diagnostics();
        for (peer, proxy) in [("192.0.2.1:80", false), (local, true)] {
            let (status, v) = request(action, peer, proxy, yes).await;
            assert_eq!(
                (status, &v["code"]),
                (403, &json!("remote-control-required"))
            );
        }
        assert_eq!(
            diagnostics() - before,
            if action == "setup" { 0 } else { 2 }
        );
    }
    let verified = post(&app, &cookie, "test").await.1;
    assert_eq!(verified["state"], "verified");
    let busy = service.lease().unwrap();
    assert_eq!(
        request("setup", local, false, "").await,
        (200, json!({"canInstall":false,"canOpen":false}))
    );
    drop(busy);
    for alias in [
        "%69nstall",
        "open/",
        "setup/../open",
        "open%2f",
        "install?confirm=true",
    ] {
        assert_ne!(request(alias, "192.0.2.1:80", false, yes).await.0, 200);
    }
    for action in ["install", "open"] {
        for bad in [
            "",
            "{}",
            "[true]",
            r#"{"confirm":false}"#,
            r#"{"confirm":true,"path":"x"}"#,
            r#"{"confirm":true,"confirm":true}"#,
        ] {
            let (status, v) = request(action, local, false, bad).await;
            assert_eq!(
                (status, &v["code"]),
                (400, &json!("dictation-setup-invalid"))
            );
        }
        let lease = service.lease().unwrap();
        assert_eq!(request(action, local, false, yes).await.0, 429);
        drop(lease);
        assert_eq!(
            request(action, local, false, yes).await.1["code"],
            format!("dictation-{action}-unavailable")
        );
        assert_ne!(
            request(&format!("{action}?path=x"), local, false, yes)
                .await
                .0,
            200
        );
    }
    let snapshot = service.snapshot(false).unwrap();
    assert_eq!(snapshot["state"], "verified");
    assert_eq!(snapshot["models"], verified["models"]);
    assert_eq!(snapshot["lastRun"], verified["lastRun"]);
    assert_eq!(std::fs::read(_temp.path().join("probes")).unwrap(), b"1");
    std::fs::remove_file(service.engine_override.as_ref().unwrap()).unwrap();
    assert_eq!(request("open", local, false, yes).await.0, 409);
    assert!(service.snapshot(false).unwrap().get("lastRun").is_none());
}

#[tokio::test]
async fn setup_remembered_device_revoked_during_confirmation() {
    use crate::web_identity;
    use axum::extract::ConnectInfo;
    let (temp, app, _) = fixture().await;
    let state = temp.path().join("state");
    let devices = Directory::open_root(&state).unwrap();
    let token = web_identity::token();
    let data = json!([{"id":format!("local-{}",uuid::Uuid::new_v4()),"name":"Browser",
        "createdAt":"2026-01-01T00:00:00Z","expiresAt":web_identity::expiry().unwrap(),
        "hash":web_identity::local_digest(&token,&app.host)}]);
    devices
        .write("local-devices.json", data.to_string().as_bytes())
        .unwrap();
    app.browser_identity(web_identity::Identity::default().with_local_state(state.clone()));
    let body = futures_util::stream::once(async move {
        std::fs::write(state.join("local-devices.json"), "[]").unwrap();
        Ok::<_, std::io::Error>(r#"{"confirm":true}"#)
    });
    let request = HttpRequest::post("/api/dictation/install")
        .header("host", &app.host)
        .header("origin", format!("http://{}", app.host))
        .header("cookie", format!("deck_device_1234={token}"))
        .header("content-type", "application/json")
        .extension(ConnectInfo(
            "127.0.0.1:2345".parse::<std::net::SocketAddr>().unwrap(),
        ))
        .body(Body::from_stream(body))
        .unwrap();
    let res = crate::server::router(app).oneshot(request).await.unwrap();
    let bytes = to_bytes(res.into_body(), 8192).await.unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap()["code"],
        "device-required"
    );
}
