use crate::Store;
pub use crate::session_scheduler::ExecutionBudget;
use deck2_shared::MemberAssignment;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HostTeamDefaults {
    pub members: BTreeMap<String, MemberAssignment>,
    pub execution_budget: Option<ExecutionBudget>,
    pub max_concurrent_tasks: Option<usize>,
}

impl HostTeamDefaults {
    fn validate(&self) -> Result<(), String> {
        if !crate::session_contract::valid_members(&self.members) {
            return Err("Invalid host member defaults".into());
        }
        self.execution_budget
            .clone()
            .unwrap_or_default()
            .validate(self.max_concurrent_tasks.unwrap_or(1))
    }
}

impl Store {
    pub fn host_team_defaults(&self) -> Result<HostTeamDefaults, String> {
        let value: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key='host_team_defaults_v1'",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| "Cannot read host team defaults")?;
        let mut defaults: HostTeamDefaults = match value {
            Some(value) => {
                serde_json::from_str(&value).map_err(|_| "Invalid host team defaults")?
            }
            None => HostTeamDefaults::default(),
        };
        defaults.members.remove(crate::session_contract::RETIRED_SETUP);
        defaults.validate()?;
        Ok(defaults)
    }

    pub fn set_host_team_defaults(&self, defaults: &HostTeamDefaults) -> Result<(), String> {
        defaults.validate()?;
        let value =
            serde_json::to_string(defaults).map_err(|_| "Cannot encode host team defaults")?;
        self.conn
            .execute(
                "INSERT INTO meta(key,value) VALUES ('host_team_defaults_v1',?1)
             ON CONFLICT(key) DO UPDATE SET value=json_set(meta.value,
                 '$.members', json_extract(excluded.value,'$.members'),
                 '$.executionBudget', json_extract(excluded.value,'$.executionBudget'),
                 '$.maxConcurrentTasks', json_extract(excluded.value,'$.maxConcurrentTasks'))",
                [value],
            )
            .map_err(|_| "Cannot save host team defaults")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewriting_known_preferences_preserves_unknown_keys() {
        let store = Store::open_memory("/fixture").unwrap();
        store
            .conn
            .execute(
                "INSERT INTO meta VALUES('host_team_defaults_v1', ?1)",
                [r#"{"maxConcurrentTasks":2,"futureUiPolicy":{"layout":"compact"},"members":{"setup":{"runnerId":"codex","modelId":"fixture"}}}"#],
            )
            .unwrap();
        let defaults = store.host_team_defaults().unwrap();
        assert_eq!(defaults.max_concurrent_tasks, Some(2));
        assert!(defaults.members.is_empty());
        store
            .set_host_team_defaults(&HostTeamDefaults::default())
            .unwrap();
        let preserved: String = store.conn.query_row(
            "SELECT json_extract(value, '$.futureUiPolicy.layout') FROM meta WHERE key='host_team_defaults_v1'",
            [], |r| r.get(0),
        ).unwrap();
        assert_eq!(preserved, "compact");
        assert_eq!(
            store.host_team_defaults().unwrap().max_concurrent_tasks,
            None
        );
    }

    #[test]
    fn defaults_persist_without_modifying_recorded_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().to_str().unwrap();
        let path = dir.path().join("state.db");
        let store = Store::open(&path, project).unwrap();
        let defaults = HostTeamDefaults {
            execution_budget: Some(ExecutionBudget {
                lead: 1,
                delegated: 3,
            }),
            max_concurrent_tasks: Some(2),
            members: BTreeMap::from([(
                "lead".into(),
                MemberAssignment {
                    runner_id: "codex".into(),
                    model_id: "fixture".into(),
                    thinking: None,
                },
            )]),
        };
        let sessions = serde_json::to_value(store.sessions().unwrap()).unwrap();
        store.set_host_team_defaults(&defaults).unwrap();
        drop(store);
        let store = Store::open(&path, project).unwrap();
        assert_eq!(store.host_team_defaults().unwrap(), defaults);
        assert_eq!(store.lead_limit().unwrap(), 1);
        assert_eq!(
            serde_json::to_value(store.sessions().unwrap()).unwrap(),
            sessions
        );
    }
}
