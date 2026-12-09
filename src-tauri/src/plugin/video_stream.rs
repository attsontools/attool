use std::{
    collections::HashMap,
    io::{self, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};

use reqwest::{
    header::{CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, LOCATION},
    Method, StatusCode,
};
use serde::Serialize;
use tokio::sync::Semaphore;
use url::Url;
use uuid::Uuid;

pub(super) const STREAM_NAMESPACE: &str = "__host_streams/";

const MAX_URL_LENGTH: usize = 8192;
const MAX_REDIRECTS: usize = 5;
const MAX_STREAMS_PER_SESSION: usize = 32;
const STREAM_TTL: Duration = Duration::from_secs(30 * 60);
const MAX_CONCURRENT_STREAMS: usize = 16;
const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const UPSTREAM_READ_TIMEOUT: Duration = Duration::from_secs(60);

const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 \
    (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct VideoStreamError {
    pub code: String,
    pub message: String,
}

impl VideoStreamError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewStreamHandle {
    pub stream_id: String,
    pub stream_url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamPolicy {
    PublicHttpsOnly,
    #[cfg(test)]
    AllowLoopbackForTests,
}

#[derive(Debug, Clone)]
pub(super) struct VerifiedPreviewStream {
    url: Url,
    platform: Option<String>,
    policy: StreamPolicy,
}

impl VerifiedPreviewStream {
    pub(super) fn validate(
        raw_url: &str,
        platform: Option<String>,
    ) -> Result<Self, VideoStreamError> {
        Self::validate_with_policy(raw_url, platform, StreamPolicy::PublicHttpsOnly)
    }

    #[cfg(test)]
    pub(super) fn validate_loopback_for_tests(
        raw_url: &str,
        platform: Option<String>,
    ) -> Result<Self, VideoStreamError> {
        Self::validate_with_policy(raw_url, platform, StreamPolicy::AllowLoopbackForTests)
    }

    fn validate_with_policy(
        raw_url: &str,
        platform: Option<String>,
        policy: StreamPolicy,
    ) -> Result<Self, VideoStreamError> {
        let url = validate_stream_url(raw_url, policy)?;
        Ok(Self {
            url,
            platform,
            policy,
        })
    }
}

#[derive(Clone)]
struct RegisteredStream {
    verified: VerifiedPreviewStream,
    created_at: Instant,
    seq: u64,
    revoked: Arc<AtomicBool>,
}

pub(super) struct SessionStreamRegistry {
    entries: HashMap<String, RegisteredStream>,
    max_streams: usize,
    ttl: Duration,
    next_seq: u64,
}

impl Default for SessionStreamRegistry {
    fn default() -> Self {
        Self::new(MAX_STREAMS_PER_SESSION, STREAM_TTL)
    }
}

impl SessionStreamRegistry {
    fn new(max_streams: usize, ttl: Duration) -> Self {
        Self {
            entries: HashMap::new(),
            max_streams: max_streams.max(1),
            ttl,
            next_seq: 0,
        }
    }

    fn prune_expired(&mut self, now: Instant) {
        self.entries.retain(|_, entry| {
            let alive = now.saturating_duration_since(entry.created_at) < self.ttl
                && !entry.revoked.load(Ordering::Acquire);
            if !alive {
                entry.revoked.store(true, Ordering::Release);
            }
            alive
        });
    }

    pub(super) fn register(&mut self, verified: VerifiedPreviewStream) -> String {
        let now = Instant::now();
        self.prune_expired(now);
        while self.entries.len() >= self.max_streams {
            if let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| (entry.created_at, entry.seq))
                .map(|(key, _)| key.clone())
            {
                if let Some(evicted) = self.entries.remove(&oldest_key) {
                    evicted.revoked.store(true, Ordering::Release);
                }
            } else {
                break;
            }
        }
        let token = Uuid::new_v4().to_string();
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        self.entries.insert(
            token.clone(),
            RegisteredStream {
                verified,
                created_at: now,
                seq,
                revoked: Arc::new(AtomicBool::new(false)),
            },
        );
        token
    }

    fn get(&mut self, token: &str) -> Option<RegisteredStream> {
        let now = Instant::now();
        self.prune_expired(now);
        self.entries.get(token).cloned()
    }

    pub(super) fn release(&mut self, token: &str) {
        if let Some(removed) = self.entries.remove(token.trim()) {
            removed.revoked.store(true, Ordering::Release);
        }
    }

    pub(super) fn clear(&mut self) {
        for (_, entry) in self.entries.drain() {
            entry.revoked.store(true, Ordering::Release);
        }
    }
}

pub(super) type SessionStreamMap = Arc<Mutex<SessionStreamRegistry>>;

pub(super) fn clear_streams(streams: &SessionStreamMap) {
    if let Ok(mut guard) = streams.lock() {
        guard.clear();
    }
}

fn stream_runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("attool-video-stream")
            .build()
            .expect("video stream tokio runtime")
    })
}

fn stream_semaphore() -> &'static Arc<Semaphore> {
    static SEM: OnceLock<Arc<Semaphore>> = OnceLock::new();
    SEM.get_or_init(|| Arc::new(Semaphore::new(MAX_CONCURRENT_STREAMS)))
}

pub(super) fn serve_session_stream(
    socket: &mut TcpStream,
    session_origin: &str,
    method: &str,
    range_header: Option<&str>,
    streams: &SessionStreamMap,
    token: &str,
    session_accepting: &AtomicBool,
) -> io::Result<()> {
    serve_session_stream_with_semaphore(
        socket,
        session_origin,
        method,
        range_header,
        streams,
        token,
        session_accepting,
        stream_semaphore(),
    )
}

#[allow(clippy::too_many_arguments)]
fn serve_session_stream_with_semaphore(
    socket: &mut TcpStream,
    session_origin: &str,
    method: &str,
    range_header: Option<&str>,
    streams: &SessionStreamMap,
    token: &str,
    session_accepting: &AtomicBool,
    semaphore: &Arc<Semaphore>,
) -> io::Result<()> {
    if !session_accepting.load(Ordering::Acquire) {
        return write_stream_error(
            socket,
            method,
            410,
            "Gone",
            "HOST_STREAM_REVOKED",
            None,
        );
    }

    let req_method = match method {
        "GET" => Method::GET,
        "HEAD" => Method::HEAD,
        _ => {
            return write_stream_error(
                socket,
                method,
                405,
                "Method Not Allowed",
                "HOST_STREAM_METHOD_NOT_ALLOWED",
                Some("Allow: GET, HEAD\r\n"),
            )
        }
    };

    if token.is_empty() || token.contains('/') || Uuid::parse_str(token).is_err() {
        return write_stream_error(
            socket,
            method,
            404,
            "Not Found",
            "HOST_STREAM_NOT_FOUND",
            None,
        );
    }

    let validated_range = match range_header {
        Some(raw) => match validate_single_range(raw) {
            Some(valid) => Some(valid),
            None => {
                return write_stream_error(
                    socket,
                    method,
                    400,
                    "Bad Request",
                    "HOST_STREAM_RANGE_INVALID",
                    None,
                )
            }
        },
        None => None,
    };

    let entry = streams
        .lock()
        .ok()
        .and_then(|mut guard| guard.get(token));
    let Some(entry) = entry else {
        return write_stream_error(
            socket,
            method,
            404,
            "Not Found",
            "HOST_STREAM_NOT_FOUND",
            None,
        );
    };

    let Ok(_permit) = semaphore.clone().try_acquire_owned() else {
        return write_stream_error(
            socket,
            method,
            503,
            "Service Unavailable",
            "HOST_STREAM_BUSY",
            None,
        );
    };

    stream_runtime().block_on(async move {
        let mut upstream = match fetch_with_validated_redirects(
            &entry.verified,
            req_method.clone(),
            validated_range.as_deref(),
        )
        .await
        {
            Ok(resp) => resp,
            Err(_) => {
                return write_stream_error(
                    socket,
                    method,
                    502,
                    "Bad Gateway",
                    "HOST_STREAM_UPSTREAM_FAILED",
                    None,
                )
            }
        };

        if entry.revoked.load(Ordering::Acquire) || !session_accepting.load(Ordering::Acquire) {
            return write_stream_error(
                socket,
                method,
                410,
                "Gone",
                "HOST_STREAM_REVOKED",
                None,
            );
        }

        let status = upstream.status();
        if status == StatusCode::RANGE_NOT_SATISFIABLE {
            let extra = upstream
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(sanitize_content_range)
                .map(|cr| format!("Content-Range: {cr}\r\nAccept-Ranges: bytes\r\n"));
            return write_stream_error(
                socket,
                method,
                416,
                "Range Not Satisfiable",
                "HOST_STREAM_RANGE_NOT_SATISFIABLE",
                extra.as_deref(),
            );
        }

        if status != StatusCode::OK && status != StatusCode::PARTIAL_CONTENT {
            return write_stream_error(
                socket,
                method,
                502,
                "Bad Gateway",
                "HOST_STREAM_UPSTREAM_STATUS",
                None,
            );
        }

        let raw_content_type = upstream
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok());
        let Some(safe_content_type) = resolve_safe_media_content_type(raw_content_type) else {
            return write_stream_error(
                socket,
                method,
                502,
                "Bad Gateway",
                "HOST_STREAM_UNSAFE_MIME",
                None,
            );
        };

        let content_range = if status == StatusCode::PARTIAL_CONTENT {
            upstream
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(sanitize_content_range)
        } else {
            None
        };

        let content_length = upstream
            .headers()
            .get(CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok());

        let use_chunked = req_method == Method::GET && content_length.is_none();
        let reason = status.canonical_reason().unwrap_or("OK");
        let mut header_block = format!(
            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nAccept-Ranges: bytes\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nCross-Origin-Resource-Policy: same-origin\r\nAccess-Control-Allow-Origin: {}\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'\r\nConnection: close\r\n",
            status.as_u16(),
            reason,
            safe_content_type,
            session_origin
        );
        if let Some(cr) = content_range {
            header_block.push_str(&format!("Content-Range: {cr}\r\n"));
        }
        if let Some(len) = content_length {
            header_block.push_str(&format!("Content-Length: {len}\r\n"));
        } else if use_chunked {
            header_block.push_str("Transfer-Encoding: chunked\r\n");
        }
        header_block.push_str("\r\n");

        socket.write_all(header_block.as_bytes())?;
        if req_method == Method::HEAD {
            return socket.flush();
        }

        loop {
            if entry.revoked.load(Ordering::Acquire) || !session_accepting.load(Ordering::Acquire)
            {
                return Ok(());
            }
            match upstream.chunk().await {
                Ok(Some(chunk)) => {
                    if entry.revoked.load(Ordering::Acquire)
                        || !session_accepting.load(Ordering::Acquire)
                    {
                        return Ok(());
                    }
                    if chunk.is_empty() {
                        continue;
                    }
                    if use_chunked {
                        let prefix = format!("{:x}\r\n", chunk.len());
                        socket.write_all(prefix.as_bytes())?;
                        socket.write_all(&chunk)?;
                        socket.write_all(b"\r\n")?;
                    } else {
                        socket.write_all(&chunk)?;
                    }
                }
                Ok(None) => break,
                Err(_) => return Ok(()),
            }
        }

        if use_chunked {
            socket.write_all(b"0\r\n\r\n")?;
        }
        socket.flush()
    })
}

async fn fetch_with_validated_redirects(
    verified: &VerifiedPreviewStream,
    method: Method,
    range: Option<&str>,
) -> Result<reqwest::Response, VideoStreamError> {
    let mut current_url = validate_stream_url(verified.url.as_str(), verified.policy)?;
    let referer = platform_referer(verified.platform.as_deref());

    for hop in 0..=MAX_REDIRECTS {
        let port = current_url
            .port_or_known_default()
            .ok_or_else(|| VideoStreamError::new("PREVIEW_INVALID_URL", "地址缺少端口"))?;

        let mut builder = reqwest::Client::builder()
            .user_agent(DEFAULT_USER_AGENT)
            .connect_timeout(UPSTREAM_CONNECT_TIMEOUT)
            .read_timeout(UPSTREAM_READ_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .no_gzip();

        match current_url.host() {
            Some(url::Host::Domain(domain)) => {
                let addrs = resolve_and_validate_addrs(domain, port, verified.policy).await?;
                builder = builder.resolve_to_addrs(domain, &addrs);
            }
            Some(url::Host::Ipv4(ip)) => {
                if verified.policy == StreamPolicy::PublicHttpsOnly
                    && is_disallowed_ip(IpAddr::V4(ip))
                {
                    return Err(VideoStreamError::new(
                        "PREVIEW_TARGET_DENIED",
                        "不允许访问私有、环回或元数据 IP 地址",
                    ));
                }
            }
            Some(url::Host::Ipv6(ip)) => {
                if verified.policy == StreamPolicy::PublicHttpsOnly
                    && is_disallowed_ip(IpAddr::V6(ip))
                {
                    return Err(VideoStreamError::new(
                        "PREVIEW_TARGET_DENIED",
                        "不允许访问私有、环回或元数据 IP 地址",
                    ));
                }
            }
            None => {
                return Err(VideoStreamError::new(
                    "PREVIEW_INVALID_URL",
                    "地址缺少主机名",
                ))
            }
        }

        let client = builder.build().map_err(|error| {
            VideoStreamError::new("PREVIEW_CLIENT_ERROR", format!("构造预览客户端失败：{error}"))
        })?;

        let mut req = client
            .request(method.clone(), current_url.clone())
            .header("Accept", "*/*")
            .header("Accept-Language", "zh-CN,zh;q=0.9")
            .header("Accept-Encoding", "identity");
        if let Some(ref_url) = referer {
            req = req.header("Referer", ref_url);
        }
        if let Some(range_val) = range {
            req = req.header("Range", range_val);
        }

        let resp = req.send().await.map_err(|error| {
            VideoStreamError::new("PREVIEW_NETWORK_FAILED", format!("预览请求失败：{error}"))
        })?;

        if resp.status().is_redirection() {
            if hop == MAX_REDIRECTS {
                return Err(VideoStreamError::new(
                    "PREVIEW_TOO_MANY_REDIRECTS",
                    "预览跳转次数过多",
                ));
            }
            let location = resp
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| {
                    VideoStreamError::new("PREVIEW_INVALID_REDIRECT", "跳转缺少目标地址")
                })?;
            let next_url = current_url.join(location).map_err(|_| {
                VideoStreamError::new("PREVIEW_INVALID_REDIRECT", "跳转目标地址无效")
            })?;
            current_url = validate_stream_url(next_url.as_str(), verified.policy)?;
            continue;
        }

        return Ok(resp);
    }

    Err(VideoStreamError::new(
        "PREVIEW_NETWORK_FAILED",
        "未收到有效预览响应",
    ))
}

fn platform_referer(platform: Option<&str>) -> Option<&'static str> {
    match platform {
        Some("douyin") => Some("https://www.douyin.com/"),
        Some("bilibili") => Some("https://www.bilibili.com/"),
        Some("xhs") => Some("https://www.xiaohongshu.com/"),
        _ => None,
    }
}

fn validate_stream_url(raw: &str, policy: StreamPolicy) -> Result<Url, VideoStreamError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_URL_LENGTH {
        return Err(VideoStreamError::new(
            "PREVIEW_INVALID_URL",
            "预览地址为空或长度超限",
        ));
    }
    let url = Url::parse(trimmed)
        .map_err(|_| VideoStreamError::new("PREVIEW_INVALID_URL", "预览地址格式无效"))?;
    let scheme_ok = match policy {
        StreamPolicy::PublicHttpsOnly => url.scheme() == "https",
        #[cfg(test)]
        StreamPolicy::AllowLoopbackForTests => matches!(url.scheme(), "http" | "https"),
    };
    if !scheme_ok || !url.username().is_empty() || url.password().is_some() {
        return Err(VideoStreamError::new(
            "PREVIEW_INVALID_URL",
            "仅支持不含凭据的 https 预览地址",
        ));
    }
    let host = url
        .host_str()
        .ok_or_else(|| VideoStreamError::new("PREVIEW_INVALID_URL", "预览地址缺少主机名"))?;

    if policy == StreamPolicy::PublicHttpsOnly {
        let lower = host.to_ascii_lowercase();
        let trimmed_dot = lower.trim_end_matches('.');
        if trimmed_dot == "localhost"
            || trimmed_dot.ends_with(".localhost")
            || trimmed_dot.ends_with(".local")
        {
            return Err(VideoStreamError::new(
                "PREVIEW_TARGET_DENIED",
                "不允许预览本地主机地址",
            ));
        }
        let unbracketed = lower.trim_start_matches('[').trim_end_matches(']');
        if let Ok(ip) = unbracketed.parse::<IpAddr>() {
            if is_disallowed_ip(ip) {
                return Err(VideoStreamError::new(
                    "PREVIEW_TARGET_DENIED",
                    "不允许预览私有、环回或元数据 IP 地址",
                ));
            }
        }
    }

    Ok(url)
}

async fn resolve_and_validate_addrs(
    host: &str,
    port: u16,
    policy: StreamPolicy,
) -> Result<Vec<SocketAddr>, VideoStreamError> {
    let resolved: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|error| {
            VideoStreamError::new("PREVIEW_DNS_FAILED", format!("预览域名解析失败：{error}"))
        })?
        .collect();
    if resolved.is_empty() {
        return Err(VideoStreamError::new(
            "PREVIEW_DNS_FAILED",
            "预览域名解析未返回可用地址",
        ));
    }
    if policy == StreamPolicy::PublicHttpsOnly {
        for addr in &resolved {
            if is_disallowed_ip(addr.ip()) {
                return Err(VideoStreamError::new(
                    "PREVIEW_TARGET_DENIED",
                    "预览地址解析到受限的本地或私有网络地址",
                ));
            }
        }
    }
    Ok(resolved)
}

fn is_disallowed_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_disallowed_ipv4(v4),
        IpAddr::V6(v6) => is_disallowed_ipv6(v6),
    }
}

fn is_disallowed_ipv4(v4: Ipv4Addr) -> bool {
    let [a, b, _, _] = v4.octets();
    v4.is_private()
        || v4.is_loopback()
        || v4.is_link_local()
        || v4.is_broadcast()
        || v4.is_documentation()
        || v4.is_unspecified()
        || v4.is_multicast()
        || a == 0
        || (a == 100 && (64..=127).contains(&b))
        || (a == 198 && (b == 18 || b == 19))
        || a >= 240
}

fn is_disallowed_ipv6(v6: Ipv6Addr) -> bool {
    if let Some(mapped) = v6.to_ipv4_mapped() {
        return is_disallowed_ipv4(mapped);
    }
    let seg0 = v6.segments()[0];
    v6.is_loopback()
        || v6.is_unspecified()
        || v6.is_multicast()
        || (seg0 & 0xfe00) == 0xfc00
        || (seg0 & 0xffc0) == 0xfe80
}

fn validate_single_range(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let spec = trimmed.strip_prefix("bytes=")?;
    if spec.is_empty()
        || spec.contains(',')
        || spec
            .bytes()
            .any(|b| b == b'\r' || b == b'\n' || b.is_ascii_whitespace())
    {
        return None;
    }
    let (start_str, end_str) = spec.split_once('-')?;
    match (start_str.is_empty(), end_str.is_empty()) {
        (true, true) => None,
        (false, true) => {
            if !start_str.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            start_str.parse::<u64>().ok()?;
            Some(format!("bytes={start_str}-"))
        }
        (true, false) => {
            if !end_str.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let suffix = end_str.parse::<u64>().ok()?;
            if suffix == 0 {
                return None;
            }
            Some(format!("bytes=-{end_str}"))
        }
        (false, false) => {
            if !start_str.bytes().all(|b| b.is_ascii_digit())
                || !end_str.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            let start = start_str.parse::<u64>().ok()?;
            let end = end_str.parse::<u64>().ok()?;
            if start > end {
                return None;
            }
            Some(format!("bytes={start_str}-{end_str}"))
        }
    }
}

fn resolve_safe_media_content_type(raw: Option<&str>) -> Option<String> {
    let Some(raw) = raw else {
        return Some("video/mp4".to_string());
    };
    let essence = raw
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if essence.is_empty() {
        return Some("video/mp4".to_string());
    }
    if !essence
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'.' | b'+' | b'_'))
    {
        return None;
    }
    if essence.starts_with("video/")
        || essence.starts_with("audio/")
        || essence == "application/octet-stream"
        || essence == "binary/octet-stream"
    {
        Some(essence)
    } else {
        None
    }
}

fn sanitize_content_range(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || !trimmed.starts_with("bytes ")
        || trimmed.bytes().any(|b| !b.is_ascii_graphic() && b != b' ')
    {
        return None;
    }
    Some(trimmed.to_string())
}

fn write_stream_error(
    socket: &mut TcpStream,
    method: &str,
    status: u16,
    reason: &str,
    code: &str,
    extra_headers: Option<&str>,
) -> io::Result<()> {
    let extra = extra_headers.unwrap_or_default();
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\n{extra}Content-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nContent-Security-Policy: default-src 'none'\r\nConnection: close\r\n\r\n",
        code.len()
    );
    socket.write_all(header.as_bytes())?;
    if method == "GET" {
        socket.write_all(code.as_bytes())?;
    }
    socket.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::net::TcpListener;

    #[test]
    fn rejects_non_https_credentials_localhost_and_private_or_metadata_targets() {
        assert!(
            VerifiedPreviewStream::validate("https://v95-aw-web.douyinvod.com/clip.mp4", Some("douyin".into()))
                .is_ok()
        );
        for bad in [
            "http://v95-aw-web.douyinvod.com/clip.mp4",
            "file:///etc/passwd",
            "https://user:pass@v95-aw-web.douyinvod.com/clip.mp4",
            "https://localhost/clip.mp4",
            "https://localhost./clip.mp4",
            "https://demo.local/clip.mp4",
            "https://127.0.0.1/clip.mp4",
            "https://169.254.169.254/latest/meta-data/",
            "https://10.0.0.1/internal.mp4",
            "https://[::1]/loopback.mp4",
        ] {
            let err = VerifiedPreviewStream::validate(bad, Some("douyin".into())).unwrap_err();
            assert!(
                matches!(err.code.as_str(), "PREVIEW_INVALID_URL" | "PREVIEW_TARGET_DENIED"),
                "unexpected error for {bad}: {err:?}"
            );
        }
    }

    #[test]
    fn streams_range_206_head_referer_chunked_and_blocks_html_or_revoked() {
        let upstream_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let upstream_addr = upstream_listener.local_addr().unwrap();
        let payload = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";

        let upstream_thread = std::thread::spawn(move || {
            for _ in 0..4 {
                let (mut conn, _) = upstream_listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = conn.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                let lower = req.to_ascii_lowercase();
                if req.starts_with("GET /redirect ") {
                    assert!(lower.contains("referer: https://www.douyin.com/"));
                    let resp = format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://{upstream_addr}/video\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    conn.write_all(resp.as_bytes()).unwrap();
                } else if req.starts_with("GET /video ") {
                    assert!(lower.contains("range: bytes=4-15"));
                    let slice = &payload[4..=15];
                    let resp = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nContent-Range: bytes 4-15/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        payload.len(),
                        slice.len()
                    );
                    conn.write_all(resp.as_bytes()).unwrap();
                    conn.write_all(slice).unwrap();
                } else if req.starts_with("HEAD /bili ") {
                    assert!(lower.contains("referer: https://www.bilibili.com/"));
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        payload.len()
                    );
                    conn.write_all(resp.as_bytes()).unwrap();
                } else if req.starts_with("GET /html ") {
                    let body = b"<html>evil</html>";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    conn.write_all(resp.as_bytes()).unwrap();
                    conn.write_all(body).unwrap();
                }
            }
        });

        let streams: SessionStreamMap = Arc::new(Mutex::new(SessionStreamRegistry::default()));
        let accepting = AtomicBool::new(true);
        let origin = "http://127.0.0.1:45555";

        let call_serve = |method: &str, range: Option<&str>, token: &str, sem: &Arc<Semaphore>| -> String {
            let pair_listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let pair_addr = pair_listener.local_addr().unwrap();
            let mut client = TcpStream::connect(pair_addr).unwrap();
            let (mut server, _) = pair_listener.accept().unwrap();
            serve_session_stream_with_semaphore(
                &mut server,
                origin,
                method,
                range,
                &streams,
                token,
                &accepting,
                sem,
            )
            .unwrap();
            drop(server);
            let mut out = Vec::new();
            client.read_to_end(&mut out).unwrap();
            String::from_utf8_lossy(&out).into_owned()
        };

        let sem = Arc::new(Semaphore::new(4));

        // 1. Redirect + Douyin Referer + Range 206
        let v_token = streams.lock().unwrap().register(
            VerifiedPreviewStream::validate_with_policy(
                &format!("http://{upstream_addr}/redirect"),
                Some("douyin".into()),
                StreamPolicy::AllowLoopbackForTests,
            )
            .unwrap(),
        );
        let resp_206 = call_serve("GET", Some("bytes=4-15"), &v_token, &sem);
        assert!(resp_206.starts_with("HTTP/1.1 206 Partial Content\r\n"), "{resp_206}");
        assert!(resp_206.contains("Content-Type: video/mp4\r\n"), "{resp_206}");
        assert!(resp_206.contains("Accept-Ranges: bytes\r\n"), "{resp_206}");
        assert!(resp_206.ends_with("456789ABCDEF"), "{resp_206}");

        // 2. HEAD + Bilibili Referer
        let b_token = streams.lock().unwrap().register(
            VerifiedPreviewStream::validate_with_policy(
                &format!("http://{upstream_addr}/bili"),
                Some("bilibili".into()),
                StreamPolicy::AllowLoopbackForTests,
            )
            .unwrap(),
        );
        let resp_head = call_serve("HEAD", None, &b_token, &sem);
        assert!(resp_head.starts_with("HTTP/1.1 200 OK\r\n"), "{resp_head}");
        assert!(resp_head.ends_with("\r\n\r\n"), "{resp_head}");

        // 3. Unsafe text/html -> 502
        let html_token = streams.lock().unwrap().register(
            VerifiedPreviewStream::validate_with_policy(
                &format!("http://{upstream_addr}/html"),
                None,
                StreamPolicy::AllowLoopbackForTests,
            )
            .unwrap(),
        );
        let resp_html = call_serve("GET", None, &html_token, &sem);
        assert!(resp_html.starts_with("HTTP/1.1 502 Bad Gateway\r\n"), "{resp_html}");

        // 4. Malformed Range -> 400
        let resp_bad_range = call_serve("GET", Some("bytes=0-1,2-3"), &v_token, &sem);
        assert!(resp_bad_range.starts_with("HTTP/1.1 400 Bad Request\r\n"), "{resp_bad_range}");

        // 5. Saturated semaphore -> 503
        let zero_sem = Arc::new(Semaphore::new(0));
        let resp_503 = call_serve("GET", None, &v_token, &zero_sem);
        assert!(resp_503.starts_with("HTTP/1.1 503 Service Unavailable\r\n"), "{resp_503}");

        // 6. Release -> 404
        streams.lock().unwrap().release(&v_token);
        let resp_404 = call_serve("GET", None, &v_token, &sem);
        assert!(resp_404.starts_with("HTTP/1.1 404 Not Found\r\n"), "{resp_404}");

        // 7. Session revoked -> 410
        accepting.store(false, Ordering::Release);
        let resp_410 = call_serve("GET", None, &b_token, &sem);
        assert!(resp_410.starts_with("HTTP/1.1 410 Gone\r\n"), "{resp_410}");

        upstream_thread.join().unwrap();
    }

    #[test]
    fn streams_chunked_upstream_and_blocks_disallowed_or_excessive_redirects() {
        let upstream_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let upstream_addr = upstream_listener.local_addr().unwrap();

        let upstream_thread = std::thread::spawn(move || {
            // 1 chunked + 1 disallowed file:// redirect + 6 redirect hops (exceeds MAX_REDIRECTS = 5)
            for _ in 0..8 {
                let (mut conn, _) = upstream_listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = conn.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                if req.starts_with("GET /chunked ") {
                    let resp = concat!(
                        "HTTP/1.1 200 OK\r\n",
                        "Content-Type: video/mp4\r\n",
                        "Transfer-Encoding: chunked\r\n",
                        "Connection: close\r\n\r\n",
                        "5\r\nHELLO\r\n",
                        "6\r\n_WORLD\r\n",
                        "0\r\n\r\n"
                    );
                    conn.write_all(resp.as_bytes()).unwrap();
                } else if req.starts_with("GET /evil-redirect ") {
                    let resp = "HTTP/1.1 302 Found\r\nLocation: file:///etc/passwd\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    conn.write_all(resp.as_bytes()).unwrap();
                } else if req.starts_with("GET /loop ") {
                    let resp = format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://{upstream_addr}/loop\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    conn.write_all(resp.as_bytes()).unwrap();
                }
            }
        });

        let streams: SessionStreamMap = Arc::new(Mutex::new(SessionStreamRegistry::default()));
        let accepting = AtomicBool::new(true);
        let sem = Arc::new(Semaphore::new(4));
        let origin = "http://127.0.0.1:45556";

        let call_serve = |token: &str| -> String {
            let pair_listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let pair_addr = pair_listener.local_addr().unwrap();
            let mut client = TcpStream::connect(pair_addr).unwrap();
            let (mut server, _) = pair_listener.accept().unwrap();
            serve_session_stream_with_semaphore(
                &mut server,
                origin,
                "GET",
                None,
                &streams,
                token,
                &accepting,
                &sem,
            )
            .unwrap();
            drop(server);
            let mut out = Vec::new();
            client.read_to_end(&mut out).unwrap();
            String::from_utf8_lossy(&out).into_owned()
        };

        let chunked_token = streams.lock().unwrap().register(
            VerifiedPreviewStream::validate_loopback_for_tests(
                &format!("http://{upstream_addr}/chunked"),
                Some("douyin".into()),
            )
            .unwrap(),
        );
        let resp_chunked = call_serve(&chunked_token);
        assert!(resp_chunked.starts_with("HTTP/1.1 200 OK\r\n"), "{resp_chunked}");
        assert!(resp_chunked.contains("Transfer-Encoding: chunked\r\n"), "{resp_chunked}");
        assert!(resp_chunked.contains("HELLO"), "{resp_chunked}");
        assert!(resp_chunked.contains("_WORLD"), "{resp_chunked}");
        assert!(resp_chunked.ends_with("0\r\n\r\n"), "{resp_chunked}");

        let evil_token = streams.lock().unwrap().register(
            VerifiedPreviewStream::validate_loopback_for_tests(
                &format!("http://{upstream_addr}/evil-redirect"),
                None,
            )
            .unwrap(),
        );
        let resp_evil = call_serve(&evil_token);
        assert!(resp_evil.starts_with("HTTP/1.1 502 Bad Gateway\r\n"), "{resp_evil}");

        let loop_token = streams.lock().unwrap().register(
            VerifiedPreviewStream::validate_loopback_for_tests(
                &format!("http://{upstream_addr}/loop"),
                None,
            )
            .unwrap(),
        );
        let resp_loop = call_serve(&loop_token);
        assert!(resp_loop.starts_with("HTTP/1.1 502 Bad Gateway\r\n"), "{resp_loop}");

        upstream_thread.join().unwrap();
    }

    #[test]
    fn concurrent_streams_saturate_semaphore_with_503_and_recover_after_release() {
        let upstream_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let upstream_addr = upstream_listener.local_addr().unwrap();

        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = Arc::new(Mutex::new(release_rx));

        let upstream_thread = std::thread::spawn(move || {
            let mut handlers = Vec::new();
            for idx in 0..3 {
                let (mut conn, _) = upstream_listener.accept().unwrap();
                let entered_tx = entered_tx.clone();
                let release_rx = Arc::clone(&release_rx);
                handlers.push(std::thread::spawn(move || {
                    let mut buf = [0u8; 4096];
                    let _ = conn.read(&mut buf);
                    if idx < 2 {
                        let _ = conn.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n4\r\nPART\r\n",
                        );
                        let _ = conn.flush();
                        let _ = entered_tx.send(());
                        let _ = release_rx.lock().unwrap().recv();
                        let _ = conn.write_all(b"0\r\n\r\n");
                        let _ = conn.flush();
                    } else {
                        let _ = conn.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK",
                        );
                        let _ = conn.flush();
                    }
                }));
            }
            for h in handlers {
                h.join().unwrap();
            }
        });

        let streams: SessionStreamMap = Arc::new(Mutex::new(SessionStreamRegistry::default()));
        let accepting = Arc::new(AtomicBool::new(true));
        let sem = Arc::new(Semaphore::new(2));
        let token = streams.lock().unwrap().register(
            VerifiedPreviewStream::validate_loopback_for_tests(
                &format!("http://{upstream_addr}/slow"),
                None,
            )
            .unwrap(),
        );

        let mut slow_workers = Vec::new();
        for _ in 0..2 {
            let streams = Arc::clone(&streams);
            let accepting = Arc::clone(&accepting);
            let sem = Arc::clone(&sem);
            let token = token.clone();
            slow_workers.push(std::thread::spawn(move || {
                let pair_listener = TcpListener::bind("127.0.0.1:0").unwrap();
                let pair_addr = pair_listener.local_addr().unwrap();
                let mut client = TcpStream::connect(pair_addr).unwrap();
                let (mut server, _) = pair_listener.accept().unwrap();
                let reader = std::thread::spawn(move || {
                    let mut out = Vec::new();
                    client.read_to_end(&mut out).unwrap();
                    String::from_utf8_lossy(&out).into_owned()
                });
                serve_session_stream_with_semaphore(
                    &mut server,
                    "http://127.0.0.1:45557",
                    "GET",
                    None,
                    &streams,
                    &token,
                    &accepting,
                    &sem,
                )
                .unwrap();
                drop(server);
                reader.join().unwrap()
            }));
        }

        // Wait until both slow upstream connections are active and holding both semaphore permits.
        entered_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        entered_rx.recv_timeout(Duration::from_secs(3)).unwrap();

        // 3rd concurrent stream must immediately fail with 503 Service Unavailable.
        let pair_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let pair_addr = pair_listener.local_addr().unwrap();
        let mut client_503 = TcpStream::connect(pair_addr).unwrap();
        let (mut server_503, _) = pair_listener.accept().unwrap();
        serve_session_stream_with_semaphore(
            &mut server_503,
            "http://127.0.0.1:45557",
            "GET",
            None,
            &streams,
            &token,
            &accepting,
            &sem,
        )
        .unwrap();
        drop(server_503);
        let mut out_503 = Vec::new();
        client_503.read_to_end(&mut out_503).unwrap();
        let resp_503 = String::from_utf8_lossy(&out_503);
        assert!(resp_503.starts_with("HTTP/1.1 503 Service Unavailable\r\n"), "{resp_503}");

        // Release both in-flight streams and verify permit recovery.
        release_tx.send(()).unwrap();
        release_tx.send(()).unwrap();
        for worker in slow_workers {
            let resp = worker.join().unwrap();
            assert!(resp.starts_with("HTTP/1.1 200 OK\r\n"), "{resp}");
        }

        let pair_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let pair_addr = pair_listener.local_addr().unwrap();
        let mut client_ok = TcpStream::connect(pair_addr).unwrap();
        let (mut server_ok, _) = pair_listener.accept().unwrap();
        serve_session_stream_with_semaphore(
            &mut server_ok,
            "http://127.0.0.1:45557",
            "GET",
            None,
            &streams,
            &token,
            &accepting,
            &sem,
        )
        .unwrap();
        drop(server_ok);
        let mut out_ok = Vec::new();
        client_ok.read_to_end(&mut out_ok).unwrap();
        let resp_ok = String::from_utf8_lossy(&out_ok);
        assert!(resp_ok.starts_with("HTTP/1.1 200 OK\r\n"), "{resp_ok}");
        assert!(resp_ok.ends_with("OK"), "{resp_ok}");

        upstream_thread.join().unwrap();
    }

    #[test]
    fn concurrent_registry_register_lookup_release_maintains_bounds() {
        let streams: SessionStreamMap = Arc::new(Mutex::new(SessionStreamRegistry::new(
            8,
            Duration::from_secs(60),
        )));
        let verified =
            VerifiedPreviewStream::validate("https://v95-aw-web.douyinvod.com/clip.mp4", None)
                .unwrap();

        let mut workers = Vec::new();
        for _ in 0..8 {
            let streams = Arc::clone(&streams);
            let verified = verified.clone();
            workers.push(std::thread::spawn(move || {
                for _ in 0..40 {
                    let id = streams.lock().unwrap().register(verified.clone());
                    let _ = streams.lock().unwrap().get(&id);
                    streams.lock().unwrap().release(&id);
                }
            }));
        }
        for w in workers {
            w.join().unwrap();
        }
        let mut reg = streams.lock().unwrap();
        assert!(reg.entries.len() <= 8);
        reg.clear();
        assert!(reg.entries.is_empty());
    }
}
