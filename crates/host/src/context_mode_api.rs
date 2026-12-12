use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub(super) api: u32,
    pub(super) action: Action,
}

fn success(status: Status, outcome: Option<Outcome>) -> Response {
    // Version is serialized as a semver string for Settings.
    Json(json!({"api":deck2_shared::API, "state":status.state, "version":status.version.map(|v| v.to_string()),
        "detail":status.detail, "outcome":outcome})).into_response()
}

async fn inspect_runner(app: &crate::server::App, runner: &str) -> Response {
    let result = async {
        match runner {
            "codex" => Ok(Runner::for_app(app)?.observe().await?.status),
            "claude" => claude::Runner::for_host()?.status().await,
            "agy" => agy::Runner::for_host()?.status().await,
            _ => Err("Context Mode settings support Codex, Claude Code, and Antigravity.".into()),
        }
    }
    .await;
    match result {
        Ok(status) => success(status, None),
        Err(error) => Json(json!({"api":deck2_shared::API, "state":State::CheckFailed,
            "version":null, "detail":error, "outcome":null}))
        .into_response(),
    }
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
    if !matches!(runner.as_str(), "codex" | "claude" | "agy") {
        return problem(
            StatusCode::BAD_REQUEST,
            "context_mode_runner",
            "Context Mode settings support Codex, Claude Code, and Antigravity.",
        );
    }
    if !app.persistence_available() {
        return problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage",
            "Tool settings are unavailable",
        );
    }
    let Ok(_gate) = INSTALL.try_lock() else {
        return problem(
            StatusCode::CONFLICT,
            "tool_busy",
            "Another tool change is running",
        );
    };
    let result = async {
        match runner.as_str() {
            "codex" => Runner::for_app(&app)?.apply(request.action).await,
            "claude" => claude::Runner::for_host()?.apply(request.action).await,
            "agy" => agy::Runner::for_host()?.apply(request.action).await,
            _ => Err("Context Mode settings support Codex, Claude Code, and Antigravity.".into()),
        }
    }
    .await;
    match result {
        Ok((status, outcome)) => success(status, Some(outcome)),
        Err(error) => problem(StatusCode::CONFLICT, "tool_change_failed", error),
    }
}
