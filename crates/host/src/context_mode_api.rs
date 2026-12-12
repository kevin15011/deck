use super::{
    lifecycle::{self, Operation, Snapshot},
    *,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub(super) api: u32,
    pub(super) action: Operation,
}

fn success(snapshot: Snapshot) -> Response {
    let Snapshot {
        report,
        desired,
        pending,
    } = snapshot;
    Json(json!({
        "api": deck2_shared::API,
        "state": report.status.state,
        "version": report.status.version.map(|v| v.to_string()),
        "detail": report.status.detail,
        "outcome": report.outcome,
        "source": report.source,
        "plugin": report.plugin,
        "mcp": report.mcp,
        "hooks": report.hooks,
        "effective": report.effective,
        "loaded_version": report.loaded_version,
        "available_version": report.available_version,
        "verified": report.verified,
        "actions": report.actions,
        "diagnostic": report.diagnostic,
        "desired": desired,
        "pending": pending,
    }))
    .into_response()
}

async fn inspect_runner(app: &crate::server::App, runner: &str) -> Response {
    success(
        lifecycle::inspect(app, runner)
            .await
            .unwrap_or_else(Snapshot::failed),
    )
}

pub async fn inspect(ProjectState(app): ProjectState<crate::server::App>) -> Response {
    inspect_runner(&app, "codex").await
}

pub async fn inspect_selected(
    ProjectState(app): ProjectState<crate::server::App>,
    Path(runner): Path<String>,
) -> Response {
    inspect_runner(&app, &runner).await
}

pub async fn change(
    ProjectState(app): ProjectState<crate::server::App>,
    Path(runner): Path<String>,
    Json(request): Json<Request>,
) -> Response {
    if let Some(response) = crate::web_identity::effect_denied() {
        return response;
    }
    if request.api != deck2_shared::API {
        return problem(StatusCode::BAD_REQUEST, "api", "Unsupported API");
    }
    if !lifecycle::supported(&runner) {
        return problem(
            StatusCode::BAD_REQUEST,
            "context_mode_runner",
            "Context Mode settings support Codex, Claude Code, OpenCode, and Antigravity.",
        );
    }
    if !app.persistence_available() {
        return problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage",
            "Tool settings are unavailable",
        );
    }
    let Ok(gate) = INSTALL.try_lock() else {
        return problem(
            StatusCode::CONFLICT,
            "tool_busy",
            "Another tool change is running",
        );
    };
    // An interrupted browser request must not release the installation gate
    // while a native installer still owns a partially applied operation.
    match tokio::spawn(async move {
        let _gate = gate;
        lifecycle::change(&app, &runner, request.action).await
    })
    .await
    {
        Ok(Ok(snapshot)) => success(snapshot),
        Ok(Err(error)) => problem(StatusCode::CONFLICT, "tool_change_failed", error),
        Err(_) => problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "tool_change_failed",
            "The Context Mode operation ended unexpectedly. Refresh to inspect its state.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lifecycle_request_rejects_unknown_fields_and_actions() {
        assert!(
            serde_json::from_value::<Request>(
                json!({"api": deck2_shared::API, "action": "refresh"})
            )
            .is_ok()
        );
        assert!(
            serde_json::from_value::<Request>(json!({
                "api": deck2_shared::API, "action": "remove_everything",
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<Request>(json!({
                "api": deck2_shared::API, "action": "repair", "owner": true,
            }))
            .is_err()
        );
    }
}
