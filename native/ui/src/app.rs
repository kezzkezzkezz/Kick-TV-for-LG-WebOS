//! App state machine: navigation, focus and Back/Exit handling, plus the data flow with kick-daemon.
//! Pure logic (no I/O): it queues requests in `out` and takes replies through `apply`, so it is unit-tested
//! with key sequences and canned replies; render.rs draws whatever state this holds.
use crate::chat::ChatView;
use crate::data::{parse_account, parse_categories, parse_followed, parse_streams, parse_user, Category, Data, NetState, Stream};
use crate::images::Images;
use crate::net::{ChatEvent, Req, Res};
use crate::focus::{grid, rows_move, Dir};
use crate::vod::{self, Vod};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key { Up, Down, Left, Right, Ok, Back, Exit, Red, Green, Yellow, Blue, Char(char),
    /// Remote media keys (when the TV delivers them): play/pause, rewind, fast forward.
    PlayPause, Rewind, FastForward }

/// LG remote: SDL scancode (LG fork offset 20) and keysym (offset 24). Escape/Enter for desktop testing.
pub fn key_from_lg(scancode: i32, sym: i32) -> Option<Key> {
    Some(match scancode {
        82 => Key::Up, 81 => Key::Down, 80 => Key::Left, 79 => Key::Right, 40 | 88 => Key::Ok,
        482 => Key::Back,
        261 => Key::PlayPause, 285 => Key::Rewind, 286 => Key::FastForward, 486 => Key::Red, 487 => Key::Green, 488 => Key::Yellow, 489 => Key::Blue,
        30..=38 => Key::Char((b'1' + (scancode - 30) as u8) as char), 39 => Key::Char('0'),
        _ => match sym {
            27 | 0x4000010e => Key::Back,
            13 => Key::Ok,
            0x4000011d => Key::Exit, // SDLK_APP? placeholder until the EXIT key is logged on the TV
            s if (b'a' as i32..=b'z' as i32).contains(&s) => Key::Char(s as u8 as char),
            _ => return None,
        },
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav { Following, Browse, Categories, Search, Account }
pub const NAVS: [Nav; 5] = [Nav::Following, Nav::Browse, Nav::Categories, Nav::Search, Nav::Account];
impl Nav {
    pub fn label(&self) -> &'static str { match self { Nav::Following => "Following", Nav::Browse => "Browse", Nav::Categories => "Categories", Nav::Search => "Search", Nav::Account => "Account" } }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Layer { Channel(String), Player(String) }

/// What the player layer is playing.
#[derive(Clone, Debug, PartialEq)]
pub struct VodPlay {
    pub slug: String,
    pub vod: Vod,
    /// Where playback starts (a seek restarts the session here).
    pub start_ms: u64,
}

/// Past streams of one channel, for its profile.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VodList {
    pub slug: String,
    pub items: Vec<Vod>,
    pub loading: bool,
    pub error: Option<String>,
}

/// VOD seek steps.
pub const SEEK_SHORT_MS: i64 = 10_000;
pub const SEEK_LONG_MS: i64 = 60_000;

#[derive(Clone, Debug, PartialEq)]
pub enum Action { None, Redraw, Play(String), PlayVod, SeekVod, Pause(bool), Stop, Exit }

pub const CARD_COLS: usize = 4;
pub const CAT_COLS: usize = 6;
pub const KB_COLS: usize = 7;
pub const KB_KEYS: [&str; 39] = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s", "t", "u", "v", "w", "x", "y", "z",
    "1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "space", "del", "clear"];

pub const COMPOSE_COLS: usize = 10;
/// Chat compose keyboard: letters, digits, punctuation, then Shift / Space / Del / Send.
pub const COMPOSE_KEYS: [&str; 50] = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s", "t", "u", "v", "w", "x", "y", "z",
    "1", "2", "3", "4", "5", "6", "7", "8", "9", "0", ".", ",", "!", "?", "'", "-", ":", "@", "#", "/", "shift", "space", "del", "send"];
pub const COMPOSE_MAX: usize = 200;

/// Typing a chat message over the player (needs a Kick sign-in on the TV's daemon).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Compose {
    pub text: String,
    pub idx: usize,
    pub shift: bool,
    pub sending: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct PlayerView {
    pub status: String,
    pub stats: Option<String>,
    pub show_stats: bool,
    /// Playing a past stream (no chat, seek, progress bar).
    pub vod: Option<VodPlay>,
    pub paused: bool,
    /// Position and length reported by the player session.
    pub pos_ms: u64,
    pub dur_ms: u64,
    /// A seek waiting for the shell (absolute ms).
    pub seek_to: Option<u64>,
    pub osd_until_ms: u64,
    pub loading: bool,
    pub error: Option<String>,
}

pub struct App {
    pub data: Data,
    pub nav: Nav,
    pub side: bool,
    pub side_idx: usize,
    pub fol_idx: usize,
    pub br_chip: usize,
    pub br_in_chips: bool,
    pub br_idx: usize,
    pub cat_idx: usize,
    pub query: String,
    pub kb_idx: usize,
    pub in_results: bool,
    pub res_idx: usize,
    pub layers: Vec<Layer>,
    pub ch_btn: usize,
    /// Profile: Some(i) while the focus is on past stream i (ch_btn is the button row).
    pub ch_vod: Option<usize>,
    pub vods: VodList,
    pub dialog: Option<usize>,
    pub player: PlayerView,
    pub toast: Option<(String, u64)>,
    pub now_ms: u64,
    /// Requests for the I/O shell (drained each loop).
    pub out: Vec<Req>,
    pub imgs: Images,
    pub chat: ChatView,
    pub compose: Option<Compose>,
    /// Category opened from Categories that is not one of the top chips.
    pub br_extra: Option<Category>,
    search_due: Option<u64>,
    last_refresh_ms: u64,
    chat_started: Option<String>,
}

/// Following live status refresh, like the web app.
pub const REFRESH_MS: u64 = 60_000;
/// Search waits for typing to pause.
pub const SEARCH_DEBOUNCE_MS: u64 = 450;

impl App {
    pub fn new(data: Data) -> App {
        App { data, nav: Nav::Following, side: false, side_idx: 0, fol_idx: 0, br_chip: 0, br_in_chips: false, br_idx: 0, cat_idx: 0,
            query: String::new(), kb_idx: 0, in_results: false, res_idx: 0, layers: vec![], ch_btn: 0, ch_vod: None, vods: VodList::default(), dialog: None,
            player: PlayerView::default(), toast: None, now_ms: 0, out: vec![], imgs: Images::default(),
            chat: ChatView { visible: true, ..Default::default() }, compose: None, br_extra: None, search_due: None, last_refresh_ms: 0, chat_started: None }
    }

    /// Real data: an empty app that asks the daemon for everything.
    pub fn live() -> App {
        let mut a = App::new(Data::default());
        a.out.extend([Req::State, Req::Categories, Req::Browse(String::new())]);
        a.data.browse_loading = true;
        a
    }

    pub fn take_out(&mut self) -> Vec<Req> { std::mem::take(&mut self.out) }

    /// A reply from the shell. Returns true if the screen should redraw.
    pub fn apply(&mut self, r: Res) -> bool {
        match r {
            Res::Online => {
                let was = self.data.net.clone();
                self.data.net = NetState::Online;
                if matches!(was, NetState::Down(_)) {
                    // back after an outage: refresh everything
                    self.out.extend([Req::State, Req::Categories]);
                    let cat = self.data.browse_cat.clone();
                    self.out.push(Req::Browse(cat));
                    if let Some(s) = self.playing().map(String::from) { self.restart_chat(&s); }
                }
                was != NetState::Online
            }
            Res::Down(e) => {
                let changed = !matches!(self.data.net, NetState::Down(_));
                self.data.net = NetState::Down(e);
                changed
            }
            Res::Changed => { self.out.push(Req::State); false }
            Res::State(Ok(v)) => {
                self.data.set_followed(parse_followed(&v));
                self.data.signed_in = parse_user(&v);
                self.data.account = parse_account(&v);
                let want: Vec<String> = self.data.following.iter().filter(|s| !s.loaded).map(|s| s.slug.clone()).collect();
                if !want.is_empty() { self.out.push(Req::Channels(want)); }
                if self.last_refresh_ms == 0 { self.last_refresh_ms = self.now_ms.max(1); }
                true
            }
            Res::State(Err(_)) => false,
            Res::Channel(slug, res) => {
                match res.ok().and_then(|v| Stream::from_json(&v)) {
                    Some(s) => self.data.apply_channel(s),
                    None => { if let Some(f) = self.data.following.iter_mut().find(|f| f.slug == slug) { f.loaded = true; } }
                }
                if self.playing() == Some(slug.as_str()) && self.chat_started.as_deref() != Some(slug.as_str()) { self.restart_chat(&slug); }
                true
            }
            Res::Browse(cat, res) => {
                if cat != self.data.browse_cat { return false; }
                self.data.browse_loading = false;
                match res {
                    Ok(v) => { self.data.browse = parse_streams(&v, "streams"); self.data.browse_err = None; self.data.browse_for = cat; }
                    Err(e) => self.data.browse_err = Some(e),
                }
                true
            }
            Res::Categories(Ok(v)) => { let c = parse_categories(&v); if !c.is_empty() { self.data.categories = c; } true }
            Res::Categories(Err(_)) => false,
            Res::Search(q, res) => {
                if q != self.query.trim() { return false; }
                self.data.search_loading = false;
                self.data.search = res.map(|v| parse_streams(&v, "channels")).unwrap_or_default();
                self.data.search_q = q;
                true
            }
            Res::Follow { slug, follow, result } => {
                match result {
                    Ok(_) => { self.out.push(Req::State); }
                    Err(e) => {
                        // undo the optimistic change
                        if follow { self.data.following.retain(|s| s.slug != slug); }
                        else if let Some(s) = self.data.find(&slug).cloned() { self.data.following.push(s); }
                        let msg = if e.contains("sign") || e.contains("401") || e.contains("session") { "Sign in on the Kick app to follow".to_string() } else { format!("Couldn't {} {slug}", if follow { "follow" } else { "unfollow" }) };
                        self.toast(&msg);
                    }
                }
                true
            }
            Res::Image(k, img) => { self.imgs.insert(&k, img); true }
            Res::ChatSent(r) => {
                let Some(c) = self.compose.as_mut() else { return false };
                match r {
                    Ok(_) => { self.compose = None; self.toast("Message sent"); }
                    Err(e) => {
                        c.sending = false;
                        let low = e.to_lowercase();
                        c.error = Some(if low.contains("sign") || low.contains("token") || low.contains("401") || low.contains("access") { "Not signed in to Kick: open Account on the left".to_string() }
                            else if low.contains("daemon down") { "The Kick service on the TV isn't answering".to_string() }
                            else { crate::data::short(&e, 90) });
                    }
                }
                true
            }
            Res::Videos(slug, res) => {
                if slug != self.vods.slug { return false; }
                self.vods.loading = false;
                match res {
                    Ok((v2, web)) => {
                        let mut list = vod::parse_list(&v2);
                        let w = web.as_deref().and_then(|t| vod::parse_list(t).ok());
                        if list.is_err() { if let Some(w) = &w { list = Ok(w.clone()); } }
                        match list {
                            Ok(mut l) => { if let Some(w) = &w { vod::merge_thumbs(&mut l, w); } self.vods.items = l; self.vods.error = None; }
                            Err(e) => self.vods.error = Some(e),
                        }
                    }
                    Err(e) => self.vods.error = Some(e),
                }
                if let Some(i) = self.ch_vod { if i >= self.vods.items.len() { self.ch_vod = if self.vods.items.is_empty() { None } else { Some(self.vods.items.len() - 1) }; } }
                true
            }
            Res::Chat(slug, ev) => {
                if slug != self.chat.slug { return false; }
                match ev {
                    ChatEvent::Status(s) => { self.chat.status = s; self.chat.dirty = true; }
                    ChatEvent::Ctx(c) => { self.chat.ctx = c; }
                    ChatEvent::Line(l) => { self.chat.push(l); }
                }
                false // chat redraws are throttled by the shell (chat.dirty)
            }
        }
    }

    fn restart_chat(&mut self, slug: &str) {
        let Some(d) = self.data.details.get(slug) else { self.out.push(Req::Channel(slug.to_string())); return };
        if d.chatroom_id == 0 { self.chat.status = "Chat unavailable".into(); return; }
        self.out.push(Req::ChatStart { slug: slug.to_string(), channel_id: d.channel_id, user_id: d.user_id, chatroom_id: d.chatroom_id });
        self.chat_started = Some(slug.to_string());
    }

    /// Category slug the current chip shows ("" = all).
    pub fn chip_cat(&self) -> String {
        if self.br_chip == 0 { return String::new(); }
        self.chip_categories().get(self.br_chip - 1).map(|c| c.slug.clone()).unwrap_or_default()
    }
    fn chip_categories(&self) -> Vec<Category> {
        let mut v: Vec<Category> = self.data.categories.iter().take(7).cloned().collect();
        if let Some(e) = &self.br_extra { if !v.iter().any(|c| c.slug == e.slug) { v.push(e.clone()); } }
        v
    }
    /// Ask for the Browse list of the current chip if it isn't the one loaded.
    fn sync_browse(&mut self) {
        let cat = self.chip_cat();
        if cat != self.data.browse_cat {
            self.data.browse_cat = cat.clone();
            self.data.browse_loading = true;
            self.data.browse_err = None;
            self.out.push(Req::Browse(cat));
        }
    }
    fn query_changed(&mut self) {
        self.res_idx = 0;
        let q = self.query.trim().to_string();
        if q.is_empty() { self.search_due = None; self.data.search.clear(); self.data.search_q.clear(); self.data.search_loading = false; }
        else { self.search_due = Some(self.now_ms + SEARCH_DEBOUNCE_MS); self.data.search_loading = true; }
    }

    /// Following: live channels first (pinned, then most viewers), then offline (pinned, then name), each section starting a new row.
    pub fn following_layout(&self) -> (Vec<&Stream>, Vec<usize>, Vec<usize>, usize) {
        let mut live: Vec<&Stream> = self.data.following.iter().filter(|s| s.live).collect();
        let mut off: Vec<&Stream> = self.data.following.iter().filter(|s| !s.live).collect();
        live.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.viewers.cmp(&a.viewers)));
        off.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        let live_rows = (live.len() + CARD_COLS - 1) / CARD_COLS;
        let mut items = vec![]; let mut rows = vec![]; let mut cols = vec![];
        for (i, s) in live.iter().enumerate() { items.push(*s); rows.push(i / CARD_COLS); cols.push(i % CARD_COLS); }
        for (i, s) in off.iter().enumerate() { items.push(*s); rows.push(live_rows + i / CARD_COLS); cols.push(i % CARD_COLS); }
        (items, rows, cols, live.len())
    }

    pub fn chips(&self) -> Vec<String> {
        let mut v = vec!["All".to_string()];
        v.extend(self.chip_categories().into_iter().map(|c| c.name));
        v
    }
    /// The loaded list when it is for this chip; otherwise the matching part of what is loaded (shown while the category loads).
    pub fn browse_items(&self) -> Vec<&Stream> {
        let chips = self.chips();
        let exact = self.data.browse_for == self.chip_cat();
        let name = chips.get(self.br_chip).cloned().unwrap_or_default();
        let mut seen = std::collections::HashSet::new();
        self.data.browse.iter().filter(|s| exact || self.br_chip == 0 || s.category == name).filter(|s| seen.insert(s.slug.clone())).collect()
    }
    /// Kick search results for the query, or local matches until they arrive.
    pub fn results(&self) -> Vec<Stream> {
        let q = self.query.trim();
        if !q.is_empty() && self.data.search_q == q { self.data.search.clone() } else { self.data.local_search(q) }
    }

    pub fn top(&self) -> Option<&Layer> { self.layers.last() }
    pub fn playing(&self) -> Option<&str> { match self.top() { Some(Layer::Player(s)) => Some(s), _ => None } }

    pub fn set_time(&mut self, ms: u64) -> bool {
        self.now_ms = ms;
        *self.imgs.now_ms.borrow_mut() = ms;
        let mut redraw = false;
        if let Some(due) = self.search_due { if ms >= due { self.search_due = None; self.out.push(Req::Search(self.query.trim().to_string())); } }
        if self.data.have_state && self.data.net == NetState::Online && self.last_refresh_ms > 0 && ms >= self.last_refresh_ms + REFRESH_MS {
            self.last_refresh_ms = ms;
            let all: Vec<String> = self.data.following.iter().map(|s| s.slug.clone()).collect();
            if !all.is_empty() { self.out.push(Req::Channels(all)); }
            if let Some(Layer::Channel(s)) | Some(Layer::Player(s)) = self.top().cloned() { self.out.push(Req::Channel(s)); }
        }
        if let Some((_, until)) = &self.toast { if ms >= *until { self.toast = None; redraw = true; } }
        redraw
    }
    pub fn osd_visible(&self) -> bool { self.player.loading || self.player.error.is_some() || self.now_ms < self.player.osd_until_ms }
    fn poke_osd(&mut self) { self.player.osd_until_ms = self.now_ms + 5000; }
    fn toast(&mut self, s: &str) { self.toast = Some((s.to_string(), self.now_ms + 2500)); }

    /// Profile of a channel: live status and its past streams.
    pub fn open_channel(&mut self, slug: &str) {
        self.layers.push(Layer::Channel(slug.to_string()));
        self.ch_btn = 0;
        self.ch_vod = None;
        self.vods = VodList { slug: slug.to_string(), loading: true, ..Default::default() };
        self.out.push(Req::Channel(slug.to_string()));
        self.out.push(Req::Videos(slug.to_string()));
    }
    /// Deep link / Watch: push the player layer.
    pub fn open_player(&mut self, slug: &str) -> Action {
        self.layers.push(Layer::Player(slug.to_string()));
        self.player = PlayerView { loading: true, status: "Loading…".into(), ..Default::default() };
        self.poke_osd();
        self.chat.reset(slug);
        self.chat_started = None;
        self.restart_chat(slug);
        Action::Play(slug.to_string())
    }

    /// Play a past stream from the profile (player layer on top of the profile).
    pub fn open_vod(&mut self, slug: &str, v: Vod) -> Action {
        self.layers.push(Layer::Player(slug.to_string()));
        let dur = v.duration_s * 1000;
        self.player = PlayerView { loading: true, status: "Loading…".into(), dur_ms: dur, vod: Some(VodPlay { slug: slug.to_string(), vod: v, start_ms: 0 }), ..Default::default() };
        self.poke_osd();
        self.chat.reset("");
        self.chat_started = None;
        Action::PlayVod
    }

    pub fn playing_vod(&self) -> bool { self.playing().is_some() && self.player.vod.is_some() }

    /// Shell took the pending seek.
    pub fn take_seek(&mut self) -> Option<u64> { self.player.seek_to.take() }

    fn vod_seek(&mut self, delta_ms: i64) -> Action {
        let dur = self.player.dur_ms;
        let cur = self.player.seek_to.unwrap_or(self.player.pos_ms) as i64;
        let mut t = (cur + delta_ms).max(0);
        if dur > 0 { t = t.min(dur as i64 - 1000).max(0); }
        self.player.seek_to = Some(t as u64);
        self.player.pos_ms = t as u64;
        if let Some(v) = self.player.vod.as_mut() { v.start_ms = t as u64; }
        self.player.loading = true;
        self.poke_osd();
        Action::SeekVod
    }

    fn vod_toggle_pause(&mut self) -> Action {
        self.player.paused = !self.player.paused;
        self.poke_osd();
        Action::Pause(self.player.paused)
    }

    pub fn handle(&mut self, k: Key) -> Action {
        if k == Key::Exit { return Action::Exit; }
        if let Some(i) = self.dialog {
            return match k {
                Key::Left | Key::Right => { self.dialog = Some(1 - i); Action::Redraw }
                Key::Ok => if i == 1 { Action::Exit } else { self.dialog = None; Action::Redraw },
                Key::Back => { self.dialog = None; Action::Redraw }
                _ => Action::None,
            };
        }
        match self.top().cloned() {
            Some(Layer::Player(_)) => return self.handle_player(k),
            Some(Layer::Channel(slug)) => return self.handle_channel(k, &slug),
            None => {}
        }
        if self.side { self.handle_side(k) } else { self.handle_content(k) }
    }

    fn handle_player(&mut self, k: Key) -> Action {
        if self.compose.is_some() { return self.handle_compose(k); }
        if self.player.vod.is_some() { return self.handle_vod_player(k); }
        match k {
            Key::Yellow => {
                if self.data.account.oauth { self.compose = Some(Compose::default()); }
                else { self.toast("Sign in first: Account is in the left menu"); }
                Action::Redraw
            }
            Key::Back => {
                self.compose = None;
                self.layers.pop(); self.player = PlayerView::default();
                if self.chat_started.take().is_some() { self.out.push(Req::ChatStop); }
                Action::Stop
            }
            Key::Ok => { self.player.show_stats = !self.player.show_stats; self.poke_osd(); Action::Redraw }
            Key::Right | Key::Green | Key::Left => { self.chat.visible = !self.chat.visible; Action::Redraw }
            _ => { self.poke_osd(); Action::Redraw }
        }
    }

    /// Past stream playback: OK play/pause, Left/Right -/+10 s, long-press Left/Right (see vod_hold) -/+60 s,
    /// media keys, Back to the profile.
    fn handle_vod_player(&mut self, k: Key) -> Action {
        match k {
            Key::Back => {
                self.layers.pop(); self.player = PlayerView::default();
                Action::Stop
            }
            Key::Ok | Key::PlayPause => self.vod_toggle_pause(),
            Key::Left | Key::Rewind => self.vod_seek(-SEEK_SHORT_MS),
            Key::Right | Key::FastForward => self.vod_seek(SEEK_SHORT_MS),
            Key::Up | Key::Down => { self.poke_osd(); Action::Redraw }
            _ => { self.poke_osd(); Action::Redraw }
        }
    }

    /// A Left/Right press on a past stream was held: turn the 10 s step already taken into a 60 s step.
    pub fn vod_hold(&mut self, right: bool) -> Action {
        if !self.playing_vod() { return Action::None; }
        self.vod_seek(if right { SEEK_LONG_MS - SEEK_SHORT_MS } else { SEEK_SHORT_MS - SEEK_LONG_MS })
    }

    fn handle_compose(&mut self, k: Key) -> Action {
        let Some(c) = self.compose.as_mut() else { return Action::None };
        if c.sending { if k == Key::Back { self.compose = None; return Action::Redraw; } return Action::None; }
        c.error = None;
        let push = |c: &mut Compose, t: &str| { if c.text.chars().count() < COMPOSE_MAX { if c.shift { c.text.push_str(&t.to_uppercase()); c.shift = false; } else { c.text.push_str(t); } } };
        match k {
            Key::Back => { self.compose = None; Action::Redraw }
            Key::Char(ch) => { push(c, &ch.to_string()); Action::Redraw }
            Key::Red => { c.text.pop(); Action::Redraw }
            Key::Blue => { c.text.clear(); Action::Redraw }
            Key::Green => self.send_compose(),
            Key::Ok => match COMPOSE_KEYS[c.idx] {
                "shift" => { c.shift = !c.shift; Action::Redraw }
                "space" => { push(c, " "); Action::Redraw }
                "del" => { c.text.pop(); Action::Redraw }
                "send" => self.send_compose(),
                t => { push(c, t); Action::Redraw }
            },
            _ => {
                let Some(d) = Self::dir(k) else { return Action::None };
                if let Some(i) = grid(c.idx, COMPOSE_COLS, COMPOSE_KEYS.len(), d) { c.idx = i; Action::Redraw } else { Action::None }
            }
        }
    }

    fn send_compose(&mut self) -> Action {
        let Some(c) = self.compose.as_mut() else { return Action::None };
        let text = c.text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() { c.error = Some("Type a message first".into()); return Action::Redraw; }
        c.sending = true;
        self.out.push(Req::SendChat(text));
        Action::Redraw
    }

    fn handle_channel(&mut self, k: Key, slug: &str) -> Action {
        let live = self.data.find(slug).map(|s| s.live).unwrap_or(false);
        let nbtn = if live { 2 } else { 1 };
        let nv = if self.vods.slug == slug { self.vods.items.len() } else { 0 };
        if let Some(i) = self.ch_vod {
            let i = i.min(nv.saturating_sub(1));
            return match k {
                Key::Back => { self.layers.pop(); Action::Redraw }
                Key::Up => { self.ch_vod = None; Action::Redraw }
                Key::Left => { if i > 0 { self.ch_vod = Some(i - 1); Action::Redraw } else { Action::None } }
                Key::Right => { if i + 1 < nv { self.ch_vod = Some(i + 1); Action::Redraw } else { Action::None } }
                Key::Ok => {
                    let v = self.vods.items[i].clone();
                    if !v.playable() { self.toast("This past stream isn't public on Kick"); return Action::Redraw; }
                    self.open_vod(slug, v)
                }
                _ => Action::None,
            };
        }
        match k {
            Key::Back => { self.layers.pop(); Action::Redraw }
            Key::Down => { if nv > 0 { self.ch_vod = Some(0); Action::Redraw } else { Action::None } }
            Key::Left => { if self.ch_btn > 0 { self.ch_btn -= 1; Action::Redraw } else { Action::None } }
            Key::Right => { if self.ch_btn + 1 < nbtn { self.ch_btn += 1; Action::Redraw } else { Action::None } }
            Key::Ok => {
                let watch = live && self.ch_btn == 0;
                if watch { return self.open_player(slug); }
                let following = self.data.is_following(slug);
                let name = self.data.find(slug).map(|s| s.name.clone()).unwrap_or_else(|| slug.to_string());
                // optimistic; undone if the daemon refuses (Res::Follow error)
                if following {
                    self.data.following.retain(|s| s.slug != slug);
                    self.toast("Unfollowed");
                } else {
                    let s = self.data.find(slug).cloned().unwrap_or(Stream { slug: slug.to_string(), name: name.clone(), ..Default::default() });
                    self.data.following.push(s);
                    self.toast("Following");
                }
                self.out.push(Req::Follow { slug: slug.to_string(), name, follow: !following });
                Action::Redraw
            }
            _ => Action::None,
        }
    }

    fn handle_side(&mut self, k: Key) -> Action {
        match k {
            Key::Up => { if self.side_idx > 0 { self.side_idx -= 1; self.nav = NAVS[self.side_idx]; Action::Redraw } else { Action::None } }
            Key::Down => { if self.side_idx + 1 < NAVS.len() { self.side_idx += 1; self.nav = NAVS[self.side_idx]; Action::Redraw } else { Action::None } }
            Key::Right | Key::Ok => { self.side = false; Action::Redraw }
            Key::Back => {
                if self.nav != Nav::Following { self.nav = Nav::Following; self.side_idx = 0; } else { self.dialog = Some(0); }
                Action::Redraw
            }
            _ => Action::None,
        }
    }

    fn dir(k: Key) -> Option<Dir> { match k { Key::Up => Some(Dir::Up), Key::Down => Some(Dir::Down), Key::Left => Some(Dir::Left), Key::Right => Some(Dir::Right), _ => None } }

    fn handle_content(&mut self, k: Key) -> Action {
        if k == Key::Back { self.side = true; self.side_idx = NAVS.iter().position(|n| *n == self.nav).unwrap_or(0); return Action::Redraw; }
        match self.nav {
            Nav::Following => {
                let (items, rows, cols, _) = self.following_layout();
                if items.is_empty() { if k == Key::Left { self.side = true; return Action::Redraw; } return Action::None; }
                let idx = self.fol_idx.min(items.len() - 1);
                if k == Key::Ok { let s = items[idx].slug.clone(); self.open_channel(&s); return Action::Redraw; }
                let Some(d) = Self::dir(k) else { return Action::None };
                match rows_move(&rows, &cols, idx, d) {
                    Some(n) => { self.fol_idx = n; Action::Redraw }
                    None if d == Dir::Left => { self.side = true; Action::Redraw }
                    None => Action::None,
                }
            }
            Nav::Browse => {
                let nchips = self.chips().len();
                if self.br_in_chips {
                    match k {
                        Key::Left => { if self.br_chip > 0 { self.br_chip -= 1; self.br_idx = 0; self.sync_browse(); } else { self.side = true; } Action::Redraw }
                        Key::Right => { if self.br_chip + 1 < nchips { self.br_chip += 1; self.br_idx = 0; self.sync_browse(); Action::Redraw } else { Action::None } }
                        Key::Down | Key::Ok => { if !self.browse_items().is_empty() { self.br_in_chips = false; Action::Redraw } else { Action::None } }
                        _ => Action::None,
                    }
                } else {
                    let items = self.browse_items();
                    if items.is_empty() { self.br_in_chips = true; return Action::Redraw; }
                    let idx = self.br_idx.min(items.len() - 1);
                    if k == Key::Ok { let s = items[idx].slug.clone(); self.open_channel(&s); return Action::Redraw; }
                    let Some(d) = Self::dir(k) else { return Action::None };
                    match grid(idx, CARD_COLS, items.len(), d) {
                        Some(n) => { self.br_idx = n; Action::Redraw }
                        None if d == Dir::Up => { self.br_in_chips = true; Action::Redraw }
                        None if d == Dir::Left => { self.side = true; Action::Redraw }
                        None => Action::None,
                    }
                }
            }
            Nav::Categories => {
                let n = self.data.categories.len();
                if k == Key::Ok && n > 0 {
                    // open Browse filtered to this category when it has a chip, else All
                    let cat = self.data.categories[self.cat_idx].clone();
                    if !self.data.categories.iter().take(7).any(|c| c.slug == cat.slug) { self.br_extra = Some(cat.clone()); }
                    self.br_chip = self.chips().iter().position(|c| *c == cat.name).unwrap_or(0);
                    self.br_idx = 0; self.br_in_chips = false;
                    self.nav = Nav::Browse; self.side_idx = 1;
                    self.sync_browse();
                    if self.browse_items().is_empty() { self.br_in_chips = true; }
                    return Action::Redraw;
                }
                let Some(d) = Self::dir(k) else { return Action::None };
                match grid(self.cat_idx, CAT_COLS, n, d) {
                    Some(i) => { self.cat_idx = i; Action::Redraw }
                    None if d == Dir::Left => { self.side = true; Action::Redraw }
                    None => Action::None,
                }
            }
            Nav::Search => self.handle_search(k),
            Nav::Account => match k {
                Key::Left => { self.side = true; Action::Redraw }
                // OK re-checks the daemon right away (it also pushes changes over /events)
                Key::Ok => { self.out.push(Req::State); self.toast("Checking…"); Action::Redraw }
                _ => Action::None,
            },
        }
    }

    fn handle_search(&mut self, k: Key) -> Action {
        if let Key::Char(c) = k { self.query.push(c); self.query_changed(); return Action::Redraw; }
        let res = self.results();
        if self.in_results {
            return match k {
                Key::Up => { if self.res_idx > 0 { self.res_idx -= 1; Action::Redraw } else { Action::None } }
                Key::Down => { if self.res_idx + 1 < res.len() { self.res_idx += 1; Action::Redraw } else { Action::None } }
                Key::Left => { self.in_results = false; Action::Redraw }
                Key::Ok => { if let Some(s) = res.get(self.res_idx) { let s = s.slug.clone(); self.open_channel(&s); } Action::Redraw }
                _ => Action::None,
            };
        }
        match k {
            Key::Ok => {
                match KB_KEYS[self.kb_idx] {
                    "space" => self.query.push(' '),
                    "del" => { self.query.pop(); }
                    "clear" => self.query.clear(),
                    c => self.query.push_str(c),
                }
                self.query_changed();
                Action::Redraw
            }
            Key::Red => { self.query.pop(); self.query_changed(); Action::Redraw }
            _ => {
                let Some(d) = Self::dir(k) else { return Action::None };
                match grid(self.kb_idx, KB_COLS, KB_KEYS.len(), d) {
                    Some(i) => { self.kb_idx = i; Action::Redraw }
                    None if d == Dir::Left => { self.side = true; Action::Redraw }
                    None if d == Dir::Right && !res.is_empty() => { self.in_results = true; self.res_idx = self.res_idx.min(res.len() - 1); Action::Redraw }
                    None => Action::None,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::fake;
    fn press(a: &mut App, keys: &[Key]) -> Vec<Action> { keys.iter().map(|k| a.handle(*k)).collect() }

    #[test]
    fn lg_keys() {
        assert_eq!(key_from_lg(482, 0), Some(Key::Back));
        assert_eq!(key_from_lg(40, 0xd), Some(Key::Ok));
        assert_eq!(key_from_lg(82, 0), Some(Key::Up));
        assert_eq!(key_from_lg(486, 0), Some(Key::Red));
        assert_eq!(key_from_lg(31, 0), Some(Key::Char('2')));
    }

    #[test]
    fn back_walks_out_then_asks_to_exit() {
        let mut a = App::new(fake());
        assert_eq!(a.handle(Key::Back), Action::Redraw); // content -> sidebar
        assert!(a.side);
        a.handle(Key::Back); // on Following -> dialog
        assert_eq!(a.dialog, Some(0));
        assert_eq!(a.handle(Key::Ok), Action::Redraw); // Cancel
        assert_eq!(a.dialog, None);
        press(&mut a, &[Key::Back, Key::Right]);
        assert_eq!(a.handle(Key::Ok), Action::Exit);
    }

    #[test]
    fn back_from_other_view_returns_to_following_first() {
        let mut a = App::new(fake());
        press(&mut a, &[Key::Back, Key::Down, Key::Down]);
        assert_eq!(a.nav, Nav::Categories);
        a.handle(Key::Back);
        assert_eq!((a.nav, a.dialog), (Nav::Following, None));
    }

    #[test]
    fn watch_and_back_from_player() {
        let mut a = App::new(fake());
        assert_eq!(a.handle(Key::Ok), Action::Redraw); // open first live following channel
        assert!(matches!(a.top(), Some(Layer::Channel(s)) if s == "nightowl"));
        assert_eq!(a.handle(Key::Ok), Action::Play("nightowl".into()));
        assert_eq!(a.playing(), Some("nightowl"));
        assert_eq!(a.handle(Key::Back), Action::Stop);
        assert!(matches!(a.top(), Some(Layer::Channel(_))));
        a.handle(Key::Back);
        assert_eq!(a.top(), None);
    }

    #[test]
    fn following_sections_and_sidebar_edge() {
        let mut a = App::new(fake());
        let (items, ..) = a.following_layout();
        assert_eq!(items.iter().filter(|s| s.live).count(), 3);
        press(&mut a, &[Key::Down]); // live row -> offline row
        assert!(!a.following_layout().0[a.fol_idx].live);
        press(&mut a, &[Key::Left]);
        assert!(a.side);
    }

    #[test]
    fn browse_chips_filter() {
        let mut a = App::new(fake());
        press(&mut a, &[Key::Back, Key::Down, Key::Right]);
        assert_eq!(a.nav, Nav::Browse);
        press(&mut a, &[Key::Up, Key::Right, Key::Right]); // chips: All -> Just Chatting -> IRL
        assert!(a.browse_items().iter().all(|s| s.category == "IRL"));
        press(&mut a, &[Key::Down]);
        assert!(!a.br_in_chips);
    }

    #[test]
    fn search_types_and_opens() {
        let mut a = App::new(fake());
        press(&mut a, &[Key::Back, Key::Down, Key::Down, Key::Down, Key::Right]);
        assert_eq!(a.nav, Nav::Search);
        // keyboard: n is index 13 -> row 1 col 6; i is index 8 -> row 1 col 1
        a.kb_idx = 13; a.handle(Key::Ok);
        a.kb_idx = 8; a.handle(Key::Ok);
        assert_eq!(a.query, "ni");
        assert!(a.results().iter().any(|s| s.slug == "nightowl"));
        a.kb_idx = 6; // right edge of row 0
        a.handle(Key::Right);
        assert!(a.in_results);
        a.handle(Key::Ok);
        assert!(matches!(a.top(), Some(Layer::Channel(_))));
    }

    #[test]
    fn follow_toggle_offline_channel() {
        let mut a = App::new(fake());
        a.open_channel("bigtalk");
        a.ch_btn = 1;
        a.handle(Key::Ok);
        assert!(a.data.following.iter().any(|s| s.slug == "bigtalk"));
        a.handle(Key::Ok);
        assert!(!a.data.following.iter().any(|s| s.slug == "bigtalk"));
        let reqs = a.take_out();
        assert!(reqs.contains(&Req::Follow { slug: "bigtalk".into(), name: "BigTalk".into(), follow: true }));
        assert!(reqs.contains(&Req::Follow { slug: "bigtalk".into(), name: "BigTalk".into(), follow: false }));
    }

    use serde_json::json;

    #[test]
    fn live_app_loads_following_then_channels_and_refreshes() {
        let mut a = App::live();
        assert_eq!(a.take_out(), vec![Req::State, Req::Categories, Req::Browse(String::new())]);
        a.set_time(1_000);
        a.apply(Res::Online);
        a.apply(Res::State(Ok(json!({"state":{"signedIn":true,"user":{"username":"kezz"},"channels":[{"slug":"tttone","name":"tttone"},{"slug":"rayj","name":"RayJ"}]}}))));
        assert_eq!(a.data.signed_in.as_deref(), Some("kezz"));
        assert_eq!(a.take_out(), vec![Req::Channels(vec!["tttone".into(), "rayj".into()])]);
        a.apply(Res::Channel("rayj".into(), Ok(json!({"slug":"rayj","name":"RayJ","live":true,"viewers":1293,"channelId":7,"chatroomId":9,"userId":8}))));
        a.apply(Res::Channel("tttone".into(), Err("kick 500".into())));
        let (items, _, _, nlive) = a.following_layout();
        assert_eq!((nlive, items[0].slug.as_str()), (1, "rayj"));
        assert!(items[1].loaded, "failed lookups stop showing as loading");
        a.set_time(1_000 + REFRESH_MS + 1);
        assert_eq!(a.take_out(), vec![Req::Channels(vec!["tttone".into(), "rayj".into()])]);
        a.apply(Res::Changed);
        assert_eq!(a.take_out(), vec![Req::State]);
    }

    #[test]
    fn daemon_down_keeps_data_and_refreshes_on_return() {
        let mut a = App::live();
        a.take_out();
        a.apply(Res::Online);
        a.apply(Res::Categories(Ok(json!({"categories":[{"name":"IRL","slug":"irl","viewers":5}]}))));
        assert!(a.apply(Res::Down("connection refused".into())));
        assert!(matches!(a.data.net, NetState::Down(_)));
        assert_eq!(a.data.categories.len(), 1, "cached data stays on screen");
        assert!(a.apply(Res::Online));
        let out = a.take_out();
        assert!(out.contains(&Req::State) && out.contains(&Req::Categories) && out.contains(&Req::Browse(String::new())));
    }

    #[test]
    fn browse_chip_and_category_request_their_list() {
        let mut a = App::live();
        a.take_out();
        let cats: Vec<_> = (0..9).map(|i| json!({"name": format!("C{i}"), "slug": format!("c{i}"), "viewers": 10 - i})).collect();
        a.apply(Res::Categories(Ok(json!({"categories": cats}))));
        a.apply(Res::Browse(String::new(), Ok(json!({"streams":[{"slug":"x","live":true,"category":"C1"}]}))));
        press(&mut a, &[Key::Back, Key::Down, Key::Right, Key::Up, Key::Right]);
        assert_eq!(a.take_out(), vec![Req::Browse("c0".into())]);
        a.apply(Res::Browse("all-stale".into(), Ok(json!({"streams":[]}))));
        assert!(a.data.browse_loading, "reply for another category ignored");
        // a category outside the top 7 becomes an extra chip
        press(&mut a, &[Key::Back, Key::Down, Key::Right]);
        assert_eq!(a.nav, Nav::Categories);
        a.cat_idx = 8;
        a.handle(Key::Ok);
        assert_eq!(a.chips().last().map(String::as_str), Some("C8"));
        assert_eq!(a.take_out(), vec![Req::Browse("c8".into())]);
    }

    #[test]
    fn search_is_debounced_and_ignores_stale_replies() {
        let mut a = App::live();
        a.take_out();
        a.set_time(10_000);
        press(&mut a, &[Key::Back, Key::Down, Key::Down, Key::Down, Key::Right, Key::Char('r'), Key::Char('a')]);
        a.set_time(10_100);
        assert!(a.take_out().is_empty());
        a.set_time(10_000 + SEARCH_DEBOUNCE_MS + 1);
        assert_eq!(a.take_out(), vec![Req::Search("ra".into())]);
        a.apply(Res::Search("r".into(), Ok(json!({"channels":[{"slug":"old"}]}))));
        assert!(a.results().is_empty());
        a.apply(Res::Search("ra".into(), Ok(json!({"channels":[{"slug":"rayj","name":"RayJ","live":true}]}))));
        assert_eq!(a.results()[0].slug, "rayj");
    }

    #[test]
    fn watch_starts_chat_when_ids_arrive_and_stops_on_back() {
        let mut a = App::live();
        a.take_out();
        a.open_channel("rayj");
        assert_eq!(a.take_out(), vec![Req::Channel("rayj".into()), Req::Videos("rayj".into())]);
        a.apply(Res::Channel("rayj".into(), Ok(json!({"slug":"rayj","live":true,"channelId":7,"chatroomId":9,"userId":8}))));
        assert_eq!(a.handle(Key::Ok), Action::Play("rayj".into()));
        assert_eq!(a.take_out(), vec![Req::ChatStart { slug: "rayj".into(), channel_id: 7, user_id: 8, chatroom_id: 9 }]);
        a.apply(Res::Chat("rayj".into(), ChatEvent::Line(crate::chat::ChatLine { id: "1".into(), user: "u".into(), color: 0, badges: vec![], runs: vec![] })));
        a.apply(Res::Chat("other".into(), ChatEvent::Status("x".into())));
        assert_eq!(a.chat.lines.len(), 1);
        assert!(a.chat.visible);
        a.handle(Key::Right);
        assert!(!a.chat.visible);
        assert_eq!(a.handle(Key::Back), Action::Stop);
        assert_eq!(a.take_out(), vec![Req::ChatStop]);
    }

    #[test]
    fn failed_follow_is_undone() {
        let mut a = App::live();
        a.apply(Res::Channel("rayj".into(), Ok(json!({"slug":"rayj","name":"RayJ","live":false}))));
        a.open_channel("rayj");
        a.handle(Key::Ok);
        assert!(a.data.is_following("rayj"));
        a.apply(Res::Follow { slug: "rayj".into(), follow: true, result: Err("kick 401".into()) });
        assert!(!a.data.is_following("rayj"));
        assert!(a.toast.is_some());
    }

    fn signed_in_state() -> serde_json::Value {
        serde_json::json!({"state": {"signedIn": true, "hasSession": true, "clientId": "id", "hasSecret": true, "user": {"username": "kezz"}, "url": "http://10.1.1.252:8787", "channels": []}})
    }

    #[test]
    fn account_screen_shows_sign_in_state_from_the_daemon() {
        let mut a = App::new(fake());
        press(&mut a, &[Key::Back, Key::Down, Key::Down, Key::Down, Key::Down]);
        assert_eq!(a.nav, Nav::Account);
        a.handle(Key::Right); // into the content
        assert!(!a.side);
        a.out.clear();
        a.handle(Key::Ok); // OK checks again
        assert_eq!(a.take_out(), vec![Req::State]);
        assert!(!a.data.account.oauth && a.data.account.url.is_empty());
        a.apply(Res::State(Ok(signed_in_state())));
        assert!(a.data.account.oauth && a.data.account.session && a.data.account.has_keys);
        assert_eq!(a.data.account.user.as_deref(), Some("kezz"));
        assert_eq!(a.data.account.url, "http://10.1.1.252:8787");
        assert_eq!(a.data.signed_in.as_deref(), Some("kezz"));
        assert_eq!(a.handle(Key::Left), Action::Redraw); // back to the sidebar
        assert!(a.side);
    }

    fn open_fake_player(a: &mut App) { press(a, &[Key::Ok, Key::Ok]); assert!(a.playing().is_some()); a.out.clear(); }

    #[test]
    fn yellow_needs_a_sign_in_before_chat_can_be_typed() {
        let mut a = App::new(fake());
        open_fake_player(&mut a);
        a.handle(Key::Yellow);
        assert!(a.compose.is_none());
        assert!(a.toast.as_ref().map(|t| t.0.contains("Sign in")).unwrap_or(false));
    }

    #[test]
    fn compose_types_sends_and_handles_the_answer() {
        let mut a = App::new(fake());
        a.data.account = parse_account(&signed_in_state());
        open_fake_player(&mut a);
        a.handle(Key::Yellow);
        assert!(a.compose.is_some());
        // keys: shift then h (alphabet index 7), then the remote's letter keys, then space and number key
        a.compose.as_mut().unwrap().idx = COMPOSE_KEYS.iter().position(|k| *k == "shift").unwrap();
        a.handle(Key::Ok);
        a.compose.as_mut().unwrap().idx = 7;
        a.handle(Key::Ok);
        press(&mut a, &[Key::Char('i'), Key::Char('!')]);
        assert_eq!(a.compose.as_ref().unwrap().text, "Hi!");
        // Down moves on the keyboard grid instead of leaving it
        a.handle(Key::Down);
        assert_eq!(a.compose.as_ref().unwrap().idx, 17);
        // Green sends once; the same text is not sent twice while the answer is awaited
        assert_eq!(a.handle(Key::Green), Action::Redraw);
        assert_eq!(a.take_out(), vec![Req::SendChat("Hi!".into())]);
        a.handle(Key::Green);
        assert!(a.take_out().is_empty());
        // refused: the draft and an error stay on screen
        a.apply(Res::ChatSent(Err("rpc sendChat: Kick refused the message (401): bad token".into())));
        let c = a.compose.as_ref().unwrap();
        assert!(!c.sending && c.text == "Hi!" && c.error.as_deref().unwrap().contains("Not signed in"));
        // accepted: composer closes, toast confirms
        a.handle(Key::Green);
        a.take_out();
        a.apply(Res::ChatSent(Ok(serde_json::json!({}))));
        assert!(a.compose.is_none());
        assert_eq!(a.toast.as_ref().map(|t| t.0.as_str()), Some("Message sent"));
    }

    #[test]
    fn compose_edits_back_and_limits() {
        let mut a = App::new(fake());
        a.data.account = parse_account(&signed_in_state());
        open_fake_player(&mut a);
        a.handle(Key::Yellow);
        press(&mut a, &[Key::Char('a'), Key::Char('b'), Key::Red]);
        assert_eq!(a.compose.as_ref().unwrap().text, "a");
        a.handle(Key::Green); a.take_out(); // sending
        a.handle(Key::Green);
        a.compose.as_mut().unwrap().sending = false;
        a.compose.as_mut().unwrap().text.clear();
        a.handle(Key::Green); // empty
        assert!(a.take_out().is_empty() && a.compose.as_ref().unwrap().error.is_some());
        for _ in 0..(COMPOSE_MAX + 20) { a.handle(Key::Char('x')); }
        assert_eq!(a.compose.as_ref().unwrap().text.chars().count(), COMPOSE_MAX);
        assert_eq!(a.handle(Key::Back), Action::Redraw); // Back closes the composer, not the player
        assert!(a.compose.is_none() && a.playing().is_some());
        assert_eq!(a.handle(Key::Back), Action::Stop);
    }
}

#[cfg(test)]
mod vod_tests {
    use super::*;
    use crate::data::fake;
    fn profile(live: bool) -> App {
        let mut a = App::new(fake());
        a.handle(Key::Ok); // first Following channel -> profile
        assert!(matches!(a.top(), Some(Layer::Channel(_))));
        let slug = match a.top() { Some(Layer::Channel(s)) => s.clone(), _ => unreachable!() };
        a.apply(Res::Channel(slug.clone(), Ok(serde_json::json!({"slug": slug, "live": live, "channelId": 7, "chatroomId": 9, "userId": 8}))));
        let body = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/videos-v2-rayj.json")).unwrap();
        let web = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/videos-web-rayj.json")).unwrap();
        a.apply(Res::Videos(slug, Ok((body, Some(web)))));
        a.take_out();
        a
    }
    #[test]
    fn profile_lists_past_streams_and_plays_one() {
        let mut a = profile(true);
        assert_eq!(a.vods.items.len(), 29);
        assert_eq!((a.ch_btn, a.ch_vod), (0, None), "Watch live focused by default when live");
        assert_eq!(a.handle(Key::Down), Action::Redraw);
        assert_eq!(a.ch_vod, Some(0));
        a.handle(Key::Right);
        a.handle(Key::Right);
        assert_eq!(a.ch_vod, Some(2));
        assert_eq!(a.handle(Key::Ok), Action::PlayVod);
        assert!(a.playing_vod());
        assert!(a.take_out().iter().all(|r| !matches!(r, Req::ChatStart { .. })), "no chat for a past stream");
        assert_eq!(a.handle(Key::Right), Action::SeekVod);
        assert_eq!(a.take_seek(), Some(10_000));
        assert_eq!(a.vod_hold(true), Action::SeekVod);
        assert_eq!(a.take_seek(), Some(60_000));
        assert_eq!(a.handle(Key::Left), Action::SeekVod);
        assert_eq!(a.take_seek(), Some(50_000));
        assert_eq!(a.handle(Key::Ok), Action::Pause(true));
        assert!(a.player.paused);
        assert_eq!(a.handle(Key::PlayPause), Action::Pause(false));
        assert_eq!(a.handle(Key::Left), Action::SeekVod);
        assert_eq!(a.take_seek(), Some(40_000));
        for _ in 0..6 { a.handle(Key::Left); }
        assert_eq!(a.take_seek(), Some(0), "can't seek before the start");
        assert_eq!(a.handle(Key::Back), Action::Stop);
        assert!(matches!(a.top(), Some(Layer::Channel(_))), "Back from a past stream returns to the profile");
        assert_eq!(a.ch_vod, Some(2), "focus stays on the past stream");
        assert_eq!(a.handle(Key::Back), Action::Redraw);
        assert!(a.top().is_none(), "Back from the profile returns to where it was opened");
    }
    #[test]
    fn offline_profile_has_no_watch_button_and_live_is_two_presses() {
        let mut a = profile(false);
        a.handle(Key::Right);
        assert_eq!(a.ch_btn, 0, "offline: only Follow");
        assert_eq!(a.handle(Key::Ok), Action::Redraw);
        assert!(!a.playing().is_some());
        let mut b = profile(true);
        assert_eq!(b.handle(Key::Ok), Action::Play("".into()).clone_with_slug(&b));
        assert_eq!(b.handle(Key::Back), Action::Stop);
        assert!(matches!(b.top(), Some(Layer::Channel(_))));
    }
    trait C { fn clone_with_slug(&self, b: &App) -> Action; }
    impl C for Action { fn clone_with_slug(&self, b: &App) -> Action { Action::Play(match b.top() { Some(Layer::Player(s)) => s.clone(), _ => String::new() }) } }
}
