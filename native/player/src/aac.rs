//! ADTS AAC -> interleaved stereo S16LE PCM with symphonia (software decode; NDL takes no AAC on webOS 5).
use symphonia::core::audio::{SampleBuffer, Channels};
use symphonia::core::codecs::{CodecParameters, Decoder, DecoderOptions, CODEC_TYPE_AAC};
use symphonia::core::formats::Packet;

pub const RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Adts { pub object: u8, pub sf_idx: u8, pub channels: u8, pub header: usize, pub len: usize }

pub fn parse_adts(b: &[u8]) -> Option<Adts> {
    if b.len() < 7 || b[0] != 0xff || b[1] & 0xf0 != 0xf0 { return None; }
    let header = if b[1] & 1 == 1 { 7 } else { 9 };
    let len = (((b[3] & 3) as usize) << 11) | ((b[4] as usize) << 3) | ((b[5] as usize) >> 5);
    if len < header { return None; }
    Some(Adts { object: (b[2] >> 6) + 1, sf_idx: (b[2] >> 2) & 0x0f, channels: ((b[2] & 1) << 2) | (b[3] >> 6), header, len })
}

pub struct Aac {
    dec: Option<Box<dyn Decoder>>,
    cfg: Option<Adts>,
    pub rate: u32,
    pub errors: u64,
    pub frames: u64,
    ts: u64,
}

impl Aac {
    pub fn new() -> Self { Aac { dec: None, cfg: None, rate: 0, errors: 0, frames: 0, ts: 0 } }

    fn open(&mut self, h: Adts) -> Result<(), String> {
        let rate = *RATES.get(h.sf_idx as usize).ok_or("bad sample rate index")?;
        let asc = [(h.object << 3) | (h.sf_idx >> 1), ((h.sf_idx & 1) << 7) | (h.channels << 3)];
        let ch = if h.channels == 1 { Channels::FRONT_LEFT } else { Channels::FRONT_LEFT | Channels::FRONT_RIGHT };
        let mut p = CodecParameters::new();
        p.for_codec(CODEC_TYPE_AAC).with_sample_rate(rate).with_channels(ch).with_extra_data(Box::new(asc));
        let d = symphonia::default::get_codecs().make(&p, &DecoderOptions::default()).map_err(|e| e.to_string())?;
        self.dec = Some(d);
        self.cfg = Some(h);
        self.rate = rate;
        Ok(())
    }

    /// Decode every ADTS frame in one PES. Calls sink(frame_index, pcm_stereo_s16) per decoded frame.
    pub fn decode_pes(&mut self, data: &[u8], mut sink: impl FnMut(usize, &[i16], u32)) {
        let mut i = 0;
        let mut k = 0;
        while i + 7 <= data.len() {
            let Some(h) = parse_adts(&data[i..]) else { i += 1; continue };
            if i + h.len > data.len() { break; }
            let same = self.cfg.map(|c| c.sf_idx == h.sf_idx && c.channels == h.channels && c.object == h.object).unwrap_or(false);
            if !same {
                if let Err(_) = self.open(h) { self.errors += 1; i += h.len; continue; }
            }
            let rate = self.rate;
            let payload = &data[i + h.header..i + h.len];
            let pkt = Packet::new_from_slice(0, self.ts, 1024, payload);
            self.ts += 1024;
            match self.dec.as_mut().unwrap().decode(&pkt) {
                Ok(buf) => {
                    let spec = *buf.spec();
                    let mut sb = SampleBuffer::<i16>::new(buf.capacity() as u64, spec);
                    sb.copy_interleaved_ref(buf);
                    let s = sb.samples();
                    self.frames += 1;
                    if spec.channels.count() == 1 {
                        let st: Vec<i16> = s.iter().flat_map(|&v| [v, v]).collect();
                        sink(k, &st, rate);
                    } else if spec.channels.count() == 2 {
                        sink(k, s, rate);
                    } else {
                        let n = spec.channels.count();
                        let st: Vec<i16> = s.chunks_exact(n).flat_map(|c| [c[0], c[1]]).collect();
                        sink(k, &st, rate);
                    }
                }
                Err(_) => self.errors += 1,
            }
            k += 1;
            i += h.len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn adts_header() {
        // AAC LC, 44.1 kHz (idx 4), stereo, 7-byte header, frame length 371
        let b = [0xff, 0xf1, 0x50, 0x80, 0x2e, 0x7f, 0xfc];
        let h = parse_adts(&b).unwrap();
        assert_eq!((h.object, h.sf_idx, h.channels, h.header, h.len), (2, 4, 2, 7, 371));
    }
    #[test]
    fn decode_sample_segment() {
        let p = concat!(env!("CARGO_MANIFEST_DIR"), "/../testdata/seg.ts");
        let Ok(seg) = std::fs::read(p) else { return };
        let mut d = crate::ts::Demux::default();
        let mut out = vec![];
        d.push(&seg, &mut out);
        d.flush(&mut out);
        let mut a = Aac::new();
        let mut samples = 0;
        for e in &out { if let crate::ts::Es::Audio { data, .. } = e { a.decode_pes(data, |_, s, _| samples += s.len()); } }
        assert_eq!(a.errors, 0);
        assert!(a.rate == 44100 || a.rate == 48000);
        assert!(samples as f64 / 2.0 / a.rate as f64 > 1.5);
    }
}
