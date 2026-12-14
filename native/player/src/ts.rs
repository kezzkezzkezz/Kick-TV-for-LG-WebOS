//! Incremental MPEG-TS demuxer for Kick (Amazon IVS) HLS segments: H.264 (0x1b) and ADTS AAC (0x0f).
use std::collections::HashMap;

#[derive(Debug)]
pub enum Es {
    /// One H.264 access unit (Annex B). pts is in 90 kHz units, unwrapped (no 33-bit wrap).
    Video { pts: i64, key: bool, data: Vec<u8> },
    /// One PES of ADTS AAC (may hold several ADTS frames). pts is 90 kHz, unwrapped.
    Audio { pts: i64, data: Vec<u8> },
}

#[derive(Default)]
struct Unwrap { last: Option<i64>, off: i64 }
impl Unwrap {
    fn fix(&mut self, raw: i64) -> i64 {
        const WRAP: i64 = 1 << 33;
        if let Some(l) = self.last {
            let d = raw - l;
            if d < -WRAP / 2 { self.off += WRAP; } else if d > WRAP / 2 { self.off -= WRAP; }
        }
        self.last = Some(raw);
        raw + self.off
    }
}

#[derive(Default)]
pub struct Demux {
    pmt_pid: Option<u16>,
    streams: HashMap<u16, u8>,
    cur: HashMap<u16, (Option<i64>, Vec<u8>)>,
    unwrap: Unwrap,
    pub cc_errors: u64,
    cc: HashMap<u16, u8>,
}

pub fn parse_pts(b: &[u8]) -> i64 {
    (((b[0] as i64 >> 1) & 7) << 30) | ((b[1] as i64) << 22) | (((b[2] as i64) >> 1) << 15) | ((b[3] as i64) << 7) | ((b[4] as i64) >> 1)
}

/// True when the Annex-B access unit holds an IDR slice (NAL type 5).
pub fn has_idr(d: &[u8]) -> bool {
    let mut i = 0;
    while i + 3 < d.len() {
        if d[i] == 0 && d[i + 1] == 0 && d[i + 2] == 1 {
            let t = d[i + 3] & 0x1f;
            if t == 5 { return true; }
            if t == 1 { return false; } // a non-IDR slice came first
            i += 3;
        } else {
            i += 1;
        }
    }
    false
}

impl Demux {
    pub fn push(&mut self, seg: &[u8], out: &mut Vec<Es>) {
        for pkt in seg.chunks_exact(188) {
            if pkt[0] != 0x47 { continue; }
            let pusi = pkt[1] & 0x40 != 0;
            let pid = (((pkt[1] & 0x1f) as u16) << 8) | pkt[2] as u16;
            let afc = (pkt[3] >> 4) & 3;
            let mut off = 4;
            if afc & 2 != 0 { off += 1 + pkt[4] as usize; }
            if afc & 1 == 0 || off >= 188 { continue; }
            let pl = &pkt[off..];
            if pid == 0 {
                if pusi && pl.len() > 13 {
                    let p = &pl[1 + pl[0] as usize..];
                    if p.len() >= 12 { self.pmt_pid = Some((((p[10] & 0x1f) as u16) << 8) | p[11] as u16); }
                }
                continue;
            }
            if Some(pid) == self.pmt_pid {
                if pusi { self.parse_pmt(pl); }
                continue;
            }
            if !self.streams.contains_key(&pid) { continue; }
            let cc = pkt[3] & 0x0f;
            if let Some(prev) = self.cc.insert(pid, cc) {
                if (prev + 1) & 0x0f != cc { self.cc_errors += 1; }
            }
            if pusi {
                self.flush_pid(pid, out);
                if pl.len() < 9 || pl[0] != 0 || pl[1] != 0 || pl[2] != 1 { continue; }
                let hl = pl[8] as usize;
                if 9 + hl > pl.len() { continue; }
                let pts = if pl[7] & 0x80 != 0 && hl >= 5 { Some(self.unwrap.fix(parse_pts(&pl[9..14]))) } else { None };
                self.cur.insert(pid, (pts, pl[9 + hl..].to_vec()));
            } else if let Some(p) = self.cur.get_mut(&pid) {
                p.1.extend_from_slice(pl);
            }
        }
    }

    fn parse_pmt(&mut self, pl: &[u8]) {
        let p = &pl[1 + pl[0] as usize..];
        if p.len() < 12 { return; }
        let sl = (((p[1] & 0x0f) as usize) << 8) | p[2] as usize;
        let pil = (((p[10] & 0x0f) as usize) << 8) | p[11] as usize;
        let end = (3 + sl).saturating_sub(4).min(p.len());
        let mut i = 12 + pil;
        while i + 5 <= end {
            let st = p[i];
            let epid = (((p[i + 1] & 0x1f) as u16) << 8) | p[i + 2] as u16;
            let el = (((p[i + 3] & 0x0f) as usize) << 8) | p[i + 4] as usize;
            if st == 0x1b || st == 0x0f { self.streams.insert(epid, st); }
            i += 5 + el;
        }
    }

    fn flush_pid(&mut self, pid: u16, out: &mut Vec<Es>) {
        if let Some((pts, data)) = self.cur.remove(&pid) {
            let Some(pts) = pts else { return };
            if data.is_empty() { return; }
            match self.streams.get(&pid) {
                Some(0x1b) => out.push(Es::Video { pts, key: has_idr(&data), data }),
                Some(0x0f) => out.push(Es::Audio { pts, data }),
                _ => {}
            }
        }
    }

    /// Call at the end of each HLS segment: IVS segments end on PES boundaries.
    pub fn flush(&mut self, out: &mut Vec<Es>) {
        let pids: Vec<u16> = self.cur.keys().copied().collect();
        for p in pids { self.flush_pid(p, out); }
        out.sort_by_key(|e| match e { Es::Video { .. } => 0, Es::Audio { .. } => 1 });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unwrap_handles_33bit_wrap() {
        let mut u = Unwrap::default();
        assert_eq!(u.fix((1 << 33) - 90), (1 << 33) - 90);
        assert_eq!(u.fix(90), (1 << 33) + 90);
    }
    #[test]
    fn idr_detection() {
        assert!(has_idr(&[0, 0, 0, 1, 9, 0xf0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x65, 1]));
        assert!(!has_idr(&[0, 0, 0, 1, 9, 0xf0, 0, 0, 1, 0x41, 1, 0, 0, 1, 0x65]));
    }
    #[test]
    fn demux_sample_segment() {
        let p = concat!(env!("CARGO_MANIFEST_DIR"), "/../testdata/seg.ts");
        let Ok(seg) = std::fs::read(p) else { return };
        let mut d = Demux::default();
        let mut out = vec![];
        d.push(&seg, &mut out);
        d.flush(&mut out);
        let v = out.iter().filter(|e| matches!(e, Es::Video { .. })).count();
        let a = out.iter().filter(|e| matches!(e, Es::Audio { .. })).count();
        assert!(v >= 60 && a > 10, "v={v} a={a}");
        assert!(matches!(out[0], Es::Video { key: true, .. }));
    }
}
