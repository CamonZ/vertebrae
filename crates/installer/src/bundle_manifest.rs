//! The signed `bundles-v1.json` manifest, which names the one package that
//! updates a complete installation. `docs/releases.md` describes the format.

use serde::{Deserialize, Serialize};

use crate::daemon_probe::READINESS_PROBE_VERSION;
use crate::error::InstallerError;
use crate::manifest::{
    ArtifactManifest, MAX_MANIFEST_BYTES, UPDATE_CHANNEL_BASE, signature_payload,
    validate_artifact_metadata, verify_signature, verify_trusted_signature,
};
use crate::release::{DaemonRelease, RELEASE_DOCUMENT_VERSION};

pub const BUNDLE_MANIFEST_SCHEMA: u32 = 1;

/// The target this binary's installation is updated with, `None` where no
/// release is published for it.
pub const BUNDLE_TARGET: Option<&str> = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    Some("aarch64-apple-darwin")
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some("x86_64-unknown-linux-gnu")
} else {
    None
};

/// Which package an installation came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Distribution {
    Desktop,
    Headless,
}

impl Distribution {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Headless => "headless",
        }
    }
}

/// The releases an installation is updated from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Master,
    Release,
}

impl Channel {
    /// The channel that published `version`, if it is a release version.
    /// Master builds are `x.y.z-build.n`.
    pub fn of(version: &str) -> Option<Self> {
        let version = semver::Version::parse(version).ok()?;
        Some(if version.pre.starts_with("build.") {
            Self::Master
        } else {
            Self::Release
        })
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Master => "master",
            Self::Release => "release",
        }
    }

    pub fn manifest_url(self) -> String {
        format!("{UPDATE_CHANNEL_BASE}{}/bundles-v1.json", self.name())
    }

    /// Whether `release` is newer than `installed`. Anything that is not a
    /// release version is never newer.
    pub fn is_update(self, installed: &str, release: &str) -> bool {
        let (Ok(installed), Ok(release)) = (
            semver::Version::parse(installed),
            semver::Version::parse(release),
        ) else {
            return false;
        };
        match self {
            Self::Master => is_newer_master_version(&installed, &release),
            Self::Release => release > installed,
        }
    }
}

/// Whether the master channel's `release` is newer than `current`. Master builds
/// of a base version come after its stable release, unlike SemVer prereleases.
fn is_newer_master_version(current: &semver::Version, release: &semver::Version) -> bool {
    match (master_version_key(current), master_version_key(release)) {
        (Some(current), Some(release)) => release > current,
        _ => release > current,
    }
}

fn master_version_key(version: &semver::Version) -> Option<(u64, u64, u64, u64)> {
    if version.pre.is_empty() {
        return Some((version.major, version.minor, version.patch, 0));
    }
    let mut identifiers = version.pre.as_str().split('.');
    if identifiers.next()? != "build" {
        return None;
    }
    let build = identifiers.next()?.parse().ok()?;
    if identifiers.next().is_some() {
        return None;
    }
    Some((version.major, version.minor, version.patch, build))
}

#[derive(Debug, Clone, Deserialize)]
struct BundleManifest {
    schema: u32,
    channel: String,
    version: String,
    build: String,
    generated_at: String,
    daemon: DaemonCompatibility,
    bundles: Vec<Bundle>,
    public_key: String,
    signature: String,
}

#[derive(Debug, Clone, Deserialize)]
struct DaemonCompatibility {
    readiness_probe: u32,
    chat_protocol: u32,
    storage_schema: u32,
}

#[derive(Debug, Clone, Deserialize)]
struct Bundle {
    distribution: String,
    target: String,
    url: String,
    sha256: String,
    size: u64,
    signature: String,
}

/// The authenticated package that updates one kind of installation.
#[derive(Debug, Clone)]
pub struct BundleRelease {
    pub distribution: Distribution,
    /// The daemon in the package.
    pub daemon: DaemonRelease,
    pub artifact: ArtifactManifest,
}

/// Authenticate a manifest against `trusted_keys` and take the one package for
/// `distribution` on `target` from it.
pub fn select_bundle(
    manifest: &[u8],
    channel: Channel,
    distribution: Distribution,
    target: &str,
    trusted_keys: &[&str],
) -> Result<BundleRelease, InstallerError> {
    if manifest.len() > MAX_MANIFEST_BYTES {
        return Err(invalid("it exceeds the size limit"));
    }
    let manifest: BundleManifest = serde_json::from_slice(manifest).map_err(invalid)?;
    if manifest.schema != BUNDLE_MANIFEST_SCHEMA {
        return Err(invalid(format!("unsupported schema {}", manifest.schema)));
    }

    verify_trusted_signature(
        &manifest.public_key,
        &manifest.signed_payload(),
        &manifest.signature,
        trusted_keys,
    )?;
    if manifest.channel != channel.name() {
        return Err(invalid("it belongs to another channel"));
    }

    let daemon = manifest.daemon_release()?;
    let artifact = manifest.artifact(distribution, target)?;
    verify_signature(
        &manifest.public_key,
        &signature_payload(distribution.name(), &artifact),
        &artifact.signature,
    )?;
    Ok(BundleRelease {
        distribution,
        daemon,
        artifact,
    })
}

fn invalid(reason: impl std::fmt::Display) -> InstallerError {
    InstallerError::Update {
        reason: format!("The signed release manifest is invalid: {reason}"),
    }
}

impl BundleManifest {
    fn signed_payload(&self) -> String {
        let bundles: Vec<_> = self
            .bundles
            .iter()
            .map(|bundle| {
                (
                    &bundle.distribution,
                    &bundle.target,
                    &bundle.url,
                    &bundle.sha256,
                    bundle.size,
                    &bundle.signature,
                )
            })
            .collect();
        serde_json::json!([
            "vertebrae-bundles-v1",
            self.schema,
            self.channel,
            self.version,
            self.build,
            self.generated_at,
            self.public_key,
            [
                self.daemon.readiness_probe,
                self.daemon.chat_protocol,
                self.daemon.storage_schema,
            ],
            bundles,
        ])
        .to_string()
    }

    fn daemon_release(&self) -> Result<DaemonRelease, InstallerError> {
        semver::Version::parse(&self.version).map_err(invalid)?;
        if self.build.is_empty() {
            return Err(invalid("it names no build"));
        }

        let compatibility = &self.daemon;
        if compatibility.chat_protocol == 0 || compatibility.storage_schema == 0 {
            return Err(invalid("a compatibility version is zero"));
        }
        if compatibility.readiness_probe < READINESS_PROBE_VERSION {
            return Err(invalid(
                "its daemon does not answer this updater's readiness probe",
            ));
        }

        Ok(DaemonRelease {
            document: RELEASE_DOCUMENT_VERSION,
            version: self.version.clone(),
            build: self.build.clone(),
            readiness_probe: compatibility.readiness_probe,
            chat_protocol: compatibility.chat_protocol,
            storage_schema: compatibility.storage_schema,
        })
    }

    fn artifact(
        &self,
        distribution: Distribution,
        target: &str,
    ) -> Result<ArtifactManifest, InstallerError> {
        let name = distribution.name();
        let mut matching = self
            .bundles
            .iter()
            .filter(|bundle| bundle.distribution == name && bundle.target == target);
        let (Some(bundle), None) = (matching.next(), matching.next()) else {
            return Err(invalid(format!(
                "it does not name exactly one {name} package for {target}"
            )));
        };

        let artifact = ArtifactManifest {
            version: self.version.clone(),
            build: self.build.clone(),
            target: bundle.target.clone(),
            url: bundle.url.clone(),
            sha256: bundle.sha256.clone(),
            size: bundle.size,
            signature: bundle.signature.clone(),
            public_key: self.public_key.clone(),
        };
        validate_artifact_metadata(name, &artifact, &self.public_key, target)?;
        Ok(artifact)
    }
}

/// Signs manifests the way `scripts/create-bundle-manifest.mjs` does.
#[cfg(any(test, feature = "fault-injection"))]
pub mod signing {
    use base64::Engine;
    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::{Value, json};

    use super::*;

    pub struct TestSigner(SigningKey);

    impl TestSigner {
        pub fn new(seed: u8) -> Self {
            Self(SigningKey::from_bytes(&[seed; 32]))
        }

        pub fn public_key(&self) -> String {
            encode(self.0.verifying_key().as_bytes())
        }

        /// A manifest of `daemon` with a package for each `(distribution,
        /// target, url, bytes)`.
        pub fn manifest(
            &self,
            channel: &str,
            daemon: &DaemonRelease,
            packages: &[(&str, &str, &str, &[u8])],
        ) -> Value {
            let bundles: Vec<Value> = packages
                .iter()
                .map(|(distribution, target, url, bytes)| {
                    let artifact = ArtifactManifest {
                        version: daemon.version.clone(),
                        build: daemon.build.clone(),
                        target: (*target).to_string(),
                        url: (*url).to_string(),
                        sha256: crate::sha256_hex(bytes),
                        size: bytes.len() as u64,
                        signature: String::new(),
                        public_key: self.public_key(),
                    };
                    json!({
                        "distribution": distribution,
                        "target": target,
                        "url": url,
                        "sha256": artifact.sha256,
                        "size": artifact.size,
                        "signature": self.sign(&signature_payload(distribution, &artifact)),
                    })
                })
                .collect();
            let mut manifest = json!({
                "schema": BUNDLE_MANIFEST_SCHEMA,
                "channel": channel,
                "version": daemon.version,
                "build": daemon.build,
                "generated_at": "2027-01-01T00:00:00.000Z",
                "daemon": {
                    "readiness_probe": daemon.readiness_probe,
                    "chat_protocol": daemon.chat_protocol,
                    "storage_schema": daemon.storage_schema,
                },
                "bundles": bundles,
                "public_key": self.public_key(),
                "signature": "",
            });
            self.sign_manifest(&mut manifest);
            manifest
        }

        pub fn sign_manifest(&self, manifest: &mut Value) {
            let parsed: BundleManifest =
                serde_json::from_value(manifest.clone()).unwrap_or_else(|e| unreachable!("{e}"));
            manifest["signature"] = json!(self.sign(&parsed.signed_payload()));
        }

        fn sign(&self, payload: &str) -> String {
            encode(&self.0.sign(payload.as_bytes()).to_bytes())
        }
    }

    fn encode(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::signing::TestSigner;
    use super::*;

    const MACOS: &str = "aarch64-apple-darwin";
    const LINUX: &str = "x86_64-unknown-linux-gnu";

    fn release() -> DaemonRelease {
        crate::rollback::fake::release("1.2.0-build.7", 3, 14)
    }

    fn manifest(signer: &TestSigner) -> Value {
        signer.manifest(
            "master",
            &release(),
            &[
                ("desktop", MACOS, "https://example.test/app.dmg", b"app"),
                ("headless", MACOS, "https://example.test/mac.tar.gz", b"mac"),
                (
                    "headless",
                    LINUX,
                    "https://example.test/linux.tar.gz",
                    b"linux",
                ),
            ],
        )
    }

    fn select(
        manifest: &Value,
        distribution: Distribution,
        target: &str,
        trusted: &TestSigner,
    ) -> Result<BundleRelease, InstallerError> {
        let bytes = manifest.to_string();
        let keys = [trusted.public_key()];
        let keys = keys.each_ref().map(String::as_str);
        select_bundle(
            bytes.as_bytes(),
            Channel::Master,
            distribution,
            target,
            &keys,
        )
    }

    #[test]
    fn an_installation_gets_only_the_package_made_for_it() {
        let signer = TestSigner::new(1);
        let manifest = manifest(&signer);
        for (distribution, target, url) in [
            (Distribution::Desktop, MACOS, "https://example.test/app.dmg"),
            (
                Distribution::Headless,
                MACOS,
                "https://example.test/mac.tar.gz",
            ),
            (
                Distribution::Headless,
                LINUX,
                "https://example.test/linux.tar.gz",
            ),
        ] {
            let selected = select(&manifest, distribution, target, &signer).unwrap();
            assert_eq!(selected.artifact.url, url);
            assert_eq!(selected.daemon, release());
        }

        assert!(select(&manifest, Distribution::Desktop, LINUX, &signer).is_err());
        assert!(select(&manifest, Distribution::Headless, "riscv", &signer).is_err());

        let mut ambiguous = manifest.clone();
        let duplicate = ambiguous["bundles"][0].clone();
        ambiguous["bundles"].as_array_mut().unwrap().push(duplicate);
        signer.sign_manifest(&mut ambiguous);
        assert!(select(&ambiguous, Distribution::Desktop, MACOS, &signer).is_err());
    }

    /// Every path to a value in `value`.
    fn leaves(value: &Value, path: String, found: &mut Vec<String>) {
        match value {
            Value::Object(fields) => {
                for (name, value) in fields {
                    leaves(value, format!("{path}/{name}"), found);
                }
            }
            Value::Array(items) => {
                for (index, value) in items.iter().enumerate() {
                    leaves(value, format!("{path}/{index}"), found);
                }
            }
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => found.push(path),
        }
    }

    #[test]
    fn changing_any_field_or_the_signer_is_rejected() {
        let signer = TestSigner::new(1);
        let original = manifest(&signer);
        let mut paths = Vec::new();
        leaves(&original, String::new(), &mut paths);
        assert_eq!(paths.len(), 10 + 3 * 6);

        for path in paths {
            let mut tampered = original.clone();
            let field = tampered.pointer_mut(&path).unwrap();
            *field = match &*field {
                Value::Number(number) => json!(number.as_u64().unwrap() + 1),
                Value::String(text) => json!(format!("{text}1")),
                other => panic!("{other}"),
            };
            assert!(
                select(&tampered, Distribution::Headless, LINUX, &signer).is_err(),
                "{path}"
            );
        }

        let stranger = TestSigner::new(2);
        assert!(select(&original, Distribution::Headless, LINUX, &stranger).is_err());
        let forged = manifest(&stranger);
        assert!(select(&forged, Distribution::Headless, LINUX, &signer).is_err());
    }

    #[test]
    fn signed_but_unusable_releases_are_rejected() {
        let signer = TestSigner::new(1);
        for (path, value) in [
            ("/schema", json!(2)),
            ("/channel", json!("release")),
            ("/version", json!("latest")),
            ("/build", json!("")),
            ("/daemon/readiness_probe", json!(0)),
            ("/daemon/chat_protocol", json!(0)),
            ("/daemon/storage_schema", json!(0)),
            ("/bundles/2/url", json!("http://example.test/linux.tar.gz")),
        ] {
            let mut manifest = manifest(&signer);
            *manifest.pointer_mut(path).unwrap() = value;
            signer.sign_manifest(&mut manifest);
            assert!(
                select(&manifest, Distribution::Headless, LINUX, &signer).is_err(),
                "{path}"
            );
        }
    }

    #[test]
    fn only_newer_versions_of_the_installed_channel_are_updates() {
        assert_eq!(Channel::of("1.2.0-build.7"), Some(Channel::Master));
        assert_eq!(Channel::of("1.2.0"), Some(Channel::Release));
        assert_eq!(Channel::of("garbage"), None);

        for (channel, installed, release, expected) in [
            (Channel::Master, "1.2.0-build.7", "1.2.0-build.8", true),
            (Channel::Master, "1.2.0-build.9", "1.2.0-build.10", true),
            (Channel::Master, "1.2.0-build.7", "1.2.0-build.7", false),
            (Channel::Master, "1.2.0-build.7", "1.2.0-build.6", false),
            (Channel::Release, "1.2.0", "1.2.1", true),
            (Channel::Release, "1.2.0", "1.1.9", false),
            (Channel::Release, "1.2.0", "garbage", false),
            (Channel::Release, "dev", "1.2.0", false),
        ] {
            assert_eq!(
                channel.is_update(installed, release),
                expected,
                "{installed} -> {release}"
            );
        }
    }

    #[test]
    fn master_versions_are_newer_exactly_in_publication_order() {
        let published = [
            "0.1.0",
            "0.1.0-build.1",
            "0.1.0-build.9",
            "0.1.0-build.600",
            "0.1.5",
            "0.1.5-build.1",
            "0.2.0",
            "0.2.0-build.1",
            "1.0.0",
        ]
        .map(|version| semver::Version::parse(version).unwrap());

        for (current_index, current) in published.iter().enumerate() {
            for (release_index, release) in published.iter().enumerate() {
                assert_eq!(
                    is_newer_master_version(current, release),
                    release_index > current_index,
                    "{current} -> {release}"
                );
            }
        }
    }
}
