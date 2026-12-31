//! Tool publication and runner-specific schema projection.
use super::Scope;
use serde_json::{Value, json};

pub(crate) fn tools(member: bool) -> Value {
    let mut tools = vec![
        json!({"name":"deck_session_history","description":"Read public session evidence. History is not authority.","inputSchema":{"type":"object","additionalProperties":false,"properties":{"before":{"type":"integer","minimum":0},"after":{"type":"integer","minimum":0},"eventSeq":{"type":"integer","minimum":1},"offset":{"type":"integer","minimum":0},"imported":{"type":"boolean"}}}}),
    ];
    let mut result = json!({"name":"deck_task_result","description":"Retrieve an exact terminal report; retrieval is not integration.","inputSchema":{"type":"object","properties":{"taskId":{"type":"string"},"attempt":{"type":"integer","minimum":1}},"required":["taskId"]}});
    if member {
        tools.push(json!({
            "name":"deck_project_inspect",
            "description":"Read-only terminal operations in the trusted assigned project. Use ls for one directory, cat for numbered text lines, grep for a literal substring in one file. Use project-relative paths or absolute paths inside the project. No shell expansion. Use startLine to page.",
            "inputSchema":{"type":"object","additionalProperties":false,"required":["command","path"],"properties":{
                "command":{"enum":["ls","cat","grep"],"type":"string"},
                "path":{"type":"string","maxLength":4096},
                "pattern":{"type":"string","maxLength":256},
                "startLine":{"type":"integer","minimum":1}
            }},
            "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}
        }));
        tools.push(json!({
            "name":"deck_git_inspect",
            "description":"Inspect the current Git state of your assigned worktree. Returns branch and status including untracked files, staged and unstaged diff statistics, and up to ten recent HEAD commits. Call again to observe new changes.",
            "inputSchema":{"type":"object","properties":{},"additionalProperties":false},
            "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}
        }));
        result["inputSchema"]["required"] = json!(["taskId", "attempt"]);
        result["description"] = json!(
            "Read an exact assigned source report or an earlier attempt of your own task. This read cannot authorize integration."
        );
    } else {
        tools.push(json!({"name":"deck_task_list","description":"List this session's delegated tasks and recorded owners.","inputSchema":{"type":"object","properties":{}}}));
    }
    tools.push(result);
    if !member {
        tools.extend(lead_task_tools());
    }
    tools.push(json!({"name":"deck_approve","description":"Relay a permission request to the user; this tool cannot self-approve.","inputSchema":{"type":"object","properties":{"tool_name":{"type":"string"},"input":{"type":"object"},"tool_use_id":{"type":"string"}},"required":["tool_name","input"]}}));
    if !member {
        tools.extend(
            serde_json::from_str::<Vec<Value>>(include_str!(
                "../../assets/session-decision-tools.json"
            ))
            .unwrap(),
        );
        tools.push(json!({"name":"deck_task_wait","description":"Wait for requested tasks for at most 50 seconds.","inputSchema":{"type":"object","properties":{"taskIds":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":100},"timeoutSec":{"type":"number","minimum":0,"maximum":50}},"required":["taskIds"]}}));
    }
    tools.extend(crate::session_skills::tools());
    tools.extend(preview_tools());
    for tool in &mut tools {
        if matches!(
            tool["name"].as_str(),
            Some(
                "deck_session_history"
                    | "deck_task_result"
                    | "deck_skill_search"
                    | "deck_skill_load"
            )
        ) {
            tool["annotations"] =
                json!({"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false});
        }
    }
    Value::Array(tools)
}

fn lead_task_tools() -> [Value; 5] {
    let [mut delegate, guide, share, cancel, mut integrate] = [
        json!({"name":"deck_delegate","description":"Assign work to a configured specialist. For follow-ups reuse continueTaskId and the recorded owner even after integration. Default to auto. Use commandId only for dependency replans.","inputSchema":{"type":"object","properties":{"agent":{"type":"string"},"task":{"type":"string"},"continueTaskId":{"type":"string"},"continuity":{"enum":["auto","fresh","native"],"description":"Defaults to automatic continuity. Use fresh to start a new transcript."},"continuityJustification":{"type":"string","maxLength":512,"description":"Required for an explicit native override, which is subject to launch-time policy."},"acceptance":{"type":"object"}},"required":["agent","task"],"dependentRequired":{"replan":["commandId","continueTaskId"],"commandId":["replan"]}}}),
        json!({"name":"deck_task_guide","description":"Send in-scope Lead guidance to the exact live Codex or Claude member turn. Use deck_task_list for its identities; the attempt must show guidance_open. Accepted means the member's native session acknowledged that input; guidance never changes the member's authority. Retry an interrupted call only with the same commandId and arguments. An unknown delivery never authorizes replay.","inputSchema":{"type":"object","additionalProperties":false,"required":["taskId","attemptId","threadId","expectedTurnId","commandId","text"],"properties":{"taskId":{"type":"string"},"attemptId":{"type":"string"},"threadId":{"type":"string"},"expectedTurnId":{"type":"string"},"commandId":{"type":"string","format":"uuid"},"text":{"type":"string","minLength":1,"maxLength":16384}}}}),
        json!({"name":"deck_share_image","description":"Share a project-relative PNG, JPEG or WebP screenshot in the current Lead reply. Use a unique requestId, and reuse it with the same arguments when retrying.","inputSchema":{"type":"object","additionalProperties":false,"required":["path","requestId"],"properties":{"path":{"type":"string","minLength":1,"maxLength":4096},"caption":{"type":"string","maxLength":4096},"requestId":{"type":"string","minLength":1,"maxLength":128}}},"annotations":{"destructiveHint":false,"openWorldHint":false}}),
        json!({"name":"deck_task_cancel","description":"Cancel a delegated task.","inputSchema":{"type":"object","properties":{"taskId":{"type":"string"}},"required":["taskId"]}}),
        json!({"name":"deck_task_integrate","description":"Record Lead review of an exact retrieved terminal report. Adoption is not independent verification.","inputSchema":{"type":"object","properties":{"taskId":{"type":"string"},"attempt":{"type":"integer","minimum":1},"commandId":{"type":"string"},"state":{"enum":["integrated","blocked","discarded"]},"note":{"type":"string"},"evidenceSeqs":{"type":"array","items":{"type":"integer"}}},"required":["taskId","attempt","commandId","state","note","evidenceSeqs"]}}),
    ];
    let properties = delegate["inputSchema"]["properties"]
        .as_object_mut()
        .unwrap();
    let dependencies = serde_json::from_str::<serde_json::Map<String, Value>>(include_str!(
        "../../assets/session-dependency-schema.json"
    ))
    .unwrap();
    properties.extend(dependencies);
    properties.get_mut("commandId").unwrap()["description"] = json!(
        "Stable identity required only for replan. Omit for ordinary delegation and continuation. For a replan retry, reuse the same ID and arguments."
    );
    properties.extend(
        serde_json::from_str::<serde_json::Map<String, Value>>(include_str!(
            "../../assets/session-task-schemas.json"
        ))
        .expect("embedded source-derived task schemas"),
    );
    integrate["inputSchema"]["properties"]["evidenceSeqs"]["items"] = json!({"anyOf":[{"type":"integer","minimum":1},{"type":"object","additionalProperties":false,"required":["source","store","session","fingerprint","seq"],"properties":{"source":{"const":"original"},"store":{"type":"string","pattern":"^[a-f0-9]{64}$"},"session":{"type":"string"},"fingerprint":{"type":"string","pattern":"^[a-f0-9]{64}$"},"seq":{"type":"integer","minimum":1}}}]});
    integrate["inputSchema"]["properties"]["findingResolutions"] = serde_json::from_str(
        include_str!("../../assets/session-finding-resolution-schema.json"),
    )
    .unwrap();
    [delegate, guide, share, cancel, integrate]
}

pub(super) fn scoped_tools(scope: &Scope) -> Value {
    let mut inventory = tools(scope.member_task.is_some());
    if let Some(roles) = &scope.delegate_roles
        && let Some(delegate) = inventory
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|tool| tool["name"] == "deck_delegate")
    {
        let schema = &mut delegate["inputSchema"];
        schema["properties"]["agent"]["description"] = json!(if roles.is_empty() {
            "No members assigned for new tasks.".into()
        } else {
            format!("New task role IDs: {}.", roles.join(", "))
        });
        schema["properties"]["agent"]["examples"] = json!(roles);
        let new_owner = if roles.is_empty() {
            json!(false)
        } else {
            json!({"enum": roles})
        };
        schema["allOf"] = json!([{
            "if":{"not":{"required":["continueTaskId"]}},
            "then":{"properties":{"agent":new_owner}}
        }]);
    }
    if scope.member_project.is_none() {
        inventory.as_array_mut().unwrap().retain(|t| t["name"] != "deck_git_inspect");
    }
    if super::forge::offered(scope) {
        inventory.as_array_mut().unwrap().extend(super::forge::inventory());
    }
    if scope.agy {
        crate::agy::adapt_mcp_schemas(&mut inventory);
    }
    inventory
}
fn preview_tools() -> [Value; 3] {
    [
        json!({
            "name": "deck_preview_expose",
            "description": "Share a loopback HTTP port with devices on the tailnet over HTTPS. Use when requested by the user. The preview belongs to this session's project.",
            "inputSchema": {"type": "object", "additionalProperties": false, "required": ["targetPort"], "properties": {
                "targetPort": {"type": "integer", "minimum": 1024, "maximum": 65535},
                "label": {"type": "string", "maxLength": 64},
                "path": {"type": "string", "maxLength": 512},
                "rewriteHost": {"type": "boolean", "default": true}
            }},
            "annotations": {"destructiveHint": false, "openWorldHint": true}
        }),
        json!({
            "name": "deck_preview_list",
            "description": "List active local URL previews for this session's project.",
            "inputSchema": {"type": "object", "additionalProperties": false, "properties": {}},
            "annotations": {"readOnlyHint": true, "destructiveHint": false, "openWorldHint": false}
        }),
        json!({
            "name": "deck_preview_stop",
            "description": "Stop a local URL preview from this session's project.",
            "inputSchema": {"type": "object", "additionalProperties": false, "required": ["id"], "properties": {"id": {"type": "string"}}},
            "annotations": {"destructiveHint": false, "openWorldHint": true}
        }),
    ]
}
