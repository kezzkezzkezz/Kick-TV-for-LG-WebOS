//! POST /rpc/<method>: the Luna method names, payloads and {ok, returnValue, error} envelopes of service.js.
use crate::config::VERSION;
use crate::http::{json_resp, parse_body};
use crate::state::AppState;
use crate::{follows, kick, oauth, util};
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{json, Map, Value};
use std::sync::Arc;

pub fn ok(v: Value) -> (StatusCode, Value) {
    let mut m = match v {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    m.insert("ok".into(), Value::Bool(true));
    m.insert("returnValue".into(), Value::Bool(true));
    (StatusCode::OK, Value::Object(m))
}
pub fn bad(code: StatusCode, e: &str) -> (StatusCode, Value) {
    (code, json!({"ok": false, "returnValue": true, "error": e}))
}

pub async fn handle(State(s): State<Arc<AppState>>, Path(method): Path<String>, body: Bytes) -> Response {
    let (code, v) = match parse_body(&body) {
        Ok(p) => dispatch(&s, &method, &p).await,
        Err(e) => bad(StatusCode::BAD_REQUEST, e),
    };
    json_resp(code, v)
}

/// Kick-network methods answer like Luna did: HTTP 200 with ok:false and the error text on failure.
pub async fn dispatch(s: &AppState, method: &str, p: &Value) -> (StatusCode, Value) {
    let r: Result<Value, String> = match method {
        "fetch" => kick::rpc_fetch(s, p).await,
        "browse" => kick::browse(s, p).await,
        "categories" => kick::categories(s).await,
        "channel" => kick::channel(s, p).await,
        "channelBatch" => kick::channel_batch(s, p).await,
        "search" => kick::search(s, p).await,
        "chatConnection" => kick::chat_connection(s, p).await,
        "sevenTv" | "emotes" => kick::seven_tv(s, p).await,
        "sendChat" => {
            let c = if util::truthy(p.get("content")) { util::js_string(p.get("content")) } else { String::new() };
            oauth::send_chat(s, &c).await.map(|_| json!({}))
        }
        "syncFollowed" | "syncFollows" => follows::sync(s).await.map(|n| json!({"count": n})),
        "follow" => {
            let slug = util::js_string(p.get("slug")).to_lowercase();
            if !crate::store::is_valid_slug(&slug) {
                return bad(StatusCode::OK, "bad slug");
            }
            let follow = util::truthy(p.get("follow"));
            let name = p.get("name").and_then(Value::as_str).map(str::to_string);
            let now = util::now_ms();
            s.change(|i| {
                if follow {
                    i.data.add_channel(&slug, "manual", name.as_deref(), now);
                } else {
                    i.data.remove_channel(&slug);
                }
            });
            let sync = follows::kick_follow(s, &slug, follow).await;
            Ok(json!({"following": follow, "sync": sync}))
        }
        _ => return local(s, method, p),
    };
    match r {
        Ok(v) => ok(v),
        Err(e) => bad(StatusCode::OK, &e),
    }
}

fn local(s: &AppState, method: &str, p: &Value) -> (StatusCode, Value) {
    match method {
        "ping" => ok(json!({"pong": true, "daemon": "kick-daemon", "version": VERSION})),
        "status" => ok(json!({
            "daemon": "kick-daemon", "version": VERSION, "server": true,
            "port": s.cfg.bind.port(), "ip": util::lan_ip(), "dataPath": s.cfg.data.to_string_lossy(),
            "uptimeSec": s.started.elapsed().as_secs(), "rssKb": util::rss_kb(), "tls": "rustls"
        })),
        "heartbeat" => {
            let rev = s.lock().rev;
            ok(json!({"event": "hello", "rev": rev, "subscribed": false, "events": "/events"}))
        }
        "getState" => {
            let g = s.lock();
            ok(json!({"state": s.public_state(&g)}))
        }
        "setPlaying" => {
            let playing = if util::truthy(p.get("slug")) {
                let slug = util::js_string(p.get("slug"));
                let name = if util::truthy(p.get("name")) { util::js_string(p.get("name")) } else { slug.clone() };
                let title = if util::truthy(p.get("title")) { util::truncate_chars(&util::js_string(p.get("title")), 200) } else { String::new() };
                Some(json!({"slug": slug, "name": name, "userId": util::js_number_or_null(p.get("userId")),
                    "channelId": util::js_number_or_null(p.get("channelId")), "title": title, "at": util::now_ms()}))
            } else {
                None
            };
            s.bump_rev(|i| i.playing = playing);
            ok(json!({}))
        }
        "channels" => {
            let action = p.get("action").and_then(Value::as_str).unwrap_or("");
            let slug = util::js_string(p.get("slug"));
            if action == "add" && crate::store::normalize_slug(&slug).is_none() {
                return bad(StatusCode::OK, "bad name");
            }
            let name = p.get("name").and_then(Value::as_str).map(str::to_string);
            let now = util::now_ms();
            let chans = s.change(|i| {
                match action {
                    "add" => {
                        i.data.add_channel(&slug, "manual", name.as_deref(), now);
                    }
                    "remove" => {
                        i.data.remove_channel(&slug);
                    }
                    "pin" => {
                        i.data.toggle_pin(&slug);
                    }
                    "restore" => {
                        if let (Some(list), true) = (p.get("list").and_then(Value::as_array), i.data.channels.is_empty()) {
                            for c in list {
                                let Some(cs) = c.get("slug").filter(|v| util::truthy(Some(v))) else { continue };
                                let cs = util::js_string(Some(cs));
                                let src = c.get("src").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("manual");
                                i.data.add_channel(&cs, src, c.get("name").and_then(Value::as_str), now);
                                if let Some(k) = i.data.find_channel(&cs) {
                                    i.data.channels[k].pinned = util::truthy(c.get("pinned"));
                                }
                            }
                        }
                    }
                    _ => {}
                }
                serde_json::to_value(&i.data.channels).unwrap_or(Value::Null)
            });
            ok(json!({"channels": chans}))
        }
        "log" => {
            let msg = if util::truthy(p.get("msg")) { util::js_string(p.get("msg")) } else { String::new() };
            s.log(format!("[tv] {msg}"));
            ok(json!({}))
        }
        "serverStop" => ok(json!({})),
        _ => bad(StatusCode::NOT_FOUND, "unknown method"),
    }
}
