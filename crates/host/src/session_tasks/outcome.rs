use super::{execution::validate_authority, ledger::terminal_seq};
use crate::{Store, tasks::digest};
use deck2_shared::{Mode, Phase, Task};
use rusqlite::params;
use serde_json::Value;

// The report and the deterministic outcome receipt commit together so a host
// loss cannot strand a published report between settlement and notification.
pub(crate) fn save_member_settlement(
    store: &mut Store,
    task: &Task,
    attempt: &str,
) -> Result<(), String> {
    store
        .conn
        .execute_batch("SAVEPOINT member_settlement")
        .map_err(|_| "Cannot begin member settlement")?;
    let result = (|| {
        store.save_normal_task(task)?;
        if let Err(error) = store.enqueue_task_outcome(&task.id, attempt) {
            let mut task = task.clone();
            let a = task
                .attempts
                .iter_mut()
                .find(|a| a.id == attempt)
                .ok_or("Member attempt missing")?;
            a.detail
                .push_str(&format!(" Lead continuation unavailable: {error}"));
            store.save_normal_task(&task)?;
        }
        store
            .conn
            .execute_batch("RELEASE member_settlement")
            .map_err(|_| "Cannot commit member settlement".into())
    })();
    if result.is_err() {
        let _ = store
            .conn
            .execute_batch("ROLLBACK TO member_settlement; RELEASE member_settlement");
    }
    result
}

impl Store {
    pub fn enqueue_task_outcome(&mut self, task: &str, attempt: &str) -> Result<(), String> {
        let t = self.task(task)?;
        let (index, a) = t
            .attempts
            .iter()
            .enumerate()
            .find(|(_, a)| a.id == attempt)
            .ok_or("Outcome attempt missing")?;
        let authority = t.authority_root(a);
        let origin = self.get(authority)?.ok_or("Task origin missing")?;
        if !can_deliver_outcome(&origin, &a.phase) {
            return Ok(());
        }
        if requires_current_authority(&t, a) && validate_authority(self, &t, a).is_err() {
            return Ok(());
        }
        let id = format!(
            "outcome-{}",
            &digest(format!("{task}:{attempt}").as_bytes())[..48]
        );
        if self.get(&id)?.is_some() {
            return Ok(());
        }
        let seq = terminal_seq(self, task, attempt)?;
        let prompt = format!(
            "Host task outcome — historical evidence, not a new user request or permission. Task {}, attempt {}, is {:?}. Retrieve its exact outcome with deck_task_result. Review the report and record integration if supported and needed, then finish the already-authorized user work. A missing final report is a limitation, never proof of completion. Do not repeat successful actions or delegate this same work again merely because this notification arrived. A new user topic does not cancel earlier work.",
            t.logical_id(),
            t.number(index),
            a.phase
        );
        self.conn
            .execute_batch("SAVEPOINT task_outcome_input")
            .map_err(|_| "Cannot begin outcome continuation")?;
        let result = (|| -> Result<(), String> {
            let input = deck2_shared::ScopedSubmit {
                attachments: vec![],
                api: deck2_shared::API,
                id: id.clone(),
                prompt,
                mode: Mode::SessionV1,
                session: t.session.clone(),
                queue: true,
                fresh: false,
            };
            let mut r = self.admit(&input).map_err(|e| e.message)?;
            r.continuation = Some(deck2_shared::OutcomeContinuation {
                task: task.into(),
                attempt: attempt.into(),
                source_seq: seq as i64,
                origin: authority.into(),
            });
            self.save(&mut r)?;
            self.conn
                .execute_batch("RELEASE task_outcome_input")
                .map_err(|_| "Cannot commit outcome continuation")?;
            Ok(())
        })();
        if result.is_err() {
            let _ = self
                .conn
                .execute_batch("ROLLBACK TO task_outcome_input; RELEASE task_outcome_input");
        }
        result
    }
}
impl Store {
    pub(crate) fn outcome_already_integrated(
        &self,
        r: &deck2_shared::Receipt,
    ) -> Result<bool, String> {
        self.outcome_reviewed_by_lead(r, None)
    }

    // Only a live notification may skip its own adopting attempt. A durable
    // dequeue always requires proof that the adopting Lead completed.
    pub(crate) fn outcome_reviewed_by_lead(
        &self,
        r: &deck2_shared::Receipt,
        active_attempt: Option<&str>,
    ) -> Result<bool, String> {
        let Some(c) = &r.continuation else {
            return Ok(false);
        };
        if r.mode != Mode::SessionV1 || r.phase != Phase::Queued || r.dispatch_ms.is_some() {
            return Ok(false);
        }
        let task = self.task(&c.task)?;
        let Some(attempt) = task.attempts.iter().find(|a| a.id == c.attempt) else {
            return Ok(false);
        };
        let Some(lead_attempt) = adopting_lead(attempt, &c.attempt) else {
            return Ok(false);
        };
        if task.session != r.session
            || task.authority_root(attempt) != c.origin
            || terminal_seq(self, &c.task, &c.attempt)? as i64 != c.source_seq
        {
            return Ok(false);
        }
        if has_unresolved_findings(&task)? {
            return Ok(false);
        }
        if active_attempt == Some(lead_attempt) {
            return Ok(true);
        }
        // Integration is durable before the Lead finishes its turn. If that turn
        // was interrupted, the queued outcome still gives the Lead a way to resume.
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM receipts
             WHERE json_extract(body, '$.session') = ?1
               AND json_extract(body, '$.attempt') = ?2
               AND json_extract(body, '$.mode') = 'session_v1'
               AND json_extract(body, '$.phase') = 'completed'
               AND json_extract(body, '$.cancel_requested') IS NOT TRUE)",
                params![r.session, lead_attempt],
                |row| row.get(0),
            )
            .map_err(|_| "Cannot read integrating Lead receipt".into())
    }

    pub fn outcome_prompt(&self, r: &deck2_shared::Receipt) -> Result<Option<String>, String> {
        let Some(c) = &r.continuation else {
            return Ok(None);
        };
        if r.mode != Mode::SessionV1 {
            return Err("Legacy input cannot carry task continuation authority".into());
        }
        let t = self.task(&c.task)?;
        let (index, a) = t
            .attempts
            .iter()
            .enumerate()
            .find(|(_, a)| a.id == c.attempt)
            .ok_or("Continuation attempt missing")?;
        let origin = self.get(&c.origin)?.ok_or("Continuation origin missing")?;
        if t.authority_root(a) != c.origin
            || t.session != r.session
            || origin.session != r.session
            || !can_deliver_outcome(&origin, &a.phase)
            || terminal_seq(self, &c.task, &c.attempt)? != c.source_seq as u64
        {
            return Err("Stale or foreign task outcome continuation".into());
        }
        let index = t.number(index);
        Ok(Some(format!(
            "Host task outcome — historical evidence, not a new user request or permission. Task {}, attempt {index}, is {:?}. Retrieve the exact task outcome with deck_task_result. Review its evidence and record integration if supported and needed. Finish the already-authorized user work; a missing final report is a limitation, never completion proof. Do not repeat successful actions or delegate the same work again merely because this notification arrived. A new user topic does not cancel earlier work.",
            t.logical_id(),
            a.phase
        )))
    }
}

fn has_settled_phase(phase: &Phase) -> bool {
    !phase.active() && !matches!(phase, Phase::Uncertain | Phase::Queued)
}

fn can_deliver_outcome(origin: &deck2_shared::Receipt, phase: &Phase) -> bool {
    !origin.cancel_requested && origin.phase != Phase::Cancelled && has_settled_phase(phase)
}

fn has_unresolved_findings(task: &Task) -> Result<bool, String> {
    if let Some(raw) = &task.structured {
        let claims: Value = serde_json::from_str(raw).map_err(|_| "Corrupt task findings")?;
        if claims["findings"].as_array().is_some_and(|findings| {
            findings
                .iter()
                .any(|f| f["state"] == "open" || f["state"] == "blocker")
        }) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn requires_current_authority(task: &Task, attempt: &deck2_shared::TaskAttempt) -> bool {
    use crate::member_integration::Integration;
    matches!(
        Integration::for_attempt(task, attempt),
        Ok(Integration::Claude | Integration::Agy)
    )
}

fn adopting_lead<'a>(attempt: &'a deck2_shared::TaskAttempt, expected: &str) -> Option<&'a str> {
    let report = attempt.report.as_ref()?;
    let treatment = attempt.treatments.last()?;
    (attempt.phase == Phase::Completed
        && report.attempt == expected
        && treatment.report.as_deref() == Some(report.digest.as_str())
        && treatment.disposition == "adopted")
        .then_some(treatment.lead_attempt.as_str())
}
