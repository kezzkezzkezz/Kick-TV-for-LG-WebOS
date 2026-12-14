//! Minimal H.264 SPS parser: the coded picture size (after cropping) of a keyframe, so the player can
//! reload the hardware decoder when the stream changes resolution (Kick/IVS adaptive or encoder restarts).

struct Bits<'a> { b: &'a [u8], pos: usize }
impl<'a> Bits<'a> {
    fn u1(&mut self) -> Option<u32> {
        let byte = *self.b.get(self.pos / 8)?;
        let v = (byte >> (7 - self.pos % 8)) & 1;
        self.pos += 1;
        Some(v as u32)
    }
    fn u(&mut self, n: u32) -> Option<u32> { let mut v = 0; for _ in 0..n { v = v << 1 | self.u1()?; } Some(v) }
    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.u1()? == 0 { zeros += 1; if zeros > 31 { return None; } }
        Some(((1u64 << zeros) - 1 + self.u(zeros)? as u64) as u32)
    }
    fn se(&mut self) -> Option<i32> { let k = self.ue()? as i64; Some(if k % 2 == 1 { ((k + 1) / 2) as i32 } else { -(k / 2) as i32 }) }
}

/// Strip emulation-prevention bytes (00 00 03 -> 00 00).
fn unescape(n: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(n.len());
    let mut zeros = 0;
    for &x in n {
        if zeros >= 2 && x == 3 { zeros = 0; continue; }
        if x == 0 { zeros += 1 } else { zeros = 0 }
        out.push(x);
    }
    out
}

/// Find the first SPS NAL (type 7) in an Annex-B access unit and return its payload (after the NAL header).
pub fn find_sps(au: &[u8]) -> Option<&[u8]> {
    let mut i = 0;
    while i + 3 < au.len() {
        if au[i] == 0 && au[i + 1] == 0 && au[i + 2] == 1 {
            let start = i + 3;
            if au[start] & 0x1f == 7 {
                let mut j = start + 1;
                while j + 2 < au.len() && !(au[j] == 0 && au[j + 1] == 0 && (au[j + 2] == 1 || au[j + 2] == 0)) { j += 1; }
                let end = if j + 2 < au.len() { j } else { au.len() };
                return Some(&au[start + 1..end]);
            }
            i = start;
        } else { i += 1; }
    }
    None
}

fn skip_scaling_list(r: &mut Bits, n: usize) -> Option<()> {
    let (mut last, mut next) = (8i32, 8i32);
    for _ in 0..n {
        if next != 0 { next = (last + r.se()? + 256) % 256; }
        if next != 0 { last = next; }
    }
    Some(())
}

/// Picture size in pixels from an SPS payload (without the NAL header byte).
pub fn parse_sps(payload: &[u8]) -> Option<(i32, i32)> {
    let rbsp = unescape(payload);
    let r = &mut Bits { b: &rbsp, pos: 0 };
    let profile = r.u(8)?;
    r.u(16)?; // constraint flags + level
    r.ue()?; // sps id
    let mut chroma = 1;
    if matches!(profile, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135) {
        chroma = r.ue()?;
        if chroma == 3 { r.u1()?; }
        r.ue()?; r.ue()?; r.u1()?;
        if r.u1()? == 1 {
            for i in 0..(if chroma != 3 { 8 } else { 12 }) { if r.u1()? == 1 { skip_scaling_list(r, if i < 6 { 16 } else { 64 })?; } }
        }
    }
    r.ue()?; // log2_max_frame_num
    match r.ue()? {
        0 => { r.ue()?; }
        1 => { r.u1()?; r.se()?; r.se()?; for _ in 0..r.ue()? { r.se()?; } }
        _ => {}
    }
    r.ue()?; r.u1()?; // max refs, gaps
    let w_mbs = r.ue()? as i32 + 1;
    let h_map = r.ue()? as i32 + 1;
    let fmo = r.u1()? as i32;
    if fmo == 0 { r.u1()?; }
    r.u1()?; // direct_8x8
    let (mut w, mut h) = (w_mbs * 16, (2 - fmo) * h_map * 16);
    if r.u1()? == 1 {
        let (l, rr, t, b) = (r.ue()? as i32, r.ue()? as i32, r.ue()? as i32, r.ue()? as i32);
        let (cx, cy) = if chroma == 0 { (1, 2 - fmo) } else { (if chroma == 3 { 1 } else { 2 }, (if chroma == 1 { 2 } else { 1 }) * (2 - fmo)) };
        w -= (l + rr) * cx;
        h -= (t + b) * cy;
    }
    if w <= 0 || h <= 0 || w > 8192 || h > 8192 { return None; }
    Some((w, h))
}

/// Picture size of an access unit that carries an SPS.
pub fn sps_dims(au: &[u8]) -> Option<(i32, i32)> { parse_sps(find_sps(au)?) }

#[cfg(test)]
mod tests {
    use super::*;
    struct W { bits: Vec<u8> }
    impl W {
        fn u(&mut self, v: u32, n: u32) { for i in (0..n).rev() { self.bits.push(((v >> i) & 1) as u8); } }
        fn ue(&mut self, v: u32) { let x = v + 1; let n = 32 - x.leading_zeros(); self.u(0, n - 1); self.u(x, n); }
        fn bytes(mut self) -> Vec<u8> {
            self.bits.push(1);
            while self.bits.len() % 8 != 0 { self.bits.push(0); }
            let raw: Vec<u8> = self.bits.chunks(8).map(|c| c.iter().fold(0u8, |a, b| a << 1 | b)).collect();
            // add emulation prevention like an encoder would
            let mut out = vec![]; let mut z = 0;
            for b in raw { if z >= 2 && b <= 3 { out.push(3); z = 0; } if b == 0 { z += 1 } else { z = 0 } out.push(b); }
            out
        }
    }
    fn sps(profile: u32, w_mbs: u32, h_mbs: u32, crop_b: u32) -> Vec<u8> {
        let mut w = W { bits: vec![] };
        w.u(profile, 8); w.u(0, 8); w.u(40, 8); w.ue(0);
        if profile == 100 { w.ue(1); w.ue(0); w.ue(0); w.u(0, 1); w.u(0, 1); }
        w.ue(0); w.ue(0); w.ue(2); w.ue(1); w.u(0, 1);
        w.ue(w_mbs - 1); w.ue(h_mbs - 1); w.u(1, 1); w.u(1, 1);
        if crop_b > 0 { w.u(1, 1); w.ue(0); w.ue(0); w.ue(0); w.ue(crop_b); } else { w.u(0, 1); }
        w.u(0, 1); // no VUI
        w.bytes()
    }
    fn au(sps: &[u8]) -> Vec<u8> {
        let mut v = vec![0, 0, 0, 1, 0x09, 0xf0, 0, 0, 0, 1, 0x67];
        v.extend_from_slice(sps);
        v.extend_from_slice(&[0, 0, 0, 1, 0x68, 0xce, 0x38, 0x80, 0, 0, 1, 0x65, 0x88, 0x84]);
        v
    }
    #[test]
    fn high_1080p_cropped() { assert_eq!(sps_dims(&au(&sps(100, 120, 68, 4))), Some((1920, 1080))); }
    #[test]
    fn baseline_720p() { assert_eq!(sps_dims(&au(&sps(66, 80, 45, 0))), Some((1280, 720))); }
    #[test]
    fn high_480p() { assert_eq!(sps_dims(&au(&sps(100, 53, 30, 0))), Some((848, 480))); }
    #[test]
    fn no_sps() { assert_eq!(sps_dims(&[0, 0, 1, 0x41, 1, 2, 3]), None); }
    #[test]
    fn sample_segment_keyframe() {
        // testdata/seg.ts is a captured Kick segment (not committed); skip when absent
        let Ok(seg) = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../testdata/seg.ts")) else { return };
        let mut d = crate::ts::Demux::default();
        let mut out = vec![];
        d.push(&seg, &mut out); d.flush(&mut out);
        let dims = out.iter().find_map(|e| if let crate::ts::Es::Video { key: true, data, .. } = e { sps_dims(data) } else { None });
        eprintln!("sample segment keyframe dims: {dims:?}");
        assert!(dims.is_some());
    }
}
