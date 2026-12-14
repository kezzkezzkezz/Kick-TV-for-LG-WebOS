//! Phone companion page and its /api/* routes, plus the kick-token-sync endpoint (/api/session).
use crate::config::VERSION;
use crate::http::{json_resp, parse_body};
use crate::state::AppState;
use crate::store;
use crate::{follows, oauth};
use crate::util;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, RawQuery, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::Arc;

const PAGE: &str = include_str!("../assets/companion.html");

pub fn render_page(state_json: &str) -> String {
    PAGE.replacen("__KICK_STATE__", &state_json.replace('<', "\\u003c"), 1)
}

fn html(code: StatusCode, body: String) -> Response {
    (
        code,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (header::REFERRER_POLICY, "no-referrer"),
            (header::X_FRAME_OPTIONS, "DENY"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        body,
    )
        .into_response()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

pub fn result_page(title: &str, msg: &str, good: bool) -> String {
    format!(
        "<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'><title>Kick TV</title><body style='font:17px system-ui;background:#0b0e0f;color:#e7e9ea;padding:28px;max-width:520px;margin:auto'><h2 style='color:{}'>{}</h2><p>{}</p><p><a style='color:#53fc18' href='/'>Back to the companion page</a></p></body>",
        if good { "#53fc18" } else { "#ff6b6b" },
        esc(title),
        esc(msg)
    )
}

pub async fn page(State(s): State<Arc<AppState>>) -> Response {
    let st = {
        let g = s.lock();
        s.public_state(&g).to_string()
    };
    html(StatusCode::OK, render_page(&st))
}

pub async fn api_state(State(s): State<Arc<AppState>>) -> Response {
    let g = s.lock();
    let chat: Vec<Value> = g.chat_log.iter().cloned().collect();
    json_resp(StatusCode::OK, json!({"ok": true, "state": s.public_state(&g), "chatLog": chat}))
}

/// Logs stay on the home network: loopback / private / link-local callers only.
pub async fn api_debug(State(s): State<Arc<AppState>>, ConnectInfo(peer): ConnectInfo<SocketAddr>) -> Response {
    if !util::is_local_peer(peer.ip()) {
        return json_resp(StatusCode::FORBIDDEN, json!({"ok": false, "error": "debug is LAN-only"}));
    }
    let g = s.lock();
    let logs: Vec<&String> = g.logs.iter().collect();
    json_resp(StatusCode::OK, json!({"ok": true, "logs": logs, "daemon": "kick-daemon", "version": VERSION, "rev": g.rev}))
}

pub async fn oauth_start(State(s): State<Arc<AppState>>) -> Response {
    let (has_id, has_secret) = {
        let g = s.lock();
        (!g.data.client_id.is_empty(), !g.data.client_secret.is_empty())
    };
    if !has_id || !has_secret {
        return html(StatusCode::BAD_REQUEST, result_page("Add your app keys first", "Enter your Kick Client ID and Client Secret on the companion page, then press Sign in with Kick.", false));
    }
    let url = oauth::start_url(&s);
    (StatusCode::FOUND, [(header::LOCATION, url), (header::CACHE_CONTROL, "no-store".to_string())]).into_response()
}

pub async fn oauth_callback(State(s): State<Arc<AppState>>, RawQuery(q): RawQuery) -> Response {
    match oauth::handle_callback_query(&s, q.as_deref().unwrap_or("")).await {
        Err(e) => html(StatusCode::BAD_REQUEST, result_page("Sign-in failed", &e, false)),
        Ok(()) => {
            let name = {
                let g = s.lock();
                if g.data.user.is_object() { util::js_string(g.data.user.get("name")) } else { "your account".to_string() }
            };
            html(StatusCode::OK, result_page("Signed in to Kick", &format!("Signed in as {name}. You can now send chat from the TV or this page."), true))
        }
    }
}

pub async fn api_oauth_paste(State(s): State<Arc<AppState>>, body: Bytes) -> Response {
    let b = match body_or_400(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let u = if util::truthy(b.get("url")) { util::js_string(b.get("url")) } else { String::new() };
    let u = u.trim();
    let q = match u.find('?') {
        None => u.to_string(),
        Some(i) => u[i + 1..].split('#').next().unwrap_or("").to_string(),
    };
    match oauth::handle_callback_query(&s, &q).await {
        Err(e) => json_resp(StatusCode::BAD_REQUEST, json!({"ok": false, "error": e})),
        Ok(()) => {
            let g = s.lock();
            json_resp(StatusCode::OK, json!({"ok": true, "state": s.public_state(&g)}))
        }
    }
}

pub async fn api_sync(State(s): State<Arc<AppState>>) -> Response {
    match follows::sync(&s).await {
        Ok(n) => json_resp(StatusCode::OK, json!({"ok": true, "count": n})),
        Err(e) => json_resp(StatusCode::BAD_REQUEST, json!({"ok": false, "error": e})),
    }
}

pub async fn api_chat(State(s): State<Arc<AppState>>, body: Bytes) -> Response {
    let b = match body_or_400(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let c = if util::truthy(b.get("content")) { util::js_string(b.get("content")) } else { String::new() };
    match oauth::send_chat(&s, &c).await {
        Ok(()) => json_resp(StatusCode::OK, json!({"ok": true})),
        Err(e) => json_resp(StatusCode::BAD_REQUEST, json!({"ok": false, "error": e})),
    }
}

fn body_or_400(body: &Bytes) -> Result<Value, Response> {
    parse_body(body).map_err(|e| json_resp(StatusCode::BAD_REQUEST, json!({"ok": false, "error": e})))
}

pub async fn api_config(State(s): State<Arc<AppState>>, body: Bytes) -> Response {
    let b = match body_or_400(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    s.change(|i| {
        if let Some(id) = b.get("clientId").and_then(Value::as_str) {
            i.data.client_id = util::truncate_chars(id.trim(), 200);
        }
        if let Some(sec) = b.get("clientSecret").and_then(Value::as_str) {
            if !sec.trim().is_empty() {
                i.data.client_secret = util::truncate_chars(sec.trim(), 400);
            }
        }
        if let Some(m @ ("lan" | "localhost")) = b.get("redirectMode").and_then(Value::as_str) {
            i.data.redirect_mode = m.to_string();
        }
    });
    let g = s.lock();
    json_resp(StatusCode::OK, json!({"ok": true, "state": s.public_state(&g)}))
}

pub async fn api_logout(State(s): State<Arc<AppState>>) -> Response {
    s.change(|i| {
        i.data.oauth = Value::Null;
        i.data.user = Value::Null;
    });
    json_resp(StatusCode::OK, json!({"ok": true}))
}

/// kick-token-sync contract: POST {"token": "..."} or {"clear": true}; success is HTTP 2xx with ok:true.
/// Saving a token runs a follow sync and returns its count, exactly like service.js.
pub async fn api_session(State(s): State<Arc<AppState>>, body: Bytes) -> Response {
    let b = match body_or_400(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    if util::truthy(b.get("clear")) {
        s.change(|i| i.data.session_token.clear());
        s.log("session token cleared");
        return json_resp(StatusCode::OK, json!({"ok": true}));
    }
    let t = store::clean_token(&util::js_string(b.get("token")));
    if t.chars().count() < 10 {
        return json_resp(StatusCode::BAD_REQUEST, json!({"ok": false, "error": "That does not look like a session token"}));
    }
    s.change(|i| i.data.session_token = t);
    match follows::sync(&s).await {
        Ok(n) => json_resp(StatusCode::OK, json!({"ok": true, "count": n})),
        Err(e) => json_resp(StatusCode::BAD_REQUEST, json!({"ok": false, "error": e})),
    }
}

pub async fn api_channels(State(s): State<Arc<AppState>>, body: Bytes) -> Response {
    let b = match body_or_400(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let action = b.get("action").and_then(Value::as_str).unwrap_or("").to_string();
    let slug = util::js_string(b.get("slug"));
    let now = util::now_ms();
    let names: Vec<String> = if action == "add" {
        slug.split(|c: char| c.is_whitespace() || c == ',' || c == ';').filter_map(store::normalize_slug).collect()
    } else {
        Vec::new()
    };
    if action == "add" && names.is_empty() {
        return json_resp(StatusCode::BAD_REQUEST, json!({"ok": false, "error": "Type a Kick username"}));
    }
    let chans = s.change(|i| {
        match action.as_str() {
            "add" => {
                for n in &names {
                    i.data.add_channel(n, "manual", None, now);
                }
            }
            "remove" => {
                i.data.remove_channel(&slug);
            }
            "pin" => {
                i.data.toggle_pin(&slug);
            }
            _ => {}
        }
        serde_json::to_value(&i.data.channels).unwrap_or(Value::Null)
    });
    json_resp(StatusCode::OK, json!({"ok": true, "channels": chans}))
}
