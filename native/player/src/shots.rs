//! kickplayer --shots <dir>: headless screenshots of the real app against a running kick-daemon (the same
//! App, Backend, image cache and chat code as on the TV, minus SDL and video). Used to review N2 on the box.
//!   KICK_FONTS=fonts kickplayer --shots out [--daemon 127.0.0.1:8787] [--video-bg frame.jpg] [--scene all|down]
use crate::backend::Backend;
use crate::{log, now_ms};
use kick_ui::app::{App, Key};
use kick_ui::canvas::Canvas;
use kick_ui::render::render;
use kick_ui::text::Fonts;
use kick_ui::theme::{H, W};
use std::time::{Duration, Instant};

struct Rig { app: App, be: Backend, cv: Canvas, fonts: Fonts }

impl Rig {
    /// Run the app loop (requests out, replies in, render to register image wants) until done() or timeout.
    fn pump(&mut self, max: Duration, done: impl Fn(&App) -> bool) -> bool {
        let t = Instant::now();
        loop {
            self.app.set_time(now_ms());
            for r in self.app.take_out() { self.be.send(r); }
            render(&self.app, &mut self.cv, &mut self.fonts);
            for w in self.app.imgs.take_wants() { self.be.image(w); }
            let mut n = 0;
            while let Ok(r) = self.be.rx.try_recv() { self.app.apply(r); n += 1; }
            // quiet: nothing arrived since the last render, no image in flight, nothing to send
            let quiet = n == 0 && self.app.imgs.pending() == 0 && self.app.out.is_empty();
            if quiet && done(&self.app) && t.elapsed() > Duration::from_millis(300) { return true; }
            if t.elapsed() > max { return false; }
            std::thread::sleep(Duration::from_millis(60));
        }
    }
    fn keys(&mut self, ks: &[Key]) { for k in ks { let _ = self.app.handle(*k); } }
    fn shot(&mut self, dir: &str, name: &str, bg: Option<&Canvas>) {
        self.app.set_time(now_ms());
        render(&self.app, &mut self.cv, &mut self.fonts);
        let out = match bg { Some(b) => kick_ui::shot::composite(&self.cv, b), None => { let mut c = Canvas::new(W, H); c.px.copy_from_slice(&self.cv.px); c } };
        let path = format!("{dir}/{name}.png");
        match kick_ui::shot::save_png(&path, &out) { Ok(()) => println!("{path}"), Err(e) => log(&format!("save {path}: {e}")) }
    }
}

pub fn run(dir: &str, daemon: &str, video_bg: Option<&str>, scene: &str) -> i32 {
    let _ = std::fs::create_dir_all(dir);
    let fonts = match Fonts::load_default() { Ok(f) => f, Err(e) => { log(&format!("fonts: {e}")); return 3; } };
    let bg = video_bg.and_then(|p| kick_ui::shot::load_jpeg(p, W, H));
    let mut rig = Rig { app: App::live(), be: Backend::start(daemon), cv: Canvas::new(W, H), fonts };
    use Key::{Back, Char, Down, Right, Up};
    if scene == "down" {
        rig.pump(Duration::from_secs(6), |a| matches!(a.data.net, kick_ui::data::NetState::Down(_)));
        rig.shot(dir, "n2-90-daemon-down", None);
        return 0;
    }
    if scene == "n5" {
        // N5: the Account screen, chat compose and what a refused send looks like. Run it against a daemon that is signed out
        // and one that is signed in (shots are named by the daemon's state).
        rig.pump(Duration::from_secs(40), |a| a.data.have_state && !a.data.browse_loading && !a.data.categories.is_empty());
        let tag = if rig.app.data.account.oauth { "in" } else { "out" };
        log(&format!("account: {:?}", rig.app.data.account));
        rig.keys(&[Back, Down, Down, Down, Down, Right]);
        rig.shot(dir, &format!("n5-{tag}-1-account"), None);
        let slug = rig.app.data.browse.iter().find(|s| s.live).map(|s| s.slug.clone()).unwrap_or_else(|| "xqc".into());
        rig.app.layers.clear();
        rig.app.open_channel(&slug);
        rig.pump(Duration::from_secs(15), |a| a.data.details.contains_key(&slug));
        let _ = rig.app.handle(Key::Ok);
        rig.app.player.loading = false;
        rig.app.player.status = "1080p60  ·  live  ·  OK for stats  ·  Right: chat  ·  Back to return".into();
        rig.pump(Duration::from_secs(45), |a| a.chat.lines.len() >= 14);
        rig.app.player.osd_until_ms = 0;
        rig.keys(&[Key::Yellow]);
        if rig.app.compose.is_none() {
            rig.shot(dir, &format!("n5-{tag}-2-yellow-signed-out-toast"), bg.as_ref());
            return 0;
        }
        // spaces via the keyboard's Space key
        rig.app.compose.as_mut().unwrap().text.clear();
        for (i, w) in ["hello", "from", "the", "tv"].iter().enumerate() {
            if i > 0 { rig.app.compose.as_mut().unwrap().idx = kick_ui::app::COMPOSE_KEYS.iter().position(|k| *k == "space").unwrap(); rig.keys(&[Key::Ok]); }
            for ch in w.chars() { rig.keys(&[Key::Char(ch)]); }
        }
        rig.app.compose.as_mut().unwrap().idx = kick_ui::app::COMPOSE_KEYS.iter().position(|k| *k == "!").unwrap();
        rig.keys(&[Key::Ok]);
        rig.app.compose.as_mut().unwrap().idx = 7;
        rig.shot(dir, &format!("n5-{tag}-2-compose"), bg.as_ref());
        rig.keys(&[Key::Green]);
        let got = rig.pump(Duration::from_secs(20), |a| a.compose.as_ref().map(|c| !c.sending).unwrap_or(true));
        log(&format!("send answered: {got}, error {:?}", rig.app.compose.as_ref().and_then(|c| c.error.clone())));
        rig.shot(dir, &format!("n5-{tag}-3-send-refused"), bg.as_ref());
        return 0;
    }
    let t0 = Instant::now();
    let ok = rig.pump(Duration::from_secs(40), |a| a.data.have_state && !a.data.categories.is_empty() && !a.data.browse_loading && a.data.following.iter().all(|s| s.loaded));
    log(&format!("initial load {} in {} ms: {} followed ({} live), {} browse, {} categories, {} images ({} KB)", if ok { "ok" } else { "TIMEOUT" }, t0.elapsed().as_millis(),
        rig.app.data.following.len(), rig.app.data.following.iter().filter(|s| s.live).count(), rig.app.data.browse.len(), rig.app.data.categories.len(), rig.app.imgs.len(), rig.app.imgs.used_bytes() / 1024));
    rig.shot(dir, "n2-01-following", None);
    rig.keys(&[Down]);
    rig.pump(Duration::from_secs(10), |_| true);
    rig.shot(dir, "n2-02-following-scrolled", None);
    rig.keys(&[Back, Down, Right]);
    rig.pump(Duration::from_secs(20), |_| true);
    rig.shot(dir, "n2-03-browse", None);
    rig.keys(&[Up, Right, Right]);
    rig.pump(Duration::from_secs(25), |a| !a.data.browse_loading);
    rig.shot(dir, "n2-04-browse-chip", None);
    rig.keys(&[Back, Down, Right]);
    rig.pump(Duration::from_secs(10), |_| true);
    rig.shot(dir, "n2-05-categories", None);
    rig.keys(&[Back, Down, Right]);
    for ch in "ray".chars() { rig.keys(&[Char(ch)]); }
    rig.pump(Duration::from_secs(20), |a| a.data.search_q == "ray");
    rig.app.kb_idx = 6;
    rig.keys(&[Right]);
    rig.pump(Duration::from_secs(10), |_| true);
    rig.shot(dir, "n2-06-search", None);
    // channel page of the most-watched live followed channel (or the first search result)
    let live = { let (items, ..) = rig.app.following_layout(); items.iter().find(|s| s.live).map(|s| s.slug.clone()) };
    let slug = live.or_else(|| rig.app.results().first().map(|s| s.slug.clone())).unwrap_or_else(|| "rayj".into());
    rig.app.layers.clear();
    rig.app.open_channel(&slug);
    rig.pump(Duration::from_secs(15), |a| a.data.details.contains_key(&slug));
    rig.shot(dir, "n2-07-channel-live", None);
    let off = rig.app.data.following.iter().find(|s| !s.live && s.loaded && !s.missing).map(|s| s.slug.clone());
    if let Some(o) = off {
        rig.app.layers.clear();
        rig.app.open_channel(&o);
        rig.pump(Duration::from_secs(15), |a| a.data.details.contains_key(&o));
        rig.shot(dir, "n2-08-channel-offline", None);
        rig.app.layers.clear();
    }
    // Follow on a channel not followed: the daemon on the box has no Kick session, so this shows the refused path
    if let Some(b) = rig.app.data.browse.iter().find(|s| !rig.app.data.is_following(&s.slug)).map(|s| s.slug.clone()) {
        rig.app.layers.clear();
        rig.app.open_channel(&b);
        rig.pump(Duration::from_secs(15), |a| a.data.details.contains_key(&b));
        rig.app.ch_btn = 1;
        rig.keys(&[Key::Ok]);
        rig.shot(dir, "n2-09-follow-toast", None);
        // confirmed by the daemon: getState (pushed over /events) lists it
        let ok = rig.pump(Duration::from_secs(15), |a| a.data.following.iter().any(|s| s.slug == b && s.loaded));
        log(&format!("follow {b}: daemon state {}", if ok { "lists it" } else { "does NOT list it" }));
        rig.keys(&[Key::Ok]);
        let ok = rig.pump(Duration::from_secs(15), |a| !a.data.is_following(&b));
        rig.pump(Duration::from_secs(3), |_| true);
        log(&format!("unfollow {b}: {}", if ok && !rig.app.data.is_following(&b) { "removed" } else { "still listed" }));
        rig.app.layers.clear();
        rig.app.toast = None;
    }
    // player overlay with live chat (no video here: composited over a captured frame)
    rig.app.open_channel(&slug);
    rig.pump(Duration::from_secs(10), |a| a.data.details.contains_key(&slug));
    let _ = rig.app.handle(Key::Ok);
    rig.app.player.loading = false;
    rig.app.player.status = "1080p60  ·  live  ·  OK for stats  ·  Right: chat  ·  Back to return".into();
    rig.pump(Duration::from_secs(45), |a| a.chat.lines.len() >= 18);
    rig.app.player.osd_until_ms = 0;
    rig.pump(Duration::from_secs(8), |_| true);
    log(&format!("chat: {} lines, status {:?}; images {} ({} KB)", rig.app.chat.lines.len(), rig.app.chat.status, rig.app.imgs.len(), rig.app.imgs.used_bytes() / 1024));
    rig.shot(dir, "n2-10-player-chat", bg.as_ref());
    rig.app.player.osd_until_ms = now_ms() + 5000;
    rig.shot(dir, "n2-11-player-chat-osd", bg.as_ref());
    // Twemoji check: one test line (marked as such) through the real parser, fetcher and renderer
    let test = serde_json::json!({"id": "n2-emoji-test", "content": "(test line) Twemoji: 😂 🔥 ❤️ 👍🏽 🇳🇿 🇦🇺 👨‍👩‍👧 🏳️‍🌈 1️⃣ [emote:37226:KEKLEO]",
        "sender": {"id": 1, "username": "n2-test", "identity": {"color": "#53FC18", "badges": [{"type": "broadcaster", "text": "Broadcaster", "sort_order": 0}, {"type": "moderator", "sort_order": 1}, {"type": "vip", "sort_order": 2}, {"type": "og", "sort_order": 3}, {"type": "founder", "sort_order": 4}, {"type": "verified", "sort_order": 5}, {"type": "subscriber", "count": 3, "sort_order": 6}, {"type": "sub_gifter", "sort_order": 7}, {"type": "staff", "sort_order": 8}]}}}).to_string();
    if let Some(l) = kick_ui::chat::parse_message(&test, &rig.app.chat.ctx) { rig.app.chat.push(l); }
    rig.app.player.osd_until_ms = 0;
    rig.pump(Duration::from_secs(15), |_| true);
    rig.shot(dir, "n2-12-chat-twemoji-badges-test", bg.as_ref());
    let mut emoji = 0; let mut emotes = 0; let mut badges = 0;
    for l in &rig.app.chat.lines {
        badges += l.badges.len();
        for r in &l.runs { match r { kick_ui::chat::Run::Emoji { .. } => emoji += 1, kick_ui::chat::Run::Emote { .. } => emotes += 1, _ => {} } }
    }
    log(&format!("chat content: {emoji} emoji, {emotes} emotes, {badges} badges"));
    0
}
