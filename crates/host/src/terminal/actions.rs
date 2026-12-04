use super::*;
use std::io::Write;

const FILE: &str = "terminal-actions.json";
const LIMIT: usize = 64;
const MAX_FILE: u64 = 3 * 1024 * 1024;

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Action {
    #[serde(serialize_with = "serialize_id", deserialize_with = "deserialize_id")]
    pub id: Uuid,
    pub name: String,
    pub command: String,
    pub project_id: Option<String>,
}

impl Action {
    pub fn load(dir: &Path) -> io::Result<Vec<Self>> {
        match File::open(dir.join(FILE)) {
            Ok(file) => serde_json::from_reader(file.take(MAX_FILE)).map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    pub fn save(dir: &Path, items: &[Self]) -> io::Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        let bytes = serde_json::to_vec(items)?;
        if items.len() > LIMIT || bytes.len() as u64 >= MAX_FILE {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist(dir.join(FILE))?;
        Ok(())
    }
}

fn deserialize_id<'de, D: serde::Deserializer<'de>>(decoder: D) -> Result<Uuid, D::Error> {
    let id = String::deserialize(decoder)?;
    Uuid::parse_str(&id).map_err(serde::de::Error::custom)
}
