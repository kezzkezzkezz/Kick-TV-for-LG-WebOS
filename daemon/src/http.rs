//! Router, CORS/CSRF guard middleware, /health and the /events SSE stream.
use crate::config::VERSION;
use crate::cors::{self, Decision, ReqInfo};
use crate::state::AppState;
use crate::{companion, img, rpc, util};
use axum::body::Bytes;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Request, State};
use std::sync::atomic::Ordering;
use axum::http::{header, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::stream::{self, Stream, StreamExt};
use serde_json::{json, Value};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;

pub fn json_resp(code: StatusCode, v: Value) -> Response {
    (code, [(header::CACHE_CONTROL, "no-store")], Json(v)).into_response()
}

/// Empty body -> {}. Anything else must be a JSON object (Content-Type is enforced by the guard).
pub fn parse_body(b: &Bytes) -> Result<Value, &'static str> {
    if b.iter().all(|c| c.is_ascii_whitespace()) {
        return Ok(json!({}));
    }
    match serde_json::from_slice::<Value>(b) {
        Ok(v @ Value::Object(_)) => Ok(v),
        Ok(_) => Err("body must be a JSON object"),
        Err(_) => Err("invalid JSON"),
    }
}

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/events", get(events))
        .route("/rpc/{method}", post(rpc::handle))
        .route("/", get(companion::page))
        .route("/index.html", get(companion::page))
        .route("/api/state", get(companion::api_state))
        .route("/api/debug", get(companion::api_debug))
        .route("/img", get(img::proxy))
        .route("/oauth/start", get(companion::oauth_start))
        .route("/oauth/callback", get(companion::oauth_callback))
        .route("/api/config", post(companion::api_config))
        .route("/api/oauth/paste", post(companion::api_oauth_paste))
        .route("/api/logout", post(companion::api_logout))
        .route("/api/session", post(companion::api_session))
        .route("/api/sync", post(companion::api_sync))
        .route("/api/channels", post(companion::api_channels))
        .route("/api/chat", post(companion::api_chat))
        .fallback(fallback)
        .layer(DefaultBodyLimit::max(65_536))
        .layer(middleware::from_fn_with_state(state.clone(), guard))
        .with_state(state)
}

async fn fallback(method: Method) -> Response {
    if method == Method::POST {
        json_resp(StatusCode::NOT_FOUND, json!({"ok": false, "error": "not found"}))
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

async fn guard(State(st): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let peer = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip());
    let (origin, host, ct) = {
        let hv = |n: header::HeaderName| req.headers().get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
        (hv(header::ORIGIN), hv(header::HOST), hv(header::CONTENT_TYPE))
    };
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let decision = cors::decide(&ReqInfo { method: &method, path: &path, origin: origin.as_deref(), host: host.as_deref(), content_type: ct.as_deref(), peer });
    match decision {
        Decision::Reject(code, msg) => {
            if st.rejects.fetch_add(1, Ordering::Relaxed) < 20 {
                st.log(format!("rejected {method} {path} origin={} -> {} ({msg})", origin.as_deref().unwrap_or("-"), code.as_u16()));
            }
            json_resp(code, json!({"ok": false, "returnValue": true, "error": msg}))
        }
        Decision::Preflight(hs) => {
            let mut r = StatusCode::NO_CONTENT.into_response();
            for (k, v) in hs {
                r.headers_mut().insert(k, v);
            }
            r
        }
        Decision::Pass(hs) => {
            let tv_app = origin.as_deref().map(|o| cors::is_file_origin(o.trim())).unwrap_or(false) && !hs.is_empty();
            let t0 = std::time::Instant::now();
            let mut r = next.run(req).await;
            if tv_app && method == Method::POST && path.starts_with("/rpc/") {
                if st.tv_rpc.fetch_add(1, Ordering::Relaxed) == 0 {
                    st.log(format!("first file:// TV-app request: POST {path} -> {}", r.status().as_u16()));
                }
                st.tv_rpc_us.fetch_add(t0.elapsed().as_micros() as u64, Ordering::Relaxed);
            } else if path == "/events" && (tv_app || (origin.is_none() && peer.map(util::is_loopback).unwrap_or(false))) {
                // WebAppMgr may send no Origin at all for EventSource from a packaged file:// app.
                let n = st.tv_sse.fetch_add(1, Ordering::Relaxed) + 1;
                if n <= 20 {
                    st.log(format!("TV-app EventSource connected to /events (#{n}, origin={}) -> {}", origin.as_deref().unwrap_or("-"), r.status().as_u16()));
                }
            }
            for (k, v) in hs {
                r.headers_mut().insert(k, v);
            }
            r
        }
    }
}

async fn health(State(s): State<Arc<AppState>>) -> Response {
    let (rev, saves, err) = {
        let g = s.lock();
        (g.rev, g.saves, g.last_save_error.clone())
    };
    let imgc = {
        let c = s.img.lock().unwrap_or_else(|e| e.into_inner());
        json!({"entries": c.len(), "bytes": c.bytes(), "maxBytes": img::TOTAL_MAX, "entryMaxBytes": img::ENTRY_MAX, "hits": c.hits, "misses": c.misses})
    };
    let n = s.tv_rpc.load(Ordering::Relaxed);
    let tv = json!({"rpc": n, "avgRpcMs": if n > 0 { (s.tv_rpc_us.load(Ordering::Relaxed) as f64 / n as f64 / 10.0).round() / 100.0 } else { 0.0 }, "sseConnects": s.tv_sse.load(Ordering::Relaxed)});
    json_resp(StatusCode::OK, json!({
        "ok": true, "status": "ok", "tvApp": tv, "daemon": "kick-daemon", "version": VERSION,
        "uptimeSec": s.started.elapsed().as_secs(), "rssKb": util::rss_kb(), "hwmKb": util::hwm_kb(),
        "rev": rev, "saves": saves, "lastSaveError": err,
        "bind": s.cfg.bind.to_string(), "dataPath": s.cfg.data.to_string_lossy(), "imgCache": imgc
    }))
}

/// Replaces the Luna heartbeat subscription: hello, then {event:"state",rev} / {event:"chatSent",text}.
/// A comment line every 15 s keeps proxies and the TV's EventSource from timing out.
async fn events(State(s): State<Arc<AppState>>) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rev = s.lock().rev;
    let hello = Event::default().data(json!({"event": "hello", "rev": rev, "subscribed": true}).to_string());
    let rx = s.events.subscribe();
    let sd = s.shutdown_tx.subscribe();
    let first = stream::once(async move { Ok::<_, Infallible>(hello) });
    let rest = stream::unfold((rx, sd), |(mut rx, mut sd)| async move {
        if *sd.borrow() {
            return None;
        }
        loop {
            tokio::select! {
                _ = sd.changed() => return None,
                m = rx.recv() => match m {
                    Ok(txt) => return Some((Ok(Event::default().data(txt)), (rx, sd))),
                    // Missed some events: force the page to refetch state.
                    Err(RecvError::Lagged(_)) => return Some((Ok(Event::default().data(r#"{"event":"state","rev":null}"#)), (rx, sd))),
                    Err(RecvError::Closed) => return None,
                },
            }
        }
    });
    Sse::new(first.chain(rest)).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)).text("hb"))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::config::Config;
    use crate::store;
    use axum::body::Body;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    pub async fn setup(tag: &str, initial: Option<&str>) -> (Arc<AppState>, Router, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("kd-http-{tag}-{}-{}", std::process::id(), util::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("kick-daemon-test-data.json");
        if let Some(s) = initial {
            std::fs::write(&path, s).unwrap();
        }
        let (data, _) = store::load(&path);
        let (kick, _hits) = crate::phase2_tests::mock_kick().await;
        let st = AppState::new_with_kick(Config { bind: "127.0.0.1:18787".parse().unwrap(), data: path.clone() }, data, kick);
        (st.clone(), router(st), path)
    }

    pub async fn send(app: &Router, method: &str, uri: &str, headers: &[(&str, &str)], body: &str, peer: &str) -> (StatusCode, axum::http::HeaderMap, String) {
        let mut b = Request::builder().method(method).uri(uri);
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        let mut req = b.body(Body::from(body.to_string())).unwrap();
        req.extensions_mut().insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
        let resp = app.clone().oneshot(req).await.unwrap();
        let (parts, body) = resp.into_parts();
        let bytes = body.collect().await.unwrap().to_bytes();
        (parts.status, parts.headers, String::from_utf8_lossy(&bytes).to_string())
    }
    pub const LOOP: &str = "127.0.0.1:50000";
    pub const LAN: &str = "10.1.1.86:50000";
    pub const J: (&str, &str) = ("content-type", "application/json");
    pub const EXT: &str = "chrome-extension://abcdefghijklmnopabcdefghijklmnop";

    #[tokio::test]
    async fn health_and_status() {
        let (_s, app, _) = setup("health", None).await;
        let (c, _, b) = send(&app, "GET", "/health", &[], "", LOOP).await;
        assert_eq!(c, StatusCode::OK);
        let v: Value = serde_json::from_str(&b).unwrap();
        assert_eq!(v["status"], "ok");
        assert_eq!(v["version"], VERSION);
        let (c, _, b) = send(&app, "POST", "/rpc/status", &[J], "", LOOP).await;
        assert_eq!(c, StatusCode::OK);
        let v: Value = serde_json::from_str(&b).unwrap();
        assert_eq!((v["ok"].clone(), v["returnValue"].clone(), v["port"].clone()), (json!(true), json!(true), json!(18787)));
    }

    #[tokio::test]
    async fn companion_page_injects_escaped_state() {
        let (s, app, _) = setup("page", None).await;
        s.change(|i| i.data.client_id = "</script><b>x".into());
        let (c, h, b) = send(&app, "GET", "/", &[("host", "10.1.1.252:18787")], "", LAN).await;
        assert_eq!(c, StatusCode::OK);
        assert!(h["content-type"].to_str().unwrap().starts_with("text/html"));
        assert!(b.contains("KICK</b> TV companion"));
        assert!(!b.contains("__KICK_STATE__"));
        assert!(!b.contains("</script><b>x"));
        assert!(b.contains("\\u003c/script>\\u003cb>x"));
        let (c, _, _) = send(&app, "GET", "/index.html", &[], "", LAN).await;
        assert_eq!(c, StatusCode::OK);
    }

    #[tokio::test]
    async fn rpc_channels_persist_atomically_and_keep_unknown_fields() {
        let (s, app, path) = setup("chan", Some(r#"{"clientId":"","channels":[{"slug":"xqc","name":"xQc","pinned":false,"src":"kick","added":1,"color":"g"}],"futureKey":{"a":1}}"#)).await;
        let (c, _, b) = send(&app, "POST", "/rpc/channels", &[J, ("origin", "null")], r#"{"action":"add","slug":"https://kick.com/AdinRoss"}"#, LOOP).await;
        assert_eq!(c, StatusCode::OK, "{b}");
        let (_, _, b) = send(&app, "POST", "/rpc/channels", &[J], r#"{"action":"pin","slug":"xqc"}"#, LOOP).await;
        assert!(b.contains("\"pinned\":true"));
        let (_, _, b) = send(&app, "POST", "/rpc/channels", &[J], r#"{"action":"add","slug":"no way"}"#, LOOP).await;
        assert!(b.contains("bad name"));
        assert!(s.flush().unwrap());
        let disk: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(disk["channels"][1]["slug"], "adinross");
        assert_eq!(disk["channels"][0]["pinned"], true);
        assert_eq!(disk["channels"][0]["color"], "g");
        assert_eq!(disk["futureKey"], json!({"a": 1}));
        assert!(!s.flush().unwrap(), "second flush has nothing to write");
    }

    #[tokio::test]
    async fn rpc_state_setplaying_follow_log_and_stubs() {
        let (_s, app, _) = setup("rpc", None).await;
        let (_, _, b) = send(&app, "POST", "/rpc/setPlaying", &[J], r#"{"slug":"xqc","name":"xQc","userId":"676","channelId":668,"title":"hi"}"#, LOOP).await;
        assert!(b.contains("\"ok\":true"));
        let (_, _, b) = send(&app, "POST", "/rpc/getState", &[J], "{}", LOOP).await;
        let v: Value = serde_json::from_str(&b).unwrap();
        assert_eq!(v["state"]["playing"]["userId"], json!(676));
        assert_eq!(v["state"]["hasSecret"], false);
        let (_, _, b) = send(&app, "POST", "/rpc/follow", &[J], r#"{"slug":"Trainwreckstv","follow":true}"#, LOOP).await;
        assert!(b.contains("\"sync\":\"local\""));
        let (_, _, b) = send(&app, "POST", "/rpc/log", &[J], r#"{"msg":"hello from tv"}"#, LOOP).await;
        assert!(b.contains("\"ok\":true"));
        let (_, _, b) = send(&app, "GET", "/api/debug", &[], "", LAN).await;
        assert!(b.contains("[tv] hello from tv"));
        let (c, _, _) = send(&app, "POST", "/rpc/nope", &[J], "{}", LOOP).await;
        assert_eq!(c, StatusCode::NOT_FOUND);
        let (c, _, _) = send(&app, "POST", "/rpc/status", &[J], "[1]", LOOP).await;
        assert_eq!(c, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn token_sync_contract_and_no_token_leaks() {
        let (s, app, path) = setup("session", None).await;
        let (c, h, _) = send(&app, "OPTIONS", "/api/session", &[("origin", EXT), ("access-control-request-method", "POST")], "", LAN).await;
        assert_eq!(c, StatusCode::NO_CONTENT);
        assert_eq!(h["access-control-allow-origin"], EXT);
        assert_eq!(h["access-control-allow-private-network"], "true");
        let secret = "SECRETTOKEN1234567890abcdef";
        let (c, h, b) = send(&app, "POST", "/api/session", &[J, ("origin", EXT)], &format!(r#"{{"token":"session_token={secret}; Path=/"}}"#), LAN).await;
        assert_eq!(c, StatusCode::OK, "{b}");
        assert_eq!(h["access-control-allow-origin"], EXT);
        assert!(b.contains("\"ok\":true"));
        let (_, _, st) = send(&app, "GET", "/api/state", &[], "", LAN).await;
        assert!(st.contains("\"hasSession\":true") && !st.contains(secret));
        let (_, _, dbg) = send(&app, "GET", "/api/debug", &[], "", LAN).await;
        assert!(!dbg.contains(secret));
        let (_, _, page) = send(&app, "GET", "/", &[], "", LAN).await;
        assert!(!page.contains(secret));
        s.flush().unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains(&format!("\"sessionToken\":\"{secret}\"")));
        let (c, _, _) = send(&app, "POST", "/api/session", &[J], r#"{"token":"short"}"#, LAN).await;
        assert_eq!(c, StatusCode::BAD_REQUEST);
        let (c, _, _) = send(&app, "POST", "/api/session", &[J], r#"{"clear":true}"#, LAN).await;
        assert_eq!(c, StatusCode::OK);
        assert!(s.lock().data.session_token.is_empty());
    }

    #[tokio::test]
    async fn csrf_and_cors_rejections() {
        let (s, app, _) = setup("csrf", None).await;
        let evil = ("origin", "https://attacker.example");
        let (c, h, _) = send(&app, "POST", "/api/session", &[J, evil], r#"{"token":"attackertoken12345"}"#, LAN).await;
        assert_eq!(c, StatusCode::FORBIDDEN);
        assert!(h.get("access-control-allow-origin").is_none());
        let (c, _, _) = send(&app, "POST", "/api/chat", &[("content-type", "text/plain"), evil], "{}", LAN).await;
        assert_eq!(c, StatusCode::FORBIDDEN);
        let (c, _, _) = send(&app, "OPTIONS", "/rpc/getState", &[evil], "", LAN).await;
        assert_eq!(c, StatusCode::FORBIDDEN);
        let (c, _, _) = send(&app, "POST", "/api/channels", &[("content-type", "text/plain")], r#"{"action":"add","slug":"x1"}"#, LAN).await;
        assert_eq!(c, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        let (c, _, _) = send(&app, "POST", "/rpc/getState", &[J, ("origin", "null")], "{}", LAN).await;
        assert_eq!(c, StatusCode::FORBIDDEN);
        let (c, h, _) = send(&app, "OPTIONS", "/rpc/getState", &[("origin", "null")], "", LOOP).await;
        assert_eq!(c, StatusCode::NO_CONTENT);
        assert_eq!(h["access-control-allow-origin"], "null");
        let (c, _, _) = send(&app, "GET", "/api/state", &[("host", "rebind.attacker.example:8787")], "", LAN).await;
        assert_eq!(c, StatusCode::FORBIDDEN);
        let (c, _, _) = send(&app, "POST", "/api/channels", &[J, ("origin", "http://10.1.1.252:18787"), ("host", "10.1.1.252:18787")], r#"{"action":"add","slug":"x1"}"#, LAN).await;
        assert_eq!(c, StatusCode::OK);
        let (c, _, _) = send(&app, "GET", "/api/debug", &[], "", "203.0.113.9:4000").await;
        assert_eq!(c, StatusCode::FORBIDDEN);
        let big = format!(r#"{{"x":"{}"}}"#, "a".repeat(70_000));
        let (c, _, _) = send(&app, "POST", "/api/config", &[J], &big, LAN).await;
        assert_eq!(c, StatusCode::PAYLOAD_TOO_LARGE);
        assert!(s.lock().data.session_token.is_empty());
    }

    #[tokio::test]
    async fn config_logout_and_phase2_routes() {
        let (s, app, _) = setup("config", Some(r#"{"oauth":{"access_token":"AT","scope":"user:read"},"user":{"name":"k"}}"#)).await;
        let (_, _, b) = send(&app, "POST", "/api/config", &[J], r#"{"clientId":"  cid  ","clientSecret":"sec","redirectMode":"localhost"}"#, LAN).await;
        let v: Value = serde_json::from_str(&b).unwrap();
        assert_eq!(v["state"]["clientId"], "cid");
        assert_eq!(v["state"]["hasSecret"], true);
        assert_eq!(v["state"]["signedIn"], true);
        assert!(!b.contains("\"sec\""));
        send(&app, "POST", "/api/config", &[J], r#"{"clientSecret":"  "}"#, LAN).await;
        assert_eq!(s.lock().data.client_secret, "sec");
        let (c, _, _) = send(&app, "POST", "/api/logout", &[J], "", LAN).await;
        assert_eq!(c, StatusCode::OK);
        assert!(s.lock().data.oauth.is_null());
for p in ["/api/sync", "/api/chat", "/api/oauth/paste"] {
            let (c, _, _) = send(&app, "POST", p, &[J], "{}", LAN).await;
            assert_eq!(c, StatusCode::BAD_REQUEST, "{p}");
        }
        let (c, h, _) = send(&app, "GET", "/oauth/start", &[], "", LAN).await;
        assert_eq!(c, StatusCode::FOUND);
        assert!(h["location"].to_str().unwrap().starts_with("https://id.kick.com/oauth/authorize?response_type=code&client_id=cid&"));
        let (c, _, _) = send(&app, "GET", "/nope", &[], "", LAN).await;
        assert_eq!(c, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn events_stream_hello_then_state_and_ends_on_shutdown() {
        let (s, app, _) = setup("sse", None).await;
        let mut req = Request::builder().uri("/events").header("origin", "null").body(Body::empty()).unwrap();
        req.extensions_mut().insert(ConnectInfo(LOOP.parse::<SocketAddr>().unwrap()));
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.headers()["content-type"], "text/event-stream");
        assert_eq!(resp.headers()["access-control-allow-origin"], "null");
        let mut body = resp.into_body();
        let f1 = body.frame().await.unwrap().unwrap().into_data().unwrap();
        assert!(String::from_utf8_lossy(&f1).contains(r#""event":"hello""#));
        s.change(|i| i.data.client_id = "x".into());
        let f2 = tokio::time::timeout(Duration::from_secs(2), body.frame()).await.unwrap().unwrap().unwrap().into_data().unwrap();
        assert!(String::from_utf8_lossy(&f2).contains(r#""event":"state""#));
        s.request_shutdown();
        let end = tokio::time::timeout(Duration::from_secs(2), body.frame()).await.unwrap();
        assert!(end.is_none(), "stream must end on shutdown");
    }
}
