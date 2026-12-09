#![cfg(target_os = "linux")]

use super::probes::{reap_orphaned_zombies, zombie_starttime};
use super::*;

#[test]
fn subreaper_reaps_orphaned_zombies_without_touching_excluded_pids() {
    assert_eq!(unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1) }, 0);
    // Spawn a parent that creates a grandchild in its own process group, prints its PID, and exits.
    let out = std::process::Command::new("/bin/sh")
        .args([
            "-c",
            "python3 -c 'import os,sys,time; pid=os.fork()\nif pid==0:\n os.setsid()\n time.sleep(0.05)\n os._exit(0)\nprint(pid)'",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    let grandchild: i32 = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while zombie_starttime(grandchild).is_none() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        zombie_starttime(grandchild).is_some(),
        "grandchild {grandchild} did not become a subreaper zombie"
    );

    let mut seen = std::collections::HashMap::new();
    let excluded = std::collections::HashSet::from([grandchild]);
    reap_orphaned_zombies(&excluded, &mut seen);
    reap_orphaned_zombies(&excluded, &mut seen);
    assert!(
        zombie_starttime(grandchild).is_some(),
        "excluded PID must not be reaped"
    );

    let empty = std::collections::HashSet::new();
    // First sweep records the zombie without reaping it immediately.
    reap_orphaned_zombies(&empty, &mut seen);
    assert!(seen.contains_key(&grandchild));
    // Second sweep reaps it cleanly.
    let reaped = reap_orphaned_zombies(&empty, &mut seen);
    assert!(reaped >= 1, "expected grandchild {grandchild} to be reaped");
    assert!(zombie_starttime(grandchild).is_none());
}
