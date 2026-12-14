//! App state machine: navigation, focus and Back/Exit handling. Pure logic (no I/O), so it is unit-tested
//! with key sequences; render.rs draws whatever state this holds.
use crate::data::{Data, Stream};
use crate::focus::{grid, rows_move, Dir};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key { Up, Down, Left, Right, Ok, Back, Exit, Red, Green, Yellow, Blue, Char(char) }

/// LG remote: SDL scancode (LG fork offset 20) and keysym (offset 24). Escape/Enter for desktop testing.
pub fn key_from_lg(scancode: i32, sym: i32) -> Option<Key> {
    Some(match scancode {
        82 => Key::Up, 81 => Key::Down, 80 => Key::Left, 79 => Key::Right, 40 | 88 => Key::Ok,
        482 => Key::Back, 486 => Key::Red, 487 => Key::Green, 488 => Key::Yellow, 489 => Key::Blue,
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
pub enum Nav { Following, Browse, Categories, Search }
pub const NAVS: [Nav; 4] = [Nav::Following, Nav::Browse, Nav::Categories, Nav::Search];
impl Nav {
    pub fn label(&self) -> &'static str { match self { Nav::Following => "Following", Nav::Browse => "Browse", Nav::Categories => "Categories", Nav::Search => "Search" } }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Layer { Channel(String), Player(String) }

#[derive(Clone, Debug, PartialEq)]
pub enum Action { None, Redraw, Play(String), Stop, Exit }

pub const CARD_COLS: usize = 4;
pub const CAT_COLS: usize = 6;
pub const KB_COLS: usize = 7;
pub const KB_KEYS: [&str; 39] = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s", "t", "u", "v", "w", "x", "y", "z",
    "1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "space", "del", "clear"];

#[derive(Clone, Debug, Default)]
pub struct PlayerView {
    pub status: String,
    pub stats: Option<String>,
    pub show_stats: bool,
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
    pub dialog: Option<usize>,
    pub player: PlayerView,
    pub toast: Option<(String, u64)>,
    pub now_ms: u64,
}

impl App {
    pub fn new(data: Data) -> App {
        App { data, nav: Nav::Following, side: false, side_idx: 0, fol_idx: 0, br_chip: 0, br_in_chips: false, br_idx: 0, cat_idx: 0,
            query: String::new(), kb_idx: 0, in_results: false, res_idx: 0, layers: vec![], ch_btn: 0, dialog: None,
            player: PlayerView::default(), toast: None, now_ms: 0 }
    }

    /// Following: live channels first, then offline, each section starting a new row.
    pub fn following_layout(&self) -> (Vec<&Stream>, Vec<usize>, Vec<usize>, usize) {
        let live: Vec<&Stream> = self.data.following.iter().filter(|s| s.live).collect();
        let off: Vec<&Stream> = self.data.following.iter().filter(|s| !s.live).collect();
        let live_rows = (live.len() + CARD_COLS - 1) / CARD_COLS;
        let mut items = vec![]; let mut rows = vec![]; let mut cols = vec![];
        for (i, s) in live.iter().enumerate() { items.push(*s); rows.push(i / CARD_COLS); cols.push(i % CARD_COLS); }
        for (i, s) in off.iter().enumerate() { items.push(*s); rows.push(live_rows + i / CARD_COLS); cols.push(i % CARD_COLS); }
        (items, rows, cols, live.len())
    }

    pub fn chips(&self) -> Vec<String> {
        let mut v = vec!["All".to_string()];
        v.extend(self.data.categories.iter().take(7).map(|c| c.name.clone()));
        v
    }
    pub fn browse_items(&self) -> Vec<&Stream> {
        let chips = self.chips();
        let mut seen = std::collections::HashSet::new();
        self.data.browse.iter().filter(|s| self.br_chip == 0 || s.category == chips[self.br_chip]).filter(|s| seen.insert(s.slug.clone())).collect()
    }
    pub fn results(&self) -> Vec<Stream> { self.data.search(&self.query) }

    pub fn top(&self) -> Option<&Layer> { self.layers.last() }
    pub fn playing(&self) -> Option<&str> { match self.top() { Some(Layer::Player(s)) => Some(s), _ => None } }

    pub fn set_time(&mut self, ms: u64) -> bool {
        self.now_ms = ms;
        let mut redraw = false;
        if let Some((_, until)) = &self.toast { if ms >= *until { self.toast = None; redraw = true; } }
        redraw
    }
    pub fn osd_visible(&self) -> bool { self.player.loading || self.player.error.is_some() || self.now_ms < self.player.osd_until_ms }
    fn poke_osd(&mut self) { self.player.osd_until_ms = self.now_ms + 5000; }
    fn toast(&mut self, s: &str) { self.toast = Some((s.to_string(), self.now_ms + 2500)); }

    pub fn open_channel(&mut self, slug: &str) { self.layers.push(Layer::Channel(slug.to_string())); self.ch_btn = 0; }
    /// Deep link / Watch: push the player layer.
    pub fn open_player(&mut self, slug: &str) -> Action {
        self.layers.push(Layer::Player(slug.to_string()));
        self.player = PlayerView { loading: true, status: "Loading…".into(), ..Default::default() };
        self.poke_osd();
        Action::Play(slug.to_string())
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
        match k {
            Key::Back => { self.layers.pop(); self.player = PlayerView::default(); Action::Stop }
            Key::Ok => { self.player.show_stats = !self.player.show_stats; self.poke_osd(); Action::Redraw }
            _ => { self.poke_osd(); Action::Redraw }
        }
    }

    fn handle_channel(&mut self, k: Key, slug: &str) -> Action {
        let live = self.data.find(slug).map(|s| s.live).unwrap_or(false);
        let nbtn = if live { 2 } else { 1 };
        match k {
            Key::Back => { self.layers.pop(); Action::Redraw }
            Key::Left => { if self.ch_btn > 0 { self.ch_btn -= 1; Action::Redraw } else { Action::None } }
            Key::Right => { if self.ch_btn + 1 < nbtn { self.ch_btn += 1; Action::Redraw } else { Action::None } }
            Key::Ok => {
                let watch = live && self.ch_btn == 0;
                if watch { return self.open_player(slug); }
                let following = self.data.following.iter().any(|s| s.slug == slug);
                if following {
                    self.data.following.retain(|s| s.slug != slug);
                    self.toast("Unfollowed");
                } else if let Some(s) = self.data.find(slug).cloned() {
                    self.data.following.push(s);
                    self.toast("Following");
                }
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
                        Key::Left => { if self.br_chip > 0 { self.br_chip -= 1; self.br_idx = 0; } else { self.side = true; } Action::Redraw }
                        Key::Right => { if self.br_chip + 1 < nchips { self.br_chip += 1; self.br_idx = 0; Action::Redraw } else { Action::None } }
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
                    let name = self.data.categories[self.cat_idx].name.clone();
                    self.br_chip = self.chips().iter().position(|c| *c == name).unwrap_or(0);
                    self.br_idx = 0; self.br_in_chips = false;
                    self.nav = Nav::Browse; self.side_idx = 1;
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
        }
    }

    fn handle_search(&mut self, k: Key) -> Action {
        if let Key::Char(c) = k { self.query.push(c); self.res_idx = 0; return Action::Redraw; }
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
                self.res_idx = 0;
                Action::Redraw
            }
            Key::Red => { self.query.pop(); Action::Redraw }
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
    }
}
