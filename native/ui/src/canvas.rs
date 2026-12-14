//! Software RGBA canvas (0xAARRGGBB, straight alpha). The TV uploads it to one SDL texture
//! (SDL_PIXELFORMAT_ARGB8888); transparent pixels let the NDL video plane show through.

pub type Argb = u32;

pub const fn rgb(r: u8, g: u8, b: u8) -> Argb { 0xff00_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32 }
pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Argb { (a as u32) << 24 | (r as u32) << 16 | (g as u32) << 8 | b as u32 }
pub fn with_alpha(c: Argb, a: u8) -> Argb { (c & 0x00ff_ffff) | ((a as u32) << 24) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect { pub x: i32, pub y: i32, pub w: i32, pub h: i32 }
impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Rect { Rect { x, y, w, h } }
    pub fn inset(&self, d: i32) -> Rect { Rect::new(self.x + d, self.y + d, self.w - 2 * d, self.h - 2 * d) }
    pub fn right(&self) -> i32 { self.x + self.w }
    pub fn bottom(&self) -> i32 { self.y + self.h }
}

pub struct Canvas { pub w: i32, pub h: i32, pub px: Vec<Argb>, clip: Rect }

impl Canvas {
    pub fn new(w: i32, h: i32) -> Canvas { Canvas { w, h, px: vec![0; (w * h) as usize], clip: Rect::new(0, 0, w, h) } }
    pub fn clear(&mut self, c: Argb) { self.px.fill(c); }
    pub fn set_clip(&mut self, r: Option<Rect>) {
        let full = Rect::new(0, 0, self.w, self.h);
        self.clip = match r {
            None => full,
            Some(r) => {
                let x0 = r.x.max(0); let y0 = r.y.max(0);
                let x1 = r.right().min(self.w); let y1 = r.bottom().min(self.h);
                Rect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
            }
        };
    }

    /// Source-over with coverage (0..=255), straight alpha on both sides.
    #[inline]
    pub fn blend(&mut self, x: i32, y: i32, c: Argb, cov: u32) {
        if x < self.clip.x || y < self.clip.y || x >= self.clip.right() || y >= self.clip.bottom() { return; }
        let i = (y * self.w + x) as usize;
        let sa = ((c >> 24) * cov + 127) / 255;
        if sa == 0 { return; }
        if sa >= 255 { self.px[i] = c | 0xff00_0000; return; }
        let d = self.px[i];
        let da = d >> 24;
        let inv = 255 - sa;
        if da == 255 {
            // opaque destination: the common case, no alpha division
            self.px[i] = blend_opaque(c, d, sa, inv);
            return;
        }
        let oa = sa + (da * inv + 127) / 255;
        if oa == 0 { self.px[i] = 0; return; }
        self.px[i] = blend_px(c, d, sa);
    }

    pub fn fill_rect(&mut self, r: Rect, c: Argb) {
        let x0 = r.x.max(self.clip.x); let y0 = r.y.max(self.clip.y);
        let x1 = r.right().min(self.clip.right()); let y1 = r.bottom().min(self.clip.bottom());
        if x0 >= x1 || y0 >= y1 { return; }
        if c >> 24 == 255 {
            for y in y0..y1 { let o = (y * self.w) as usize; self.px[o + x0 as usize..o + x1 as usize].fill(c); }
        } else if c >> 24 == 0 {
        } else {
            // translucent fill: per-pixel source-over, with the opaque-destination fast path inline
            let sa = c >> 24;
            let inv = 255 - sa;
            for y in y0..y1 {
                let o = (y * self.w) as usize;
                for p in &mut self.px[o + x0 as usize..o + x1 as usize] {
                    let d = *p;
                    if d >> 24 == 255 { *p = blend_opaque(c, d, sa, inv); } else { *p = blend_px(c, d, sa); }
                }
            }
        }
    }

    /// Overwrite (no blending): used to punch transparent holes for the video plane.
    pub fn set_rect(&mut self, r: Rect, c: Argb) {
        let x0 = r.x.max(self.clip.x); let y0 = r.y.max(self.clip.y);
        let x1 = r.right().min(self.clip.right()); let y1 = r.bottom().min(self.clip.bottom());
        for y in y0..y1.max(y0) { let o = (y * self.w) as usize; self.px[o + x0 as usize..o + x1.max(x0) as usize].fill(c); }
    }

    fn corner_cov(px: f32, py: f32, cx: f32, cy: f32, rad: f32) -> f32 {
        let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
        (rad - d + 0.5).clamp(0.0, 1.0)
    }

    /// Coverage of pixel (x, y) inside a rounded rect, anti-aliased on the corners.
    fn rr_cov(r: &Rect, rad: f32, x: i32, y: i32) -> f32 {
        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
        let (l, t, rr, b) = (r.x as f32, r.y as f32, r.right() as f32, r.bottom() as f32);
        if px < l || py < t || px > rr || py > b { return 0.0; }
        let cx = if px < l + rad { Some(l + rad) } else if px > rr - rad { Some(rr - rad) } else { None };
        let cy = if py < t + rad { Some(t + rad) } else if py > b - rad { Some(b - rad) } else { None };
        match (cx, cy) { (Some(cx), Some(cy)) => Self::corner_cov(px, py, cx, cy, rad), _ => 1.0 }
    }

    pub fn fill_round(&mut self, r: Rect, rad: i32, c: Argb) {
        if rad <= 0 { return self.fill_rect(r, c); }
        let rad = rad.min(r.w / 2).min(r.h / 2);
        // body without corners as plain rects (fast path), corners per pixel
        self.fill_rect(Rect::new(r.x + rad, r.y, r.w - 2 * rad, r.h), c);
        self.fill_rect(Rect::new(r.x, r.y + rad, rad, r.h - 2 * rad), c);
        self.fill_rect(Rect::new(r.right() - rad, r.y + rad, rad, r.h - 2 * rad), c);
        let radf = rad as f32;
        for (x0, y0) in [(r.x, r.y), (r.right() - rad, r.y), (r.x, r.bottom() - rad), (r.right() - rad, r.bottom() - rad)] {
            for y in y0..y0 + rad { for x in x0..x0 + rad {
                let cov = Self::rr_cov(&r, radf, x, y);
                if cov > 0.0 { self.blend(x, y, c, (cov * 255.0) as u32); }
            } }
        }
    }

    /// Rounded outline of thickness t drawn inside r.
    pub fn stroke_round(&mut self, r: Rect, rad: i32, t: i32, c: Argb) {
        let inner = r.inset(t);
        let (radf, irad) = (rad as f32, (rad - t).max(0) as f32);
        for y in r.y..r.bottom() {
            let edge_row = y < r.y + rad.max(t) || y >= r.bottom() - rad.max(t);
            if edge_row {
                for x in r.x..r.right() {
                    let cov = Self::rr_cov(&r, radf, x, y) - Self::rr_cov(&inner, irad, x, y);
                    if cov > 0.0 { self.blend(x, y, c, (cov * 255.0) as u32); }
                }
            } else {
                for x in (r.x..r.x + t).chain(r.right() - t..r.right()) { self.blend(x, y, c, 255); }
            }
        }
    }

    pub fn fill_circle(&mut self, cx: i32, cy: i32, rad: i32, c: Argb) {
        self.fill_round(Rect::new(cx - rad, cy - rad, rad * 2, rad * 2), rad, c);
    }

    /// Vertical gradient (used for the player OSD scrim).
    pub fn fill_vgrad(&mut self, r: Rect, top: Argb, bottom: Argb) {
        for y in r.y..r.bottom() {
            let t = (y - r.y) as f32 / (r.h.max(1) as f32);
            let lerp = |a: u32, b: u32| (a as f32 + (b as f32 - a as f32) * t) as u32;
            let c = lerp(top >> 24, bottom >> 24) << 24 | lerp((top >> 16) & 255, (bottom >> 16) & 255) << 16 | lerp((top >> 8) & 255, (bottom >> 8) & 255) << 8 | lerp(top & 255, bottom & 255);
            for x in r.x..r.right() { self.blend(x, y, c, 255); }
        }
    }

    /// Alpha mask (glyph bitmap) tinted with c.
    pub fn mask(&mut self, x: i32, y: i32, w: i32, h: i32, m: &[u8], c: Argb) {
        for j in 0..h { for i in 0..w {
            let cov = m[(j * w + i) as usize] as u32;
            if cov > 0 { self.blend(x + i, y + j, c, cov); }
        } }
    }


    /// Draw an image at (x, y), clipped, source-over; rad > 0 rounds the corners (rad >= w/2 gives a circle).
    pub fn blit(&mut self, x: i32, y: i32, img: &crate::images::Img, rad: i32) {
        let r = Rect::new(x, y, img.w, img.h);
        let rad = rad.min(img.w / 2).min(img.h / 2);
        let x0 = x.max(self.clip.x); let y0 = y.max(self.clip.y);
        let x1 = r.right().min(self.clip.right()); let y1 = r.bottom().min(self.clip.bottom());
        let radf = rad as f32;
        for yy in y0..y1.max(y0) {
            let corner_row = rad > 0 && (yy < y + rad || yy >= r.bottom() - rad);
            let srow = ((yy - y) * img.w) as usize;
            let drow = (yy * self.w) as usize;
            for xx in x0..x1.max(x0) {
                let s = img.px[srow + (xx - x) as usize];
                let mut a = s >> 24;
                if a == 0 { continue; }
                if corner_row && (xx < x + rad || xx >= r.right() - rad) {
                    let cov = Self::rr_cov(&r, radf, xx, yy);
                    a = (a as f32 * cov) as u32;
                    if a == 0 { continue; }
                }
                let i = drow + xx as usize;
                if a >= 255 { self.px[i] = s; continue; }
                let d = self.px[i];
                let c = (s & 0x00ff_ffff) | (a << 24);
                self.px[i] = if d >> 24 == 255 { blend_opaque(c, d, a, 255 - a) } else { blend_px(c, d, a) };
            }
        }
    }

    /// Filled polygon (even-odd), 4x4 supersampled. For small cached icons, not per-frame drawing.
    pub fn fill_poly(&mut self, pts: &[(f32, f32)], c: Argb) {
        if pts.len() < 3 { return; }
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for (x, y) in pts { x0 = x0.min(*x); y0 = y0.min(*y); x1 = x1.max(*x); y1 = y1.max(*y); }
        let inside = |px: f32, py: f32| {
            let mut ins = false;
            let mut j = pts.len() - 1;
            for i in 0..pts.len() {
                let (xi, yi) = pts[i]; let (xj, yj) = pts[j];
                if (yi > py) != (yj > py) && px < (xj - xi) * (py - yi) / (yj - yi) + xi { ins = !ins; }
                j = i;
            }
            ins
        };
        for y in (y0.floor() as i32)..(y1.ceil() as i32) {
            for x in (x0.floor() as i32)..(x1.ceil() as i32) {
                let mut n = 0;
                for sy in 0..4 { for sx in 0..4 { if inside(x as f32 + (sx as f32 + 0.5) / 4.0, y as f32 + (sy as f32 + 0.5) / 4.0) { n += 1; } } }
                if n > 0 { self.blend(x, y, c, n * 255 / 16); }
            }
        }
    }

    /// Thick polyline as quads plus round-ish joints.
    pub fn stroke_poly(&mut self, pts: &[(f32, f32)], width: f32, c: Argb) {
        let h = width / 2.0;
        for w in pts.windows(2) {
            let ((ax, ay), (bx, by)) = (w[0], w[1]);
            let (dx, dy) = (bx - ax, by - ay);
            let len = (dx * dx + dy * dy).sqrt().max(0.001);
            let (nx, ny) = (-dy / len * h, dx / len * h);
            self.fill_poly(&[(ax + nx, ay + ny), (bx + nx, by + ny), (bx - nx, by - ny), (ax - nx, ay - ny)], c);
        }
        for (i, (x, y)) in pts.iter().enumerate() {
            if i > 0 && i + 1 < pts.len() {
                let o: Vec<(f32, f32)> = (0..8).map(|k| { let a = k as f32 * std::f32::consts::PI / 4.0; (x + a.cos() * h, y + a.sin() * h) }).collect();
                self.fill_poly(&o, c);
            }
        }
    }

    /// RGBA bytes (for PNG).
    pub fn rgba_bytes(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(self.px.len() * 4);
        for p in &self.px { v.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8, (p >> 24) as u8]); }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn blend_over_transparent_keeps_colour() {
        let mut c = Canvas::new(2, 1);
        c.blend(0, 0, rgba(255, 0, 0, 128), 255);
        let p = c.px[0];
        assert_eq!(p >> 24, 128);
        assert_eq!((p >> 16) & 255, 255);
    }
    #[test]
    fn opaque_fill_and_clip() {
        let mut c = Canvas::new(10, 10);
        c.set_clip(Some(Rect::new(2, 2, 3, 3)));
        c.fill_rect(Rect::new(0, 0, 10, 10), rgb(1, 2, 3));
        c.set_clip(None);
        assert_eq!(c.px.iter().filter(|p| **p != 0).count(), 9);
    }
    #[test]
    fn round_rect_corners_are_soft() {
        let mut c = Canvas::new(40, 40);
        c.fill_round(Rect::new(0, 0, 40, 40), 12, rgb(255, 255, 255));
        assert_eq!(c.px[0] >> 24, 0);
        assert_eq!(c.px[20 * 40 + 20] >> 24, 255);
        let edge = c.px[(3 * 40 + 3) as usize] >> 24;
        assert!(edge < 255);
    }
}

#[inline(always)]
fn div255(x: u32) -> u32 { let t = x + 128; (t + (t >> 8)) >> 8 }

/// Source colour c with alpha sa over an opaque destination d.
#[inline(always)]
fn blend_opaque(c: u32, d: u32, sa: u32, inv: u32) -> u32 {
    let ch = |s: u32, dd: u32| div255(s * sa + dd * inv);
    0xff00_0000 | ch((c >> 16) & 255, (d >> 16) & 255) << 16 | ch((c >> 8) & 255, (d >> 8) & 255) << 8 | ch(c & 255, d & 255)
}

/// General source-over of colour c (alpha sa) onto d (any alpha), straight alpha.
fn blend_px(c: u32, d: u32, sa: u32) -> u32 {
    let da = d >> 24;
    let inv = 255 - sa;
    let oa = sa + (da * inv + 127) / 255;
    if oa == 0 { return 0; }
    let ch = |s: u32, dd: u32| ((s * sa * 255 + dd * da * inv) / (oa * 255)).min(255);
    oa << 24 | ch((c >> 16) & 255, (d >> 16) & 255) << 16 | ch((c >> 8) & 255, (d >> 8) & 255) << 8 | ch(c & 255, d & 255)
}
