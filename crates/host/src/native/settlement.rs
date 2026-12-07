use serde_json::{Value, json};
use std::time::{Duration, Instant};
use super::{Native, registry};
use super::probes::reap_group;

impl Drop for Native {
    fn drop(&mut self) {
        if let Some(t) = &self.transport { t.deactivate(); }
        let lease = self.retained_lease.take();
        if let Some(lease) = &lease { lease.state(registry::State::Retiring); }
        if let Some(process) = self.shared.take() {
            process.fail();
            self.group = None;
            let retired = std::mem::take(&mut self.retired_paths);
            let images = self.image_files.take().map(tempfile::TempDir::keep);
            let backend = self.codebase.as_mut().and_then(|b| b.retain());
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                runtime.spawn(async move {
                    if process.terminate().await.is_ok() {
                        let cleaned = retired.into_iter().chain(images).chain(backend).fold(true, |ok, path| std::fs::remove_dir_all(path).is_ok() && ok);
                        if cleaned && let Some(lease) = lease { lease.settle(); }
                    }
                });
            }
            return;
        }
        if let Some(pid) = self.group.take() {
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
            let mut child = self.child.take();
            let owner = self.settlement_owner.take();
            // Detach filesystem cleanup from future cancellation/runtime shutdown.
            // Unobserved settlement must retain files, not delete them on Drop.
            let retired = std::mem::take(&mut self.retired_paths);
            let images = self.image_files.take().map(tempfile::TempDir::keep);
            let codebase = self.codebase.as_mut().and_then(|b| b.retain());
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                runtime.spawn(async move {
                    if let Some(child) = child.as_mut() {
                        while child.wait().await.is_err() {
                            tokio::time::sleep(Duration::from_millis(100)).await;
                        }
                    }
                    while reap_group(pid).await.is_err() {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                    let mut cleaned = true;
                    for path in retired { cleaned &= std::fs::remove_dir_all(path).is_ok(); }
                    drop(owner);
                    if let Some(images) = images {
                        cleaned &= std::fs::remove_dir_all(images).is_ok();
                    }
                    if let Some(codebase) = codebase {
                        cleaned &= std::fs::remove_dir_all(codebase).is_ok();
                    }
                    if cleaned && let Some(lease) = lease { lease.settle(); }
                });
            } else {
                // No executor can confirm settlement: retain exclusion, fail closed.
                std::mem::forget(owner);
            }
        }
    }
}
impl Native {
    pub(crate) fn own_account_cleanup(
        &mut self,
        owner: Option<std::sync::Arc<dyn Send + Sync>>,
        cwd: tempfile::TempDir,
    ) {
        self.settlement_owner = owner;
        self.image_files = Some(cwd);
    }
    pub(crate) async fn terminate(&mut self) -> Result<(), String> {
        if let Some(lease) = &self.retained_lease { lease.state(registry::State::Retiring); }
        if let Some(t) = &self.transport { t.deactivate(); }
        if let Some(p) = self.shared.clone() {
            self.settlement_owner = p.reservation();
            p.terminate().await?;
            self.shared = None;
            self.group = None;
            self.events = None;
            self.image_files.take();
            for path in self.retired_paths.drain(..) { std::fs::remove_dir_all(path).map_err(|_| "Retired native namespace cleanup failed")?; }
        }
        if let Some(pid) = self.group {
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
            self.child
                .as_mut()
                .ok_or("Native child unavailable")?
                .wait()
                .await
                .map_err(|_| "Cannot observe native process termination")?;
            reap_group(pid).await?;
            self.group = None;
            self.image_files.take();
            for path in self.retired_paths.drain(..) { std::fs::remove_dir_all(path).map_err(|_| "Retired native namespace cleanup failed")?; }
        }
        if let Some(mut backend) = self.codebase.take()
            && let Some(path) = backend.retain()
        {
            std::fs::remove_dir_all(path).map_err(|_| "Managed CBM runtime cleanup failed")?;
        }
        if let Some(lease) = self.retained_lease.take() { lease.settle(); }
        Ok(())
    }
    // Unsubscribe is only acceptance. Complete loaded-list absence proves that
    // the native thread no longer owns its MCP clients before resource release.
    pub(super) async fn retire_thread(&mut self) -> Result<(), String> {
        if let Some(lease) = &self.retained_lease { lease.state(registry::State::Retiring); }
        if let Some(t) = &self.transport { t.deactivate(); }
        let Some(p) = self.shared.clone() else { return self.terminate().await; };
        if !p.alive() { return self.terminate().await; }
        if p.bound(&self.route)? {
            let unsub = p.request("thread/unsubscribe", json!({"threadId":self.route}), None).await?;
            if unsub.get("error").is_some() { return Err("Native thread unsubscribe rejected".into()); }
            let deadline = Instant::now() + Duration::from_secs(15);
            loop {
                let mut cursor = Value::Null;
                let mut found = false;
                for page in 0..16 {
                    let v = p.request("thread/loaded/list", json!({"cursor":cursor,"limit":100}), None).await?;
                    if v.get("error").is_some() { return Err("Native loaded-thread observation failed".into()); }
                    let data = v["result"]["data"].as_array().ok_or("Native loaded-thread list unavailable")?;
                    if data.iter().any(|v| v.as_str().is_none_or(|id| id.is_empty())) { return Err("Malformed loaded-thread identity".into()); }
                    found |= data.iter().any(|v| v.as_str() == Some(&self.route));
                    cursor = v["result"].get("nextCursor").cloned().unwrap_or(Value::Null);
                    if cursor.is_null() { break; }
                    if page == 15 { return Err("Loaded-thread pagination exceeded".into()); }
                }
                if !found && p.closed(&self.route) { break; }
                if Instant::now() >= deadline { return Err("Native thread retirement did not settle".into()); }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        p.forget(&self.route);
        self.shared = None; self.group = None; self.events = None;
        self.image_files.take();
        for path in self.retired_paths.drain(..) { std::fs::remove_dir_all(path).map_err(|_| "Retired thread namespace cleanup failed")?; }
        if let Some(mut backend) = self.codebase.take() && let Some(path) = backend.retain() {
            std::fs::remove_dir_all(path).map_err(|_| "Managed CBM thread cleanup failed")?;
        }
        if p.empty() { p.terminate().await?; }

        if let Some(lease) = self.retained_lease.take() { lease.settle(); }
        Ok(())
    }
}
