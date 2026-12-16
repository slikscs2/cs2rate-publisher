use anyhow::Result;
use reqwest::{Client, header::ACCEPT, redirect::Policy};
use semver::Version;
use serde::Deserialize;
use std::time::Duration;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const RELEASES: &str = "https://api.github.com/repos/slikscs2/cs2rate-publisher/releases/latest";
const DOWNLOADS: &str = "https://github.com/slikscs2/cs2rate-publisher/releases/download";
const EXE: &str = "CS2RATE_Publisher.exe";

#[derive(Clone)]
pub struct Update {
    pub version: Version,
    pub download_url: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: u64,
    digest: Option<String>,
    browser_download_url: String,
}

impl Release {
    fn newer_than(self, installed: &Version) -> Option<Update> {
        if self.draft || self.prerelease {
            return None;
        }
        let version = Version::parse(self.tag_name.strip_prefix('v')?).ok()?;
        if !version.pre.is_empty() || !version.build.is_empty() || &version <= installed {
            return None;
        }
        let download_url = format!("{DOWNLOADS}/v{version}/{EXE}");
        let asset = self.assets.iter().find(|asset| {
            asset.name == EXE
                && asset.state == "uploaded"
                && (1..=128 * 1024 * 1024).contains(&asset.size)
                && asset.browser_download_url == download_url
        })?;
        let sha256 = asset.digest.as_deref()?.strip_prefix("sha256:")?;
        if sha256.len() != 64 || !sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        Some(Update {
            version,
            download_url,
            size: asset.size,
            sha256: sha256.to_ascii_lowercase(),
        })
    }
}

async fn latest_for(installed: &Version) -> Result<Option<Update>> {
    let release = Client::builder()
        .user_agent(concat!("CS2RATE-Publisher/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(8))
        .redirect(Policy::none())
        .build()?
        .get(RELEASES)
        .header(ACCEPT, "application/vnd.github+json")
        .send()
        .await?
        .error_for_status()?
        .json::<Release>()
        .await?;
    Ok(release.newer_than(installed))
}

pub async fn available() -> Result<Option<Update>> {
    latest_for(&Version::parse(CURRENT_VERSION)?).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn release(version: &str) -> Release {
        serde_json::from_value(json!({
            "tag_name": version, "draft": false, "prerelease": false,
            "assets": [{
                "name": EXE, "state": "uploaded", "size": 1,
                "digest": format!("sha256:{}", "a".repeat(64)),
                "browser_download_url": format!("{DOWNLOADS}/{version}/{EXE}")
            }]
        }))
        .unwrap()
    }

    #[test]
    fn only_a_newer_stable_version_is_offered() {
        let installed = Version::new(2, 5, 9);
        let update = release("v2.5.10").newer_than(&installed).unwrap();
        assert_eq!(update.version, Version::new(2, 5, 10));
        for tag in [
            "v2.5.8",
            "v2.5.9",
            "v2.6.0-beta.1",
            "v2.6.0+build",
            "vlatest",
        ] {
            assert!(release(tag).newer_than(&installed).is_none());
        }
        let mut candidate = release("v3.0.0");
        candidate.draft = true;
        assert!(candidate.newer_than(&installed).is_none());
    }

    #[test]
    fn only_the_uploaded_exe_from_this_repository_is_offered() {
        let installed = Version::new(2, 5, 2);
        let mut candidate = release("v2.5.3");
        candidate.assets[0].browser_download_url =
            "https://example.com/CS2RATE_Publisher.exe".into();
        assert!(candidate.newer_than(&installed).is_none());
        let mut candidate = release("v2.5.3");
        candidate.assets[0].state = "new".into();
        assert!(candidate.newer_than(&installed).is_none());
        let mut candidate = release("v2.5.3");
        candidate.assets.clear();
        assert!(candidate.newer_than(&installed).is_none());
        let mut candidate = release("v2.5.3");
        candidate.assets[0].digest = None;
        assert!(candidate.newer_than(&installed).is_none());
    }

    #[tokio::test]
    #[ignore = "queries the public GitHub release"]
    async fn live_release_offers_an_exe_to_older_builds() {
        let older_build = Version::new(2, 5, 1);
        let release = latest_for(&older_build).await.unwrap().unwrap();
        assert!(release.version > older_build);
        assert!(release.download_url.ends_with(EXE));
    }
}
