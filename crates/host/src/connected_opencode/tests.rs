use super::*;

fn selection(id: &str, thinking: Option<&str>) -> MemberAssignment {
    MemberAssignment {
        runner_id: "opencode".into(),
        model_id: id.into(),
        thinking: thinking.map(str::to_owned),
    }
}
fn inventory() -> Vec<Model> {
    vec![
        Model {
            provider: "a".into(),
            model: "model/revision".into(),
            variants: vec!["deep".into(), "fast/native".into()],
        },
        Model {
            provider: "b".into(),
            model: "model/revision".into(),
            variants: vec!["slow".into()],
        },
    ]
}
fn turn() -> Turn {
    Turn::new(Invocation {
        session: "ses_native_opaque".into(),
        message: "msg_caller".into(),
        agent: "deck-apply-deep".into(),
    })
    .unwrap()
}
fn claim(t: &mut Turn) -> PromptDispatch {
    t.claim(
        &resolve(
            &inventory(),
            &selection("a/model/revision", Some("fast/native")),
        )
        .unwrap(),
        vec![json!({"type":"text","text":"Execute fixture"})],
        |_| Ok(()),
    )
    .unwrap()
}

// Protects OPENCODE-01. Native inventory is the oracle, including a provider
// literally named opencode; fail on alias ambiguity or separator truncation.
#[test]
fn catalog_preserves_ids_variants_and_refuses_ambiguous_legacy_aliases() {
    let mut models = inventory();
    let a = resolve(
        &models,
        &selection("opencode/a/model/revision", Some("fast/native")),
    )
    .unwrap();
    assert_eq!(
        (&*a.provider, &*a.model, a.variant.as_deref()),
        ("a", "model/revision", Some("fast/native"))
    );
    assert_eq!(
        resolve(&models, &selection("b/model/revision", Some("off")))
            .unwrap()
            .variant,
        None
    );
    for (id, level) in [
        ("missing/model", None),
        ("a/model/revision", Some("slow")),
        ("a/model/revision", Some("")),
    ] {
        assert!(resolve(&models, &selection(id, level)).is_err());
    }
    models.push(Model {
        provider: "opencode".into(),
        model: "a/model/revision".into(),
        variants: vec![],
    });
    assert!(resolve(&models, &selection("opencode/a/model/revision", None)).is_err());
    assert!(
        resolve(
            &models,
            &MemberAssignment {
                runner_id: "codex".into(),
                model_id: "a/model/revision".into(),
                thinking: None
            }
        )
        .is_err()
    );
}

#[test]
fn catalog_is_all_or_nothing_with_bounded_untrusted_records() {
    for text in [
        "a/m\n{}",
        "a/m\n{\"providerID\":\"b\",\"variants\":{}}\n",
        "a/m\n{\"a\":\"b/c\"}\n",
        "a/m\n{\"providerID\":\"a\",\"variants\":[]}\n",
        "a/m\na/m\n",
        "a/m\n\nb/m\n",
        "a/m\ntrailing-log",
        "a/m\nleading space",
        "a/bad\\nname",
        "a/m with space",
        "/m",
        "a/",
        "plain-without-slash",
    ] {
        assert!(parse_models(text).is_err(), "{text}");
    }
    assert!(parse_models(&"x".repeat(MAX_BODY + 1)).is_err());
    assert!(parse_models("").unwrap().is_empty());
    assert!(parse_models("   \n  ").unwrap().is_empty());
}

#[test]
fn acp_turn_separates_session_turn_and_prompt_request_ids() {
    let mut t = turn();
    let dispatch = claim(&mut t);
    assert_eq!(dispatch.session, "ses_native_opaque");
    t.record_request_id(7).unwrap();
    assert_eq!(t.prompt_request_id(), Some(7));
    assert_eq!(t.record_request_id(8), Err(Failure::AlreadyDispatched));
    assert!(t.accept_update(&json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {"sessionId": "ses_native_opaque", "update": {"sessionUpdate": "agent_message_chunk"}}
    })));
    assert!(!t.accept_update(&json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {"sessionId": "ses_other", "update": {"sessionUpdate": "agent_message_chunk"}}
    })));
    assert!(!t.accept_update(&json!({
        "jsonrpc": "2.0",
        "id": 99,
        "method": "session/update",
        "params": {"sessionId": "ses_native_opaque"}
    })));
    // Wrong response ID closes the turn and invalidates further updates.
    assert_eq!(
        t.finish_response(&json!({"jsonrpc":"2.0","id":8,"result":{"stopReason":"end_turn"}})),
        Err(Failure::Uncorrelated)
    );
    assert!(!t.accept_update(&json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {"sessionId": "ses_native_opaque"}
    })));
}

#[test]
fn acp_turn_refuses_retry_and_persistence_failure_sends_nothing() {
    let mut t = turn();
    let s = resolve(&inventory(), &selection("a/model/revision", None)).unwrap();
    assert!(matches!(
        t.claim(
            &s,
            vec![json!({"type":"text","text":"fixture"})],
            |_| Err("storage failure".into())
        ),
        Err(Failure::Persistence)
    ));
    let _dispatch = t
        .claim(
            &s,
            vec![json!({"type":"text","text":"fixture"})],
            |_| Ok(()),
        )
        .unwrap();
    assert!(matches!(
        t.claim(
            &s,
            vec![json!({"type":"text","text":"retry"})],
            |_| panic!("must not retry")
        ),
        Err(Failure::AlreadyDispatched)
    ));
}

#[test]
fn acp_turn_bounds_permission_and_tool_call_ids() {
    let mut t = turn();
    assert!(t.admit_wire_id("perm_1"));
    assert!(!t.admit_wire_id("perm_1"));
    assert!(t.admit_tool_call_id("call_1"));
    assert!(!t.admit_tool_call_id("call_1"));
    for i in 1..MAX_PERMISSION_IDS {
        assert!(t.admit_wire_id(&format!("p_{i}")));
    }
    assert!(!t.admit_wire_id("overflow"));
}

#[test]
fn acp_permission_outcome_never_promotes_to_always_or_ambiguous_ids() {
    let options = json!([
        {"optionId": "allow_once", "kind": "allow_once"},
        {"optionId": "allow_always", "kind": "allow_always"},
        {"optionId": "reject_once", "kind": "reject_once"},
    ]);
    assert_eq!(
        unique_allow_once_id(&options),
        Some("allow_once")
    );
    assert_eq!(
        acp_permission_outcome(&options, true),
        json!({"outcome":{"outcome":"selected","optionId":"allow_once"}})
    );
    assert_eq!(
        acp_permission_outcome(&options, false),
        json!({"outcome":{"outcome":"selected","optionId":"reject_once"}})
    );
    // Missing, invalid, duplicate optionId, and multiple allow_once entries all cancel
    // while preserving reject_once deny behavior when reject_once is uniquely valid.
    let long_id = "a".repeat(129);
    for invalid_allow in [
        json!([
            {"optionId": "allow_always", "kind": "allow_always"},
            {"optionId": "reject_once", "kind": "reject_once"},
        ]),
        json!([
            {"optionId": "", "kind": "allow_once"},
            {"optionId": "reject_once", "kind": "reject_once"},
        ]),
        json!([
            {"optionId": "bad id", "kind": "allow_once"},
            {"optionId": "reject_once", "kind": "reject_once"},
        ]),
        json!([
            {"optionId": "bad\nid", "kind": "allow_once"},
            {"optionId": "reject_once", "kind": "reject_once"},
        ]),
        json!([
            {"optionId": long_id, "kind": "allow_once"},
            {"optionId": "reject_once", "kind": "reject_once"},
        ]),
        json!([
            {"optionId": 123, "kind": "allow_once"},
            {"optionId": "reject_once", "kind": "reject_once"},
        ]),
        json!([
            {"optionId": "once_a", "kind": "allow_once"},
            {"optionId": "once_b", "kind": "allow_once"},
            {"optionId": "reject_once", "kind": "reject_once"},
        ]),
    ] {
        assert_eq!(unique_allow_once_id(&invalid_allow), None, "{invalid_allow}");
        assert_eq!(
            acp_permission_outcome(&invalid_allow, true),
            json!({"outcome":{"outcome":"cancelled"}}),
            "{invalid_allow}"
        );
        assert_eq!(
            acp_permission_outcome(&invalid_allow, false),
            json!({"outcome":{"outcome":"selected","optionId":"reject_once"}}),
            "{invalid_allow}"
        );
    }
    let duplicate = json!([
        {"optionId": "same", "kind": "allow_once"},
        {"optionId": "same", "kind": "reject_once"},
    ]);
    assert_eq!(unique_allow_once_id(&duplicate), None);
    assert_eq!(
        acp_permission_outcome(&duplicate, true),
        json!({"outcome":{"outcome":"cancelled"}})
    );
    assert_eq!(
        acp_permission_outcome(&duplicate, false),
        json!({"outcome":{"outcome":"cancelled"}})
    );
    assert_eq!(
        acp_permission_outcome(&Value::Null, false),
        json!({"outcome":{"outcome":"cancelled"}})
    );
}

#[test]
fn acp_response_classifies_auth_missing_session_and_protocol_errors() {
    assert_eq!(
        acp_response(
            &json!({"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"auth required"}}),
            1
        ),
        Err(Failure::Authentication)
    );
    assert_eq!(
        acp_response(
            &json!({"jsonrpc":"2.0","id":2,"error":{"code":-32602,"message":"Session not found"}}),
            2
        ),
        Err(Failure::MissingSession)
    );
    assert_eq!(
        acp_response(
            &json!({"jsonrpc":"2.0","id":3,"error":{"code":-32602,"message":"bad model"}}),
            3
        ),
        Err(Failure::Rejected)
    );
    assert_eq!(
        acp_response(&json!({"jsonrpc":"2.0","id":4,"result":{"ok":true}}), 5),
        Err(Failure::Uncorrelated)
    );
    assert_eq!(
        acp_response(&json!({"jsonrpc":"2.0","id":6}), 6),
        Err(Failure::Protocol)
    );
    assert_eq!(
        acp_response(&json!({"jsonrpc":"2.0","id":7,"result":{"stopReason":"end_turn"}}), 7)
            .unwrap()["stopReason"],
        "end_turn"
    );
}

#[test]
fn images_use_validated_inline_acp_blocks_without_external_urls() {
    use base64::Engine;
    let t = turn();
    let s = resolve(&inventory(), &selection("a/model/revision", None)).unwrap();
    let bytes = include_bytes!("../../../../scripts/fixtures/ordinary-image.png");
    let valid = json!({
        "type": "image",
        "mimeType": "image/png",
        "data": base64::engine::general_purpose::STANDARD.encode(bytes),
    });
    let blocks = t.invocation.prompt_blocks(&s, vec![valid.clone()]).unwrap();
    assert_eq!(blocks[0], valid);
    for invalid in [
        json!({"type":"file","mime":"image/png","url":"https://example.invalid/image.png"}),
        json!({"type":"image","mimeType":"image/png","data":"broken"}),
        json!({"type":"image","mimeType":"image/jpeg","data":base64::engine::general_purpose::STANDARD.encode(bytes)}),
        json!({"type":"image","mimeType":"image/png","data":base64::engine::general_purpose::STANDARD.encode(bytes),"url":"https://example.invalid"}),
    ] {
        assert!(t.invocation.prompt_blocks(&s, vec![invalid]).is_err());
    }
}

// Issue #15: v2 models emits plain provider/model lines, without verbose JSON.
#[test]
fn v2_plain_catalog_preserves_provider_and_nested_model_ids() {
    let models = parse_models("alpha/model/revision\r\nbeta/model\n").unwrap();
    assert_eq!(
        models.iter().map(Model::id).collect::<Vec<_>>(),
        ["alpha/model/revision", "beta/model"]
    );
    assert!(models.iter().all(|m| m.variants.is_empty()));
    assert_eq!(parse_models("alpha/model").unwrap()[0].id(), "alpha/model");
    for invalid in [
        "alpha/model\nalpha/model",
        "alpha/model\nlog message",
        "/model",
        "alpha/",
        "alpha/a b",
    ] {
        assert!(parse_models(invalid).is_err(), "{invalid}");
    }
}

#[test]
fn version_policy_accepts_v2_and_explains_upgrade_for_v1() {
    for ok in ["2.6.7", "2.0.0\n", "opencode 2.6.7", "v2.6.7"] {
        let parsed = require_v2_version(ok).unwrap();
        assert_eq!(parsed.major, 2, "{ok}");
        assert!(supported_version_label(&parsed.to_string()));
    }
    assert!(supported_version_label(VERSION_FAMILY));
    let v1_err = require_v2_version("1.19.1").unwrap_err();
    assert!(v1_err.contains("1.19.1"), "{v1_err}");
    assert!(v1_err.contains("2.x"), "{v1_err}");
    assert!(v1_err.contains("upgrade"), "{v1_err}");
    assert!(!supported_version_label("1.19.1"));
    for bad in [
        "",
        "3.0.0",
        "0.9.0",
        "not-a-version",
        "2.6.7\nextra",
        "secret-token",
    ] {
        let err = require_v2_version(bad).unwrap_err();
        assert!(err.contains("2.x"), "{bad}: {err}");
        assert!(!err.contains("secret-token"), "{bad}: {err}");
    }
}

#[test]
fn admitted_requires_v2_acp_qualification_and_rejects_legacy() {
    let hex = "a".repeat(64);
    let make = |protocol: &str, version: &str, qualification: &str| {
        let executable = deck2_shared::RunnerBinding {
            path: "/tmp/opencode".into(),
            executable: hex.clone(),
            ownership: "external_unknown".into(),
            model: None,
            qualification: qualification.into(),
            catalog: None,
        };
        let native = deck2_shared::NativeBinding {
            runner: deck2_shared::NativeRunner::Opencode,
            protocol: protocol.into(),
            version: version.into(),
            executable: executable.clone(),
            storage: hex.clone(),
            configuration: hex.clone(),
            role: hex.clone(),
        };
        deck2_shared::AdmissionSnapshot {
            native: Some(native),
            project: deck2_shared::ProjectBinding {
                id: "proj".into(),
                root: "/tmp/project".into(),
                identity: None,
            },
            session_contract: Some(deck2_shared::SessionContract {
                grants_revoked_at: 0,
                version: 1,
                revision: 1,
                members: BTreeMap::from([("lead".into(), selection("a/model/revision", None))]),
                approvals: "relay".into(),
                generation: 1,
                lead_task: "lead".into(),
            }),
            selection: None,
            cbm: None,
            runner: Some(executable),
            helper: None,
            codex_executable: None,
            revision: 1,
            definitions: Vec::new(),
            investigator: None,
            exclusions: Vec::new(),
            delivery_observed: false,
        }
    };
    assert!(admitted(&make(PROTOCOL, VERSION_FAMILY, QUALIFICATION)));
    assert!(admitted(&make(PROTOCOL, "2.6.7", QUALIFICATION)));
    assert!(!admitted(&make("http-sse", VERSION_FAMILY, QUALIFICATION)));
    assert!(!admitted(&make(
        "http-sse",
        "2.6.7",
        "deck2-opencode-2.x-http-sse-v1"
    )));
    assert!(!admitted(&make(PROTOCOL, "1.19.1", QUALIFICATION)));
    assert!(!admitted(&make(
        "http-sse",
        "1.19.1",
        "deck2-opencode-1.19.1-http-sse-v1"
    )));
    assert!(!admitted(&make(
        PROTOCOL,
        "2.6.7",
        "deck2-opencode-1.19.1-http-sse-v1"
    )));
}

// Protects: OpenCode steering capability is read strictly from top-level
// initialize result._meta.steering.supported === true.
#[test]
fn steering_capability_requires_top_level_meta_boolean_true() {
    assert!(steering_supported(&json!({
        "protocolVersion": 1,
        "_meta": {"steering": {"supported": true}}
    })));
    for absent in [
        json!({"protocolVersion": 1}),
        json!({"protocolVersion": 1, "_meta": {}}),
        json!({"protocolVersion": 1, "_meta": {"steering": {"supported": false}}}),
        json!({"protocolVersion": 1, "_meta": {"steering": {"supported": "true"}}}),
        json!({"protocolVersion": 1, "_meta": {"steering": {"supported": 1}}}),
        json!({"protocolVersion": 1, "agentCapabilities": {"_meta": {"steering": {"supported": true}}}}),
    ] {
        assert!(!steering_supported(&absent), "{absent}");
    }
}

// Protects: only exact correlated outcome == "injected" is Accepted; explicit
// non-delivery is Rejected; ambiguous, malformed, or mismatched replies are Uncertain.
#[test]
fn steering_reply_classification_strictly_matches_contract() {
    use deck2_shared::SteeringState;
    assert_eq!(
        steering_reply_state(
            &json!({"jsonrpc": "2.0", "id": 5, "result": {"outcome": "injected"}}),
            5,
            "ses_1"
        ),
        SteeringState::Accepted
    );
    assert_eq!(
        steering_reply_state(
            &json!({"jsonrpc": "2.0", "id": 5, "result": {"outcome": "injected", "sessionId": "ses_1"}}),
            5,
            "ses_1"
        ),
        SteeringState::Accepted
    );
    for rejected in [
        json!({"jsonrpc": "2.0", "id": 5, "result": {"outcome": "noRunningTurn"}}),
        json!({"jsonrpc": "2.0", "id": 5, "result": {"outcome": "promptRequired"}}),
        json!({"jsonrpc": "2.0", "id": 5, "error": {"code": -32601, "message": "not found"}}),
        json!({"jsonrpc": "2.0", "id": 5, "error": {"code": -32602, "message": "invalid params"}}),
    ] {
        assert_eq!(
            steering_reply_state(&rejected, 5, "ses_1"),
            SteeringState::Rejected,
            "{rejected}"
        );
    }
    for uncertain in [
        json!({"jsonrpc": "2.0", "id": 6, "result": {"outcome": "injected"}}),
        json!({"jsonrpc": "2.0", "id": 5, "method": "session/update", "result": {"outcome": "injected"}}),
        json!({"jsonrpc": "2.0", "id": 5, "result": {"outcome": "injected", "sessionId": "ses_other"}}),
        json!({"jsonrpc": "2.0", "id": 5, "result": {"outcome": "injected"}, "error": {"code": -32602}}),
        json!({"jsonrpc": "2.0", "id": 5, "result": {"outcome": "queued"}}),
        json!({"jsonrpc": "2.0", "id": 5, "result": {"outcome": true}}),
        json!({"jsonrpc": "2.0", "id": 5, "result": {}}),
        json!({"jsonrpc": "2.0", "id": 5, "error": {"code": -32602}}),
        json!({"jsonrpc": "2.0", "id": 5, "error": {"code": -32601, "message": 1}}),
        json!({"jsonrpc": "2.0", "id": 5, "error": {"code": -32603, "message": "internal"}}),
        json!({"jsonrpc": "2.0", "id": 5, "error": {"code": -32000, "message": "server error"}}),
        json!({"jsonrpc": "1.0", "id": 5, "result": {"outcome": "injected"}}),
    ] {
        assert_eq!(
            steering_reply_state(&uncertain, 5, "ses_1"),
            SteeringState::Uncertain,
            "{uncertain}"
        );
    }
}

// Protects: queued steering text starting with `/` is prefixed with the host
// input reference so OpenCode cannot treat it as a slash command.
#[test]
fn steering_prompt_text_prefixes_host_reference_without_slash_prefix() {
    let input = deck2_shared::SteeringReceipt {
        command: deck2_shared::SteeringCommand {
            id: "11111111-1111-1111-1111-111111111111".into(),
            session: "ses".into(),
            thread_id: "ses_1".into(),
            expected_turn_id: "msg_1".into(),
            text: "/help check".into(),
        },
        state: deck2_shared::SteeringState::Pending,
        admitted_ms: 1,
        queued_source: Some(deck2_shared::QueuedSteeringSource {
            id: "queued-1".into(),
            attempt: "attempt-1".into(),
        }),
        resend_requested: false,
    };
    let text = steering_prompt_text(&input, "lead-attempt");
    assert!(!text.starts_with('/'));
    assert!(text.contains("promptId=queued-1"));
    assert!(text.contains("steeringId=11111111-1111-1111-1111-111111111111"));
    assert!(text.contains("task attempt=attempt-1"));
    assert!(text.ends_with("\nCurrent input: /help check"));
}
