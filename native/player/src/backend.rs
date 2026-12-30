//! The app's I/O shell: turns kick_ui::net::Req into kick-daemon calls on worker threads, fetches and
//! decodes images, follows /events, and runs chat. Replies come back on one channel for the UI thread.
use crate::daemon::{self, RpcErr, Sse};
use kick_ui::images::{self, ImgReq};
use kick_ui::net::{ChatEvent, Req, Res};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const RPC_TIMEOUT: Duration = Duration::from_secs(20);
const REQ_WORKERS: usize = 3;
const IMG_WORKERS: usize = 2;
const IMG_MAX_BYTES: u64 = 4 << 20;

pub struct Backend {
    req_tx: Sender<Req>,
    chat_tx: Sender<Req>,
    imgs: Arc<(Mutex<VecDeque<ImgReq>>, Condvar)>,
    pub rx: Receiver<Res>,
    stop: Arc<AtomicBool>,
}

/// Image hosts the daemon's /img proxy serves (and caches for the web app too); others are fetched directly.
pub fn via_proxy(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("").split(':').next().unwrap_or("").to_ascii_lowercase();
    ["kick.com", "7tv.app", "7tv.io"].iter().any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

impl Backend {
    pub fn start(addr: &str) -> Backend {
        let (res_tx, rx) = channel::<Res>();
        let (req_tx, req_rx) = channel::<Req>();
        let (chat_tx, chat_rx) = channel::<Req>();
        let stop = Arc::new(AtomicBool::new(false));
        let req_rx = Arc::new(Mutex::new(req_rx));
        // 0 unknown, 1 daemon has channelBatch, 2 it doesn't (older daemon: one /rpc/channel per slug)
        let batch = Arc::new(AtomicU8::new(0));
        for _ in 0..REQ_WORKERS {
            let (rx, tx, a, b) = (req_rx.clone(), res_tx.clone(), addr.to_string(), batch.clone());
            std::thread::spawn(move || loop {
                let r = { let g = rx.lock().unwrap(); g.recv() };
                let Ok(r) = r else { return };
                handle(&a, r, &tx, &b);
            });
        }
        let imgs = Arc::new((Mutex::new(VecDeque::<ImgReq>::new()), Condvar::new()));
        let agent = crate::hls::agent();
        for _ in 0..IMG_WORKERS {
            let (q, tx, a, st, ag) = (imgs.clone(), res_tx.clone(), addr.to_string(), stop.clone(), agent.clone());
            std::thread::spawn(move || loop {
                let job = {
                    let (m, cv) = &*q;
                    let mut g = m.lock().unwrap();
                    loop {
                        if st.load(Ordering::Relaxed) { return; }
                        // newest first: what is on screen now
                        if let Some(j) = g.pop_back() { break j; }
                        g = cv.wait_timeout(g, Duration::from_millis(500)).unwrap().0;
                    }
                };
                let img = fetch_image(&a, &ag, &job.url).ok().and_then(|b| images::decode(&b, job.w, job.h, job.fit));
                if tx.send(Res::Image(job.key, img)).is_err() { return; }
            });
        }
        {
            let (tx, a, st) = (res_tx.clone(), addr.to_string(), stop.clone());
            std::thread::spawn(move || sse_loop(&a, &tx, &st));
        }
        {
            let (tx, a) = (res_tx.clone(), addr.to_string());
            std::thread::spawn(move || chat_controller(&a, chat_rx, &tx));
        }
        Backend { req_tx, chat_tx, imgs, rx, stop }
    }

    pub fn send(&self, r: Req) {
        match r {
            Req::ChatStart { .. } | Req::ChatStop => { let _ = self.chat_tx.send(r); }
            r => { let _ = self.req_tx.send(r); }
        }
    }
    pub fn image(&self, r: ImgReq) {
        let (m, cv) = &*self.imgs;
        let mut g = m.lock().unwrap();
        g.push_back(r);
        cv.notify_one();
    }
}

impl Drop for Backend {
    fn drop(&mut self) { self.stop.store(true, Ordering::Relaxed); let _ = self.chat_tx.send(Req::ChatStop); }
}

fn fetch_image(addr: &str, agent: &ureq::Agent, url: &str) -> Result<Vec<u8>, String> {
    if via_proxy(url) {
        match daemon::get(addr, &format!("/img?u={}", daemon::enc(url)), IMG_MAX_BYTES, Duration::from_secs(15)) {
            Ok((200, b)) => return Ok(b),
            Ok((c, _)) if c != 404 && c != 403 => return Err(format!("img proxy {c}")),
            Ok(_) | Err(_) => {} // older daemon without that host, or daemon down: try directly
        }
    }
    crate::hls::get(agent, url, IMG_MAX_BYTES)
}

fn res_of(r: Result<Value, RpcErr>, tx: &Sender<Res>) -> Result<Value, String> {
    match r {
        Ok(v) => Ok(v),
        Err(RpcErr::Down(e)) => { let _ = tx.send(Res::Down(e.clone())); Err(format!("daemon down: {e}")) }
        Err(e) => Err(e.to_string()),
    }
}

fn handle(addr: &str, r: Req, tx: &Sender<Res>, batch: &AtomicU8) {
    let call = |m: &str, b: Value| daemon::rpc(addr, m, &b, RPC_TIMEOUT);
    let out = match r {
        Req::State => Res::State(res_of(call("getState", json!({})), tx)),
        Req::Channel(slug) => {
            let v = res_of(call("channel", json!({ "slug": slug })), tx).map(|v| v.get("channel").cloned().unwrap_or(Value::Null));
            Res::Channel(slug, v)
        }
        Req::Channels(slugs) => { channels(addr, slugs, tx, batch); return; }
        Req::Browse(cat) => {
            let body = if cat.is_empty() { json!({"page": 1}) } else { json!({"page": 1, "category": cat}) };
            Res::Browse(cat, res_of(call("browse", body), tx))
        }
        Req::Categories => Res::Categories(res_of(call("categories", json!({})), tx)),
        Req::Search(q) => { let v = res_of(call("search", json!({ "q": q })), tx); Res::Search(q, v) }
        Req::Follow { slug, name, follow } => {
            let v = res_of(call("follow", json!({ "slug": slug, "name": name, "follow": follow })), tx);
            Res::Follow { slug, follow, result: v }
        }
        Req::Videos(slug) => { let r = videos(addr, &slug, tx); Res::Videos(slug, r) }
        Req::SendChat(text) => Res::ChatSent(res_of(call("sendChat", json!({ "content": text })), tx)),
        Req::ChatStart { .. } | Req::ChatStop => return,
    };
    let _ = tx.send(out);
}

fn safe_slug(s: &str) -> bool { !s.is_empty() && s.len() <= 60 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') }

/// Past streams: kick.com/api/v2/channels/<slug>/videos through the daemon's /rpc/fetch (same Kick client and
/// Cloudflare handling as every other Kick call), then web.kick.com/api/v1/channels/<id>/videos directly for the
/// signed per-video thumbnails. If the v2 list fails, the web list alone is used.
fn videos(addr: &str, slug: &str, tx: &Sender<Res>) -> Result<(String, Option<String>), String> {
    if !safe_slug(slug) { return Err("bad channel name".into()); }
    let agent = crate::hls::agent();
    let v2 = res_of(daemon::rpc(addr, "fetch", &json!({ "path": format!("/api/v2/channels/{slug}/videos") }), RPC_TIMEOUT), tx)
        .and_then(|v| {
            let st = v.get("status").and_then(Value::as_u64).unwrap_or(0);
            let body = v.get("body").and_then(Value::as_str).unwrap_or("").to_string();
            if st == 200 { Ok(body) } else { Err(format!("kick {st}")) }
        });
    let mut cid = v2.as_ref().ok().and_then(|b| serde_json::from_str::<Value>(b).ok())
        .and_then(|j| j.as_array().and_then(|a| a.first()).and_then(|x| x.get("channel_id")).and_then(Value::as_u64)).unwrap_or(0);
    if cid == 0 {
        if let Ok(v) = daemon::rpc(addr, "channel", &json!({ "slug": slug }), RPC_TIMEOUT) {
            cid = v.get("channel").and_then(|c| c.get("channelId")).and_then(Value::as_u64).unwrap_or(0);
        }
    }
    let web = if cid > 0 {
        crate::hls::get(&agent, &format!("https://web.kick.com/api/v1/channels/{cid}/videos"), 4 << 20).ok().map(|b| String::from_utf8_lossy(&b).into_owned())
    } else { None };
    match (v2, web) {
        (Ok(b), w) => Ok((b, w)),
        (Err(_), Some(w)) => Ok((String::new(), Some(w))),
        (Err(e), None) => Err(e),
    }
}

/// Live status for many slugs: one channelBatch call when the daemon has it, else /rpc/channel per slug (4 at a time).
fn channels(addr: &str, slugs: Vec<String>, tx: &Sender<Res>, batch: &AtomicU8) {
    if slugs.is_empty() { return; }
    if batch.load(Ordering::Relaxed) != 2 {
        for part in slugs.chunks(50) {
            match daemon::rpc(addr, "channelBatch", &json!({ "slugs": part }), Duration::from_secs(45)) {
                Ok(v) => {
                    if batch.swap(1, Ordering::Relaxed) == 0 { crate::log("daemon has channelBatch: one call per Following refresh"); }
                    let list = v.get("channels").and_then(Value::as_array).cloned().unwrap_or_default();
                    for (i, slug) in part.iter().enumerate() {
                        let c = list.iter().find(|c| c.get("slug").and_then(Value::as_str).map(|s| s.eq_ignore_ascii_case(slug)).unwrap_or(false)).or_else(|| list.get(i)).cloned();
                        let r = match c {
                            Some(c) if c.get("error").is_some() => Err(c["error"].as_str().unwrap_or("error").to_string()),
                            Some(c) => Ok(c),
                            None => Err("missing".into()),
                        };
                        let _ = tx.send(Res::Channel(slug.clone(), r));
                    }
                }
                Err(RpcErr::NoMethod) => { batch.store(2, Ordering::Relaxed); crate::log("daemon has no channelBatch (older build): /rpc/channel per slug"); break; }
                Err(RpcErr::Down(e)) => { let _ = tx.send(Res::Down(e)); for s in part { let _ = tx.send(Res::Channel(s.clone(), Err("daemon down".into()))); } }
                Err(e) => { for s in part { let _ = tx.send(Res::Channel(s.clone(), Err(e.to_string()))); } }
            }
        }
        if batch.load(Ordering::Relaxed) != 2 { return; }
    }
    let q = Arc::new(Mutex::new(slugs.into_iter().collect::<VecDeque<_>>()));
    std::thread::scope(|sc| {
        for _ in 0..4 {
            let q = q.clone();
            sc.spawn(move || loop {
                let Some(slug) = q.lock().unwrap().pop_front() else { return };
                let v = res_of(daemon::rpc(addr, "channel", &json!({ "slug": slug }), RPC_TIMEOUT), tx).map(|v| v.get("channel").cloned().unwrap_or(Value::Null));
                let _ = tx.send(Res::Channel(slug, v));
            });
        }
    });
}

fn sse_loop(addr: &str, tx: &Sender<Res>, stop: &AtomicBool) {
    let mut backoff = 1u64;
    while !stop.load(Ordering::Relaxed) {
        let r = daemon::events(addr, |m| {
            match m {
                Sse::Hello(_) => { let _ = tx.send(Res::Online); }
                Sse::State(_) => { let _ = tx.send(Res::Changed); }
                Sse::Other => {}
            }
            !stop.load(Ordering::Relaxed)
        });
        match r {
            Ok(()) => { backoff = 1; crate::log("events: stream ended, reconnecting"); }
            Err(e) => {
                crate::log(&format!("events: {e} (retry in {backoff} s)"));
                if matches!(e, RpcErr::Down(_)) { let _ = tx.send(Res::Down(e.to_string())); }
                backoff = (backoff * 2).min(15);
            }
        }
        for _ in 0..backoff * 10 { if stop.load(Ordering::Relaxed) { return; } std::thread::sleep(Duration::from_millis(100)); }
    }
}

/// One chat session at a time; a new ChatStart replaces the old one.
fn chat_controller(addr: &str, rx: Receiver<Req>, tx: &Sender<Res>) {
    let mut cur: Option<(Arc<AtomicBool>, std::thread::JoinHandle<()>)> = None;
    while let Ok(r) = rx.recv() {
        if let Some((st, h)) = cur.take() { st.store(true, Ordering::Relaxed); let _ = h.join(); }
        if let Req::ChatStart { slug, channel_id, user_id, chatroom_id } = r {
            let st = Arc::new(AtomicBool::new(false));
            let (s2, tx2, a) = (st.clone(), tx.clone(), addr.to_string());
            let h = std::thread::spawn(move || crate::chat_ws::run(&a, crate::chat_ws::Ids { slug, channel_id, user_id, chatroom_id }, &tx2, &s2));
            cur = Some((st, h));
        }
    }
    if let Some((st, h)) = cur.take() { st.store(true, Ordering::Relaxed); let _ = h.join(); }
}

/// Status line helper for chat.
pub fn chat_status(tx: &Sender<Res>, slug: &str, s: &str) { let _ = tx.send(Res::Chat(slug.to_string(), ChatEvent::Status(s.to_string()))); }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn proxy_hosts_match_daemon_allowlist() {
        assert!(via_proxy("https://files.kick.com/images/a.webp"));
        assert!(via_proxy("https://web.kick.com/api/v1/channels/1/thumbnail.jpeg?height=360"));
        assert!(via_proxy("https://cdn.7tv.app/emote/x/1x.webp"));
        assert!(!via_proxy("https://cdn.jsdelivr.net/gh/jdecked/twemoji@15.1.0/assets/72x72/1f602.png"));
        assert!(!via_proxy("https://evilkick.com/x"));
        assert!(!via_proxy("http://files.kick.com/x"));
    }
}
