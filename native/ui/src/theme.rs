//! Kick TV look: matches the web app (dark surfaces, Kick green focus and accents).
use crate::canvas::{rgb, rgba, Argb};

pub const W: i32 = 1920;
pub const H: i32 = 1080;
pub const BG: Argb = rgb(0x0b, 0x0e, 0x0f);
pub const SIDEBAR: Argb = rgb(0x07, 0x09, 0x0a);
pub const SIDEBAR_RULE: Argb = rgb(0x1c, 0x20, 0x23);
pub const CARD: Argb = rgb(0x18, 0x1b, 0x1f);
pub const CARD_HI: Argb = rgb(0x22, 0x26, 0x2b);
pub const TEXT: Argb = rgb(0xff, 0xff, 0xff);
pub const TEXT2: Argb = rgb(0xa8, 0xae, 0xb4);
pub const TEXT3: Argb = rgb(0x6c, 0x73, 0x7a);
pub const GREEN: Argb = rgb(0x53, 0xfc, 0x18);
pub const GREEN_INK: Argb = rgb(0x0b, 0x0e, 0x0f);
pub const LIVE: Argb = rgb(0xeb, 0x04, 0x00);
pub const SCRIM: Argb = rgba(0, 0, 0, 0xb8);
pub const FOCUS_T: i32 = 4;
pub const RADIUS: i32 = 14;
pub const SIDEBAR_W: i32 = 300;
pub const PAD: i32 = 64;
pub const CONTENT_X: i32 = SIDEBAR_W + PAD;
pub const CONTENT_W: i32 = W - CONTENT_X - PAD;

/// Placeholder thumbnail colours (deterministic per slug) until N2 brings real thumbnails.
pub fn tint(seed: &str) -> Argb {
    let h = seed.bytes().fold(2166136261u32, |a, b| (a ^ b as u32).wrapping_mul(16777619));
    const T: [(u8, u8, u8); 8] = [(0x1f, 0x3a, 0x4d), (0x3d, 0x24, 0x4a), (0x2a, 0x40, 0x2e), (0x4a, 0x33, 0x1f), (0x23, 0x2f, 0x52), (0x4d, 0x22, 0x2c), (0x1d, 0x45, 0x45), (0x3f, 0x3f, 0x24)];
    let (r, g, b) = T[(h % 8) as usize];
    rgb(r, g, b)
}
