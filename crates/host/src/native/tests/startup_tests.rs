use super::*;
use std::os::unix::fs::PermissionsExt;
// Protect successful qualification reuse and replacement rejection through the CLI edge.
#[tokio::test]
async fn qualification_reuses_identity_and_rejects_replacement() {
    // Maintenance intentionally invalidates the host-wide cache. Isolate this
    // lifetime from other concurrently executing maintenance fixtures.
    if std::env::var_os("DECK2_QUALIFICATION_TEST_CHILD").is_none() {
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "native::startup_tests::qualification_reuses_identity_and_rejects_replacement",
                "--test-threads=1",
            ])
            .env("DECK2_QUALIFICATION_TEST_CHILD", "1")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stdout)
        );
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("codex");
    let log = dir.path().join("probes");
    let script = format!(
        "#!/bin/sh\necho probe >> '{}'\necho codex-cli 0.166.0\n",
        log.display()
    );
    std::fs::write(&binary, &script).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    version(&binary).await.unwrap();
    version(&binary).await.unwrap();
    assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 1);
    invalidate_qualifications();
    version(&binary).await.unwrap();
    assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 2);
    let alternate = dir.path().join("alternate");
    std::fs::write(&alternate, script.replace("0.166.0", "0.000.0")).unwrap();
    std::fs::set_permissions(&alternate, std::fs::Permissions::from_mode(0o700)).unwrap();
    let link = dir.path().join("selected");
    std::os::unix::fs::symlink(&binary, &link).unwrap();
    version(&link).await.unwrap();
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&alternate, &link).unwrap();
    assert!(version(&link).await.is_err());
    std::fs::write(&binary, script.replace("0.166.0", "0.000.0")).unwrap();
    assert!(version(&binary).await.is_err());
    std::fs::write(&binary, script).unwrap();
    version(&binary).await.unwrap();
    std::fs::remove_file(&binary).unwrap();
    assert!(version(&binary).await.is_err());
}
