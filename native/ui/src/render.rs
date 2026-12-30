//! Draws App state into the canvas at 1920x1080.
use crate::app::{App, Layer, Nav, CARD_COLS, CAT_COLS, COMPOSE_COLS, COMPOSE_KEYS, COMPOSE_MAX, KB_COLS, KB_KEYS, NAVS};
use crate::canvas::{rgb, rgba, with_alpha, Argb, Canvas, Rect};
use crate::chat::{Badge, ChatLine, Run};
use crate::data::{fmt_count, NetState, Stream};
use crate::images::{Fit, Images, Img};
use crate::text::{Fonts, Weight};
use crate::theme::*;

const GAP: i32 = 32;
const CARD_W: i32 = (CONTENT_W - GAP * (CARD_COLS as i32 - 1)) / CARD_COLS as i32;
const THUMB_H: i32 = CARD_W * 9 / 16;
const CARD_H: i32 = THUMB_H + 112;
const ROW_PITCH: i32 = CARD_H + 36;

pub fn render(app: &App, cv: &mut Canvas, f: &mut Fonts) {
    match app.top() {
        Some(Layer::Player(slug)) => { cv.clear(0); player(app, cv, f, slug); }
        Some(Layer::Channel(slug)) => { cv.clear(BG); channel(app, cv, f, slug); }
        None => {
            cv.clear(BG);
            sidebar(app, cv, f);
            cv.set_clip(Some(Rect::new(SIDEBAR_W, 0, W - SIDEBAR_W, H)));
            match app.nav {
                Nav::Following => following(app, cv, f),
                Nav::Browse => browse(app, cv, f),
                Nav::Categories => categories(app, cv, f),
                Nav::Search => search(app, cv, f),
                Nav::Account => account(app, cv, f),
            }
            cv.set_clip(None);
        }
    }
    if app.top().is_none() || matches!(app.top(), Some(Layer::Channel(_))) { net_banner(app, cv, f); }
    if let Some(i) = app.dialog { dialog(cv, f, i); }
    if let Some((t, _)) = &app.toast { toast(cv, f, t); }
}

fn focus_ring(cv: &mut Canvas, r: Rect, rad: i32) { cv.stroke_round(Rect::new(r.x - 8, r.y - 8, r.w + 16, r.h + 16), rad + 8, FOCUS_T, GREEN); }

/// Screen title; offy scrolls it with the content below it (Browse and Following scroll as one page).
fn header(cv: &mut Canvas, f: &mut Fonts, title: &str, sub: &str, offy: i32) {
    let w = f.draw(cv, CONTENT_X, 56 + offy, title, Weight::SemiBold, 52, TEXT);
    if !sub.is_empty() { f.draw(cv, CONTENT_X + w + 24, 70 + offy, sub, Weight::Regular, 26, TEXT2); }
}

fn sidebar(app: &App, cv: &mut Canvas, f: &mut Fonts) {
    cv.fill_rect(Rect::new(0, 0, SIDEBAR_W, H), SIDEBAR);
    cv.fill_rect(Rect::new(SIDEBAR_W - 1, 0, 1, H), SIDEBAR_RULE);
    // wordmark
    cv.fill_round(Rect::new(48, 52, 132, 58), 10, rgba(0x14, 0x17, 0x19, 255));
    f.draw(cv, 62, 52, "KICK", Weight::Bold, 44, GREEN);
    for (i, n) in NAVS.iter().enumerate() {
        let y = 200 + i as i32 * 86;
        let r = Rect::new(32, y, SIDEBAR_W - 64, 68);
        let selected = *n == app.nav;
        let focused = app.side && app.side_idx == i && app.top().is_none();
        if focused { cv.fill_round(r, 12, CARD_HI); }
        if selected { cv.fill_round(Rect::new(r.x + 14, y + 22, 6, 24), 3, GREEN); }
        f.draw(cv, r.x + 40, y + 13, n.label(), if selected { Weight::SemiBold } else { Weight::Regular }, 32, if selected || focused { TEXT } else { TEXT2 });
        if focused { focus_ring(cv, r, 12); }
    }
    let who = app.data.signed_in.clone().map(|u| format!("Signed in as {u}")).unwrap_or_else(|| "Not signed in".into());
    f.draw_fit(cv, 48, H - 84, &who, Weight::Regular, 24, SIDEBAR_W - 64, TEXT3);
}

/// Daemon unreachable: a banner over whatever is cached, retried in the background.
fn net_banner(app: &App, cv: &mut Canvas, f: &mut Fonts) {
    let NetState::Down(_) = &app.data.net else { return };
    let t = "Kick service on the TV isn't answering. Showing saved data, retrying…";
    let w = f.measure(t, Weight::SemiBold, 26) + 64;
    let r = Rect::new(W - PAD - w, 40, w, 60);
    cv.fill_round(r, 30, rgba(0x4a, 0x12, 0x12, 240));
    cv.fill_circle(r.x + 30, r.y + 30, 7, LIVE);
    f.draw(cv, r.x + 48, r.y + 14, t, Weight::SemiBold, 26, TEXT);
}

fn initial(s: &Stream) -> String { s.name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().to_string()).unwrap_or_default() }

/// Round avatar: the image when loaded, else a tinted circle with the initial.
fn avatar(cv: &mut Canvas, f: &mut Fonts, imgs: &Images, cx: i32, cy: i32, rad: i32, s: &Stream) {
    if let Some(img) = imgs.get(&s.avatar, rad * 2, rad * 2, Fit::Cover) { cv.blit(cx - rad, cy - rad, &img, rad); return; }
    cv.fill_circle(cx, cy, rad, if s.live { tint(&s.slug) } else { rgba(0x33, 0x37, 0x3c, 255) });
    let size = (rad as f32 * 0.9) as u16;
    let init = initial(s);
    let w = f.measure(&init, Weight::SemiBold, size);
    f.draw(cv, cx - w / 2, cy - f.line_h(size) / 2, &init, Weight::SemiBold, size, TEXT);
}

/// Live thumbnail (image when loaded, tinted placeholder with the initial until then); offline: avatar.
fn thumb(cv: &mut Canvas, f: &mut Fonts, imgs: &Images, r: Rect, s: &Stream, rad: i32) {
    let img = if s.live { imgs.get(&s.thumb, r.w, r.h, Fit::Cover) } else { None };
    let init = initial(s);
    if let Some(img) = &img {
        cv.blit(r.x, r.y, img, rad);
    } else {
        let base = if s.live { tint(&s.slug) } else { rgba(0x20, 0x23, 0x27, 255) };
        cv.fill_round(r, rad, base);
        if s.live {
            cv.fill_vgrad(Rect::new(r.x, r.y + r.h / 2, r.w, r.h / 2), rgba(0, 0, 0, 0), rgba(0, 0, 0, 110));
        }
    }
    if s.live {
        if img.is_none() {
            let size = (r.h as f32 * 0.55) as u16;
            let w = f.measure(&init, Weight::Bold, size);
            f.draw(cv, r.x + (r.w - w) / 2, r.y + (r.h - f.line_h(size)) / 2, &init, Weight::Bold, size, rgba(255, 255, 255, 46));
        }
        let lw = f.measure("LIVE", Weight::Bold, 20) + 20;
        cv.fill_round(Rect::new(r.x + 14, r.y + 14, lw, 32), 6, LIVE);
        f.draw(cv, r.x + 24, r.y + 15, "LIVE", Weight::Bold, 20, TEXT);
        let vt = format!("{} viewers", fmt_count(s.viewers));
        let vw = f.measure(&vt, Weight::SemiBold, 20) + 20;
        cv.fill_round(Rect::new(r.x + 14, r.bottom() - 46, vw, 32), 6, rgba(0, 0, 0, 170));
        f.draw(cv, r.x + 24, r.bottom() - 45, &vt, Weight::SemiBold, 20, TEXT);
    } else {
        let rad = (r.h / 4).min(56);
        avatar(cv, f, imgs, r.x + r.w / 2, r.y + r.h / 2, rad, s);
    }
}

fn card(cv: &mut Canvas, f: &mut Fonts, imgs: &Images, x: i32, y: i32, s: &Stream, focused: bool) {
    let r = Rect::new(x, y, CARD_W, CARD_H);
    if y > H || y + CARD_H < 0 { return; }
    cv.fill_round(r, RADIUS, CARD);
    thumb(cv, f, imgs, Rect::new(x, y, CARD_W, THUMB_H), s, RADIUS);
    let tx = x + 20; let tw = CARD_W - 40;
    if s.live {
        let title = if s.title.trim().is_empty() { s.name.clone() } else { s.title.clone() };
        f.draw_fit(cv, tx, y + THUMB_H + 16, &title, Weight::SemiBold, 26, tw, TEXT);
        let sub = if s.category.is_empty() { s.name.clone() } else { format!("{}  ·  {}", s.name, s.category) };
        f.draw_fit(cv, tx, y + THUMB_H + 56, &sub, Weight::Regular, 22, tw, TEXT2);
    } else {
        f.draw_fit(cv, tx, y + THUMB_H + 16, &s.name, Weight::SemiBold, 26, tw, TEXT);
        let sub = if !s.loaded { "Checking…" } else if s.missing { "Channel not found" } else { "Offline" };
        f.draw(cv, tx, y + THUMB_H + 56, sub, Weight::Regular, 22, TEXT3);
    }
    if focused { focus_ring(cv, r, RADIUS); }
}

fn following(app: &App, cv: &mut Canvas, f: &mut Fonts) {
    let (items, rows, cols, nlive) = app.following_layout();
    if items.is_empty() {
        header(cv, f, "Following", &format!("{} live  ·  {} followed", nlive, items.len()), 0);
        let t = if !app.data.have_state { if matches!(app.data.net, NetState::Down(_)) { "Can't reach the Kick service yet." } else { "Loading your channels…" } } else { "Follow channels from Browse or Search and they show up here." };
        f.draw(cv, CONTENT_X, 200, t, Weight::Regular, 30, TEXT2);
        return;
    }
    let focus = app.fol_idx.min(items.len() - 1);
    let live_rows = if nlive == 0 { 0 } else { (nlive + CARD_COLS - 1) / CARD_COLS };
    // y of each row, with a section label above each section
    let row_y = |row: usize| -> i32 {
        let mut y = 230 + row as i32 * ROW_PITCH;
        if row >= live_rows && nlive > 0 { y += 70; }
        y
    };
    let fr = rows[focus];
    let scroll = (row_y(fr) + CARD_H - (H - 60)).max(0);
    let offy = -scroll;
    header(cv, f, "Following", &format!("{} live  ·  {} followed", nlive, items.len()), offy);
    if nlive > 0 {
        let w = f.draw(cv, CONTENT_X, 160 + offy, "Live now", Weight::SemiBold, 30, TEXT);
        f.draw(cv, CONTENT_X + w + 14, 160 + offy, &nlive.to_string(), Weight::SemiBold, 30, GREEN);
    } else {
        f.draw(cv, CONTENT_X, 160 + offy, "Nobody you follow is live right now.", Weight::Regular, 30, TEXT2);
    }
    // with nobody live the offline cards start right under the "Nobody you follow is live" line: no second label
    if items.len() > nlive && nlive > 0 {
        let y = row_y(live_rows) - 70 + offy;
        let w = f.draw(cv, CONTENT_X, y, "Offline", Weight::SemiBold, 30, TEXT);
        f.draw(cv, CONTENT_X + w + 14, y, &(items.len() - nlive).to_string(), Weight::SemiBold, 30, TEXT3);
    }
    for (i, s) in items.iter().enumerate() {
        card(cv, f, &app.imgs, CONTENT_X + cols[i] as i32 * (CARD_W + GAP), row_y(rows[i]) + offy, s, !app.side && i == focus);
    }
}

fn browse(app: &App, cv: &mut Canvas, f: &mut Fonts) {
    let items = app.browse_items();
    let total: u32 = items.iter().map(|s| s.viewers).sum();
    // The title, the category chips and the tiles are one page: they scroll up and out together.
    let focus = app.br_idx.min(items.len().saturating_sub(1));
    let tiles_y = |row: i32| 268 + row * ROW_PITCH;
    let offy = if app.br_in_chips || items.is_empty() { 0 } else { -(tiles_y((focus / CARD_COLS) as i32) + CARD_H - (H - 60)).max(0) };
    header(cv, f, "Browse", &format!("{} live  ·  {} watching", items.len(), fmt_count(total)), offy);
    let mut x = CONTENT_X;
    for (i, c) in app.chips().iter().enumerate() {
        let w = f.measure(c, Weight::SemiBold, 26) + 52;
        let r = Rect::new(x, 160 + offy, w, 60);
        let sel = i == app.br_chip;
        cv.fill_round(r, 30, if sel { GREEN } else { CARD });
        f.draw(cv, x + 26, 172 + offy, c, Weight::SemiBold, 26, if sel { GREEN_INK } else { TEXT });
        if app.br_in_chips && !app.side && sel { focus_ring(cv, r, 30); }
        x += w + 16;
    }
    if items.is_empty() {
        let t = if app.data.browse_loading { "Loading live channels…".to_string() } else if let Some(e) = &app.data.browse_err { format!("Couldn't load Browse ({e}). Retrying when the service answers.") } else { "Nobody is live here right now.".to_string() };
        f.draw(cv, CONTENT_X, 280, &t, Weight::Regular, 30, TEXT2);
    }
    for (i, s) in items.iter().enumerate() {
        let y = tiles_y((i / CARD_COLS) as i32) + offy;
        if y > H || y + CARD_H < 0 { continue; }
        card(cv, f, &app.imgs, CONTENT_X + (i % CARD_COLS) as i32 * (CARD_W + GAP), y, s, !app.side && !app.br_in_chips && i == focus);
    }
}

fn categories(app: &App, cv: &mut Canvas, f: &mut Fonts) {
    header(cv, f, "Categories", &format!("{} categories", app.data.categories.len()), 0);
    if app.data.categories.is_empty() { f.draw(cv, CONTENT_X, 200, "Loading categories…", Weight::Regular, 30, TEXT2); }
    let gap = 28;
    let w = (CONTENT_W - gap * (CAT_COLS as i32 - 1)) / CAT_COLS as i32;
    let h = w * 4 / 3;
    let pitch = h + 110;
    let frow = app.cat_idx / CAT_COLS;
    let first = if frow >= 1 { frow - 1 + if frow >= 2 { 0 } else { 0 } } else { 0 };
    let first = first.min(frow);
    for (i, c) in app.data.categories.iter().enumerate() {
        let row = (i / CAT_COLS) as i32 - first as i32;
        let x = CONTENT_X + (i % CAT_COLS) as i32 * (w + gap);
        let y = 170 + row * pitch;
        if y > H || y + h < 0 { continue; }
        let r = Rect::new(x, y, w, h);
        cv.fill_round(r, RADIUS, tint(&c.slug));
        cv.fill_vgrad(Rect::new(x, y + h / 3, w, h - h / 3 - RADIUS), rgba(0, 0, 0, 0), rgba(0, 0, 0, 140));
        let lines = f.wrap(&c.name, Weight::Bold, 34, w - 36, 3);
        let lh = f.line_h(34);
        for (k, l) in lines.iter().enumerate() {
            f.draw(cv, x + 18, y + h - 22 - lh * (lines.len() - k) as i32, l, Weight::Bold, 34, TEXT);
        }
        f.draw(cv, x, y + h + 12, &format!("{} viewers", fmt_count(c.viewers)), Weight::Regular, 22, TEXT2);
        if !app.side && i == app.cat_idx { focus_ring(cv, r, RADIUS); }
    }
}

fn search(app: &App, cv: &mut Canvas, f: &mut Fonts) {
    header(cv, f, "Search", "", 0);
    let qb = Rect::new(CONTENT_X, 160, 672, 76);
    cv.fill_round(qb, 12, CARD);
    if app.query.is_empty() {
        f.draw(cv, qb.x + 26, qb.y + 18, "Type a channel name", Weight::Regular, 30, TEXT3);
    } else {
        let w = f.draw_fit(cv, qb.x + 26, qb.y + 18, &app.query, Weight::SemiBold, 30, qb.w - 60, TEXT);
        cv.fill_rect(Rect::new(qb.x + 30 + w, qb.y + 20, 3, 38), GREEN);
    }
    let (kw, kh, kg) = (88, 76, 10);
    for (i, k) in KB_KEYS.iter().enumerate() {
        let (r, c) = ((i / KB_COLS) as i32, (i % KB_COLS) as i32);
        let rect = Rect::new(CONTENT_X + c * (kw + kg), 268 + r * (kh + kg), kw, kh);
        let focused = !app.side && !app.in_results && app.kb_idx == i;
        cv.fill_round(rect, 10, if focused { CARD_HI } else { CARD });
        let label = match *k { "space" => "Space", "del" => "Del", "clear" => "Clear", s => s };
        let size = if label.len() > 1 { 22 } else { 32 };
        let w = f.measure(label, Weight::SemiBold, size);
        f.draw(cv, rect.x + (kw - w) / 2, rect.y + (kh - f.line_h(size)) / 2, label, Weight::SemiBold, size, TEXT);
        if focused { focus_ring(cv, rect, 10); }
    }
    f.draw(cv, CONTENT_X, 268 + 6 * (kh + kg) + 10, "Red key: delete   ·   number keys type digits", Weight::Regular, 22, TEXT3);
    let rx = CONTENT_X + KB_COLS as i32 * (kw + kg) + 64;
    let rw = W - PAD - rx;
    let res = app.results();
    if app.query.trim().is_empty() {
        f.draw(cv, rx, 172, "Results appear as you type", Weight::Regular, 28, TEXT3);
        return;
    }
    let searching = app.data.search_loading && app.data.search_q != app.query.trim();
    let lbl = if searching { "Searching Kick…".to_string() } else { format!("{} result{}", res.len(), if res.len() == 1 { "" } else { "s" }) };
    f.draw(cv, rx, 172, &lbl, Weight::SemiBold, 28, TEXT2);
    if res.is_empty() && !searching { f.draw(cv, rx, 230, "No channels match.", Weight::Regular, 26, TEXT3); }
    let first = app.res_idx.saturating_sub(6);
    for (k, s) in res.iter().skip(first).take(7).enumerate() {
        let i = k + first;
        let r = Rect::new(rx, 236 + k as i32 * 112, rw, 96);
        let focused = !app.side && app.in_results && app.res_idx == i;
        cv.fill_round(r, 12, if focused { CARD_HI } else { CARD });
        avatar(cv, f, &app.imgs, r.x + 54, r.y + 48, 30, s);
        f.draw_fit(cv, r.x + 104, r.y + 12, &s.name, Weight::SemiBold, 28, r.w - 230, TEXT);
        let sub = if s.live && !s.category.is_empty() { format!("{}  ·  {}", s.category, s.title) } else if s.live { format!("Live  ·  {} followers", fmt_count(s.followers)) } else { format!("Offline  ·  {} followers", fmt_count(s.followers)) };
        f.draw_fit(cv, r.x + 104, r.y + 52, &sub, Weight::Regular, 22, r.w - 230, TEXT2);
        if s.live {
            cv.fill_round(Rect::new(r.right() - 100, r.y + 32, 76, 32), 6, LIVE);
            f.draw(cv, r.right() - 90, r.y + 33, "LIVE", Weight::Bold, 20, TEXT);
        }
        if focused { focus_ring(cv, r, 12); }
    }
}

fn badge_live(cv: &mut Canvas, f: &mut Fonts, x: i32, y: i32) -> i32 {
    let w = f.measure("LIVE", Weight::Bold, 22) + 24;
    cv.fill_round(Rect::new(x, y, w, 36), 6, LIVE);
    f.draw(cv, x + 12, y + 2, "LIVE", Weight::Bold, 22, TEXT);
    w
}

fn button(cv: &mut Canvas, f: &mut Fonts, x: i32, y: i32, label: &str, primary: bool, focused: bool) -> i32 {
    let w = f.measure(label, Weight::SemiBold, 30) + 80;
    let r = Rect::new(x, y, w.max(220), 76);
    cv.fill_round(r, 12, if primary { GREEN } else { CARD_HI });
    let tw = f.measure(label, Weight::SemiBold, 30);
    f.draw(cv, r.x + (r.w - tw) / 2, y + 18, label, Weight::SemiBold, 30, if primary { GREEN_INK } else { TEXT });
    if focused { focus_ring(cv, r, 12); }
    r.w
}

const VOD_COLS: usize = 4;
const VOD_W: i32 = (W - 96 - 96 - 32 * (VOD_COLS as i32 - 1)) / VOD_COLS as i32;
const VOD_TH: i32 = VOD_W * 9 / 16;

/// Channel profile: header (avatar, name, live/offline, viewers, title), Watch live + Follow, and Past streams.
fn channel(app: &App, cv: &mut Canvas, f: &mut Fonts, slug: &str) {
    let Some(s) = app.data.find(slug).cloned() else {
        f.draw(cv, 120, 120, "Channel not found", Weight::SemiBold, 44, TEXT);
        return;
    };
    let pv = Rect::new(96, 72, 800, 450);
    thumb(cv, f, &app.imgs, pv, &s, 18);
    let x = pv.right() + 64;
    let cw = W - x - 96;
    avatar(cv, f, &app.imgs, x + 44, 116, 44, &s);
    f.draw_fit(cv, x + 108, 72, &s.name, Weight::Bold, 46, cw - 108, TEXT);
    let fol = if s.followers > 0 { format!("{} followers", fmt_count(s.followers)) } else if s.loaded { String::new() } else { "Loading…".into() };
    f.draw(cv, x + 108, 132, &fol, Weight::Regular, 26, TEXT2);
    let mut y = 206;
    if s.live {
        let bw = badge_live(cv, f, x, y);
        let up = s.uptime_at(app.now_ms);
        let info = if up.is_empty() { format!("{} viewers", fmt_count(s.viewers)) } else { format!("{} viewers  ·  live for {up}", fmt_count(s.viewers)) };
        f.draw(cv, x + bw + 18, y + 2, &info, Weight::SemiBold, 26, TEXT);
        y += 58;
        for l in f.wrap(&s.title, Weight::SemiBold, 32, cw, 2) { f.draw(cv, x, y, &l, Weight::SemiBold, 32, TEXT); y += f.line_h(32); }
        y += 8;
        f.draw(cv, x, y, &s.category, Weight::Regular, 26, GREEN);
    } else {
        f.draw(cv, x, y, "Offline", Weight::SemiBold, 34, TEXT2);
        y += 52;
        f.draw(cv, x, y, "Not live right now. Past streams are below.", Weight::Regular, 26, TEXT3);
    }
    let following = app.data.is_following(slug);
    let by = pv.bottom() - 76;
    let mut bx = x;
    let on_btn = app.ch_vod.is_none();
    if s.live { bx += button(cv, f, bx, by, "Watch live", true, on_btn && app.ch_btn == 0) + 24; }
    let fi = if s.live { 1 } else { 0 };
    button(cv, f, bx, by, if following { "Following" } else { "Follow" }, false, on_btn && app.ch_btn == fi);

    // Past streams
    let ty = pv.bottom() + 36;
    let tw = f.draw(cv, 96, ty, "Past streams", Weight::SemiBold, 34, TEXT);
    let list_ok = app.vods.slug == slug;
    let items = if list_ok { &app.vods.items[..] } else { &[] };
    if !items.is_empty() { f.draw(cv, 96 + tw + 20, ty + 10, &format!("{}", items.len()), Weight::Regular, 24, TEXT3); }
    let cy = ty + 60;
    if items.is_empty() {
        let msg = if !list_ok || app.vods.loading { "Loading past streams…".to_string() }
            else if app.vods.error.is_some() { "Couldn't load past streams.".to_string() }
            else { "No past streams.".to_string() };
        f.draw(cv, 96, cy + 40, &msg, Weight::Regular, 28, TEXT3);
    } else {
        let focus = app.ch_vod;
        let first = focus.map(|i| (i / VOD_COLS).saturating_sub(0) * VOD_COLS).unwrap_or(0);
        // one row visible: scroll horizontally by whole pages of VOD_COLS
        let page_start = focus.map(|i| i / VOD_COLS * VOD_COLS).unwrap_or(0);
        let _ = first;
        for (k, v) in items.iter().enumerate().skip(page_start).take(VOD_COLS) {
            let cx = 96 + (k - page_start) as i32 * (VOD_W + 32);
            vod_card(cv, f, &app.imgs, cx, cy, v, focus == Some(k));
        }
        if page_start + VOD_COLS < items.len() { f.draw(cv, W - 150, ty + 8, "more ›", Weight::Regular, 24, TEXT3); }
    }
    f.draw(cv, 96, H - 44, "OK to select   ·   Down for past streams   ·   Back to return", Weight::Regular, 22, TEXT3);
}

fn vod_card(cv: &mut Canvas, f: &mut Fonts, imgs: &Images, x: i32, y: i32, v: &crate::vod::Vod, focused: bool) {
    let r = Rect::new(x, y, VOD_W, VOD_TH);
    cv.fill_round(r, RADIUS, CARD);
    if let Some(img) = imgs.get(&v.thumb, VOD_W, VOD_TH, Fit::Cover) { cv.blit(x, y, &img, RADIUS); }
    let dt = crate::vod::fmt_dur(v.duration_s);
    let dw = f.measure(&dt, Weight::SemiBold, 20) + 18;
    cv.fill_round(Rect::new(r.right() - dw - 10, r.bottom() - 40, dw, 30), 6, rgba(0, 0, 0, 180));
    f.draw(cv, r.right() - dw - 1, r.bottom() - 38, &dt, Weight::SemiBold, 20, TEXT);
    if !v.playable() {
        cv.fill_round(Rect::new(x + 10, y + 10, 150, 30), 6, rgba(0, 0, 0, 180));
        f.draw(cv, x + 20, y + 12, "Unavailable", Weight::SemiBold, 20, TEXT);
    }
    let title = if v.title.trim().is_empty() { "Past stream".to_string() } else { v.title.clone() };
    f.draw_fit(cv, x + 4, y + VOD_TH + 10, &title, Weight::SemiBold, 24, VOD_W - 8, TEXT);
    let mut meta = crate::vod::fmt_date(&v.start);
    if v.views > 0 { meta.push_str(&format!("  ·  {} views", fmt_count(v.views.min(u32::MAX as u64) as u32))); }
    f.draw_fit(cv, x + 4, y + VOD_TH + 44, &meta, Weight::Regular, 21, VOD_W - 8, TEXT2);
    if focused { focus_ring(cv, Rect::new(x, y, VOD_W, VOD_TH + 80), RADIUS); }
}

fn player(app: &App, cv: &mut Canvas, f: &mut Fonts, slug: &str) {
    let s = app.data.find(slug).cloned();
    let name = s.as_ref().map(|s| s.name.clone()).unwrap_or_else(|| slug.to_string());
    if app.player.vod.is_some() { return vod_player(app, cv, f, slug); }
    // No video yet (or none coming): opaque background, so the TV doesn't show an empty video plane.
    if app.player.loading || app.player.error.is_some() { cv.fill_rect(Rect::new(0, 0, W, H), BG); }
    if let Some(e) = &app.player.error {
        let r = Rect::new((W - 900) / 2, (H - 260) / 2, 900, 260);
        cv.fill_round(r, 20, with_alpha(CARD, 240));
        f.draw(cv, r.x + 48, r.y + 44, &format!("Can't play {name}"), Weight::SemiBold, 40, TEXT);
        for (k, l) in f.wrap(e, Weight::Regular, 28, r.w - 96, 2).iter().enumerate() { f.draw(cv, r.x + 48, r.y + 110 + k as i32 * 36, l, Weight::Regular, 28, TEXT2); }
        f.draw(cv, r.x + 48, r.bottom() - 60, "Back to return", Weight::Regular, 24, TEXT3);
        return;
    }
    if app.player.loading {
        let t = "Loading…";
        let w = f.measure(t, Weight::SemiBold, 34);
        cv.fill_round(Rect::new((W - w) / 2 - 40, H / 2 - 44, w + 80, 88), 44, rgba(0, 0, 0, 150));
        f.draw(cv, (W - w) / 2, H / 2 - 22, t, Weight::SemiBold, 34, TEXT);
    }
    if app.osd_visible() {
        cv.fill_vgrad(Rect::new(0, H - 300, W, 300), rgba(0, 0, 0, 0), rgba(0, 0, 0, 215));
        cv.fill_round(Rect::new(96, H - 196, 8, 60), 4, GREEN);
        let w = f.draw(cv, 128, H - 200, &name, Weight::Bold, 46, TEXT);
        let bw = badge_live(cv, f, 128 + w + 24, H - 190);
        if let Some(s) = &s { f.draw(cv, 128 + w + 24 + bw + 16, H - 188, &format!("{} viewers", fmt_count(s.viewers)), Weight::SemiBold, 26, TEXT2); }
        let title = s.as_ref().map(|s| s.title.clone()).unwrap_or_default();
        f.draw_fit(cv, 128, H - 130, &title, Weight::Regular, 30, W - 256, TEXT);
        f.draw_fit(cv, 128, H - 84, &app.player.status, Weight::Regular, 24, W - 256, TEXT2);
    }
    if app.chat.visible && app.player.error.is_none() { chat_panel(app, cv, f); }
    if app.compose.is_some() && app.player.error.is_none() { compose_panel(app, cv, f); }
    if app.player.show_stats {
        if let Some(st) = &app.player.stats {
            let w = f.measure(st, Weight::Regular, 26).min(W - 160) + 48;
            cv.fill_round(Rect::new(64, 56, w, 60), 10, rgba(0, 0, 0, 170));
            f.draw_fit(cv, 88, 68, st, Weight::Regular, 26, W - 200, TEXT);
        }
    }
}

const CHAT_W: i32 = 520;
const CHAT_SIZE: u16 = 24;
const CHAT_LH: i32 = 34;
const EMOTE_H: i32 = 30;
const EMOJI_H: i32 = 26;
const BADGE_H: i32 = 22;

enum Item { Img(std::rc::Rc<Img>), Gap(i32), Badge(std::rc::Rc<Img>), Word(String, Weight, Argb, i32) }

/// Procedural role badges (the web app's inline SVGs), rendered once per size and cached in Images.
/// Past stream playback: no chat; OSD with title, progress bar and elapsed / total, paused state.
fn vod_player(app: &App, cv: &mut Canvas, f: &mut Fonts, slug: &str) {
    let v = app.player.vod.as_ref().unwrap();
    let name = app.data.find(slug).map(|s| s.name.clone()).unwrap_or_else(|| slug.to_string());
    if app.player.loading || app.player.error.is_some() { cv.fill_rect(Rect::new(0, 0, W, H), BG); }
    if let Some(e) = &app.player.error {
        let r = Rect::new((W - 900) / 2, (H - 260) / 2, 900, 260);
        cv.fill_round(r, 20, with_alpha(CARD, 240));
        let head = if e.starts_with("This past stream has finished") { "Past stream finished".to_string() } else { "Can't play this past stream".to_string() };
        f.draw(cv, r.x + 48, r.y + 44, &head, Weight::SemiBold, 40, TEXT);
        for (k, l) in f.wrap(e, Weight::Regular, 28, r.w - 96, 2).iter().enumerate() { f.draw(cv, r.x + 48, r.y + 110 + k as i32 * 36, l, Weight::Regular, 28, TEXT2); }
        f.draw(cv, r.x + 48, r.bottom() - 60, "Back to the profile", Weight::Regular, 24, TEXT3);
        return;
    }
    if app.player.loading {
        let t = "Loading…";
        let w = f.measure(t, Weight::SemiBold, 34);
        cv.fill_round(Rect::new((W - w) / 2 - 40, H / 2 - 44, w + 80, 88), 44, rgba(0, 0, 0, 150));
        f.draw(cv, (W - w) / 2, H / 2 - 22, t, Weight::SemiBold, 34, TEXT);
    }
    if app.player.paused && !app.player.loading {
        let r = Rect::new(W / 2 - 70, H / 2 - 70, 140, 140);
        cv.fill_circle(W / 2, H / 2, 70, rgba(0, 0, 0, 150));
        cv.fill_rect(Rect::new(r.x + 44, r.y + 36, 18, 68), TEXT);
        cv.fill_rect(Rect::new(r.x + 78, r.y + 36, 18, 68), TEXT);
    }
    if app.osd_visible() || app.player.paused {
        cv.fill_vgrad(Rect::new(0, H - 320, W, 320), rgba(0, 0, 0, 0), rgba(0, 0, 0, 215));
        let bw = f.measure("PAST STREAM", Weight::Bold, 20) + 20;
        cv.fill_round(Rect::new(96, H - 236, bw, 32), 6, CARD_HI);
        f.draw(cv, 106, H - 234, "PAST STREAM", Weight::Bold, 20, TEXT);
        f.draw(cv, 96 + bw + 18, H - 238, &name, Weight::Bold, 30, TEXT2);
        let title = if v.vod.title.trim().is_empty() { "Past stream".to_string() } else { v.vod.title.clone() };
        f.draw_fit(cv, 96, H - 196, &title, Weight::SemiBold, 38, W - 192, TEXT);
        // progress bar
        let (bx, bw2, by) = (96, W - 192 - 330, H - 120);
        cv.fill_round(Rect::new(bx, by, bw2, 12), 6, rgba(255, 255, 255, 60));
        let pos = app.player.pos_ms.min(app.player.dur_ms.max(1));
        let fill = if app.player.dur_ms > 0 { (bw2 as u64 * pos / app.player.dur_ms) as i32 } else { 0 };
        if fill > 0 { cv.fill_round(Rect::new(bx, by, fill.max(12), 12), 6, GREEN); }
        cv.fill_circle(bx + fill, by + 6, 13, TEXT);
        let t = format!("{} / {}", crate::vod::fmt_dur(app.player.pos_ms / 1000), crate::vod::fmt_dur(app.player.dur_ms / 1000));
        f.draw(cv, bx + bw2 + 30, by - 16, &t, Weight::SemiBold, 30, TEXT);
        let hint = if app.player.paused { "Paused  ·  OK to play" } else { "OK to pause" };
        f.draw(cv, 96, H - 80, &format!("{hint}  ·  Left/Right 10 s  ·  hold Left/Right 60 s  ·  Back to the profile"), Weight::Regular, 24, TEXT2);
    }
}

fn role_badge(imgs: &Images, f: &mut Fonts, kind: &str) -> Option<std::rc::Rc<Img>> {
    let key = format!("role:{kind}:{BADGE_H}");
    if let Some(i) = imgs.local(&key) { return Some(i); }
    let s = BADGE_H;
    let mut c = Canvas::new(s, s);
    let k = s as f32 / 18.0;
    let p = |pts: &[(f32, f32)]| -> Vec<(f32, f32)> { pts.iter().map(|(x, y)| (x * k, y * k)).collect() };
    let white = rgba(255, 255, 255, 255);
    let star = [(9.0, 3.8), (10.6, 7.1), (14.2, 7.6), (11.6, 10.1), (12.2, 13.7), (9.0, 12.0), (5.8, 13.7), (6.4, 10.1), (3.8, 7.6), (7.4, 7.1)];
    let text_badge = |c: &mut Canvas, f: &mut Fonts, bg: Argb, t: &str, ink: Argb| {
        c.fill_round(Rect::new(0, 0, s, s), (4.0 * k) as i32, bg);
        let size = if t.len() > 1 { (s as f32 * 0.42) as u16 } else { (s as f32 * 0.62) as u16 };
        let w = f.measure(t, Weight::Bold, size);
        f.draw(c, (s - w) / 2, (s - f.line_h(size)) / 2, t, Weight::Bold, size, ink);
    };
    match kind {
        "broadcaster" => {
            c.fill_round(Rect::new(0, 0, s, s), (4.0 * k) as i32, rgb(0xE9, 0x11, 0x3C));
            c.fill_round(Rect::new((3.0 * k) as i32, (5.0 * k) as i32, (8.5 * k) as i32, (8.0 * k) as i32), (1.5 * k) as i32, white);
            c.fill_poly(&p(&[(12.5, 8.0), (15.5, 6.0), (15.5, 12.0), (12.5, 10.0)]), white);
        }
        "moderator" => {
            c.fill_poly(&p(&[(9.0, 1.5), (15.5, 3.9), (15.5, 8.5), (14.2, 12.6), (9.0, 16.5), (3.8, 12.6), (2.5, 8.5), (2.5, 3.9)]), rgb(0x2F, 0xBF, 0x4A));
            c.stroke_poly(&p(&[(5.4, 9.2), (7.8, 11.6), (12.6, 6.8)]), 2.0 * k, white);
        }
        "vip" => {
            c.fill_poly(&p(&[(9.0, 1.8), (16.2, 7.2), (9.0, 16.2), (1.8, 7.2)]), rgb(0xF3, 0x2F, 0xD0));
            c.fill_poly(&p(&[(5.2, 7.2), (12.8, 7.2), (9.0, 13.4)]), rgb(0xFF, 0xB6, 0xF0));
        }
        "og" => text_badge(&mut c, f, rgb(0x3A, 0x41, 0x47), "OG", white),
        "founder" => { c.fill_circle(s / 2, s / 2, (8.0 * k) as i32, rgb(0xF5, 0xB4, 0x00)); c.fill_poly(&p(&star), white); }
        "verified" => { c.fill_circle(s / 2, s / 2, (8.0 * k) as i32, rgb(0x3B, 0x9B, 0xFF)); c.stroke_poly(&p(&[(5.2, 9.3), (7.7, 11.8), (12.8, 6.7)]), 2.0 * k, white); }
        "subscriber" => { c.fill_round(Rect::new(0, 0, s, s), (4.0 * k) as i32, GREEN); c.fill_poly(&p(&star), BG); }
        "sub_gifter" => {
            let (lo, hi) = (rgb(0xA9, 0x6B, 0xFF), rgb(0xC7, 0x9B, 0xFF));
            c.fill_rect(Rect::new((2.5 * k) as i32, (7.0 * k) as i32, (13.0 * k) as i32, (9.0 * k) as i32), lo);
            c.fill_rect(Rect::new((1.5 * k) as i32, (4.8 * k) as i32, (15.0 * k) as i32, (3.0 * k) as i32), hi);
            c.fill_rect(Rect::new((8.0 * k) as i32, (4.8 * k) as i32, (2.0 * k).ceil() as i32, (11.2 * k) as i32), white);
        }
        "staff" | "sidekick" => text_badge(&mut c, f, GREEN, "K", BG),
        "trainwreckstv" => text_badge(&mut c, f, rgb(0xFF, 0x7A, 0x00), "TW", white),
        _ => return None,
    }
    imgs.put_local(&key, Img { w: s, h: s, px: c.px });
    imgs.local(&key)
}

/// One chat line as layout items (badges, name, words, emotes, emoji).
fn chat_items(imgs: &Images, f: &mut Fonts, l: &ChatLine) -> Vec<Item> {
    let mut v = vec![];
    for b in &l.badges {
        let img = match b {
            Badge::Role(k) => role_badge(imgs, f, k),
            Badge::Image { url, fallback } => match imgs.get(url, BADGE_H * 2, BADGE_H, Fit::Height) {
                Some(i) => Some(i),
                None if imgs.failed(url, BADGE_H * 2, BADGE_H, Fit::Height) => fallback.as_deref().and_then(|k| role_badge(imgs, f, k)),
                None => { v.push(Item::Gap(BADGE_H + 4)); None }
            },
        };
        if let Some(i) = img { v.push(Item::Badge(i)); }
    }
    let name = format!("{}:", l.user);
    let nw = f.measure(&name, Weight::Bold, CHAT_SIZE);
    v.push(Item::Word(name, Weight::Bold, rgb((l.color >> 16) as u8, (l.color >> 8) as u8, l.color as u8) | 0xff00_0000, nw));
    for r in &l.runs {
        match r {
            Run::Text(t) => {
                for w in t.split(' ').filter(|w| !w.is_empty()) {
                    let ww = f.measure(w, Weight::Regular, CHAT_SIZE);
                    v.push(Item::Word(w.to_string(), Weight::Regular, TEXT, ww));
                }
            }
            Run::Emote { url, alt } => match imgs.get(url, EMOTE_H * 4, EMOTE_H, Fit::Height) {
                Some(i) => v.push(Item::Img(i)),
                None if imgs.failed(url, EMOTE_H * 4, EMOTE_H, Fit::Height) => { let ww = f.measure(alt, Weight::Regular, CHAT_SIZE); v.push(Item::Word(alt.clone(), Weight::Regular, TEXT, ww)); }
                None => v.push(Item::Gap(EMOTE_H)),
            },
            // never tofu: a missing Twemoji image is simply not drawn
            Run::Emoji { url } => match imgs.get(url, EMOJI_H, EMOJI_H, Fit::Height) { Some(i) => v.push(Item::Img(i)), None => { if !imgs.failed(url, EMOJI_H, EMOJI_H, Fit::Height) { v.push(Item::Gap(EMOJI_H)); } } },
        }
    }
    v
}

fn item_w(i: &Item) -> i32 { match i { Item::Img(m) | Item::Badge(m) => m.w, Item::Gap(w) => *w, Item::Word(_, _, _, w) => *w } }

/// Greedy wrap: rows of (items) within max_w; long words are split by width.
fn wrap_items(items: Vec<Item>, f: &mut Fonts, max_w: i32) -> Vec<Vec<Item>> {
    let space = f.measure(" ", Weight::Regular, CHAT_SIZE).max(6);
    let mut rows: Vec<Vec<Item>> = vec![vec![]];
    let mut x = 0;
    for it in items {
        let w = item_w(&it);
        let gap = match (&it, rows.last().and_then(|r| r.last())) { (_, None) => 0, (Item::Badge(_), Some(Item::Badge(_))) => 4, (_, Some(Item::Badge(_))) => 6, _ => space };
        if x + gap + w > max_w && x > 0 {
            if let Item::Word(t, wt, c, _) = &it {
                if w > max_w {
                    // split an over-long word across rows
                    let mut cur = String::new();
                    for ch in t.chars() {
                        cur.push(ch);
                        if f.measure(&cur, *wt, CHAT_SIZE) > max_w - 4 { let last = cur.pop().unwrap(); let cw = f.measure(&cur, *wt, CHAT_SIZE); rows.push(vec![Item::Word(std::mem::take(&mut cur), *wt, *c, cw)]); cur.push(last); }
                    }
                    let cw = f.measure(&cur, *wt, CHAT_SIZE);
                    rows.push(vec![Item::Word(cur, *wt, *c, cw)]);
                    x = cw;
                    continue;
                }
            }
            rows.push(vec![]);
            x = 0;
        } else { x += gap; }
        x += w;
        rows.last_mut().unwrap().push(it);
    }
    rows
}

fn chat_panel(app: &App, cv: &mut Canvas, f: &mut Fonts) {
    let osd = app.osd_visible();
    let top = 48;
    let bottom = if osd { H - 320 } else { H - 48 };
    let r = Rect::new(W - CHAT_W - 48, top, CHAT_W, bottom - top);
    cv.fill_round(r, 16, rgba(0, 0, 0, 165));
    f.draw(cv, r.x + 24, r.y + 14, "Chat", Weight::SemiBold, 26, TEXT);
    let hint = if app.chat.lines.is_empty() { app.chat.status.clone() } else if app.data.account.oauth { "Right: hide  ·  Yellow: type".to_string() } else { "Right: hide chat".to_string() };
    f.draw_fit(cv, r.x + 110, r.y + 18, &hint, Weight::Regular, 20, r.w - 134, TEXT3);
    let inner = Rect::new(r.x + 20, r.y + 60, r.w - 40, r.h - 76);
    cv.set_clip(Some(inner));
    let mut y = inner.bottom();
    for l in app.chat.lines.iter().rev() {
        let rows = wrap_items(chat_items(&app.imgs, f, l), f, inner.w);
        let h = rows.len() as i32 * CHAT_LH + 6;
        y -= h;
        let mut ry = y;
        for row in rows {
            let mut x = inner.x;
            let mut prev: Option<bool> = None; // was previous a badge
            for it in row {
                let is_badge = matches!(it, Item::Badge(_));
                if let Some(pb) = prev { x += if pb && is_badge { 4 } else if pb { 6 } else { f.measure(" ", Weight::Regular, CHAT_SIZE).max(6) }; }
                match &it {
                    Item::Img(m) | Item::Badge(m) => cv.blit(x, ry + (CHAT_LH - m.h) / 2, m, 0),
                    Item::Gap(_) => {}
                    Item::Word(t, w, c, _) => { f.draw(cv, x, ry + (CHAT_LH - f.line_h(CHAT_SIZE)) / 2, t, *w, CHAT_SIZE, *c); }
                }
                x += item_w(&it);
                prev = Some(is_badge);
            }
            ry += CHAT_LH;
        }
        if y < inner.y { break; }
    }
    cv.set_clip(None);
}

/// Sign-in QR: white card, dark modules, 4-module quiet zone, integer module size so edges stay sharp.
fn qr_card(cv: &mut Canvas, f: &mut Fonts, x: i32, y: i32, side: i32, url: &str) {
    cv.fill_round(Rect::new(x, y, side, side), 24, rgb(0xff, 0xff, 0xff));
    let Some(q) = crate::qr::Qr::new(url) else {
        f.draw(cv, x + 40, y + side / 2 - 20, "Address too long for a code", Weight::Regular, 24, rgb(0x20, 0x20, 0x20));
        return;
    };
    let n = q.size as i32;
    let m = ((side - 16) / (n + 8)).max(2);
    let ox = x + (side - m * n) / 2;
    let oy = y + (side - m * n) / 2;
    let ink = rgb(0x0b, 0x0e, 0x0f);
    for yy in 0..q.size { for xx in 0..q.size { if q.get(xx, yy) { cv.fill_rect(Rect::new(ox + xx as i32 * m, oy + yy as i32 * m, m, m), ink); } } }
}

fn account(app: &App, cv: &mut Canvas, f: &mut Fonts) {
    let a = &app.data.account;
    let sub = match (&a.user, a.oauth) { (Some(u), true) => format!("signed in as {u}"), _ => "not signed in".to_string() };
    header(cv, f, "Account", &sub, 0);
    let url = if a.url.is_empty() { "http://<TV address>:8787".to_string() } else { a.url.clone() };
    // right: the QR for the phone page
    let side = 520;
    let qx = W - PAD - side;
    qr_card(cv, f, qx, 168, side, &url);
    let uw = f.measure(&url, Weight::SemiBold, 30);
    f.draw(cv, qx + (side - uw) / 2, 168 + side + 24, &url, Weight::SemiBold, 30, TEXT);
    let cap = "Open this on your phone (same Wi-Fi as the TV)";
    let cw = f.measure(cap, Weight::Regular, 22);
    f.draw(cv, qx + (side - cw) / 2, 168 + side + 70, cap, Weight::Regular, 22, TEXT3);
    // left: status rows, then what to do
    let lw = qx - CONTENT_X - 64;
    let rows: [(&str, bool, &str, &str); 3] = [
        ("Kick app keys", a.has_keys, "saved", "not saved yet"),
        ("Kick sign-in", a.oauth, "signed in", "not signed in"),
        ("Session for follows", a.session, "stored", "not stored"),
    ];
    for (i, (label, ok, yes, no)) in rows.iter().enumerate() {
        let y = 184 + i as i32 * 84;
        cv.fill_round(Rect::new(CONTENT_X, y, lw, 68), 12, CARD);
        cv.fill_circle(CONTENT_X + 34, y + 34, 9, if *ok { GREEN } else { TEXT3 });
        f.draw(cv, CONTENT_X + 64, y + 15, label, Weight::SemiBold, 28, TEXT);
        let v = if *ok { *yes } else { *no };
        let vw = f.measure(v, Weight::Regular, 28);
        f.draw(cv, CONTENT_X + lw - 28 - vw, y + 15, v, Weight::Regular, 28, if *ok { TEXT } else { TEXT3 });
    }
    let mut y = 184 + 3 * 84 + 28;
    let lines: Vec<String> = if a.oauth {
        let who = a.user.clone().unwrap_or_else(|| "your Kick account".into());
        let mut v = vec![format!("Signed in as {who}."), "While watching, press YELLOW to type a chat message.".to_string()];
        if !a.session { v.push("Following from the TV also needs the session token step on the phone page.".to_string()); }
        v.push("Sign out, or change the app keys, on the phone page.".to_string());
        v
    } else {
        vec!["Sign in to chat and to follow channels from the TV.".to_string(),
            "1.  Scan the code with your phone.".to_string(),
            if a.has_keys { "2.  Your Kick app keys are saved already.".to_string() } else { "2.  Save your Kick app keys once (Client ID and Secret).".to_string() },
            "3.  Press Sign in with Kick and approve. This screen updates by itself.".to_string()]
    };
    for (i, l) in lines.iter().enumerate() {
        let first = i == 0;
        for w in f.wrap(l, if first { Weight::SemiBold } else { Weight::Regular }, 28, lw, 3) { f.draw(cv, CONTENT_X, y, &w, if first { Weight::SemiBold } else { Weight::Regular }, 28, if first { TEXT } else { TEXT2 }); y += 40; }
        y += 8;
    }
    f.draw(cv, CONTENT_X, H - 90, "OK: check again", Weight::Regular, 22, TEXT3);
}

/// Chat compose: a keyboard card over the lower left of the player (the chat panel stays visible on the right).
fn compose_panel(app: &App, cv: &mut Canvas, f: &mut Fonts) {
    let Some(c) = &app.compose else { return };
    let (kw, kh, kg) = (108, 64, 8);
    let kb_w = COMPOSE_COLS as i32 * (kw + kg) - kg;
    let rows = ((COMPOSE_KEYS.len() + COMPOSE_COLS - 1) / COMPOSE_COLS) as i32;
    let kb_h = rows * (kh + kg) - kg;
    let (pw, ph) = (kb_w + 80, 40 + 36 + 84 + 40 + kb_h + 56);
    let r = Rect::new(64, H - 48 - ph, pw, ph);
    cv.fill_round(r, 22, rgba(0x12, 0x15, 0x18, 246));
    let who = app.data.account.user.clone().map(|u| format!("Chat as {u}")).unwrap_or_else(|| "Chat".into());
    f.draw(cv, r.x + 40, r.y + 26, &who, Weight::SemiBold, 26, TEXT);
    let cnt = format!("{}/{}", c.text.chars().count(), COMPOSE_MAX);
    let cw = f.measure(&cnt, Weight::Regular, 22);
    f.draw(cv, r.right() - 40 - cw, r.y + 30, &cnt, Weight::Regular, 22, TEXT3);
    let ib = Rect::new(r.x + 40, r.y + 66, kb_w, 76);
    cv.fill_round(ib, 12, CARD);
    if c.text.is_empty() { f.draw(cv, ib.x + 24, ib.y + 20, "Type a message", Weight::Regular, 30, TEXT3); }
    else {
        // the end of a long message stays visible
        let t: String = if f.measure(&c.text, Weight::SemiBold, 30) > ib.w - 70 { let n = c.text.chars().count(); c.text.chars().skip(n.saturating_sub(48)).collect() } else { c.text.clone() };
        let w = f.draw_fit(cv, ib.x + 24, ib.y + 20, &t, Weight::SemiBold, 30, ib.w - 60, TEXT);
        if !c.sending { cv.fill_rect(Rect::new(ib.x + 28 + w, ib.y + 20, 3, 38), GREEN); }
    }
    if let Some(e) = &c.error { f.draw_fit(cv, r.x + 40, ib.bottom() + 8, e, Weight::Regular, 24, kb_w, rgb(0xff, 0x7a, 0x7a)); }
    else if c.sending { f.draw(cv, r.x + 40, ib.bottom() + 8, "Sending…", Weight::Regular, 24, TEXT2); }
    let ky = ib.bottom() + 48;
    for (i, k) in COMPOSE_KEYS.iter().enumerate() {
        let (rr, cc) = ((i / COMPOSE_COLS) as i32, (i % COMPOSE_COLS) as i32);
        let rect = Rect::new(r.x + 40 + cc * (kw + kg), ky + rr * (kh + kg), kw, kh);
        let focused = c.idx == i;
        let on = *k == "shift" && c.shift;
        let send = *k == "send";
        cv.fill_round(rect, 10, if send { GREEN } else if focused { CARD_HI } else if on { rgb(0x22, 0x30, 0x1a) } else { CARD });
        let label: String = match *k { "shift" => "Shift".into(), "space" => "Space".into(), "del" => "Del".into(), "send" => "Send".into(), t if c.shift => t.to_uppercase(), t => t.into() };
        let size = if label.chars().count() > 1 { 22 } else { 30 };
        let w = f.measure(&label, Weight::SemiBold, size);
        f.draw(cv, rect.x + (kw - w) / 2, rect.y + (kh - f.line_h(size)) / 2, &label, Weight::SemiBold, size, if send { GREEN_INK } else if on { GREEN } else { TEXT });
        if focused { focus_ring(cv, rect, 10); }
    }
    f.draw(cv, r.x + 40, r.bottom() - 44, "Red: delete   Green: send   Blue: clear   Back: close", Weight::Regular, 22, TEXT3);
}

fn dialog(cv: &mut Canvas, f: &mut Fonts, focus: usize) {
    cv.fill_rect(Rect::new(0, 0, W, H), SCRIM);
    let r = Rect::new((W - 820) / 2, (H - 380) / 2, 820, 380);
    cv.fill_round(r, 22, CARD);
    f.draw(cv, r.x + 56, r.y + 52, "Exit Kick?", Weight::Bold, 48, TEXT);
    f.draw(cv, r.x + 56, r.y + 130, "You can open it again from the home bar.", Weight::Regular, 28, TEXT2);
    let by = r.bottom() - 120;
    let w = button(cv, f, r.x + 56, by, "Cancel", false, focus == 0);
    button(cv, f, r.x + 56 + w + 24, by, "Exit", focus == 1, focus == 1);
}

fn toast(cv: &mut Canvas, f: &mut Fonts, t: &str) {
    let w = f.measure(t, Weight::SemiBold, 28) + 72;
    let r = Rect::new((W - w) / 2, H - 150, w, 72);
    cv.fill_round(r, 36, rgba(0x22, 0x26, 0x2b, 245));
    f.draw(cv, r.x + 36, r.y + 18, t, Weight::SemiBold, 28, TEXT);
}

#[allow(dead_code)]
fn unused(_: Argb) {}
