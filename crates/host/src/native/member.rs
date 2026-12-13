use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use super::{ContextModeLaunch, Native};

impl Native {
    #[cfg(test)]
    pub(crate) async fn start_member(
        binary: &Path,
        member: &str,
        assignment: &deck2_shared::MemberAssignment,
        spec: Value,
        role: crate::session_roles::Role,
    ) -> Result<Self, String> {
        Self::start_member_at(binary, member, assignment, spec, role, None).await
    }

    pub(crate) async fn start_member_at(
        binary: &Path,
        member: &str,
        assignment: &deck2_shared::MemberAssignment,
        spec: Value,
        role: crate::session_roles::Role,
        context_mode: Option<ContextModeLaunch>,
    ) -> Result<Self, String> {
        let read_only = matches!(member, "investigate" | "quality");
        let plugin_hooks = !read_only && match &context_mode {
            Some(mode) => mode.allowed && mode.plugin_configured,
            None => crate::external_tools::context_mode::configured().await,
        };
        let mut n = Self::start_policy_at(
            binary,
            None,
            true,
            true,
            read_only,
            (!role.hooks.is_empty() || plugin_hooks).then(|| json!({})),
            spec["http_headers"]["Authorization"]
                .as_str()
                .map(str::to_owned),
            None,
            context_mode,
        )
        .await?;
        let default_effort = role.effort.clone();
        n.instructions = Some(format!(
            "{}\n\n{}",
            role.instructions,
            crate::member_guidance::MEMBER_POLICY
        ));
        n.role = Some(role);
        n.model = Some(assignment.model_id.clone());
        n.effort = assignment.thinking.clone().or(default_effort);
        n.session_mcp = Some(session_spec(&spec));
        Ok(n)
    }
    pub(crate) fn bind_external_tools(&mut self,app:&crate::server::App)->Result<(),String>{
        let store=app.store.lock().unwrap();self.external_tools=Some((store.external_settings()?,store.trusted_project(&app.project)?,crate::external_tools::home()?));Ok(())
    }
    pub(crate) fn turn_assignment(&self, mut params: Value) -> Value {
        if self.connected {
            params["model"]=json!(self.model);
            params["effort"]=json!(self.effort);
        }
        params
    }
    pub(crate) fn bind_codebase(&mut self, bridge: &crate::session_mcp::Bridge, artifacts: PathBuf) {
        self.codebase_slot = Some(bridge.codebase());
        self.codebase_artifacts = Some(artifacts);
    }
    pub(crate) async fn prepare_member(
        &mut self,
        project: &str,
        resume: Option<&str>,
    ) -> Result<(String, String, String), String> {
        self.prepare_mode(project, false, resume, true).await
    }
}
fn session_spec(spec: &Value) -> Value {
    let mut spec = spec.clone();
    if let Some(map) = spec.as_object_mut() {
        map.remove("http_headers");
        map.insert(
            "env_http_headers".into(),
            json!({"Authorization":"DECK2_SESSION_AUTHORIZATION"}),
        );
    }
    spec
}
