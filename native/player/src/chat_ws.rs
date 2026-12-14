//! Kick chat over Pusher (the same socket the web app opens): /rpc/chatConnection for the app key and
//! cluster, 7TV emotes and subscriber badges for context, then a TLS websocket subscribed to the
//! chatroom's two channels. Lines are parsed by kick_ui::chat and sent to the UI. Reconnects every 3 s.
use crate::backend::chat_status;
use crate::daemon;
use kick_ui::chat::{parse_message, pusher_url, ChatCtx};
use kick_ui::net::{ChatEvent, Res};
use serde_json::{json, Value};
use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tungstenite::Message;

pub struct Ids { pub slug: String, pub channel_id: u64, pub user_id: u64, pub chatroom_id: u64 }

type Ws = tungstenite::WebSocket<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>;

#[allow(deprecated)] // ring provider: the TV build has no aws-lc (no C toolchain for it)
fn tls_config() -> Arc<rustls::ClientConfig> {
    let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    Arc::new(rustls::ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions().expect("tls versions").with_root_certificates(roots).with_no_client_auth())
}

fn connect(url: &str) -> Result<Ws, String> {
    let rest = url.strip_prefix("wss://").ok_or("not wss")?;
    let host = rest.split(['/', '?']).next().unwrap_or("").to_string();
    let sa = (host.as_str(), 443).to_socket_addrs().map_err(|e| e.to_string())?.next().ok_or("no address")?;
    let tcp = TcpStream::connect_timeout(&sa, Duration::from_secs(8)).map_err(|e| e.to_string())?;
    tcp.set_read_timeout(Some(Duration::from_secs(10))).ok();
    let name = rustls::pki_types::ServerName::try_from(host.clone()).map_err(|e| e.to_string())?;
    let conn = rustls::ClientConnection::new(tls_config(), name).map_err(|e| e.to_string())?;
    let tls = rustls::StreamOwned::new(conn, tcp);
    let (ws, _) = tungstenite::client(url, tls).map_err(|e| format!("handshake: {e}"))?;
    // short reads so stop and pings are checked often
    ws.get_ref().sock.set_read_timeout(Some(Duration::from_millis(500))).ok();
    Ok(ws)
}

/// Kick's public Pusher app (used if chatConnection gives nothing usable), as the web app falls back.
const DEFAULT_PUSHER: &str = "wss://ws-us2.pusher.com/app/34bf7a0ff419a2a775b9?protocol=7&client=js&version=8.4.0&flash=false";

fn context(addr: &str, ids: &Ids) -> ChatCtx {
    let mut ctx = ChatCtx::default();
    let t = Duration::from_secs(15);
    if let Ok(v) = daemon::rpc(addr, "sevenTv", &json!({"global": true}), t) { ctx.add_seven_tv(&v); }
    if ids.user_id > 0 { if let Ok(v) = daemon::rpc(addr, "sevenTv", &json!({"userId": ids.user_id}), t) { ctx.add_seven_tv(&v); } }
    if let Ok(v) = daemon::rpc(addr, "fetch", &json!({"path": format!("/api/v2/channels/{}", ids.slug)}), t) {
        if v.get("status").and_then(Value::as_u64) == Some(200) {
            if let Some(b) = v.get("body").and_then(Value::as_str).and_then(|b| serde_json::from_str::<Value>(b).ok()) { ctx.set_sub_badges(&b); }
        }
    }
    ctx
}

pub fn run(addr: &str, ids: Ids, tx: &Sender<Res>, stop: &AtomicBool) {
    let slug = ids.slug.clone();
    chat_status(tx, &slug, "Connecting to chat…");
    let ctx = context(addr, &ids);
    if stop.load(Ordering::Relaxed) { return; }
    let _ = tx.send(Res::Chat(slug.clone(), ChatEvent::Ctx(ctx.clone())));
    let mut first = true;
    while !stop.load(Ordering::Relaxed) {
        if !first {
            chat_status(tx, &slug, "Chat reconnecting…");
            for _ in 0..30 { if stop.load(Ordering::Relaxed) { return; } std::thread::sleep(Duration::from_millis(100)); }
        }
        first = false;
        let url = daemon::rpc(addr, "chatConnection", &json!({"channelId": ids.channel_id}), Duration::from_secs(15)).ok()
            .and_then(|v| v.get("body").and_then(Value::as_str).and_then(pusher_url))
            .unwrap_or_else(|| DEFAULT_PUSHER.to_string());
        let mut ws = match connect(&url) { Ok(w) => w, Err(e) => { crate::log(&format!("chat: connect failed: {e}")); continue; } };
        crate::log(&format!("chat: connected for {slug}"));
        let mut last_ping = Instant::now();
        let mut n = 0u64;
        loop {
            if stop.load(Ordering::Relaxed) { let _ = ws.close(None); let _ = ws.flush(); return; }
            if last_ping.elapsed() > Duration::from_secs(60) {
                last_ping = Instant::now();
                if ws.send(Message::text(json!({"event": "pusher:ping", "data": {}}).to_string())).is_err() { break; }
            }
            match ws.read() {
                Ok(Message::Text(t)) => {
                    let Ok(m) = serde_json::from_str::<Value>(t.as_str()) else { continue };
                    let ev = m.get("event").and_then(Value::as_str).unwrap_or("");
                    if ev == "pusher:connection_established" {
                        for ch in [format!("chatrooms.{}.v2", ids.chatroom_id), format!("chatrooms.{}", ids.chatroom_id)] {
                            let _ = ws.send(Message::text(json!({"event": "pusher:subscribe", "data": {"auth": "", "channel": ch}}).to_string()));
                        }
                        chat_status(tx, &slug, "Connected. Waiting for messages…");
                    } else if ev == "pusher:ping" {
                        let _ = ws.send(Message::text(json!({"event": "pusher:pong", "data": {}}).to_string()));
                    } else if ev.ends_with("ChatMessageEvent") {
                        if let Some(l) = m.get("data").and_then(Value::as_str).and_then(|d| parse_message(d, &ctx)) {
                            n += 1;
                            if tx.send(Res::Chat(slug.clone(), ChatEvent::Line(l))).is_err() { return; }
                        }
                    }
                }
                Ok(Message::Close(_)) => break,
                Ok(_) => {}
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(e) => { crate::log(&format!("chat: socket error after {n} messages: {e}")); break; }
            }
        }
    }
}
