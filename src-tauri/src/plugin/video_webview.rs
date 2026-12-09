use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex as StdMutex,
    },
    time::Duration,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{
    webview::{NewWindowResponse, PageLoadEvent},
    AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
};
use tokio::sync::{oneshot, Mutex as AsyncMutex};
use url::{Host, Url};
use uuid::Uuid;

pub(crate) const EXTERNAL_WEBVIEW_LABEL_PREFIX: &str = "wv-";

const DEFAULT_EXTRACT_TIMEOUT_MS: u64 = 20_000;
const MIN_EXTRACT_TIMEOUT_MS: u64 = 5_000;
const MAX_EXTRACT_TIMEOUT_MS: u64 = 30_000;
const MAX_URL_LENGTH: usize = 8192;
const MAX_EXPECTED_COOKIES: usize = 16;
const MAX_COOKIE_NAME_LEN: usize = 128;
const MAX_TITLE_CHARS: usize = 120;
const MAX_BRIDGE_TITLE_BYTES: usize = 16_384;
const MAX_BRIDGE_FIELD_CHARS: usize = 512;
const COOKIE_POLL_INTERVAL: Duration = Duration::from_millis(600);
const DEFAULT_LOGIN_TITLE: &str = "站点登录（完成后关闭窗口自动重试）";

// ============================================================================
// Section 1: Closed Site Profiles (Security-Bounded Host Profile Registry)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum WebviewPartition {
    Douyin,
}

impl WebviewPartition {
    #[cfg(any(target_os = "macos", test))]
    pub(super) const ALL: &'static [Self] = &[Self::Douyin];

    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Douyin => "douyin",
        }
    }

    pub(super) fn parse(raw: &str) -> Option<Self> {
        match raw {
            "douyin" => Some(Self::Douyin),
            _ => None,
        }
    }

    pub(super) fn entry_hosts(self) -> &'static [&'static str] {
        match self {
            Self::Douyin => &[
                "www.douyin.com",
                "douyin.com",
                "www.iesdouyin.com",
                "m.douyin.com",
            ],
        }
    }

    pub(super) fn navigation_host_suffixes(self) -> &'static [&'static str] {
        match self {
            Self::Douyin => &[
                "douyin.com",
                "iesdouyin.com",
                "snssdk.com",
                "bytedance.com",
                "zijieapi.com",
            ],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum WebviewExtractProfile {
    DouyinVideo,
}

impl WebviewExtractProfile {
    pub(super) fn allowed_partition(self) -> WebviewPartition {
        match self {
            Self::DouyinVideo => WebviewPartition::Douyin,
        }
    }

    pub(super) fn build_extraction_script(self, nonce: &str) -> String {
        match self {
            Self::DouyinVideo => build_douyin_video_script(nonce),
        }
    }
}

fn build_douyin_video_script(nonce: &str) -> String {
    let escaped_nonce = serde_json::to_string(nonce).expect("nonce serializes to JSON string");
    format!(
        r##"(function() {{
  if (window !== window.top) return;
  const NONCE = {escaped_nonce};
  const PREFIX = "__ATVIDEO_BRIDGE__:" + NONCE + ":";
  let reported = false;
  let lastAuthHint = "";
  const startedAt = Date.now();

  function report(payload) {{
    if (reported) return;
    reported = true;
    try {{
      document.title = PREFIX + JSON.stringify(payload);
    }} catch (_) {{}}
  }}

  function isProbeMediaUrl(url) {{
    const lower = url.toLowerCase();
    return (
      lower.includes("douyinstatic.com")
      || lower.includes("/obj/douyin-pc-web/")
      || lower.includes("uuu_265")
      || lower.includes("uuu_264")
    );
  }}

  function validHttpUrl(value) {{
    if (typeof value !== "string") return null;
    const trimmed = value.trim();
    if (!/^https?:\/\//i.test(trimmed)) return null;
    if (isProbeMediaUrl(trimmed)) return null;
    return trimmed;
  }}

  function pickUrlFromPlayAddr(playAddr) {{
    if (!playAddr || typeof playAddr !== "object") return null;
    const list = playAddr.url_list || playAddr.urlList;
    if (Array.isArray(list)) {{
      for (const candidate of list) {{
        const url = validHttpUrl(candidate);
        if (url) return url;
      }}
    }}
    return null;
  }}

  function extractFromAweme(item) {{
    if (!item || typeof item !== "object") return null;
    const video = item.video;
    if (!video || typeof video !== "object") return null;
    let mediaUrl = pickUrlFromPlayAddr(video.play_addr || video.playAddr);
    if (!mediaUrl && Array.isArray(video.bit_rate)) {{
      for (const entry of video.bit_rate) {{
        mediaUrl = pickUrlFromPlayAddr(entry && entry.play_addr);
        if (mediaUrl) break;
      }}
    }}
    if (!mediaUrl) return null;
    const desc = typeof item.desc === "string" && item.desc.trim() ? item.desc.trim() : "";
    return {{ mediaUrl, title: desc }};
  }}

  function scanJsonObject(root, depth) {{
    if (!root || typeof root !== "object" || depth > 6) return null;
    if (root.aweme_detail) {{
      const found = extractFromAweme(root.aweme_detail);
      if (found) return found;
    }}
    if (Array.isArray(root.item_list)) {{
      for (const item of root.item_list) {{
        const found = extractFromAweme(item);
        if (found) return found;
      }}
    }}
    if (Array.isArray(root.aweme_list)) {{
      for (const item of root.aweme_list) {{
        const found = extractFromAweme(item);
        if (found) return found;
      }}
    }}
    const keys = Object.keys(root);
    for (const key of keys) {{
      if (key === "videoInfoRes" || key === "loaderData" || key === "data") {{
        const found = scanJsonObject(root[key], depth + 1);
        if (found) return found;
      }}
    }}
    return null;
  }}

  function inspectTextPayload(text) {{
    if (reported || typeof text !== "string" || text.length < 40) return;
    if (!text.includes("play_addr") && !text.includes("aweme_detail") && !text.includes("item_list")) return;
    try {{
      const parsed = JSON.parse(text);
      const found = scanJsonObject(parsed, 0);
      if (found) {{
        report({{
          status: "ok",
          title: (found.title || pageTitle()).slice(0, 200),
          mediaUrl: found.mediaUrl
        }});
      }}
    }} catch (_) {{}}
  }}

  function pageTitle() {{
    const raw = (document.title || "").trim();
    if (!raw || raw.startsWith("__ATVIDEO_BRIDGE__:")) return "";
    return raw.replace(/\s*-\s*抖音\s*$/, "").trim();
  }}

  const origFetch = window.fetch;
  if (typeof origFetch === "function") {{
    window.fetch = function(...args) {{
      return origFetch.apply(this, args).then((response) => {{
        try {{
          response.clone().text().then(inspectTextPayload).catch(() => {{}});
        }} catch (_) {{}}
        return response;
      }});
    }};
  }}

  const origSend = XMLHttpRequest.prototype.send;
  XMLHttpRequest.prototype.send = function(...args) {{
    this.addEventListener("load", () => {{
      try {{
        if (!this.responseType || this.responseType === "text") {{
          inspectTextPayload(this.responseText);
        }}
      }} catch (_) {{}}
    }});
    return origSend.apply(this, args);
  }};

  function detectAuthOrCaptcha() {{
    const href = String(location.href || "");
    if (/captcha|verify|login|passport/i.test(href)) {{
      return "抖音页面需要登录或完成验证，请点击「登录抖音」";
    }}
    if (
      document.querySelector("#captcha_container, .captcha_verify_container, [class*='secsdk-captcha']")
    ) {{
      return "抖音触发验证，请点击「登录抖音」在窗口中完成验证";
    }}
    const bodyText = (document.body && document.body.innerText) || "";
    if (/验证码|滑动拼图|请先登录|登录后查看更多/.test(bodyText) && !document.querySelector("video")) {{
      return "抖音页面需要登录或验证，请点击「登录抖音」";
    }}
    return "";
  }}

  function pollDom() {{
    if (reported) return;
    try {{
      if (window._ROUTER_DATA) {{
        const found = scanJsonObject(window._ROUTER_DATA, 0);
        if (found) {{
          report({{
            status: "ok",
            title: (found.title || pageTitle()).slice(0, 200),
            mediaUrl: found.mediaUrl
          }});
          return;
        }}
      }}
      const renderEl = document.getElementById("RENDER_DATA");
      if (renderEl && renderEl.textContent) {{
        try {{
          inspectTextPayload(decodeURIComponent(renderEl.textContent));
          if (reported) return;
        }} catch (_) {{}}
      }}
      const videos = document.querySelectorAll("video");
      for (const video of videos) {{
        const direct = validHttpUrl(video.currentSrc) || validHttpUrl(video.src);
        if (direct) {{
          report({{ status: "ok", title: pageTitle().slice(0, 200), mediaUrl: direct }});
          return;
        }}
        const sources = video.querySelectorAll("source");
        for (const source of sources) {{
          const srcUrl = validHttpUrl(source.src);
          if (srcUrl) {{
            report({{ status: "ok", title: pageTitle().slice(0, 200), mediaUrl: srcUrl }});
            return;
          }}
        }}
      }}
      const authHint = detectAuthOrCaptcha();
      if (authHint) {{
        lastAuthHint = authHint;
        if (Date.now() - startedAt >= 3500) {{
          report({{ status: "auth_required", message: lastAuthHint }});
          return;
        }}
      }}
    }} catch (_) {{}}
  }}

  setInterval(pollDom, 350);
}})();"##
    )
}

// ============================================================================
// Section 2: Security Policy, Validation & Wire DTOs
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WebviewError {
    pub(super) code: String,
    pub(super) message: String,
}

impl WebviewError {
    pub(super) fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Authenticated,
    Updated,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum WebviewExtractResult {
    Ok {
        title: String,
        #[serde(rename = "mediaUrl")]
        media_url: String,
    },
    AuthRequired {
        message: String,
    },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebviewSessionOpenRequest {
    pub partition: String,
    pub url: String,
    pub title: Option<String>,
    #[serde(default)]
    pub expected_cookies: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebviewSessionOpenResult {
    pub status: SessionStatus,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebviewExtractRequest {
    pub partition: String,
    pub url: String,
    pub profile: String,
    pub timeout_ms: Option<u64>,
}

pub(super) fn validate_app_id(raw: &str) -> Result<String, WebviewError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed.starts_with('.')
        || trimmed.ends_with('.')
        || trimmed.contains("..")
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(WebviewError::new(
            "WEBVIEW_INVALID_PARAMS",
            "插件应用标识格式无效",
        ));
    }
    Ok(trimmed.to_string())
}

pub(super) fn validate_partition(raw: &str) -> Result<WebviewPartition, WebviewError> {
    WebviewPartition::parse(raw).ok_or_else(|| {
        WebviewError::new("WEBVIEW_INVALID_PARTITION", "不支持的 WebView 会话分区")
    })
}

pub(super) fn validate_profile(raw: &str) -> Result<WebviewExtractProfile, WebviewError> {
    match raw {
        "douyin-video" => Ok(WebviewExtractProfile::DouyinVideo),
        _ => Err(WebviewError::new(
            "WEBVIEW_INVALID_PROFILE",
            "不支持的 WebView 提取配置",
        )),
    }
}

pub(super) fn validate_profile_partition(
    partition: WebviewPartition,
    profile: WebviewExtractProfile,
) -> Result<(), WebviewError> {
    if profile.allowed_partition() != partition {
        return Err(WebviewError::new(
            "WEBVIEW_PROFILE_MISMATCH",
            "提取配置与会话分区不匹配",
        ));
    }
    Ok(())
}

fn normalized_allowed_domain(url: &Url) -> Option<String> {
    match url.host()? {
        Host::Ipv4(_) | Host::Ipv6(_) => None,
        Host::Domain(domain) => {
            let lower = domain.to_ascii_lowercase();
            let trimmed = lower.trim_end_matches('.');
            if trimmed.is_empty()
                || trimmed == "localhost"
                || trimmed.ends_with(".localhost")
                || trimmed.ends_with(".local")
            {
                return None;
            }
            Some(trimmed.to_string())
        }
    }
}

pub(super) fn validate_entry_url(
    partition: WebviewPartition,
    raw_url: &str,
) -> Result<Url, WebviewError> {
    if raw_url.len() > MAX_URL_LENGTH {
        return Err(WebviewError::new(
            "WEBVIEW_INVALID_URL",
            "目标链接长度超出限制",
        ));
    }
    let url = Url::parse(raw_url)
        .map_err(|_| WebviewError::new("WEBVIEW_INVALID_URL", "目标链接格式无效"))?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return Err(WebviewError::new(
            "WEBVIEW_INVALID_URL",
            "仅支持不含凭据的 HTTPS 目标链接",
        ));
    }
    let Some(domain) = normalized_allowed_domain(&url) else {
        return Err(WebviewError::new(
            "WEBVIEW_HOST_NOT_ALLOWED",
            "目标主机不在允许的白名单范围内",
        ));
    };
    if !partition
        .entry_hosts()
        .iter()
        .any(|allowed| domain == *allowed)
    {
        return Err(WebviewError::new(
            "WEBVIEW_HOST_NOT_ALLOWED",
            "目标主机不在允许的白名单范围内",
        ));
    }
    Ok(url)
}

pub(super) fn validate_navigation_url(partition: WebviewPartition, url: &Url) -> bool {
    if url.as_str() == "about:blank" {
        return true;
    }
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let Some(domain) = normalized_allowed_domain(url) else {
        return false;
    };
    partition
        .navigation_host_suffixes()
        .iter()
        .any(|suffix| domain == *suffix || domain.ends_with(&format!(".{suffix}")))
}

pub(super) fn validate_expected_cookies(names: &[String]) -> Result<Vec<String>, WebviewError> {
    if names.len() > MAX_EXPECTED_COOKIES {
        return Err(WebviewError::new(
            "WEBVIEW_INVALID_PARAMS",
            "预期 Cookie 数量超出限制",
        ));
    }
    let mut validated = Vec::with_capacity(names.len());
    for name in names {
        if name.is_empty()
            || name.len() > MAX_COOKIE_NAME_LEN
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        {
            return Err(WebviewError::new(
                "WEBVIEW_INVALID_PARAMS",
                "预期 Cookie 名称格式无效",
            ));
        }
        validated.push(name.clone());
    }
    Ok(validated)
}

pub(super) fn sanitize_window_title(raw: Option<&str>) -> Result<String, WebviewError> {
    let Some(raw) = raw else {
        return Ok(DEFAULT_LOGIN_TITLE.to_string());
    };
    let cleaned: String = raw.chars().filter(|ch| !ch.is_control()).collect();
    let trimmed = cleaned.trim();
    if trimmed.chars().count() > MAX_TITLE_CHARS {
        return Err(WebviewError::new(
            "WEBVIEW_INVALID_PARAMS",
            "登录窗口标题长度超出限制",
        ));
    }
    if trimmed.is_empty() {
        Ok(DEFAULT_LOGIN_TITLE.to_string())
    } else {
        Ok(trimmed.to_string())
    }
}

pub(super) fn validate_media_url(raw_url: &str) -> Result<String, WebviewError> {
    if raw_url.len() > MAX_URL_LENGTH {
        return Err(WebviewError::new(
            "WEBVIEW_INVALID_MEDIA_URL",
            "视频地址超出长度限制",
        ));
    }
    let url = Url::parse(raw_url)
        .map_err(|_| WebviewError::new("WEBVIEW_INVALID_MEDIA_URL", "视频地址格式无效"))?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(WebviewError::new(
            "WEBVIEW_INVALID_MEDIA_URL",
            "仅允许不含凭据的 http/https 视频地址",
        ));
    }
    if normalized_allowed_domain(&url).is_none() {
        return Err(WebviewError::new(
            "WEBVIEW_INVALID_MEDIA_URL",
            "视频地址指向不允许的本地或 IP 主机",
        ));
    }
    Ok(url.to_string())
}

pub(super) fn clamp_timeout_ms(timeout_ms: Option<u64>) -> Duration {
    let clamped = timeout_ms
        .unwrap_or(DEFAULT_EXTRACT_TIMEOUT_MS)
        .clamp(MIN_EXTRACT_TIMEOUT_MS, MAX_EXTRACT_TIMEOUT_MS);
    Duration::from_millis(clamped)
}

fn sanitize_bridge_text(raw: &str) -> String {
    raw.chars()
        .filter(|ch| !ch.is_control())
        .take(MAX_BRIDGE_FIELD_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

pub(super) fn parse_bridge_title(nonce: &str, title: &str) -> Option<WebviewExtractResult> {
    if title.len() > MAX_BRIDGE_TITLE_BYTES {
        return None;
    }
    let prefix = format!("__ATVIDEO_BRIDGE__:{nonce}:");
    let json_text = title.strip_prefix(&prefix)?;
    let parsed: WebviewExtractResult = serde_json::from_str(json_text).ok()?;
    match parsed {
        WebviewExtractResult::Ok { title, media_url } => {
            let safe_url = validate_media_url(&media_url).ok()?;
            Some(WebviewExtractResult::Ok {
                title: sanitize_bridge_text(&title),
                media_url: safe_url,
            })
        }
        WebviewExtractResult::AuthRequired { message } => {
            let safe_msg = sanitize_bridge_text(&message);
            Some(WebviewExtractResult::AuthRequired {
                message: if safe_msg.is_empty() {
                    "页面需要登录或验证后才能提取".to_string()
                } else {
                    safe_msg
                },
            })
        }
    }
}

pub(super) fn classify_session_outcome(
    before: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
    expected_cookies: &[String],
) -> SessionStatus {
    let expected_changed = expected_cookies.iter().any(|name| {
        after
            .get(name)
            .is_some_and(|val| !val.is_empty() && before.get(name) != Some(val))
    });
    if expected_changed {
        return SessionStatus::Authenticated;
    }
    if after != before && !after.is_empty() {
        return SessionStatus::Updated;
    }
    SessionStatus::Cancelled
}

fn app_label_hash(app_id: &str) -> String {
    let digest = Sha256::digest(app_id.as_bytes());
    hex::encode(&digest[..4])
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn data_store_identifier_bytes(app_id: &str, partition: WebviewPartition) -> [u8; 16] {
    let mut hasher = Sha256::new();
    hasher.update(b"com.attson.attool.webview:");
    hasher.update(app_id.as_bytes());
    hasher.update(b":");
    hasher.update(partition.as_str().as_bytes());
    let digest = hasher.finalize();
    let mut id = [0u8; 16];
    id.copy_from_slice(&digest[..16]);
    id
}

fn build_external_window_label(kind: &str, app_id: &str, partition: WebviewPartition) -> String {
    format!(
        "{EXTERNAL_WEBVIEW_LABEL_PREFIX}{kind}-{}-{}-{}",
        app_label_hash(app_id),
        partition.as_str(),
        Uuid::new_v4().simple()
    )
}

// ============================================================================
// Section 3: Controlled External WebView Runtime & Concurrency Coordinator
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct PartitionKey {
    app_id: String,
    partition: WebviewPartition,
}

#[derive(Clone)]
struct ActiveWindow {
    label: String,
    session_id: String,
    force_closed: Arc<AtomicBool>,
}

#[derive(Default)]
struct PartitionCoordinator {
    op_lock: Arc<AsyncMutex<()>>,
    extract_epoch: AtomicU64,
    session_in_progress: AtomicBool,
    active_extract: StdMutex<Option<ActiveWindow>>,
    active_session: StdMutex<Option<ActiveWindow>>,
}

struct SessionSlotGuard {
    coordinator: Arc<PartitionCoordinator>,
}

impl Drop for SessionSlotGuard {
    fn drop(&mut self) {
        self.coordinator
            .session_in_progress
            .store(false, Ordering::Release);
    }
}

impl PartitionCoordinator {
    fn try_claim_session_slot(self: &Arc<Self>) -> Option<SessionSlotGuard> {
        if self
            .session_in_progress
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            Some(SessionSlotGuard {
                coordinator: self.clone(),
            })
        } else {
            None
        }
    }
    fn bump_extract_epoch(&self) -> u64 {
        self.extract_epoch.fetch_add(1, Ordering::AcqRel) + 1
    }

    fn current_extract_epoch(&self) -> u64 {
        self.extract_epoch.load(Ordering::Acquire)
    }

    fn take_active_extract(&self) -> Option<ActiveWindow> {
        self.active_extract
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }

    fn take_active_session(&self) -> Option<ActiveWindow> {
        self.active_session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }

    fn active_session_label(&self) -> Option<String> {
        self.active_session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .map(|record| record.label.clone())
    }

    fn take_matching_session_windows(&self, session_id: &str) -> Vec<ActiveWindow> {
        let mut taken = Vec::new();
        {
            let mut extract = self
                .active_extract
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if extract
                .as_ref()
                .is_some_and(|record| record.session_id == session_id)
            {
                if let Some(record) = extract.take() {
                    taken.push(record);
                }
            }
        }
        {
            let mut session = self
                .active_session
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if session
                .as_ref()
                .is_some_and(|record| record.session_id == session_id)
            {
                if let Some(record) = session.take() {
                    taken.push(record);
                }
            }
        }
        taken
    }
}

struct ActiveWindowGuard {
    app: AppHandle,
    coordinator: Arc<PartitionCoordinator>,
    is_session: bool,
    label: String,
}

impl Drop for ActiveWindowGuard {
    fn drop(&mut self) {
        let slot = if self.is_session {
            &self.coordinator.active_session
        } else {
            &self.coordinator.active_extract
        };
        let mut active = slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if active
            .as_ref()
            .is_some_and(|record| record.label == self.label)
        {
            *active = None;
        }
        drop(active);
        if let Some(window) = self.app.get_webview_window(&self.label) {
            let _ = window.destroy();
        }
    }
}

pub struct VideoWebviewRuntime {
    sessions_root: PathBuf,
    coordinators: StdMutex<HashMap<PartitionKey, Arc<PartitionCoordinator>>>,
}

impl VideoWebviewRuntime {
    pub fn new(sessions_root: PathBuf) -> Self {
        Self {
            sessions_root,
            coordinators: StdMutex::new(HashMap::new()),
        }
    }

    pub(super) fn app_sessions_directory(&self, app_id: &str) -> Result<PathBuf, WebviewError> {
        let valid_app = validate_app_id(app_id)?;
        Ok(self.sessions_root.join(valid_app))
    }

    pub(super) fn session_directory(
        &self,
        app_id: &str,
        partition: WebviewPartition,
    ) -> Result<PathBuf, WebviewError> {
        Ok(self.app_sessions_directory(app_id)?.join(partition.as_str()))
    }

    fn coordinator(&self, app_id: &str, partition: WebviewPartition) -> Arc<PartitionCoordinator> {
        let key = PartitionKey {
            app_id: app_id.to_string(),
            partition,
        };
        let mut map = self
            .coordinators
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        map.entry(key)
            .or_insert_with(|| Arc::new(PartitionCoordinator::default()))
            .clone()
    }

    fn force_destroy_window(app: &AppHandle, record: ActiveWindow, clear_data: bool) {
        record.force_closed.store(true, Ordering::Release);
        if let Some(window) = app.get_webview_window(&record.label) {
            #[cfg(not(target_os = "macos"))]
            if clear_data {
                let _ = window.clear_all_browsing_data();
            }
            #[cfg(target_os = "macos")]
            let _ = clear_data;
            let _ = window.destroy();
        }
    }

    pub(crate) fn close_session_windows(&self, app: &AppHandle, session_id: &str) {
        let coordinators: Vec<Arc<PartitionCoordinator>> = self
            .coordinators
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .cloned()
            .collect();
        for coordinator in coordinators {
            let matched = coordinator.take_matching_session_windows(session_id);
            if !matched.is_empty() {
                coordinator.bump_extract_epoch();
                for record in matched {
                    Self::force_destroy_window(app, record, false);
                }
            }
        }
    }

    pub(crate) fn close_app_windows(&self, app: &AppHandle, app_id: &str) {
        let coordinators: Vec<Arc<PartitionCoordinator>> = self
            .coordinators
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .filter(|(key, _)| key.app_id == app_id)
            .map(|(_, coordinator)| coordinator.clone())
            .collect();
        for coordinator in coordinators {
            coordinator.bump_extract_epoch();
            if let Some(extract) = coordinator.take_active_extract() {
                Self::force_destroy_window(app, extract, false);
            }
            if let Some(session) = coordinator.take_active_session() {
                Self::force_destroy_window(app, session, false);
            }
        }
    }

    pub(crate) fn close_all_windows(&self, app: &AppHandle) {
        let coordinators: Vec<Arc<PartitionCoordinator>> = self
            .coordinators
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .cloned()
            .collect();
        for coordinator in coordinators {
            coordinator.bump_extract_epoch();
            if let Some(extract) = coordinator.take_active_extract() {
                Self::force_destroy_window(app, extract, false);
            }
            if let Some(session) = coordinator.take_active_session() {
                Self::force_destroy_window(app, session, false);
            }
        }
    }

    pub(super) async fn remove_app_sessions(
        &self,
        app: &AppHandle,
        app_id: &str,
    ) -> Result<(), WebviewError> {
        let valid_app = validate_app_id(app_id)?;
        let app_dir = self.sessions_root.join(&valid_app);
        let coordinators: Vec<Arc<PartitionCoordinator>> = self
            .coordinators
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .filter(|(key, _)| key.app_id == valid_app)
            .map(|(_, coordinator)| coordinator.clone())
            .collect();
        for coordinator in &coordinators {
            coordinator.bump_extract_epoch();
            if let Some(extract) = coordinator.take_active_extract() {
                Self::force_destroy_window(app, extract, true);
            }
            if let Some(session) = coordinator.take_active_session() {
                Self::force_destroy_window(app, session, true);
            }
        }
        // Drain any in-flight partition operation before deleting session directories or WKWebsiteDataStore.
        let mut guards = Vec::with_capacity(coordinators.len());
        for coordinator in &coordinators {
            guards.push(coordinator.op_lock.lock().await);
        }

        #[cfg(target_os = "macos")]
        let mut store_error: Option<WebviewError> = None;
        #[cfg(target_os = "macos")]
        for &partition in WebviewPartition::ALL {
            if let Err(error) = remove_macos_data_store(app, &valid_app, partition).await {
                if store_error.is_none() {
                    store_error = Some(error);
                }
            }
        }

        let dir_to_remove = app_dir.clone();
        let remove_res = tauri::async_runtime::spawn_blocking(move || {
            remove_session_directory(&dir_to_remove)
        })
        .await
        .map_err(|error| {
            eprintln!("video webview remove_app_sessions join error: {error}");
            WebviewError::new("WEBVIEW_SESSION_CLEAR_FAILED", "清除会话目录失败")
        })?;
        drop(guards);

        #[cfg(target_os = "macos")]
        if let Some(error) = store_error {
            return Err(error);
        }
        remove_res
    }

    pub(super) async fn open_session<F>(
        &self,
        app: &AppHandle,
        app_id: &str,
        session_id: &str,
        request: WebviewSessionOpenRequest,
        reauthorize: F,
    ) -> Result<WebviewSessionOpenResult, WebviewError>
    where
        F: Fn() -> Result<(), WebviewError>,
    {
        let valid_app = validate_app_id(app_id)?;
        let partition = validate_partition(&request.partition)?;
        let entry_url = validate_entry_url(partition, &request.url)?;
        let expected_cookies = validate_expected_cookies(&request.expected_cookies)?;
        let title = sanitize_window_title(request.title.as_deref())?;

        let coordinator = self.coordinator(&valid_app, partition);
        let Some(_session_slot) = coordinator.try_claim_session_slot() else {
            if let Some(existing_label) = coordinator.active_session_label() {
                if let Some(existing) = app.get_webview_window(&existing_label) {
                    let _ = existing.unminimize();
                    let _ = existing.set_focus();
                }
            }
            return Err(WebviewError::new(
                "WEBVIEW_SESSION_ALREADY_OPEN",
                "登录窗口已打开，请在已打开的窗口中完成登录",
            ));
        };

        coordinator.bump_extract_epoch();
        if let Some(extract) = coordinator.take_active_extract() {
            Self::force_destroy_window(app, extract, false);
        }

        let _guard = coordinator.op_lock.lock().await;
        reauthorize()?;

        let session_dir = self.session_directory(&valid_app, partition)?;
        ensure_directory(&session_dir)?;

        let label = build_external_window_label("session", &valid_app, partition);
        let initial_load_done = Arc::new(AtomicBool::new(false));
        let initial_load_flag = initial_load_done.clone();

        #[allow(unused_mut)]
        let mut builder =
            WebviewWindowBuilder::new(app, &label, WebviewUrl::External(entry_url.clone()))
                .title(&title)
                .inner_size(1080.0, 760.0)
                .center()
                .visible(true)
                .data_directory(session_dir)
                .on_navigation(move |url| validate_navigation_url(partition, url))
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .on_page_load(move |_window, payload| {
                    if matches!(payload.event(), PageLoadEvent::Finished) {
                        initial_load_flag.store(true, Ordering::SeqCst);
                    }
                });
        #[cfg(target_os = "macos")]
        {
            builder = builder.data_store_identifier(data_store_identifier_bytes(&valid_app, partition));
        }

        let window = builder.build().map_err(|error| {
            eprintln!("video webview open_session build failed: {error}");
            WebviewError::new("WEBVIEW_OPEN_FAILED", "无法打开登录窗口，请重试")
        })?;

        // Register close listener BEFORE publishing active_session or awaiting any async I/O.
        let (close_tx, mut close_rx) = oneshot::channel::<()>();
        let close_tx = Arc::new(StdMutex::new(Some(close_tx)));
        let close_tx_event = close_tx.clone();
        window.on_window_event(move |event| {
            if matches!(
                event,
                WindowEvent::CloseRequested { .. } | WindowEvent::Destroyed
            ) {
                if let Some(tx) = close_tx_event
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take()
                {
                    let _ = tx.send(());
                }
            }
        });

        let force_closed = Arc::new(AtomicBool::new(false));
        *coordinator
            .active_session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(ActiveWindow {
            label: label.clone(),
            session_id: session_id.to_string(),
            force_closed: force_closed.clone(),
        });
        let _window_guard = ActiveWindowGuard {
            app: app.clone(),
            coordinator: coordinator.clone(),
            is_session: true,
            label: label.clone(),
        };

        // Re-check authorization after build so a disable/revoke during build cannot leave an orphan window.
        reauthorize()?;

        let mut before_cookies = snapshot_cookies_async(window.clone(), entry_url.clone()).await;
        let mut baseline_settled = !before_cookies.is_empty();
        let latest_cookies = Arc::new(StdMutex::new(before_cookies.clone()));

        let mut auto_authenticated = false;
        if !force_closed.load(Ordering::Acquire) && app.get_webview_window(&label).is_some() {
            loop {
                tokio::select! {
                    _ = &mut close_rx => {
                        if !force_closed.load(Ordering::Acquire) {
                            if let Ok(final_snapshot) = tokio::time::timeout(
                                Duration::from_millis(400),
                                snapshot_cookies_async(window.clone(), entry_url.clone())
                            ).await {
                                if !final_snapshot.is_empty() {
                                    *latest_cookies
                                        .lock()
                                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = final_snapshot;
                                }
                            }
                        }
                        break;
                    }
                    _ = tokio::time::sleep(COOKIE_POLL_INTERVAL) => {
                        if force_closed.load(Ordering::Acquire)
                            || app.get_webview_window(&label).is_none()
                        {
                            break;
                        }
                        let current = snapshot_cookies_async(window.clone(), entry_url.clone()).await;
                        if !baseline_settled && initial_load_done.load(Ordering::SeqCst) {
                            let already_expected = !expected_cookies.is_empty()
                                && classify_session_outcome(&before_cookies, &current, &expected_cookies)
                                    == SessionStatus::Authenticated;
                            if !already_expected {
                                before_cookies = current.clone();
                            }
                            baseline_settled = true;
                        }
                        if !current.is_empty() {
                            *latest_cookies
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner()) = current.clone();
                        }
                        if !expected_cookies.is_empty()
                            && classify_session_outcome(&before_cookies, &current, &expected_cookies)
                                == SessionStatus::Authenticated
                        {
                            auto_authenticated = true;
                            let _ = window.destroy();
                            break;
                        }
                    }
                }
            }
        }

        let status = if force_closed.load(Ordering::Acquire) {
            SessionStatus::Cancelled
        } else if auto_authenticated {
            SessionStatus::Authenticated
        } else {
            let after_cookies = latest_cookies
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            classify_session_outcome(&before_cookies, &after_cookies, &expected_cookies)
        };

        Ok(WebviewSessionOpenResult { status })
    }

    pub(super) async fn extract_media<F>(
        &self,
        app: &AppHandle,
        app_id: &str,
        session_id: &str,
        request: WebviewExtractRequest,
        reauthorize: F,
    ) -> Result<WebviewExtractResult, WebviewError>
    where
        F: Fn() -> Result<(), WebviewError>,
    {
        let valid_app = validate_app_id(app_id)?;
        let partition = validate_partition(&request.partition)?;
        let profile = validate_profile(&request.profile)?;
        validate_profile_partition(partition, profile)?;
        let entry_url = validate_entry_url(partition, &request.url)?;
        let timeout = clamp_timeout_ms(request.timeout_ms);

        let coordinator = self.coordinator(&valid_app, partition);
        let entry_epoch = coordinator.current_extract_epoch();
        let _guard = coordinator.op_lock.lock().await;

        if coordinator.current_extract_epoch() != entry_epoch {
            return Ok(WebviewExtractResult::AuthRequired {
                message: "后台提取已中止，请先完成登录或重试".to_string(),
            });
        }
        reauthorize()?;

        let session_dir = self.session_directory(&valid_app, partition)?;
        ensure_directory(&session_dir)?;

        let nonce = Uuid::new_v4().simple().to_string();
        let script = profile.build_extraction_script(&nonce);
        let label = build_external_window_label("extract", &valid_app, partition);

        let (result_tx, result_rx) = oneshot::channel::<WebviewExtractResult>();
        let result_tx = Arc::new(StdMutex::new(Some(result_tx)));
        let title_tx = result_tx.clone();
        let title_nonce = nonce.clone();

        #[allow(unused_mut)]
        let mut builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(entry_url))
            .title("AT Video Background Extractor")
            .inner_size(1280.0, 800.0)
            .visible(false)
            .data_directory(session_dir)
            .initialization_script(&script)
            .on_navigation(move |url| validate_navigation_url(partition, url))
            .on_new_window(|_, _| NewWindowResponse::Deny)
            .on_document_title_changed(move |_window, title| {
                if let Some(parsed) = parse_bridge_title(&title_nonce, &title) {
                    if let Some(tx) = title_tx
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .take()
                    {
                        let _ = tx.send(parsed);
                    }
                }
            });
        #[cfg(target_os = "macos")]
        {
            builder = builder.data_store_identifier(data_store_identifier_bytes(&valid_app, partition));
        }

        let window = builder.build().map_err(|error| {
            eprintln!("video webview extract_media build failed: {error}");
            WebviewError::new(
                "WEBVIEW_EXTRACT_INIT_FAILED",
                "无法启动后台提取窗口，请重试",
            )
        })?;

        // Register destroy listener BEFORE publishing active_extract so concurrent force_destroy cannot miss it.
        let destroy_tx = result_tx.clone();
        window.on_window_event(move |event| {
            if matches!(event, WindowEvent::Destroyed) {
                if let Some(tx) = destroy_tx
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take()
                {
                    let _ = tx.send(WebviewExtractResult::AuthRequired {
                        message: "后台提取已中止，请登录或重试".to_string(),
                    });
                }
            }
        });

        let force_closed = Arc::new(AtomicBool::new(false));
        *coordinator
            .active_extract
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(ActiveWindow {
            label: label.clone(),
            session_id: session_id.to_string(),
            force_closed: force_closed.clone(),
        });
        let _window_guard = ActiveWindowGuard {
            app: app.clone(),
            coordinator: coordinator.clone(),
            is_session: false,
            label: label.clone(),
        };

        // Re-check authorization and epoch after build to eliminate TOCTOU window.
        if coordinator.current_extract_epoch() != entry_epoch
            || force_closed.load(Ordering::Acquire)
            || app.get_webview_window(&label).is_none()
        {
            return Ok(WebviewExtractResult::AuthRequired {
                message: "后台提取已中止，请先完成登录或重试".to_string(),
            });
        }
        reauthorize()?;

        let outcome = match tokio::time::timeout(timeout, result_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => WebviewExtractResult::AuthRequired {
                message: "页面未返回视频地址，请先登录或完成验证".to_string(),
            },
            Err(_) => WebviewExtractResult::AuthRequired {
                message: "页面加载超时且未获取到视频地址，可能需要先登录或完成验证".to_string(),
            },
        };

        Ok(outcome)
    }

    pub(super) async fn clear_session<F>(
        &self,
        app: &AppHandle,
        app_id: &str,
        partition_raw: &str,
        reauthorize: F,
    ) -> Result<(), WebviewError>
    where
        F: Fn() -> Result<(), WebviewError>,
    {
        let valid_app = validate_app_id(app_id)?;
        let partition = validate_partition(partition_raw)?;
        let coordinator = self.coordinator(&valid_app, partition);
        coordinator.bump_extract_epoch();
        if let Some(extract) = coordinator.take_active_extract() {
            Self::force_destroy_window(app, extract, true);
        }
        if let Some(session) = coordinator.take_active_session() {
            Self::force_destroy_window(app, session, true);
        }

        let _guard = coordinator.op_lock.lock().await;
        reauthorize()?;

        #[cfg(target_os = "macos")]
        remove_macos_data_store(app, &valid_app, partition).await?;

        let session_dir = self.session_directory(&valid_app, partition)?;
        tauri::async_runtime::spawn_blocking(move || remove_session_directory(&session_dir))
            .await
            .map_err(|error| {
                eprintln!("video webview clear_session join error: {error}");
                WebviewError::new("WEBVIEW_SESSION_CLEAR_FAILED", "清除会话目录失败")
            })?
    }
}

#[cfg(target_os = "macos")]
async fn remove_macos_data_store(
    app: &AppHandle,
    app_id: &str,
    partition: WebviewPartition,
) -> Result<(), WebviewError> {
    let id = data_store_identifier_bytes(app_id, partition);
    if let Err(first_error) = app.remove_data_store(id).await {
        tokio::time::sleep(Duration::from_millis(150)).await;
        if let Err(second_error) = app.remove_data_store(id).await {
            eprintln!(
                "video webview remove_data_store failed (first={first_error}; retry={second_error})"
            );
            return Err(WebviewError::new(
                "WEBVIEW_SESSION_CLEAR_FAILED",
                "清除会话数据存储失败",
            ));
        }
    }
    Ok(())
}

async fn snapshot_cookies_async(window: WebviewWindow, url: Url) -> BTreeMap<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut snapshot = BTreeMap::new();
        if let Ok(cookies) = window.cookies_for_url(url) {
            for cookie in cookies {
                snapshot.insert(cookie.name().to_string(), cookie.value().to_string());
            }
        }
        snapshot
    })
    .await
    .unwrap_or_default()
}

fn ensure_directory(path: &Path) -> Result<(), WebviewError> {
    fs::create_dir_all(path).map_err(|error| {
        eprintln!("video webview ensure_directory failed: {error}");
        WebviewError::new("WEBVIEW_SESSION_IO_FAILED", "无法准备会话目录")
    })
}

fn remove_session_directory(path: &Path) -> Result<(), WebviewError> {
    if !path.exists() {
        return Ok(());
    }
    fs::remove_dir_all(path).map_err(|error| {
        eprintln!("video webview remove_session_directory failed: {error}");
        WebviewError::new("WEBVIEW_SESSION_CLEAR_FAILED", "清除会话目录失败")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_app_id_partition_profile_and_rejects_traversal() {
        assert_eq!(
            validate_app_id("com.attson.video").unwrap(),
            "com.attson.video"
        );
        for bad in [
            "",
            "../evil",
            "com..attson",
            ".hidden",
            "trailing.",
            "a/b",
            "a\\b",
            "bad id",
        ] {
            assert!(validate_app_id(bad).is_err(), "{bad}");
        }

        assert_eq!(validate_partition("douyin").unwrap(), WebviewPartition::Douyin);
        assert!(validate_partition("../douyin").is_err());
        assert!(validate_partition("unknown").is_err());

        assert_eq!(
            validate_profile("douyin-video").unwrap(),
            WebviewExtractProfile::DouyinVideo
        );
        assert!(validate_profile("custom-js").is_err());
        assert!(validate_profile_partition(
            WebviewPartition::Douyin,
            WebviewExtractProfile::DouyinVideo
        )
        .is_ok());
    }

    #[test]
    fn validates_entry_url_navigation_and_media_url_including_trailing_dot_and_ipv6() {
        assert!(validate_entry_url(
            WebviewPartition::Douyin,
            "https://www.douyin.com/video/123"
        )
        .is_ok());
        for bad_entry in [
            "http://www.douyin.com/",
            "file:///etc/passwd",
            "https://user:pass@www.douyin.com/",
            "https://127.0.0.1/",
            "https://[::1]/",
            "https://localhost./",
            "https://example.com/",
        ] {
            assert!(
                validate_entry_url(WebviewPartition::Douyin, bad_entry).is_err(),
                "{bad_entry}"
            );
        }

        for ok_nav in [
            "about:blank",
            "https://www.douyin.com/video/7710637619499093258",
            "https://sso.douyin.com/login",
            "https://verify.snssdk.com/captcha",
        ] {
            let url = Url::parse(ok_nav).unwrap();
            assert!(
                validate_navigation_url(WebviewPartition::Douyin, &url),
                "{ok_nav}"
            );
        }
        for bad_nav in [
            "file:///etc/passwd",
            "http://www.douyin.com/",
            "https://127.0.0.1:8080/",
            "https://[::1]/",
            "https://localhost./douyin.com",
            "https://evil.com/douyin.com",
            "https://douyin.com.evil.com/",
            "https://user:secret@www.douyin.com/",
        ] {
            let url = Url::parse(bad_nav).unwrap();
            assert!(
                !validate_navigation_url(WebviewPartition::Douyin, &url),
                "{bad_nav}"
            );
        }

        assert_eq!(
            validate_media_url("https://v26-web.douyinvod.com/video/test.mp4").unwrap(),
            "https://v26-web.douyinvod.com/video/test.mp4"
        );
        for bad_media in [
            "blob:https://www.douyin.com/123",
            "javascript:alert(1)",
            "file:///tmp/a.mp4",
            "data:video/mp4;base64,AAAA",
            "https://127.0.0.1/video.mp4",
            "https://[::1]/video.mp4",
            "https://localhost./video.mp4",
            "https://demo.local/video.mp4",
            "https://user:pass@v26-web.douyinvod.com/a.mp4",
        ] {
            assert!(validate_media_url(bad_media).is_err(), "{bad_media}");
        }
    }

    #[test]
    fn parses_bridge_title_with_nonce_size_cap_and_control_char_sanitization() {
        let valid = r#"__ATVIDEO_BRIDGE__:abc123:{"status":"ok","title":"  测试标题\u0007\n ","mediaUrl":"https://v26-web.douyinvod.com/a.mp4"}"#;
        assert_eq!(
            parse_bridge_title("abc123", valid),
            Some(WebviewExtractResult::Ok {
                title: "测试标题".to_string(),
                media_url: "https://v26-web.douyinvod.com/a.mp4".to_string(),
            })
        );
        assert_eq!(parse_bridge_title("wrong-nonce", valid), None);

        let oversized = format!(
            "__ATVIDEO_BRIDGE__:abc123:{{\"status\":\"auth_required\",\"message\":\"{}\"}}",
            "a".repeat(MAX_BRIDGE_TITLE_BYTES + 16)
        );
        assert_eq!(parse_bridge_title("abc123", &oversized), None);

        let bad_media = r#"__ATVIDEO_BRIDGE__:abc123:{"status":"ok","title":"t","mediaUrl":"javascript:alert(1)"}"#;
        assert_eq!(parse_bridge_title("abc123", bad_media), None);

        // Title char-count validation supports Chinese characters up to 120 chars.
        let chinese_120 = "抖".repeat(120);
        assert_eq!(sanitize_window_title(Some(&chinese_120)).unwrap(), chinese_120);
        let chinese_121 = "抖".repeat(121);
        assert!(sanitize_window_title(Some(&chinese_121)).is_err());
    }

    #[test]
    fn douyin_script_guards_top_frame_and_filters_hevc_probe_videos() {
        let script = WebviewExtractProfile::DouyinVideo.build_extraction_script("nonce-test");
        assert!(script.contains("if (window !== window.top) return;"));
        assert!(script.contains("douyinstatic.com"));
        assert!(script.contains("uuu_265"));
        assert!(script.contains("uuu_264"));
    }

    #[test]
    fn classifies_session_outcomes_clamps_timeouts_and_builds_safe_labels() {
        let before = BTreeMap::from([("ttwid".to_string(), "1".to_string())]);
        let after_auth = BTreeMap::from([
            ("ttwid".to_string(), "1".to_string()),
            ("sessionid".to_string(), "xyz".to_string()),
        ]);
        let after_updated = BTreeMap::from([("ttwid".to_string(), "2".to_string())]);
        let expected = vec!["sessionid".to_string(), "sessionid_ss".to_string()];

        assert_eq!(
            classify_session_outcome(&before, &after_auth, &expected),
            SessionStatus::Authenticated
        );
        assert_eq!(
            classify_session_outcome(&before, &after_updated, &expected),
            SessionStatus::Updated
        );
        assert_eq!(
            classify_session_outcome(&before, &before, &expected),
            SessionStatus::Cancelled
        );

        assert_eq!(clamp_timeout_ms(None), Duration::from_millis(20_000));
        assert_eq!(clamp_timeout_ms(Some(100)), Duration::from_millis(5_000));
        assert_eq!(clamp_timeout_ms(Some(99_000)), Duration::from_millis(30_000));

        let label = build_external_window_label("session", "com.attson.video", WebviewPartition::Douyin);
        assert!(label.starts_with(EXTERNAL_WEBVIEW_LABEL_PREFIX));
        assert!(!label.contains('.'));
        assert_ne!(
            data_store_identifier_bytes("com.attson.video", WebviewPartition::Douyin),
            data_store_identifier_bytes("com.attson.other", WebviewPartition::Douyin)
        );
    }

    #[test]
    fn session_directory_is_isolated_per_app_and_cleared_cleanly() {
        let root = std::env::temp_dir().join(format!("attool-wv-test-{}", Uuid::new_v4()));
        let runtime = VideoWebviewRuntime::new(root.clone());
        let video_dir = runtime
            .session_directory("com.attson.video", WebviewPartition::Douyin)
            .unwrap();
        let other_dir = runtime
            .session_directory("com.attson.other", WebviewPartition::Douyin)
            .unwrap();
        assert_ne!(video_dir, other_dir);
        assert_eq!(video_dir, root.join("com.attson.video").join("douyin"));

        ensure_directory(&video_dir).unwrap();
        ensure_directory(&other_dir).unwrap();
        fs::write(video_dir.join("cookies.sqlite"), b"v").unwrap();
        fs::write(other_dir.join("cookies.sqlite"), b"o").unwrap();

        remove_session_directory(&video_dir).unwrap();
        assert!(!video_dir.exists());
        assert!(other_dir.exists());
        remove_session_directory(&video_dir).unwrap();

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn coordinator_epoch_cancels_queued_extracts_without_starvation() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();

        rt.block_on(async {
            let root = std::env::temp_dir().join(format!("attool-wv-conc-{}", Uuid::new_v4()));
            let runtime = Arc::new(VideoWebviewRuntime::new(root));
            let coordinator = runtime.coordinator("com.attson.video", WebviewPartition::Douyin);

            // Simulate an active extraction holding op_lock.
            let initial_guard = coordinator.op_lock.clone().lock_owned().await;

            // Spawn 3 queued extract tasks that record epoch 0 before blocking on op_lock.
            let (ready_tx, mut ready_rx) = tokio::sync::mpsc::channel(3);
            let mut queued = Vec::new();
            for _ in 0..3 {
                let coord = coordinator.clone();
                let ready_tx = ready_tx.clone();
                queued.push(tokio::spawn(async move {
                    let entry_epoch = coord.current_extract_epoch();
                    ready_tx.send(()).await.unwrap();
                    let _g = coord.op_lock.lock().await;
                    coord.current_extract_epoch() != entry_epoch
                }));
            }
            for _ in 0..3 {
                ready_rx.recv().await.unwrap();
            }

            // User clicks Login or Clear -> bumps extract_epoch before releasing initial guard.
            let bumped = coordinator.bump_extract_epoch();
            assert_eq!(bumped, 1);
            drop(initial_guard);

            for handle in queued {
                let cancelled = handle.await.unwrap();
                assert!(cancelled, "queued extract must observe bumped epoch and bail out immediately");
            }
        });
    }

    #[test]
    fn session_slot_guard_deduplicates_concurrent_open_and_resets_on_drop() {
        let root = std::env::temp_dir().join(format!("attool-wv-slot-{}", Uuid::new_v4()));
        let runtime = VideoWebviewRuntime::new(root);
        let coordinator = runtime.coordinator("com.attson.video", WebviewPartition::Douyin);

        assert!(WebviewPartition::ALL.contains(&WebviewPartition::Douyin));
        let first = coordinator.try_claim_session_slot();
        assert!(first.is_some());
        assert!(coordinator.try_claim_session_slot().is_none());
        drop(first);
        assert!(coordinator.try_claim_session_slot().is_some());
    }
}
