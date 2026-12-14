//! Kick / 7TV HTTP client (reqwest + rustls) and the read-only projections service.js returns to the TV UI.
use crate::state::AppState;
use crate::util::{self, truthy};
use axum::body::Bytes;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::Method;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

pub const UA: &str = "Mozilla/5.0 (Web0S; Linux/SmartTV) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/87.0.4280.88 Safari/537.36";
pub const MAX_BODY: usize = 8 * 1024 * 1024;
pub const TIMEOUT: Duration = Duration::from_secs(12);

/// Outbound addresses must be public: blocks DNS answers that point *.kick.com / *.7tv.* at the LAN.
pub fn is_public(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(a) => {
            let o = a.octets();
            !(a.is_loopback() || a.is_private() || a.is_link_local() || a.is_unspecified() || a.is_broadcast()
                || a.is_documentation() || a.is_multicast() || o[0] == 0 || (o[0] == 100 && (o[1] & 0xc0) == 64) || o[0] >= 240)
        }
        IpAddr::V6(a) => {
            let s0 = a.segments()[0];
            !(a.is_loopback() || a.is_unspecified() || a.is_multicast() || (s0 & 0xfe00) == 0xfc00 || (s0 & 0xffc0) == 0xfe80)
        }
    }
}

struct PublicResolver;
impl reqwest::dns::Resolve for PublicResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let host = name.as_str().to_string();
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await?.filter(|a| is_public(a.ip())).collect();
            if addrs.is_empty() {
                return Err(format!("{host} has no public address").into());
            }
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

pub struct Req {
    pub host: String,
    pub path: String,
    pub method: Method,
    pub body: Option<Vec<u8>>,
    pub headers: Vec<(String, String)>,
    pub referer: bool,
    pub limit: usize,
}

impl Req {
    pub fn get(host: &str, path: &str) -> Self {
        Req { host: host.into(), path: path.into(), method: Method::GET, body: None, headers: vec![], referer: true, limit: MAX_BODY }
    }
    pub fn post(host: &str, path: &str, body: impl Into<Vec<u8>>) -> Self {
        let mut r = Req::get(host, path);
        r.method = Method::POST;
        r.body = Some(body.into());
        r
    }
    pub fn method(mut self, m: Method) -> Self {
        self.method = m;
        self
    }
    pub fn header(mut self, k: &str, v: &str) -> Self {
        self.headers.push((k.into(), v.into()));
        self
    }
    pub fn headers(mut self, hs: Vec<(String, String)>) -> Self {
        self.headers.extend(hs);
        self
    }
    pub fn no_referer(mut self) -> Self {
        self.referer = false;
        self
    }
    pub fn limit(mut self, n: usize) -> Self {
        self.limit = n;
        self
    }
}

pub struct Resp {
    pub status: u16,
    pub body: Bytes,
    pub ctype: Option<String>,
}
impl Resp {
    pub fn json(&self) -> Option<Value> {
        serde_json::from_slice(&self.body).ok()
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

fn err_string(e: reqwest::Error) -> String {
    if e.is_timeout() {
        return "timeout".into();
    }
    let e = e.without_url();
    let mut s = e.to_string();
    let mut src = std::error::Error::source(&e);
    while let Some(x) = src {
        s.push_str(": ");
        s.push_str(&x.to_string());
        src = x.source();
    }
    s
}

pub struct Kick {
    client: reqwest::Client,
    /// Test hook: host (or "*") -> base URL such as http://127.0.0.1:PORT.
    overrides: HashMap<String, String>,
}

impl Kick {
    pub fn new() -> Self {
        Self::with_overrides(HashMap::new())
    }
    pub fn with_overrides(overrides: HashMap<String, String>) -> Self {
        let client = reqwest::Client::builder()
            .http1_only()
            .pool_max_idle_per_host(8)
            .pool_idle_timeout(Duration::from_secs(60))
            .timeout(TIMEOUT)
            .connect_timeout(Duration::from_secs(8))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .dns_resolver(Arc::new(PublicResolver))
            .build()
            .expect("reqwest client");
        Kick { client, overrides }
    }

    fn base(&self, host: &str) -> String {
        self.overrides.get(host).or_else(|| self.overrides.get("*")).cloned().unwrap_or_else(|| format!("https://{host}"))
    }

    /// service.js req(): Chrome-like headers, Referer kick.com unless disabled, 12 s timeout, body cap.
    pub async fn request(&self, r: Req) -> Result<Resp, String> {
        let url = format!("{}{}", self.base(&r.host), r.path);
        let mut h = HeaderMap::new();
        h.insert(reqwest::header::USER_AGENT, HeaderValue::from_static(UA));
        h.insert(reqwest::header::ACCEPT, HeaderValue::from_static("application/json, text/plain, */*"));
        h.insert(reqwest::header::ACCEPT_LANGUAGE, HeaderValue::from_static("en-US,en;q=0.9"));
        if r.referer {
            h.insert(reqwest::header::REFERER, HeaderValue::from_static("https://kick.com/"));
        }
        for (k, v) in &r.headers {
            let name = HeaderName::from_bytes(k.as_bytes()).map_err(|_| "bad header name".to_string())?;
            let val = HeaderValue::from_str(v).map_err(|_| format!("invalid characters in {k} header"))?;
            h.insert(name, val);
        }
        let mut rb = self.client.request(r.method, &url).headers(h);
        if let Some(b) = r.body {
            rb = rb.body(b);
        }
        let mut resp = rb.send().await.map_err(err_string)?;
        let status = resp.status().as_u16();
        let ctype = resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).map(str::to_string);
        if let Some(len) = resp.content_length() {
            if len as usize > r.limit {
                return Err("too large".into());
            }
        }
        let mut buf: Vec<u8> = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(err_string)? {
            if buf.len() + chunk.len() > r.limit {
                return Err("too large".into());
            }
            buf.extend_from_slice(&chunk);
        }
        Ok(Resp { status, body: Bytes::from(buf), ctype })
    }
}

impl Default for Kick {
    fn default() -> Self {
        Self::new()
    }
}

/// JavaScript encodeURIComponent.
pub fn enc(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// first truthy value (JS a || b), cloned.
fn t(v: Option<&Value>) -> Option<&Value> {
    v.filter(|x| truthy(Some(x)))
}
fn or(vals: &[Option<&Value>], fallback: Value) -> Value {
    vals.iter().find_map(|v| t(*v)).cloned().unwrap_or(fallback)
}

pub fn thumb_of(v: Option<&Value>) -> String {
    let Some(v) = t(v) else { return String::new() };
    if let Value::String(s) = v {
        return s.clone();
    }
    for k in ["url", "src"] {
        if let Some(x) = t(v.get(k)) {
            return util::js_string(Some(x));
        }
    }
    let srcset = or(&[v.get("srcset"), v.get("srcSet")], json!(""));
    let srcset = srcset.as_str().unwrap_or("");
    let tokens: Vec<&str> = srcset.split(|c: char| c.is_whitespace() || c == ',').filter(|x| x.starts_with("https:")).collect();
    for tok in &tokens {
        if let Some(i) = tok.rfind("height=360") {
            return tok[..i + 10].to_string();
        }
    }
    tokens.first().map(|s| s.to_string()).unwrap_or_default()
}

pub fn lite_stream(c: &Value) -> Value {
    let null = Value::Null;
    let ch = c.get("channel").unwrap_or(&null);
    let u = ch.get("user").unwrap_or(&null);
    let cat = c.get("categories").and_then(|a| a.get(0)).unwrap_or(&null);
    json!({
        "slug": or(&[ch.get("slug")], c.get("slug").cloned().unwrap_or(Value::Null)),
        "name": or(&[u.get("username")], ch.get("slug").cloned().unwrap_or(Value::Null)),
        "avatar": or(&[u.get("profile_pic"), u.get("profilePic")], json!("")),
        "live": true,
        "viewers": or(&[c.get("viewer_count")], json!(0)),
        "title": or(&[c.get("session_title")], json!("")),
        "category": or(&[cat.get("name")], json!("")),
        "categorySlug": or(&[cat.get("slug")], json!("")),
        "thumb": thumb_of(c.get("thumbnail")),
        "lang": or(&[c.get("language")], json!(""))
    })
}

pub fn lite_channel(slug: &str, j: &Value) -> Value {
    let null = Value::Null;
    let ls = j.get("livestream").unwrap_or(&null);
    let live = truthy(ls.get("is_live"));
    let cat = if live { ls.get("categories").and_then(|a| a.get(0)).unwrap_or(&null) } else { &null };
    let user = j.get("user").unwrap_or(&null);
    json!({
        "slug": or(&[j.get("slug")], json!(slug)),
        "name": or(&[user.get("username")], json!(slug)),
        "avatar": or(&[user.get("profile_pic"), user.get("profilePic")], json!("")),
        "live": live,
        "viewers": if live { or(&[ls.get("viewer_count")], json!(0)) } else { json!(0) },
        "title": if live { or(&[ls.get("session_title")], json!("")) } else { json!("") },
        "category": or(&[cat.get("name")], json!("")),
        "thumb": if live { thumb_of(ls.get("thumbnail")) } else { String::new() },
        "playbackUrl": or(&[j.get("playback_url")], json!("")),
        "channelId": or(&[j.get("id")], Value::Null),
        "userId": or(&[j.get("user_id"), user.get("id")], Value::Null),
        "chatroomId": or(&[j.get("chatroom").and_then(|c| c.get("id"))], Value::Null),
        "followers": or(&[j.get("followers_count"), j.get("followersCount")], json!(0)),
        "startedAt": if live { or(&[ls.get("created_at"), ls.get("start_time")], Value::Null) } else { Value::Null }
    })
}

fn slug_re(s: &str) -> bool {
    crate::store::is_valid_slug(s)
}

async fn kick_get(s: &AppState, path: &str) -> Result<Resp, String> {
    s.kick.request(Req::get("kick.com", path)).await
}

pub async fn rpc_fetch(s: &AppState, p: &Value) -> Result<Value, String> {
    let path = p.get("path").and_then(Value::as_str).unwrap_or("");
    if path.is_empty() || !path.bytes().all(|b| (0x21..=0x7e).contains(&b)) || !(path.starts_with("/api/") || path.starts_with("/stream/")) {
        return Err("bad path".into());
    }
    let r = kick_get(s, path).await?;
    Ok(json!({"status": r.status, "body": r.text()}))
}

pub async fn browse(s: &AppState, p: &Value) -> Result<Value, String> {
    let mut page = util::js_number_or_null(p.get("page"));
    if page.as_f64().map_or(true, |f| f < 1.0) {
        page = json!(1);
    }
    let cat = p.get("category").and_then(Value::as_str).filter(|c| (1..=60).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')).unwrap_or("");
    let path = format!("/stream/livestreams/en?page={page}&limit=48&sort=desc{}", if cat.is_empty() { String::new() } else { format!("&subcategory={cat}") });
    let r = kick_get(s, &path).await?;
    let j = r.json();
    let data = j.as_ref().and_then(|j| j.get("data")).and_then(Value::as_array);
    let (Some(j), Some(data), 200) = (j.as_ref(), data, r.status) else { return Err(format!("kick {}", r.status)) };
    let streams: Vec<Value> = data
        .iter()
        .map(lite_stream)
        .filter(|st| truthy(st.get("slug")) && (cat.is_empty() || !truthy(st.get("categorySlug")) || st["categorySlug"] == cat))
        .collect();
    Ok(json!({"streams": streams, "more": !data.is_empty() && truthy(j.get("next_page_url"))}))
}

pub async fn categories(s: &AppState) -> Result<Value, String> {
    let r = kick_get(s, "/api/v1/subcategories?page=1&limit=24").await?;
    let j = r.json();
    let Some(data) = j.as_ref().and_then(|j| j.get("data")).and_then(Value::as_array).filter(|_| r.status == 200) else { return Err(format!("kick {}", r.status)) };
    let cats: Vec<Value> = data.iter().map(|c| json!({"name": c.get("name").cloned().unwrap_or(Value::Null), "slug": c.get("slug").cloned().unwrap_or(Value::Null), "viewers": or(&[c.get("viewers")], json!(0))})).collect();
    Ok(json!({"categories": cats}))
}

pub async fn channel(s: &AppState, p: &Value) -> Result<Value, String> {
    let slug = p.get("slug").and_then(Value::as_str).unwrap_or("");
    if !slug_re(slug) {
        return Err("bad slug".into());
    }
    let r = kick_get(s, &format!("/api/v2/channels/{}", enc(slug))).await?;
    if r.status == 404 {
        return Ok(json!({"channel": {"slug": slug, "name": slug, "live": false, "missing": true}}));
    }
    match (r.status, r.json()) {
        (200, Some(j)) => Ok(json!({"channel": lite_channel(slug, &j)})),
        (st, _) => Err(format!("kick {st}")),
    }
}

/// Live status for many channels in one call (the native TV app's Following screen): the same object
/// /rpc/channel returns for each slug, in request order, at most 5 Kick lookups at a time. A slug whose
/// lookup fails gets {slug, error} so one bad channel does not fail the batch. New in N2; nothing else
/// changes, so the web app (which calls /rpc/channel per slug) is unaffected.
pub async fn channel_batch(s: &AppState, p: &Value) -> Result<Value, String> {
    use futures_util::stream::{self, StreamExt};
    let Some(list) = p.get("slugs").and_then(Value::as_array) else { return Err("bad slugs".into()) };
    if list.is_empty() || list.len() > 60 {
        return Err("bad slugs".into());
    }
    let mut slugs: Vec<String> = vec![];
    for v in list {
        let Some(slug) = v.as_str().filter(|x| slug_re(x)) else { return Err("bad slug".into()) };
        if !slugs.iter().any(|x| x.eq_ignore_ascii_case(slug)) {
            slugs.push(slug.to_string());
        }
    }
    let out: Vec<Value> = stream::iter(slugs)
        .map(|slug| async move {
            match channel(s, &json!({ "slug": slug })).await {
                Ok(v) => v.get("channel").cloned().unwrap_or(Value::Null),
                Err(e) => json!({"slug": slug, "error": e}),
            }
        })
        .buffered(5)
        .collect()
        .await;
    Ok(json!({ "channels": out }))
}

pub async fn search(s: &AppState, p: &Value) -> Result<Value, String> {
    let q = if truthy(p.get("q")) { util::js_string(p.get("q")) } else { String::new() };
    let q = q.trim();
    let n = q.encode_utf16().count();
    if !(1..=40).contains(&n) {
        return Err("bad query".into());
    }
    let r = kick_get(s, &format!("/api/search?searched_word={}", enc(q))).await?;
    let Some(j) = r.json().filter(|_| r.status == 200) else { return Err(format!("kick {}", r.status)) };
    let null = Value::Null;
    let out: Vec<Value> = j
        .get("channels")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .take(30)
                .map(|c| {
                    let u = c.get("user").unwrap_or(&null);
                    json!({"slug": c.get("slug").cloned().unwrap_or(Value::Null),
                        "name": or(&[u.get("username")], c.get("slug").cloned().unwrap_or(Value::Null)),
                        "avatar": or(&[u.get("profilePic"), u.get("profile_pic")], json!("")),
                        "live": truthy(c.get("isLive")) || truthy(c.get("is_live")),
                        "followers": or(&[c.get("followersCount"), c.get("followers_count")], json!(0))})
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(json!({"channels": out}))
}

pub async fn chat_connection(s: &AppState, p: &Value) -> Result<Value, String> {
    let id = match p.get("channelId") {
        Some(Value::Number(n)) if n.as_f64().is_some_and(|f| f > 0.0) => n.to_string(),
        _ => return Err("bad channel id".into()),
    };
    let body = json!({"client": {"id": s.chat_client_id, "type": "web"}, "capabilities": {"accepted_providers": [{"provider": "pusher"}]}}).to_string();
    let r = s
        .kick
        .request(Req::post("web.kick.com", &format!("/api/v1/realtime/channels/{id}/chat/connection"), body).header("Content-Type", "application/json").header("x-app-platform", "web"))
        .await?;
    Ok(json!({"status": r.status, "body": r.text()}))
}

fn only_str<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    use serde::Deserialize;
    Ok(match Value::deserialize(d)? {
        Value::String(s) => Some(s),
        _ => None,
    })
}
#[derive(serde::Deserialize)]
struct SevenEmote {
    #[serde(default, deserialize_with = "only_str")]
    name: Option<String>,
    #[serde(default, deserialize_with = "only_str")]
    id: Option<String>,
}
#[derive(serde::Deserialize)]
struct SevenSet {
    #[serde(default)]
    emotes: Vec<Option<SevenEmote>>,
}
#[derive(serde::Deserialize)]
struct SevenUser {
    #[serde(default)]
    emote_set: Option<SevenSet>,
}

pub async fn seven_tv(s: &AppState, p: &Value) -> Result<Value, String> {
    let global = p.get("global") == Some(&Value::Bool(true));
    let uid = match p.get("userId") {
        Some(Value::Number(n)) if n.as_f64().is_some_and(|f| f > 0.0) => Some(n.to_string()),
        _ => None,
    };
    if !global && uid.is_none() {
        return Err("bad user".into());
    }
    let path = if global { "/v3/emote-sets/global".to_string() } else { format!("/v3/users/kick/{}", uid.unwrap_or_default()) };
    let r = s.kick.request(Req::get("7tv.io", &path).no_referer()).await?;
    if r.status != 200 {
        return Ok(json!({"emotes": []}));
    }
    // Typed, field-skipping parse: 7TV user payloads are large, and a full serde_json::Value tree of them
    // costs several MB of heap that musl malloc keeps resident afterwards.
    let set: Option<SevenSet> = if global {
        serde_json::from_slice(&r.body).ok()
    } else {
        serde_json::from_slice::<SevenUser>(&r.body).ok().and_then(|u| u.emote_set)
    };
    let mut out = Vec::new();
    for e in set.map(|s| s.emotes).unwrap_or_default().into_iter().flatten() {
        if out.len() >= 3000 {
            break;
        }
        if let (Some(n), Some(i)) = (e.name, e.id) {
            out.push(json!([n, i]));
        }
    }
    Ok(json!({"emotes": out}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_ip_filter() {
        for ip in ["10.1.1.252", "127.0.0.1", "192.168.1.1", "172.16.0.1", "169.254.1.1", "100.64.0.1", "0.0.0.0", "::1", "fd00::1", "fe80::1", "::ffff:10.0.0.1"] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["104.18.1.1", "1.1.1.1", "2606:4700::1"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn encode_and_thumbs() {
        assert_eq!(enc("a b/é!"), "a%20b%2F%C3%A9!");
        assert_eq!(thumb_of(Some(&json!("https://x/y.jpg"))), "https://x/y.jpg");
        assert_eq!(thumb_of(Some(&json!({"src": "https://a"}))), "https://a");
        let ss = json!({"srcset": "https://img/1?height=160 160w, https://img/1?height=360 360w, https://img/1?height=720 720w"});
        assert_eq!(thumb_of(Some(&ss)), "https://img/1?height=360");
        assert_eq!(thumb_of(Some(&json!({"srcset": "https://only/one 1x"}))), "https://only/one");
        assert_eq!(thumb_of(None), "");
    }

    #[test]
    fn projections_match_service_js() {
        let c = json!({"channel": {"slug": "xqc", "user": {"username": "xQc", "profile_pic": "p"}}, "viewer_count": 5, "session_title": "t",
            "categories": [{"name": "Just Chatting", "slug": "just-chatting"}], "thumbnail": {"src": "https://th"}, "language": "en"});
        assert_eq!(lite_stream(&c), json!({"slug": "xqc", "name": "xQc", "avatar": "p", "live": true, "viewers": 5, "title": "t", "category": "Just Chatting", "categorySlug": "just-chatting", "thumb": "https://th", "lang": "en"}));
        let j = json!({"id": 668, "user_id": 676, "slug": "xqc", "user": {"username": "xQc"}, "chatroom": {"id": 9}, "followers_count": 10, "playback_url": "https://pb",
            "livestream": {"is_live": true, "viewer_count": 3, "session_title": "s", "categories": [{"name": "GTA"}], "thumbnail": {"url": "https://t"}, "created_at": "2026-12-13"}});
        let l = lite_channel("xqc", &j);
        assert_eq!(l["live"], true);
        assert_eq!(l["userId"], 676);
        assert_eq!(l["chatroomId"], 9);
        assert_eq!(l["thumb"], "https://t");
        assert_eq!(l["category"], "GTA");
        let off = lite_channel("abc", &json!({"livestream": null}));
        assert_eq!(off, json!({"slug": "abc", "name": "abc", "avatar": "", "live": false, "viewers": 0, "title": "", "category": "", "thumb": "", "playbackUrl": "", "channelId": null, "userId": null, "chatroomId": null, "followers": 0, "startedAt": null}));
    }
}
