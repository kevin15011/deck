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

    pub(crate) fn set_lead_limit(&self, lead: usize) -> Result<bool, String> {
        let previous = self.lead_limit()?;
        ExecutionBudget { lead, ..Default::default() }.validate(1)?;
        self.conn.execute(
            "INSERT INTO meta(key,value) VALUES ('host_team_defaults_v1',
                 json_object('executionBudget',json_object('lead',?1)))
             ON CONFLICT(key) DO UPDATE SET value=json_patch(meta.value,excluded.value)",
            [lead],
        ).map_err(|_| "Cannot save main session limit")?;
        Ok(lead > previous)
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
    fn lead_limit_preserves_imported_team() {
        let store = Store::open_memory("/fixture").unwrap();
        let mut expected = serde_json::json!({
            "executionBudget":{"lead":2,"delegated":3},
            "members":{"quality":{"runnerId":"codex","modelId":"fixture"}},
            "maxConcurrentTasks":2,"unknown":[1,2]
        });
        store.conn.execute("INSERT INTO meta VALUES('host_team_defaults_v1', ?1)",
            [expected.to_string()]).unwrap();
        assert_eq!(store.lead_limit().unwrap(), 2);
        assert!(store.set_lead_limit(5).unwrap());
        assert_eq!(store.lead_limit().unwrap(), 5);
        assert!(!store.set_lead_limit(1).unwrap());
        for invalid in [0, 7] {
            assert!(store.set_lead_limit(invalid).is_err());
        }
        expected["executionBudget"]["lead"] = 1.into();
        let raw: String = store.conn.query_row(
            "SELECT value FROM meta WHERE key='host_team_defaults_v1'", [], |r| r.get(0)).unwrap();
        assert_eq!(serde_json::from_str::<serde_json::Value>(&raw).unwrap(), expected);
    }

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
    fn lead_budget_configuration_and_override_survive_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.db");
        let store = Store::open(&path, "/fixture").unwrap();
        assert_eq!(store.lead_limit().unwrap(), 3);
        let mut config = store.configuration().unwrap();
        for lead in [0, 1, 2, 3, 6, 7] {
            config.revision = store.next_configuration_revision().unwrap();
            config.execution_budget.lead = lead;
            let valid = matches!(lead, 1 | 2 | 3 | 6);
            assert_eq!(store.save_configuration(&config).is_ok(), valid);
            let defaults = HostTeamDefaults {
                execution_budget: Some(config.execution_budget.clone()),
                ..Default::default()
            };
            assert_eq!(store.set_host_team_defaults(&defaults).is_ok(), valid);
        }
        assert_eq!(store.lead_limit().unwrap(), 6);
        config.revision = store.next_configuration_revision().unwrap();
        config.execution_budget.lead = 2;
        store.save_configuration(&config).unwrap();
        drop(store);
        let store = Store::open(&path, "/fixture").unwrap();
        assert_eq!(store.lead_limit().unwrap(), 6);
        store
            .set_host_team_defaults(&HostTeamDefaults::default())
            .unwrap();
        assert_eq!(store.lead_limit().unwrap(), 2);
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
