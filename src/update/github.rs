//! Only public GitHub endpoints. Construct download URLs from the validated tag
//! and expected filenames, without passing any credentials to GitHub.
use anyhow::{Result, ensure};
use semver::Version;
use serde::Deserialize;
use std::{
    io::Read,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use ureq::tls::{TlsConfig, TlsProvider};

const METADATA_LIMIT: u64 = 2 * 1024 * 1024;
const ARCHIVE_LIMIT: u64 = 128 * 1024 * 1024;

#[derive(Deserialize)]
pub struct Release {
    pub tag_name: String,
    pub assets: Vec<Asset>,
    pub draft: bool,
    pub prerelease: bool,
}

#[derive(Deserialize)]
pub struct Asset {
    pub name: String,
    pub size: u64,
}

fn agent(timeout: u64) -> ureq::Agent {
    ureq::Agent::config_builder()
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .build(),
        )
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(timeout)))
        .user_agent(concat!("porter/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

pub fn latest() -> Result<Option<Release>> {
    let response = agent(15)
        .get("https://api.github.com/repos/vojtech-homola/porter/releases/latest")
        .header("Accept", "application/vnd.github+json")
        .call();
    let mut response = match response {
        Err(ureq::Error::StatusCode(404)) => return Ok(None),
        other => other?,
    };
    let bytes = response
        .body_mut()
        .with_config()
        .limit(METADATA_LIMIT)
        .read_to_vec()?;
    Ok(Some(serde_json::from_slice(&bytes)?))
}

pub fn download(version: &Version, asset: &Asset, count: &AtomicU64) -> Result<Vec<u8>> {
    let limit = if asset.name.ends_with(".zip") {
        ARCHIVE_LIMIT
    } else {
        METADATA_LIMIT
    };
    ensure!(
        (1..=limit).contains(&asset.size),
        "Invalid size for {}",
        asset.name
    );
    let url = format!(
        "{}/releases/download/{version}/{}",
        env!("CARGO_PKG_REPOSITORY"),
        asset.name
    );
    let mut response = agent(180).get(url).call()?;
    let mut reader = response.body_mut().as_reader();
    let mut data = Vec::new();
    let mut chunk = [0; 64 * 1024];
    loop {
        let n = reader.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        ensure!(
            (data.len() + n) as u64 <= asset.size,
            "Download exceeds expected size"
        );
        data.extend_from_slice(&chunk[..n]);
        count.store(data.len() as u64, Ordering::Relaxed);
    }
    ensure!(
        data.len() as u64 == asset.size,
        "Incomplete download of {}",
        asset.name
    );
    Ok(data)
}
