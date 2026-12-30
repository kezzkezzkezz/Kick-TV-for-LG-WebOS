use kick_ui::app::{App, Key};
use kick_ui::canvas::Canvas;
use kick_ui::data::fake;
use kick_ui::net::Res;
use kick_ui::render::render;
use kick_ui::text::Fonts;
use kick_ui::theme::{H, W};
fn save(path: &str, cv: &Canvas) {
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), cv.w as u32, cv.h as u32);
    enc.set_color(png::ColorType::Rgba); enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&cv.rgba_bytes()).unwrap();
}
fn main() {
    let out = std::env::args().nth(1).unwrap();
    let mut fonts = Fonts::load_default().unwrap();
    let mut cv = Canvas::new(W, H);
    let v2 = std::fs::read_to_string("ui/fixtures/videos-v2-rayj.json").unwrap();
    let web = std::fs::read_to_string("ui/fixtures/videos-web-rayj.json").unwrap();
    for (name, live, keys) in [("profile-live", true, vec![]), ("profile-live-vods", true, vec![Key::Down, Key::Right]), ("profile-offline", false, vec![]), ("profile-offline-vods", false, vec![Key::Down]), ("vod-player", true, vec![Key::Down, Key::Ok]), ("vod-paused", true, vec![Key::Down, Key::Ok, Key::Ok])] {
        let mut a = App::new(fake());
        a.set_time(1000);
        a.handle(Key::Ok);
        let slug = match a.top() { Some(kick_ui::app::Layer::Channel(s)) => s.clone(), _ => panic!() };
        a.apply(Res::Channel(slug.clone(), Ok(serde_json::json!({"slug": slug, "name": "Night Owl", "live": live, "viewers": 1293, "title": "late night ranked games", "category": "Gaming", "channelId": 7, "followers": 63851}))));
        a.apply(Res::Videos(slug, Ok((v2.clone(), Some(web.clone())))));
        for k in &keys { a.handle(*k); }
        if name.starts_with("vod-") { a.player.loading = false; a.player.pos_ms = 1_873_000; a.player.osd_until_ms = 99_999; }
        render(&a, &mut cv, &mut fonts);
        save(&format!("{out}/{name}.png"), &cv);
    }
}
