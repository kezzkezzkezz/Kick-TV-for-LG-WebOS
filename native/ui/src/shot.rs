//! Screenshot helpers shared by uishot and kickplayer --shots: PNG out, and compositing the UI over a
//! video frame the way the TV's planes do (the UI's transparent areas show the video).
use crate::canvas::Canvas;

pub fn save_png(path: &str, cv: &Canvas) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| format!("{path}: {e}"))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), cv.w as u32, cv.h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut w| w.write_image_data(&cv.rgba_bytes())).map_err(|e| e.to_string())
}

/// A 1920x1080 JPEG as an opaque canvas.
pub fn load_jpeg(path: &str, w: i32, h: i32) -> Option<Canvas> {
    let mut d = jpeg_decoder::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).ok()?));
    let px = d.decode().ok()?;
    let info = d.info()?;
    if info.width as i32 != w || info.height as i32 != h { return None; }
    let mut cv = Canvas::new(w, h);
    for (i, p) in px.chunks_exact(3).enumerate() { cv.px[i] = 0xff00_0000 | (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32; }
    Some(cv)
}

/// UI (straight alpha) over an opaque background.
pub fn composite(ui: &Canvas, bg: &Canvas) -> Canvas {
    let mut out = Canvas::new(ui.w, ui.h);
    for (i, (u, b)) in ui.px.iter().zip(bg.px.iter()).enumerate() {
        let a = u >> 24;
        let mix = |s: u32, d: u32| (s * a + d * (255 - a) + 127) / 255;
        out.px[i] = 0xff00_0000 | mix((u >> 16) & 255, (b >> 16) & 255) << 16 | mix((u >> 8) & 255, (b >> 8) & 255) << 8 | mix(u & 255, b & 255);
    }
    out
}
