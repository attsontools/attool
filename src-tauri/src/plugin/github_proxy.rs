use serde::{Deserialize, Serialize};
use url::Url;

const DEFAULT_ACCELERATOR_URL: &str = "https://gh-proxy.com";

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CatalogDownloadMode {
    Auto,
    Accelerator,
    Direct,
}

impl CatalogDownloadMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Accelerator => "accelerator",
            Self::Direct => "direct",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "auto" => Self::Auto,
            "accelerator" => Self::Accelerator,
            "direct" => Self::Direct,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CatalogDownloadSettings {
    pub mode: CatalogDownloadMode,
    pub accelerator_url: String,
}

impl Default for CatalogDownloadSettings {
    fn default() -> Self {
        Self {
            mode: CatalogDownloadMode::Auto,
            accelerator_url: DEFAULT_ACCELERATOR_URL.to_string(),
        }
    }
}

impl CatalogDownloadSettings {
    pub fn new(
        mode: CatalogDownloadMode,
        accelerator_url: &str,
    ) -> Result<Self, CatalogDownloadSettingsError> {
        let raw = accelerator_url.trim();
        if raw != accelerator_url
            || raw.contains("/../")
            || raw.ends_with("/..")
            || raw.contains("/./")
            || raw.ends_with("/.")
        {
            return Err(CatalogDownloadSettingsError::invalid());
        }
        let parsed = Url::parse(raw).map_err(|_| CatalogDownloadSettingsError::invalid())?;
        if parsed.scheme() != "https"
            || parsed.host_str().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.port().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return Err(CatalogDownloadSettingsError::invalid());
        }
        Ok(Self {
            mode,
            accelerator_url: raw.trim_end_matches('/').to_string(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogDownloadSettingsError {
    pub code: &'static str,
    pub message: &'static str,
}

impl CatalogDownloadSettingsError {
    fn invalid() -> Self {
        Self {
            code: "CATALOG_DOWNLOAD_SETTINGS_INVALID",
            message: "GitHub accelerator URL must be a safe HTTPS root URL",
        }
    }
}

pub fn request_urls(url: &str, settings: &CatalogDownloadSettings) -> Vec<String> {
    let Some(accelerated) = accelerated_url(url, &settings.accelerator_url) else {
        return vec![url.to_string()];
    };
    match settings.mode {
        CatalogDownloadMode::Auto => vec![url.to_string(), accelerated],
        CatalogDownloadMode::Accelerator => vec![accelerated],
        CatalogDownloadMode::Direct => vec![url.to_string()],
    }
}

#[cfg(test)]
pub fn fallback_url(url: &str) -> Option<String> {
    accelerated_url(url, DEFAULT_ACCELERATOR_URL)
}

fn accelerated_url(url: &str, accelerator_url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || !matches!(
            parsed.host_str(),
            Some("github.com" | "raw.githubusercontent.com")
        )
    {
        return None;
    }
    Some(format!("{accelerator_url}/{}", parsed.as_str()))
}

pub async fn send_with_policy(
    client: &reqwest::Client,
    url: &str,
    settings: &CatalogDownloadSettings,
) -> Result<reqwest::Response, reqwest::Error> {
    send_with_policy_from(client, url, None, settings).await
}

pub async fn send_with_policy_from(
    client: &reqwest::Client,
    url: &str,
    offset: Option<u64>,
    settings: &CatalogDownloadSettings,
) -> Result<reqwest::Response, reqwest::Error> {
    let candidates = request_urls(url, settings);
    for (index, request_url) in candidates.iter().enumerate() {
        let mut request = client.get(request_url);
        if let Some(offset) = offset.filter(|offset| *offset > 0) {
            request = request.header(reqwest::header::RANGE, format!("bytes={offset}-"));
        }
        match request.send().await {
            Ok(response) if index + 1 < candidates.len() && retryable_status(response.status()) => {
            }
            Ok(response) => return Ok(response),
            Err(_) if index + 1 < candidates.len() => {}
            Err(error) => return Err(error),
        }
    }
    unreachable!("request URL candidates are never empty")
}

fn retryable_status(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 403 | 408 | 429) || status.is_server_error()
}

#[cfg(test)]
mod tests {
    use super::{fallback_url, request_urls, CatalogDownloadMode, CatalogDownloadSettings};

    const RELEASE_URL: &str = "https://github.com/attsontools/atcodec/releases/download/v0.1.0-alpha.1/AT.Codec_0.1.0-alpha.1_linux_x86_64.atpkg";

    #[test]
    fn orders_github_requests_for_each_download_mode() {
        let proxy = format!("https://gh-proxy.com/{RELEASE_URL}");

        for (mode, expected) in [
            (
                CatalogDownloadMode::Auto,
                vec![RELEASE_URL.to_string(), proxy.clone()],
            ),
            (CatalogDownloadMode::Accelerator, vec![proxy.clone()]),
            (CatalogDownloadMode::Direct, vec![RELEASE_URL.to_string()]),
        ] {
            let settings = CatalogDownloadSettings::new(mode, "https://gh-proxy.com").unwrap();
            assert_eq!(request_urls(RELEASE_URL, &settings), expected, "{mode:?}");
        }
    }

    #[test]
    fn normalizes_a_safe_accelerator_root_and_leaves_non_github_urls_direct() {
        let settings = CatalogDownloadSettings::new(
            CatalogDownloadMode::Accelerator,
            "https://mirror.example.com/github/",
        )
        .unwrap();

        assert_eq!(
            settings.accelerator_url,
            "https://mirror.example.com/github"
        );
        assert_eq!(
            request_urls(RELEASE_URL, &settings),
            vec![format!("https://mirror.example.com/github/{RELEASE_URL}")]
        );
        assert_eq!(
            request_urls("https://example.com/app.atpkg", &settings),
            vec!["https://example.com/app.atpkg"]
        );
    }

    #[test]
    fn rejects_unsafe_accelerator_roots() {
        for url in [
            "http://mirror.example.com",
            "https://user@mirror.example.com",
            "https://mirror.example.com:444",
            "https://mirror.example.com?token=secret",
            "https://mirror.example.com/#fragment",
            "https://mirror.example.com/../escape",
        ] {
            let error = CatalogDownloadSettings::new(CatalogDownloadMode::Auto, url)
                .expect_err("unsafe accelerator URL must fail");
            assert_eq!(error.code, "CATALOG_DOWNLOAD_SETTINGS_INVALID", "{url}");
        }
    }

    #[test]
    fn maps_official_github_download_urls_to_the_proxy() {
        let raw =
            "https://raw.githubusercontent.com/attsontools/attool/main/catalog/v1/catalog.json";
        assert_eq!(
            fallback_url(raw).as_deref(),
            Some("https://gh-proxy.com/https://raw.githubusercontent.com/attsontools/attool/main/catalog/v1/catalog.json")
        );

        let release = "https://github.com/attsontools/atcodec/releases/download/v0.1.0-alpha.1/AT.Codec_0.1.0-alpha.1_linux_x86_64.atpkg";
        assert_eq!(
            fallback_url(release).as_deref(),
            Some("https://gh-proxy.com/https://github.com/attsontools/atcodec/releases/download/v0.1.0-alpha.1/AT.Codec_0.1.0-alpha.1_linux_x86_64.atpkg")
        );
    }

    #[test]
    fn rejects_non_official_or_ambiguous_urls() {
        for url in [
            "http://github.com/attsontools/atcodec/releases/download/v1/codec.atpkg",
            "https://github.com.evil.example/attsontools/atcodec/releases/download/v1/codec.atpkg",
            "https://user@github.com/attsontools/atcodec/releases/download/v1/codec.atpkg",
            "https://github.com:444/attsontools/atcodec/releases/download/v1/codec.atpkg",
            "https://github.com/attsontools/atcodec/releases/download/v1/codec.atpkg?token=secret",
            "https://example.com/codec.atpkg",
        ] {
            assert_eq!(fallback_url(url), None, "unexpected proxy URL for {url}");
        }
    }
}
