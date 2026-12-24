//! Bounded retained OpenCode 2.x Lead ACP processes. Process sharing never
//! shares attempt authority or carries a Deck MCP bridge between attempts.
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use serde_json::Value;
use tokio::time::Instant;

use super::{Model, runtime};
use crate::server::App;

pub(crate) const MAX_IDLE: usize = 4;
pub(crate) const IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);

pub(crate) struct Parked {
    pub(crate) session: String,
    pub(crate) thread: String,
    pub(crate) key: String,
    pub(crate) context_project: String,
    pub(crate) context_generation: String,
    pub(crate) epoch: u64,
    pub(crate) expires: Instant,
    pub(crate) process: runtime::Process,
    pub(crate) context_reservation: std::fs::File,
    /// Verified discovery inputs from the clean turn so compatible warm hits
    /// can skip redundant probes while revalidating admission and selection.
    pub(crate) models: Vec<Model>,
    pub(crate) base_rules: Vec<Value>,
}

pub(crate) struct Slot {
    epoch: AtomicU64,
    idle: Mutex<Vec<Parked>>,
    retiring: Arc<AtomicUsize>,
    retirement: Arc<tokio::sync::Mutex<()>>,
}

impl Default for Slot {
    fn default() -> Self {
        Self {
            epoch: AtomicU64::new(0),
            idle: Mutex::new(Vec::new()),
            retiring: Arc::new(AtomicUsize::new(0)),
            retirement: Arc::new(tokio::sync::Mutex::new(())),
        }
    }
}

struct RetiringGuard(Arc<AtomicUsize>);

impl Drop for RetiringGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Slot {
    pub(crate) fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::Acquire)
    }

    pub(crate) fn is_retiring(&self) -> bool {
        self.retiring.load(Ordering::Acquire) > 0
    }

    pub(crate) fn owned_pids(&self) -> std::collections::HashSet<i32> {
        self.idle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter_map(|p| i32::try_from(p.process.pid()).ok())
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn loaded_session(&self, session: &str) -> bool {
        self.idle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter_mut()
            .any(|p| p.session == session && p.expires > Instant::now() && p.process.alive())
    }

    pub(crate) async fn take(
        &self,
        session: &str,
        thread: &str,
        key: &str,
        context_generation: &str,
        fresh: bool,
    ) -> Result<Option<Parked>, String> {
        let _guard = self.retirement.lock().await;
        let mut stale = Vec::new();
        let mut matched = None;
        {
            let mut entries = self.idle.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            let mut idx = 0;
            while idx < entries.len() {
                let obsolete = entries[idx].expires <= now
                    || (entries[idx].session == session
                        && entries[idx].context_generation != context_generation);
                let same_session = entries[idx].session == session;
                if obsolete || !entries[idx].process.alive() {
                    stale.push(entries.remove(idx));
                } else if same_session {
                    let entry = entries.remove(idx);
                    if !fresh && matched.is_none() && entry.thread == thread && entry.key == key {
                        matched = Some(entry);
                    } else {
                        stale.push(entry);
                    }
                } else {
                    idx += 1;
                }
            }
        }
        if !stale.is_empty() {
            self.retire_entries(stale).await?;
        }
        Ok(matched)
    }

    pub(crate) fn park(&self, app: &App, mut parked: Parked) -> Result<(), Parked> {
        let evicted = {
            let mut entries = self.idle.lock().unwrap_or_else(|e| e.into_inner());
            if app.shutdown_requested.load(Ordering::SeqCst)
                || parked.epoch != self.epoch.load(Ordering::Acquire)
                || !parked.process.alive()
            {
                return Err(parked);
            }
            let mut evicted = Vec::new();
            let mut idx = 0;
            while idx < entries.len() {
                if entries[idx].session == parked.session || !entries[idx].process.alive() {
                    evicted.push(entries.remove(idx));
                } else {
                    idx += 1;
                }
            }
            while entries.len() >= MAX_IDLE {
                if let Some((oldest, _)) = entries
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, entry)| entry.expires)
                {
                    evicted.push(entries.remove(oldest));
                } else {
                    break;
                }
            }
            parked.expires = Instant::now() + IDLE_TIMEOUT;
            entries.push(parked);
            evicted
        };
        if !evicted.is_empty() {
            let retiring = self.retiring.clone();
            retiring.fetch_add(1, Ordering::AcqRel);
            tokio::spawn(async move {
                let _guard = RetiringGuard(retiring);
                for entry in evicted {
                    let _ = retire_process(entry).await;
                }
            });
        }
        let epoch = self.epoch.load(Ordering::Acquire);
        let weak = Arc::downgrade(&app.inner);
        tokio::spawn(async move {
            tokio::time::sleep(IDLE_TIMEOUT).await;
            if let Some(inner) = weak.upgrade() {
                inner.opencode_reuse.expire(epoch).await;
            }
        });
        Ok(())
    }

    pub(crate) async fn retire_context_generation(
        &self,
        project: &str,
        current: &str,
    ) -> Result<(), String> {
        let _guard = self.retirement.lock().await;
        let stale = {
            let mut entries = self.idle.lock().unwrap_or_else(|e| e.into_inner());
            let mut stale = Vec::new();
            let mut index = 0;
            while index < entries.len() {
                if entries[index].context_project == project
                    && entries[index].context_generation != current
                {
                    stale.push(entries.remove(index));
                } else {
                    index += 1;
                }
            }
            stale
        };
        self.retire_entries(stale).await
    }

    pub(crate) async fn retire_all(&self) -> Result<(), String> {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        let _guard = self.retirement.lock().await;
        let idle = std::mem::take(&mut *self.idle.lock().unwrap_or_else(|e| e.into_inner()));
        self.retire_entries(idle).await
    }

    pub(crate) async fn retire_session(&self, session: &str) -> Result<(), String> {
        let _guard = self.retirement.lock().await;
        let removed = {
            let mut entries = self.idle.lock().unwrap_or_else(|e| e.into_inner());
            let mut removed = Vec::new();
            let mut idx = 0;
            while idx < entries.len() {
                if entries[idx].session == session {
                    removed.push(entries.remove(idx));
                } else {
                    idx += 1;
                }
            }
            removed
        };
        self.retire_entries(removed).await
    }

    pub(crate) fn shutdown_sync(&self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        let idle = std::mem::take(&mut *self.idle.lock().unwrap_or_else(|e| e.into_inner()));
        drop(idle);
    }

    async fn expire(&self, epoch: u64) {
        let _guard = self.retirement.lock().await;
        let expired = {
            let mut entries = self.idle.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            let mut expired = Vec::new();
            let mut idx = 0;
            while idx < entries.len() {
                if entries[idx].epoch == epoch && entries[idx].expires <= now {
                    expired.push(entries.remove(idx));
                } else {
                    idx += 1;
                }
            }
            expired
        };
        let _ = self.retire_entries(expired).await;
    }

    async fn retire_entries(&self, entries: Vec<Parked>) -> Result<(), String> {
        if entries.is_empty() {
            return Ok(());
        }
        let retiring = self.retiring.clone();
        retiring.fetch_add(1, Ordering::AcqRel);
        tokio::spawn(async move {
            let _guard = RetiringGuard(retiring);
            let mut first_error = Ok(());
            for entry in entries {
                if let Err(err) = retire_process(entry).await
                    && first_error.is_ok()
                {
                    first_error = Err(err);
                }
            }
            first_error
        })
        .await
        .map_err(|_| "OpenCode retirement worker did not settle".to_string())?
    }
}

pub(crate) async fn retire_process(mut parked: Parked) -> Result<(), String> {
    if let Err(err) = parked.process.stop().await {
        // Retain the context lock until host exit when cleanup is uncertain.
        std::mem::forget(parked.context_reservation);
        return Err(err);
    }
    Ok(())
}
