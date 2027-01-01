mod app;
mod assets;
mod auth;
mod boundary;
mod commands;
mod configuration;
mod sessions;
mod workspace;

pub use app::{App, Inner, ProjectState, secret};
pub use assets::check_embedded_application;
pub(crate) use boundary::{boundary, problem};
pub(crate) use sessions::create_session_command;
pub(crate) use workspace::project_workspace;

use axum::{Router, extract::DefaultBodyLimit, middleware};

pub fn router(app: App) -> Router {
    crate::cbm_automatic::resume(&app);
    crate::migration::http::resume(&app);
    Router::new()
        .merge(configuration::routes())
        .merge(commands::routes())
        .merge(sessions::routes())
        .merge(auth::routes())
        .merge(app::routes())
        .merge(boundary::routes())
        .merge(workspace::routes())
        .fallback(assets::asset)
        .layer(DefaultBodyLimit::max(6 * 16384 + 1024))
        .layer(middleware::from_fn_with_state(app.clone(), boundary))
        .with_state(app)
}

#[cfg(test)]
use {
    crate::Store,
    assets::ASSETS,
    axum::{
        Json,
        body::Body,
        extract::{Path, State},
        http::{StatusCode, header},
        response::Response,
    },
    commands::cancel,
    commands::submit,
    configuration::configuration,
    deck2_shared::{API, ScopedSubmit, SessionCommand},
    serde_json::json,
    sessions::create_session,
    std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    tokio::sync::watch,
    workspace::workspace_response,
};

#[cfg(test)]
#[path = "../project_settings_test.rs"]
mod project_settings_tests;
#[cfg(test)]
#[path = "../review_panel_test.rs"]
mod review_panel_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use tests::sidebar_call;
