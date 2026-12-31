//! Private candidate startup protocol over an inherited, connected Unix socket
//! on stdin. The supervisor sends a UUID challenge line, checks the JSON
//! readiness line, then sends a JSON commit line bound to that boot and state.

use deck2::{
    Store, server,
    updater::{BUILD, BuildIdentity},
};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
struct Commit {
    #[serde(default)]
    activation_protocol: u8,
    challenge: String,
    build_id: String,
    boot_id: String,
    state_dir: PathBuf,
}

#[derive(Serialize)]
struct Readiness {
    #[serde(flatten)]
    build: BuildIdentity,
    boot_id: String,
    challenge: String,
    state_dir: PathBuf,
    schema: u32,
    schema_revision: u32,
    activation_protocol: u8,
    queue_ready: bool,
    embedded_ui: bool,
    embedded_bridge: bool,
}

pub struct Activation {
    channel: BufReader<tokio::net::UnixStream>,
    pub challenge: String,
    journal_required: bool,
    browser_cookie: Option<String>,
}

pub(super) async fn frame(
    reader: &mut BufReader<tokio::net::UnixStream>,
    limit: u64,
) -> Result<Vec<u8>, String> {
    let mut frame = Vec::new();
    reader
        .take(limit)
        .read_until(b'\n', &mut frame)
        .await
        .map_err(|_| "Cannot read activation frame")?;
    if frame.pop() != Some(b'\n') {
        return Err("Incomplete or oversized activation frame".into());
    }
    Ok(frame)
}

impl Activation {
    pub async fn open(supervised: bool) -> Result<Self, String> {
        let channel = std::os::unix::net::UnixStream::from(super::take_startup_stdin()?);
        channel
            .peer_addr()
            .map_err(|_| "Activation requires an inherited connected Unix socket")?;
        channel
            .set_nonblocking(true)
            .map_err(|_| "Cannot configure activation socket")?;
        let mut channel = BufReader::new(
            tokio::net::UnixStream::from_std(channel)
                .map_err(|_| "Cannot open activation socket")?,
        );
        let challenge = tokio::time::timeout(Duration::from_secs(10), frame(&mut channel, 37))
            .await
            .map_err(|_| "Activation challenge timed out")??;
        let challenge =
            std::str::from_utf8(&challenge).map_err(|_| "Invalid activation challenge")?;
        let id = uuid::Uuid::parse_str(challenge).map_err(|_| "Invalid activation challenge")?;
        if id.is_nil() || id.to_string() != challenge {
            return Err("Invalid activation challenge".into());
        }
        let browser_cookie = if supervised {
            let bytes = tokio::time::timeout(Duration::from_secs(10), frame(&mut channel, 65))
                .await
                .map_err(|_| "Activation authentication handoff timed out")??;
            if bytes.len() != 64 || !bytes.iter().all(u8::is_ascii_hexdigit) {
                return Err("Invalid activation authentication handoff".into());
            }
            Some(String::from_utf8(bytes).unwrap())
        } else {
            None
        };
        Ok(Self {
            channel,
            journal_required: false,
            challenge: challenge.to_owned(),
            browser_cookie,
        })
    }

    pub fn browser_cookie(&self) -> Option<String> {
        self.browser_cookie.clone()
    }

    pub async fn wait_for_commit(
        mut self,
        state: &Path,
        store: &Store,
        boot_id: uuid::Uuid,
    ) -> Result<Self, String> {
        server::check_embedded_application()?;
        let (schema, schema_revision) = store.schema_identity()?;
        if !store.queue_paused()? {
            return Err("Recovered queue was not paused".into());
        }
        let proof = Readiness {
            build: BUILD,
            boot_id: boot_id.to_string(),
            challenge: self.challenge.clone(),
            state_dir: state.to_path_buf(),
            schema,
            schema_revision,
            activation_protocol: 1,
            queue_ready: true,
            embedded_ui: true,
            embedded_bridge: true,
        };
        let mut payload = serde_json::to_vec(&proof).map_err(|_| "Cannot encode readiness")?;
        payload.push(b'\n');
        let mut expected = Commit {
            activation_protocol: 1,
            challenge: proof.challenge,
            boot_id: proof.boot_id,
            state_dir: proof.state_dir,
            build_id: BUILD.build_id.to_owned(),
        };
        tokio::time::timeout(Duration::from_secs(30), async {
            self.channel
                .write_all(&payload)
                .await
                .map_err(|_| "Cannot report readiness")?;
            let reply = frame(&mut self.channel, 32 * 1024).await?;
            let commit: Commit =
                serde_json::from_slice(&reply).map_err(|_| "Invalid activation commit")?;
            // A legacy manual supervisor does not negotiate durable receipts.
            if commit.activation_protocol == 0 && !super::managed::enabled() {
                expected.activation_protocol = 0;
            }
            self.journal_required = expected.activation_protocol == 1;
            if commit != expected {
                return Err("Activation commit does not match readiness".into());
            }
            Ok::<(), String>(())
        })
        .await
        .map_err(|_| "Activation commit timed out")??;
        Ok(self)
    }

    pub async fn finish(mut self, state: &Path) -> Result<(), String> {
        if self.browser_cookie.is_none() {
            return Ok(());
        }
        tokio::time::timeout(Duration::from_secs(30), async {
            self.channel
                .write_all(b"ready\n")
                .await
                .map_err(|_| "Cannot acknowledge activation")?;
            if frame(&mut self.channel, 4).await? != b"go" {
                return Err("Activation was not finalized".into());
            }
            super::transaction::acknowledge(state, &self.challenge, self.journal_required)
                .map_err(|e| format!("Cannot persist activation receipt: {e}"))?;
            let _ = self.channel.write_all(b"ack\n").await;
            Ok(())
        })
        .await
        .map_err(|_| "Activation finalization timed out")?
    }
}
