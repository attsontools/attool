use std::{
    collections::HashMap,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, RwLock, TryLockError,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use percent_encoding::percent_decode_str;
use serde::Serialize;
use uuid::Uuid;

use super::{
    commands::PluginCommandError,
    frame_resource::{
        invalid_resource, now_ms, PublicFrameResource, VerifiedResource, RESOURCE_NAMESPACE,
    },
    install::PluginAsset,
    video_stream::{
        clear_streams, serve_session_stream, PreviewStreamHandle, SessionStreamMap,
        VerifiedPreviewStream, STREAM_NAMESPACE,
    },
};

const MAX_RESOURCE_RANGE_BYTES: u64 = 8 * 1024 * 1024;
type ResourceMap = Arc<RwLock<HashMap<String, Arc<StoredResource>>>>;
struct StoredResource {
    resource_id: String,
    resource: Mutex<VerifiedResource>,
    revoked: AtomicBool,
}
fn clear_resources(resources: &ResourceMap) {
    if let Ok(mut resources) = resources.write() {
        for (_, resource) in resources.drain() {
            resource.revoked.store(true, Ordering::Release);
        }
    }
}
fn release_resources(resources: &ResourceMap, resource_id: &str) {
    if let Ok(mut resources) = resources.write() {
        resources.retain(|_, value| {
            if value.resource_id == resource_id {
                value.revoked.store(true, Ordering::Release);
                false
            } else {
                true
            }
        });
    }
}

fn reclaim_invalid_resources(resources: &ResourceMap) -> Result<(), PluginCommandError> {
    let snapshot = resources
        .read()
        .map_err(|_| invalid_resource())?
        .iter()
        .map(|(token, resource)| (token.clone(), resource.clone()))
        .collect::<Vec<_>>();
    let mut invalid = Vec::new();
    for (token, stored) in snapshot {
        let reclaim = if stored.revoked.load(Ordering::Acquire) {
            true
        } else {
            match stored.resource.try_lock() {
                Ok(resource) => !resource_is_current(&resource, &stored.revoked),
                Err(TryLockError::WouldBlock) => false,
                Err(TryLockError::Poisoned(_)) => true,
            }
        };
        if reclaim {
            stored.revoked.store(true, Ordering::Release);
            invalid.push((token, stored));
        }
    }
    if invalid.is_empty() {
        return Ok(());
    }
    let mut current = resources.write().map_err(|_| invalid_resource())?;
    for (token, expected) in invalid {
        if current
            .get(&token)
            .is_some_and(|stored| Arc::ptr_eq(stored, &expected))
        {
            current.remove(&token);
        }
    }
    Ok(())
}

fn registration_is_current(session: &SessionControl, resource_id: &str, revision: u64) -> bool {
    revision <= session.resource_revision
        && revision >= session.resources_revoked_at
        && revision
            >= session
                .resources_released_at
                .get(resource_id)
                .copied()
                .unwrap_or(0)
}

const MAX_REQUEST_HEADER_BYTES: usize = 16 * 1024;

pub(super) type FrameAssetReader =
    Arc<dyn Fn(&str) -> Result<PluginAsset, PluginCommandError> + Send + Sync>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameSessionDescriptor {
    pub session_id: String,
    pub launch_token: String,
    pub url: String,
}

struct SessionControl {
    address: SocketAddr,
    accepting: Arc<AtomicBool>,
    available: Arc<RwLock<bool>>,
    thread: JoinHandle<()>,
    launch_token: String,
    scope: Option<(String, String)>,
    resources: ResourceMap,
    streams: SessionStreamMap,
    resource_revision: u64,
    resources_revoked_at: u64,
    resources_released_at: HashMap<String, u64>,
}

#[derive(Clone, Default)]
pub struct FrameSessionRuntime {
    sessions: Arc<Mutex<HashMap<String, SessionControl>>>,
}

impl FrameSessionRuntime {
    pub(super) fn start(
        &self,
        entry: &str,
        reader: FrameAssetReader,
    ) -> Result<FrameSessionDescriptor, PluginCommandError> {
        self.start_bound(None, entry, reader)
    }

    fn start_bound(
        &self,
        scope: Option<(String, String)>,
        entry: &str,
        reader: FrameAssetReader,
    ) -> Result<FrameSessionDescriptor, PluginCommandError> {
        let mut sessions = self.sessions.lock().map_err(|_| session_lock_error())?;
        validate_entry(entry, &reader)?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(frame_server_error)?;
        listener.set_nonblocking(true).map_err(frame_server_error)?;
        let address = listener.local_addr().map_err(frame_server_error)?;
        let session_id = Uuid::new_v4().simple().to_string();
        let launch_token = Uuid::new_v4().simple().to_string();
        let origin = format!("http://{address}");
        let url = session_url(&origin, &session_id, &launch_token, entry)?;
        let accepting = Arc::new(AtomicBool::new(true));
        let available = Arc::new(RwLock::new(true));
        let server_accepting = accepting.clone();
        let server_available = available.clone();
        let resources = ResourceMap::default();
        let streams = SessionStreamMap::default();
        let server_session = Session {
            address,
            origin,
            entry: entry.to_string(),
            session_id: session_id.clone(),
            launch_token: launch_token.clone(),
            reader,
            resources: resources.clone(),
            streams: streams.clone(),
            accepting: accepting.clone(),
        };
        let thread = thread::Builder::new()
            .name(format!("plugin-frame-{session_id}"))
            .spawn(move || {
                serve(listener, server_session, server_accepting, server_available);
            })
            .map_err(frame_server_error)?;
        sessions.insert(
            session_id.clone(),
            SessionControl {
                address,
                accepting,
                available,
                thread,
                launch_token: launch_token.clone(),
                scope,
                resources,
                streams,
                resource_revision: 0,
                resources_revoked_at: 0,
                resources_released_at: HashMap::new(),
            },
        );
        Ok(FrameSessionDescriptor {
            session_id,
            launch_token,
            url,
        })
    }

    pub(super) fn start_scoped(
        &self,
        app_id: &str,
        version: &str,
        entry: &str,
        reader: FrameAssetReader,
    ) -> Result<FrameSessionDescriptor, PluginCommandError> {
        self.start_bound(Some((app_id.into(), version.into())), entry, reader)
    }
    pub(super) fn register_resource(
        &self,
        session_id: &str,
        app_id: &str,
        version: &str,
        resource: VerifiedResource,
        revision: u64,
    ) -> Result<PublicFrameResource, PluginCommandError> {
        let resource_id = resource.descriptor.resource_id.clone();
        let (resources, address, launch_token) = {
            let sessions = self.sessions.lock().map_err(|_| invalid_resource())?;
            let session = sessions
                .get(session_id)
                .filter(|session| {
                    session
                        .scope
                        .as_ref()
                        .is_some_and(|(id, v)| id == app_id && v == version)
                })
                .ok_or_else(invalid_resource)?;
            if !registration_is_current(session, &resource_id, revision) {
                return Err(invalid_resource());
            }
            (
                session.resources.clone(),
                session.address,
                session.launch_token.clone(),
            )
        };
        if !(resource.valid)()
            || now_ms() > resource.descriptor.expires_at_ms
            || !resource.binding_is_current()
        {
            return Err(invalid_resource());
        }
        reclaim_invalid_resources(&resources)?;
        let token = Uuid::new_v4().simple().to_string();
        let public = PublicFrameResource {
            resource_id: resource_id.clone(),
            url: format!(
                "http://{}/{session_id}/{}/{RESOURCE_NAMESPACE}{token}",
                address, launch_token
            ),
            mime: resource.descriptor.mime.clone(),
            byte_length: resource.descriptor.byte_length,
            width: resource.descriptor.width,
            height: resource.descriptor.height,
        };
        let sessions = self.sessions.lock().map_err(|_| invalid_resource())?;
        let session = sessions
            .get(session_id)
            .filter(|session| {
                session
                    .scope
                    .as_ref()
                    .is_some_and(|(id, v)| id == app_id && v == version)
                    && Arc::ptr_eq(&session.resources, &resources)
            })
            .ok_or_else(invalid_resource)?;
        if !registration_is_current(session, &resource_id, revision) {
            return Err(invalid_resource());
        }
        let mut current = session.resources.write().map_err(|_| invalid_resource())?;
        if current.len() >= 128 {
            return Err(invalid_resource());
        }
        current.insert(
            token,
            Arc::new(StoredResource {
                resource_id: public.resource_id.clone(),
                resource: Mutex::new(resource),
                revoked: AtomicBool::new(false),
            }),
        );
        Ok(public)
    }
    pub(super) fn resource_revision(
        &self,
        session_id: &str,
        app_id: &str,
    ) -> Result<u64, PluginCommandError> {
        self.sessions
            .lock()
            .map_err(|_| invalid_resource())?
            .get(session_id)
            .filter(|session| session.scope.as_ref().is_some_and(|(id, _)| id == app_id))
            .map(|session| session.resource_revision)
            .ok_or_else(invalid_resource)
    }
    pub(super) fn release_app_resource(&self, app_id: &str, resource_id: &str) {
        if let Ok(mut sessions) = self.sessions.lock() {
            for session in sessions
                .values_mut()
                .filter(|session| session.scope.as_ref().is_some_and(|(id, _)| id == app_id))
            {
                session.resource_revision = session.resource_revision.saturating_add(1);
                session
                    .resources_released_at
                    .insert(resource_id.to_string(), session.resource_revision);
                release_resources(&session.resources, resource_id);
            }
        }
    }
    pub(super) fn release_resource(
        &self,
        session_id: &str,
        app_id: &str,
        version: &str,
        resource_id: &str,
    ) -> Result<(), PluginCommandError> {
        let mut sessions = self.sessions.lock().map_err(|_| invalid_resource())?;
        let session = sessions
            .get_mut(session_id)
            .filter(|session| {
                session
                    .scope
                    .as_ref()
                    .is_some_and(|(id, v)| id == app_id && v == version)
            })
            .ok_or_else(invalid_resource)?;
        session.resource_revision = session.resource_revision.saturating_add(1);
        session
            .resources_released_at
            .insert(resource_id.to_string(), session.resource_revision);
        release_resources(&session.resources, resource_id);
        Ok(())
    }
    pub(super) fn register_stream(
        &self,
        session_id: &str,
        app_id: &str,
        verified: VerifiedPreviewStream,
    ) -> Result<PreviewStreamHandle, PluginCommandError> {
        let sessions = self.sessions.lock().map_err(|_| session_lock_error())?;
        let session = sessions
            .get(session_id)
            .filter(|s| s.scope.as_ref().is_some_and(|(id, _)| id == app_id))
            .ok_or_else(|| {
                PluginCommandError::new("PLUGIN_FRAME_SESSION_NOT_FOUND", "帧会话不存在或无权访问")
            })?;
        let stream_id = {
            let mut registry = session.streams.lock().map_err(|_| session_lock_error())?;
            registry.register(verified)
        };
        let origin = format!("http://{}", session.address);
        let stream_url = session_url(
            &origin,
            session_id,
            &session.launch_token,
            &format!("{STREAM_NAMESPACE}{stream_id}"),
        )?;
        Ok(PreviewStreamHandle {
            stream_id,
            stream_url,
        })
    }

    pub(super) fn release_stream(
        &self,
        session_id: &str,
        app_id: &str,
        stream_id: &str,
    ) -> Result<(), PluginCommandError> {
        let sessions = self.sessions.lock().map_err(|_| session_lock_error())?;
        let Some(session) = sessions
            .get(session_id)
            .filter(|s| s.scope.as_ref().is_some_and(|(id, _)| id == app_id))
        else {
            return Ok(());
        };
        if let Ok(mut registry) = session.streams.lock() {
            registry.release(stream_id);
        }
        Ok(())
    }

    pub(super) fn revoke_app_resources(&self, app_id: &str) {
        if let Ok(mut sessions) = self.sessions.lock() {
            for session in sessions
                .values_mut()
                .filter(|s| s.scope.as_ref().is_some_and(|(id, _)| id == app_id))
            {
                session.resource_revision = session.resource_revision.saturating_add(1);
                session.resources_revoked_at = session.resource_revision;
                session.resources_released_at.clear();
                clear_resources(&session.resources);
                clear_streams(&session.streams);
            }
        }
    }

    pub fn revoke(&self, session_id: &str) -> bool {
        let control = self
            .sessions
            .lock()
            .ok()
            .and_then(|mut sessions| sessions.remove(session_id));
        let Some(control) = control else {
            return false;
        };
        control.accepting.store(false, Ordering::Release);
        clear_resources(&control.resources);
        clear_streams(&control.streams);
        if let Ok(mut available) = control.available.write() {
            *available = false;
        }
        let _ = TcpStream::connect_timeout(&control.address, Duration::from_millis(100));
        let _ = control.thread.join();
        true
    }
}

#[derive(Clone)]
struct Session {
    address: SocketAddr,
    origin: String,
    entry: String,
    session_id: String,
    launch_token: String,
    reader: FrameAssetReader,
    resources: ResourceMap,
    streams: SessionStreamMap,
    accepting: Arc<AtomicBool>,
}

fn validate_entry(entry: &str, reader: &FrameAssetReader) -> Result<(), PluginCommandError> {
    let asset = reader(entry)?;
    if asset.content_type != "text/html; charset=utf-8" {
        return Err(PluginCommandError::new(
            "PLUGIN_ENTRY_NOT_HTML",
            "Plugin UI entry must be an HTML document",
        ));
    }
    std::str::from_utf8(&asset.bytes).map_err(|_| {
        PluginCommandError::new(
            "PLUGIN_ENTRY_ENCODING_INVALID",
            "Plugin UI entry must be valid UTF-8",
        )
    })?;
    Ok(())
}

fn session_url(
    origin: &str,
    session_id: &str,
    launch_token: &str,
    entry: &str,
) -> Result<String, PluginCommandError> {
    let mut url = url::Url::parse(origin).map_err(frame_server_error)?;
    {
        let mut segments = url.path_segments_mut().map_err(|_| {
            PluginCommandError::new("PLUGIN_FRAME_URL_INVALID", "Plugin frame URL is invalid")
        })?;
        segments.push(session_id).push(launch_token);
        for segment in entry.split('/') {
            segments.push(segment);
        }
    }
    Ok(url.to_string())
}

fn serve(
    listener: TcpListener,
    session: Session,
    accepting: Arc<AtomicBool>,
    available: Arc<RwLock<bool>>,
) {
    while accepting.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, _)) => {
                if !accepting.load(Ordering::Acquire) {
                    break;
                }
                let session = session.clone();
                let available = available.clone();
                let _ = thread::Builder::new()
                    .name(format!("plugin-frame-request-{}", session.session_id))
                    .spawn(move || {
                        let _ = serve_request(stream, &session, &available);
                    });
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(_) => break,
        }
    }
}

fn serve_request(
    mut stream: TcpStream,
    session: &Session,
    available: &RwLock<bool>,
) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let availability = match available.read() {
        Ok(availability) if *availability => availability,
        _ => return write_error(&mut stream, 410, "Gone", "PLUGIN_FRAME_SESSION_REVOKED"),
    };
    let mut reader = BufReader::new(stream.try_clone()?);
    let request = match read_request(&mut reader) {
        Ok(request) => request,
        Err(RequestError::HeadersTooLarge) => {
            return write_error(
                &mut stream,
                431,
                "Request Header Fields Too Large",
                "PLUGIN_FRAME_HEADERS_TOO_LARGE",
            )
        }
        Err(RequestError::Invalid) => {
            return write_error(
                &mut stream,
                400,
                "Bad Request",
                "PLUGIN_FRAME_REQUEST_INVALID",
            )
        }
        Err(RequestError::Io(error)) => return Err(error),
    };
    if !matches!(request.method.as_str(), "GET" | "HEAD") {
        return write_error(
            &mut stream,
            405,
            "Method Not Allowed",
            "PLUGIN_ASSET_METHOD_NOT_ALLOWED",
        );
    }
    let expected_host = session.address.to_string();
    if request.header("host") != Some(expected_host.as_str()) {
        return write_error(&mut stream, 403, "Forbidden", "PLUGIN_FRAME_HOST_INVALID");
    }
    if let Some(origin) = request.header("origin") {
        if origin != session.origin {
            return write_error(&mut stream, 403, "Forbidden", "PLUGIN_FRAME_ORIGIN_INVALID");
        }
    }
    let path = match request_path(&request.target) {
        Ok(path) => path,
        Err(()) => {
            return write_error(&mut stream, 400, "Bad Request", "PLUGIN_ASSET_PATH_INVALID")
        }
    };
    let relative = match authorized_relative_path(&path, &request, session) {
        Ok(relative) => relative,
        Err(PathError::Unauthorized) => {
            return write_error(&mut stream, 403, "Forbidden", "PLUGIN_FRAME_TOKEN_INVALID")
        }
        Err(PathError::Invalid) => {
            return write_error(&mut stream, 400, "Bad Request", "PLUGIN_ASSET_PATH_INVALID")
        }
    };
    if let Some(token) = relative.strip_prefix(RESOURCE_NAMESPACE) {
        return serve_resource(&mut stream, session, &request, token);
    }
    if let Some(token) = relative.strip_prefix(STREAM_NAMESPACE) {
        drop(availability);
        return serve_session_stream(
            &mut stream,
            &session.origin,
            &request.method,
            request.header("range"),
            &session.streams,
            token,
            &session.accepting,
        );
    }
    let asset = match (session.reader)(&relative) {
        Ok(asset) => asset,
        Err(error) => {
            let (status, reason) = status_for_error(&error);
            return write_error(&mut stream, status, reason, &error.code);
        }
    };
    let is_entry = relative == session.entry;
    let body = if is_entry {
        match inject_entry(&asset.bytes, session) {
            Ok(body) => body,
            Err(error) => {
                return write_error(&mut stream, 409, "Conflict", &error.code);
            }
        }
    } else {
        asset.bytes
    };
    let mut headers = vec![
        ("Content-Type", asset.content_type.to_string()),
        ("Content-Length", body.len().to_string()),
        ("Cache-Control", "no-store".to_string()),
        ("X-Content-Type-Options", "nosniff".to_string()),
        ("Access-Control-Allow-Origin", session.origin.clone()),
        ("Cross-Origin-Resource-Policy", "same-origin".to_string()),
        ("Referrer-Policy", "no-referrer".to_string()),
        ("Vary", "Origin".to_string()),
    ];
    if is_entry {
        headers.push(("Content-Security-Policy", entry_csp(session)));
        headers.push(("Set-Cookie", session_cookie(session)));
    }
    write_headers(&mut stream, 200, "OK", &headers)?;
    if request.method == "GET" {
        stream.write_all(&body)?;
    }
    drop(availability);
    Ok(())
}

fn resource_is_current(resource: &VerifiedResource, revoked: &AtomicBool) -> bool {
    let current = !revoked.load(Ordering::Acquire)
        && (resource.valid)()
        && now_ms() <= resource.descriptor.expires_at_ms
        && resource.binding_is_current();
    if !current {
        revoked.store(true, Ordering::Release);
    }
    current && !revoked.load(Ordering::Acquire)
}

fn serve_resource(
    stream: &mut TcpStream,
    session: &Session,
    request: &Request,
    token: &str,
) -> io::Result<()> {
    let stored = session
        .resources
        .read()
        .ok()
        .and_then(|resources| resources.get(token).cloned());
    let Some(stored) = stored else {
        return write_resource_error(stream, request, 404, "Not Found", "HOST_RESOURCE_NOT_FOUND");
    };
    let mut resource = match stored.resource.lock() {
        Ok(resource) if resource_is_current(&resource, &stored.revoked) => resource,
        _ => return write_resource_error(stream, request, 410, "Gone", "HOST_RESOURCE_REVOKED"),
    };
    let length = resource.descriptor.byte_length;
    let range = match request.header("range") {
        Some(range) if resource.descriptor.mime.starts_with("video/") => {
            match byte_range(range, length) {
                Some(range) => Some(range),
                None => return write_range_error(stream, length),
            }
        }
        Some(_) => return write_range_error(stream, length),
        None => None,
    };
    let (start, end) = range.unwrap_or((0, length - 1));
    let mut headers = vec![
        ("Content-Type", resource.descriptor.mime.clone()),
        ("Content-Length", (end - start + 1).to_string()),
        ("Cache-Control", "no-store".into()),
        ("X-Content-Type-Options", "nosniff".into()),
        ("Cross-Origin-Resource-Policy", "same-origin".into()),
        ("Access-Control-Allow-Origin", session.origin.clone()),
        ("Referrer-Policy", "no-referrer".into()),
        ("Content-Security-Policy", "default-src 'none'".into()),
    ];
    if resource.descriptor.mime.starts_with("video/") {
        headers.push(("Accept-Ranges", "bytes".into()));
    }
    if range.is_some() {
        headers.push(("Content-Range", format!("bytes {start}-{end}/{length}")));
    }
    write_headers(
        stream,
        if range.is_some() { 206 } else { 200 },
        if range.is_some() {
            "Partial Content"
        } else {
            "OK"
        },
        &headers,
    )?;
    if request.method == "HEAD" {
        return Ok(());
    }
    resource.file.seek(SeekFrom::Start(start))?;
    let mut remaining = end - start + 1;
    let mut buffer = [0u8; 64 * 1024];
    while remaining > 0 {
        if !resource_is_current(&resource, &stored.revoked) {
            break;
        }
        let count = resource
            .file
            .read(&mut buffer[..remaining.min(64 * 1024) as usize])?;
        if count == 0 || !resource_is_current(&resource, &stored.revoked) {
            break;
        }
        stream.write_all(&buffer[..count])?;
        remaining -= count as u64;
    }
    Ok(())
}

fn write_resource_error(
    stream: &mut TcpStream,
    request: &Request,
    status: u16,
    reason: &str,
    code: &str,
) -> io::Result<()> {
    write_headers(
        stream,
        status,
        reason,
        &[
            ("Content-Type", "text/plain; charset=utf-8".into()),
            ("Content-Length", code.len().to_string()),
            ("Cache-Control", "no-store".into()),
            ("X-Content-Type-Options", "nosniff".into()),
        ],
    )?;
    if request.method == "GET" {
        stream.write_all(code.as_bytes())?;
    }
    Ok(())
}

fn byte_range(value: &str, length: u64) -> Option<(u64, u64)> {
    let value = value.strip_prefix("bytes=")?;
    let (start, end) = value.split_once('-')?;
    if value.contains(',')
        || !start.bytes().all(|v| v.is_ascii_digit())
        || !end.bytes().all(|v| v.is_ascii_digit())
    {
        return None;
    }
    if start.is_empty() {
        let suffix = end.parse::<u64>().ok()?;
        if suffix == 0 || suffix > MAX_RESOURCE_RANGE_BYTES {
            return None;
        }
        return Some((length.saturating_sub(suffix), length.checked_sub(1)?));
    }
    let start = start.parse::<u64>().ok()?;
    if start >= length {
        return None;
    }
    let end = if end.is_empty() {
        length
            .saturating_sub(1)
            .min(start.saturating_add(MAX_RESOURCE_RANGE_BYTES - 1))
    } else {
        end.parse::<u64>().ok()?
    };
    if end < start || end.checked_sub(start)?.checked_add(1)? > MAX_RESOURCE_RANGE_BYTES {
        return None;
    }
    Some((start, end.min(length - 1)))
}
fn write_range_error(stream: &mut TcpStream, length: u64) -> io::Result<()> {
    write_headers(
        stream,
        416,
        "Range Not Satisfiable",
        &[
            ("Content-Range", format!("bytes */{length}")),
            ("Content-Length", "0".into()),
            ("Cache-Control", "no-store".into()),
            ("X-Content-Type-Options", "nosniff".into()),
        ],
    )
}

struct Request {
    method: String,
    target: String,
    headers: HashMap<String, String>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }
}

enum RequestError {
    HeadersTooLarge,
    Invalid,
    Io(io::Error),
}

fn read_request(reader: &mut BufReader<TcpStream>) -> Result<Request, RequestError> {
    let mut request_line = String::new();
    reader
        .read_line(&mut request_line)
        .map_err(RequestError::Io)?;
    let mut header_bytes = request_line.len();
    if header_bytes > MAX_REQUEST_HEADER_BYTES {
        return Err(RequestError::HeadersTooLarge);
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().ok_or(RequestError::Invalid)?.to_string();
    let target = parts.next().ok_or(RequestError::Invalid)?.to_string();
    let version = parts.next().ok_or(RequestError::Invalid)?;
    if parts.next().is_some() || !matches!(version, "HTTP/1.0" | "HTTP/1.1") {
        return Err(RequestError::Invalid);
    }
    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line).map_err(RequestError::Io)?;
        if read == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        header_bytes += read;
        if header_bytes > MAX_REQUEST_HEADER_BYTES {
            return Err(RequestError::HeadersTooLarge);
        }
        let (name, value) = line.split_once(':').ok_or(RequestError::Invalid)?;
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim();
        if let Some(previous) = headers.get_mut(&name) {
            if name != "range" {
                return Err(RequestError::Invalid);
            }
            *previous = format!("{previous},{value}");
        } else {
            headers.insert(name, value.to_string());
        }
    }
    Ok(Request {
        method,
        target,
        headers,
    })
}

fn request_path(target: &str) -> Result<String, ()> {
    if !target.starts_with('/') {
        return Err(());
    }
    let raw_path = target.split('?').next().ok_or(())?;
    let decoded = percent_decode_str(raw_path)
        .decode_utf8()
        .map(|path| path.into_owned())
        .map_err(|_| ())?;
    if decoded
        .split('/')
        .any(|segment| segment == "." || segment == "..")
    {
        return Err(());
    }
    let url = url::Url::parse(&format!("http://127.0.0.1{target}")).map_err(|_| ())?;
    if url.path() != raw_path {
        return Err(());
    }
    Ok(decoded)
}

enum PathError {
    Unauthorized,
    Invalid,
}

fn authorized_relative_path(
    path: &str,
    request: &Request,
    session: &Session,
) -> Result<String, PathError> {
    let path = path.strip_prefix('/').ok_or(PathError::Invalid)?;
    let prefix = format!("{}/{}/", session.session_id, session.launch_token);
    let relative = if let Some(relative) = path.strip_prefix(&prefix) {
        relative
    } else if has_session_cookie(request, session) {
        path
    } else {
        return Err(PathError::Unauthorized);
    };
    if !is_safe_relative_path(relative) {
        return Err(PathError::Invalid);
    }
    Ok(relative.to_string())
}

fn has_session_cookie(request: &Request, session: &Session) -> bool {
    let expected = format!("{}={}", cookie_name(session), session.launch_token);
    request
        .header("cookie")
        .map(|cookies| cookies.split(';').any(|cookie| cookie.trim() == expected))
        .unwrap_or(false)
}

fn is_safe_relative_path(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('/')
        && !value.contains('\\')
        && value
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

fn inject_entry(bytes: &[u8], session: &Session) -> Result<Vec<u8>, PluginCommandError> {
    let html = std::str::from_utf8(bytes).map_err(|_| {
        PluginCommandError::new(
            "PLUGIN_ENTRY_ENCODING_INVALID",
            "Plugin UI entry must be valid UTF-8",
        )
    })?;
    let content = strip_doctype(html);
    let nonce = &session.launch_token;
    let base = entry_base_url(session)?;
    let launch_token = serde_json::to_string(&session.launch_token).map_err(frame_server_error)?;
    let prefix = format!(
        "<meta http-equiv=\"Content-Security-Policy\" content=\"{}\"><base href=\"{}\"><script nonce=\"{nonce}\">{}</script>",
        escape_attribute(&entry_csp_with_nonce(nonce)),
        escape_attribute(&base),
        bootstrap(&launch_token),
    );
    Ok(format!("<!doctype html>{prefix}{content}").into_bytes())
}

fn strip_doctype(html: &str) -> &str {
    let trimmed = html.trim_start();
    if trimmed
        .get(..9)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("<!doctype"))
    {
        return trimmed
            .find('>')
            .map(|offset| &trimmed[offset + 1..])
            .unwrap_or(trimmed);
    }
    html
}

fn entry_base_url(session: &Session) -> Result<String, PluginCommandError> {
    let mut base = url::Url::parse(&session_url(
        &session.origin,
        &session.session_id,
        &session.launch_token,
        &session.entry,
    )?)
    .map_err(frame_server_error)?;
    {
        let mut segments = base.path_segments_mut().map_err(|_| {
            PluginCommandError::new("PLUGIN_FRAME_URL_INVALID", "Plugin frame URL is invalid")
        })?;
        segments.pop();
        segments.push("");
    }
    Ok(base.to_string())
}

fn bootstrap(launch_token: &str) -> String {
    format!(
        "(()=>{{const launchToken={launch_token};const report=category=>parent.postMessage({{type:'attool:frame-error',launchToken,category}},'*');addEventListener('error',event=>{{if(event.target&&event.target!==window){{report('resource');return}}if(event.message==='ResizeObserver loop limit exceeded'||event.message==='ResizeObserver loop completed with undelivered notifications.')return;report('runtime')}},true);addEventListener('unhandledrejection',()=>report('runtime'));addEventListener('vite:preloadError',()=>report('preload'));}})();"
    )
}

fn entry_csp(session: &Session) -> String {
    entry_csp_with_nonce(&session.launch_token)
}

fn entry_csp_with_nonce(nonce: &str) -> String {
    format!(
        "default-src 'none'; script-src 'self' 'nonce-{nonce}'; worker-src 'self' blob:; child-src 'self' blob:; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; media-src 'self' blob:; connect-src 'none'; object-src 'none'; frame-src 'none'; base-uri 'self'; form-action 'none'"
    )
}

fn cookie_name(session: &Session) -> String {
    format!("attool_frame_{}", session.session_id)
}

fn session_cookie(session: &Session) -> String {
    format!(
        "{}={}; HttpOnly; SameSite=Strict; Path=/",
        cookie_name(session),
        session.launch_token
    )
}

fn escape_attribute(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn status_for_error(error: &PluginCommandError) -> (u16, &'static str) {
    match error.code.as_str() {
        "PLUGIN_DISABLED" => (403, "Forbidden"),
        "PLUGIN_NOT_FOUND"
        | "PLUGIN_ASSET_NOT_FOUND"
        | "PLUGIN_DEV_ASSET_NOT_FOUND"
        | "PLUGIN_ASSET_NOT_DECLARED" => (404, "Not Found"),
        "PLUGIN_ASSET_PATH_INVALID" => (400, "Bad Request"),
        "PLUGIN_ASSET_HASH_MISMATCH" => (409, "Conflict"),
        _ => (500, "Internal Server Error"),
    }
}

fn write_error(stream: &mut TcpStream, status: u16, reason: &str, code: &str) -> io::Result<()> {
    let body = code.as_bytes();
    write_headers(
        stream,
        status,
        reason,
        &[
            ("Content-Type", "text/plain; charset=utf-8".to_string()),
            ("Content-Length", body.len().to_string()),
            ("Content-Security-Policy", "default-src 'none'".to_string()),
            ("Cache-Control", "no-store".to_string()),
            ("X-Content-Type-Options", "nosniff".to_string()),
        ],
    )?;
    stream.write_all(body)
}

fn write_headers(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    headers: &[(impl AsRef<str>, String)],
) -> io::Result<()> {
    write!(stream, "HTTP/1.1 {status} {reason}\r\n")?;
    for (name, value) in headers {
        write!(stream, "{}: {value}\r\n", name.as_ref())?;
    }
    write!(stream, "Connection: close\r\n\r\n")?;
    stream.flush()
}

fn frame_server_error(error: impl std::fmt::Display) -> PluginCommandError {
    PluginCommandError::new(
        "PLUGIN_FRAME_SERVER_FAILED",
        format!("Plugin frame server failed: {error}"),
    )
}

fn session_lock_error() -> PluginCommandError {
    PluginCommandError::new(
        "PLUGIN_FRAME_SESSION_LOCK_FAILED",
        "Plugin frame session lock failed",
    )
}

#[cfg(test)]
mod tests {
    use std::{
        collections::HashMap,
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        process::Command,
        sync::Arc,
    };

    use super::{FrameAssetReader, FrameSessionRuntime};
    use crate::plugin::{commands::PluginCommandError, install::PluginAsset};

    fn reader() -> FrameAssetReader {
        let assets = HashMap::from([
            (
                "ui/index.html".to_string(),
                PluginAsset {
                    bytes: br#"<!doctype html><html><head></head><body><script type="module" src="./assets/app.js"></script></body></html>"#.to_vec(),
                    content_type: "text/html; charset=utf-8",
                },
            ),
            (
                "ui/assets/app.js".to_string(),
                PluginAsset {
                    bytes: b"globalThis.loaded = true;".to_vec(),
                    content_type: "text/javascript; charset=utf-8",
                },
            ),
        ]);
        Arc::new(move |relative| {
            assets.get(relative).cloned().ok_or_else(|| {
                PluginCommandError::new("PLUGIN_ASSET_NOT_DECLARED", "Plugin asset is not declared")
            })
        })
    }

    fn request(url: &str, method: &str, path: &str, headers: &[(&str, &str)]) -> Vec<u8> {
        let parsed = url::Url::parse(url).unwrap();
        let address = format!("{}:{}", parsed.host_str().unwrap(), parsed.port().unwrap());
        let mut stream = TcpStream::connect(&address).unwrap();
        write!(stream, "{method} {path} HTTP/1.1\r\nHost: {address}\r\n").unwrap();
        for (name, value) in headers {
            write!(stream, "{name}: {value}\r\n").unwrap();
        }
        write!(stream, "\r\n").unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).unwrap();
        let headers_end = response
            .windows(4)
            .position(|value| value == b"\r\n\r\n")
            .expect("HTTP response headers");
        let headers = std::str::from_utf8(&response[..headers_end]).unwrap();
        let length = headers
            .lines()
            .find_map(|line| line.strip_prefix("Content-Length: "))
            .unwrap()
            .parse::<usize>()
            .unwrap();
        let expected = if method == "HEAD" { 0 } else { length };
        assert_eq!(
            response.len() - headers_end - 4,
            expected,
            "HTTP response body is incomplete"
        );
        response
    }

    fn route(url: &str) -> String {
        let parsed = url::Url::parse(url).unwrap();
        parsed.path().to_string()
    }

    fn response_text(response: &[u8]) -> &str {
        std::str::from_utf8(response).unwrap()
    }

    fn bootstrap_messages(events: &str) -> serde_json::Value {
        let source = serde_json::to_string(&super::bootstrap("\"launch\"")).unwrap();
        let script = format!(
            r#"
const handlers = new Map();
const messages = [];
globalThis.window = globalThis;
globalThis.parent = {{ postMessage: message => messages.push(message) }};
globalThis.addEventListener = (type, listener) => handlers.set(type, listener);
eval({source});
{events}
process.stdout.write(JSON.stringify(messages));
"#
        );
        let output = Command::new("node").args(["-e", &script]).output().unwrap();
        assert!(
            output.status.success(),
            "bootstrap execution failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }

    #[test]
    fn inherited_nonblocking_connections_wait_for_complete_request_headers() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let mut client = TcpStream::connect(address).unwrap();
        let (connection, _) = listener.accept().unwrap();
        connection.set_nonblocking(true).unwrap();
        let session = super::Session {
            address,
            origin: format!("http://{address}"),
            entry: "ui/index.html".into(),
            session_id: "session".into(),
            launch_token: "launch".into(),
            reader: reader(),
            resources: Default::default(),
            streams: Default::default(),
            accepting: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        };
        let (sender, receiver) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let result = super::serve_request(connection, &session, &std::sync::RwLock::new(true));
            sender.send(result).unwrap();
        });
        assert!(matches!(
            receiver.recv_timeout(std::time::Duration::from_millis(20)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        write!(
            client,
            "GET /session/launch/ui/index.html HTTP/1.1\r\nHost: {address}\r\n\r\n"
        )
        .unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"));
        receiver.recv().unwrap().unwrap();
        server.join().unwrap();
    }

    #[test]
    fn creates_a_unique_loopback_origin_for_each_frame() {
        let runtime = FrameSessionRuntime::default();
        let first = runtime.start("ui/index.html", reader()).unwrap();
        let second = runtime.start("ui/index.html", reader()).unwrap();

        let first_url = url::Url::parse(&first.url).unwrap();
        let second_url = url::Url::parse(&second.url).unwrap();
        assert_eq!(first_url.host_str(), Some("127.0.0.1"));
        assert_ne!(first_url.origin(), second_url.origin());
        assert_ne!(first.session_id, second.session_id);
        assert_ne!(first.launch_token, second.launch_token);

        let cross_session = request(&second.url, "GET", &route(&first.url), &[]);
        assert!(response_text(&cross_session).starts_with("HTTP/1.1 403 Forbidden\r\n"));
    }

    #[test]
    fn serves_entry_with_bootstrap_and_strict_security_headers() {
        let runtime = FrameSessionRuntime::default();
        let session = runtime.start("ui/index.html", reader()).unwrap();
        let response = request(&session.url, "GET", &route(&session.url), &[]);
        let response = response_text(&response);
        let expected_base = format!("{}/", session.url.rsplit_once('/').unwrap().0);

        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(response.contains("Cache-Control: no-store\r\n"));
        assert!(response.contains("X-Content-Type-Options: nosniff\r\n"));
        assert!(response.contains("Access-Control-Allow-Origin: http://127.0.0.1:"));
        assert!(response.contains("connect-src 'none'"));
        assert!(response.contains("worker-src 'self' blob:"));
        assert!(response.contains("attool:frame-error"));
        assert!(response.contains(&session.launch_token));
        assert!(response.contains(&format!("<base href=\"{expected_base}\">")));
        assert!(response.contains("src=\"./assets/app.js\""));
    }

    #[test]
    fn bootstrap_ignores_resize_observer_notifications_without_hiding_launch_failures() {
        let messages = bootstrap_messages(
            r#"
handlers.get('error')({ target: globalThis, message: 'ResizeObserver loop limit exceeded' });
handlers.get('error')({ target: globalThis, message: 'ResizeObserver loop completed with undelivered notifications.' });
handlers.get('error')({ target: globalThis, message: 'ReferenceError: missing is not defined' });
handlers.get('error')({ target: { tagName: 'SCRIPT' }, message: '' });
handlers.get('unhandledrejection')({ reason: new Error('rejected') });
handlers.get('vite:preloadError')({ payload: new Error('preload failed') });
"#,
        );

        assert_eq!(
            messages,
            serde_json::json!([
                { "type": "attool:frame-error", "launchToken": "launch", "category": "runtime" },
                { "type": "attool:frame-error", "launchToken": "launch", "category": "resource" },
                { "type": "attool:frame-error", "launchToken": "launch", "category": "runtime" },
                { "type": "attool:frame-error", "launchToken": "launch", "category": "preload" }
            ])
        );
    }

    #[test]
    fn head_returns_the_same_resource_headers_without_a_body() {
        let runtime = FrameSessionRuntime::default();
        let session = runtime.start("ui/index.html", reader()).unwrap();
        let response = request(&session.url, "HEAD", &route(&session.url), &[]);
        let split = response
            .windows(4)
            .position(|value| value == b"\r\n\r\n")
            .unwrap();

        assert!(response_text(&response).starts_with("HTTP/1.1 200 OK\r\n"));
        assert_eq!(&response[split + 4..], b"");
    }

    #[test]
    fn serves_declared_assets_and_rejects_unauthorized_or_unsafe_requests() {
        let runtime = FrameSessionRuntime::default();
        let session = runtime.start("ui/index.html", reader()).unwrap();
        let entry = request(&session.url, "GET", &route(&session.url), &[]);
        let entry = response_text(&entry);
        let cookie = entry
            .lines()
            .find_map(|line| line.strip_prefix("Set-Cookie: "))
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        let asset = request(
            &session.url,
            "GET",
            "/ui/assets/app.js",
            &[("Cookie", cookie)],
        );
        assert!(response_text(&asset).starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(response_text(&asset).ends_with("globalThis.loaded = true;"));

        let missing_token = request(&session.url, "GET", "/ui/assets/app.js", &[]);
        assert!(response_text(&missing_token).starts_with("HTTP/1.1 403 Forbidden\r\n"));
        let traversal = request(&session.url, "GET", "/%2e%2e/secret", &[("Cookie", cookie)]);
        assert!(response_text(&traversal).starts_with("HTTP/1.1 400 Bad Request\r\n"));
        let undeclared = request(
            &session.url,
            "GET",
            "/ui/private.txt",
            &[("Cookie", cookie)],
        );
        assert!(response_text(&undeclared).starts_with("HTTP/1.1 404 Not Found\r\n"));
        let post = request(&session.url, "POST", &route(&session.url), &[]);
        assert!(response_text(&post).starts_with("HTTP/1.1 405 Method Not Allowed\r\n"));
    }

    #[test]
    fn revoking_a_session_stops_serving_its_url_and_is_idempotent() {
        let runtime = FrameSessionRuntime::default();
        let session = runtime.start("ui/index.html", reader()).unwrap();

        assert!(runtime.revoke(&session.session_id));
        assert!(!runtime.revoke(&session.session_id));
        assert!(TcpStream::connect(
            url::Url::parse(&session.url)
                .unwrap()
                .socket_addrs(|| None)
                .unwrap()[0]
        )
        .is_err());
    }
    #[test]
    fn reserved_resource_namespace_never_reads_signed_assets() {
        let ordinary = reader();
        let assets: FrameAssetReader = Arc::new(move |relative| {
            if relative.starts_with("__host_resources/") {
                return Ok(PluginAsset {
                    bytes: b"must not serve".to_vec(),
                    content_type: "text/plain",
                });
            }
            ordinary(relative)
        });
        let runtime = FrameSessionRuntime::default();
        let session = runtime.start("ui/index.html", assets).unwrap();
        let prefix = route(&session.url)
            .strip_suffix("ui/index.html")
            .unwrap()
            .to_string();
        let response = request(
            &session.url,
            "GET",
            &format!("{prefix}__host_resources/known"),
            &[],
        );
        assert!(response_text(&response).starts_with("HTTP/1.1 404 Not Found\r\n"));
        runtime.revoke(&session.session_id);
    }

    fn register_video(
        runtime: &FrameSessionRuntime,
        session: &str,
        root: &std::path::Path,
        valid: super::super::frame_resource::ResourceValidity,
    ) -> super::super::frame_resource::PublicFrameResource {
        let verified = verified_video(root, valid);
        runtime
            .register_resource(
                session,
                "com.attson.image",
                "1.0.0",
                verified,
                runtime
                    .resource_revision(session, "com.attson.image")
                    .unwrap(),
            )
            .unwrap()
    }
    fn verified_video(
        root: &std::path::Path,
        valid: super::super::frame_resource::ResourceValidity,
    ) -> super::super::frame_resource::VerifiedResource {
        let descriptor = serde_json::from_value::<
            super::super::frame_resource::PrivateResourceDescriptor,
        >(serde_json::json!({
            "resourceId":"video-1", "path": root.join("video"), "mime":"video/mp4", "byteLength":10,
            "generation":"service-generation", "expiresAtMs":u64::MAX
        }))
        .unwrap();
        descriptor.verify(root, "video-1", 0, valid).unwrap()
    }
    fn pending_resource_survives_unrelated_release(service_event: bool) {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("video"), b"0123456789").unwrap();
        let runtime = FrameSessionRuntime::default();
        let session = runtime
            .start_scoped("com.attson.image", "1.0.0", "ui/index.html", reader())
            .unwrap();
        let revision = runtime
            .resource_revision(&session.session_id, "com.attson.image")
            .unwrap();
        let pending = verified_video(root.path(), Arc::new(|| true));
        if service_event {
            runtime.release_app_resource("com.attson.image", "previous-capture");
        } else {
            runtime
                .release_resource(
                    &session.session_id,
                    "com.attson.image",
                    "1.0.0",
                    "previous-capture",
                )
                .unwrap();
        }
        let registered = runtime.register_resource(
            &session.session_id,
            "com.attson.image",
            "1.0.0",
            pending,
            revision,
        );
        assert!(
            registered.is_ok(),
            "releasing the previous capture rejected the new background"
        );
        let resource = registered.unwrap();
        let bytes = request(&resource.url, "GET", &route(&resource.url), &[]);
        let response = response_text(&bytes);
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(response.ends_with("0123456789"));
        runtime.revoke(&session.session_id);
    }

    #[test]
    fn previous_capture_service_release_preserves_pending_background() {
        pending_resource_survives_unrelated_release(true);
    }

    #[test]
    fn previous_capture_frame_release_preserves_pending_background() {
        pending_resource_survives_unrelated_release(false);
    }

    #[test]
    fn service_release_and_app_revocation_block_pending_registration() {
        for revoke_all in [false, true] {
            let root = tempfile::tempdir().unwrap();
            std::fs::write(root.path().join("video"), b"0123456789").unwrap();
            let runtime = FrameSessionRuntime::default();
            let session = runtime
                .start_scoped("com.attson.image", "1.0.0", "ui/index.html", reader())
                .unwrap();
            let revision = runtime
                .resource_revision(&session.session_id, "com.attson.image")
                .unwrap();
            let pending = verified_video(root.path(), Arc::new(|| true));
            if revoke_all {
                runtime.revoke_app_resources("com.attson.image");
            } else {
                runtime.release_app_resource("com.attson.image", "video-1");
            }
            assert!(runtime
                .register_resource(
                    &session.session_id,
                    "com.attson.image",
                    "1.0.0",
                    pending,
                    revision,
                )
                .is_err());
            runtime.revoke(&session.session_id);
        }
    }

    #[test]
    fn release_invalidates_pending_registration_recovers_capacity_and_obeys_service_scope() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("video"), b"0123456789").unwrap();
        let runtime = FrameSessionRuntime::default();
        let session = runtime
            .start_scoped("com.attson.image", "1.0.0", "ui/index.html", reader())
            .unwrap();
        let other = runtime
            .start_scoped("com.attson.image", "1.0.0", "ui/index.html", reader())
            .unwrap();
        let unrelated = runtime
            .start_scoped("other.app", "1.0.0", "ui/index.html", reader())
            .unwrap();
        let resources: Vec<_> = (0..128)
            .map(|_| {
                register_video(
                    &runtime,
                    &session.session_id,
                    root.path(),
                    Arc::new(|| true),
                )
            })
            .collect();
        let other_resource =
            register_video(&runtime, &other.session_id, root.path(), Arc::new(|| true));
        let unrelated_resource = runtime
            .register_resource(
                &unrelated.session_id,
                "other.app",
                "1.0.0",
                verified_video(root.path(), Arc::new(|| true)),
                0,
            )
            .unwrap();
        let revision = runtime
            .resource_revision(&session.session_id, "com.attson.image")
            .unwrap();
        let late = verified_video(root.path(), Arc::new(|| true));
        runtime
            .release_resource(&session.session_id, "com.attson.image", "1.0.0", "video-1")
            .unwrap();
        for resource in [&resources[0], &resources[127]] {
            assert!(
                response_text(&request(&resource.url, "GET", &route(&resource.url), &[]))
                    .starts_with("HTTP/1.1 404 Not Found\r\n")
            );
        }
        assert!(response_text(&request(
            &other_resource.url,
            "GET",
            &route(&other_resource.url),
            &[]
        ))
        .starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(
            runtime
                .register_resource(
                    &session.session_id,
                    "com.attson.image",
                    "1.0.0",
                    late,
                    revision
                )
                .is_err(),
            "a resolve started before release re-registered the resource"
        );
        let recovered: Vec<_> = (0..128)
            .map(|_| {
                register_video(
                    &runtime,
                    &session.session_id,
                    root.path(),
                    Arc::new(|| true),
                )
            })
            .collect();
        runtime.release_app_resource("com.attson.image", "video-1");
        for resource in [&recovered[0], &recovered[127], &other_resource] {
            assert!(
                response_text(&request(&resource.url, "GET", &route(&resource.url), &[]))
                    .starts_with("HTTP/1.1 404 Not Found\r\n")
            );
        }
        assert!(response_text(&request(
            &unrelated_resource.url,
            "GET",
            &route(&unrelated_resource.url),
            &[]
        ))
        .starts_with("HTTP/1.1 200 OK\r\n"));
        runtime.revoke(&session.session_id);
        runtime.revoke(&other.session_id);
        runtime.revoke(&unrelated.session_id);
    }

    #[test]
    fn registration_reclaims_invalid_resources_before_enforcing_capacity() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("video"), b"0123456789").unwrap();
        let runtime = FrameSessionRuntime::default();
        let session = runtime
            .start_scoped("com.attson.image", "1.0.0", "ui/index.html", reader())
            .unwrap();
        let valid = Arc::new(std::sync::atomic::AtomicBool::new(true));
        for _ in 0..128 {
            let valid = valid.clone();
            register_video(
                &runtime,
                &session.session_id,
                root.path(),
                Arc::new(move || valid.load(std::sync::atomic::Ordering::Acquire)),
            );
        }

        valid.store(false, std::sync::atomic::Ordering::Release);
        assert!(runtime
            .register_resource(
                &session.session_id,
                "com.attson.image",
                "1.0.0",
                verified_video(root.path(), Arc::new(|| true)),
                runtime
                    .resource_revision(&session.session_id, "com.attson.image")
                    .unwrap(),
            )
            .is_ok());
        runtime.revoke(&session.session_id);
    }

    #[test]
    fn registration_keeps_the_limit_for_current_resources() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("video"), b"0123456789").unwrap();
        let runtime = FrameSessionRuntime::default();
        let session = runtime
            .start_scoped("com.attson.image", "1.0.0", "ui/index.html", reader())
            .unwrap();
        for _ in 0..128 {
            register_video(
                &runtime,
                &session.session_id,
                root.path(),
                Arc::new(|| true),
            );
        }

        assert!(runtime
            .register_resource(
                &session.session_id,
                "com.attson.image",
                "1.0.0",
                verified_video(root.path(), Arc::new(|| true)),
                runtime
                    .resource_revision(&session.session_id, "com.attson.image")
                    .unwrap(),
            )
            .is_err());
        runtime.revoke(&session.session_id);
    }

    #[test]
    fn registration_preserves_inflight_resources_without_waiting_for_their_lock() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("video"), b"0123456789").unwrap();
        let runtime = FrameSessionRuntime::default();
        let session = runtime
            .start_scoped("com.attson.image", "1.0.0", "ui/index.html", reader())
            .unwrap();
        let block = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let blocked = block.clone();
        let (started, seen) = std::sync::mpsc::channel();
        let (resume, resumed) = std::sync::mpsc::channel();
        let resumed = Arc::new(std::sync::Mutex::new(resumed));
        let wait = resumed.clone();
        let inflight = register_video(
            &runtime,
            &session.session_id,
            root.path(),
            Arc::new(move || {
                if blocked.swap(false, std::sync::atomic::Ordering::AcqRel) {
                    let _ = started.send(());
                    let _ = wait.lock().unwrap().recv();
                }
                true
            }),
        );
        let current = Arc::new(std::sync::atomic::AtomicBool::new(true));
        for _ in 0..127 {
            let current = current.clone();
            register_video(
                &runtime,
                &session.session_id,
                root.path(),
                Arc::new(move || current.load(std::sync::atomic::Ordering::Acquire)),
            );
        }
        current.store(false, std::sync::atomic::Ordering::Release);
        block.store(true, std::sync::atomic::Ordering::Release);
        let url = inflight.url.clone();
        let request_thread = std::thread::spawn(move || request(&url, "GET", &route(&url), &[]));
        seen.recv_timeout(std::time::Duration::from_secs(1))
            .unwrap();

        let before = std::time::Instant::now();
        let registered = runtime.register_resource(
            &session.session_id,
            "com.attson.image",
            "1.0.0",
            verified_video(root.path(), Arc::new(|| true)),
            runtime
                .resource_revision(&session.session_id, "com.attson.image")
                .unwrap(),
        );
        assert!(registered.is_ok());
        assert!(before.elapsed() < std::time::Duration::from_millis(500));

        let _ = resume.send(());
        assert!(response_text(&request_thread.join().unwrap()).starts_with("HTTP/1.1 200 OK"));
        runtime.revoke(&session.session_id);
    }

    #[test]
    fn concurrent_registration_never_exceeds_the_session_capacity() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("video"), b"0123456789").unwrap();
        let runtime = FrameSessionRuntime::default();
        let session = runtime
            .start_scoped("com.attson.image", "1.0.0", "ui/index.html", reader())
            .unwrap();
        for _ in 0..120 {
            register_video(
                &runtime,
                &session.session_id,
                root.path(),
                Arc::new(|| true),
            );
        }
        let workers = (0..32)
            .map(|_| {
                let runtime = runtime.clone();
                let session_id = session.session_id.clone();
                let root = root.path().to_path_buf();
                std::thread::spawn(move || {
                    runtime
                        .register_resource(
                            &session_id,
                            "com.attson.image",
                            "1.0.0",
                            verified_video(&root, Arc::new(|| true)),
                            0,
                        )
                        .is_ok()
                })
            })
            .collect::<Vec<_>>();
        let registered = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .filter(|registered| *registered)
            .count();

        assert_eq!(registered, 8);
        let sessions = runtime.sessions.lock().unwrap();
        assert_eq!(
            sessions
                .get(&session.session_id)
                .unwrap()
                .resources
                .read()
                .unwrap()
                .len(),
            128
        );
        drop(sessions);
        runtime.revoke(&session.session_id);
    }

    #[test]
    fn releases_during_validation_obey_the_final_registration_watermark() {
        for action in ["unrelated", "target", "revoke"] {
            let root = tempfile::tempdir().unwrap();
            std::fs::write(root.path().join("video"), b"0123456789").unwrap();
            let runtime = FrameSessionRuntime::default();
            let session = runtime
                .start_scoped("com.attson.image", "1.0.0", "ui/index.html", reader())
                .unwrap();
            let block = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let blocked = block.clone();
            let (started, seen) = std::sync::mpsc::channel();
            let (resume, resumed) = std::sync::mpsc::channel();
            let resumed = std::sync::Mutex::new(resumed);
            let pending = verified_video(
                root.path(),
                Arc::new(move || {
                    if blocked.swap(false, std::sync::atomic::Ordering::AcqRel) {
                        let _ = started.send(());
                        let _ = resumed.lock().unwrap().recv();
                    }
                    true
                }),
            );
            let revision = runtime
                .resource_revision(&session.session_id, "com.attson.image")
                .unwrap();
            block.store(true, std::sync::atomic::Ordering::Release);
            let register_runtime = runtime.clone();
            let session_id = session.session_id.clone();
            let registration = std::thread::spawn(move || {
                register_runtime.register_resource(
                    &session_id,
                    "com.attson.image",
                    "1.0.0",
                    pending,
                    revision,
                )
            });
            seen.recv_timeout(std::time::Duration::from_secs(1))
                .unwrap();

            let update_runtime = runtime.clone();
            let update_session_id = session.session_id.clone();
            let (updated, update_complete) = std::sync::mpsc::channel();
            let update = std::thread::spawn(move || {
                match action {
                    "unrelated" => update_runtime
                        .release_resource(
                            &update_session_id,
                            "com.attson.image",
                            "1.0.0",
                            "previous-capture",
                        )
                        .unwrap(),
                    "target" => update_runtime
                        .release_resource(
                            &update_session_id,
                            "com.attson.image",
                            "1.0.0",
                            "video-1",
                        )
                        .unwrap(),
                    "revoke" => update_runtime.revoke_app_resources("com.attson.image"),
                    _ => unreachable!(),
                }
                let _ = updated.send(());
            });
            let update_result =
                update_complete.recv_timeout(std::time::Duration::from_millis(500));
            let _ = resume.send(());
            update.join().unwrap();
            assert!(
                update_result.is_ok(),
                "{action} waited for pending resource validation"
            );
            let registered = registration.join().unwrap();
            assert_eq!(
                registered.is_ok(),
                action == "unrelated",
                "unexpected registration result after {action}"
            );
            runtime.revoke(&session.session_id);
        }
    }

    #[test]
    fn resources_are_random_same_origin_scoped_and_support_head_and_bounded_ranges() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("video"), b"0123456789").unwrap();
        let runtime = FrameSessionRuntime::default();
        let session = runtime
            .start_scoped("com.attson.image", "1.0.0", "ui/index.html", reader())
            .unwrap();
        let other = runtime
            .start_scoped("com.attson.image", "1.0.0", "ui/index.html", reader())
            .unwrap();
        let a = register_video(
            &runtime,
            &session.session_id,
            root.path(),
            Arc::new(|| true),
        );
        let b = register_video(
            &runtime,
            &session.session_id,
            root.path(),
            Arc::new(|| true),
        );
        assert_ne!(a.url, b.url);
        assert_eq!(
            url::Url::parse(&a.url).unwrap().origin(),
            url::Url::parse(&session.url).unwrap().origin()
        );
        assert!(!serde_json::to_string(&a)
            .unwrap()
            .contains(&root.path().to_string_lossy().to_string()));
        let full = request(&a.url, "GET", &route(&a.url), &[]);
        let full = response_text(&full);
        assert!(full.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(full.ends_with("0123456789"));
        for header in [
            "Content-Type: video/mp4\r\n",
            "Cache-Control: no-store\r\n",
            "X-Content-Type-Options: nosniff\r\n",
            "Accept-Ranges: bytes\r\n",
        ] {
            assert!(full.contains(header));
        }
        let head = request(&a.url, "HEAD", &route(&a.url), &[]);
        assert!(response_text(&head).ends_with("\r\n\r\n"));
        assert!(response_text(&head).contains("Content-Length: 10\r\n"));
        for (range, body, content_range) in [
            ("bytes=2-5", "2345", "bytes 2-5/10"),
            ("bytes=8-", "89", "bytes 8-9/10"),
            ("bytes=-3", "789", "bytes 7-9/10"),
        ] {
            let response = request(&a.url, "GET", &route(&a.url), &[("Range", range)]);
            let response = response_text(&response);
            assert!(response.starts_with("HTTP/1.1 206 Partial Content\r\n"));
            assert!(response.ends_with(body));
            assert!(response.contains(&format!("Content-Range: {content_range}\r\n")));
        }
        for range in [
            "bytes=0-1,4-5",
            "bytes=10-",
            "bytes=8-2",
            "bytes=-0",
            "bytes=0-999999999999999999999",
            "items=0-1",
            "bytes=",
            "bytes=0-10485760",
        ] {
            let response = request(&a.url, "GET", &route(&a.url), &[("Range", range)]);
            assert!(
                response_text(&response).starts_with("HTTP/1.1 416 Range Not Satisfiable\r\n"),
                "{range}"
            );
        }
        let duplicate = request(
            &a.url,
            "GET",
            &route(&a.url),
            &[("Range", "bytes=0-1"), ("Range", "bytes=3-4")],
        );
        assert!(response_text(&duplicate).starts_with("HTTP/1.1 416 Range Not Satisfiable\r\n"));
        let cross = request(&other.url, "GET", &route(&a.url), &[]);
        assert!(response_text(&cross).starts_with("HTTP/1.1 403 Forbidden\r\n"));
        runtime.revoke(&session.session_id);
        runtime.revoke(&other.session_id);
    }
    #[test]
    fn resources_die_on_release_app_invalidation_and_service_generation_change() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("video"), b"0123456789").unwrap();
        let runtime = FrameSessionRuntime::default();
        let session = runtime
            .start_scoped("com.attson.image", "1.0.0", "ui/index.html", reader())
            .unwrap();
        let current = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let check = current.clone();
        let a = register_video(
            &runtime,
            &session.session_id,
            root.path(),
            Arc::new(move || check.load(std::sync::atomic::Ordering::Acquire)),
        );
        current.store(false, std::sync::atomic::Ordering::Release);
        assert!(response_text(&request(&a.url, "GET", &route(&a.url), &[]))
            .starts_with("HTTP/1.1 410 Gone\r\n"));
        let b = register_video(
            &runtime,
            &session.session_id,
            root.path(),
            Arc::new(|| true),
        );
        runtime
            .release_resource(&session.session_id, "com.attson.image", "1.0.0", "video-1")
            .unwrap();
        assert!(response_text(&request(&b.url, "GET", &route(&b.url), &[]))
            .starts_with("HTTP/1.1 404 Not Found\r\n"));
        let c = register_video(
            &runtime,
            &session.session_id,
            root.path(),
            Arc::new(|| true),
        );
        runtime.revoke_app_resources("com.attson.image");
        assert!(response_text(&request(&c.url, "GET", &route(&c.url), &[]))
            .starts_with("HTTP/1.1 404 Not Found\r\n"));
        let d = register_video(
            &runtime,
            &session.session_id,
            root.path(),
            Arc::new(|| true),
        );
        std::fs::remove_file(root.path().join("video")).unwrap();
        assert!(response_text(&request(&d.url, "GET", &route(&d.url), &[]))
            .starts_with("HTTP/1.1 410 Gone\r\n"));
        assert!(runtime
            .release_resource(&session.session_id, "com.attson.image", "2.0.0", "video-1")
            .is_err());
        assert!(runtime
            .release_resource(&session.session_id, "another.app", "1.0.0", "video-1")
            .is_err());
        runtime.revoke(&session.session_id);
    }

    #[test]
    #[cfg(unix)]
    fn moving_resources_outside_and_symlinking_back_permanently_revokes_urls() {
        for directory in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let outside = tempfile::tempdir().unwrap();
            let media = root.path().join("media");
            std::fs::create_dir(&media).unwrap();
            std::fs::write(media.join("video"), b"0123456789").unwrap();
            let runtime = FrameSessionRuntime::default();
            let session = runtime
                .start_scoped("com.attson.image", "1.0.0", "ui/index.html", reader())
                .unwrap();
            let resource = register_video(&runtime, &session.session_id, &media, Arc::new(|| true));
            let original = if directory {
                media.clone()
            } else {
                media.join("video")
            };
            let moved = outside.path().join("moved");
            std::fs::rename(&original, &moved).unwrap();
            std::os::unix::fs::symlink(&moved, &original).unwrap();
            assert!(
                response_text(&request(&resource.url, "GET", &route(&resource.url), &[]))
                    .starts_with("HTTP/1.1 410 Gone\r\n"),
                "outside binding must never serve"
            );
            std::fs::remove_file(&original).unwrap();
            std::fs::rename(&moved, &original).unwrap();
            assert!(
                response_text(&request(&resource.url, "GET", &route(&resource.url), &[]))
                    .starts_with("HTTP/1.1 410 Gone\r\n"),
                "restoring the binding cannot revive a URL"
            );
            runtime.revoke(&session.session_id);
        }
    }

    #[test]
    #[cfg(unix)]
    fn binding_changes_after_read_discard_buffered_bytes_and_permanently_revoke() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let path = root.path().join("video");
        std::fs::write(&path, b"0123456789").unwrap();
        let cursor = Arc::new(std::sync::Mutex::new(None::<std::fs::File>));
        let observed = cursor.clone();
        let moved = outside.path().join("moved");
        let original = path.clone();
        let validity = Arc::new(move || {
            let mut cursor = observed.lock().unwrap();
            if cursor
                .as_mut()
                .is_some_and(|file| std::io::Seek::stream_position(file).unwrap() > 0)
                && !moved.exists()
            {
                std::fs::rename(&original, &moved).unwrap();
                std::os::unix::fs::symlink(&moved, &original).unwrap();
            }
            true
        });
        let descriptor = serde_json::from_value::<
            super::super::frame_resource::PrivateResourceDescriptor,
        >(serde_json::json!({
            "resourceId":"video-1", "path":path, "mime":"video/mp4", "byteLength":10,
            "generation":"service-1", "expiresAtMs":u64::MAX
        }))
        .unwrap();
        let verified = descriptor
            .verify(root.path(), "video-1", 0, validity)
            .unwrap();
        *cursor.lock().unwrap() = Some(verified.file.try_clone().unwrap());
        let runtime = FrameSessionRuntime::default();
        let session = runtime
            .start_scoped("com.attson.image", "1.0.0", "ui/index.html", reader())
            .unwrap();
        let resource = runtime
            .register_resource(
                &session.session_id,
                "com.attson.image",
                "1.0.0",
                verified,
                runtime
                    .resource_revision(&session.session_id, "com.attson.image")
                    .unwrap(),
            )
            .unwrap();
        let url = url::Url::parse(&resource.url).unwrap();
        let mut socket = TcpStream::connect(url.socket_addrs(|| None).unwrap()[0]).unwrap();
        write!(
            socket,
            "GET {} HTTP/1.1\r\nHost: {}:{}\r\n\r\n",
            url.path(),
            url.host_str().unwrap(),
            url.port().unwrap()
        )
        .unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(
            response.ends_with("\r\n\r\n"),
            "changed bindings must discard bytes before writing them"
        );
        std::fs::remove_file(&path).unwrap();
        std::fs::rename(outside.path().join("moved"), &path).unwrap();
        assert!(
            response_text(&request(&resource.url, "GET", &route(&resource.url), &[]))
                .starts_with("HTTP/1.1 410 Gone\r\n")
        );
        runtime.revoke(&session.session_id);
    }

    #[test]
    fn resource_head_errors_have_headers_without_a_body() {
        let runtime = FrameSessionRuntime::default();
        let session = runtime
            .start_scoped("com.attson.image", "1.0.0", "ui/index.html", reader())
            .unwrap();
        let prefix = route(&session.url)
            .strip_suffix("ui/index.html")
            .unwrap()
            .to_string();
        let missing = request(
            &session.url,
            "HEAD",
            &format!("{prefix}__host_resources/unknown"),
            &[],
        );
        assert!(response_text(&missing).starts_with("HTTP/1.1 404 Not Found\r\n"));
        assert!(response_text(&missing).ends_with("\r\n\r\n"));
        runtime.revoke(&session.session_id);
    }

    #[test]
    fn releasing_a_resource_does_not_wait_for_an_inflight_validation() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("video"), b"0123456789").unwrap();
        let runtime = FrameSessionRuntime::default();
        let session = runtime
            .start_scoped("com.attson.image", "1.0.0", "ui/index.html", reader())
            .unwrap();
        let block = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let blocked = block.clone();
        let (started, seen) = std::sync::mpsc::channel();
        let (resume, resumed) = std::sync::mpsc::channel();
        let resumed = std::sync::Mutex::new(resumed);
        let resource = register_video(
            &runtime,
            &session.session_id,
            root.path(),
            Arc::new(move || {
                if blocked.swap(false, std::sync::atomic::Ordering::AcqRel) {
                    let _ = started.send(());
                    let _ = resumed.lock().unwrap().recv();
                }
                true
            }),
        );
        block.store(true, std::sync::atomic::Ordering::Release);
        let url = url::Url::parse(&resource.url).unwrap();
        let mut socket = TcpStream::connect(url.socket_addrs(|| None).unwrap()[0]).unwrap();
        write!(
            socket,
            "GET {} HTTP/1.1\r\nHost: {}:{}\r\n\r\n",
            url.path(),
            url.host_str().unwrap(),
            url.port().unwrap()
        )
        .unwrap();
        seen.recv_timeout(std::time::Duration::from_secs(1))
            .unwrap();
        let (sent, received) = std::sync::mpsc::channel();
        let release = runtime.clone();
        let id = session.session_id.clone();
        let worker = std::thread::spawn(move || {
            let result = release.release_resource(&id, "com.attson.image", "1.0.0", "video-1");
            let _ = sent.send(result);
        });
        let completed = received.recv_timeout(std::time::Duration::from_millis(500));
        let _ = resume.send(());
        drop(socket);
        worker.join().unwrap();
        assert!(
            response_text(&request(&resource.url, "GET", &route(&resource.url), &[]))
                .starts_with("HTTP/1.1 404 Not Found\r\n")
        );
        runtime.revoke(&session.session_id);
        assert!(
            completed.is_ok(),
            "resource release waited for inflight validation"
        );
    }

    #[test]
    fn reserved_stream_namespace_preserves_csp_enforces_app_scope_and_never_reads_signed_assets() {
        let ordinary = reader();
        let assets: FrameAssetReader = Arc::new(move |relative| {
            if relative.starts_with("__host_streams/") {
                return Ok(PluginAsset {
                    bytes: b"must not serve".to_vec(),
                    content_type: "text/plain",
                });
            }
            ordinary(relative)
        });
        let runtime = FrameSessionRuntime::default();
        let session = runtime
            .start_scoped("com.attson.video", "0.1.0", "ui/index.html", assets)
            .unwrap();
        let csp = super::entry_csp_with_nonce(&session.launch_token);
        assert!(csp.contains("media-src 'self' blob:"));
        assert!(!csp.contains("https:"));

        let prefix = route(&session.url)
            .strip_suffix("ui/index.html")
            .unwrap()
            .to_string();
        let missing = request(
            &session.url,
            "GET",
            &format!("{prefix}__host_streams/00000000-0000-4000-8000-000000000001"),
            &[],
        );
        assert!(response_text(&missing).starts_with("HTTP/1.1 404 Not Found\r\n"));

        let verified = super::VerifiedPreviewStream::validate(
            "https://v95-aw-web.douyinvod.com/clip.mp4",
            Some("douyin".into()),
        )
        .unwrap();
        assert!(runtime
            .register_stream(&session.session_id, "com.attson.other", verified.clone())
            .is_err());

        let handle = runtime
            .register_stream(&session.session_id, "com.attson.video", verified)
            .unwrap();
        let parsed_session = url::Url::parse(&session.url).unwrap();
        let parsed_stream = url::Url::parse(&handle.stream_url).unwrap();
        assert_eq!(parsed_stream.origin(), parsed_session.origin());
        assert!(parsed_stream.path().contains("/__host_streams/"));

        runtime
            .release_stream(&session.session_id, "com.attson.video", &handle.stream_id)
            .unwrap();
        let after_release = request(&handle.stream_url, "GET", &route(&handle.stream_url), &[]);
        assert!(response_text(&after_release).starts_with("HTTP/1.1 404 Not Found\r\n"));

        assert!(runtime.revoke(&session.session_id));
    }

    #[test]
    fn revoking_session_does_not_deadlock_while_stream_is_inflight() {
        let upstream_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let upstream_addr = upstream_listener.local_addr().unwrap();
        let (chunk_sent_tx, chunk_sent_rx) = std::sync::mpsc::channel();
        let (resume_tx, resume_rx) = std::sync::mpsc::channel();

        let upstream_thread = std::thread::spawn(move || {
            let (mut conn, _) = upstream_listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = conn.read(&mut buf);
            let _ = conn.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\nFIRST\r\n",
            );
            let _ = conn.flush();
            let _ = chunk_sent_tx.send(());
            let _ = resume_rx.recv_timeout(std::time::Duration::from_secs(3));
            let _ = conn.write_all(b"6\r\nSECOND\r\n0\r\n\r\n");
            let _ = conn.flush();
        });

        let runtime = FrameSessionRuntime::default();
        let session = runtime
            .start_scoped("com.attson.video", "0.1.0", "ui/index.html", reader())
            .unwrap();
        let verified = super::VerifiedPreviewStream::validate_loopback_for_tests(
            &format!("http://{upstream_addr}/slow"),
            Some("douyin".into()),
        )
        .unwrap();
        let handle = runtime
            .register_stream(&session.session_id, "com.attson.video", verified)
            .unwrap();

        let stream_url = url::Url::parse(&handle.stream_url).unwrap();
        let mut client =
            TcpStream::connect(stream_url.socket_addrs(|| None).unwrap()[0]).unwrap();
        write!(
            client,
            "GET {} HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\n\r\n",
            stream_url.path(),
            stream_url.host_str().unwrap(),
            stream_url.port().unwrap()
        )
        .unwrap();

        let (first_received_tx, first_received_rx) = std::sync::mpsc::channel();
        let reader_thread = std::thread::spawn(move || {
            let mut out = Vec::new();
            let mut buf = [0u8; 512];
            let mut notified = false;
            loop {
                match client.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        out.extend_from_slice(&buf[..n]);
                        if !notified && out.windows(5).any(|w| w == b"FIRST") {
                            notified = true;
                            let _ = first_received_tx.send(());
                        }
                    }
                    Err(_) => break,
                }
            }
            String::from_utf8_lossy(&out).into_owned()
        });

        chunk_sent_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        first_received_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();

        let (revoke_done_tx, revoke_done_rx) = std::sync::mpsc::channel();
        let revoke_runtime = runtime.clone();
        let session_id = session.session_id.clone();
        let revoke_thread = std::thread::spawn(move || {
            let ok = revoke_runtime.revoke(&session_id);
            let _ = revoke_done_tx.send(ok);
        });

        // Must complete promptly without waiting for the in-flight stream to finish!
        let revoked = revoke_done_rx
            .recv_timeout(std::time::Duration::from_millis(500))
            .expect("revoke deadlocked while __host_streams/ request was in flight");
        assert!(revoked);

        let _ = resume_tx.send(());
        revoke_thread.join().unwrap();
        upstream_thread.join().unwrap();
        let response = reader_thread.join().unwrap();
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
        assert!(
            !response.contains("SECOND"),
            "revoked stream must abort before forwarding trailing chunks: {response}"
        );
    }
}
