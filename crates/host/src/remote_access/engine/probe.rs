use super::{Candidate, Owned, PROBE_PREFIX, Report};
use crate::remote_access::{
    RemoteAccess, VerifiedProxy, direct_local,
    system::{ClientOs, LeaseState, ProbeResult, RemoteSystem},
    validate_proxy,
};
use axum::http::{HeaderMap, Method};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::Mutex,
    time::{Duration, Instant},
};

const PROBE_TTL: Duration = Duration::from_secs(12);
enum Hop {
    Local,
    Https {
        peer: Option<IpAddr>,
        relay_seen: bool,
    },
}

struct PendingProbe {
    revision: u64,
    id: String,
    proof: String,
    deadline: Instant,
    proxy: VerifiedProxy,
    hop: Hop,
}

struct ProbeScope<'a>(&'a Mutex<Option<PendingProbe>>);

impl Drop for ProbeScope<'_> {
    fn drop(&mut self) {
        *self.0.lock().unwrap() = None;
    }
}

#[derive(Default)]
pub(super) struct RouteProbe {
    pending: Mutex<Option<PendingProbe>>,
}

impl RouteProbe {
    #[cfg(test)]
    pub(super) fn expect_https(
        &self,
        revision: u64,
        id: String,
        proof: String,
        now: Instant,
        proxy: VerifiedProxy,
    ) {
        *self.pending.lock().unwrap() = Some(PendingProbe {
            revision,
            id,
            proof,
            deadline: now + PROBE_TTL,
            proxy,
            hop: Hop::Https {
                peer: None,
                relay_seen: false,
            },
        });
    }

    #[cfg(test)]
    pub(super) fn captured_peer(&self) -> Option<IpAddr> {
        self.pending
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|probe| match &probe.hop {
                Hop::Https { peer, .. } => *peer,
                Hop::Local => None,
            })
    }

    pub(super) fn clear(&self) {
        *self.pending.lock().unwrap() = None;
    }

    pub(super) async fn verify(
        &self,
        system: &dyn RemoteSystem,
        host: SocketAddr,
        remote: &RemoteAccess,
        current: impl Fn(u64) -> bool,
        revision: u64,
        candidate: &Candidate,
        owned: Option<&Owned>,
    ) -> Result<IpAddr, Report> {
        if !current(revision) {
            return Err(Report::phase(
                "disabled",
                "Remote settings changed. Re-check.",
            ));
        }
        let id = system.secret();
        let proof = system.secret();
        let _scope = ProbeScope(&self.pending);
        *self.pending.lock().unwrap() = Some(PendingProbe {
            revision,
            id: id.clone(),
            proof: proof.clone(),
            deadline: system.monotonic() + PROBE_TTL,
            proxy: candidate.proxy(Ipv4Addr::LOCALHOST.into(), 0),
            hop: Hop::Local,
        });
        let path = format!("{PROBE_PREFIX}{id}");
        let loopback = format!("http://{}{path}", host);
        let https = format!("{}{path}", candidate.origin);
        let stopped = async {
            if let Some(owned) = owned {
                let mut lease = owned.lease.state.clone();
                let _ = lease.wait_for(|state| *state != LeaseState::Running).await;
            } else {
                std::future::pending().await
            }
        };
        let settings_changed = async {
            let mut changes = remote.subscribe();
            while current(revision) && changes.changed().await.is_ok() {}
        };
        tokio::select! {
            result = self.verify_hops(system, candidate, &loopback, &https, &proof) => result,
            _ = settings_changed => Err(probe_cancelled()),
            _ = stopped => Err(Report::issue("drifted", "leaseEnded", "The foreground listener stopped during verification.").candidate(candidate)),
        }
    }

    async fn verify_hops(
        &self,
        system: &dyn RemoteSystem,
        candidate: &Candidate,
        loopback: &str,
        https: &str,
        proof: &str,
    ) -> Result<IpAddr, Report> {
        let os = candidate.client.os;
        if system.probe(os, loopback, proof).await != ProbeResult::Proof {
            let guide = if os == ClientOs::Windows {
                "Windows could not reach Deck's WSL loopback listener. Check WSL localhost forwarding."
            } else {
                "The local client could not reach Deck's loopback listener."
            };
            return Err(Report::issue("unreachable", "loopbackHop", guide).candidate(candidate));
        }
        {
            let mut pending = self.pending.lock().unwrap();
            let probe = pending.as_mut().ok_or_else(probe_cancelled)?;
            probe.hop = Hop::Https {
                peer: None,
                relay_seen: false,
            };
        }
        let result = system.probe(os, https, proof).await;
        let pending = self.pending.lock().unwrap();
        match pending.as_ref().map(|probe| &probe.hop) {
            Some(Hop::Https { relay_seen: true, .. }) => Err(Report::issue("unreachable", "nonLoopbackRelay",
                "The HTTPS request reached Deck through a non-loopback relay. Configure WSL localhost forwarding so Serve reaches Deck from loopback.").candidate(candidate)),
            Some(Hop::Https { peer: Some(peer), .. }) if result == ProbeResult::Proof => Ok(*peer),
            Some(_) => Err(Report::issue("unreachable", "httpsHop",
                "Tailscale's HTTPS endpoint did not return Deck's verification proof. Check MagicDNS, certificates and the Serve route.").candidate(candidate)),
            None => Err(probe_cancelled()),
        }
    }

    pub(super) fn response(
        &self,
        system: &dyn RemoteSystem,
        host: SocketAddr,
        id: &str,
        headers: &HeaderMap,
        peer: Option<SocketAddr>,
        current: impl FnOnce(u64) -> bool,
    ) -> Option<String> {
        let mut pending = self.pending.lock().unwrap();
        let probe = pending.as_mut()?;
        if !crate::web_identity::equal(id, &probe.id)
            || system.monotonic() >= probe.deadline
            || !current(probe.revision)
        {
            return None;
        }
        let peer = peer?.ip();
        match &mut probe.hop {
            Hop::Local => {
                // Windows localhost forwarding can reach the loopback listener
                // through a non-loopback peer. The HTTPS leg independently checks it.
                direct_local(
                    headers,
                    &Method::GET,
                    &host.to_string(),
                    Some(Ipv4Addr::LOCALHOST.into()),
                )?;
            }
            Hop::Https {
                peer: captured,
                relay_seen,
            } => {
                let mut proxy = probe.proxy.clone();
                proxy.peer = peer;
                validate_proxy(&proxy, headers, Some(&Method::GET), Some(peer)).ok()?;
                if !peer.is_loopback() {
                    *relay_seen = true;
                    return None;
                }
                *captured = Some(peer);
            }
        }
        Some(probe.proof.clone())
    }
}

fn probe_cancelled() -> Report {
    Report::phase("disabled", "Remote verification was cancelled. Re-check.")
}
