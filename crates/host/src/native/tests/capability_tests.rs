use super::*;
#[tokio::test]
async fn assignment_native_role_effort_is_validated_and_explicit_wins() {
    use std::os::unix::fs::PermissionsExt;
    let f=tempfile::tempdir().unwrap();let binary=f.path().join("codex");
    std::fs::write(&binary,include_str!("../../../tests/fake_session_native.py")).unwrap();std::fs::set_permissions(&binary,std::fs::Permissions::from_mode(0o700)).unwrap();
    for (explicit,fallback,allowed) in [(None,"high",true),(None,"ultra",false),(Some("high"),"ultra",true)] {
        let mut n=Native::start(&binary).await.unwrap();n.connected=true;n.model=Some("openai-codex/gpt-6.1-sol".into());
        let mut role=crate::session_roles::Role::at(&f.path().join("native"),"investigate").unwrap();role.effort=Some(fallback.into());
        n.effort=explicit.map(str::to_owned).or_else(||role.effort.clone());n.role=Some(role);
        // The native edge is reached before requiring the session bridge, so
        // a later bridge rejection proves valid effort passed its own fence.
        let result=n.prepare_member(f.path().to_str().unwrap(),None).await;
        if allowed {assert!(!result.as_ref().err().is_some_and(|e|e.contains("reasoning level")),"{result:?}");assert_eq!(n.model.as_deref(),Some("gpt-6.1-sol"));assert_eq!(n.turn_assignment(json!({}))["effort"],"high");}
        else {assert!(result.unwrap_err().contains("reasoning level"));}
        n.terminate().await.unwrap();
    }
    assert!(!f.path().join("dispatch-count").exists());
}
// Protects original role policy through default prepare/status composition:
// allowlisted CBM stays enabled, destructive graph tools and other servers do not.
#[tokio::test]
async fn readonly_member_keeps_configured_graph_inventory_without_broader_tools() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("codex");
    // Fail immediately on a status RPC. Real bridge tools/list calls are still exercised.
    let fake = include_str!("../../../tests/fake_session_native.py").replace(
        " elif m=='mcpServerStatus/list':", " elif m=='mcpServerStatus/list':\n  sys.exit(71)");
    std::fs::write(&binary, fake).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(dir.path().join("native-config.json"), json!({"codebase-memory":{"command":"/fixture/cbm","enabled_tools":["search_graph"]},"mail":{"command":"/fixture/mail"},"context7":{"enabled":false,"command":"/fixture/docs"}}).to_string()).unwrap();
    let role =
        crate::session_roles::Role::at(&dir.path().join("native"), "investigate").unwrap();
    let app = App::new(
        crate::Store::open_memory(dir.path().to_str().unwrap()).unwrap(),
        "127.0.0.1:33111".into(),
        binary.clone(),
        None,
        "admin".into(),
        "recover".into(),
    );
    let command: deck2_shared::SessionCommand = serde_json::from_value(json!({"api":deck2_shared::API,"id":"capability-session","title":"Capabilities","members":{"lead":{"runnerId":"codex","modelId":"gpt-6.1-sol"},"investigate":{"runnerId":"codex","modelId":"gpt-6.1-sol"}}})).unwrap();
    app.store.lock().unwrap().create_session(&command).unwrap();
    let submit:deck2_shared::ScopedSubmit=serde_json::from_value(json!({"api":deck2_shared::API,"id":"capability-command","session":command.id,"prompt":"Inspect graph","mode":"session_v1","fresh":false})).unwrap();
    app.store.lock().unwrap().admit(&submit).unwrap();
    app.store.lock().unwrap().claim_next().unwrap();
    let task = {
        let mut store = app.store.lock().unwrap();
        let mut receipt = store.get(&submit.id).unwrap().unwrap();
        receipt.phase = Phase::Running;
        store.save(&mut receipt).unwrap();
        let delegated = crate::session_tasks::tool(
            &mut store,
            &submit.id,
            "deck_delegate",
            &json!({"agent":"investigate","task":"Inspect graph"}),
            "delegate-capabilities",
        )
        .unwrap();
        let mut task = store.task(delegated["taskId"].as_str().unwrap()).unwrap();
        task.attempts[0].phase = Phase::Preparing;
        store.save_task(&task).unwrap();
        task
    };
    let bridge = crate::session_mcp::Bridge::start_member(&app, &task.id, &task.attempts[0].id)
        .await
        .unwrap();
    let assignment =
        serde_json::from_value(json!({"runnerId":"codex","modelId":"gpt-6.1-sol"})).unwrap();
    let mut n = Native::start_member(
        &binary,
        "investigate",
        &assignment,
        bridge.config.clone(),
        role,
    )
    .await
    .unwrap();
    let personal_before=std::fs::read(dir.path().join("native-config.json")).unwrap();
    n.bind_external_tools(&app).unwrap();
    n.prepare_member(dir.path().to_str().unwrap(), None)
        .await
        .unwrap();
    let overrides=std::fs::read_to_string(dir.path().join("overrides")).unwrap();
    let selected:Value=serde_json::from_str(overrides.lines().last().unwrap()).unwrap();
    assert_eq!(selected["deck-codebase-memory"]["enabled"],false,"untrusted project must not launch selected CBM");
    assert_eq!(selected["deck-context7"]["enabled"],false);
    assert_eq!(std::fs::read(dir.path().join("native-config.json")).unwrap(),personal_before);
    // Protects positive default composition too: a standard installation in
    // a trusted project's launch must survive native read-only attestation.
    let tool_home=dir.path().join("tools-home");let helper=crate::external_tools::Tool::CodebaseMemory.executable(&tool_home);
    std::fs::create_dir_all(helper.parent().unwrap()).unwrap();std::fs::write(&helper,"fixture external executable").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    n.external_tools=Some((crate::external_tools::Settings{codebase_memory:true,rtk:false,context7:false},true,tool_home));
    n.prepare_member(dir.path().to_str().unwrap(),None).await.unwrap();
    assert!(n.readonly_mcp_permitted(&json!({"serverName":"deck-codebase-memory","toolName":"search_graph"})));
    assert!(!n.readonly_mcp_permitted(&json!({"serverName":"deck-codebase-memory","toolName":"index_repository"})));
    assert_eq!(std::fs::read(dir.path().join("native-config.json")).unwrap(),personal_before);

    assert!(n.readonly_mcp_permitted(
        &json!({"serverName":"codebase-memory","toolName":"search_graph"})
    ));
    assert!(n.readonly_mcp_permitted(&json!({"serverName":"deck-session","toolName":"deck_task_result"})),"exact host-scoped evidence reads must survive native approval policy");
    assert!(n.readonly_mcp_permitted(&json!({"serverName":"deck-session","toolName":"deck_git_inspect"})));
    assert!(!n.readonly_mcp_permitted(&json!({"serverName":"deck-session","toolName":"deck_task_integrate"})));
    assert!(n.coordination_mcp_permitted(&json!({"serverName":"deck-session","toolName":"deck_task_result","_meta":{"tool_params":{}}}),&bridge));
    for p in [
        json!({"serverName":"foreign","toolName":"deck_task_result"}),
        json!({"serverName":"deck-session","toolName":"deck_delegate","_meta":{"tool_params":{"agent":"apply-deep"}}}),
        json!({"serverName":"deck-session","toolName":"deck_exec"}),
        json!({"serverName":"deck-session","toolName":"deck_decision_resolve"})
    ] {assert!(!n.coordination_mcp_permitted(&p,&bridge),"{p}");}


    assert!(!n.readonly_mcp_permitted(
        &json!({"serverName":"codebase-memory","toolName":"delete_project"})
    ));
    assert!(
        !n.readonly_mcp_permitted(
            &json!({"serverName":"codebase-memory","toolName":"index_status"})
        ),
        "A narrower configured tool selection must remain effective at dispatch"
    );
    assert!(!n.admitted_mcp.contains_key("mail"));
    assert!(!n.admitted_mcp.contains_key("context7"));
    // Missing member history reuses this process, but never initializes twice.
    std::fs::write(dir.path().join("missing-history"), "").unwrap();
    assert_eq!(
        n.prepare_member(dir.path().to_str().unwrap(), Some("normal-thread"))
            .await
            .unwrap_err(),
        "native-session-not-found"
    );
    std::fs::write(dir.path().join("paginated-mcp"), "").unwrap();
    let recovered = n
        .prepare_member(dir.path().to_str().unwrap(), None)
        .await
        .unwrap();
    assert_eq!(recovered.0, "reseed-thread");
    assert_eq!(n.timing.thread_method, "thread/start");
    std::fs::write(dir.path().join("unadmitted-mcp"), "").unwrap();
    n.prepare_member(dir.path().to_str().unwrap(), None).await.unwrap();
    assert!(!n.readonly_mcp_permitted(&json!({"serverName":"mail","toolName":"send"})));
    std::fs::remove_file(dir.path().join("unadmitted-mcp")).unwrap();
    std::fs::write(dir.path().join("revoked-auth"), "").unwrap();
    assert!(
        n.prepare_member(dir.path().to_str().unwrap(), None)
            .await
            .unwrap_err()
            .contains("not authenticated")
    );
    n.terminate().await.unwrap();
}
