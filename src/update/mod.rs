mod desktop;
mod github;
pub mod install;
pub use desktop::Updater;

use anyhow::{Context, Result, ensure};
use ed25519_dalek::{Signature, VerifyingKey, pkcs8::DecodePublicKey};
use github::Asset;
use semver::Version;
use sha2::{Digest, Sha256};
use std::sync::atomic::AtomicU64;

const CURRENT: &str = env!("CARGO_PKG_VERSION");
const PUBLIC_KEY: &str = include_str!("../../assets/update-key.pem");

struct Update {
    version: Version,
    archive: Asset,
    checksums: Asset,
    signature: Asset,
}

fn newer(tag: &str) -> Result<Option<Version>> {
    let version = Version::parse(tag).context("Invalid GitHub release version")?;
    ensure!(
        version.pre.is_empty() && version.build.is_empty(),
        "Expected a stable version"
    );
    Ok((version > Version::parse(CURRENT)?).then_some(version))
}

enum Check {
    Message(&'static str),
    Available(Update),
}

fn check() -> Result<Check> {
    let Some(release) = github::latest().context("Cannot check GitHub releases")? else {
        return Ok(Check::Message("No releases published yet."));
    };
    ensure!(
        !release.draft && !release.prerelease,
        "Expected a stable release"
    );
    let Some(version) = newer(&release.tag_name)? else {
        return Ok(Check::Message("Porter is up to date."));
    };
    let platform = if cfg!(all(windows, target_arch = "x86_64")) {
        "windows-x64"
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "macos-arm64"
    } else {
        anyhow::bail!("No update package for this platform.");
    };
    let mut assets = release.assets;
    let mut take = |name: &str| -> Result<_> {
        let i = assets
            .iter()
            .position(|a| a.name == name)
            .with_context(|| format!("Release {version} is missing {name}"))?;
        Ok(assets.swap_remove(i))
    };
    Ok(Check::Available(Update {
        archive: take(&format!("porter-{version}-{platform}.zip"))?,
        checksums: take("SHA256SUMS")?,
        signature: take("SHA256SUMS.sig")?,
        version,
    }))
}

impl Update {
    fn download(&self, progress: &AtomicU64) -> Result<Vec<u8>> {
        let unused = AtomicU64::default();
        let sums = github::download(&self.version, &self.checksums, &unused)?;
        let signature = github::download(&self.version, &self.signature, &unused)?;
        let key = VerifyingKey::from_public_key_pem(PUBLIC_KEY)?;
        Signature::from_slice(&signature)
            .and_then(|signature| key.verify_strict(&sums, &signature))
            .map_err(|_| anyhow::anyhow!("Invalid release signature. Update cancelled."))?;
        let bytes = github::download(&self.version, &self.archive, progress)?;
        verify_archive(&sums, &self.archive.name, &bytes)?;
        Ok(bytes)
    }
}

pub fn command() -> Result<()> {
    let update = match check()? {
        Check::Message(message) => {
            println!("{message}");
            return Ok(());
        }
        Check::Available(update) => update,
    };
    println!("Downloading Porter {}…", update.version);
    let bytes = update.download(&AtomicU64::default())?;
    let dir = install::stage(&bytes)?;
    install::launch_from_terminal(dir)?;
    println!(
        "Verified Porter {}. The update helper will install and restart it.",
        update.version
    );
    Ok(())
}

fn hex_digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn verify_archive(sums: &[u8], name: &str, bytes: &[u8]) -> Result<()> {
    let expected = format!("{}  {name}", hex_digest(bytes));
    ensure!(
        std::str::from_utf8(sums)?
            .lines()
            .any(|line| line == expected),
        "The downloaded package does not match the signed release"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_versions_only() {
        assert!(newer(CURRENT).unwrap().is_none());
        assert!(newer("0.0.0").unwrap().is_none());
        assert!(newer("99.10.0").unwrap().is_some());
        assert!(newer("99.10.0-beta.1").is_err());
        assert!(newer("v99.10.0").is_err());
    }
    #[test]
    fn checksum_binds_name_and_contents() {
        VerifyingKey::from_public_key_pem(PUBLIC_KEY).unwrap();
        // Generated with `printf zip | sha256sum`, as in the release workflow.
        let sums = b"4a70fe9aa6436e02c2dea340fbd1e352e4ef2d8ce6ca52ad25d4b95471fc8bf2  porter-1.0.0-windows-x64.zip\n";
        let verify = |name, bytes: &[u8]| verify_archive(sums, name, bytes);
        assert!(verify("porter-1.0.0-windows-x64.zip", b"zip").is_ok());
        assert!(verify("porter-1.0.1-windows-x64.zip", b"zip").is_err());
        assert!(verify("porter-1.0.0-windows-x64.zip", b"broken").is_err());
    }
}
