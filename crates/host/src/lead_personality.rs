//! Host-wide presentation preference, read only by Lead instruction assembly.
use crate::{
    Store,
    server::{App, problem},
};
use axum::{
    Json,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use std::sync::RwLock;

const KEY: &str = "lead_personality_v1";
static CURRENT: RwLock<Mode> = RwLock::new(Mode::Pragmatic);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    Teacher,
    #[default]
    Pragmatic,
    ExtremeSaver,
}

impl Mode {
    pub(crate) fn instructions(self) -> String {
        let style = match self {
            Self::Teacher => {
                "Explain what you are doing and why, with enough context for the user to learn as work progresses."
            }
            Self::Pragmatic => {
                "Give a direct, understandable account of work, decisions, results and limitations. Preserve all relevant information."
            }
            Self::ExtremeSaver => {
                "Use only the words needed for the outcome, essential caveats and required user action. Minimize user-facing output tokens."
            }
        };
        format!(
            "\n\n## Lead user-facing communication\n{style} Apply this style to progress updates, questions and final responses only. Always preserve required approvals, material risks, blockers and unresolved outcomes. This preference changes presentation only, never task execution, verification, permissions or delegation. Do not propagate this style or brevity instructions to subagents. Keep their instructions, task scope, context, follow-up guidance, expected deliverables and result handling unchanged."
        )
    }
}
pub(crate) fn instructions() -> String {
    CURRENT.read().unwrap().instructions()
}

impl Store {
    pub(crate) fn lead_personality(&self) -> Result<Mode, String> {
        let value = self
            .conn
            .query_row("SELECT value FROM meta WHERE key=?1", [KEY], |r| {
                r.get::<_, String>(0)
            })
            .optional()
            .map_err(|_| "Cannot read Lead personality")?;
        value
            .map(|v| serde_json::from_str(&v).map_err(|_| "Invalid Lead personality".into()))
            .unwrap_or(Ok(Mode::default()))
    }
    pub fn init_lead_personality(&self) -> Result<(), String> {
        *CURRENT.write().unwrap() = self.lead_personality()?;
        Ok(())
    }
    fn set_lead_personality(&self, mode: Mode) -> Result<(), String> {
        self.conn.execute("INSERT INTO meta VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [KEY, &serde_json::to_string(&mode).unwrap()]).map_err(|_| "Cannot save Lead personality")?;
        Ok(())
    }
}
fn body(mode: Mode) -> serde_json::Value {
    serde_json::json!({"api":deck2_shared::API,"mode":mode})
}
pub(crate) async fn inspect(State(app): State<App>) -> Response {
    match app.store.lock().unwrap().lead_personality() {
        Ok(mode) => Json(body(mode)).into_response(),
        Err(e) => problem(StatusCode::CONFLICT, "lead_personality", e),
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    api: u32,
    mode: Mode,
}
pub(crate) async fn change(State(app): State<App>, Json(r): Json<Request>) -> Response {
    if let Some(response) = crate::web_identity::effect_denied() {
        return response;
    }
    if r.api != deck2_shared::API {
        return problem(StatusCode::BAD_REQUEST, "api", "Unsupported API");
    }
    if !app.persistence_available() {
        return problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage",
            "Lead personality settings are unavailable",
        );
    }
    match app.store.lock().unwrap().set_lead_personality(r.mode) {
        Ok(()) => {
            *CURRENT.write().unwrap() = r.mode;
            Json(body(r.mode)).into_response()
        }
        Err(e) => problem(StatusCode::CONFLICT, "lead_personality", e),
    }
}

#[cfg(test)]
pub(crate) struct TestGuard(#[allow(dead_code)] std::sync::MutexGuard<'static, ()>);

#[cfg(test)]
impl Drop for TestGuard {
    fn drop(&mut self) {
        let mut current = CURRENT.write().unwrap_or_else(|e| e.into_inner());
        *current = Mode::default();
    }
}

#[cfg(test)]
pub(crate) fn lock_for_test() -> TestGuard {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    TestGuard(LOCK.lock().unwrap_or_else(|e| e.into_inner()))
}

#[cfg(test)]
pub(crate) fn apply_for_test(store: &Store, mode: Mode) {
    store.set_lead_personality(mode).unwrap();
    store.init_lead_personality().unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        body::{Body, to_bytes},
        http::{Method, Request as HttpRequest},
        routing::get,
    };
    use tower::ServiceExt;

    #[test]
    fn modes_survive_restart_and_reject_unknown_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.db");
        for mode in [Mode::Teacher, Mode::Pragmatic, Mode::ExtremeSaver] {
            let store = Store::open(&path, dir.path().to_str().unwrap()).unwrap();
            store.set_lead_personality(mode).unwrap();
            drop(store);
            let reopened = Store::open(&path, dir.path().to_str().unwrap()).unwrap();
            assert_eq!(reopened.lead_personality().unwrap(), mode);
        }
        assert!(serde_json::from_str::<Mode>("\"unknown\"").is_err());
    }

    // Oracle: issue #38. All three modes must be distinct and keep required
    // approvals, material risks, blockers, unresolved outcomes and non-propagation.
    #[test]
    fn modes_produce_distinct_lead_instructions_preserving_safety_boundaries() {
        let modes = [Mode::Teacher, Mode::Pragmatic, Mode::ExtremeSaver];
        let rendered: std::collections::BTreeSet<_> =
            modes.iter().map(|m| m.instructions()).collect();
        assert_eq!(rendered.len(), 3);
        for text in rendered {
            assert!(text.contains("Lead user-facing communication"));
            assert!(text.contains("required approvals"));
            assert!(text.contains("material risks"));
            assert!(text.contains("blockers"));
            assert!(text.contains("unresolved outcomes"));
            assert!(text.contains("Do not propagate this style or brevity instructions to subagents"));
        }
    }

    // Oracle: issue #38. Settings HTTP endpoint must persist valid selections
    // across daemon restarts, reject invalid payloads, and restore cached state.
    #[tokio::test]
    async fn http_endpoint_persists_validates_and_reloads_after_restart() {
        let _guard = lock_for_test();
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("state.db");
        let project = dir.path().to_str().unwrap();
        let make_app = |store: Store| {
            let app = App::new(
                store,
                "127.0.0.1:0".into(),
                dir.path().join("codex"),
                None,
                "admin".into(),
                "recover".into(),
            );
            Router::new()
                .route("/api/lead/personality", get(inspect).post(change))
                .with_state(app)
        };
        let store = Store::open(&db, project).unwrap();
        store.init_lead_personality().unwrap();
        let router = make_app(store);

        let get_req = HttpRequest::builder()
            .method(Method::GET)
            .uri("/api/lead/personality")
            .body(Body::empty())
            .unwrap();
        let res = router.clone().oneshot(get_req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body: serde_json::Value =
            serde_json::from_slice(&to_bytes(res.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(body["mode"], "pragmatic");

        for (payload, expected) in [
            (serde_json::json!({"api": deck2_shared::API + 1, "mode": "teacher"}), StatusCode::BAD_REQUEST),
            (serde_json::json!({"api": deck2_shared::API, "mode": "unknown"}), StatusCode::UNPROCESSABLE_ENTITY),
            (serde_json::json!({"api": deck2_shared::API, "mode": "teacher", "extra": true}), StatusCode::UNPROCESSABLE_ENTITY),
        ] {
            let req = HttpRequest::builder()
                .method(Method::POST)
                .uri("/api/lead/personality")
                .header("content-type", "application/json")
                .body(Body::from(payload.to_string()))
                .unwrap();
            let res = router.clone().oneshot(req).await.unwrap();
            assert_eq!(res.status(), expected, "payload={payload}");
        }

        for (wire, mode) in [
            ("teacher", Mode::Teacher),
            ("pragmatic", Mode::Pragmatic),
            ("extreme_saver", Mode::ExtremeSaver),
        ] {
            let req = HttpRequest::builder()
                .method(Method::POST)
                .uri("/api/lead/personality")
                .header("content-type", "application/json")
                .body(Body::from(serde_json::json!({"api": deck2_shared::API, "mode": wire}).to_string()))
                .unwrap();
            let res = router.clone().oneshot(req).await.unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            let saved: serde_json::Value =
                serde_json::from_slice(&to_bytes(res.into_body(), 4096).await.unwrap()).unwrap();
            assert_eq!(saved["mode"], wire);
            assert_eq!(instructions(), mode.instructions());
        }
        drop(router);

        // Simulate daemon restart: reset cached static, reopen DB, run init.
        *CURRENT.write().unwrap() = Mode::Pragmatic;
        assert_eq!(instructions(), Mode::Pragmatic.instructions());
        let reopened = Store::open(&db, project).unwrap();
        reopened.init_lead_personality().unwrap();
        assert_eq!(instructions(), Mode::ExtremeSaver.instructions());
        let restarted = make_app(reopened);
        let get_req = HttpRequest::builder()
            .method(Method::GET)
            .uri("/api/lead/personality")
            .body(Body::empty())
            .unwrap();
        let res = restarted.oneshot(get_req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body: serde_json::Value =
            serde_json::from_slice(&to_bytes(res.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(body["mode"], "extreme_saver");
    }
}
