//! Only public Handy CLI fields cross the host boundary.
use super::*;
use serde::{Deserialize, Serialize};

const INVALID: &str = "dictation-engine-invalid-output";

#[derive(Deserialize, Serialize, Default, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Preferences {
    pub enabled: bool,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub selected: Option<String>,
}

pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && !id.starts_with('-')
        && id.trim() == id
        && id.split('/').all(|part| !matches!(part, "" | "." | ".."))
        && !id.contains([':', '\\'])
        && !id.chars().any(char::is_control)
}

#[derive(Deserialize, Serialize, Clone, PartialEq, Eq)]
pub(super) struct Model {
    pub id: String,
    #[serde(rename(deserialize = "name"))]
    label: String,
    #[serde(rename(deserialize = "is_downloaded"))]
    downloaded: bool,
    #[serde(rename(deserialize = "is_downloading"))]
    downloading: bool,
    #[serde(default, rename(deserialize = "supported_languages"))]
    languages: Vec<String>,
}
impl Model {
    pub fn ready(&self) -> bool {
        self.downloaded && !self.downloading
    }
}

pub(super) fn catalog(bytes: &[u8]) -> Result<Vec<Model>> {
    let mut models: Vec<Model> = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    models.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    if models.windows(2).any(|pair| pair[0].id == pair[1].id)
        || models.iter().any(|m| {
            !valid_id(&m.id)
                || m.label.trim().is_empty()
                || m.label.len() > 512
                || m.label.chars().any(char::is_control)
                || m.languages
                    .iter()
                    .any(|s| s.is_empty() || s.len() > 64 || s.chars().any(char::is_control))
        })
    {
        return Err(INVALID);
    }
    Ok(models)
}

#[derive(Deserialize)]
pub(super) struct Transcript {
    pub text: String,
    pub model: String,
    pub bound_backend: Option<String>,
}
pub(super) fn transcript(bytes: &[u8], selected: Option<&str>) -> Result<Transcript> {
    let output: Transcript = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    if !valid_id(&output.model)
        || selected.is_some_and(|id| id != output.model)
        || output
            .bound_backend
            .as_ref()
            .is_some_and(|s| s.len() > 256 || s.chars().any(char::is_control))
        || output.text.contains('\0')
    {
        return Err(INVALID);
    }
    Ok(output)
}

pub(super) fn wav(samples: usize) -> Vec<u8> {
    let mut b = vec![0; 44 + samples * 2];
    b[0..4].copy_from_slice(b"RIFF");
    b[4..8].copy_from_slice(&((36 + samples * 2) as u32).to_le_bytes());
    b[8..16].copy_from_slice(b"WAVEfmt ");
    b[16..20].copy_from_slice(&16u32.to_le_bytes());
    b[20..24].copy_from_slice(&[1, 0, 1, 0]);
    b[24..28].copy_from_slice(&16000u32.to_le_bytes());
    b[28..32].copy_from_slice(&32000u32.to_le_bytes());
    b[32..36].copy_from_slice(&[2, 0, 16, 0]);
    b[36..40].copy_from_slice(b"data");
    b[40..44].copy_from_slice(&((samples * 2) as u32).to_le_bytes());
    b
}
