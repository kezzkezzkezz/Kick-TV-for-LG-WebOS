//! View models and their parsing from kick-daemon JSON (lite_stream / lite_channel / getState / search).
//! Parsing is pure so it is unit-tested against captured daemon replies (tests/fixtures).
use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Stream {
    pub slug: String,
    pub name: String,
    pub live: bool,
    pub viewers: u32,
    pub title: String,
    pub category: String,
    pub category_slug: String,
    pub followers: u32,
    /// Pre-formatted uptime (fake data); real channels use started_at.
    pub uptime: String,
    pub lang: String,
    pub avatar: String,
    pub thumb: String,
    pub channel_id: u64,
    pub user_id: u64,
    pub chatroom_id: u64,
    /// "YYYY-MM-DD HH:MM:SS" in UTC, as Kick's v2 channel API sends it.
    pub started_at: String,
    pub pinned: bool,
    /// Has a /rpc/channel (or browse) reply filled the live fields yet?
    pub loaded: bool,
    pub missing: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Category { pub slug: String, pub name: String, pub viewers: u32 }

/// Daemon reachability, shown as a banner when it is down.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum NetState { #[default] Connecting, Online, Down(String) }

#[derive(Clone, Debug, Default)]
pub struct Data {
    pub following: Vec<Stream>,
    /// Browse list for browse_cat ("" = all categories).
    pub browse: Vec<Stream>,
    pub browse_cat: String,
    /// Category the loaded browse list is for.
    pub browse_for: String,
    pub browse_loading: bool,
    pub browse_err: Option<String>,
    pub categories: Vec<Category>,
    pub signed_in: Option<String>,
    /// Sign-in details from getState (Account screen, chat send).
    pub account: Account,
    /// Fresh /rpc/channel replies by slug (channel page, player, chat ids).
    pub details: HashMap<String, Stream>,
    /// Kick search results for search_q.
    pub search: Vec<Stream>,
    pub search_q: String,
    pub search_loading: bool,
    pub net: NetState,
    /// getState has arrived at least once (the Following list is real, not just empty).
    pub have_state: bool,
}

fn num(v: Option<&Value>) -> u64 {
    match v {
        Some(Value::Number(n)) => n.as_u64().or_else(|| n.as_f64().map(|f| f.max(0.0) as u64)).unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<f64>().map(|f| f.max(0.0) as u64).unwrap_or(0),
        _ => 0,
    }
}
fn st(v: Option<&Value>) -> String {
    match v { Some(Value::String(s)) => s.clone(), Some(Value::Number(n)) => n.to_string(), _ => String::new() }
}

/// Thumbnail for a live channel whose v2 reply has none: the same web.kick.com endpoint browse returns.
pub fn live_thumb(channel_id: u64) -> String { format!("https://web.kick.com/api/v1/channels/{channel_id}/thumbnail.jpeg?height=360") }

impl Stream {
    /// One lite_stream, lite_channel or search entry. None without a slug.
    pub fn from_json(v: &Value) -> Option<Stream> {
        let slug = st(v.get("slug")).to_lowercase();
        if slug.is_empty() { return None; }
        let name = st(v.get("name"));
        let mut s = Stream {
            name: if name.is_empty() { slug.clone() } else { name },
            live: v.get("live").and_then(Value::as_bool).unwrap_or(false),
            viewers: num(v.get("viewers")).min(u32::MAX as u64) as u32,
            title: st(v.get("title")),
            category: st(v.get("category")),
            category_slug: st(v.get("categorySlug")),
            followers: num(v.get("followers")).min(u32::MAX as u64) as u32,
            lang: st(v.get("lang")),
            avatar: st(v.get("avatar")),
            thumb: st(v.get("thumb")),
            channel_id: num(v.get("channelId")),
            user_id: num(v.get("userId")),
            chatroom_id: num(v.get("chatroomId")),
            started_at: st(v.get("startedAt")),
            missing: v.get("missing").and_then(Value::as_bool).unwrap_or(false),
            loaded: true,
            slug,
            ..Default::default()
        };
        if s.live && s.thumb.is_empty() && s.channel_id > 0 { s.thumb = live_thumb(s.channel_id); }
        // browse sends 720p thumbnails; 360p is plenty for a 349 px card and a third of the bytes on the TV
        if s.thumb.starts_with("https://web.kick.com/") && s.thumb.ends_with("height=720") { s.thumb = format!("{}360", &s.thumb[..s.thumb.len() - 3]); }
        Some(s)
    }

    /// Fill live fields from a fresher reply, keeping what the reply lacks (browse has no ids, channel no lang).
    pub fn merge(&mut self, n: &Stream) {
        let keep = |a: &mut String, b: &String| if !b.is_empty() { *a = b.clone(); };
        self.live = n.live;
        self.viewers = n.viewers;
        self.title = n.title.clone();
        keep(&mut self.name, &n.name);
        keep(&mut self.category, &n.category);
        keep(&mut self.category_slug, &n.category_slug);
        keep(&mut self.lang, &n.lang);
        keep(&mut self.avatar, &n.avatar);
        if n.live { keep(&mut self.thumb, &n.thumb); } else { self.thumb.clear(); }
        if n.followers > 0 { self.followers = n.followers; }
        if n.channel_id > 0 { self.channel_id = n.channel_id; }
        if n.user_id > 0 { self.user_id = n.user_id; }
        if n.chatroom_id > 0 { self.chatroom_id = n.chatroom_id; }
        self.started_at = n.started_at.clone();
        self.missing = n.missing;
        self.loaded = true;
    }

    /// "3h 12m" from started_at (UTC) at now_ms, else the fake uptime.
    pub fn uptime_at(&self, now_ms: u64) -> String {
        match parse_utc(&self.started_at) {
            Some(t) if now_ms / 1000 > t => {
                let m = (now_ms / 1000 - t) / 60;
                if m >= 60 { format!("{}h {:02}m", m / 60, m % 60) } else { format!("{m}m") }
            }
            _ => self.uptime.clone(),
        }
    }
}

/// "YYYY-MM-DD HH:MM:SS" (or ISO with T/Z) as Unix seconds.
pub fn parse_utc(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    if b.len() < 19 { return None; }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, se) = (n(0..4)?, n(5..7)?, n(8..10)?, n(11..13)?, n(14..16)?, n(17..19)?);
    // days from civil (Howard Hinnant)
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (mo + if mo > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let t = days * 86400 + h * 3600 + mi * 60 + se;
    if t < 0 { None } else { Some(t as u64) }
}

/// Followed channels from getState: (slug, name, pinned) in stored order.
pub fn parse_followed(state: &Value) -> Vec<Stream> {
    let st = state.get("state").unwrap_or(state);
    st.get("channels").and_then(Value::as_array).map(|a| a.iter().filter_map(|c| {
        let slug = c.get("slug")?.as_str()?.to_lowercase();
        if slug.is_empty() { return None; }
        let name = c.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(&slug).to_string();
        Some(Stream { name, pinned: c.get("pinned").and_then(Value::as_bool).unwrap_or(false), slug, ..Default::default() })
    }).collect()).unwrap_or_default()
}

/// What getState says about the Kick account: the phone sign-in address and how far sign-in got.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Account {
    /// Kick OAuth sign-in done (chat can be sent).
    pub oauth: bool,
    /// A session token is stored (follows work).
    pub session: bool,
    /// Client ID and Secret are saved on the companion page.
    pub has_keys: bool,
    pub user: Option<String>,
    /// Companion page on the TV, e.g. http://10.1.1.252:8787
    pub url: String,
}

/// Shorten a message to n characters with an ellipsis.
pub fn short(s: &str, n: usize) -> String { if s.chars().count() <= n { s.to_string() } else { format!("{}…", s.chars().take(n.saturating_sub(1)).collect::<String>()) } }

pub fn parse_account(state: &Value) -> Account {
    let st = state.get("state").unwrap_or(state);
    let b = |k: &str| st.get(k).and_then(Value::as_bool).unwrap_or(false);
    let user = st.get("user").and_then(|u| ["username", "name", "slug"].iter().find_map(|k| u.get(*k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(String::from)));
    Account {
        oauth: b("signedIn"), session: b("hasSession"),
        has_keys: st.get("clientId").and_then(Value::as_str).map(|s| !s.is_empty()).unwrap_or(false) && b("hasSecret"),
        user, url: st.get("url").and_then(Value::as_str).unwrap_or("").to_string(),
    }
}

/// Signed-in username from getState (user.username / user.name), if signed in.
pub fn parse_user(state: &Value) -> Option<String> {
    let st = state.get("state").unwrap_or(state);
    if !st.get("signedIn").and_then(Value::as_bool).unwrap_or(false) && !st.get("hasSession").and_then(Value::as_bool).unwrap_or(false) { return None; }
    let u = st.get("user")?;
    ["username", "name", "slug"].iter().find_map(|k| u.get(*k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(String::from))
}

pub fn parse_streams(v: &Value, key: &str) -> Vec<Stream> {
    let mut seen = std::collections::HashSet::new();
    v.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(Stream::from_json).filter(|s| seen.insert(s.slug.clone())).collect()).unwrap_or_default()
}

pub fn parse_categories(v: &Value) -> Vec<Category> {
    v.get("categories").and_then(Value::as_array).map(|a| a.iter().filter_map(|c| {
        let slug = c.get("slug")?.as_str()?.to_string();
        Some(Category { name: c.get("name").and_then(Value::as_str).unwrap_or(&slug).to_string(), viewers: num(c.get("viewers")) as u32, slug })
    }).collect()).unwrap_or_default()
}

impl Data {
    pub fn all_streams(&self) -> impl Iterator<Item = &Stream> { self.details.values().chain(self.following.iter()).chain(self.browse.iter()).chain(self.search.iter()) }
    /// Best known view of a channel: fresh detail, else Following, Browse or Search.
    pub fn find(&self, slug: &str) -> Option<&Stream> {
        self.details.get(slug).or_else(|| self.following.iter().find(|s| s.slug == slug)).or_else(|| self.browse.iter().find(|s| s.slug == slug)).or_else(|| self.search.iter().find(|s| s.slug == slug))
    }
    pub fn is_following(&self, slug: &str) -> bool { self.following.iter().any(|s| s.slug == slug) }
    /// Instant local matches (Following + Browse) while Kick search is in flight or the daemon is down.
    pub fn local_search(&self, q: &str) -> Vec<Stream> {
        let q = q.trim().to_lowercase();
        if q.is_empty() { return vec![]; }
        let mut seen = std::collections::HashSet::new();
        self.following.iter().chain(self.browse.iter()).filter(|s| s.slug.contains(&q) || s.name.to_lowercase().contains(&q)).filter(|s| seen.insert(s.slug.clone())).cloned().collect()
    }
    /// Replace the Following list from getState, keeping live data already loaded for slugs still followed.
    pub fn set_followed(&mut self, list: Vec<Stream>) {
        let old: HashMap<String, Stream> = self.following.drain(..).map(|s| (s.slug.clone(), s)).collect();
        self.following = list.into_iter().map(|mut n| {
            if let Some(o) = old.get(&n.slug) { let (name, pinned) = (n.name.clone(), n.pinned); n = o.clone(); n.name = name; n.pinned = pinned; }
            else if let Some(d) = self.details.get(&n.slug) { let pinned = n.pinned; let name = n.name.clone(); n = d.clone(); n.pinned = pinned; if n.name.is_empty() { n.name = name; } }
            n
        }).collect();
        self.have_state = true;
    }
    /// A /rpc/channel reply: update details and the Following entry.
    pub fn apply_channel(&mut self, s: Stream) {
        if let Some(f) = self.following.iter_mut().find(|f| f.slug == s.slug) { let name = f.name.clone(); f.merge(&s); if s.name.is_empty() { f.name = name; } }
        for b in self.browse.iter_mut().chain(self.search.iter_mut()) { if b.slug == s.slug { b.merge(&s); } }
        match self.details.get_mut(&s.slug) { Some(d) => d.merge(&s), None => { self.details.insert(s.slug.clone(), s); } }
        if self.details.len() > 200 {
            // bounded: drop details not in Following
            let keep: std::collections::HashSet<String> = self.following.iter().map(|f| f.slug.clone()).collect();
            self.details.retain(|k, _| keep.contains(k));
        }
    }
}

pub fn fmt_count(n: u32) -> String {
    if n >= 1_000_000 { format!("{:.1}M", n as f64 / 1e6) } else if n >= 10_000 { format!("{}K", n / 1000) } else if n >= 1000 { format!("{:.1}K", n as f64 / 1e3) } else { n.to_string() }
}

fn s(slug: &str, name: &str, live: bool, viewers: u32, title: &str, cat: &str, followers: u32, up: &str) -> Stream {
    Stream { slug: slug.into(), name: name.into(), live, viewers, title: title.into(), category: cat.into(), followers, uptime: up.into(), lang: "English".into(), loaded: true, ..Default::default() }
}

/// Invented channels for screenshots and tests (not real Kick accounts).
pub fn fake() -> Data {
    let cats = [("just-chatting", "Just Chatting", 182_400), ("irl", "IRL", 96_100), ("slots", "Slots & Casino", 88_700), ("gta-v", "Grand Theft Auto V", 61_300),
        ("counter-strike-2", "Counter-Strike 2", 44_900), ("fortnite", "Fortnite", 31_250), ("rocket-league", "Rocket League", 22_800), ("minecraft", "Minecraft", 18_400),
        ("valorant", "VALORANT", 15_900), ("music", "Music", 9_850), ("chess", "Chess", 6_420), ("pools-hot-tubs-bikinis", "Pools, Hot Tubs & Bikinis", 5_100)];
    Data {
        following: vec![
            s("nightowl", "NightOwl", true, 12_480, "Late night IRL walk through Shibuya 🌃 come hang", "IRL", 410_000, "3h 12m"),
            s("pixelkat", "PixelKat", true, 3_920, "Ranked grind to Elite, then viewer games", "Rocket League", 88_200, "1h 05m"),
            s("tttone", "tttone", false, 0, "", "", 2_310, ""),
            s("grillmaster", "GrillMaster", false, 0, "", "", 54_000, ""),
            s("coastcam", "CoastCam", true, 640, "24/7 surf cam, Gold Coast · chill beats", "Just Chatting", 12_900, "21h 40m"),
        ],
        browse: vec![
            s("bigtalk", "BigTalk", true, 28_786, "Podcast LIVE with special guests — call-ins open", "Just Chatting", 1_200_000, "4h 51m"),
            s("roadtripper", "RoadTripper", true, 19_697, "IRL 🇯🇵 driving the R34 to Mt Fuji!", "IRL", 640_000, "6h 03m"),
            s("spinzone", "SpinZone", true, 12_200, "late stream / bonus hunt", "Slots & Casino", 380_000, "2h 18m"),
            s("citylife", "CityLife", true, 9_430, "NoPixel 4.0 — officer shifts all day", "Grand Theft Auto V", 220_000, "5h 00m"),
            s("clutchking", "ClutchKing", true, 7_210, "FACEIT level 10 grind | !crosshair", "Counter-Strike 2", 150_000, "3h 27m"),
            s("buildbattle", "BuildBattle", true, 5_880, "Zero build arena, viewer tourney at 9pm", "Fortnite", 98_000, "2h 41m"),
            s("lofiloop", "LofiLoop", true, 2_105, "lofi beats to code to 🎧", "Music", 45_300, "11h 12m"),
            s("gambitgm", "GambitGM", true, 1_640, "Speedruns + titled arena, 3+0", "Chess", 70_100, "1h 33m"),
            s("pixelkat", "PixelKat", true, 3_920, "Ranked grind to Elite, then viewer games", "Rocket League", 88_200, "1h 05m"),
            s("blockparty", "BlockParty", true, 1_210, "Hardcore day 214", "Minecraft", 33_000, "4h 09m"),
            s("nightowl", "NightOwl", true, 12_480, "Late night IRL walk through Shibuya 🌃 come hang", "IRL", 410_000, "3h 12m"),
            s("aimlabz", "AimLabz", true, 880, "Radiant coaching VOD reviews", "VALORANT", 21_700, "2h 02m"),
        ],
        categories: cats.iter().map(|(slug, name, v)| Category { slug: (*slug).into(), name: (*name).into(), viewers: *v }).collect(),
        signed_in: None,
        have_state: true,
        net: NetState::Online,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn channel_reply_parses_ids_and_string_followers() {
        let v = json!({"slug":"rayj","name":"RayJ","avatar":"https://files.kick.com/a.webp","live":true,"viewers":1293,"title":"DAY 16","category":"IRL","thumb":"","playbackUrl":"x","channelId":47881351,"userId":48994954,"chatroomId":47593006,"followers":"63851","startedAt":"2026-12-14 06:13:22"});
        let s = Stream::from_json(&v).unwrap();
        assert_eq!((s.followers, s.chatroom_id, s.user_id, s.viewers), (63851, 47593006, 48994954, 1293));
        assert_eq!(s.thumb, live_thumb(47881351), "live channel without thumb gets the web.kick.com thumbnail");
        let t = parse_utc("2026-12-14 06:13:22").unwrap();
        assert_eq!(s.uptime_at((t + 3 * 3600 + 12 * 60 + 5) * 1000), "3h 12m");
        assert_eq!(s.uptime_at((t + 59) * 1000), "0m");
    }

    #[test]
    fn utc_parse_matches_known_epoch() {
        assert_eq!(parse_utc("1970-01-01 00:00:00"), Some(0));
        assert_eq!(parse_utc("2026-12-14T06:13:22Z"), Some(1797228802));
        assert_eq!(parse_utc("bad"), None);
    }

    #[test]
    fn followed_merge_keeps_loaded_live_data() {
        let mut d = Data::default();
        d.set_followed(parse_followed(&json!({"state":{"channels":[{"slug":"tttone","name":"tttone","pinned":false},{"slug":"rayj","name":"RayJ","pinned":true}]}})));
        assert_eq!(d.following.len(), 2);
        assert!(d.following[1].pinned && !d.following[1].loaded);
        d.apply_channel(Stream::from_json(&json!({"slug":"rayj","name":"RayJ","live":true,"viewers":10,"channelId":5})).unwrap());
        assert!(d.following[1].live);
        d.set_followed(parse_followed(&json!({"channels":[{"slug":"rayj","name":"RayJ","pinned":false}]})));
        assert_eq!(d.following.len(), 1);
        assert!(d.following[0].live && !d.following[0].pinned, "live data kept, pinned from state");
        assert_eq!(d.find("rayj").unwrap().viewers, 10);
    }

    #[test]
    fn offline_reply_clears_thumb_and_streams_dedupe() {
        let mut a = Stream::from_json(&json!({"slug":"x","live":true,"channelId":1})).unwrap();
        a.merge(&Stream::from_json(&json!({"slug":"x","live":false})).unwrap());
        assert!(!a.live && a.thumb.is_empty());
        let v = json!({"streams":[{"slug":"a","viewers":3},{"slug":"A","viewers":2},{"name":"noslug"}]});
        assert_eq!(parse_streams(&v, "streams").len(), 1);
        let b = Stream::from_json(&json!({"slug":"b","live":true,"thumb":"https://web.kick.com/api/v1/channels/9/thumbnail.jpeg?height=720"})).unwrap();
        assert_eq!(b.thumb, "https://web.kick.com/api/v1/channels/9/thumbnail.jpeg?height=360");
        assert_eq!(parse_categories(&json!({"categories":[{"name":"IRL","slug":"irl","viewers":5}]}))[0].viewers, 5);
    }

    #[test]
    fn account_from_state() {
        let a = parse_account(&json!({"state": {"signedIn": true, "hasSession": false, "clientId": "abc", "hasSecret": true, "user": {"name": "kezz"}, "url": "http://10.1.1.252:8787"}}));
        assert_eq!(a, Account { oauth: true, session: false, has_keys: true, user: Some("kezz".into()), url: "http://10.1.1.252:8787".into() });
        let a = parse_account(&json!({"signedIn": false, "clientId": "", "hasSecret": true}));
        assert!(!a.oauth && !a.has_keys && a.user.is_none() && a.url.is_empty());
    }

    #[test]
    fn user_only_when_signed_in() {
        assert_eq!(parse_user(&json!({"signedIn":true,"user":{"username":"kezz"}})), Some("kezz".into()));
        assert_eq!(parse_user(&json!({"signedIn":false,"user":{"username":"kezz"}})), None);
    }
}
