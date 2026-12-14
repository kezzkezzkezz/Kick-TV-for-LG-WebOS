//! uishot: render N1 screens to PNG for review, or time frame renders.
//!   KICK_FONTS=/path/to/lg/fonts uishot <out-dir> [--video-bg frame.jpg]
//!   KICK_FONTS=... uishot --bench [frames]
use kick_ui::app::{Action, App, Key};
use kick_ui::canvas::Canvas;
use kick_ui::data::fake;
use kick_ui::render::render;
use kick_ui::text::Fonts;
use kick_ui::theme::{H, W};
use std::time::Instant;

fn scenes() -> Vec<(&'static str, Vec<Key>, Option<fn(&mut App)>)> {
    use Key::*;
    vec![
        ("01-following", vec![], None),
        ("02-following-offline-focus", vec![Down, Right], None),
        ("03-sidebar-focus", vec![Back], None),
        ("04-browse", vec![Back, Down, Right, Right], None),
        ("05-browse-chip-irl", vec![Back, Down, Right, Up, Right, Right], None),
        ("06-categories", vec![Back, Down, Down, Right, Down, Right], None),
        ("07-search", vec![Back, Down, Down, Down, Right], Some(|a: &mut App| { a.query = "o".into(); a.kb_idx = 14; })),
        ("08-search-results-focus", vec![Back, Down, Down, Down, Right], Some(|a: &mut App| { a.query = "ni".into(); a.kb_idx = 6; a.handle(Key::Right); })),
        ("09-channel-live", vec![Ok], None),
        ("10-channel-offline", vec![Down, Ok], None),
        ("11-exit-dialog", vec![Back, Back, Right], None),
        ("12-player-loading", vec![Ok, Ok], None),
        ("13-player-osd", vec![Ok, Ok], Some(|a: &mut App| { a.player.loading = false; a.player.status = "1080p60  ·  live  ·  OK for stats  ·  Back to return".into(); })),
        ("14-player-stats", vec![Ok, Ok, Ok], Some(|a: &mut App| { a.player.loading = false; a.player.osd_until_ms = 0; a.player.stats = Some("1080p60 1920x1080   fed 20236 frames   stalls 0   abuf 112 ms   vq 2   A/V -58 ms   clock audio   ahead 7.4 s".into()); })),
        ("15-player-error", vec![Ok, Ok], Some(|a: &mut App| { a.player.loading = false; a.player.error = Some("nightowl is offline. The stream ended or the channel stopped broadcasting.".into()); })),
        ("17-browse-scrolled-1", vec![Back, Down, Right, Down, Down], None),
        ("18-browse-scrolled-2", vec![Back, Down, Right, Down, Down, Down, Down], None),
        ("16-follow-toast", vec![Back, Down, Right, Right, Ok, Right, Ok], None),
    ]
}

fn build(keys: &[Key], post: Option<fn(&mut App)>) -> App {
    let mut a = App::new(fake());
    a.set_time(1_000);
    for k in keys { let _ = matches!(a.handle(*k), Action::Exit); }
    if let Some(p) = post { p(&mut a); }
    a
}

fn save_png(path: &str, cv: &Canvas) {
    let file = std::fs::File::create(path).expect("create png");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), cv.w as u32, cv.h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&cv.rgba_bytes()).unwrap();
}

fn video_bg(path: &str) -> Option<Canvas> {
    let mut d = jpeg_decoder::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).ok()?));
    let px = d.decode().ok()?;
    let info = d.info()?;
    if info.width as i32 != W || info.height as i32 != H { return None; }
    let mut cv = Canvas::new(W, H);
    for (i, p) in px.chunks_exact(3).enumerate() { cv.px[i] = 0xff00_0000 | (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32; }
    Some(cv)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let t = Instant::now();
    let mut fonts = Fonts::load_default().expect("fonts");
    eprintln!("fonts loaded in {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
    let mut cv = Canvas::new(W, H);
    if args.first().map(|s| s == "--bench").unwrap_or(false) {
        let n: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(20);
        for (name, keys, post) in scenes() {
            let app = build(&keys, post);
            let t0 = Instant::now();
            render(&app, &mut cv, &mut fonts); // warm glyph cache
            let first = t0.elapsed().as_secs_f64() * 1000.0;
            let t1 = Instant::now();
            for _ in 0..n { render(&app, &mut cv, &mut fonts); }
            println!("{name:28} first {first:6.1} ms   warm {:6.2} ms/frame", t1.elapsed().as_secs_f64() * 1000.0 / n as f64);
        }
        println!("glyphs cached: {}", fonts.cached_glyphs());
        return;
    }
    let out = args.first().cloned().unwrap_or_else(|| "shots".into());
    std::fs::create_dir_all(&out).unwrap();
    let bg = args.iter().position(|a| a == "--video-bg").and_then(|i| args.get(i + 1)).and_then(|p| video_bg(p));
    for (name, keys, post) in scenes() {
        let app = build(&keys, post);
        render(&app, &mut cv, &mut fonts);
        let img = if app.playing().is_some() {
            // composite the transparent UI over a captured video frame (what the TV's video plane shows)
            let mut base = bg.as_ref().map(clone).unwrap_or_else(|| { let mut c = Canvas::new(W, H); c.clear(0xff20_2428); c });
            for y in 0..H { for x in 0..W { let p = cv.px[(y * W + x) as usize]; if p >> 24 != 0 { base.blend(x, y, p, 255); } } }
            base
        } else { clone(&cv) };
        let path = format!("{out}/{name}.png");
        save_png(&path, &img);
        println!("{path}");
    }
}

fn clone(c: &Canvas) -> Canvas { let mut n = Canvas::new(c.w, c.h); n.px.copy_from_slice(&c.px); n }
