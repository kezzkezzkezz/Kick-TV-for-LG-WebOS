//! Text: LG system fonts rasterised with ab_glyph (outlines are read per glyph on demand, so loading a 2.8 MB face is instant; fontdue parsed every glyph up front, 5 s per face on the TV), glyphs cached per (face, char, size).
//! Fallback: DroidSansFallback for CJK and other scripts the Latin face lacks (loaded on first miss).
//! Characters no face has (most emoji) are drawn as a thin box, like the TV's own SDL_ttf.
use crate::canvas::{Argb, Canvas, Rect};
use ab_glyph::{point, Font as _, FontVec, GlyphId, PxScale, ScaleFont};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Weight { Regular = 0, SemiBold = 1, Bold = 2 }

const FACE_FILES: [&str; 3] = ["LG_Smart_UI-Regular.ttf", "LG_Smart_UI-SemiBold.ttf", "LG_Smart_UI-Bold.ttf"];
const FALLBACK_FILE: &str = "DroidSansFallback.ttf";
const FALLBACK: usize = 3;

pub struct Fonts {
    dir: PathBuf,
    faces: Vec<Option<FontVec>>,
    fallback_tried: bool,
    cache: HashMap<(usize, char, u16), (Metrics, Vec<u8>)>,
}

/// Rasterised glyph geometry (pixels, y down from the baseline).
#[derive(Clone, Copy)]
pub struct Metrics { width: usize, height: usize, xmin: i32, top: i32, advance_width: f32 }

/// Font folders to try: $KICK_FONTS, then the TV's /usr/share/fonts.
pub fn font_dirs() -> Vec<PathBuf> {
    let mut v = vec![];
    if let Ok(d) = std::env::var("KICK_FONTS") { v.push(PathBuf::from(d)); }
    v.push(PathBuf::from("/usr/share/fonts"));
    v
}

fn load(path: &Path) -> Option<FontVec> {
    let bytes = std::fs::read(path).ok()?;
    FontVec::try_from_vec(bytes).ok()
}

/// ab_glyph's PxScale is ascent+descent tall; the UI sizes are em sizes (as in CSS and SDL_ttf).
fn em_scale(f: &FontVec, size: u16) -> PxScale { match f.units_per_em() { Some(u) if u > 0.0 => PxScale::from(size as f32 * f.height_unscaled() / u), _ => PxScale::from(size as f32) } }

fn has(f: &FontVec, ch: char) -> bool { f.glyph_id(ch) != GlyphId(0) }

fn rasterize(f: &FontVec, ch: char, size: u16) -> (Metrics, Vec<u8>) {
    let sc = em_scale(f, size);
    let id = f.glyph_id(ch);
    let advance_width = f.as_scaled(sc).h_advance(id);
    let g = id.with_scale_and_position(sc, point(0.0, 0.0));
    match f.outline_glyph(g) {
        Some(o) => {
            let b = o.px_bounds();
            let (w, h) = ((b.max.x - b.min.x).ceil() as usize, (b.max.y - b.min.y).ceil() as usize);
            let mut bmp = vec![0u8; w * h];
            o.draw(|x, y, c| { let i = y as usize * w + x as usize; if (x as usize) < w && (y as usize) < h { bmp[i] = (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8; } });
            (Metrics { width: w, height: h, xmin: b.min.x.floor() as i32, top: b.min.y.floor() as i32, advance_width }, bmp)
        }
        None => (Metrics { width: 0, height: 0, xmin: 0, top: 0, advance_width }, vec![]),
    }
}

impl Fonts {
    pub fn load_default() -> Result<Fonts, String> {
        for d in font_dirs() {
            if d.join(FACE_FILES[0]).exists() { return Fonts::load_from(&d); }
        }
        Err("LG_Smart_UI fonts not found (set KICK_FONTS)".into())
    }
    pub fn load_from(dir: &Path) -> Result<Fonts, String> {
        let mut faces: Vec<Option<FontVec>> = FACE_FILES.iter().map(|f| load(&dir.join(f))).collect();
        if faces[0].is_none() { return Err(format!("cannot load {}", dir.join(FACE_FILES[0]).display())); }
        faces.push(None);
        Ok(Fonts { dir: dir.to_path_buf(), faces, fallback_tried: false, cache: HashMap::new() })
    }

    fn face_for(&mut self, w: Weight, ch: char) -> Option<usize> {
        let mut i = w as usize;
        if self.faces[i].is_none() { i = 0; }
        if self.faces[i].as_ref().map(|f| has(f, ch)).unwrap_or(false) || ch == ' ' { return Some(i); }
        if !self.fallback_tried {
            self.fallback_tried = true;
            self.faces[FALLBACK] = load(&self.dir.join(FALLBACK_FILE));
        }
        if self.faces[FALLBACK].as_ref().map(|f| has(f, ch)).unwrap_or(false) { return Some(FALLBACK); }
        None
    }

    fn glyph(&mut self, face: usize, ch: char, size: u16) -> &(Metrics, Vec<u8>) {
        let faces = &self.faces;
        self.cache.entry((face, ch, size)).or_insert_with(|| rasterize(faces[face].as_ref().unwrap(), ch, size))
    }

    pub fn ascent(&self, size: u16) -> i32 {
        self.faces[0].as_ref().map(|f| f.as_scaled(em_scale(f, size)).ascent().round() as i32).unwrap_or(size as i32)
    }
    /// Line height used for layout.
    pub fn line_h(&self, size: u16) -> i32 { (size as f32 * 1.25).round() as i32 }

    fn advance(&mut self, w: Weight, ch: char, size: u16) -> f32 {
        if skip_char(ch) { return 0.0; }
        match self.face_for(w, ch) {
            Some(f) => self.glyph(f, ch, size).0.advance_width,
            None => size as f32 * 0.6,
        }
    }

    pub fn measure(&mut self, s: &str, w: Weight, size: u16) -> i32 {
        s.chars().map(|c| self.advance(w, c, size)).sum::<f32>().ceil() as i32
    }

    /// Draw s with its line box top at y. Returns the advance width.
    pub fn draw(&mut self, cv: &mut Canvas, x: i32, y: i32, s: &str, w: Weight, size: u16, c: Argb) -> i32 {
        let base = y + self.ascent(size) + (self.line_h(size) - size as i32) / 2;
        let mut pen = x as f32;
        for ch in s.chars() {
            if skip_char(ch) { continue; }
            match self.face_for(w, ch) {
                Some(f) => {
                    let g = self.glyph(f, ch, size);
                    let m = g.0;
                    if m.width > 0 {
                        let gx = (pen + m.xmin as f32).round() as i32;
                        let gy = base + m.top;
                        cv.mask(gx, gy, m.width as i32, m.height as i32, &g.1, c);
                    }
                    pen += m.advance_width;
                }
                None => {
                    let bw = (size as f32 * 0.5) as i32;
                    let bh = (size as f32 * 0.7) as i32;
                    let r = Rect::new(pen as i32 + 2, base - bh, bw, bh);
                    cv.fill_rect(Rect::new(r.x, r.y, r.w, 2), c);
                    cv.fill_rect(Rect::new(r.x, r.bottom() - 2, r.w, 2), c);
                    cv.fill_rect(Rect::new(r.x, r.y, 2, r.h), c);
                    cv.fill_rect(Rect::new(r.right() - 2, r.y, 2, r.h), c);
                    pen += size as f32 * 0.6;
                }
            }
        }
        (pen - x as f32).ceil() as i32
    }

    /// Truncate with an ellipsis to fit max_w.
    pub fn fit(&mut self, s: &str, w: Weight, size: u16, max_w: i32) -> String {
        if self.measure(s, w, size) <= max_w { return s.to_string(); }
        let ell = self.measure("…", w, size);
        let mut out = String::new();
        let mut width = 0f32;
        for ch in s.chars() {
            let a = self.advance(w, ch, size);
            if width + a + ell as f32 > max_w as f32 { break; }
            width += a;
            out.push(ch);
        }
        format!("{}…", out.trim_end())
    }

    pub fn draw_fit(&mut self, cv: &mut Canvas, x: i32, y: i32, s: &str, w: Weight, size: u16, max_w: i32, c: Argb) -> i32 {
        let t = self.fit(s, w, size, max_w);
        self.draw(cv, x, y, &t, w, size, c)
    }

    /// Greedy word wrap into at most max_lines, ellipsising the last line.
    pub fn wrap(&mut self, s: &str, w: Weight, size: u16, max_w: i32, max_lines: usize) -> Vec<String> {
        let mut lines: Vec<String> = vec![];
        let mut cur = String::new();
        let words: Vec<&str> = s.split_whitespace().collect();
        let mut i = 0;
        while i < words.len() {
            let cand = if cur.is_empty() { words[i].to_string() } else { format!("{cur} {}", words[i]) };
            if self.measure(&cand, w, size) <= max_w || cur.is_empty() {
                cur = cand;
                i += 1;
            } else {
                lines.push(std::mem::take(&mut cur));
                if lines.len() == max_lines { break; }
            }
        }
        if !cur.is_empty() && lines.len() < max_lines { lines.push(cur); }
        if i < words.len() || lines.last().map(|l| self.measure(l, w, size) > max_w).unwrap_or(false) {
            if let Some(last) = lines.last_mut() {
                let rest = if i < words.len() { format!("{last} {}", words[i..].join(" ")) } else { last.clone() };
                *last = self.fit(&rest, w, size, max_w);
                if !last.ends_with('…') { last.push('…'); }
            }
        }
        lines
    }

    pub fn cached_glyphs(&self) -> usize { self.cache.len() }
}

/// Emoji, flags, joiners and variation selectors: the TV has no colour emoji font, so these are
/// dropped instead of drawn as tofu boxes (Kick titles use them heavily).
pub fn skip_char(ch: char) -> bool {
    let u = ch as u32;
    matches!(u, 0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0xFE00..=0xFE0F | 0x200D | 0x20E3 | 0xE0020..=0xE007F | 0x2B50 | 0x2B55 | 0x2300..=0x23FF)
}

#[cfg(test)]
mod skip_tests {
    #[test]
    fn emoji_skipped_text_kept() {
        assert!(super::skip_char('🇯'));
        assert!(super::skip_char('🎧'));
        assert!(super::skip_char('️'));
        assert!(!super::skip_char('a'));
        assert!(!super::skip_char('日'));
    }
}
