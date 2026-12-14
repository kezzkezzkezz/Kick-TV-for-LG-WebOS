//! Remote images (thumbnails, avatars, emotes, Twemoji, badges): decoded and scaled off the UI thread to
//! the size they are drawn at, then kept in a byte-bounded LRU. Render asks with get(); a miss records a
//! want that the app shell turns into a fetch, so render stays pure and never blocks.
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// Straight-alpha ARGB pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Img { pub w: i32, pub h: i32, pub px: Vec<u32> }
impl Img { pub fn bytes(&self) -> usize { self.px.len() * 4 + 64 } }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fit {
    /// Scale to cover w x h and centre-crop (thumbnails, avatars).
    Cover,
    /// Scale to height h keeping aspect, width at most w (emotes, emoji, badges).
    Height,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImgReq { pub key: String, pub url: String, pub w: i32, pub h: i32, pub fit: Fit }

pub fn key(url: &str, w: i32, h: i32, fit: Fit) -> String { format!("{w}x{h}{}:{url}", if fit == Fit::Cover { "c" } else { "h" }) }

enum Slot { Pending, Ready(Rc<Img>, u64), Failed(u64) }

pub struct Images {
    map: RefCell<HashMap<String, Slot>>,
    want: RefCell<Vec<ImgReq>>,
    used: RefCell<usize>,
    tick: RefCell<u64>,
    pub budget: usize,
    pub max_entries: usize,
    /// Wall clock for failure back-off (set by App::set_time).
    pub now_ms: RefCell<u64>,
}

impl Default for Images { fn default() -> Self { Images::new(24 << 20, 400) } }

impl Images {
    pub fn new(budget: usize, max_entries: usize) -> Images {
        Images { map: RefCell::new(HashMap::new()), want: RefCell::new(vec![]), used: RefCell::new(0), tick: RefCell::new(0), budget, max_entries, now_ms: RefCell::new(0) }
    }
    /// Cached image, or None (and a fetch is wanted once) while it loads. Failures retry after 60 s.
    pub fn get(&self, url: &str, w: i32, h: i32, fit: Fit) -> Option<Rc<Img>> {
        if url.is_empty() || w <= 0 || h <= 0 { return None; }
        let k = key(url, w, h, fit);
        let mut m = self.map.borrow_mut();
        let mut t = self.tick.borrow_mut();
        *t += 1;
        match m.get_mut(&k) {
            Some(Slot::Ready(img, last)) => { *last = *t; return Some(img.clone()); }
            Some(Slot::Pending) => return None,
            Some(Slot::Failed(at)) if *self.now_ms.borrow() < *at + 60_000 => return None,
            _ => {}
        }
        m.insert(k.clone(), Slot::Pending);
        self.want.borrow_mut().push(ImgReq { key: k, url: url.to_string(), w, h, fit });
        None
    }
    /// Is this already decoded (no want recorded)?
    pub fn peek(&self, url: &str, w: i32, h: i32, fit: Fit) -> Option<Rc<Img>> {
        match self.map.borrow().get(&key(url, w, h, fit)) { Some(Slot::Ready(i, _)) => Some(i.clone()), _ => None }
    }
    /// Did the last fetch of this image fail (inside the retry window)?
    pub fn failed(&self, url: &str, w: i32, h: i32, fit: Fit) -> bool {
        matches!(self.map.borrow().get(&key(url, w, h, fit)), Some(Slot::Failed(at)) if *self.now_ms.borrow() < *at + 60_000)
    }
    pub fn take_wants(&self) -> Vec<ImgReq> { std::mem::take(&mut *self.want.borrow_mut()) }
    pub fn pending(&self) -> usize { self.map.borrow().values().filter(|s| matches!(s, Slot::Pending)).count() }
    pub fn used_bytes(&self) -> usize { *self.used.borrow() }
    pub fn len(&self) -> usize { self.map.borrow().values().filter(|s| matches!(s, Slot::Ready(..))).count() }

    /// A finished fetch (None = failed). Evicts least-recently-drawn images over the budget.
    pub fn insert(&self, key: &str, img: Option<Img>) {
        let mut m = self.map.borrow_mut();
        let mut used = self.used.borrow_mut();
        if let Some(Slot::Ready(old, _)) = m.remove(key) { *used -= old.bytes(); }
        match img {
            Some(i) => {
                let t = *self.tick.borrow();
                *used += i.bytes();
                m.insert(key.to_string(), Slot::Ready(Rc::new(i), t));
            }
            None => { m.insert(key.to_string(), Slot::Failed(*self.now_ms.borrow())); }
        }
        while *used > self.budget || m.len() > self.max_entries {
            let victim = m.iter().filter_map(|(k, s)| match s { Slot::Ready(_, l) if k != key => Some((*l, k.clone())), Slot::Failed(_) => Some((0, k.clone())), _ => None }).min();
            let Some((_, k)) = victim else { break };
            if let Some(Slot::Ready(i, _)) = m.remove(&k) { *used -= i.bytes(); }
        }
    }
    /// Store a locally made image (procedural badges) under a key.
    pub fn put_local(&self, key: &str, img: Img) { self.insert(key, Some(img)); }
    pub fn local(&self, key: &str) -> Option<Rc<Img>> {
        let mut m = self.map.borrow_mut();
        let t = *self.tick.borrow();
        match m.get_mut(key) { Some(Slot::Ready(i, l)) => { *l = t; Some(i.clone()) } _ => None }
    }
}

/// RGBA8 rows to straight ARGB.
fn from_rgba(w: usize, h: usize, rgba: &[u8], ch: usize) -> Img {
    let mut px = Vec::with_capacity(w * h);
    for p in rgba.chunks_exact(ch).take(w * h) {
        let (r, g, b, a) = match ch { 4 => (p[0], p[1], p[2], p[3]), 3 => (p[0], p[1], p[2], 255), 2 => (p[0], p[0], p[0], p[1]), _ => (p[0], p[0], p[0], 255) };
        px.push((a as u32) << 24 | (r as u32) << 16 | (g as u32) << 8 | b as u32);
    }
    Img { w: w as i32, h: h as i32, px }
}

fn decode_full(bytes: &[u8], want_w: i32, want_h: i32) -> Option<Img> {
    if bytes.starts_with(&[0xFF, 0xD8]) {
        let mut d = jpeg_decoder::Decoder::new(bytes);
        // DCT-domain downscale (1/2, 1/4, 1/8) to at least the wanted size: much less work on the TV
        d.read_info().ok()?;
        d.scale(want_w.clamp(1, u16::MAX as i32) as u16, want_h.clamp(1, u16::MAX as i32) as u16).ok()?;
        let px = d.decode().ok()?;
        let info = d.info()?;
        let ch = match info.pixel_format { jpeg_decoder::PixelFormat::RGB24 => 3, jpeg_decoder::PixelFormat::L8 => 1, _ => return None };
        return Some(from_rgba(info.width as usize, info.height as usize, &px, ch));
    }
    if bytes.starts_with(b"\x89PNG") {
        let mut dec = png::Decoder::new(bytes);
        dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut r = dec.read_info().ok()?;
        let mut buf = vec![0; r.output_buffer_size()];
        let info = r.next_frame(&mut buf).ok()?;
        let ch = match info.color_type { png::ColorType::Rgba => 4, png::ColorType::Rgb => 3, png::ColorType::GrayscaleAlpha => 2, png::ColorType::Grayscale => 1, _ => return None };
        return Some(from_rgba(info.width as usize, info.height as usize, &buf[..info.buffer_size()], ch));
    }
    if bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        let mut d = image_webp::WebPDecoder::new(std::io::Cursor::new(bytes)).ok()?;
        let (w, h) = d.dimensions();
        if (w as u64) * (h as u64) > 16_000_000 { return None; }
        let ch = if d.has_alpha() { 4 } else { 3 };
        let mut buf = vec![0u8; w as usize * h as usize * ch];
        d.read_image(&mut buf).ok()?; // first frame of animated emotes
        return Some(from_rgba(w as usize, h as usize, &buf, ch));
    }
    None
}

/// Box-filtered (area average) resample of src's sub-rect (sx, sy, sw, sh) to dw x dh, alpha-weighted.
fn resample(src: &Img, sx: f32, sy: f32, sw: f32, sh: f32, dw: i32, dh: i32) -> Img {
    let mut px = Vec::with_capacity((dw * dh) as usize);
    let (fx, fy) = (sw / dw as f32, sh / dh as f32);
    for y in 0..dh {
        let y0 = (sy + y as f32 * fy) as i32;
        let y1 = ((sy + (y + 1) as f32 * fy).ceil() as i32).max(y0 + 1).min(src.h);
        for x in 0..dw {
            let x0 = (sx + x as f32 * fx) as i32;
            let x1 = ((sx + (x + 1) as f32 * fx).ceil() as i32).max(x0 + 1).min(src.w);
            let (mut a, mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32, 0u32);
            for yy in y0.max(0)..y1 {
                let row = (yy * src.w) as usize;
                for xx in x0.max(0)..x1 {
                    let p = src.px[row + xx as usize];
                    let pa = p >> 24;
                    a += pa; r += ((p >> 16) & 255) * pa; g += ((p >> 8) & 255) * pa; b += (p & 255) * pa; n += 1;
                }
            }
            px.push(if a == 0 || n == 0 { 0 } else { (a / n) << 24 | (r / a) << 16 | (g / a) << 8 | (b / a) });
        }
    }
    Img { w: dw, h: dh, px }
}

/// Decode JPEG / PNG / WebP bytes and scale to the drawn size.
pub fn decode(bytes: &[u8], w: i32, h: i32, fit: Fit) -> Option<Img> {
    let src = decode_full(bytes, w, h)?;
    if src.w <= 0 || src.h <= 0 { return None; }
    Some(match fit {
        Fit::Cover => {
            let s = (w as f32 / src.w as f32).max(h as f32 / src.h as f32);
            let (cw, ch) = (w as f32 / s, h as f32 / s);
            resample(&src, (src.w as f32 - cw) / 2.0, (src.h as f32 - ch) / 2.0, cw, ch, w, h)
        }
        Fit::Height => {
            let dw = ((src.w as f32 * h as f32 / src.h as f32).round() as i32).clamp(1, w);
            let dh = ((src.h as f32 * dw as f32 / src.w as f32).round() as i32).clamp(1, h);
            if dw == src.w && dh == src.h { src } else { resample(&src, 0.0, 0.0, src.w as f32, src.h as f32, dw, dh) }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_bytes(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
        let mut out = vec![];
        let mut e = png::Encoder::new(&mut out, w, h);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.write_header().unwrap().write_image_data(rgba).unwrap();
        out
    }

    #[test]
    fn png_decodes_and_scales_by_height() {
        let mut px = vec![];
        for i in 0..(8 * 4) { px.extend_from_slice(if i % 8 < 4 { &[255, 0, 0, 255] } else { &[0, 0, 255, 128] }); }
        let img = decode(&png_bytes(8, 4, &px), 100, 2, Fit::Height).unwrap();
        assert_eq!((img.w, img.h), (4, 2));
        assert_eq!(img.px[0], 0xffff0000);
        assert_eq!(img.px[3] >> 24, 128);
        assert!(decode(b"not an image", 10, 10, Fit::Cover).is_none());
    }

    #[test]
    fn cover_crops_centre() {
        // 4x2: left half red, right half green -> 2x2 cover takes the middle columns (one of each)
        let mut px = vec![];
        for _ in 0..2 { px.extend_from_slice(&[255, 0, 0, 255, 255, 0, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255]); }
        let img = decode(&png_bytes(4, 2, &px), 2, 2, Fit::Cover).unwrap();
        assert_eq!((img.w, img.h), (2, 2));
        assert_eq!((img.px[0], img.px[1]), (0xffff0000, 0xff00ff00));
    }

    #[test]
    fn cache_wants_once_and_evicts_lru_over_budget() {
        let c = Images::new(3 * (4 * 100 + 64), 100);
        assert!(c.get("u1", 10, 10, Fit::Cover).is_none());
        assert!(c.get("u1", 10, 10, Fit::Cover).is_none());
        assert_eq!(c.take_wants().len(), 1, "one fetch per key while pending");
        let img = || Some(Img { w: 10, h: 10, px: vec![0xff000000; 100] });
        c.insert(&key("u1", 10, 10, Fit::Cover), img());
        c.insert(&key("u2", 10, 10, Fit::Cover), img());
        c.insert(&key("u3", 10, 10, Fit::Cover), img());
        assert!(c.get("u1", 10, 10, Fit::Cover).is_some()); // u1 now most recent
        c.insert(&key("u4", 10, 10, Fit::Cover), img());
        assert_eq!(c.len(), 3);
        assert!(c.peek("u2", 10, 10, Fit::Cover).is_none(), "least recently drawn evicted");
        assert!(c.peek("u1", 10, 10, Fit::Cover).is_some());
        assert!(c.used_bytes() <= c.budget);
        c.insert(&key("bad", 5, 5, Fit::Cover), None);
        assert!(c.get("bad", 5, 5, Fit::Cover).is_none());
        assert!(c.take_wants().is_empty(), "failed image not refetched within 60 s");
    }
}

#[cfg(test)]
mod file_tests {
    #[test]
    #[ignore]
    fn decode_files_from_env() {
        for p in std::env::var("DECODE_FILES").unwrap_or_default().split(',').filter(|s| !s.is_empty()) {
            let b = std::fs::read(p).unwrap();
            let r = super::decode(&b, 349, 196, super::Fit::Cover);
            println!("{p}: {:?}", r.map(|i| (i.w, i.h)));
        }
    }
}
