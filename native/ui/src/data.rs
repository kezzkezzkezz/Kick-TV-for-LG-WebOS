//! View models. Field names follow kick-daemon's JSON (lite_stream / lite_channel) so N2 can fill them
//! from /rpc/browse, /rpc/channel and getState. N1 ships fake data only.

#[derive(Clone, Debug, PartialEq)]
pub struct Stream {
    pub slug: String,
    pub name: String,
    pub live: bool,
    pub viewers: u32,
    pub title: String,
    pub category: String,
    pub followers: u32,
    pub uptime: String,
    pub lang: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Category { pub slug: String, pub name: String, pub viewers: u32 }

#[derive(Clone, Debug, Default)]
pub struct Data {
    pub following: Vec<Stream>,
    pub browse: Vec<Stream>,
    pub categories: Vec<Category>,
    pub signed_in: Option<String>,
}

impl Data {
    pub fn all_streams(&self) -> impl Iterator<Item = &Stream> { self.following.iter().chain(self.browse.iter()) }
    pub fn find(&self, slug: &str) -> Option<&Stream> { self.all_streams().find(|s| s.slug == slug) }
    pub fn search(&self, q: &str) -> Vec<Stream> {
        let q = q.trim().to_lowercase();
        if q.is_empty() { return vec![]; }
        let mut seen = std::collections::HashSet::new();
        self.all_streams().filter(|s| s.slug.contains(&q) || s.name.to_lowercase().contains(&q)).filter(|s| seen.insert(s.slug.clone())).cloned().collect()
    }
}

pub fn fmt_count(n: u32) -> String {
    if n >= 1_000_000 { format!("{:.1}M", n as f64 / 1e6) } else if n >= 10_000 { format!("{}K", n / 1000) } else if n >= 1000 { format!("{:.1}K", n as f64 / 1e3) } else { n.to_string() }
}

fn s(slug: &str, name: &str, live: bool, viewers: u32, title: &str, cat: &str, followers: u32, up: &str) -> Stream {
    Stream { slug: slug.into(), name: name.into(), live, viewers, title: title.into(), category: cat.into(), followers, uptime: up.into(), lang: "English".into() }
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
    }
}
