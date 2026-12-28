//! Session consent is actor-bound host authority, never a native persistent cache.
//! Explicit host-offered bounds coexist with safe legacy exact consent.
use crate::Store;
use deck2_shared::{
    Decision, DecisionResponse, DecisionState, NativeTransport, PermissionProvenance,
    PermissionScope,
};
use serde_json::{Value, json};

impl Store {
    pub(crate) fn resolve_scope(
        &mut self,
        id: &str,
        response: &deck2_shared::Resolve,
        selection: Option<&str>,
    ) -> Result<Decision, crate::decisions::ResolveError> {
        let Some(selected) = selection else {
            return self.resolve(id, response);
        };
        let d = self
            .all()?
            .into_iter()
            .flat_map(|r| r.decisions)
            .find(|d| d.id == id)
            .ok_or("Unknown decision")?;
        let recorded = d.native.as_ref().and_then(|n| n.permission.as_ref());
        if d.resolution.is_some() {
            // Retry equality uses immutable admission evidence, even after
            // restart or revocation changes the currently available authority.
            return self.resolve_selected(id, response, selection);
        }
        let scope = self.permission_scope(&d)?.ok_or(crate::decisions::ResolveError::InvalidScope)?;
        if !self.permission_current(&d)?
            || response.response != DecisionResponse::AllowSession
            || response.expected_revision != d.revision
            || recorded.is_none_or(|p| !same_scope(p, &scope))
            || (selected != scope.option_id
                && !recorded.is_some_and(|p| {
                    p.options
                        .iter()
                        .any(|o| o.id == selected && scope.options.contains(o))
                }))
        {
            return Err(crate::decisions::ResolveError::InvalidScope);
        }
        self.resolve_selected(
            id,
            response,
            if selected == scope.option_id {
                None
            } else {
                Some(selected)
            },
        )
    }
    /// Reconstruct exclusively from persisted admission, not a caller's actor claim.
    pub(crate) fn permission_scope(&self, d: &Decision) -> Result<Option<PermissionScope>, String> {
        self.reconstruct_permission(d, &mut false)
    }

    pub(crate) fn bind_opencode_shell(&self, d: &mut Decision) -> Result<bool, String> {
        let mut intrinsic = false;
        let scope = self.reconstruct_permission(d, &mut intrinsic)?;
        if let Some(n) = &mut d.native {
            n.permission = scope;
        }
        Ok(intrinsic)
    }

    fn reconstruct_permission(&self, d: &Decision, intrinsic: &mut bool) -> Result<Option<PermissionScope>, String> {
        let Some(n) = &d.native else { return Ok(None) };
        if !d.questions.is_empty() || d.file.is_some() || n.identity.is_none() {
            return Ok(None);
        }
        if !matches!(
            n.transport,
            Some(
                NativeTransport::CodexJsonRpc
                    | NativeTransport::DeckMcp
                    | NativeTransport::ClaudeSdk
                    | NativeTransport::OpencodeAcp
            )
        ) {
            return Ok(None);
        }
        crate::native_approval::validate_native(d)?;
        let Some(mut material) = crate::native_approval::permission_material(d) else {
            return Ok(None);
        };
        let root = self.get(&d.command)?.ok_or("Permission origin missing")?;
        if root.session != d.session || root.mode != deck2_shared::Mode::SessionV1 {
            return Ok(None);
        }
        let (role, snapshot) = if let Some(id) = &d.task {
            let Ok(t) = self.task(id) else {
                return Ok(None);
            };
            let Some(a) = t
                .attempts
                .iter()
                .find(|a| a.id == d.attempt && a.generation == d.generation)
            else {
                return Ok(None);
            };
            // Recovery fences the old worker without revoking delivered consent.
            // Cancellation gates the receiving attempt at dispatch.
            if t.session != d.session || t.authority_root(a) != d.command {
                return Ok(None);
            }
            (t.owner, a.configuration.clone())
        } else {
            if d.attempt != root.attempt
                || d.generation != root.generation
                || root.thread.as_deref() != Some(&d.thread)
                || root.turn.as_deref() != Some(&d.turn)
            {
                return Ok(None);
            }
            ("lead".into(), root.configuration.clone())
        };
        let Some(snapshot) = snapshot else {
            return Ok(None);
        };
        let Some(c) = &snapshot.session_contract else {
            return Ok(None);
        };
        if snapshot.project.id.is_empty()
            || !crate::session_contract::MEMBERS.contains(&role.as_str())
        {
            return Ok(None);
        }
        let Some(assignment) = c.members.get(&role) else {
            return Ok(None);
        };
        let read_only = matches!(role.as_str(), "investigate" | "quality");
        let inspection_shell = read_only
            && n.transport == Some(NativeTransport::OpencodeAcp)
            && assignment.runner_id == "opencode"
            && material["category"] == "opencode_shell";
        if read_only
            && !inspection_shell
            && !(assignment.runner_id == crate::claude::RUNNER
                && material["category"] == "relay"
                && material["request"]["toolName"].as_str()
                    .is_some_and(crate::permission_bounds::claude_mcp_tool))
        {
            return Ok(None);
        }
        if n.transport == Some(NativeTransport::ClaudeSdk)
            && (role != "lead" || assignment.runner_id != crate::claude::RUNNER)
        {
            return Ok(None);
        }
        if n.transport == Some(NativeTransport::OpencodeAcp)
            && assignment.runner_id != "opencode"
        {
            return Ok(None);
        }
        if material["category"] == "opencode_shell" {
            if !self.trusted_project(&snapshot.project.root)? {
                return Ok(None);
            }
            let Ok(canon_root) = std::fs::canonicalize(&snapshot.project.root) else {
                return Ok(None);
            };
            let Some(raw_cwd) = material["raw_cwd"].as_str() else {
                return Ok(None);
            };
            let candidate = if std::path::Path::new(raw_cwd).is_absolute() {
                std::path::PathBuf::from(raw_cwd)
            } else {
                canon_root.join(raw_cwd)
            };
            let Ok(resolved_cwd) = std::fs::canonicalize(&candidate) else {
                return Ok(None);
            };
            if !resolved_cwd.is_dir()
                || !resolved_cwd.starts_with(&canon_root)
                || json!(resolved_cwd) != material["cwd"]
            {
                return Ok(None);
            }
            let rtk = self.verified_rtk(&snapshot.project.root);
            use crate::permission_bounds::Effect;
            match crate::permission_bounds::shell_effect(
                material["command"].as_str().unwrap_or_default(), &canon_root, &resolved_cwd, rtk.as_deref(), &role,
            ) {
                Effect::Intrinsic => {
                    *intrinsic = true;
                    return Ok(None);
                }
                Effect::Consent { capabilities } => material["capabilities"] = json!(capabilities),
                Effect::Fresh { .. } | Effect::Blocked { .. } => return Ok(None),
            }
            material["root"] = json!(canon_root);
            material["rtk"] = json!(rtk);
        }
        let actor = json!({"project":snapshot.project,"session":d.session,"generation":c.generation,"revocation":c.grants_revoked_at,"role":role,"assignment_revision":c.revision,"assignment":assignment,"lead_task":c.lead_task});
        // Stable admission evidence, not PID, native thread, task text or MCP URL/secret.
        let issuer = json!({"transport":n.transport,"native":snapshot.native,"runner":snapshot.runner,"codex_executable":snapshot.codex_executable,"definitions":snapshot.definitions,"exclusions":snapshot.exclusions,"configuration_revision":snapshot.revision,"selection":snapshot.selection,"graph":snapshot.cbm,"helper":snapshot.helper});
        let mut scope = PermissionScope {
            options: Vec::new(),
            selected_option: None,
            version: 1,
            actor,
            issuer,
            material,
            option_id: String::new(),
        };
        // Resolve relative external paths using the live directory. The grant
        // still hashes the immutable admission actor below.
        let current = self.authorized_binding(&snapshot.project)?;
        let mut resolved;
        let paths = if current != snapshot.project {
            resolved = scope.clone();
            resolved.actor["project"] = json!(current);
            &resolved
        } else {
            &scope
        };
        let Some(external) = crate::permission_bounds::external_files(d, paths) else {
            return Ok(None);
        };
        if !external.is_empty() {
            let project = &snapshot.project;
            if !self.trusted_project(&project.root)?
                || !external.iter().all(|t| t.allowed(self, project))
            {
                return Ok(None);
            }
            scope.material["external"] = json!(external);
        }
        scope.option_id = format!(
            "exact-v1-{}",
            crate::tasks::digest(
                json!([1, scope.actor, scope.issuer, scope.material])
                    .to_string()
                    .as_bytes()
            )
        );
        if crate::permission_bounds::fresh_command_required(&scope) {
            return Ok(None);
        }
        scope.options = crate::permission_bounds::options(d, &scope);
        Ok(Some(scope))
    }
    pub(crate) fn bind_permission(&self, d: &mut Decision) -> Result<(), String> {
        let scope = self.permission_scope(d)?;
        if let Some(n) = &mut d.native {
            n.permission = scope;
        }
        Ok(())
    }
    /// Current authority is checked again under the Store lock at dispatch intent.
    pub(crate) fn permission_current(&self, d: &Decision) -> Result<bool, String> {
        if crate::native_approval::retired_path(d) {
            return Ok(false);
        }
        if let Some(task) = &d.task
            && crate::connected_opencode::execution::is_shell_decision(d)
            && !self.task(task)?.attempts.iter().any(|a|
                a.id == d.attempt && a.generation == d.generation && !a.cancel_requested)
        {
            return Ok(false);
        }
        if d.native.as_ref().and_then(|n| n.resolution_provenance.as_ref())
            == Some(&PermissionProvenance::AdmittedYolo)
        {
            let project = self.execution_project(&d.session)?;
            if !self.trusted_project(&project.root)? {
                return Ok(false);
            }
        }
        let Some(scope) = self.permission_scope(d)? else {
            // Existing OpenCode behavior is not promoted to new cross-runner scope.
            return Ok(d.native.as_ref().is_none_or(|n| n.permission.is_none()
                && !(n.transport == Some(NativeTransport::OpencodeAcp)
                    && matches!(n.resolution_provenance, Some(PermissionProvenance::ReusedGrant { .. }))))); // No reusable scope: ordinary one-action checks still apply.
        };
        let s = self.session_by_id(&d.session)?;
        let Some(c) = s.contract else {
            return Ok(false);
        };
        if scope.issuer["transport"] == json!(NativeTransport::ClaudeSdk)
            && !self.trusted_project(&self.execution_project(&d.session)?.root)?
        {
            return Ok(false);
        }
        if scope.actor["generation"] != c.generation
            || scope.actor["revocation"] != c.grants_revoked_at
            || scope.actor["lead_task"] != c.lead_task
            || scope.actor["project"] != json!(self.execution_project(&d.session)?)
        {
            return Ok(false);
        }
        if scope.material["category"] == "opencode_shell"
            && d.native.as_ref().is_some_and(|n| n.permission.is_none()
                && matches!(n.resolution_provenance, Some(PermissionProvenance::ReusedGrant { .. })))
        {
            return Ok(false);
        }
        if let Some(recorded) = d.native.as_ref().and_then(|n| n.permission.as_ref()) {
            if !same_scope(recorded, &scope)
                || recorded.selected_option.is_some()
                    && !crate::permission_bounds::contains(d, recorded, &scope, d, &scope)
            {
                return Ok(false);
            }
            if let Some(PermissionProvenance::ReusedGrant { source_decision }) = d
                .native
                .as_ref()
                .and_then(|n| n.resolution_provenance.as_ref())
            {
                // The public provenance has one source. Pin any additional contributors
                // in the private ACP identity so a replacement cannot rescue a stale union.
                let mut required = vec![source_decision.clone()];
                if scope.material["category"] == "opencode_shell" {
                    let Some(identity) = d.native.as_ref().and_then(|n| n.identity.as_deref())
                        .and_then(|raw| serde_json::from_str::<Value>(raw).ok()) else { return Ok(false) };
                    if let Some(extra) = identity.get("additional_grants") {
                        let Ok(ids) = serde_json::from_value::<Vec<String>>(extra.clone()) else { return Ok(false) };
                        required.extend(ids);
                    }
                }
                return Ok(self.grant_sources(d, Some(&required))?.is_some());
            }
        }
        Ok(true)
    }
    pub(crate) fn verified_rtk(&self, project_root: &str) -> Option<std::path::PathBuf> {
        if !self.trusted_project(project_root).ok()? {
            return None;
        }
        if !self.external_settings().ok()?.rtk {
            return None;
        }
        let path = crate::external_tools::executable(crate::external_tools::Tool::Rtk).ok()?;
        (path.is_absolute() && path.is_file()).then_some(path)
    }
    /// Only original delivered explicit consent activates a grant. Automatic
    /// AllowOnce replies never extend consent or become another grant source.
    pub(crate) fn grant_source(&self, d: &Decision) -> Result<Option<String>, String> {
        Ok(self.grant_sources(d, None)?.and_then(|ids| ids.into_iter().next()))
    }
    fn grant_sources(
        &self,
        d: &Decision,
        required: Option<&[String]>,
    ) -> Result<Option<Vec<String>>, String> {
        let Some(wanted) = self.permission_scope(d)? else {
            return Ok(None);
        };
        let s = self.session_by_id(&d.session)?;
        let Some(c) = s.contract else { return Ok(None) };
        if wanted.actor["generation"] != c.generation
            || wanted.actor["revocation"] != c.grants_revoked_at
            || wanted.actor["lead_task"] != c.lead_task
            || wanted.actor["project"] != json!(self.execution_project(&d.session)?)
        {
            return Ok(None);
        }
        let wanted_opencode_shell = (wanted.material["category"] == "opencode_shell")
            .then(|| crate::permission_bounds::opencode_shell(&wanted))
            .flatten();
        let mut covered_capabilities = std::collections::BTreeSet::<String>::new();
        let mut union_sources = Vec::<String>::new();
        for r in self.all()?.into_iter().filter(|r| r.session == d.session) {
            if wanted_opencode_shell.is_some() && r.cancel_requested { continue; }
            for source in r.decisions {
                if required.is_some_and(|ids| !ids.contains(&source.id)) { continue; }
                if !matches!(
                    source.state,
                    DecisionState::Delivered | DecisionState::Settled
                ) || source.delivered_ms.is_none()
                    || source
                        .resolution
                        .as_ref()
                        .is_none_or(|r| r.response != DecisionResponse::AllowSession)
                {
                    continue;
                }
                if source
                    .native
                    .as_ref()
                    .is_some_and(|n| n.transport == Some(NativeTransport::OpencodeAcp))
                    && !crate::connected_opencode::execution::has_unique_allow_once(&source)
                {
                    continue;
                }
                let Ok(Some(reconstructed)) = self.permission_scope(&source) else {
                    continue;
                };
                let recorded = source.native.as_ref().and_then(|n| n.permission.as_ref());
                if source.native.as_ref().is_some_and(|n| n.transport == Some(NativeTransport::ClaudeSdk))
                    && (!source.grant_consumed || recorded.is_none())
                {
                    continue;
                }
                // OpenCode 2.x shell grants never match legacy bare records or non-User provenance.
                if wanted.material["category"] == "opencode_shell"
                    || reconstructed.material["category"] == "opencode_shell"
                {
                    let Some(recorded) = recorded else {
                        continue;
                    };
                    if source
                        .native
                        .as_ref()
                        .and_then(|n| n.resolution_provenance.as_ref())
                        != Some(&PermissionProvenance::User)
                        || !same_scope(recorded, &reconstructed)
                        || reconstructed.material["category"] != wanted.material["category"]
                    {
                        continue;
                    }
                }
                if let Some(recorded) = recorded
                    && (source
                        .native
                        .as_ref()
                        .and_then(|n| n.resolution_provenance.as_ref())
                        != Some(&PermissionProvenance::User)
                        || !same_scope(recorded, &reconstructed))
                {
                    continue;
                }
                if let Some(recorded) = recorded
                    && recorded.selected_option.is_some()
                {
                    if recorded.actor == wanted.actor && recorded.issuer == wanted.issuer {
                        if crate::permission_bounds::contains(
                            &source,
                            recorded,
                            &reconstructed,
                            d,
                            &wanted,
                        ) {
                            return Ok(required.is_none_or(|ids| ids.len() == 1).then(|| vec![source.id]));
                        }
                        if let Some(wanted_shell) = &wanted_opencode_shell
                            && let Some(offered) = crate::permission_bounds::opencode_family_bounds(
                                &source,
                                recorded,
                                &reconstructed,
                                &wanted,
                            )
                        {
                            let before = covered_capabilities.len();
                            covered_capabilities.extend(wanted_shell.intersection(&offered).cloned());
                            if covered_capabilities.len() > before || required.is_some() && !wanted_shell.is_disjoint(&offered) {
                                union_sources.push(source.id);
                            }
                        }
                    }
                    continue;
                }
                // The admitted actor includes the exact assignment and its revision.
                // Legacy and bare AllowSession also require the retained native identity.
                if source.native.as_ref().and_then(|n| n.identity.as_ref())
                    == d.native.as_ref().and_then(|n| n.identity.as_ref())
                    && same_scope(&reconstructed, &wanted)
                {
                    return Ok(required.is_none_or(|ids| ids.len() == 1).then(|| vec![source.id]));
                }
            }
        }
        if let Some(wanted_shell) = &wanted_opencode_shell
            && !wanted_shell.is_empty()
            && &covered_capabilities == wanted_shell
        {
            return Ok(required.is_none_or(|ids| ids.len() == union_sources.len()
                && ids.iter().all(|id| union_sources.contains(id))).then_some(union_sources));
        }
        Ok(None)
    }
    pub(crate) fn reuse_permission(&self, d: &mut Decision) -> Result<bool, String> {
        let Some(sources) = self.grant_sources(d, None)? else {
            return Ok(false);
        };
        let source_decision = &sources[0];
        self.bind_permission(d)?;
        if let Some(n) = &mut d.native {
            if sources.len() > 1 {
                let mut identity: Value = serde_json::from_str(n.identity.as_deref().ok_or("Missing ACP identity")?)
                    .map_err(|_| "Invalid ACP identity")?;
                identity["additional_grants"] = json!(&sources[1..]);
                n.identity = Some(identity.to_string());
            }
            n.resolution_provenance = Some(PermissionProvenance::ReusedGrant {
                source_decision: source_decision.clone(),
            });
        }
        d.resolution = Some(deck2_shared::Resolve {
            api: deck2_shared::API,
            command_id: uuid::Uuid::new_v4().to_string(),
            expected_revision: d.revision,
            response: DecisionResponse::AllowOnce,
        });
        d.state = DecisionState::Responded;
        d.detail = "Automatic reply from delivered session consent; no new user consent".into();
        Ok(true)
    }
    /// Reconsider already-open requests only after consent becomes delivered.
    /// Denied/resolved decisions are never overwritten.
    pub(crate) fn reconsider_permission(&mut self, root: &str, id: &str) -> Result<(), String> {
        let _ = self.reconsider_permission_changed(root, id)?;
        Ok(())
    }
    fn reconsider_permission_changed(&mut self, root: &str, id: &str) -> Result<bool, String> {
        let mut r = self.get(root)?.ok_or("Permission origin missing")?;
        if r.cancel_requested {
            return Ok(false);
        }
        if let Some(d) = r
            .decisions
            .iter_mut()
            .find(|d| d.id == id && d.state == DecisionState::Pending)
            && self.reuse_permission(d)?
        {
            self.save(&mut r)?;
            return Ok(true);
        }
        Ok(false)
    }
    /// Triggered only when a new session consent reaches Delivered; avoids
    /// per-tick scans while letting concurrent pending siblings advance.
    pub(crate) fn reconsider_pending_for_session(
        &mut self,
        session: &str,
        delivered_id: &str,
    ) -> Result<usize, String> {
        let store: &Store = self;
        let source_valid = store
            .all()?
            .into_iter()
            .filter(|r| r.session == session)
            .flat_map(|r| r.decisions)
            .find(|d| d.id == delivered_id)
            .is_some_and(|source| {
                matches!(
                    source.state,
                    DecisionState::Delivered | DecisionState::Settled
                ) && source.delivered_ms.is_some()
                    && source
                        .resolution
                        .as_ref()
                        .is_some_and(|res| res.response == DecisionResponse::AllowSession)
                    && source.native.as_ref().is_some_and(|n| {
                        n.transport == Some(NativeTransport::OpencodeAcp)
                            && n.resolution_provenance == Some(PermissionProvenance::User)
                            && crate::connected_opencode::execution::has_unique_allow_once(&source)
                    })
            });
        if !source_valid {
            return Ok(0);
        }
        let candidates: Vec<(String, String)> = store
            .all()?
            .into_iter()
            .filter(|r| r.session == session && !r.cancel_requested)
            .flat_map(|r| {
                let root_active = r.phase.active();
                let rid = r.id.clone();
                r.decisions
                    .into_iter()
                    .filter(move |d| {
                        d.id != delivered_id
                            && d.state == DecisionState::Pending
                            && d.native.as_ref().is_some_and(|n| {
                                n.transport == Some(NativeTransport::OpencodeAcp)
                                    && n.permission.is_some()
                            })
                            && match d.task.as_deref() {
                                None => root_active,
                                Some(task_id) => store.task(task_id).is_ok_and(|t| {
                                    t.attempts.iter().any(|a| {
                                        a.id == d.attempt
                                            && a.generation == d.generation
                                            && a.phase.active()
                                            && !a.cancel_requested
                                    })
                                }),
                            }
                    })
                    .map(move |d| (rid.clone(), d.id))
            })
            .collect();
        let mut updated = 0;
        for (root, id) in candidates {
            if self.reconsider_permission_changed(&root, &id)? {
                updated += 1;
            }
        }
        Ok(updated)
    }
}
fn same_scope(a: &PermissionScope, b: &PermissionScope) -> bool {
    a.version == 1
        && b.version == 1
        && a.actor == b.actor
        && a.issuer == b.issuer
        && a.material == b.material
        && a.option_id == b.option_id
}
pub(crate) fn intrinsic(d: &mut Decision) {
    if let Some(n) = &mut d.native {
        n.resolution_provenance = Some(PermissionProvenance::Intrinsic);
    }
}
/// Bounded additive UI contract: opaque selection, never client-authored scopes.
pub(crate) fn view(d: &Decision) -> Option<Value> {
    let p = d.native.as_ref()?.permission.as_ref()?;
    let expected = format!(
        "exact-v1-{}",
        crate::tasks::digest(
            json!([1, p.actor, p.issuer, p.material])
                .to_string()
                .as_bytes()
        )
    );
    if p.version != 1
        || p.option_id != expected
        || p.actor["role"]
            .as_str()
            .is_none_or(|r| !crate::session_contract::MEMBERS.contains(&r))
        || !matches!(
            p.material["category"].as_str(),
            Some(
                "command"
                    | "files"
                    | "permissions"
                    | "mcp"
                    | "relay"
                    | "claude_workspace_read"
                    | "opencode_shell"
                    | "historical_delegation_role"
            )
        )
    {
        return None;
    }
    let lifetime = "Valid for the matching admitted assignment and revision across reconnects and host restart until revoked or the session authority is replaced.";
    let exact_description = if p.material["category"] == "claude_workspace_read" {
        "Exact Claude tool, inputs and workspace target for this actor."
    } else if p.material["category"] == "opencode_shell" {
        "Exact OpenCode shell command and working directory for this actor. Working directory does not sandbox file arguments."
    } else {
        "Exact material request for this actor."
    };
    let mut options = vec![
        json!({"id":p.option_id,"kind":"exact","category":p.material["category"],"label":"This exact request","description":format!("{exact_description} {lifetime}"),"survives_host_restart":true,"revocation":"deck_session","lifetime":"canonical_session","actor":p.actor["role"]}),
    ];
    let fresh = crate::permission_bounds::options(d, p);
    for o in &p.options {
        if fresh.contains(o) {
            options.push(json!({"id":o.id,"kind":o.kind,"category":p.material["category"],"label":o.label,"description":format!("{} {lifetime}",o.description),"actor":p.actor["role"],"lifetime":"canonical_session","survives_host_restart":true,"revocation":"deck_session"}));
        }
    }
    Some(
        json!({"version":1,"options":options,"selected_option_id":p.selected_option,"provenance":d.native.as_ref()?.resolution_provenance,
        "unsupported":if fresh.is_empty(){json!(["No broader effect policy is qualified for this request; session consent stays exact."])}else{json!([])}}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use deck2_shared::{API, Phase, Receipt, Resolve};
    fn request(
        s: &Store,
        r: &Receipt,
        task: Option<&str>,
        id: u64,
        method: &str,
        mut params: Value,
    ) -> Decision {
        let mut caller = r.clone();
        if let Some(id) = task {
            let t = s.task(id).unwrap();
            let a = t.attempts.last().unwrap();
            caller.attempt = a.id.clone();
            caller.generation = a.generation.clone();
            caller.thread = a.native_session.clone();
            caller.turn = a.native_message.clone();
        }
        params["threadId"] = json!(caller.thread);
        params["turnId"] = json!(caller.turn);
        let mut d = crate::codex_protocol::native_decision(
            &caller,
            &caller.generation,
            caller.thread.as_deref().unwrap(),
            caller.turn.as_deref().unwrap(),
            &json!({"id":id,"method":method,"params":params}),
        )
        .unwrap();
        d.task = task.map(str::to_owned);
        s.bind_permission(&mut d).unwrap();
        d
    }
    fn command() -> Value {
        json!({"itemId":"one","command":"cargo test","cwd":"/project","environment":{"MODE":"test"},"additionalPermissions":{"network":false}})
    }
    fn add(s: &mut Store, d: &Decision) {
        let mut r = s.get(&d.command).unwrap().unwrap();
        r.decisions.push(d.clone());
        s.save(&mut r).unwrap();
    }
    fn consent(s: &mut Store, d: &Decision) {
        let option = d
            .native
            .as_ref()
            .unwrap()
            .permission
            .as_ref()
            .unwrap()
            .option_id
            .clone();
        consent_selected(s, d, &option);
    }
    fn consent_selected(s: &mut Store, d: &Decision, option: &str) {
        add(s, d);
        let response = Resolve {
            api: API,
            command_id: uuid::Uuid::new_v4().to_string(),
            expected_revision: d.revision,
            response: DecisionResponse::AllowSession,
        };
        s.resolve_scope(&d.id, &response, Some(option)).unwrap();
        assert!(
            !s.session_grant(d).unwrap(),
            "recorded consent is not delivery"
        );
        if let Some(task) = &d.task {
            s.authorize_member_response(&d.command, &d.id, task, &d.attempt)
                .unwrap()
                .unwrap();
        } else {
            s.authorize_response(&d.command, &d.id, &d.generation)
                .unwrap()
                .unwrap();
        }
        assert!(
            !s.session_grant(d).unwrap(),
            "dispatch intent is not delivery"
        );
        let mut r = s.get(&d.command).unwrap().unwrap();
        let current = r.decisions.iter_mut().find(|v| v.id == d.id).unwrap();
        current.state = DecisionState::Delivered;
        current.delivered_ms = Some(crate::now());
        s.save(&mut r).unwrap();
        assert_eq!(s.grant_source(d).unwrap(), Some(d.id.clone()));
    }
    fn member(s: &mut Store, r: &Receipt, role: &str, call: &str) -> String {
        let id = crate::session_tasks::tool(
            s,
            &r.id,
            "deck_delegate",
            &json!({"agent":role,"task":"Permission fixture"}),
            call,
        )
        .unwrap()["taskId"]
            .as_str()
            .unwrap()
            .to_string();
        let mut t = s.task(&id).unwrap();
        let a = t.attempts.last_mut().unwrap();
        a.phase = Phase::Running;
        a.native_session = Some("member-thread".into());
        a.native_message = Some("member-turn".into());
        s.save_task(&t).unwrap();
        id
    }
    // Oracle: explicit delivered consent authorizes exactly the admitted actor
    // and complete action. A changed correlation may vary; effects may not.
    #[tokio::test]
    async fn exact_scope_is_actor_isolated_and_material_complete() {
        let (_dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let mut s = app.store.lock().unwrap();
        let r = s.get("coordination-root").unwrap().unwrap();
        let first = request(
            &s,
            &r,
            None,
            1,
            "item/commandExecution/requestApproval",
            command(),
        );
        consent(&mut s, &first);
        let mut next = request(
            &s,
            &r,
            None,
            2,
            "item/commandExecution/requestApproval",
            command(),
        );
        assert!(s.reuse_permission(&mut next).unwrap());
        assert_eq!(
            next.native.as_ref().unwrap().resolution_provenance,
            Some(PermissionProvenance::ReusedGrant {
                source_decision: first.id.clone()
            })
        );
        assert_eq!(
            next.resolution.as_ref().unwrap().response,
            DecisionResponse::AllowOnce
        );
        for (key, value) in [
            ("environment", json!({"MODE":"production"})),
            ("additionalPermissions", json!({"network":true})),
            ("cwd", json!("/other")),
            ("executionKind", json!("shell")),
            ("unknownFuturePermission", json!(true)),
        ] {
            let mut p = command();
            p[key] = value;
            assert!(
                !s.session_grant(&request(
                    &s,
                    &r,
                    None,
                    3,
                    "item/commandExecution/requestApproval",
                    p
                ))
                .unwrap(),
                "changed {key}"
            );
        }
        let task = member(&mut s, &r, "apply-deep", "member-a");
        let child = request(
            &s,
            &r,
            Some(&task),
            4,
            "item/commandExecution/requestApproval",
            command(),
        );
        assert!(
            !s.session_grant(&child).unwrap(),
            "Lead consent cannot flow to a member"
        );
        consent(&mut s, &child);
        let mut t = s.task(&task).unwrap();
        t.attempts[0].phase = Phase::Completed;
        s.save_task(&t).unwrap();
        let task2 = member(&mut s, &r, "apply-deep", "member-b");
        let mut later = request(
            &s,
            &r,
            Some(&task2),
            5,
            "item/commandExecution/requestApproval",
            command(),
        );
        assert!(
            s.reuse_permission(&mut later).unwrap(),
            "same configured actor across tasks can reuse"
        );
        add(&mut s, &later);
        s.revoke_session_grants(&r.session).unwrap();
        assert!(
            s.authorize_member_response(&r.id, &later.id, &task2, &later.attempt)
                .unwrap()
                .is_none()
        );
    }
    #[tokio::test]
    async fn pending_reuse_denial_and_final_revocation_are_serialized() {
        let (_dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let mut s = app.store.lock().unwrap();
        let r = s.get("coordination-root").unwrap().unwrap();
        let first = request(
            &s,
            &r,
            None,
            1,
            "item/commandExecution/requestApproval",
            command(),
        );
        let pending = request(
            &s,
            &r,
            None,
            2,
            "item/commandExecution/requestApproval",
            command(),
        );
        add(&mut s, &pending);
        let denied = request(
            &s,
            &r,
            None,
            3,
            "item/commandExecution/requestApproval",
            command(),
        );
        add(&mut s, &denied);
        s.resolve(
            &denied.id,
            &Resolve {
                api: API,
                command_id: "explicit-denial".into(),
                expected_revision: 1,
                response: DecisionResponse::Deny,
            },
        )
        .unwrap();
        consent(&mut s, &first);
        let released = s
            .authorize_response(&r.id, &pending.id, &r.generation)
            .unwrap()
            .unwrap();
        assert!(matches!(
            released.native.unwrap().resolution_provenance,
            Some(PermissionProvenance::ReusedGrant { .. })
        ));
        let denied = s
            .authorize_response(&r.id, &denied.id, &r.generation)
            .unwrap()
            .unwrap();
        assert_eq!(denied.resolution.unwrap().response, DecisionResponse::Deny);
        let mut next = request(
            &s,
            &r,
            None,
            4,
            "item/commandExecution/requestApproval",
            command(),
        );
        s.reuse_permission(&mut next).unwrap();
        add(&mut s, &next);
        s.revoke_session_grants(&r.session).unwrap();
        assert!(
            s.authorize_response(&r.id, &next.id, &r.generation)
                .unwrap()
                .is_none()
        );
        let recorded = s
            .get(&r.id)
            .unwrap()
            .unwrap()
            .decisions
            .into_iter()
            .find(|d| d.id == first.id)
            .unwrap();
        let response = recorded.resolution.as_ref().unwrap();
        let option = &recorded
            .native
            .as_ref()
            .unwrap()
            .permission
            .as_ref()
            .unwrap()
            .option_id;
        assert!(
            s.resolve_scope(&first.id, response, Some(option)).is_ok(),
            "exact response retry must remain idempotent after revocation"
        );
        assert!(
            s.authorize_response(&r.id, &first.id, &r.generation)
                .unwrap()
                .is_none(),
            "retry never releases old RPC"
        );
    }
    // Oracle R127-Q01: intrinsic origin is durable audit data, including when
    // dispatch has no delivery acknowledgement. Restart must never invent origin
    // for historical records or replay an uncertain native RPC.
    #[tokio::test]
    async fn intrinsic_dispatch_reopen_retains_origin_and_legacy_absence() {
        let (dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let mut s = app.store.lock().unwrap();
        let r = s.get("coordination-root").unwrap().unwrap();
        let mut d = request(&s, &r, None, 81, "mcpServer/elicitation/request", json!({
            "serverName":"deck-session", "toolName":"deck_delegate", "mode":"form",
            "requestedSchema":{"type":"object","properties":{}},
            "_meta":{"codex_approval_kind":"mcp_tool_call","tool_params":{"agent":"apply-deep","task":"Inspect"}}
        }));
        intrinsic(&mut d);
        d.resolution = Some(Resolve { api: API, command_id: "intrinsic-reply".into(), expected_revision: d.revision, response: DecisionResponse::AllowOnce });
        d.state = DecisionState::Responded;
        add(&mut s, &d);
        let dispatched = s.authorize_response(&r.id, &d.id, &r.generation).unwrap().unwrap();
        assert_eq!(dispatched.state, DecisionState::Dispatching);
        assert!(dispatched.dispatch_ms.is_some());
        assert!(dispatched.delivered_ms.is_none());
        assert_eq!(dispatched.native.as_ref().unwrap().resolution_provenance, Some(PermissionProvenance::Intrinsic));
        let persisted = s.get(&r.id).unwrap().unwrap();
        assert_eq!(persisted.decisions[0], dispatched);
        for legacy in [false, true] {
            let db = dir.path().join(if legacy { "legacy-origin.db" } else { "intrinsic-origin.db" });
            s.conn.backup("main", &db, None).unwrap();
            if legacy {
                // Historical JSON genuinely omits the field; this is not null.
                let conn = rusqlite::Connection::open(&db).unwrap();
                conn.execute("UPDATE receipts SET body=json_remove(body,'$.decisions[0].native.resolution_provenance') WHERE id=?1", [&r.id]).unwrap();
            }
            let mut reopened = Store::open(&db, &s.project).unwrap();
            let recovered = reopened.get(&r.id).unwrap().unwrap();
            assert_eq!(recovered.phase, Phase::Uncertain);
            let observed = &recovered.decisions[0];
            assert_eq!(observed.state, DecisionState::Uncertain);
            assert_eq!(observed.dispatch_ms, dispatched.dispatch_ms);
            assert!(observed.delivered_ms.is_none());
            assert_eq!(observed.native.as_ref().unwrap().resolution_provenance, if legacy { None } else { Some(PermissionProvenance::Intrinsic) });
            assert!(reopened.authorize_response(&r.id, &d.id, &r.generation).unwrap().is_none());
            assert!(reopened.grant_source(observed).unwrap().is_none());
            drop(reopened);
            let reopened = Store::open(&db, &s.project).unwrap();
            assert_eq!(reopened.get(&r.id).unwrap().unwrap().decisions, recovered.decisions);
        }
    }

    #[tokio::test]
    async fn delivered_scope_survives_host_restart_without_replaying_old_request() {
        let (dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let mut s = app.store.lock().unwrap();
        let r = s.get("coordination-root").unwrap().unwrap();
        let first = request(
            &s,
            &r,
            None,
            1,
            "item/commandExecution/requestApproval",
            command(),
        );
        consent(&mut s, &first);
        let pending = request(
            &s,
            &r,
            None,
            2,
            "item/commandExecution/requestApproval",
            command(),
        );
        add(&mut s, &pending);
        let task = member(&mut s, &r, "apply-deep", "restart-member");
        let child = request(
            &s,
            &r,
            Some(&task),
            3,
            "item/commandExecution/requestApproval",
            command(),
        );
        consent(&mut s, &child);
        let db = dir.path().join("restart.db");
        s.conn.backup("main", &db, None).unwrap();
        let mut reopened = Store::open(&db, &s.project).unwrap();
        assert!(
            reopened.session_grant(&first).unwrap(),
            "delivered consent was lost on restart"
        );
        assert!(
            reopened
                .authorize_response(&r.id, &pending.id, &r.generation)
                .unwrap()
                .is_none(),
            "old RPC must not replay"
        );
        assert!(
            reopened.session_grant(&child).unwrap(),
            "delivered member consent survives restart"
        );
        assert!(
            matches!(
                reopened.authorize_member_response(&r.id, &child.id, &task, &child.attempt),
                Err(_) | Ok(None)
            ),
            "old member RPC must not replay"
        );
        let source = reopened.get(&r.id).unwrap().unwrap();
        assert_eq!(source.decisions[0].state, DecisionState::Delivered);
        assert_eq!(source.decisions[1].state, DecisionState::Invalidated);
        let mut session = reopened.session_by_id(&r.session).unwrap();
        session.contract.as_mut().unwrap().generation += 1;
        reopened.save_session(&session).unwrap();
        assert!(
            !reopened.session_grant(&first).unwrap(),
            "true canonical reseed invalidates consent"
        );
    }
    #[tokio::test]
    async fn legacy_and_scope_selection_fail_closed_without_widening() {
        let (_dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let mut s = app.store.lock().unwrap();
        let r = s.get("coordination-root").unwrap().unwrap();
        let first = request(
            &s,
            &r,
            None,
            1,
            "item/commandExecution/requestApproval",
            command(),
        );
        add(&mut s, &first);
        let response = Resolve {
            api: API,
            command_id: "select-exact-scope".into(),
            expected_revision: 1,
            response: DecisionResponse::AllowSession,
        };
        assert!(
            s.resolve_scope(&first.id, &response, Some("invented-prefix-scope"))
                .is_err()
        );
        let option = &first
            .native
            .as_ref()
            .unwrap()
            .permission
            .as_ref()
            .unwrap()
            .option_id;
        s.resolve_scope(&first.id, &response, Some(option)).unwrap();
        let mut r = s.get(&r.id).unwrap().unwrap();
        let n = r.decisions[0].native.as_mut().unwrap();
        n.permission = None;
        n.resolution_provenance = None;
        r.decisions[0].state = DecisionState::Delivered;
        r.decisions[0].delivered_ms = Some(crate::now());
        s.save(&mut r).unwrap();
        assert!(
            s.session_grant(&first).unwrap(),
            "provable exact legacy consent remains exact"
        );
        let mut unsafe_material = command();
        unsafe_material["environment"] = json!({"MODE":"production"});
        assert!(
            !s.session_grant(&request(
                &s,
                &r,
                None,
                2,
                "item/commandExecution/requestApproval",
                unsafe_material
            ))
            .unwrap()
        );
        let mut missing = r.clone();
        missing.decisions[0].task = Some("missing-original-actor".into());
        // Inject legacy evidence without a task ledger row; public writes reject it.
        s.conn
            .execute(
                "UPDATE receipts SET body=?1 WHERE id=?2",
                rusqlite::params![serde_json::to_string(&missing).unwrap(), r.id],
            )
            .unwrap();
        assert!(
            !s.session_grant(&first).unwrap(),
            "missing actor must not be guessed as Lead"
        );
        let mut unknown = r.clone();
        unknown.decisions[0].native.as_mut().unwrap().permission =
            first.native.as_ref().unwrap().permission.clone();
        unknown.decisions[0]
            .native
            .as_mut()
            .unwrap()
            .permission
            .as_mut()
            .unwrap()
            .version = 99;
        s.conn
            .execute(
                "UPDATE receipts SET body=?1 WHERE id=?2",
                rusqlite::params![serde_json::to_string(&unknown).unwrap(), r.id],
            )
            .unwrap();
        assert!(
            !s.session_grant(&first).unwrap(),
            "unknown version cannot authorize"
        );
        let mut pending = request(
            &s,
            &r,
            None,
            40,
            "item/commandExecution/requestApproval",
            command(),
        );
        pending
            .native
            .as_mut()
            .unwrap()
            .permission
            .as_mut()
            .unwrap()
            .version = 99;
        let shown = crate::execution_view::decision(&pending);
        assert!(
            shown["responses"]
                .as_array()
                .unwrap()
                .contains(&json!("allow_once"))
        );
        assert!(
            !shown["responses"]
                .as_array()
                .unwrap()
                .contains(&json!("allow_session"))
        );
        add(&mut s, &pending);
        s.resolve(
            &pending.id,
            &Resolve {
                api: API,
                command_id: "unsupported-scope-explicit-once".into(),
                expected_revision: 1,
                response: DecisionResponse::AllowOnce,
            },
        )
        .expect("unsupported scope must not disable an otherwise valid per-action response");
        assert!(
            s.authorize_response(&r.id, &pending.id, &r.generation)
                .unwrap()
                .is_some()
        );
        assert!(!s.session_grant(&pending).unwrap());
    }
    #[tokio::test]
    async fn exact_categories_reject_changed_material_and_uncertain_sources() {
        let (_dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let mut s = app.store.lock().unwrap();
        let r = s.get("coordination-root").unwrap().unwrap();
        let cases = [
            (
                "item/fileChange/requestApproval",
                json!({"itemId":"f1","changes":[{"path":"/project/a","kind":{"type":"update"},"diff":"first"}]}),
                "changes",
                json!([{"path":"/project/outside","kind":{"type":"delete"},"diff":"first"}]),
            ),
            (
                "item/permissions/requestApproval",
                json!({"permissions":{"network":{"enabled":false}},"cwd":"/project"}),
                "permissions",
                json!({"network":{"enabled":true}}),
            ),
            (
                "mcpServer/elicitation/request",
                json!({"serverName":"configured","toolName":"read","mode":"form","requestedSchema":{"type":"object","properties":{}},"_meta":{"codex_approval_kind":"mcp_tool_call","tool_params":{"resource_id":"one"},"schemaIdentity":"v1"}}),
                "_meta",
                json!({"codex_approval_kind":"mcp_tool_call","tool_params":{"resource_id":"two"},"schemaIdentity":"v1"}),
            ),
        ];
        for (i, (method, params, key, value)) in cases.into_iter().enumerate() {
            let id = 100 + i as u64 * 10;
            let source = request(&s, &r, None, id, method, params.clone());
            consent(&mut s, &source);
            assert!(
                s.session_grant(&request(&s, &r, None, id + 1, method, params.clone()))
                    .unwrap()
            );
            let mut changed = params;
            changed[key] = value;
            assert!(
                !s.session_grant(&request(&s, &r, None, id + 2, method, changed))
                    .unwrap()
            );
            let mut stored = s.get(&r.id).unwrap().unwrap();
            stored
                .decisions
                .iter_mut()
                .find(|d| d.id == source.id)
                .unwrap()
                .state = DecisionState::Uncertain;
            s.save(&mut stored).unwrap();
            assert!(
                !s.session_grant(&source).unwrap(),
                "uncertain response is not consent"
            );
        }
    }

    #[tokio::test]
    async fn assignment_edits_preserve_admitted_consent_and_fence_new_admissions() {
        let (_dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let mut s = app.store.lock().unwrap();
        let r = s.get("coordination-root").unwrap().unwrap();
        let task = member(&mut s, &r, "apply-deep", "assignment-member");
        let method = "item/commandExecution/requestApproval";
        let lead_grant = request(&s, &r, None, 200, method, command());
        let member_grant = request(&s, &r, Some(&task), 201, method, command());
        consent(&mut s, &lead_grant);
        consent(&mut s, &member_grant);
        let lead_pending = request(&s, &r, None, 202, method, command());
        let member_pending = request(&s, &r, Some(&task), 203, method, command());
        add(&mut s, &lead_pending);
        add(&mut s, &member_pending);

        let changed = s.assign_member(
            &r.session,
            "apply-deep",
            deck2_shared::MemberAssignment {
                runner_id: "codex".into(),
                model_id: "recorded-worker".into(),
                thinking: Some("high".into()),
            },
            1,
        ).unwrap();
        assert_eq!(changed.contract.unwrap().revision, 2);
        let stale_reply = Resolve {
            api: API,
            command_id: "stale-selected-scope".into(),
            expected_revision: lead_grant.revision,
            response: DecisionResponse::AllowSession,
        };
        let scope = lead_grant.native.as_ref().unwrap().permission.as_ref().unwrap();
        assert!(s.resolve_scope(&lead_grant.id, &stale_reply, Some(&scope.option_id)).is_err());
        let lead_release = s.authorize_response(&r.id, &lead_pending.id, &r.generation)
            .unwrap().unwrap();
        let member_release = s.authorize_member_response(&r.id, &member_pending.id, &task, &member_pending.attempt)
            .unwrap().unwrap();
        for (released, grant) in [(lead_release, lead_grant), (member_release, member_grant)] {
            assert_eq!(
                released.native.unwrap().resolution_provenance,
                Some(PermissionProvenance::ReusedGrant { source_decision: grant.id }),
            );
        }

        let mut settled = s.get(&r.id).unwrap().unwrap();
        settled.phase = Phase::Completed;
        s.save(&mut settled).unwrap();
        let mut settled = s.task(&task).unwrap();
        settled.attempts[0].phase = Phase::Completed;
        settled.attempts[0].settled_ms = Some(crate::now());
        s.save_task(&settled).unwrap();
        let submit = serde_json::from_value(json!({"api":API,"id":"new-assignment-root","session":r.session,
            "mode":"session_v1","prompt":"Fresh work after the assignment changed"})).unwrap();
        let mut fresh = s.admit(&submit).unwrap();
        fresh.phase = Phase::Running;
        fresh.thread = Some("fresh-thread".into());
        fresh.turn = Some("fresh-turn".into());
        s.save(&mut fresh).unwrap();
        let fresh_task = member(&mut s, &fresh, "apply-deep", "new-assignment-member");
        let fresh_lead = request(&s, &fresh, None, 204, method, command());
        let fresh_member = request(&s, &fresh, Some(&fresh_task), 205, method, command());
        assert!(!s.session_grant(&fresh_lead).unwrap());
        assert!(!s.session_grant(&fresh_member).unwrap());
    }

    #[tokio::test]
    async fn quality_regression_project_retrust_does_not_restore_grants() {
        let (_dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let mut store = app.store.lock().unwrap();
        store.set_trust(&app.project, true).unwrap();
        let mut root = store.get("coordination-root").unwrap().unwrap();
        let method = "item/commandExecution/requestApproval";
        let grant = request(&store, &root, None, 1, method, command());
        consent(&mut store, &grant);
        root = store.get(&root.id).unwrap().unwrap();
        root.phase = Phase::Completed;
        store.save(&mut root).unwrap();

        store.set_trust(&app.project, false).unwrap();
        store.set_trust(&app.project, true).unwrap();
        let submit = serde_json::from_value(json!({"api":API,"id":"retrusted-project-root",
            "session":root.session,"mode":"session_v1","prompt":"Fresh request after re-trusting"})).unwrap();
        let mut fresh = store.admit(&submit).unwrap();
        fresh.phase = Phase::Running;
        fresh.thread = Some("fresh-thread".into());
        fresh.turn = Some("fresh-turn".into());
        store.save(&mut fresh).unwrap();
        let wanted = request(&store, &fresh, None, 2, method, command());
        assert_eq!(store.grant_source(&wanted).unwrap(), None);
    }

    #[tokio::test]
    async fn profile_revocation_interrupts_only_affected_active_owners() {
        let (_dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let mut s = app.store.lock().unwrap();
        let r = s.get("coordination-root").unwrap().unwrap();
        let task = member(&mut s, &r, "apply-deep", "profile-member");
        let profile = json!({"permissions":{"network":{"enabled":true}},"cwd":"/project"});
        let child = request(
            &s,
            &r,
            Some(&task),
            1,
            "item/permissions/requestApproval",
            profile.clone(),
        );
        consent(&mut s, &child);
        let lead = request(&s, &r, None, 2, "item/permissions/requestApproval", profile);
        consent(&mut s, &lead);
        s.revoke_session_grants(&r.session).unwrap();
        assert!(
            s.get(&r.id).unwrap().unwrap().cancel_requested,
            "expanded Lead turn must be interrupted"
        );
        assert!(
            s.task(&task).unwrap().attempts[0].cancel_requested,
            "expanded member turn must be interrupted"
        );
        assert!(!s.session_grant(&child).unwrap());
        assert!(!s.session_grant(&lead).unwrap());
    }
    #[tokio::test]
    async fn unknown_material_fields_cannot_collide_with_host_descriptor_fields() {
        let (_dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let mut s = app.store.lock().unwrap();
        let r = s.get("coordination-root").unwrap().unwrap();
        let params = json!({"serverName":"configured","toolName":"read","mode":"form","requestedSchema":{"type":"object","properties":{}},"_meta":{"codex_approval_kind":"mcp_tool_call","tool_params":{"resource":"one"}},"resolvedToolName":"material-one"});
        let source = request(
            &s,
            &r,
            None,
            301,
            "mcpServer/elicitation/request",
            params.clone(),
        );
        consent(&mut s, &source);
        let mut changed = params;
        changed["resolvedToolName"] = json!("material-two");
        assert!(
            !s.session_grant(&request(
                &s,
                &r,
                None,
                302,
                "mcpServer/elicitation/request",
                changed
            ))
            .unwrap(),
            "unknown native field was overwritten by host normalization"
        );
        let params = json!({"itemId":"f1","changes":[{"path":"/project/a","kind":{"type":"update"},"diff":"first"}],"proposal":{"id":"material-one"}});
        let source = request(
            &s,
            &r,
            None,
            303,
            "item/fileChange/requestApproval",
            params.clone(),
        );
        consent(&mut s, &source);
        let mut changed = params;
        changed["proposal"]["id"] = json!("material-two");
        assert!(
            !s.session_grant(&request(
                &s,
                &r,
                None,
                304,
                "item/fileChange/requestApproval",
                changed
            ))
            .unwrap(),
            "unknown nested native ID was stripped as correlation"
        );
    }
    // Protects: changing patch text inside explicitly selected file scope can
    // reuse consent; legacy bare AllowSession must remain exact.
    #[tokio::test]
    async fn bounded_file_scope_is_explicit_and_contains_changed_patch() {
        let (dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let mut s = app.store.lock().unwrap();
        let r = s.get("coordination-root").unwrap().unwrap();
        let path = dir.path().join("bounded.rs");
        std::fs::write(&path, "before").unwrap();
        let mut d = request(
            &s,
            &r,
            None,
            801,
            "item/fileChange/requestApproval",
            json!({"itemId":"file","changes":[{"path":path,"kind":{"type":"update"},"diff":"one"}]}),
        );
        crate::permission_bounds::correlate_files(&mut d);
        s.bind_permission(&mut d).unwrap();
        let shown = view(&d).unwrap();
        assert!(
            shown["options"]
                .as_array()
                .unwrap()
                .iter()
                .any(|o| o["kind"] == "file_set"),
            "host must offer an explicit finite-file scope"
        );
        let option = option(&d, "file_set");
        consent_selected(&mut s, &d, &option);
        let mut changed = d.clone();
        changed.id = uuid::Uuid::new_v4().to_string();
        changed.request = "802".into();
        changed.state = DecisionState::Pending;
        changed.resolution = None;
        let n = changed.native.as_mut().unwrap();
        let mut p: Value = serde_json::from_str(&n.parameters).unwrap();
        p["changes"][0]["diff"] = json!("different patch");
        n.parameters = p.to_string();
        crate::permission_bounds::correlate_files(&mut changed);
        s.bind_permission(&mut changed).unwrap();
        assert!(
            s.reuse_permission(&mut changed).unwrap(),
            "selected files permit changed patch"
        );
        add(&mut s, &changed);
        assert!(
            s.authorize_response(&r.id, &changed.id, &r.generation)
                .unwrap()
                .is_some()
        );
    }

    fn option(d: &Decision, kind: &str) -> String {
        view(d).unwrap()["options"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["kind"] == kind)
            .unwrap_or_else(|| panic!("missing {kind} option"))
            .get("id")
            .unwrap()
            .as_str()
            .unwrap()
            .into()
    }
    #[tokio::test]
    async fn external_path_codex_only_offers_exact_files() {
        let (_dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let mut s = app.store.lock().unwrap();
        s.set_trust(&app.project, true).unwrap();
        let r = s.get("coordination-root").unwrap().unwrap();
        let other = crate::external_path::external_tempdir();
        let path = other.path().canonicalize().unwrap().join("change.rs");
        std::fs::write(&path, "before").unwrap();
        let d = file_request(&s, &r, None, 880, &path, "update", None);
        let scope = d.native.as_ref().unwrap().permission.as_ref().unwrap();
        assert!(scope.options.iter().any(|o| o.kind == "file_set"));
        assert!(
            !scope
                .options
                .iter()
                .any(|o| matches!(o.kind.as_str(), "folder" | "project_any"))
        );
        consent_selected(&mut s, &d, &option(&d, "file_set"));
        assert!(
            s.session_grant(&file_request(&s, &r, None, 881, &path, "update", None))
                .unwrap()
        );
        assert!(
            !s.session_grant(&file_request(
                &s,
                &r,
                None,
                882,
                &other.path().join(".gitconfig"),
                "add",
                None
            ))
            .unwrap()
        );
    }

    #[tokio::test]
    async fn external_path_codex_invalid_batch_has_no_reusable_scope() {
        let (_dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let mut s = app.store.lock().unwrap();
        s.set_trust(&app.project, true).unwrap();
        let r = s.get("coordination-root").unwrap().unwrap();
        let other = crate::external_path::external_tempdir();
        let base = other.path().canonicalize().unwrap();
        let path = base.join("file");
        let blocked = base.join(".gitconfig");
        std::fs::write(&path, "before").unwrap();
        let second = base.join("second");
        std::fs::write(&second, "other").unwrap();
        let profile = |paths: Value| {
            request(
                &s,
                &r,
                None,
                890,
                "item/permissions/requestApproval",
                json!({"itemId":"files","permissions":{"fileSystem":{"read":paths}}}),
            )
        };
        let valid = profile(json!([path, second]));
        let scope = valid.native.unwrap().permission.unwrap();
        assert_eq!(scope.material["external"].as_array().unwrap().len(), 2);
        assert!(scope.options.iter().any(|o| o.kind == "capability_subset"));
        let patch = file_request(&s, &r, None, 891, &path, "update", Some(&blocked));
        for d in [
            profile(json!([path, blocked])),
            profile(json!([blocked, path])),
            patch,
        ] {
            assert!(d.native.as_ref().unwrap().permission.is_none());
            assert!(!s.session_grant(&d).unwrap());
        }
    }

    #[tokio::test]
    async fn external_path_codex_bounded_native_replies() {
        let (dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let mut s = app.store.lock().unwrap();
        s.set_trust(&app.project, true).unwrap();
        let r = s.get("coordination-root").unwrap().unwrap();
        let other = crate::external_path::external_tempdir();
        let path = other.path().canonicalize().unwrap().join("target.txt");
        std::fs::write(&path, "before").unwrap();
        let params = json!({"itemId":"files","environmentId":"local","cwd":dir.path(),"permissions":{"fileSystem":{"entries":[{"access":"read","path":{"type":"path","path":path}}]}}});
        let mut d = request(
            &s,
            &r,
            None,
            887,
            "item/permissions/requestApproval",
            params.clone(),
        );
        assert!(crate::codex_protocol::allow_admitted_yolo(
            &mut d,
            &params,
            dir.path(),
            false
        ));
        assert_eq!(
            crate::codex_protocol::native_reply(&d).unwrap(),
            json!({"permissions":params["permissions"],"scope":"turn"})
        );
        assert!(s.permission_current(&d).unwrap());
        for invalid in [
            json!({"fileSystem":{"read":[other.path()]}}),
            json!({"fileSystem":{"read":[path]},"network":{"enabled":true}}),
            json!({"fileSystem":{"read":[other.path().join(".gitconfig")]}}),
            json!({"fileSystem":{"entries":[{"access":"write","path":{"type":"glob","pattern":"*"}}]}}),
        ] {
            let mut changed = params.clone();
            changed["permissions"] = invalid;
            let mut rejected = request(
                &s,
                &r,
                None,
                888,
                "item/permissions/requestApproval",
                changed.clone(),
            );
            assert!(!crate::codex_protocol::allow_admitted_yolo(
                &mut rejected,
                &changed,
                dir.path(),
                true
            ));
        }
        std::fs::rename(&path, path.with_extension("old")).unwrap();
        std::fs::write(&path, "replacement").unwrap();
        assert!(!s.permission_current(&d).unwrap());
    }

    fn file_request(
        s: &Store,
        r: &Receipt,
        task: Option<&str>,
        id: u64,
        path: &std::path::Path,
        op: &str,
        dest: Option<&std::path::Path>,
    ) -> Decision {
        let mut d = request(
            s,
            r,
            task,
            id,
            "item/fileChange/requestApproval",
            json!({"itemId":"file","changes":[{"path":path,"kind":{"type":op,"move_path":dest},"diff":format!("patch-{id}")}]}),
        );
        crate::permission_bounds::correlate_files(&mut d);
        s.bind_permission(&mut d).unwrap();
        d
    }
    // Oracle: only disclosed operations/paths may vary; both move endpoints,
    // member ownership and fresh symlink resolution are effect boundaries.
    #[tokio::test]
    async fn bounded_files_reject_paths_operations_missing_proposals_and_release_races() {
        let (dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let mut s = app.store.lock().unwrap();
        let r = s.get("coordination-root").unwrap().unwrap();
        let folder = dir.path().join("src");
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("a.rs");
        let other = folder.join("b.rs");
        std::fs::write(&path, "a").unwrap();
        std::fs::write(&other, "b").unwrap();
        let task = member(&mut s, &r, "apply-deep", "files-member");
        let first = file_request(&s, &r, Some(&task), 810, &path, "update", None);
        consent_selected(&mut s, &first, &option(&first, "folder"));
        let later = file_request(&s, &r, Some(&task), 811, &other, "update", None);
        assert!(s.session_grant(&later).unwrap());
        for (id, p, op, dest) in [
            (812, dir.path().join("outside"), "update", None),
            (813, other.clone(), "delete", None),
            (814, other.clone(), "add", None),
            (815, path.clone(), "update", Some(other.clone())),
        ] {
            assert!(
                !s.session_grant(&file_request(
                    &s,
                    &r,
                    Some(&task),
                    id,
                    &p,
                    op,
                    dest.as_deref()
                ))
                .unwrap()
            );
        }
        let lead = file_request(&s, &r, None, 816, &path, "update", None);
        assert!(
            !s.session_grant(&lead).unwrap(),
            "member consent cannot authorize lead"
        );
        let mut missing = later.clone();
        missing.native.as_mut().unwrap().file_proposal = None;
        s.bind_permission(&mut missing).unwrap();
        assert!(
            !s.session_grant(&missing).unwrap(),
            "uncorrelated proposal cannot reuse a path scope"
        );
        // The stored candidate must be checked again at release after lookup.
        let mut next = file_request(&s, &r, Some(&task), 817, &other, "update", None);
        assert!(s.reuse_permission(&mut next).unwrap());
        add(&mut s, &next);
        let external = tempfile::tempdir().unwrap();
        let outside = external.path().join("escape");
        std::fs::write(&outside, "x").unwrap();
        std::fs::remove_file(&other).unwrap();
        std::os::unix::fs::symlink(&outside, &other).unwrap();
        assert!(
            s.authorize_member_response(&r.id, &next.id, &task, &next.attempt)
                .unwrap()
                .is_none(),
            "symlink switch after lookup must block release"
        );
        let finite = file_request(&s, &r, None, 818, &path, "update", None);
        consent_selected(&mut s, &finite, &option(&finite, "file_set"));
        let inside = folder.join("new.rs");
        std::fs::write(&inside, "new").unwrap();
        assert!(
            !s.session_grant(&file_request(&s, &r, None, 819, &inside, "update", None))
                .unwrap()
        );
        let moving = file_request(&s, &r, None, 820, &path, "update", Some(&inside));
        consent_selected(&mut s, &moving, &option(&moving, "folder"));
        assert!(
            s.session_grant(&file_request(
                &s,
                &r,
                None,
                821,
                &inside,
                "update",
                Some(&path)
            ))
            .unwrap()
        );
        assert!(
            !s.session_grant(&file_request(
                &s,
                &r,
                None,
                822,
                &path,
                "update",
                Some(&dir.path().join("escape.rs"))
            ))
            .unwrap()
        );
        // Legacy bare selection remains exact even though broader options exist.
        let exact = file_request(&s, &r, None, 823, &inside, "add", None);
        consent(&mut s, &exact);
        assert!(
            !s.session_grant(&file_request(&s, &r, None, 824, &inside, "add", None))
                .unwrap()
        );
    }
    #[tokio::test]
    async fn capability_subsets_reject_network_write_unknown_deny_and_environment_escalation() {
        let (dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let mut s = app.store.lock().unwrap();
        let r = s.get("coordination-root").unwrap().unwrap();
        let folder = dir.path().join("capabilities");
        std::fs::create_dir(&folder).unwrap();
        let p = json!({"cwd":dir.path(),"environmentId":"local","startedAtMs":1,"permissions":{"network":{"enabled":false},"fileSystem":{"read":[folder]}}});
        let first = request(
            &s,
            &r,
            None,
            830,
            "item/permissions/requestApproval",
            p.clone(),
        );
        consent_selected(&mut s, &first, &option(&first, "capability_subset"));
        let mut child = p.clone();
        child["startedAtMs"] = json!(2);
        child["permissions"]["fileSystem"]["read"] = json!([folder.join("new.rs")]);
        assert!(
            s.session_grant(&request(
                &s,
                &r,
                None,
                831,
                "item/permissions/requestApproval",
                child.clone()
            ))
            .unwrap()
        );
        for changed in [
            {
                let mut p = child.clone();
                p["permissions"]["network"]["enabled"] = json!(true);
                p
            },
            {
                let mut p = child.clone();
                p["permissions"]["fileSystem"]["write"] = json!([folder]);
                p
            },
            {
                let mut p = child.clone();
                p["permissions"]["unknown"] = json!(true);
                p
            },
            {
                let mut p = child.clone();
                p["permissions"]["fileSystem"]["entries"] =
                    json!([{"access":"deny","path":{"type":"path","path":folder}}]);
                p
            },
            {
                let mut p = child.clone();
                p["environmentId"] = json!("other");
                p
            },
            {
                let mut p = child.clone();
                p["permissions"]["fileSystem"]["read"] = json!([dir.path()]);
                p
            },
        ] {
            assert!(
                !s.session_grant(&request(
                    &s,
                    &r,
                    None,
                    832,
                    "item/permissions/requestApproval",
                    changed
                ))
                .unwrap()
            );
        }
        let mut network = p;
        network["permissions"]["network"]["enabled"] = json!(true);
        let first = request(
            &s,
            &r,
            None,
            833,
            "item/permissions/requestApproval",
            network.clone(),
        );
        consent_selected(&mut s, &first, &option(&first, "capability_subset"));
        network["permissions"] = json!({});
        assert!(
            s.session_grant(&request(
                &s,
                &r,
                None,
                834,
                "item/permissions/requestApproval",
                network
            ))
            .unwrap()
        );
    }
    #[tokio::test]
    async fn project_any_command_reuses_without_crossing_protected_boundaries() {
        let (dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let mut s = app.store.lock().unwrap();
        let r = s.get("coordination-root").unwrap().unwrap();
        let method = "item/commandExecution/requestApproval";
        let first = request(&s, &r, None, 846, method,
            json!({"command":"cargo check","cwd":dir.path()}));
        consent_selected(&mut s, &first, &option(&first, "project_any"));
        for (command, reusable) in [
            ("printf done", true),
            ("git -C . status || echo retry", true),
            ("git checkout -- f", false),
            ("echo ready | git stash drop", false),
            ("git -C / status", false),
        ] {
            let next = request(&s, &r, None, 847, method, json!({"command":command,"cwd":dir.path()}));
            assert_eq!(s.session_grant(&next).unwrap(), reusable, "{command}");
            if !reusable {
                assert!(next.native.unwrap().permission.is_none());
            }
        }
        let outside = request(&s, &r, None, 848, method, json!({"command":"printf done","cwd":"/"}));
        assert!(!s.session_grant(&outside).unwrap());
        let network = request(&s, &r, None, 849, method,
            json!({"command":"printf done","cwd":dir.path(),"additionalPermissions":{"network":{"enabled":true}}}));
        assert!(!s.session_grant(&network).unwrap());
    }

    #[tokio::test]
    async fn qualified_argv_scope_decodes_whole_command_and_preserves_context() {
        let (dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let mut s = app.store.lock().unwrap();
        let r = s.get("coordination-root").unwrap().unwrap();
        let p = json!({"command":"cargo test --lib","cwd":dir.path(),"environment":{"MODE":"test"},"proposedExecpolicyAmendment":["cargo","test"],"additionalPermissions":{"network":{"enabled":false}},"kind":"command"});
        let first = request(
            &s,
            &r,
            None,
            840,
            "item/commandExecution/requestApproval",
            p.clone(),
        );
        consent_selected(&mut s, &first, &option(&first, "argv_prefix"));
        for text in [
            "cargo test --workspace",
            "cargo test --test integration test_filter -- --nocapture --test-threads=1",
        ] {
            let mut next = p.clone();
            next["command"] = json!(text);
            assert!(
                s.session_grant(&request(
                    &s,
                    &r,
                    None,
                    841,
                    "item/commandExecution/requestApproval",
                    next
                ))
                .unwrap()
            );
        }
        for text in [
            "cargo test; touch x",
            "cargo test && cargo publish",
            "cargo test $(id)",
            "sh -c cargo test",
            "env cargo test",
            "cargo test > x",
            "cargo test --config x",
            "cargo test --manifest-path x",
            "cargo test -- --test-threads=0",
            "cargo test --test -p",
            "cargo test\nwhoami",
            "cargo test --features x",
            "cargo test -- --format json",
        ] {
            let mut next = p.clone();
            next["command"] = json!(text);
            assert!(
                !s.session_grant(&request(
                    &s,
                    &r,
                    None,
                    842,
                    "item/commandExecution/requestApproval",
                    next
                ))
                .unwrap(),
                "{text}"
            );
        }
        for (key, value) in [
            ("environment", json!({"MODE":"prod"})),
            ("cwd", json!(dir.path().join("different"))),
            ("additionalPermissions", json!({"network":{"enabled":true}})),
            ("kind", json!("stdin")),
            ("unknown", json!(true)),
        ] {
            let mut next = p.clone();
            next[key] = value;
            assert!(
                !s.session_grant(&request(
                    &s,
                    &r,
                    None,
                    843,
                    "item/commandExecution/requestApproval",
                    next
                ))
                .unwrap()
            );
        }
        let source = s
            .get(&r.id)
            .unwrap()
            .unwrap()
            .decisions
            .into_iter()
            .find(|d| d.id == first.id)
            .unwrap();
        let response = source.resolution.as_ref().unwrap().clone();
        let selected = source
            .native
            .as_ref()
            .unwrap()
            .permission
            .as_ref()
            .unwrap()
            .selected_option
            .as_ref()
            .unwrap()
            .clone();
        s.revoke_session_grants(&r.session).unwrap();
        assert!(
            s.resolve_scope(&first.id, &response, Some(&selected))
                .is_ok()
        );
        assert!(!s.session_grant(&first).unwrap());
    }

    #[tokio::test]
    async fn selected_scope_persists_without_redelivery_and_unknown_tools_stay_exact() {
        let (dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let mut s = app.store.lock().unwrap();
        let r = s.get("coordination-root").unwrap().unwrap();
        let path = dir.path().join("restart.rs");
        std::fs::write(&path, "first").unwrap();
        let first = file_request(&s, &r, None, 850, &path, "update", None);
        let selected = option(&first, "file_set");
        consent_selected(&mut s, &first, &selected);
        let stored = s
            .get(&r.id)
            .unwrap()
            .unwrap()
            .decisions
            .into_iter()
            .find(|d| d.id == first.id)
            .unwrap();
        assert!(
            s.resolve_scope(
                &first.id,
                stored.resolution.as_ref().unwrap(),
                Some(&option(&first, "folder"))
            )
            .is_err(),
            "UUID cannot change selected scope"
        );
        let next = file_request(&s, &r, None, 851, &path, "update", None);
        assert!(s.session_grant(&next).unwrap());
        let db = dir.path().join("bounded-reopen.db");
        s.conn.backup("main", &db, None).unwrap();
        let reopened = Store::open(&db, &s.project).unwrap();
        assert!(reopened.session_grant(&next).unwrap());
        let stored = reopened
            .get(&r.id)
            .unwrap()
            .unwrap()
            .decisions
            .into_iter()
            .find(|d| d.id == first.id)
            .unwrap();
        assert_eq!(
            stored.native.as_ref().unwrap().resolution_provenance,
            Some(PermissionProvenance::User)
        );
        assert_eq!(
            stored
                .native
                .as_ref()
                .unwrap()
                .permission
                .as_ref()
                .unwrap()
                .selected_option
                .as_ref(),
            Some(&selected)
        );
        {
            let method = "mcpServer/elicitation/request";
            let p = json!({"serverName":"configured","toolName":"search","mode":"form","requestedSchema":{"type":"object","properties":{}},"_meta":{"codex_approval_kind":"mcp_tool_call","tool_params":{"query":"one","id":"resource"},"schemaIdentity":"v1"}});
            let first = request(&s, &r, None, 852, method, p.clone());
            let v = view(&first).unwrap();
            assert_eq!(v["options"].as_array().unwrap().len(), 1);
            consent(&mut s, &first);
            let mut changed = p;
            changed["_meta"]["tool_params"]["query"] = json!("two");
            assert!(
                !s.session_grant(&request(&s, &r, None, 853, method, changed))
                    .unwrap()
            );
        }
    }
    // R129-Q01: scope is immutable UUID payload, omission and explicit exact
    // are equivalent, and retries return evidence rather than release effects.
    #[tokio::test]
    async fn scope_retry_payload_is_immutable_across_http_restart_and_revocation() {
        use axum::{body::Body, http::Request};
        use http_body_util::BodyExt;
        use tower::ServiceExt;
        let (dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let router = crate::server::router(app.clone());
        let auth = router.clone().oneshot(Request::post("/auth")
            .header("host", "127.0.0.1:32123")
            .header("origin", "http://127.0.0.1:32123")
            .body(Body::from(app.issue_launch())).unwrap()).await.unwrap();
        let cookie = auth.headers()["set-cookie"].to_str().unwrap()
            .split(';').next().unwrap().to_owned();
        let mut cases = Vec::new();
        {
            let mut s = app.store.lock().unwrap();
            let r = s.get("coordination-root").unwrap().unwrap();
            let path = dir.path().join("retry.rs");
            std::fs::write(&path, "first").unwrap();
            for (i, kind) in ["file_set", "omitted", "exact"].into_iter().enumerate() {
                let d = file_request(&s, &r, None, 900+i as u64, &path, "update", None);
                let exact = option(&d, "exact");
                let broad = option(&d, "file_set");
                let selection = match kind { "file_set" => Some(broad.as_str()), "exact" => Some(exact.as_str()), _ => None };
                add(&mut s, &d);
                let response = Resolve { api: API, command_id: uuid::Uuid::new_v4().to_string(), expected_revision: d.revision, response: DecisionResponse::AllowSession };
                s.resolve_scope(&d.id, &response, selection).unwrap();
                s.authorize_response(&r.id, &d.id, &r.generation).unwrap().unwrap();
                let mut receipt = s.get(&r.id).unwrap().unwrap();
                let stored = receipt.decisions.iter_mut().find(|v| v.id == d.id).unwrap();
                stored.state = DecisionState::Delivered;
                stored.delivered_ms = Some(crate::now());
                s.save(&mut receipt).unwrap();
                cases.push((d, response, exact, broad, kind == "file_set"));
            }
        }
        for stage in 0..3 {
            if stage == 1 {
                let mut s = app.store.lock().unwrap();
                let db = dir.path().join("retry.db");
                s.conn.backup("main", &db, None).unwrap();
                *s = Store::open(&db, &s.project).unwrap();
            } else if stage == 2 {
                let mut s = app.store.lock().unwrap();
                s.revoke_session_grants(&cases[0].0.session).unwrap();
            }
            for (d, response, exact, broad, is_broad) in &cases {
                let before = app.store.lock().unwrap().get(&d.command).unwrap().unwrap();
                let stored = before.decisions.iter().find(|v| v.id == d.id).unwrap();
                for selection in [None, Some(exact.as_str()), Some(broad.as_str())] {
                    let mut payload = serde_json::to_value(response).unwrap();
                    if let Some(id) = selection { payload["scope_option_id"] = json!(id); }
                    let result = router.clone().oneshot(Request::post(format!("/api/decisions/{}/responses", d.id))
                        .header("host", "127.0.0.1:32123")
                        .header("origin", "http://127.0.0.1:32123")
                        .header("cookie", &cookie).header("content-type", "application/json")
                        .body(Body::from(payload.to_string())).unwrap()).await.unwrap();
                    let equivalent = *is_broad == (selection == Some(broad.as_str()));
                    assert_eq!(result.status().as_u16(), if equivalent {200} else {409}, "stage={stage} broad={is_broad} selection={selection:?}");
                    if equivalent {
                        let body = result.into_body().collect().await.unwrap().to_bytes();
                        assert_eq!(serde_json::from_slice::<Decision>(&body).unwrap(), *stored);
                    }
                    let mut s = app.store.lock().unwrap();
                    assert_eq!(s.get(&d.command).unwrap().unwrap(), before, "retry mutated durable evidence");
                    assert!(s.authorize_response(&d.command, &d.id, &d.generation).unwrap().is_none(), "retry released old RPC");
                }
                let mut s = app.store.lock().unwrap();
                let other = cases.iter().find(|(other, ..)| other.id != d.id).unwrap();
                assert!(s.resolve_scope(&other.0.id, response, None).is_err(), "global UUID cannot bind another decision");
                let mut changed = response.clone(); changed.response = DecisionResponse::Deny;
                assert!(s.resolve_scope(&d.id, &changed, None).is_err(), "UUID cannot change response kind");
            }
        }
    }

    // UI27-Q01: only durable terminal evidence frees a retained browser UUID.
    #[tokio::test]
    async fn terminal_scope_rejection_is_exact_durable_and_fenced() {
        use axum::{body::Body, http::Request};
        use http_body_util::BodyExt;
        use tower::ServiceExt;
        let (dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let router = crate::server::router(app.clone());
        let auth = router.clone().oneshot(Request::post("/auth")
            .header("host", "127.0.0.1:32123").header("origin", "http://127.0.0.1:32123")
            .body(Body::from(app.issue_launch())).unwrap()).await.unwrap();
        let cookie = auth.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
        let d = {
            let mut s = app.store.lock().unwrap();
            let r = s.get("coordination-root").unwrap().unwrap();
            let path = dir.path().join("rejected.rs"); std::fs::write(&path, "first").unwrap();
            let d = file_request(&s, &r, None, 950, &path, "update", None);
            add(&mut s, &d); d
        };
        let payload = json!({"api":API,"command_id":uuid::Uuid::new_v4().to_string(),
            "expected_revision":d.revision,"response":{"type":"allow_session"},"scope_option_id":"stale-option"});
        let send = |tail: &str, body: Value, authenticated: bool| {
            let req = Request::post(format!("/api/decisions/{}/responses{}", d.id, tail))
                .header("host", "127.0.0.1:32123").header("origin", "http://127.0.0.1:32123")
                .header("cookie", if authenticated {cookie.as_str()} else {""})
                .header("content-type", "application/json").body(Body::from(body.to_string())).unwrap();
            let router = router.clone();
            async move { let r = router.oneshot(req).await.unwrap(); let status=r.status().as_u16();
                let bytes=r.into_body().collect().await.unwrap().to_bytes();
                (status, serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null)) }
        };
        assert_ne!(send("/reconcile",payload.clone(),true).await.1["code"], "permission_response_not_accepted", "absence is not evidence");
        assert_eq!(send("",payload.clone(),false).await.0,403);
        let (status, proof) = send("",payload.clone(),true).await;
        assert_eq!(status,409); assert_eq!(proof["code"],"permission_response_not_accepted");
        assert_eq!(proof["submission"],payload); assert_eq!(proof["terminal"],true);
        assert_eq!(proof["accepted_response"],Value::Null);
        assert_eq!(send("/reconcile",payload.clone(),true).await.1,proof);
        for key in ["scope_option_id","expected_revision","response","extra"] {
            let mut changed=payload.clone(); changed[key]=match key {"expected_revision"=>json!(99),"response"=>json!({"type":"deny"}),_=>json!("different")};
            assert_ne!(send("/reconcile",changed.clone(),true).await.1["code"],proof["code"]);
            assert_ne!(send("",changed,true).await.1["code"],proof["code"]);
        }
        // A valid exact scope under the rejected UUID must remain fenced.
        let mut corrected=payload.clone(); corrected["scope_option_id"]=json!(option(&d,"exact"));
        assert_ne!(send("",corrected.clone(),true).await.1["code"],proof["code"]);
        {
            let mut s=app.store.lock().unwrap();
            let body: Resolve=serde_json::from_value(json!({"api":API,"command_id":payload["command_id"],"expected_revision":d.revision,"response":{"type":"allow_session"}})).unwrap();
            assert!(s.resolve(&d.id,&body).is_err(),"generic admission cannot bypass fence");
            s.revoke_session_grants(&d.session).unwrap();
            let db=dir.path().join("rejection.db");s.conn.backup("main",&db,None).unwrap();
            *s=Store::open(&db,&s.project).unwrap();
        }
        assert_eq!(send("/reconcile",payload.clone(),true).await.1,proof);
        assert_eq!(send("",payload,true).await.1,proof);
        corrected["command_id"]=json!(uuid::Uuid::new_v4().to_string());
        corrected["response"]=json!({"type":"deny"});corrected.as_object_mut().unwrap().remove("scope_option_id");
        assert_ne!(send("",corrected,true).await.1["code"],proof["code"]);
    }

    #[tokio::test]
    async fn terminal_rejection_cannot_certify_acceptance_uncertainty_or_failed_commit() {
        let (dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let mut s = app.store.lock().unwrap();
        let r = s.get("coordination-root").unwrap().unwrap();
        let path = dir.path().join("proof.rs"); std::fs::write(&path,"before").unwrap();
        for (i, case) in ["accepted", "uncertain", "failed-write", "failed-commit", "null", "extra", "nested", "wrong-api", "wrong-id"].into_iter().enumerate() {
            let d = file_request(&s,&r,None,1000+i as u64,&path,"update",None); add(&mut s,&d);
            let mut body=json!({"api":API,"command_id":uuid::Uuid::new_v4().to_string(),"expected_revision":d.revision,
                "response":{"type":"allow_session"},"scope_option_id":"stale"});
            match case {
                "accepted" => { let mut accepted=body.clone();accepted["scope_option_id"]=json!(option(&d,"exact"));s.resolve_submission(&d.id,&accepted).unwrap(); },
                "uncertain" => { let mut receipt=s.get(&d.command).unwrap().unwrap();let item=receipt.decisions.iter_mut().find(|v|v.id==d.id).unwrap(); item.state=DecisionState::Uncertain;item.dispatch_ms=Some(crate::now());s.save(&mut receipt).unwrap(); },
                "failed-write" => s.conn.execute_batch("CREATE TEMP TRIGGER fail_rejection BEFORE INSERT ON permission_rejections BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap(),
                "failed-commit" => s.conn.execute_batch("PRAGMA foreign_keys=ON; CREATE TEMP TABLE rejection_parent(id INTEGER PRIMARY KEY); CREATE TEMP TABLE rejection_failure(id INTEGER REFERENCES rejection_parent(id) DEFERRABLE INITIALLY DEFERRED); CREATE TEMP TRIGGER fail_rejection_commit AFTER INSERT ON permission_rejections BEGIN INSERT INTO rejection_failure VALUES (1); END;").unwrap(),
                "null" => body["scope_option_id"]=Value::Null,
                "extra" => body["extra"]=Value::Null,
                "nested" => body["response"]["extra"]=Value::Null,
                "wrong-api" => body["api"]=json!(0),
                "wrong-id" => body["command_id"]=json!("bad"),
                _=> unreachable!(),
            }
            let before=s.get(&d.command).unwrap().unwrap();
            assert!(s.resolve_submission(&d.id,&body).is_err(),"{case}");
            assert!(s.reconcile_permission(&d.id,&body).is_err(),"false proof: {case}");
            assert_eq!(s.get(&d.command).unwrap().unwrap(),before,"mutated {case}");
            if case=="failed-write" { s.conn.execute_batch("DROP TRIGGER fail_rejection").unwrap(); }
            if case=="failed-commit" { assert!(s.conn.is_autocommit());s.conn.execute_batch("DROP TRIGGER fail_rejection_commit").unwrap(); }
        }
    }
    // Competing payloads under one UUID: whichever reaches the serialized
    // boundary first determines whether there is acceptance or terminal rejection.
    #[tokio::test]
    async fn rejection_and_admission_race_has_one_durable_winner() {
        let (dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        for round in 0..8 {
            let (d, stale, valid) = {
                let mut s=app.store.lock().unwrap();let r=s.get("coordination-root").unwrap().unwrap();
                let path=dir.path().join(format!("race-{round}.rs")); std::fs::write(&path,"before").unwrap();
                let d=file_request(&s,&r,None,1100+round,&path,"update",None); add(&mut s,&d);
                let stale=json!({"api":API,"command_id":uuid::Uuid::new_v4().to_string(),"expected_revision":d.revision,
                    "response":{"type":"allow_session"},"scope_option_id":"stale"});
                let mut valid=stale.clone();valid["scope_option_id"]=json!(option(&d,"exact"));(d,stale,valid)
            };
            let barrier=std::sync::Barrier::new(2);
            let (a,b)=std::thread::scope(|scope| {
                let a=scope.spawn(|| {barrier.wait();app.store.lock().unwrap().resolve_submission(&d.id,&stale).is_ok()});
                let b=scope.spawn(|| {barrier.wait();app.store.lock().unwrap().resolve_submission(&d.id,&valid).is_ok()});
                (a.join().unwrap(),b.join().unwrap())
            });
            assert!(!a);
            let mut s=app.store.lock().unwrap();
            let proof=s.reconcile_permission(&d.id,&stale);
            assert_eq!(proof.is_ok(),!b);
            assert_eq!(s.resolve_submission(&d.id,&valid).is_ok(),b);
            assert!(s.resolve_submission(&d.id,&stale).is_err());
            if !b {
                let mut corrected=valid.clone();corrected["command_id"]=json!(uuid::Uuid::new_v4().to_string());
                corrected["response"]=json!({"type":"deny"});corrected.as_object_mut().unwrap().remove("scope_option_id");
                assert!(s.resolve_submission(&d.id,&corrected).is_ok());
                assert!(s.reconcile_permission(&d.id,&stale).is_err(),"no proof once another UUID accepted");
                assert!(s.resolve_submission(&d.id,&valid).is_err());
            }
        }
    }

    // Oracle: a browser can only select an option offered for this immutable
    // decision, even when it learns another freshly computed valid option ID.
    #[tokio::test]
    async fn recomputed_but_unoffered_scope_cannot_replace_original_offer() {
        let (dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let mut s = app.store.lock().unwrap();
        let r = s.get("coordination-root").unwrap().unwrap();
        let a = dir.path().join("original");
        let b = dir.path().join("replacement");
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        for p in [&a, &b] {
            std::fs::write(p.join("a.rs"), "a").unwrap();
        }
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&a, &link).unwrap();
        let d = file_request(&s, &r, None, 860, &link.join("a.rs"), "update", None);
        add(&mut s, &d);
        let old = option(&d, "file_set");
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&b, &link).unwrap();
        let fresh = s
            .permission_scope(&d)
            .unwrap()
            .unwrap()
            .options
            .into_iter()
            .find(|o| o.kind == "file_set")
            .unwrap();
        assert_ne!(fresh.id, old);
        let response = Resolve {
            api: API,
            command_id: uuid::Uuid::new_v4().to_string(),
            expected_revision: d.revision,
            response: DecisionResponse::AllowSession,
        };
        assert!(
            s.resolve_scope(&d.id, &response, Some(&fresh.id)).is_err(),
            "newly valid but never offered ID cannot select scope"
        );
        let current = s
            .get(&r.id)
            .unwrap()
            .unwrap()
            .decisions
            .into_iter()
            .find(|v| v.id == d.id)
            .unwrap();
        assert_eq!(current.state, DecisionState::Pending);
        assert!(current.resolution.is_none());
    }

    fn opencode_shell_decision(
        s: &Store,
        r: &Receipt,
        task: Option<&str>,
        id: u64,
        command: &str,
        workdir: &std::path::Path,
        extra_raw: Option<(&str, Value)>,
    ) -> Decision {
        let mut raw = json!({"command": command, "workdir": workdir});
        if let Some((k, v)) = extra_raw {
            raw[k] = v;
        }
        let (attempt, generation, thread, turn) = if let Some(tid) = task {
            let t = s.task(tid).unwrap();
            let a = t.attempts.last().unwrap();
            (
                a.id.clone(),
                a.generation.clone(),
                a.native_session.clone().unwrap(),
                a.native_message.clone().unwrap(),
            )
        } else {
            (
                r.attempt.clone(),
                r.generation.clone(),
                r.thread.clone().unwrap(),
                r.turn.clone().unwrap(),
            )
        };
        let params = json!({
            "sessionId": thread,
            "toolCall": {
                "toolCallId": format!("call_{id}"),
                "name": "shell",
                "kind": "execute",
                "rawInput": raw,
            },
            "options": [
                {"optionId": "once", "kind": "allow_once"},
                {"optionId": "reject", "kind": "reject_once"},
            ],
        });
        let identity = if let Some(shell) =
            crate::connected_opencode::execution::verified_shell_material(
                &params,
                Some(std::path::Path::new(&s.project)),
            )
        {
            Some(
                json!({
                    "v": 1,
                    "kind": "opencode_shell", "policy_revision": 2,
                    "tool": shell.tool,
                    "command": shell.command,
                    "cwd": shell.cwd,
                    "raw_cwd": shell.raw_cwd,
                })
                .to_string(),
            )
        } else {
            None
        };
        let mut d = Decision {
            task: task.map(str::to_owned),
            native: Some(deck2_shared::NativeApproval {
                file_proposal: None,
                resolution_provenance: None,
                permission: None,
                transport: Some(NativeTransport::OpencodeAcp),
                method: crate::connected_opencode::ACP_PERMISSION_METHOD.into(),
                parameters: json!({
                    "threadId": thread,
                    "turnId": turn,
                    "toolCallId": format!("call_{id}"),
                    "permission": "bash",
                    "patterns": [command],
                    "params": params,
                })
                .to_string(),
                summary: format!("OpenCode bash: {command}"),
                identity,
                always_note: None,
            }),
            id: uuid::Uuid::new_v4().to_string(),
            session: r.session.clone(),
            command: r.id.clone(),
            attempt,
            generation,
            thread,
            turn,
            item: format!("call_{id}"),
            request: json!(format!("req_{id}")).to_string(),
            revision: 1,
            state: DecisionState::Pending,
            file: None,
            questions: vec![],
            resolution: None,
            dispatch_ms: None,
            delivered_ms: None,
            grant_consumed: false,
            detail: "fixture".into(),
        };
        s.bind_permission(&mut d).unwrap();
        d
    }

    // Protects: OpenCode 2.x shell session consent enforces role isolation,
    // command_family union coverage with rechecked provenance, pending sibling
    // reconsideration, cross-directory rejection, revocation, untrusted/
    // protected-Git exclusions, spoofed selectors, and suppression of legacy bare grants.
    #[tokio::test]
    async fn opencode_shell_family_reuse_union_reconsider_isolation_and_revocation() {
        use std::os::unix::fs::PermissionsExt;
        const CHILD_KEY: &str = "DECK2_OPENCODE_POLICY_TEST_CHILD";
        if std::env::var_os(CHILD_KEY).is_none() {
            let d = tempfile::tempdir().unwrap();
            let binary = d.path().join("opencode");
            std::fs::write(&binary, "#!/bin/sh\nexit 0\n").unwrap();
            std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "permission_policy::tests::opencode_shell_family_reuse_union_reconsider_isolation_and_revocation",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(CHILD_KEY, "1")
                .env("DECK2_OPENCODE", &binary)
                .env("HOME", d.path())
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let (_dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let root = std::fs::canonicalize(&app.project).unwrap();
        let sub = root.join("sub");
        std::fs::create_dir(&sub).unwrap();
        let mut s = app.store.lock().unwrap();

        // Switch session contract members to opencode runner identity for this scope oracle.
        let mut session = s.session_by_id("coordination-session").unwrap();
        let contract = session.contract.as_mut().unwrap();
        for role in ["lead", "apply-deep", "apply-fast", "quality", "investigate"] {
            contract.members.insert(
                role.into(),
                deck2_shared::MemberAssignment {
                    runner_id: "opencode".into(),
                    model_id: "a/model/revision".into(),
                    thinking: Some("off".into()),
                },
            );
        }
        s.save_session(&session).unwrap();
        let mut r = s.get("coordination-root").unwrap().unwrap();
        r.configuration.as_mut().unwrap().session_contract = session.contract.clone();
        s.save(&mut r).unwrap();

        // Untrusted project: no reusable scope or allow_session offer.
        s.set_trust(&app.project, false).unwrap();
        let untrusted = opencode_shell_decision(&s, &r, None, 1, "rg foo src", &root, None);
        assert!(untrusted.native.as_ref().unwrap().permission.is_none());
        assert!(!s.session_grant(&untrusted).unwrap());
        let shown = crate::execution_view::decision(&untrusted);
        assert!(
            !shown["responses"]
                .as_array()
                .unwrap()
                .contains(&json!("allow_session"))
        );

        s.set_trust(&app.project, true).unwrap();
        // Reset revocation fence on receipt snapshot after retrust to match fresh admission.
        let fresh_rev = s
            .session_by_id(&r.session)
            .unwrap()
            .contract
            .unwrap()
            .grants_revoked_at;
        r.configuration
            .as_mut()
            .unwrap()
            .session_contract
            .as_mut()
            .unwrap()
            .grants_revoked_at = fresh_rev;
        s.save(&mut r).unwrap();

        // Lead command_family grant for Git inspection.
        let first = opencode_shell_decision(
            &s,
            &r,
            None,
            10,
            "git status | head -160",
            &root,
            None,
        );
        let policy = view(&first).expect("eligible opencode_shell exposes policy");
        assert_eq!(policy["options"][0]["category"], "opencode_shell");
        assert_eq!(policy["options"][0]["kind"], "exact");
        let family_opt = option(&first, "command_family");
        let mut old = first.clone();
        old.id = uuid::Uuid::new_v4().to_string();
        let native = old.native.as_mut().unwrap();
        let mut identity: Value = serde_json::from_str(native.identity.as_deref().unwrap()).unwrap();
        identity.as_object_mut().unwrap().remove("policy_revision");
        native.identity = Some(identity.to_string());
        let scope = native.permission.as_mut().unwrap();
        for key in ["policy_revision", "root", "capabilities"] {
            scope.material.as_object_mut().unwrap().remove(key);
        }
        scope.option_id = format!("exact-v1-{}", crate::tasks::digest(
            json!([1, scope.actor, scope.issuer, scope.material]).to_string().as_bytes()));
        let option_v1 = &mut scope.options[0];
        option_v1.bounds = json!({"families":["git status","head"],"cwd":root,"root":root,"rtk":scope.material["rtk"]});
        option_v1.id = format!("scope-v1-{}", crate::tasks::digest(
            json!([1, scope.actor, scope.issuer, option_v1.kind, option_v1.bounds]).to_string().as_bytes()));
        scope.selected_option = Some(option_v1.id.clone());
        native.resolution_provenance = Some(PermissionProvenance::User);
        old.resolution = Some(Resolve { api: API, command_id: "old".into(), expected_revision: 1, response: DecisionResponse::AllowSession });
        old.state = DecisionState::Delivered;
        old.delivered_ms = Some(crate::now());
        add(&mut s, &old);
        let old_db = _dir.path().join("old-grant.db");
        s.conn.backup("main", &old_db, None).unwrap();
        let reopened = Store::open(&old_db, &s.project).unwrap();
        assert!(!reopened.session_grant(&first).unwrap());
        assert!(reopened.get(&r.id).unwrap().unwrap().decisions.iter().any(|d| d.id == old.id));
        assert_eq!(policy["options"][1]["kind"], "command_family");
        assert!(policy["options"][1]["description"].as_str().unwrap().contains("diff.external"));

        // Enqueue a pending sibling BEFORE consent is delivered.
        let pending_sibling = opencode_shell_decision(
            &s,
            &r,
            None,
            11,
            "git branch --show-current | head -40",
            &root,
            None,
        );
        add(&mut s, &pending_sibling);
        // Enqueue a denied sibling and a protected-Git sibling (must never be overwritten).
        let denied_sibling = opencode_shell_decision(&s, &r, None, 12, "git diff", &root, None);
        add(&mut s, &denied_sibling);
        s.resolve(
            &denied_sibling.id,
            &Resolve {
                api: API,
                command_id: "deny-oc-sibling".into(),
                expected_revision: 1,
                response: DecisionResponse::Deny,
            },
        )
        .unwrap();
        let protected_git =
            opencode_shell_decision(&s, &r, None, 13, "git reset --hard", &root, None);
        assert!(protected_git.native.as_ref().unwrap().permission.is_none());
        add(&mut s, &protected_git);

        consent_selected(&mut s, &first, &family_opt);
        assert_eq!(s.reconsider_pending_for_session(&r.session, &first.id).unwrap(), 1);
        let stored = s.get(&r.id).unwrap().unwrap();
        let sib = stored.decisions.iter().find(|d| d.id == pending_sibling.id).unwrap();
        assert_eq!(sib.state, DecisionState::Responded);
        assert_eq!(
            sib.resolution.as_ref().unwrap().response,
            DecisionResponse::AllowOnce
        );
        assert!(matches!(
            sib.native.as_ref().unwrap().resolution_provenance,
            Some(PermissionProvenance::ReusedGrant { .. })
        ));
        let denied_after = stored.decisions.iter().find(|d| d.id == denied_sibling.id).unwrap();
        assert_eq!(
            denied_after.resolution.as_ref().unwrap().response,
            DecisionResponse::Deny
        );
        let prot_after = stored.decisions.iter().find(|d| d.id == protected_git.id).unwrap();
        assert_eq!(prot_after.state, DecisionState::Pending);

        // Cross-directory request must NOT reuse family grant.
        let other_dir = opencode_shell_decision(&s, &r, None, 14, "git status", &sub, None);
        assert!(!s.session_grant(&other_dir).unwrap());
        // Spoofed selector must NOT gain scope or reuse.
        let spoofed = opencode_shell_decision(
            &s,
            &r,
            None,
            15,
            "rm -rf src",
            &root,
            Some(("patterns", json!(["rg foo"]))),
        );
        assert!(spoofed.native.as_ref().unwrap().permission.is_none());
        assert!(!s.session_grant(&spoofed).unwrap());

        // Legacy bare grant (permission: None) must NEVER authorize shell reuse.
        let mut legacy = opencode_shell_decision(&s, &r, None, 16, "cargo build", &root, None);
        legacy.native.as_mut().unwrap().permission = None;
        legacy.native.as_mut().unwrap().identity =
            Some(json!({"permission":"bash","patterns":["cargo build"]}).to_string());
        legacy.state = DecisionState::Delivered;
        legacy.delivered_ms = Some(crate::now());
        legacy.resolution = Some(Resolve {
            api: API,
            command_id: "legacy-bare-oc-grant".into(),
            expected_revision: 1,
            response: DecisionResponse::AllowSession,
        });
        add(&mut s, &legacy);
        let after_legacy = opencode_shell_decision(&s, &r, None, 17, "cargo build", &root, None);
        assert!(!s.session_grant(&after_legacy).unwrap());

        // Multi-source union of Cargo test and check.
        let test_grant = opencode_shell_decision(&s, &r, None, 20, "cargo test", &root, None);
        let test_opt = option(&test_grant, "command_family");
        consent_selected(&mut s, &test_grant, &test_opt);
        let check_grant = opencode_shell_decision(&s, &r, None, 21, "cargo check", &root, None);
        let check_opt = option(&check_grant, "command_family");
        consent_selected(&mut s, &check_grant, &check_opt);
        let mut compound = opencode_shell_decision(
            &s,
            &r,
            None,
            22,
            "cargo test ; cargo check | head -60",
            &root,
            None,
        );
        assert!(s.reuse_permission(&mut compound).unwrap());
        add(&mut s, &compound);
        let mixed = opencode_shell_decision(&s, &r, None, 23, "git diff | head && cargo test | tail", &root, None);
        assert!(s.session_grant(&mixed).unwrap());
        // A replacement can cover future commands, but cannot stand in for a
        // contributor that became uncertain after this command matched.
        let mut saved = s.get(&r.id).unwrap().unwrap();
        saved
            .decisions
            .iter_mut()
            .find(|d| d.id == check_grant.id)
            .unwrap()
            .state = DecisionState::Uncertain;
        s.save(&mut saved).unwrap();
        let replacement = opencode_shell_decision(&s, &r, None, 24, "cargo check --locked", &root, None);
        consent_selected(&mut s, &replacement, &option(&replacement, "command_family"));
        assert!(s.session_grant(&compound).unwrap());
        assert!(
            s.authorize_response(&r.id, &compound.id, &r.generation)
                .unwrap()
                .is_none()
        );
        // Restoring check_grant allows release again.
        let mut saved = s.get(&r.id).unwrap().unwrap();
        saved
            .decisions
            .iter_mut()
            .find(|d| d.id == check_grant.id)
            .unwrap()
            .state = DecisionState::Delivered;
        s.save(&mut saved).unwrap();
        assert!(
            s.authorize_response(&r.id, &compound.id, &r.generation)
                .unwrap()
                .is_some()
        );

        // Role isolation: Lead grant cannot flow to apply-deep; apply-deep reuses across tasks.
        let task1 = member(&mut s, &r, "apply-deep", "oc-member-1");
        let m1 = opencode_shell_decision(&s, &r, Some(&task1), 30, "git status", &root, None);
        assert!(!s.session_grant(&m1).unwrap());
        let m1_opt = option(&m1, "command_family");
        consent_selected(&mut s, &m1, &m1_opt);
        let mut t1 = s.task(&task1).unwrap();
        t1.attempts[0].phase = Phase::Completed;
        s.save_task(&t1).unwrap();

        let task2 = member(&mut s, &r, "apply-deep", "oc-member-2");
        let mut m2 = opencode_shell_decision(&s, &r, Some(&task2), 31, "git log", &root, None);
        assert!(s.reuse_permission(&mut m2).unwrap());
        add(&mut s, &m2);
        // Different eligible member role cannot reuse apply-deep's grant.
        let other_role = member(&mut s, &r, "apply-fast", "oc-member-fast");
        let m_fast =
            opencode_shell_decision(&s, &r, Some(&other_role), 32, "git log", &root, None);
        assert!(!s.session_grant(&m_fast).unwrap());
        // Inspection grants belong to one role, even with identical runner assignments.
        let investigate = member(&mut s, &r, "investigate", "oc-investigate");
        let inspect = opencode_shell_decision(&s, &r, Some(&investigate), 34, "git status", &root, None);
        consent_selected(&mut s, &inspect, &option(&inspect, "command_family"));
        let mut again = opencode_shell_decision(&s, &r, Some(&investigate), 35, "git diff", &root, None);
        assert!(s.reuse_permission(&mut again).unwrap());
        let ro_task = member(&mut s, &r, "quality", "oc-member-ro");
        let m_ro = opencode_shell_decision(&s, &r, Some(&ro_task), 33, "git log", &root, None);
        assert!(!s.session_grant(&m_ro).unwrap());
        option(&m_ro, "command_family");
        let db = _dir.path().join("inspection-restart.db");
        s.conn.backup("main", &db, None).unwrap();
        let reopened = Store::open(&db, &s.project).unwrap();
        let after_restart =
            opencode_shell_decision(&reopened, &r, Some(&investigate), 39, "git log", &root, None);
        assert!(reopened.session_grant(&after_restart).unwrap());
        assert!(!reopened.permission_current(&again).unwrap(), "restart must fence the original worker");
        for task in [Some(ro_task.as_str()), Some(other_role.as_str())] {
            let mut other = opencode_shell_decision(&s, &r, task, 36, "git diff", &root, None);
            assert!(!s.reuse_permission(&mut other).unwrap());
        }
        for command in ["git status", "git diff", "git log", "git grep foo", "git show HEAD"] {
            let d = opencode_shell_decision(&s, &r, Some(&investigate), 40, command, &root, None);
            let scope = d.native.as_ref().unwrap().permission.as_ref().unwrap();
            assert_eq!(scope.material["capabilities"], json!(["git.inspect"]), "{command}");
            assert!(s.session_grant(&d).unwrap());
        }
        for command in ["git rev-parse HEAD", "ls | sed -n 1p || true", "rg foo | head", "wc -l src"] {
            let mut d = opencode_shell_decision(&s, &r, Some(&investigate), 41, command, &root, None);
            assert!(s.bind_opencode_shell(&mut d).unwrap(), "{command}");
            assert!(d.native.unwrap().permission.is_none());
        }
        for command in [
            "sort -o out file", "git clean -fd", "git reset --hard", "cargo build", "unknown",
            "cargo test", "bun run build", "pgrep -af cargo", "source scripts/env.sh", "find . -delete",
            "find . -exec true {} +", "sed -i s/a/b/ f", "echo x > f", "head f 2>err", "ls 2>&1",
            "ls && cargo test", "node app.js", "python script.py", "execute ls",
        ] {
            let unsafe_request = opencode_shell_decision(&s, &r, Some(&ro_task), 37, command, &root, None);
            assert!(view(&unsafe_request).is_none(), "{command}");
        }
        s.set_trust(&app.project, false).unwrap();
        assert!(view(&opencode_shell_decision(&s, &r, Some(&ro_task), 38, "ls", &root, None)).is_none());
        s.set_trust(&app.project, true).unwrap();

        // Revocation blocks member release even after reuse_permission matched.
        s.revoke_session_grants(&r.session).unwrap();
        assert!(!s.session_grant(&after_restart).unwrap());
        assert!(
            s.authorize_member_response(&r.id, &m2.id, &task2, &m2.attempt)
                .unwrap()
                .is_none()
        );
    }

    // Protects: historical OpenCode shell Delivered AllowSession records lacking a
    // unique valid allow_once option cannot grant, contribute to unions, reconsider
    // pending siblings, or authorize ReusedGrant sources.
    #[tokio::test]
    async fn opencode_shell_rejects_historical_grants_without_unique_allow_once() {
        let (_dir, app, _bridge) = crate::session_mcp::tests::fixture().await;
        let root = std::fs::canonicalize(&app.project).unwrap();
        let mut s = app.store.lock().unwrap();
        s.set_trust(&app.project, true).unwrap();
        let mut session = s.session_by_id("coordination-session").unwrap();
        session.contract.as_mut().unwrap().members.insert(
            "lead".into(),
            deck2_shared::MemberAssignment {
                runner_id: "opencode".into(),
                model_id: "a/model/revision".into(),
                thinking: Some("off".into()),
            },
        );
        s.save_session(&session).unwrap();
        let mut r = s.get("coordination-root").unwrap().unwrap();
        r.configuration.as_mut().unwrap().session_contract = session.contract.clone();
        s.save(&mut r).unwrap();

        let pending_git = opencode_shell_decision(&s, &r, None, 100, "git diff", &root, None);
        add(&mut s, &pending_git);

        for (i, bad_options) in [
            json!([{"optionId": "always", "kind": "allow_always"}, {"optionId": "reject", "kind": "reject_once"}]),
            json!([{"optionId": "bad id", "kind": "allow_once"}, {"optionId": "reject", "kind": "reject_once"}]),
            json!([{"optionId": "same", "kind": "allow_once"}, {"optionId": "same", "kind": "reject_once"}]),
            json!([{"optionId": "once_1", "kind": "allow_once"}, {"optionId": "once_2", "kind": "allow_once"}, {"optionId": "reject", "kind": "reject_once"}]),
        ]
        .into_iter()
        .enumerate()
        {
            let mut historical = opencode_shell_decision(&s, &r, None, 110 + i as u64, "git status", &root, None);
            let family = option(&historical, "command_family");
            let mut params: Value = serde_json::from_str(&historical.native.as_ref().unwrap().parameters).unwrap();
            params["params"]["options"] = bad_options;
            let native = historical.native.as_mut().unwrap();
            native.parameters = params.to_string();
            native.permission.as_mut().unwrap().selected_option = Some(family);
            native.resolution_provenance = Some(PermissionProvenance::User);
            historical.resolution = Some(Resolve {
                api: API,
                command_id: format!("hist-bad-once-{i}"),
                expected_revision: 1,
                response: DecisionResponse::AllowSession,
            });
            historical.state = DecisionState::Delivered;
            historical.delivered_ms = Some(crate::now());
            add(&mut s, &historical);

            assert_eq!(s.reconsider_pending_for_session(&r.session, &historical.id).unwrap(), 0);
            assert_eq!(s.grant_source(&pending_git).unwrap(), None);
            assert!(!s.session_grant(&pending_git).unwrap());
            let mut next = pending_git.clone();
            assert!(!s.reuse_permission(&mut next).unwrap());
            // Even a decision already referencing the bad historical source fails permission_current.
            let mut reused = pending_git.clone();
            reused.native.as_mut().unwrap().resolution_provenance =
                Some(PermissionProvenance::ReusedGrant {
                    source_decision: historical.id.clone(),
                });
            assert!(!s.permission_current(&reused).unwrap());
        }

        // Union coverage also refuses a bad historical contributing source.
        let test_grant = opencode_shell_decision(&s, &r, None, 120, "cargo test", &root, None);
        let test_opt = option(&test_grant, "command_family");
        consent_selected(&mut s, &test_grant, &test_opt);
        let mut bad_check = opencode_shell_decision(&s, &r, None, 121, "cargo check", &root, None);
        let check_opt = option(&bad_check, "command_family");
        let mut params: Value = serde_json::from_str(&bad_check.native.as_ref().unwrap().parameters).unwrap();
        params["params"]["options"] = json!([{"optionId": "always", "kind": "allow_always"}, {"optionId": "reject", "kind": "reject_once"}]);
        let native = bad_check.native.as_mut().unwrap();
        native.parameters = params.to_string();
        native.permission.as_mut().unwrap().selected_option = Some(check_opt);
        native.resolution_provenance = Some(PermissionProvenance::User);
        bad_check.resolution = Some(Resolve {
            api: API,
            command_id: "hist-bad-cat".into(),
            expected_revision: 1,
            response: DecisionResponse::AllowSession,
        });
        bad_check.state = DecisionState::Delivered;
        bad_check.delivered_ms = Some(crate::now());
        add(&mut s, &bad_check);
        let compound = opencode_shell_decision(&s, &r, None, 122, "cargo test ; cargo check", &root, None);
        assert!(!s.session_grant(&compound).unwrap());
    }
}
