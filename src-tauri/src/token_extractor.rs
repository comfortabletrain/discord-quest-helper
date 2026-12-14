use anyhow::{Context, Result};
use regex::Regex;

/// Local token extraction is disabled in this clean build to avoid AV
/// infostealer heuristics (no LevelDB scanning, no DPAPI/Keychain decryption).
pub fn extract_tokens() -> Result<Vec<String>> {
    anyhow::bail!("Local Discord token extraction is disabled in this clean build")
}

/// Get latest build number from Discord
///
/// This function will:
/// 1. Request the Discord login page
/// 2. Parse HTML to find JavaScript resource files
/// 3. Request JS files and search for buildNumber
///
/// Reference: https://docs.discord.food/reference#client-properties-structure
pub async fn fetch_build_number_from_discord() -> Result<u64> {
    use crate::logger::{log, LogCategory, LogLevel};

    log(
        LogLevel::Info,
        LogCategory::TokenExtraction,
        "Fetching build number from Discord",
        None,
    );

    const LOGIN_URL: &str = "https://discord.com/login";
    let login_page = build_metadata_client(LOGIN_URL)
        .await?
        .get(LOGIN_URL)
        .send()
        .await
        .context("Failed to fetch Discord login page")?
        .text()
        .await
        .context("Failed to read login page response")?;

    // Parse script tag to find JS file
    // Discord JS filename format: /assets/[name].[hash].js (e.g. web.ce2887aa135af11c.js)
    let script_re = Regex::new(r#"/assets/[a-z0-9-]+\.[a-f0-9]+\.js"#)?;
    let script_urls: Vec<String> = script_re
        .find_iter(&login_page)
        .map(|m| format!("https://discord.com{}", m.as_str()))
        .collect();

    log(
        LogLevel::Debug,
        LogCategory::TokenExtraction,
        &format!("Found {} JavaScript files", script_urls.len()),
        None,
    );

    if script_urls.is_empty() {
        // Try alternative URL patterns (handling potential quoted cases)
        let alt_script_re = Regex::new(r#"src="(/assets/[a-z0-9-]+\.[a-f0-9]+\.js)""#)?;
        let alt_urls: Vec<String> = alt_script_re
            .captures_iter(&login_page)
            .filter_map(|cap| {
                cap.get(1)
                    .map(|m| format!("https://discord.com{}", m.as_str()))
            })
            .collect();

        if alt_urls.is_empty() {
            anyhow::bail!("Could not find any JavaScript files in Discord login page");
        }

        return fetch_build_number_from_scripts(&alt_urls).await;
    }

    fetch_build_number_from_scripts(&script_urls).await
}

async fn build_metadata_client(destination: &str) -> Result<reqwest::Client> {
    static CLIENT: crate::network::HttpClient = crate::network::HttpClient::new();
    CLIENT
        .get(destination, |builder| {
            builder
                .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36")
                .connect_timeout(std::time::Duration::from_secs(8))
                .timeout(std::time::Duration::from_secs(10))
        })
        .await
        .map_err(|code| anyhow::anyhow!("Could not configure HTTP client ({code})"))
}

async fn fetch_build_number_from_scripts(script_urls: &[String]) -> Result<u64> {
    use crate::logger::{log, LogCategory, LogLevel};

    // Multiple possible buildNumber patterns
    let patterns = [
        r#"buildNumber["\s:]+(\d{5,})"#,
        r#"build_number["\s:]+(\d{5,})"#,
        r#"buildNumber:\s*"?(\d{5,})"?"#,
        r#""buildNumber"\s*:\s*(\d+)"#,
    ];

    // Check more bundles to handle Discord moving build metadata between assets
    let urls_to_check: Vec<&String> = script_urls.iter().rev().take(10).collect();

    for url in urls_to_check {
        log(
            LogLevel::Debug,
            LogCategory::TokenExtraction,
            &format!("Checking JS file: {}", url),
            None,
        );

        match build_metadata_client(url).await?.get(url).send().await {
            Ok(response) => {
                if let Ok(js_content) = response.text().await {
                    // Try all patterns
                    for pattern in &patterns {
                        if let Ok(re) = Regex::new(pattern) {
                            if let Some(caps) = re.captures(&js_content) {
                                if let Some(num_match) = caps.get(1) {
                                    if let Ok(build_num) = num_match.as_str().parse::<u64>() {
                                        if (100000..=9_999_999).contains(&build_num) {
                                            log(
                                                LogLevel::Info,
                                                LogCategory::TokenExtraction,
                                                &format!("Found build number: {}", build_num),
                                                None,
                                            );
                                            return Ok(build_num);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Err(e) => {
                log(
                    LogLevel::Debug,
                    LogCategory::TokenExtraction,
                    &format!("Failed to fetch JS file: {}", e),
                    None,
                );
            }
        }
    }

    anyhow::bail!("Could not find build number in any JavaScript file")
}

/// Discord Client Info (from update manifest)
#[derive(Debug, Clone)]
pub struct DiscordClientInfo {
    pub host_version: [u32; 3], // e.g., [1, 0, 9219]
    pub native_build_number: Option<u64>,
}

impl DiscordClientInfo {
    /// Get formatted client_version string (e.g. "1.0.9219")
    pub fn client_version(&self) -> String {
        format!(
            "{}.{}.{}",
            self.host_version[0], self.host_version[1], self.host_version[2]
        )
    }
}

/// Get client info from Discord Update API
///
/// API: https://updates.discord.com/distributions/app/manifests/latest
pub async fn fetch_discord_client_info() -> Result<DiscordClientInfo> {
    use crate::logger::{log, LogCategory, LogLevel};

    log(
        LogLevel::Info,
        LogCategory::TokenExtraction,
        "Fetching Discord client info from update API",
        None,
    );

    // Request Discord update manifest
    let platform = if cfg!(windows) {
        "win"
    } else if cfg!(target_os = "macos") {
        "osx"
    } else {
        "linux"
    };
    let arch = crate::super_properties::host_architecture();
    let url = format!(
        "https://updates.discord.com/distributions/app/manifests/latest?channel=stable&platform={platform}&arch={arch}"
    );

    static MANIFEST: crate::network::HttpClient = crate::network::HttpClient::new();
    let client = MANIFEST
        .get(&url, |builder| {
            builder
                .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36")
                .connect_timeout(std::time::Duration::from_secs(8))
                .timeout(std::time::Duration::from_secs(10))
        })
        .await
        .map_err(|code| anyhow::anyhow!("Could not configure HTTP client ({code})"))?;

    let response = client
        .get(&url)
        .send()
        .await
        .context("Failed to fetch Discord update manifest")?;

    if !response.status().is_success() {
        anyhow::bail!("Discord update API returned error: {}", response.status());
    }

    let manifest: serde_json::Value = response
        .json::<serde_json::Value>()
        .await
        .context("Failed to parse update manifest JSON")?;

    parse_discord_client_info(&manifest)
}

fn parse_discord_client_info(manifest: &serde_json::Value) -> Result<DiscordClientInfo> {
    let components = manifest["host_version"]
        .as_array()
        .context("Missing host_version")?;
    if components.len() != 3 {
        anyhow::bail!("Invalid host_version length");
    }
    let mut version = [0; 3];
    for (index, component) in components.iter().enumerate() {
        version[index] = u32::try_from(
            component
                .as_u64()
                .context("Invalid host_version component")?,
        )?;
    }
    let native_build = manifest
        .get("native_build_number")
        .and_then(|value| value.as_u64());
    Ok(DiscordClientInfo {
        host_version: version,
        native_build_number: native_build,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_does_not_guess_native_host_build_or_version_components() {
        let info = parse_discord_client_info(
            &serde_json::json!({"host_version":[1,2,3],"native_module_version":123}),
        )
        .unwrap();
        assert_eq!(info.client_version(), "1.2.3");
        assert_eq!(info.native_build_number, None);
        assert_eq!(
            parse_discord_client_info(
                &serde_json::json!({"host_version":[1,2,3],"native_build_number":456})
            )
            .unwrap()
            .native_build_number,
            Some(456)
        );
        for version in [
            serde_json::json!([1, 0]),
            serde_json::json!([1, 2, "3"]),
            serde_json::json!([1, 0, 4294967296u64]),
        ] {
            assert!(
                parse_discord_client_info(&serde_json::json!({"host_version":version})).is_err()
            );
        }
    }
}
