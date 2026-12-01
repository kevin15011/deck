//! Release verification for a detached 64-byte Ed25519 signature over the
//! exact UTF-8 manifest JSON. The trusted publisher key is supplied separately.

mod service;
pub use service::{Update, UpdatePlan};
pub(crate) use service::{activate, check, defer, stage, status};

use openssl::{
    pkey::{Id, PKey},
    sign::Verifier,
};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    cmp::Ordering,
    fs::File,
    io::{self, Seek},
};

#[derive(Clone, Copy, Debug, Serialize)]
pub struct BuildIdentity {
    pub version: &'static str,
    pub build_id: &'static str,
    pub target: &'static str,
    pub git_sha: Option<&'static str>,
}

pub const BUILD: BuildIdentity = BuildIdentity {
    version: env!("CARGO_PKG_VERSION"),
    build_id: env!("DECK_BUILD_ID"),
    target: env!("DECK_BUILD_TARGET"),
    git_sha: option_env!("DECK_BUILD_GIT_SHA"),
};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseManifest {
    pub version: String,
    pub build_id: String,
    pub channel: String,
    pub target: String,
    pub sha256: String,
    pub url: String,
    pub min_compatible_schema: u32,
    /// UTC Unix time in seconds.
    pub published_at: u64,
}

pub struct ReleasePolicy<'a> {
    pub running_version: &'a Version,
    pub channel: &'a str,
    pub target: &'a str,
    pub state_schema: u32,
    /// Inclusive lower bound, using the release catalog's freshness policy.
    pub earliest_publication: u64,
    /// Inclusive upper bound, including any allowed clock skew.
    pub latest_publication: u64,
}

pub struct VerifiedRelease(ReleaseManifest);

impl VerifiedRelease {
    pub fn manifest(&self) -> &ReleaseManifest {
        &self.0
    }

    /// Hash the already opened candidate and rewind it so activation can use
    /// the same file handle. The staging owner must prevent concurrent writes.
    pub fn verify_binary(&self, file: &mut File) -> Result<(), String> {
        file.rewind()
            .map_err(|e| format!("Cannot seek release binary: {e}"))?;
        let mut hash = Sha256::new();
        io::copy(file, &mut hash).map_err(|e| format!("Cannot read release binary: {e}"))?;
        file.rewind()
            .map_err(|e| format!("Cannot rewind release binary: {e}"))?;
        if format!("{:x}", hash.finalize()) != self.0.sha256 {
            return Err("Release binary checksum mismatch".into());
        }
        Ok(())
    }
}

pub fn verify_release(
    bytes: &[u8],
    signature: &[u8; 64],
    publisher_key: &[u8; 32],
    policy: &ReleasePolicy<'_>,
) -> Result<VerifiedRelease, String> {
    inspect_release(bytes, signature, publisher_key, policy, None)?
        .ok_or_else(|| "Release version is outside the update window".into())
}

fn inspect_release(
    bytes: &[u8],
    signature: &[u8; 64],
    publisher_key: &[u8; 32],
    policy: &ReleasePolicy<'_>,
    loopback_feed: Option<&reqwest::Url>,
) -> Result<Option<VerifiedRelease>, String> {
    if bytes.len() > 16 * 1024 {
        return Err("Release manifest is too large".into());
    }
    let key = PKey::public_key_from_raw_bytes(publisher_key, Id::ED25519)
        .map_err(|_| "Invalid publisher key")?;
    let verified = Verifier::new_without_digest(&key)
        .and_then(|mut verifier| verifier.verify_oneshot(signature, bytes))
        .map_err(|_| "Cannot verify release manifest signature")?;
    if !verified {
        return Err("Invalid release manifest signature".into());
    }
    let manifest: ReleaseManifest =
        serde_json::from_slice(bytes).map_err(|_| "Invalid release manifest")?;
    let version = Version::parse(&manifest.version).map_err(|_| "Invalid release version")?;
    let url = reqwest::Url::parse(&manifest.url).map_err(|_| "Invalid release URL")?;
    if manifest.channel != policy.channel || manifest.target != policy.target {
        return Err("Release channel or target mismatch".into());
    }
    if !(policy.earliest_publication..=policy.latest_publication).contains(&manifest.published_at) {
        return Err("Release version or publication date is outside the update window".into());
    }
    if !(1..=policy.state_schema).contains(&manifest.min_compatible_schema) {
        return Err("Release requires a newer or invalid state schema".into());
    }
    if uuid::Uuid::parse_str(&manifest.build_id).map_or(true, |id| id.is_nil())
        || manifest.sha256.len() != 64
        || !manifest
            .sha256
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        || !(url.scheme() == "https"
            || loopback_feed.is_some_and(|feed| url.origin() == feed.origin()))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err("Invalid release artifact identity".into());
    }
    Ok(
        (version.cmp_precedence(policy.running_version) == Ordering::Greater)
            .then_some(VerifiedRelease(manifest)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use openssl::sign::Signer;
    use std::io::{Read, Write};

    fn manifest() -> ReleaseManifest {
        ReleaseManifest {
            version: "2.1.0".into(),
            build_id: uuid::Uuid::new_v4().to_string(),
            channel: "stable".into(),
            target: BUILD.target.into(),
            sha256: format!("{:x}", Sha256::digest(b"release binary")),
            url: "https://example.org/releases/deck".into(),
            min_compatible_schema: crate::STATE_SCHEMA,
            published_at: 100,
        }
    }

    fn sign(bytes: &[u8]) -> ([u8; 32], [u8; 64]) {
        let key = PKey::generate_ed25519().unwrap();
        let signature = Signer::new_without_digest(&key)
            .unwrap()
            .sign_oneshot_to_vec(bytes)
            .unwrap();
        (
            key.raw_public_key().unwrap().try_into().unwrap(),
            signature.try_into().unwrap(),
        )
    }

    fn policy(running_version: &Version) -> ReleasePolicy<'_> {
        ReleasePolicy {
            running_version,
            channel: "stable",
            target: BUILD.target,
            state_schema: crate::STATE_SCHEMA,
            earliest_publication: 75,
            latest_publication: 125,
        }
    }

    #[test]
    fn verifies_exact_manifest_bytes_and_candidate_checksum() {
        let bytes = serde_json::to_vec(&manifest()).unwrap();
        let (key, signature) = sign(&bytes);
        let running = Version::parse("2.0.0").unwrap();
        let verified = verify_release(&bytes, &signature, &key, &policy(&running)).unwrap();
        assert_eq!(verified.manifest().version, "2.1.0");

        let mut file = tempfile::tempfile().unwrap();
        file.write_all(b"release binary").unwrap();
        verified.verify_binary(&mut file).unwrap();
        let mut contents = String::new();
        file.read_to_string(&mut contents).unwrap();
        assert_eq!(contents, "release binary");
        file.write_all(b" altered").unwrap();
        assert!(verified.verify_binary(&mut file).is_err());

        let mut tampered = bytes;
        tampered.push(b' ');
        assert!(verify_release(&tampered, &signature, &key, &policy(&running)).is_err());
    }

    #[test]
    fn signed_manifest_must_match_update_policy() {
        let running = Version::parse("2.0.0").unwrap();
        for (version, target, channel, published_at, schema) in [
            (
                "2.1.0",
                "different-target",
                "stable",
                100,
                crate::STATE_SCHEMA,
            ),
            ("2.1.0", BUILD.target, "preview", 100, crate::STATE_SCHEMA),
            (
                "2.0.0+reissued",
                BUILD.target,
                "stable",
                100,
                crate::STATE_SCHEMA,
            ),
            ("1.9.0", BUILD.target, "stable", 100, crate::STATE_SCHEMA),
            ("2.1.0", BUILD.target, "stable", 74, crate::STATE_SCHEMA),
            ("2.1.0", BUILD.target, "stable", 126, crate::STATE_SCHEMA),
            (
                "2.1.0",
                BUILD.target,
                "stable",
                100,
                crate::STATE_SCHEMA + 1,
            ),
        ] {
            let mut manifest = manifest();
            manifest.version = version.into();
            manifest.target = target.into();
            manifest.channel = channel.into();
            manifest.published_at = published_at;
            manifest.min_compatible_schema = schema;
            let bytes = serde_json::to_vec(&manifest).unwrap();
            let (key, signature) = sign(&bytes);
            assert!(verify_release(&bytes, &signature, &key, &policy(&running)).is_err());
        }
    }
}
