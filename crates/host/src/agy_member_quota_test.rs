use super::*;

#[tokio::test]
async fn member_quota_after_settlement() {
    for action in ["member-quota-empty", "member-quota-success"] {
        let dir = fixture();
        run_case(dir.path(), action).await;
    }
}

pub(super) async fn exercise(host: &App, browser: &Browser, dir: &Path, action: &str) {
    let (role, prompt, expected) = if action == "member-quota-empty" {
        ("quality", "Delegate fixture quality review", Phase::Failed)
    } else {
        ("apply-deep", "Delegate freshness member", Phase::Completed)
    };
    let mut members = json!({"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"}});
    members[role] = json!({"runnerId":"agy","modelId":"gemini-3.8-flash","thinking":"low"});
    browser
        .request(
            "POST",
            "/api/sessions",
            json!({
                "api":API,"id":SESSION,"title":"Member quota","members":members
            }),
        )
        .await;
    std::fs::write(dir.join("drive-lead"), "").unwrap();
    std::fs::write(dir.join("hold-quota"), "").unwrap();
    browser.send("quota-delegate", prompt, false).await;
    receipt(host, "quota-delegate", |r| r.phase == Phase::Completed).await;
    let task = wait(|| {
        host.store
            .lock()
            .unwrap()
            .tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.attempts.last().is_some_and(|a| a.settled_ms.is_some()))
    })
    .await;
    let attempt = task.attempts.last().unwrap();
    assert_eq!(attempt.phase, expected, "{}", attempt.detail);
    if expected == Phase::Failed {
        assert!(attempt.report.is_none());
        assert_eq!(
            attempt.context.observation.as_ref().unwrap().tokens,
            Some(21260)
        );
    }
    let eligible = |a: &deck2_shared::TaskAttempt| crate::quota::eligible_agy_member(&task, a);
    assert!(eligible(attempt));
    let mut changed = attempt.clone();
    changed.acknowledgment_ms = None;
    assert!(!eligible(&changed));
    let mut changed = attempt.clone();
    changed.cancel_requested = true;
    assert!(!eligible(&changed));
    let mut changed = attempt.clone();
    changed.phase = Phase::Uncertain;
    assert!(!eligible(&changed));
    changed.phase = Phase::Failed;
    if let Some(usage) = &mut changed.context.observation {
        usage.attempt = "previous".into();
        assert!(!eligible(&changed));
    }
    changed.context.observation = None;
    assert!(!eligible(&changed));
    timeout(Duration::from_secs(4), async {
        while wire(dir, "quota").is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("settled member did not trigger quota probe");
    browser.send("quota-next", "queued", true).await;
    receipt(host, "quota-next", |r| r.phase == Phase::Completed).await;
    let state = browser.request("GET", "/api/quota", Value::Null).await;
    assert_eq!(state["runners"]["agy"]["refreshing"], true);
    // Model a burst during the held probe, with the cooldown already expired.
    host.agy_quota_runtime
        .lock()
        .unwrap()
        .expire_cooldown_for_test();
    // Sign-in overlaps the trailing request until the first query settles.
    if expected == Phase::Completed {
        host.active
            .lock()
            .unwrap()
            .insert("login:fixture".into(), tokio::sync::watch::channel(false).0);
    }
    for _ in 0..3 {
        crate::quota::refresh_agy_after_member(host.clone(), task.id.clone(), attempt.id.clone());
    }
    std::fs::remove_file(dir.join("hold-quota")).unwrap();
    if expected == Phase::Completed {
        wait(|| {
            (!host
                .active
                .lock()
                .unwrap()
                .contains_key(crate::quota::AGY_REFRESH_KEY))
            .then_some(())
        })
        .await;
        assert_eq!(wire(dir, "quota"), [Value::Null]);
        host.clear_active("login:fixture");
    }
    wait(|| {
        (wire(dir, "quota").len() >= 2
            && !host
                .active
                .lock()
                .unwrap()
                .contains_key(crate::quota::AGY_REFRESH_KEY))
        .then_some(())
    })
    .await;
    assert_eq!(wire(dir, "quota"), [Value::Null, Value::Null]);
    let state = browser.request("GET", "/api/quota", Value::Null).await;
    assert_eq!(
        state["runners"]["agy"]["snapshot"]["windows"][0]["usedPercent"],
        8.0
    );
}
