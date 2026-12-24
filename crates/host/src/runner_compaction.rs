//! Host-wide automatic context compaction per runner.
//!
//! Each runner remembers its selected window independently of its toggle.
//! All runners default to enabled. When disabled, the runner keeps its native
//! compaction policy. Launch sites read the cached intent, so a change applies to
//! the next runner process; reuse keys include it so retained processes rotate.
use crate::{
    Store,
    server::{App, problem},
};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};

const DEFAULT_WINDOW: u64 = 500_000;
const KEY: &str = "runner_auto_compact_v1";

static CLAUDE: AtomicU64 = AtomicU64::new(DEFAULT_WINDOW);
static CODEX: AtomicU64 = AtomicU64::new(DEFAULT_WINDOW);
static AGY: AtomicU64 = AtomicU64::new(DEFAULT_WINDOW);

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(try_from = "u64")]
struct Window(u64);

impl TryFrom<u64> for Window {
    type Error = &'static str;

    fn try_from(tokens: u64) -> Result<Self, Self::Error> {
        match tokens {
            250_000 | DEFAULT_WINDOW => Ok(Self(tokens)),
            _ => Err("Expected 250000 or 500000 tokens"),
        }
    }
}

impl Default for Window {
    fn default() -> Self {
        Self(DEFAULT_WINDOW)
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Windows {
    claude: Window,
    codex: Window,
    agy: Window,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    pub claude: bool,
    pub codex: bool,
    #[serde(default = "default_true")]
    pub agy: bool,
    #[serde(default)]
    windows: Windows,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            claude: true,
            codex: true,
            agy: true,
            windows: Windows::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Runner {
    Claude,
    Codex,
    Agy,
}

impl Store {
    pub fn init_runner_compaction(&self) -> Result<(), String> {
        publish(self.runner_compaction()?);
        Ok(())
    }
    pub(crate) fn runner_compaction(&self) -> Result<Settings, String> {
        let value = self
            .conn
            .query_row("SELECT value FROM meta WHERE key=?1", [KEY], |r| {
                r.get::<_, String>(0)
            })
            .optional()
            .map_err(|_| "Cannot read automatic compaction settings")?;
        match value {
            Some(v) => serde_json::from_str(&v).map_err(|_| "Invalid automatic compaction settings".into()),
            None => Ok(Settings::default()),
        }
    }
    fn set_runner_compaction(&self, settings: &Settings) -> Result<(), String> {
        let value =
            serde_json::to_string(settings).map_err(|_| "Cannot encode automatic compaction settings")?;
        self.conn
            .execute(
                "INSERT INTO meta VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [KEY, value.as_str()],
            )
            .map_err(|_| "Cannot save automatic compaction settings")?;
        Ok(())
    }
}

// A single atomic read returns both the toggle and the effective window.
// Zero means disabled. The stored preference survives a toggle off and on.
fn publish(settings: Settings) {
    let windows = settings.windows;
    for (cache, enabled, window) in [
        (&CLAUDE, settings.claude, windows.claude),
        (&CODEX, settings.codex, windows.codex),
        (&AGY, settings.agy, windows.agy),
    ] {
        cache.store(if enabled { window.0 } else { 0 }, Ordering::SeqCst);
    }
}

impl Runner {
    pub(crate) fn window(self) -> Option<u64> {
        let cache = match self {
            Self::Claude => &CLAUDE,
            Self::Codex => &CODEX,
            Self::Agy => &AGY,
        };
        let tokens = cache.load(Ordering::SeqCst);
        (tokens > 0).then_some(tokens)
    }
}

pub(crate) fn agy_should_compact(window: Option<u64>, last_tokens: Option<u64>) -> bool {
    matches!((window, last_tokens), (Some(limit), Some(tokens)) if tokens >= limit)
}

/// Flag settings passed to the Claude Agent SDK bridge.
pub(crate) fn claude_settings(base: &str, window: Option<u64>) -> String {
    let Some(window) = window else {
        return base.to_owned();
    };
    let mut value: Value = serde_json::from_str(base).expect("static Claude settings are valid JSON");
    value["autoCompactWindow"] = json!(window);
    value.to_string()
}

/// Settings for the next Claude bridge launch and its reuse fingerprint.
pub(crate) fn claude_launch_settings() -> String {
    claude_settings(crate::claude_readiness::SETTINGS, Runner::Claude.window())
}

/// Codex `-c` override, when enabled.
pub(crate) fn codex_launch_override() -> Option<String> {
    codex_override(Runner::Codex.window())
}

fn codex_override(window: Option<u64>) -> Option<String> {
    window.map(|limit| format!("model_auto_compact_token_limit={limit}"))
}

fn body(settings: Settings) -> Value {
    // Older clients read the single default. New clients use the per-runner values.
    json!({
        "api": deck2_shared::API, "window": DEFAULT_WINDOW, "windows": settings.windows,
        "claude": settings.claude, "codex": settings.codex, "agy": settings.agy
    })
}

pub(crate) async fn inspect(State(app): State<App>) -> Response {
    match app.store.lock().unwrap().runner_compaction() {
        Ok(s) => Json(body(s)).into_response(),
        Err(e) => problem(StatusCode::CONFLICT, "auto_compact_settings", e),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    api: u32,
    enabled: bool,
    #[serde(default, deserialize_with = "requested_window")]
    window: Option<Window>,
}

// Omission preserves the previous selection. Explicit null is invalid.
fn requested_window<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Window>, D::Error> {
    Window::deserialize(d).map(Some)
}

impl Settings {
    fn apply(&mut self, runner: Runner, request: Request) {
        let (enabled, window) = match runner {
            Runner::Claude => (&mut self.claude, &mut self.windows.claude),
            Runner::Codex => (&mut self.codex, &mut self.windows.codex),
            Runner::Agy => (&mut self.agy, &mut self.windows.agy),
        };
        *enabled = request.enabled;
        if let Some(selected) = request.window {
            *window = selected;
        }
    }
}

pub(crate) async fn change(
    State(app): State<App>,
    Path(runner): Path<Runner>,
    payload: Result<Json<Request>, axum::extract::rejection::JsonRejection>,
) -> Response {
    if let Some(r) = crate::web_identity::effect_denied() {
        return r;
    }
    let Ok(Json(r)) = payload else {
        return problem(
            StatusCode::BAD_REQUEST,
            "auto_compact_settings",
            "Invalid settings. The optional window must be 250000 or 500000 tokens.",
        );
    };
    if r.api != deck2_shared::API {
        return problem(StatusCode::BAD_REQUEST, "api", "Unsupported API");
    }
    if !app.persistence_available() {
        return problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage",
            "Runner settings are unavailable",
        );
    }
    let store = app.store.lock().unwrap();
    let result = store.runner_compaction().and_then(|mut s| {
        s.apply(runner, r);
        store.set_runner_compaction(&s)?;
        Ok(s)
    });
    match result {
        Ok(s) => {
            publish(s);
            Json(body(s)).into_response()
        }
        Err(e) => problem(StatusCode::CONFLICT, "auto_compact_settings", e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_window_is_added_only_when_enabled() {
        let base = crate::claude_readiness::SETTINGS;
        let on: Value = serde_json::from_str(&claude_settings(base, Some(500_000))).unwrap();
        assert_eq!(on["autoCompactWindow"], json!(500_000));
        // Existing launch policy is preserved.
        let original: Value = serde_json::from_str(base).unwrap();
        for (k, v) in original.as_object().unwrap() {
            assert_eq!(&on[k], v);
        }
        assert_eq!(claude_settings(base, None), base);
    }

    #[test]
    fn codex_limit_is_added_only_when_enabled() {
        assert_eq!(
            codex_override(Some(500_000)).as_deref(),
            Some("model_auto_compact_token_limit=500000")
        );
        assert_eq!(codex_override(None), None);
    }

    #[test]
    fn agy_compaction_triggers_at_window_only_when_enabled() {
        for limit in [250_000, 500_000] {
            assert!(!agy_should_compact(Some(limit), None));
            assert!(!agy_should_compact(Some(limit), Some(limit - 1)));
            assert!(agy_should_compact(Some(limit), Some(limit)));
            assert!(agy_should_compact(Some(limit), Some(limit + 1)));
            assert!(!agy_should_compact(None, Some(limit)));
        }
    }

    #[test]
    fn selected_windows_validate_and_reach_launch_arguments() {
        let mut settings: Settings = serde_json::from_value(json!({
            "claude":true, "codex":true, "agy":true
        }))
        .unwrap();
        assert_eq!(settings, Settings::default());
        let request = |window: Value| {
            serde_json::from_value::<Request>(json!({
                "api":deck2_shared::API, "enabled":true, "window":window
            }))
        };
        for invalid in [json!(0), json!(250001), json!("250000"), Value::Null, json!(-1)] {
            assert!(request(invalid).is_err());
        }
        settings.apply(Runner::Claude, request(json!(250000)).unwrap());
        let args: Value =
            serde_json::from_str(&claude_settings("{}", Some(settings.windows.claude.0))).unwrap();
        assert_eq!(args["autoCompactWindow"], 250_000);
        assert_eq!(body(settings)["windows"]["codex"], 500_000);
        settings.apply(Runner::Codex, request(json!(250000)).unwrap());
        assert_eq!(
            codex_override(Some(settings.windows.codex.0)).as_deref(),
            Some("model_auto_compact_token_limit=250000")
        );
        settings.apply(
            Runner::Codex,
            serde_json::from_value(json!({
                "api":deck2_shared::API, "enabled":false
            }))
            .unwrap(),
        );
        assert!(!settings.codex);
        assert_eq!(settings.windows.codex.0, 250_000);
    }

    #[test]
    fn settings_default_enabled_and_persist_per_runner() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.db");
        let project = dir.path().to_str().unwrap();
        let store = Store::open(&path, project).unwrap();
        assert_eq!(store.runner_compaction().unwrap(), Settings::default());
        // Legacy records without `agy` default `agy` to true.
        store
            .conn
            .execute(
                "INSERT INTO meta VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [KEY, r#"{"claude":false,"codex":true}"#],
            )
            .unwrap();
        assert_eq!(
            store.runner_compaction().unwrap(),
            Settings {
                claude: false,
                codex: true,
                agy: true,
                ..Settings::default()
            }
        );
        store
            .set_runner_compaction(&Settings {
                claude: false,
                codex: true,
                agy: false,
                windows: Windows {
                    agy: Window(250_000),
                    ..Windows::default()
                },
            })
            .unwrap();
        drop(store);
        let store = Store::open(&path, project).unwrap();
        assert_eq!(
            store.runner_compaction().unwrap(),
            Settings {
                claude: false,
                codex: true,
                agy: false,
                windows: Windows {
                    agy: Window(250_000),
                    ..Windows::default()
                },
            }
        );
    }
}
