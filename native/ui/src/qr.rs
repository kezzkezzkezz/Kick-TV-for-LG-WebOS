//! QR codes for the sign-in screen: the phone scans the TV's companion page address.
use qrcodegen::{QrCode, QrCodeEcc};

/// A QR code as a square module grid (true = dark), without the quiet zone.
pub struct Qr { pub size: usize, dark: Vec<bool> }

impl Qr {
    /// None when the text does not fit (about 2 KB at this error-correction level).
    pub fn new(text: &str) -> Option<Qr> {
        let q = QrCode::encode_text(text, QrCodeEcc::Medium).ok()?;
        let size = q.size() as usize;
        let mut dark = Vec::with_capacity(size * size);
        for y in 0..size { for x in 0..size { dark.push(q.get_module(x as i32, y as i32)); } }
        Some(Qr { size, dark })
    }
    pub fn get(&self, x: usize, y: usize) -> bool { x < self.size && y < self.size && self.dark[y * self.size + x] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_encodes_to_a_square_with_finder_patterns() {
        let q = Qr::new("http://10.1.1.252:8787").unwrap();
        assert!(q.size >= 25 && q.size <= 41, "size {}", q.size);
        // the three 7x7 finder patterns: dark outer ring, light inner ring, dark 3x3 centre
        for (ox, oy) in [(0, 0), (q.size - 7, 0), (0, q.size - 7)] {
            assert!(q.get(ox, oy) && q.get(ox + 6, oy + 6) && q.get(ox + 3, oy + 3));
            assert!(!q.get(ox + 1, oy + 1) && !q.get(ox + 5, oy + 3));
        }
        assert!(!q.get(q.size, 0));
    }
    #[test]
    fn too_long_text_is_refused() { assert!(Qr::new(&"x".repeat(5000)).is_none()); }
}
