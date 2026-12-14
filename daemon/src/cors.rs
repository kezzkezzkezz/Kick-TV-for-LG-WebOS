//! Per-request origin / CSRF policy. No shared state: every decision is a pure function of the request.
use axum::http::{header, HeaderName, HeaderValue, Method, StatusCode};
use std::net::IpAddr;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OriginClass {
    /// No Origin header: curl, native code, top-level navigations.
    Absent,
    /// "null": the file:// TV app page in WebAppMgr (Chromium 68).
    Null,
    /// chrome|moz|safari-web-extension://id: kick-token-sync.
    Extension(String),
    /// Origin equals http(s)://<Host>: the companion page served by this daemon.
    SameOrigin(String),
    /// Any other web origin.
    Foreign(String),
}

pub fn is_extension_origin(o: &str) -> bool {
    let lower = o.to_ascii_lowercase();
    for p in ["chrome-extension://", "moz-extension://", "safari-web-extension://"] {
        if let Some(id) = lower.strip_prefix(p) {
            return (1..=80).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        }
    }
    false
}

fn strip_port(host: &str) -> &str {
    if let Some(rest) = host.strip_prefix('[') {
        return rest.split(']').next().unwrap_or("");
    }
    match host.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && !h.contains(':') => h,
        _ => host,
    }
}

/// DNS-rebinding guard: only IP literals, localhost, single-label and .local/.lan/.home.arpa names.
pub fn host_allowed(host: &str) -> bool {
    let h = strip_port(host.trim()).to_ascii_lowercase();
    if h.is_empty() {
        return false;
    }
    if h.parse::<IpAddr>().is_ok() || h == "localhost" {
        return true;
    }
    if !h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.') {
        return false;
    }
    !h.contains('.') || h.ends_with(".local") || h.ends_with(".lan") || h.ends_with(".home.arpa")
}

/// "null" (spec) or the file origins webOS WebAppMgr sends for packaged apps:
/// "file://" or "file://<appId>-webos" (seen live on webOS 5: "file://com.tvcontrol.kick-webos").
pub fn is_file_origin(o: &str) -> bool {
    if o == "null" {
        return true;
    }
    match o.strip_prefix("file://") {
        Some(rest) => rest.len() <= 128 && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_'),
        None => false,
    }
}

pub fn classify(origin: Option<&str>, host: Option<&str>) -> OriginClass {
    let Some(o) = origin else { return OriginClass::Absent };
    let o = o.trim();
    // "null" per spec; Chromium-based webOS WebAppMgr builds may serialise file:// pages as "file://".
    if is_file_origin(o) {
        return OriginClass::Null;
    }
    if is_extension_origin(o) {
        return OriginClass::Extension(o.to_string());
    }
    let authority = o.strip_prefix("http://").or_else(|| o.strip_prefix("https://"));
    if let (Some(a), Some(h)) = (authority, host) {
        if !a.contains('/') && a.eq_ignore_ascii_case(h.trim()) {
            return OriginClass::SameOrigin(o.to_string());
        }
    }
    OriginClass::Foreign(o.to_string())
}

/// Paths the file:// TV app may call with Origin: null.
pub fn tv_app_path(path: &str) -> bool {
    path.starts_with("/rpc/") || path == "/events" || path == "/health"
}

pub struct ReqInfo<'a> {
    pub method: &'a Method,
    pub path: &'a str,
    pub origin: Option<&'a str>,
    pub host: Option<&'a str>,
    pub content_type: Option<&'a str>,
    pub peer: Option<IpAddr>,
}

#[derive(Debug, PartialEq)]
pub enum Decision {
    Reject(StatusCode, &'static str),
    Preflight(Vec<(HeaderName, HeaderValue)>),
    Pass(Vec<(HeaderName, HeaderValue)>),
}

pub fn cors_headers(origin: HeaderValue) -> Vec<(HeaderName, HeaderValue)> {
    vec![
        (header::ACCESS_CONTROL_ALLOW_ORIGIN, origin),
        (header::VARY, HeaderValue::from_static("Origin")),
        (header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, POST, OPTIONS")),
        (header::ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("Content-Type, Accept")),
        (HeaderName::from_static("access-control-allow-private-network"), HeaderValue::from_static("true")),
        (header::ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("600")),
    ]
}

fn is_json(ct: Option<&str>) -> bool {
    ct.map(|c| c.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("application/json")).unwrap_or(false)
}

pub fn decide(r: &ReqInfo) -> Decision {
    use Decision::*;
    if let Some(h) = r.host {
        if !host_allowed(h) {
            return Reject(StatusCode::FORBIDDEN, "host not allowed");
        }
    }
    let class = classify(r.origin, r.host);
    let get_like = r.method == Method::GET || r.method == Method::HEAD;
    let allow: Option<HeaderValue> = match &class {
        OriginClass::Absent => None,
        OriginClass::Null => {
            let loopback = r.peer.map(crate::util::is_loopback).unwrap_or(false);
            if tv_app_path(r.path) && loopback {
                // Echo exactly what the browser sent ("null" or "file://"), or the CORS check fails.
                Some(r.origin.and_then(|o| HeaderValue::from_str(o.trim()).ok()).unwrap_or(HeaderValue::from_static("null")))
            } else if get_like {
                return Pass(vec![]);
            } else {
                return Reject(StatusCode::FORBIDDEN, "Origin null is only accepted from the TV itself on /rpc, /events and /health");
            }
        }
        OriginClass::Extension(o) | OriginClass::SameOrigin(o) => HeaderValue::from_str(o).ok(),
        OriginClass::Foreign(_) => {
            if get_like {
                // Readable only by curl-like clients: no CORS headers, so a browser cannot read the body.
                return Pass(vec![]);
            }
            return Reject(StatusCode::FORBIDDEN, "cross-site request blocked");
        }
    };
    if r.method == Method::OPTIONS {
        return match allow {
            Some(v) => Preflight(cors_headers(v)),
            None => Reject(StatusCode::NOT_FOUND, "no CORS for this origin"),
        };
    }
    if r.method == Method::POST && !is_json(r.content_type) {
        return Reject(StatusCode::UNSUPPORTED_MEDIA_TYPE, "POST bodies must be Content-Type: application/json");
    }
    Pass(allow.map(cors_headers).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOOP: &str = "127.0.0.1";
    const LAN: &str = "10.1.1.86";

    fn d(method: Method, path: &str, origin: Option<&str>, ct: Option<&str>, peer: &str) -> Decision {
        decide(&ReqInfo { method: &method, path, origin, host: Some("10.1.1.252:8787"), content_type: ct, peer: Some(peer.parse().unwrap()) })
    }
    fn acao(dec: &Decision) -> Option<String> {
        let hs = match dec {
            Decision::Preflight(h) | Decision::Pass(h) => h,
            _ => return None,
        };
        hs.iter().find(|(k, _)| k == header::ACCESS_CONTROL_ALLOW_ORIGIN).map(|(_, v)| v.to_str().unwrap().to_string())
    }
    const EXT: &str = "chrome-extension://abcdefghijklmnopabcdefghijklmnop";
    const JSON: Option<&str> = Some("application/json");

    #[test]
    fn extension_preflight_and_post() {
        let p = d(Method::OPTIONS, "/api/session", Some(EXT), None, LAN);
        assert!(matches!(p, Decision::Preflight(_)));
        assert_eq!(acao(&p).as_deref(), Some(EXT));
        let post = d(Method::POST, "/api/session", Some(EXT), JSON, LAN);
        assert_eq!(acao(&post).as_deref(), Some(EXT));
        assert!(is_extension_origin("moz-extension://1234-abcd"));
        assert!(!is_extension_origin("chrome-extension://bad/path"));
    }

    #[test]
    fn null_origin_only_from_loopback_on_tv_paths() {
        let p = d(Method::OPTIONS, "/rpc/status", Some("null"), None, LOOP);
        assert!(matches!(p, Decision::Preflight(_)));
        assert_eq!(acao(&p).as_deref(), Some("null"));
        assert_eq!(acao(&d(Method::POST, "/rpc/getState", Some("null"), JSON, LOOP)).as_deref(), Some("null"));
        assert_eq!(acao(&d(Method::GET, "/events", Some("null"), None, LOOP)).as_deref(), Some("null"));
        assert_eq!(acao(&d(Method::POST, "/rpc/getState", Some("file://"), JSON, LOOP)).as_deref(), Some("file://"));
        assert_eq!(acao(&d(Method::GET, "/events", Some("file://"), None, LOOP)).as_deref(), Some("file://"));
        assert!(matches!(d(Method::POST, "/rpc/getState", Some("file://"), JSON, LAN), Decision::Reject(StatusCode::FORBIDDEN, _)));
        let w = Some("file://com.tvcontrol.kick-webos");
        assert_eq!(acao(&d(Method::POST, "/rpc/getState", w, JSON, LOOP)).as_deref(), w);
        assert_eq!(acao(&d(Method::OPTIONS, "/rpc/getState", w, None, LOOP)).as_deref(), w);
        assert!(matches!(d(Method::POST, "/rpc/getState", w, JSON, LAN), Decision::Reject(StatusCode::FORBIDDEN, _)));
        assert!(matches!(d(Method::POST, "/api/session", w, JSON, LOOP), Decision::Reject(StatusCode::FORBIDDEN, _)));
        assert!(matches!(d(Method::POST, "/rpc/getState", Some("file://evil/x"), JSON, LOOP), Decision::Reject(StatusCode::FORBIDDEN, _)));
        // sandboxed-iframe trick from another LAN device
        assert!(matches!(d(Method::POST, "/rpc/getState", Some("null"), JSON, LAN), Decision::Reject(StatusCode::FORBIDDEN, _)));
        assert!(matches!(d(Method::OPTIONS, "/rpc/getState", Some("null"), None, LAN), Decision::Reject(StatusCode::FORBIDDEN, _)));
        // null origin is not allowed to touch companion token routes even from loopback
        assert!(matches!(d(Method::POST, "/api/session", Some("null"), JSON, LOOP), Decision::Reject(StatusCode::FORBIDDEN, _)));
    }

    #[test]
    fn same_origin_and_no_origin_pass() {
        assert!(matches!(d(Method::POST, "/api/channels", Some("http://10.1.1.252:8787"), JSON, LAN), Decision::Pass(_)));
        assert_eq!(d(Method::POST, "/rpc/status", None, JSON, LAN), Decision::Pass(vec![]));
        assert_eq!(d(Method::GET, "/", None, None, LAN), Decision::Pass(vec![]));
    }

    #[test]
    fn evil_origin_is_blocked() {
        let evil = Some("https://attacker.example");
        assert!(matches!(d(Method::POST, "/api/session", evil, JSON, LAN), Decision::Reject(StatusCode::FORBIDDEN, _)));
        assert!(matches!(d(Method::POST, "/api/chat", evil, Some("text/plain"), LAN), Decision::Reject(StatusCode::FORBIDDEN, _)));
        assert!(matches!(d(Method::OPTIONS, "/rpc/sendChat", evil, None, LAN), Decision::Reject(StatusCode::FORBIDDEN, _)));
        // GETs pass but with no CORS headers, so the browser hides the response from the attacker
        assert_eq!(d(Method::GET, "/api/state", evil, None, LAN), Decision::Pass(vec![]));
        // look-alike of the TV origin
        assert!(matches!(d(Method::POST, "/api/session", Some("http://10.1.1.252:8787.attacker.example"), JSON, LAN), Decision::Reject(StatusCode::FORBIDDEN, _)));
    }

    #[test]
    fn post_requires_json_content_type() {
        assert!(matches!(d(Method::POST, "/api/session", None, Some("text/plain"), LAN), Decision::Reject(StatusCode::UNSUPPORTED_MEDIA_TYPE, _)));
        assert!(matches!(d(Method::POST, "/api/session", None, Some("application/x-www-form-urlencoded"), LAN), Decision::Reject(StatusCode::UNSUPPORTED_MEDIA_TYPE, _)));
        assert!(matches!(d(Method::POST, "/rpc/status", None, None, LAN), Decision::Reject(StatusCode::UNSUPPORTED_MEDIA_TYPE, _)));
        assert!(matches!(d(Method::POST, "/rpc/status", None, Some("application/json; charset=utf-8"), LAN), Decision::Pass(_)));
    }

    #[test]
    fn options_without_origin_is_404_like_node() {
        assert!(matches!(d(Method::OPTIONS, "/api/session", None, None, LAN), Decision::Reject(StatusCode::NOT_FOUND, _)));
    }

    #[test]
    fn dns_rebinding_hosts_are_rejected() {
        assert!(host_allowed("10.1.1.252:8787") && host_allowed("127.0.0.1") && host_allowed("localhost:18787"));
        assert!(host_allowed("[::1]:8787") && host_allowed("lgtv") && host_allowed("lgtv.local"));
        assert!(!host_allowed("rebind.attacker.example") && !host_allowed("evil.com:8787") && !host_allowed(""));
        let r = decide(&ReqInfo { method: &Method::GET, path: "/api/state", origin: None, host: Some("evil.com:8787"), content_type: None, peer: None });
        assert!(matches!(r, Decision::Reject(StatusCode::FORBIDDEN, _)));
    }
}
