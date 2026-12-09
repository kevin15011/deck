use super::*;
use crate::previews::{Actor, Error, MAX_PREVIEWS, Options, PUBLIC_PORTS, Record, shim::Shim};
use std::collections::HashSet;

pub(super) struct Entry {
    record: Record,
    candidate: Candidate,
    gate: u64,
    shim_port: u16,
    shim: Shim,
    lease: OwnedServeLease,
    owner: Option<String>,
}

impl ServeConfig {
    fn preview_ports(&self) -> Result<HashSet<u16>, ()> {
        fn collect(config: &Value, ports: &mut HashSet<u16>) -> Result<(), ()> {
            let Some(config) = map(Some(config))? else {
                return Ok(());
            };
            for (field, authority) in [("TCP", false), ("Web", true), ("AllowFunnel", true)] {
                for (key, _) in map(config.get(field))?.into_iter().flatten() {
                    ports.insert(if authority {
                        parse_host_port(key)?.1
                    } else {
                        key.parse::<u16>().ok().filter(|port| *port > 0).ok_or(())?
                    });
                }
            }
            Ok(())
        }

        let mut ports = HashSet::new();
        collect(&self.0, &mut ports)?;
        for config in map(self.0.get("Foreground"))?
            .into_iter()
            .flat_map(|map| map.values())
        {
            collect(config, &mut ports)?;
        }
        Ok(ports)
    }
}

impl Entry {
    fn stop(&mut self, actor: &Actor) -> bool {
        self.shim.disable();
        if self.record.status == "ready" {
            self.record.status = "stopping";
            actor.audit("preview.stop", &self.record);
            return true;
        }
        false
    }

    fn live(&self, gate: Option<u64>, config: Option<&ServeConfig>) -> bool {
        if Some(self.gate) != gate || !self.lease.running() || self.record.status != "ready" {
            return false;
        }
        config.is_none_or(|config| {
            matches!(config.mapping(&self.candidate, &shim_target(self.shim_port)),
                Mapping::Exact(Owner::Foreground(owner)) if self.owner.as_ref() == Some(&owner))
        })
    }

    async fn settle(&mut self, system: &dyn RemoteSystem) -> Outcome<()> {
        system.stop_owned(&mut self.lease).await?;
        let config = system.serve_status(&self.candidate.client).await?;
        if let Some(owner) = &self.owner {
            if config
                .foreground_ids()
                .map_err(|_| Fault::Unknown)?
                .contains(owner)
            {
                return Err(Fault::Unknown);
            }
        } else if !matches!(
            config.mapping(&self.candidate, &shim_target(self.shim_port)),
            Mapping::Free
                | Mapping::Conflict(_)
                | Mapping::Funnel(_)
                | Mapping::Exact(Owner::Background)
        ) {
            return Err(Fault::Unknown);
        }
        Ok(())
    }
}

fn shim_target(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

async fn watch_gate(
    remote: RemoteAccess,
    gate: u64,
    mut preview: watch::Receiver<LeaseState>,
    mut deck: Option<watch::Receiver<LeaseState>>,
) {
    async fn ended(lease: &mut watch::Receiver<LeaseState>) {
        let _ = lease.wait_for(|state| *state != LeaseState::Running).await;
    }

    let remote_revoked = async {
        let mut changes = remote.subscribe();
        while remote.preview_gate() == Some(gate) && changes.changed().await.is_ok() {}
    };
    let deck_ended = async {
        if let Some(deck) = &mut deck {
            ended(deck).await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        _ = remote_revoked => {}
        _ = deck_ended => {}
        _ = ended(&mut preview) => {}
    }
}

impl Engine {
    pub(crate) fn bind_preview_updates(&self, updates: crate::workspace_events::Updates) {
        let _ = self.preview_updates.set(updates);
    }

    pub(crate) fn preview_revision(&self) -> u64 {
        self.preview_revision.load(Ordering::Acquire)
    }

    fn previews_changed(&self) {
        self.preview_revision.fetch_add(1, Ordering::Release);
        if let Some(updates) = self.preview_updates.get() {
            updates.notify();
        }
    }

    pub(crate) async fn list_previews(
        &self,
        project: Option<&str>,
        authorize: impl FnOnce() -> bool,
    ) -> Result<(bool, Vec<Record>), Error> {
        let state = self.state.lock().await;
        if !authorize() {
            return Err(Error::Denied);
        }
        let gate = self.remote.preview_gate();
        Ok((
            gate.is_some() && state.preview_route.is_some(),
            state
                .previews
                .iter()
                .filter(|entry| {
                    project.is_none_or(|id| entry.record.project_id.as_deref() == Some(id))
                })
                .map(|entry| {
                    let mut record = entry.record.clone();
                    if record.status == "ready" && !entry.live(gate, None) {
                        record.status = "stopping";
                    }
                    record
                })
                .collect(),
        ))
    }

    pub(crate) async fn expose_preview(
        self: &Arc<Self>,
        project: Option<String>,
        mut options: Options,
        actor: Actor,
        authorize: impl Fn() -> bool + Send + 'static,
    ) -> Result<Record, Error> {
        options.validate(self.host.port())?;
        let engine = self.clone();
        // Request cancellation after admission must still finish lease confirmation or cleanup.
        tokio::spawn(async move {
            engine
                .acquire_preview(project, options, actor, authorize)
                .await
        })
        .await
        .map_err(|_| Error::Start)?
    }

    async fn acquire_preview(
        &self,
        project: Option<String>,
        options: Options,
        actor: Actor,
        authorize: impl Fn() -> bool,
    ) -> Result<Record, Error> {
        let mut state = self.state.lock().await;
        if !authorize() {
            return Err(Error::Denied);
        }
        let (gate, deck_lease) = self.remote.preview_transport().ok_or(Error::Transport)?;
        let deck = state.preview_route.clone().ok_or(Error::Transport)?;
        if state.previews.len() >= MAX_PREVIEWS {
            return Err(Error::Capacity);
        }
        if state
            .previews
            .iter()
            .any(|entry| entry.shim_port == options.target_port)
        {
            return Err(Error::Invalid);
        }

        let config = self
            .system
            .serve_status(&deck.client)
            .await
            .map_err(|_| Error::Transport)?;
        let ports = config.preview_ports().map_err(|_| Error::Transport)?;
        let before = config.foreground_ids().map_err(|_| Error::Transport)?;
        let port = PUBLIC_PORTS
            .into_iter()
            .find(|&port| {
                port != deck.port
                    && !ports.contains(&port)
                    && !state
                        .previews
                        .iter()
                        .any(|entry| entry.record.public_port == port)
            })
            .ok_or(Error::Ports)?;
        let origin = https_origin(&deck.dns, port);
        let path = options.path.unwrap_or_else(|| "/".into());
        let url = format!("{origin}{path}");
        let record = Record {
            id: format!("prev-{}", uuid::Uuid::new_v4()),
            project_id: project,
            target_port: options.target_port,
            public_port: port,
            label: options
                .label
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("Port {}", options.target_port)),
            path,
            rewrite_host: options.rewrite_host.unwrap_or(true),
            qr_svg_data_url: super::super::pairing_qr(&url).map_err(|_| Error::Invalid)?,
            url,
            status: "ready",
            created_at: self.system.now(),
            created_by: actor.id().to_owned(),
        };
        let listener = loop {
            let listener = Shim::bind().await.map_err(|_| Error::Start)?;
            let port = listener.local_addr().map_err(|_| Error::Start)?.port();
            if port != record.target_port
                && !state
                    .previews
                    .iter()
                    .any(|entry| entry.record.target_port == port)
            {
                break listener;
            }
        };
        let shim_port = listener.local_addr().map_err(|_| Error::Start)?.port();
        let mut candidate = deck;
        candidate.port = port;
        candidate.origin = origin;
        if self.remote.preview_gate() != Some(gate) {
            return Err(Error::Transport);
        }
        if !authorize() {
            return Err(Error::Denied);
        }
        let lease = self
            .system
            .start_foreground(&candidate.client, port, shim_port)
            .await
            .map_err(|err| {
                actor.audit("preview.create.failed", &record);
                if err == Fault::Operator {
                    Error::Transport
                } else {
                    Error::Start
                }
            })?;

        let owner = self
            .confirm_preview(&candidate, shim_port, &lease, &before)
            .await;
        let eligibility = if self.remote.preview_gate() != Some(gate) {
            Err(Error::Transport)
        } else if !authorize() {
            Err(Error::Denied)
        } else {
            owner.as_ref().map(|_| ()).map_err(|fault| {
                if *fault == Fault::Operator {
                    Error::Transport
                } else {
                    Error::Start
                }
            })
        };
        let shim = Shim::start(
            listener,
            record.target_port,
            record.rewrite_host,
            &candidate.origin,
            eligibility.is_ok(),
            watch_gate(self.remote.clone(), gate, lease.state.clone(), deck_lease),
        );
        let mut entry = Entry {
            record: record.clone(),
            candidate,
            gate,
            shim_port,
            shim,
            lease,
            owner: owner.ok(),
        };
        match eligibility {
            Ok(()) => {
                actor.audit("preview.create", &record);
                state.previews.push(entry);
                self.previews_changed();
                Ok(record)
            }
            Err(error) => {
                actor.audit("preview.create.failed", &record);
                entry.record.status = "error";
                if entry.settle(&*self.system).await.is_err() {
                    state.previews.push(entry);
                    self.previews_changed();
                    self.refresh();
                }
                Err(error)
            }
        }
    }

    async fn confirm_preview(
        &self,
        candidate: &Candidate,
        shim_port: u16,
        lease: &OwnedServeLease,
        before: &[String],
    ) -> Outcome<String> {
        let mut running = lease.state.clone();
        let timeout = if candidate.client.os == ClientOs::Windows {
            WINDOWS_FOREGROUND_STARTUP
        } else {
            Duration::from_secs(5)
        };
        let ack = tokio::select! {
            result = running.wait_for(|state| *state != LeaseState::Starting) => result.ok().map(|state| *state),
            _ = self.system.sleep(timeout) => None,
        };
        match ack {
            Some(LeaseState::Running) => {}
            Some(LeaseState::Exited(Err(fault))) => return Err(fault),
            _ => return Err(Fault::Unknown),
        }
        let config = self.system.serve_status(&candidate.client).await?;
        match config.mapping(candidate, &shim_target(shim_port)) {
            Mapping::Exact(Owner::Foreground(owner))
                if !before.contains(&owner) && lease.running() =>
            {
                Ok(owner)
            }
            _ => Err(Fault::Unknown),
        }
    }

    pub(crate) async fn stop_preview(
        self: &Arc<Self>,
        id: String,
        project: Option<String>,
        actor: Actor,
        authorize: impl FnOnce() -> bool + Send + 'static,
    ) -> Result<(), Error> {
        let engine = self.clone();
        tokio::spawn(async move {
            let mut state = engine.state.lock().await;
            if !authorize() {
                return Err(Error::Denied);
            }
            let index = state
                .previews
                .iter()
                .position(|entry| {
                    entry.record.id == id
                        && project
                            .as_deref()
                            .is_none_or(|id| entry.record.project_id.as_deref() == Some(id))
                })
                .ok_or(Error::Missing)?;
            let entry = &mut state.previews[index];
            entry.stop(&actor);
            if entry.settle(&*engine.system).await.is_err() {
                entry.record.status = "error";
                engine.previews_changed();
                engine.refresh();
                return Err(Error::Cleanup);
            }
            state.previews.remove(index);
            engine.previews_changed();
            Ok(())
        })
        .await
        .map_err(|_| Error::Cleanup)?
    }

    pub(super) async fn sync_previews(
        &self,
        state: &mut State,
        config: Option<&ServeConfig>,
    ) -> bool {
        let gate = self.remote.preview_gate();
        let ready = gate.is_some() && state.preview_route.is_some();
        let mut changed = self.preview_available.swap(ready, Ordering::AcqRel) != ready;
        for entry in &mut state.previews {
            if !entry.live(gate, config) {
                changed |= entry.stop(&Actor::System);
            }
        }
        let mut index = 0;
        let mut settled = true;
        while let Some(entry) = state.previews.get_mut(index) {
            if entry.record.status == "ready" {
                index += 1;
            } else if entry.settle(&*self.system).await.is_ok() {
                state.previews.remove(index);
                changed = true;
            } else {
                changed |= entry.record.status != "error";
                entry.record.status = "error";
                index += 1;
                settled = false;
            }
        }
        if changed {
            self.previews_changed();
        }
        settled
    }
}
