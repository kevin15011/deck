pub(crate) mod http;
pub(crate) mod shim;

use serde::{Deserialize, Serialize};

pub(crate) const MAX_PREVIEWS: usize = 5;
pub(crate) const PUBLIC_PORTS: std::ops::RangeInclusive<u16> = 10443..=10542;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Options {
    pub target_port: u16,
    pub label: Option<String>,
    pub path: Option<String>,
    pub rewrite_host: Option<bool>,
}

impl Options {
    pub(crate) fn validate(&mut self, deck_port: u16) -> Result<(), Error> {
        if self.target_port < 1024 || self.target_port == deck_port {
            return Err(Error::Invalid);
        }
        if let Some(label) = &mut self.label {
            *label = label.trim().to_owned();
            if label.chars().count() > 64 || label.chars().any(char::is_control) {
                return Err(Error::Invalid);
            }
        }
        if let Some(path) = &self.path
            && (path.len() > 512
                || !path.starts_with('/')
                || path.starts_with("//")
                || path.contains(['\\', '#'])
                || path.parse::<axum::http::uri::PathAndQuery>().is_err())
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Record {
    pub id: String,
    pub project_id: Option<String>,
    pub target_port: u16,
    pub public_port: u16,
    pub label: String,
    pub path: String,
    pub rewrite_host: bool,
    pub url: String,
    pub status: &'static str,
    pub qr_svg_data_url: String,
    pub created_at: u64,
    pub created_by: String,
}

pub(crate) enum Actor {
    Local,
    System,
    Device(String),
    AgentTask(String),
}

impl Actor {
    pub(crate) fn id(&self) -> &str {
        match self {
            Self::Local => "local",
            Self::System => "system",
            Self::Device(id) | Self::AgentTask(id) => id,
        }
    }

    pub(crate) fn audit(&self, event: &str, record: &Record) {
        let kind = match self {
            Self::Local => "local",
            Self::System => "system",
            Self::Device(_) => "device",
            Self::AgentTask(_) => "agent",
        };
        eprintln!(
            "{}",
            serde_json::json!({
                "event": event, "actor": kind, "actorId": self.id(), "previewId": record.id,
                "projectId": record.project_id, "targetPort": record.target_port,
                "publicPort": record.public_port, "timestamp": crate::now()
            })
        );
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Error {
    Invalid,
    Transport,
    Capacity,
    Ports,
    Missing,
    Denied,
    Start,
    Cleanup,
}

impl Error {
    pub(crate) fn code(&self) -> &'static str {
        match self {
            Self::Invalid => "preview-invalid",
            Self::Transport => "preview-transport-unavailable",
            Self::Capacity => "preview-capacity",
            Self::Ports => "preview-ports-unavailable",
            Self::Missing => "preview-missing",
            Self::Denied => "preview-access-required",
            Self::Start => "preview-start-failed",
            Self::Cleanup => "preview-cleanup-unconfirmed",
        }
    }

    pub(crate) fn message(&self) -> &'static str {
        match self {
            Self::Invalid => {
                "Choose a local port from 1024 to 65535 other than Deck's port, a short label, and a path starting with /."
            }
            Self::Transport => "Remote Access must be ready to expose a preview.",
            Self::Capacity => "Deck has reached its limit of five previews.",
            Self::Ports => "No preview HTTPS ports are available on this Tailscale node.",
            Self::Missing => "This preview has already closed or belongs to another project.",
            Self::Denied => "Open Deck locally or use an active paired Tailscale Serve connection.",
            Self::Start => "Deck could not verify the preview's Tailscale Serve listener.",
            Self::Cleanup => {
                "Preview traffic has stopped. Deck is still confirming that the Serve listener closed."
            }
        }
    }
}
