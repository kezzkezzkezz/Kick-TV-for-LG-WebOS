//! Kick chat for the player overlay: Pusher message parsing, emotes (Kick + 7TV), Twemoji, and badges in
//! kick.com order. Mirrors app/app.js (addMsg / appendBadges / appendText) so both apps show the same line.
use crate::emoji::{segment, twemoji_url, Seg};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};

pub const MAX_LINES: usize = 70;
pub const COLORS: [u32; 8] = [0x53FC18, 0xFF7A7A, 0x7AC8FF, 0xFFD25A, 0xC79BFF, 0xFF9FE0, 0x5FFFD0, 0xFFB067];

#[derive(Clone, Debug, PartialEq)]
pub enum Run {
    Text(String),
    /// Kick or 7TV emote image (alt text shown if it fails to load).
    Emote { url: String, alt: String },
    /// Twemoji image for one emoji sequence.
    Emoji { url: String },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Badge {
    /// Drawn procedurally like the web app's inline SVGs (broadcaster, moderator, vip, og, founder, ...).
    Role(String),
    /// Remote image (badges_v2, or the channel's custom subscriber badge); role is the fallback if it fails.
    Image { url: String, fallback: Option<String> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChatLine { pub id: String, pub user: String, pub color: u32, pub badges: Vec<Badge>, pub runs: Vec<Run> }

/// Per-channel context: 7TV emote names and custom subscriber badges (months, image url).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChatCtx { pub seven_tv: HashMap<String, String>, pub sub_badges: Vec<(u32, String)> }

impl ChatCtx {
    /// /rpc/sevenTv reply: {"emotes": [[name, id], ...]}
    pub fn add_seven_tv(&mut self, v: &Value) {
        if let Some(a) = v.get("emotes").and_then(Value::as_array) {
            for e in a {
                if let (Some(n), Some(id)) = (e.get(0).and_then(Value::as_str), e.get(1).and_then(Value::as_str)) {
                    if !n.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric()) { self.seven_tv.insert(n.to_string(), id.to_string()); }
                }
            }
        }
    }
    /// /api/v2/channels/<slug> body: subscriber_badges[{months, badge_image{src}}]
    pub fn set_sub_badges(&mut self, body: &Value) {
        self.sub_badges = body.get("subscriber_badges").and_then(Value::as_array).map(|a| a.iter().filter_map(|b| {
            let src = b.get("badge_image")?.get("src")?.as_str()?;
            if !src.starts_with("https://") { return None; }
            Some((b.get("months").and_then(Value::as_u64).unwrap_or(0) as u32, src.to_string()))
        }).collect()).unwrap_or_default();
    }
    /// Highest custom subscriber badge whose months threshold is <= count.
    pub fn sub_badge(&self, count: u32) -> Option<&str> {
        self.sub_badges.iter().filter(|(m, _)| *m <= count).max_by_key(|(m, _)| *m).map(|(_, s)| s.as_str())
    }
}

fn parse_hex_color(s: &str) -> Option<u32> {
    let h = s.strip_prefix('#')?;
    match h.len() { 6 => u32::from_str_radix(h, 16).ok(), 3 => { let v = u32::from_str_radix(h, 16).ok()?; Some(((v >> 8) & 15) * 0x110000 | ((v >> 4) & 15) * 0x1100 | (v & 15) * 0x11) } _ => None }
}

fn ord(v: Option<&Value>) -> f64 {
    match v { Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0), Some(Value::String(s)) => s.parse().unwrap_or(0.0), _ => 0.0 }
}

/// Role badges and image badges merged and sorted by sort_order (stable: roles first on ties), as kick.com.
pub fn badges(ident: &Value, ctx: &ChatCtx) -> Vec<Badge> {
    let mut all: Vec<(f64, Badge)> = vec![];
    if let Some(a) = ident.get("badges").and_then(Value::as_array) {
        for b in a {
            let Some(t) = b.get("type").and_then(Value::as_str).filter(|t| !t.is_empty()) else { continue };
            let badge = if t == "subscriber" {
                let count = b.get("count").and_then(Value::as_u64).filter(|c| *c > 0).unwrap_or(1) as u32;
                match ctx.sub_badge(count) { Some(src) => Badge::Image { url: src.to_string(), fallback: Some("subscriber".into()) }, None => Badge::Role("subscriber".into()) }
            } else { Badge::Role(t.to_string()) };
            all.push((ord(b.get("sort_order")), badge));
        }
    }
    if let Some(a) = ident.get("badges_v2").and_then(Value::as_array) {
        for b in a {
            let Some(url) = b.get("image_url").and_then(Value::as_str).filter(|u| u.starts_with("https://")) else { continue };
            if b.get("selected") == Some(&Value::Bool(false)) { continue; }
            all.push((ord(b.get("sort_order")), Badge::Image { url: url.to_string(), fallback: None }));
        }
    }
    all.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    all.into_iter().map(|(_, b)| b).collect()
}

fn push_text(out: &mut Vec<Run>, t: &str) {
    if t.is_empty() { return; }
    if let Some(Run::Text(prev)) = out.last_mut() { prev.push_str(t); } else { out.push(Run::Text(t.to_string())); }
}

/// Words: 7TV emote names become images; emoji become Twemoji; the rest stays text.
fn words(out: &mut Vec<Run>, text: &str, ctx: &ChatCtx) {
    for (i, w) in text.split(' ').enumerate() {
        if i > 0 { push_text(out, " "); }
        if let Some(id) = ctx.seven_tv.get(w) {
            out.push(Run::Emote { url: format!("https://cdn.7tv.app/emote/{id}/1x.webp"), alt: w.to_string() });
            continue;
        }
        for s in segment(w) {
            match s { Seg::Text(t) => push_text(out, &t), Seg::Emoji(id) => out.push(Run::Emoji { url: twemoji_url(&id) }) }
        }
    }
}

/// Message text to runs: [emote:ID:name] tags first, then words.
pub fn runs(text: &str, ctx: &ChatCtx) -> Vec<Run> {
    let mut out = vec![];
    let mut rest = text;
    while let Some(p) = rest.find("[emote:") {
        let tail = &rest[p + 7..];
        let parsed = tail.find(']').and_then(|e| {
            let inner = &tail[..e];
            let (id, name) = inner.split_once(':')?;
            if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) || name.is_empty() { return None; }
            Some((id.to_string(), name.to_string(), e))
        });
        match parsed {
            Some((id, name, e)) => {
                words(&mut out, &rest[..p], ctx);
                out.push(Run::Emote { url: format!("https://files.kick.com/emotes/{id}/fullsize"), alt: name });
                rest = &tail[e + 1..];
            }
            None => { words(&mut out, &rest[..p + 7], ctx); rest = tail; }
        }
    }
    words(&mut out, rest, ctx);
    out
}

/// One Pusher frame's ChatMessageEvent data (a JSON string) to a chat line.
pub fn parse_message(data: &str, ctx: &ChatCtx) -> Option<ChatLine> {
    let d: Value = serde_json::from_str(data).ok()?;
    let content = d.get("content").and_then(Value::as_str).filter(|c| !c.is_empty())?;
    let null = Value::Null;
    let s = d.get("sender").unwrap_or(&null);
    let ident = s.get("identity").unwrap_or(&null);
    let sid = s.get("id").and_then(Value::as_u64).unwrap_or(0);
    let color = ident.get("color").and_then(Value::as_str).and_then(parse_hex_color).unwrap_or(COLORS[(sid % 8) as usize]);
    Some(ChatLine {
        id: d.get("id").map(|v| match v { Value::String(s) => s.clone(), v => v.to_string() }).unwrap_or_default(),
        user: s.get("username").and_then(Value::as_str).unwrap_or("?").to_string(),
        color,
        badges: badges(ident, ctx),
        runs: runs(content, ctx),
    })
}

/// Pusher connection details from /rpc/chatConnection's body (data.connections[provider=pusher]).
pub fn pusher_url(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    let conns = v.get("data").and_then(|d| d.get("connections")).or_else(|| v.get("connections"));
    let list: Vec<&Value> = match conns { Some(Value::Array(a)) => a.iter().collect(), Some(Value::Object(m)) => m.values().collect(), _ => vec![&v] };
    for c in list {
        if c.get("provider").and_then(Value::as_str) != Some("pusher") { continue; }
        let p = c.get("credentials").or_else(|| c.get("pusher")).or_else(|| c.get("config")).unwrap_or(c);
        let key = p.get("app_key").or_else(|| p.get("key")).and_then(Value::as_str)?;
        let cluster = p.get("cluster").and_then(Value::as_str).unwrap_or("us2");
        let ok_key = !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        let ok_cl = !cluster.is_empty() && cluster.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if ok_key && ok_cl { return Some(format!("wss://ws-{cluster}.pusher.com/app/{key}?protocol=7&client=js&version=8.4.0&flash=false")); }
    }
    None
}

/// The overlay's chat state.
#[derive(Clone, Debug, Default)]
pub struct ChatView {
    pub slug: String,
    pub lines: VecDeque<ChatLine>,
    pub status: String,
    pub visible: bool,
    pub ctx: ChatCtx,
    pub seen: VecDeque<String>,
    /// lines added since the last redraw (render throttle)
    pub dirty: bool,
}

impl ChatView {
    pub fn reset(&mut self, slug: &str) { let vis = self.visible; *self = ChatView { slug: slug.to_string(), visible: vis, status: "Connecting to chat…".into(), ..Default::default() }; }
    /// Add a line unless its id was seen (Kick sends some messages on both chatrooms channels).
    pub fn push(&mut self, l: ChatLine) -> bool {
        if !l.id.is_empty() {
            if self.seen.contains(&l.id) { return false; }
            self.seen.push_back(l.id.clone());
            if self.seen.len() > 300 { self.seen.pop_front(); }
        }
        self.lines.push_back(l);
        while self.lines.len() > MAX_LINES { self.lines.pop_front(); }
        self.dirty = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn badges_follow_sort_order_with_custom_sub_badge() {
        let mut ctx = ChatCtx::default();
        ctx.set_sub_badges(&json!({"subscriber_badges":[{"months":1,"badge_image":{"src":"https://files.kick.com/b1.png"}},{"months":6,"badge_image":{"src":"https://files.kick.com/b6.png"}},{"months":12,"badge_image":{"src":"http://bad"}}]}));
        let ident = json!({"color":"#FF0000","badges":[{"type":"subscriber","text":"Subscriber","count":8,"sort_order":3},{"type":"moderator","text":"Moderator","sort_order":1},{"type":"og","sort_order":2}],
            "badges_v2":[{"name":"level","image_url":"https://files.kick.com/level.png","sort_order":0,"metadata":{"level":5}},{"image_url":"https://x/hidden.png","selected":false,"sort_order":0},{"image_url":"http://insecure","sort_order":0}]});
        let b = badges(&ident, &ctx);
        assert_eq!(b, vec![
            Badge::Image { url: "https://files.kick.com/level.png".into(), fallback: None },
            Badge::Role("moderator".into()), Badge::Role("og".into()),
            Badge::Image { url: "https://files.kick.com/b6.png".into(), fallback: Some("subscriber".into()) },
        ]);
        assert_eq!(badges(&json!({"badges":[{"type":"subscriber","count":0}]}), &ChatCtx::default()), vec![Badge::Role("subscriber".into())]);
        // ties keep roles before image badges (stable sort, as in app.js)
        let t = badges(&json!({"badges":[{"type":"vip"}],"badges_v2":[{"image_url":"https://a/b.png"}]}), &ChatCtx::default());
        assert_eq!(t[0], Badge::Role("vip".into()));
    }

    #[test]
    fn message_runs_emotes_7tv_and_twemoji() {
        let mut ctx = ChatCtx::default();
        ctx.add_seven_tv(&json!({"emotes":[["KEKW","01ABC"],["bad","../x"]]}));
        let data = json!({"id":"m1","content":"hi [emote:37226:KEKLEO] KEKW lol 😂👍🏽 [emote:x:y]","sender":{"id":3,"username":"bob","identity":{"badges":[]}}}).to_string();
        let l = parse_message(&data, &ctx).unwrap();
        assert_eq!(l.user, "bob");
        assert_eq!(l.color, COLORS[3]);
        assert_eq!(l.runs, vec![
            Run::Text("hi ".into()),
            Run::Emote { url: "https://files.kick.com/emotes/37226/fullsize".into(), alt: "KEKLEO".into() },
            Run::Text(" ".into()),
            Run::Emote { url: "https://cdn.7tv.app/emote/01ABC/1x.webp".into(), alt: "KEKW".into() },
            Run::Text(" lol ".into()),
            Run::Emoji { url: twemoji_url("1f602") },
            Run::Emoji { url: twemoji_url("1f44d-1f3fd") },
            Run::Text(" [emote:x:y]".into()),
        ]);
        assert!(!ctx.seven_tv.contains_key("bad"));
        assert!(parse_message(r#"{"content":""}"#, &ctx).is_none());
    }

    #[test]
    fn dedupe_and_cap() {
        let mut v = ChatView::default();
        let l = |id: &str| ChatLine { id: id.into(), user: "u".into(), color: 0, badges: vec![], runs: vec![] };
        assert!(v.push(l("a")));
        assert!(!v.push(l("a")));
        for i in 0..100 { v.push(l(&i.to_string())); }
        assert_eq!(v.lines.len(), MAX_LINES);
    }

    #[test]
    fn pusher_url_validates() {
        // shape the daemon returns today (credentials), and the older one (pusher)
        let body = json!({"data":{"connections":[{"credentials":{"app_key":"32cbd69e4b950bf97679","cluster":"us2"},"provider":"pusher"}],"mode":"websocket"},"message":"success"}).to_string();
        assert!(pusher_url(&json!({"data":{"connections":[{"provider":"pusher","pusher":{"app_key":"k1","cluster":"eu"}}]}}).to_string()).unwrap().contains("ws-eu.pusher.com/app/k1"));
        assert_eq!(pusher_url(&body).unwrap(), "wss://ws-us2.pusher.com/app/32cbd69e4b950bf97679?protocol=7&client=js&version=8.4.0&flash=false");
        let bad = json!({"data":{"connections":[{"provider":"pusher","pusher":{"app_key":"a/b","cluster":"us2"}}]}}).to_string();
        assert!(pusher_url(&bad).is_none());
    }
}
