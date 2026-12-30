//! Pipeline: fetch thread -> demux/decode thread -> pacer (feeds the sink: NDL on the TV, a simulator headless).
use crate::aac::Aac;
use crate::hls::{self, NetStats, Seg};
use crate::ts::{Demux, Es};
use crate::{log, now_ms, Tune};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// dims: picture size from the SPS, on keyframes that carry one.
pub struct VFrame { pub gen: usize, pub pts: i64, pub key: bool, pub dims: Option<(i32, i32)>, pub data: Vec<u8> }
pub struct AFrame { pub gen: usize, pub pts: i64, pub pcm: Vec<i16> }

/// What the decoder is loaded for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format { pub w: i32, pub h: i32, pub rate: u32 }

#[derive(Debug, PartialEq, Eq)]
pub enum Ensure {
    /// Already loaded for this format.
    Ready,
    /// The decoder was (re)loaded: its clock restarts, so the pacer re-anchors on this keyframe.
    Reloaded,
    /// Still loading (asynchronous start-up load): try again shortly.
    Pending,
    #[cfg_attr(not(feature = "tv"), allow(dead_code))]
    Failed(String),
}

/// Where decoded media goes. pts arguments are milliseconds from the anchor keyframe.
pub trait Sink {
    /// Make sure the decoder is loaded for fmt. Called before the first frame and on every keyframe whose
    /// format differs from the current one.
    fn ensure(&mut self, _fmt: Format) -> Ensure { Ensure::Ready }
    fn video(&mut self, data: &[u8], pts_ms: i64) -> bool;
    fn audio(&mut self, pcm: &[i16], pts_ms: i64) -> bool;
    /// Bytes NDL can still take, and the total audio buffer size, when known.
    fn audio_space(&mut self) -> Option<(i64, i64)>;
    fn video_queue(&mut self) -> Option<i32>;
}

#[derive(Default, Clone)]
pub struct Stats {
    pub started_at_ms: Option<u64>,
    pub fed_v: u64, pub fed_a: u64, pub v_err: u64, pub a_err: u64,
    pub a_dropped: u64, pub v_skipped_prekey: u64,
    pub stalls: u64, pub stall_ms: f64,
    pub clock_ms: f64, pub last_v_ms: i64, pub last_a_end_ms: f64,
    pub abuf_ms: f64, pub vqueue: i32,
    pub av_ms: Option<f64>, pub aclock_vs_wall_ms: Option<f64>,
    pub clock_src: &'static str,
    pub aac_err: u64, pub cc_err: u64, pub discont: u64,
    pub buffered_ahead_ms: i64,
    pub width: i32, pub height: i32, pub variant: String, pub rate: u32,
    /// Decoder reloads after start (resolution or audio-rate change).
    pub reloads: u64,
    pub samples: Vec<(f64, f64, f64)>, // (t_s, av_ms, aclock_vs_wall_ms)
}

pub struct Pipeline {
    pub rx_v: Receiver<VFrame>,
    pub rx_a: Receiver<AFrame>,
    /// Past stream being played (pause, position, seeks); None for live.
    pub vod: Option<Arc<hls::VodCtl>>,
    pub net: Arc<Mutex<NetStats>>,
    pub stats: Arc<Mutex<Stats>>,
    pub stop: Arc<AtomicBool>,
    pub newest_v: Arc<AtomicI64>,
}

#[cfg_attr(not(feature = "tv"), allow(dead_code))]
pub struct Opened { pub variant: hls::Variant, pub title: String }

/// Resolve the stream, open the playlist and start the fetch + demux threads.
pub fn open(tune: &Tune, session_stop: Arc<AtomicBool>, marks: &mut Vec<(String, u64)>) -> Result<(Pipeline, Opened), String> {
    let stop = session_stop.clone();
    let vod_ctl = tune.vod.as_ref().map(|_| Arc::new(hls::VodCtl::default()));
    // this playback's own stop flag: a VOD seek ends these threads without ending the session
    let stop = if vod_ctl.is_some() { Arc::new(AtomicBool::new(false)) } else { stop };
    if vod_ctl.is_some() {
        let (a, b) = (stop.clone(), session_stop.clone());
        std::thread::spawn(move || { while !a.load(Ordering::Relaxed) { if b.load(Ordering::Relaxed) { a.store(true, Ordering::Relaxed); return; } std::thread::sleep(std::time::Duration::from_millis(50)); } });
    }
    let (pb, title) = if let Some(t) = &tune.vod {
        let u = hls::vod_recording_url(&hls::agent(), t)?;
        (u, String::new())
    } else if let Some(u) = &tune.url {
        (u.clone(), String::new())
    } else {
        let (u, live, title) = hls::daemon_channel(&tune.daemon, &tune.slug)?;
        if u.is_empty() || !live { return Err(format!("{} is offline", tune.slug)); }
        (u, title)
    };
    marks.push(("channel resolved".into(), now_ms()));
    log(&format!("playback host {} (token not logged)", hls::host_of(&pb)));
    let agent = hls::agent();
    let master = hls::get(&agent, &pb, 1 << 20)?;
    let vs = hls::parse_master(&pb, &String::from_utf8_lossy(&master));
    let v = hls::pick(&vs, tune.height).ok_or("no variants in master playlist")?.clone();
    marks.push(("master playlist".into(), now_ms()));
    log(&format!("variants: {}; picked {} {}x{} {} kb/s", vs.iter().map(|v| v.name.clone()).collect::<Vec<_>>().join(","), v.name, v.width, v.height, v.bandwidth / 1000));

    let net = Arc::new(Mutex::new(NetStats::default()));
    let stats = Arc::new(Mutex::new(Stats { width: v.width, height: v.height, variant: v.name.clone(), ..Default::default() }));
    let (tx_seg, rx_seg) = sync_channel::<Seg>(2);
    let (tx_v, rx_v) = sync_channel::<VFrame>(tune.vqueue);
    let (tx_a, rx_a) = sync_channel::<AFrame>(tune.vqueue);
    let newest_v = Arc::new(AtomicI64::new(i64::MIN));
    if let (Some(t), Some(ctl)) = (&tune.vod, &vod_ctl) {
        let (url, stop, net, ctl, start) = (v.url.clone(), stop.clone(), net.clone(), ctl.clone(), t.start_ms);
        std::thread::Builder::new().name("fetch".into()).spawn(move || hls::run_vod_fetch(agent, url, start, tx_seg, stop, net, ctl)).map_err(|e| e.to_string())?;
    } else {
        let (url, stop, net, back) = (v.url.clone(), stop.clone(), net.clone(), tune.start_back);
        std::thread::Builder::new().name("fetch".into()).spawn(move || hls::run_fetch(agent, url, back, tx_seg, stop, net)).map_err(|e| e.to_string())?;
    }
    {
        let (stats, newest, ctl) = (stats.clone(), newest_v.clone(), vod_ctl.clone());
        std::thread::Builder::new().name("demux".into()).spawn(move || demux_loop(rx_seg, tx_v, tx_a, stats, newest, ctl)).map_err(|e| e.to_string())?;
    }
    Ok((Pipeline { rx_v, rx_a, net, stats, stop, newest_v, vod: vod_ctl }, Opened { variant: v, title }))
}

fn demux_loop(rx: Receiver<Seg>, tx_v: std::sync::mpsc::SyncSender<VFrame>, tx_a: std::sync::mpsc::SyncSender<AFrame>, stats: Arc<Mutex<Stats>>, newest: Arc<AtomicI64>, vod: Option<Arc<hls::VodCtl>>) {
    let mut d = Demux::default();
    let mut aac = Aac::new();
    let mut adj: i64 = 0; // discontinuity adjustment, 90 kHz
    let mut last_v: Option<i64> = None;
    let mut first_seg = true;
    let mut seen_gen = vod.as_ref().map(|c| c.gen.load(Ordering::Relaxed)).unwrap_or(0);
    while let Ok(seg) = rx.recv() {
        let seg_gen = seg.gen;
        if vod.is_some() && seg.gen != seen_gen {
            // a seek: start a fresh timeline from the new segment
            log(&format!("demux: new position (generation {})", seg.gen));
            seen_gen = seg.gen;
            d = Demux::default();
            aac = Aac::new();
            adj = 0; last_v = None; first_seg = true;
            newest.store(i64::MIN, Ordering::Relaxed);
        }
        let mut out = vec![];
        d.push(&seg.data, &mut out);
        d.flush(&mut out);
        // Discontinuity: keep the timeline continuous across a timestamp jump.
        if let (Some(lv), Some(fv)) = (last_v, out.iter().find_map(|e| if let Es::Video { pts, .. } = e { Some(*pts) } else { None })) {
            let expect = lv + 1500;
            let jump = fv + adj - expect;
            if seg.discont && jump.abs() > 45_000 || jump.abs() > 270_000 {
                adj -= jump;
                stats.lock().unwrap().discont += 1;
                log(&format!("timestamp discontinuity at seq {}: jump {} ms, re-based", seg.seq, jump / 90));
            }
        }
        if first_seg { log(&format!("first segment seq {} {} bytes in {} ms, {} ES units", seg.seq, seg.data.len(), seg.dl_ms, out.len())); first_seg = false; }
        let mut vv = vec![];
        let mut aa = vec![];
        for e in out {
            match e {
                Es::Video { pts, key, data } => {
                    let p = pts + adj;
                    last_v = Some(p);
                    let dims = if key { crate::h264::sps_dims(&data) } else { None };
                    vv.push(VFrame { gen: seg_gen, pts: p, key, dims, data });
                }
                Es::Audio { pts, data } => {
                    let base = pts + adj;
                    aac.decode_pes(&data, |k, pcm, rate| {
                        let rate = rate.max(1) as i64;
                        aa.push(AFrame { gen: seg_gen, pts: base + (k as i64) * 1024 * 90_000 / rate, pcm: pcm.to_vec() });
                    });
                }
            }
        }
        {
            let mut s = stats.lock().unwrap();
            s.aac_err = aac.errors; s.cc_err = d.cc_errors; s.rate = aac.rate;
        }
        // Interleave by pts so neither queue starves the other.
        let (mut vi, mut ai) = (vv.into_iter().peekable(), aa.into_iter().peekable());
        loop {
            let take_v = match (vi.peek(), ai.peek()) { (Some(v), Some(a)) => v.pts <= a.pts, (Some(_), None) => true, (None, Some(_)) => false, (None, None) => break };
            if take_v {
                let f = vi.next().unwrap();
                newest.store(f.pts, Ordering::Relaxed);
                if tx_v.send(f).is_err() { return; }
            } else if tx_a.send(ai.next().unwrap()).is_err() { return; }
        }
    }
}

/// Feed the sink at the stream's pace until stop. Video follows the audio clock once audio is playing.
/// Returns Err when the decoder could not be loaded.
pub fn pace(p: &Pipeline, sink: &mut dyn Sink, tune: &Tune, marks: &Arc<Mutex<Vec<(String, u64)>>>) -> Result<(), String> {
    let mut pv: Option<VFrame> = None;
    let mut pa: Option<AFrame> = None;
    let mut base: Option<i64> = None;
    let mut clock = 0f64; // wall clock in stream ms, frozen while stalled
    let mut last = Instant::now();
    let mut stalled = false;
    let mut last_v_ms: i64 = -1;
    let mut last_a_end = 0f64;
    let mut rate = 44100f64;
    let mut aclock_ok = false;
    let mut abuf_ms = 0f64;
    let mut vq: i32 = -1;
    let mut last_sample = Instant::now();
    let t_start = Instant::now();
    let mut v_done = false;
    let mut a_done = false;
    let (vw, vh) = { let s = p.stats.lock().unwrap(); (s.width, s.height) };
    let mut cur = Format { w: if vw > 0 { vw } else { 1920 }, h: if vh > 0 { vh } else { 1080 }, rate: 0 };
    let mut pending_logged = false;
    let mut seen_gen = 0usize;
    let mut was_paused = false;
    while !p.stop.load(Ordering::Relaxed) {
        if let Some(c) = &p.vod {
            // pause: stop feeding and freeze the clock (NDL plays out what it already has, then holds)
            if c.paused.load(Ordering::Relaxed) {
                was_paused = true;
                std::thread::sleep(Duration::from_millis(20));
                last = Instant::now();
                continue;
            }
            if was_paused { was_paused = false; last = Instant::now(); }
            let g = c.gen.load(Ordering::Relaxed);
            if g != seen_gen {
                // a seek: leave the pacer so the session can reload the decoder at the new position
                log(&format!("seek requested (generation {g}): reloading"));
                return Ok(());
            }
            if base.is_some() {
                let b0 = c.base_ms.load(Ordering::Relaxed);
                c.pos_ms.store(b0 + clock.max(0.0) as u64, Ordering::Relaxed);
            }
        }
        if pv.is_none() && !v_done { match p.rx_v.try_recv() { Ok(f) => pv = Some(f), Err(TryRecvError::Disconnected) => v_done = true, Err(_) => {} } }
        if pa.is_none() && !a_done { match p.rx_a.try_recv() { Ok(f) => pa = Some(f), Err(TryRecvError::Disconnected) => a_done = true, Err(_) => {} } }
        if v_done && pv.is_none() { log("stream ended"); break; }
        let Some(b) = base else {
            match &pv {
                Some(v) if !v.key => { pv = None; p.stats.lock().unwrap().v_skipped_prekey += 1; continue; }
                Some(v) => {
                    let r = p.stats.lock().unwrap().rate;
                    // the audio rate is part of the decoder format: give the first AAC frame a moment to decode
                    if r == 0 && !a_done && t_start.elapsed() < Duration::from_millis(1500) { std::thread::sleep(Duration::from_millis(3)); continue; }
                    let want = Format { w: v.dims.map(|d| d.0).unwrap_or(cur.w), h: v.dims.map(|d| d.1).unwrap_or(cur.h), rate: if r > 0 { r } else { 48000 } };
                    match sink.ensure(want) {
                        Ensure::Pending => {
                            if !pending_logged { pending_logged = true; log("first keyframe ready, waiting for the decoder load"); marks.lock().unwrap().push(("first keyframe waiting for decoder".into(), now_ms())); }
                            std::thread::sleep(Duration::from_millis(3));
                            continue;
                        }
                        Ensure::Failed(e) => return Err(e),
                        Ensure::Ready | Ensure::Reloaded => {}
                    }
                    cur = want;
                    rate = want.rate as f64;
                    log(&format!("decoder ready for {}x{} pcm {} Hz", want.w, want.h, want.rate));
                    base = Some(v.pts);
                    last = Instant::now();
                    marks.lock().unwrap().push(("first keyframe fed".into(), now_ms()));
                    p.stats.lock().unwrap().started_at_ms = Some(now_ms());
                }
                None => { std::thread::sleep(Duration::from_millis(3)); }
            }
            continue;
        };
        // format check on keyframes: resolution (SPS) or PCM rate changed -> reload and re-anchor
        if let Some(v) = &pv {
            if v.key {
                let r = p.stats.lock().unwrap().rate;
                let want = Format { w: v.dims.map(|d| d.0).unwrap_or(cur.w), h: v.dims.map(|d| d.1).unwrap_or(cur.h), rate: if r > 0 { r } else { cur.rate } };
                if want != cur {
                    log(&format!("format change at {:.0} ms: {}x{} {} Hz -> {}x{} {} Hz", clock, cur.w, cur.h, cur.rate, want.w, want.h, want.rate));
                    match sink.ensure(want) {
                        Ensure::Pending => { std::thread::sleep(Duration::from_millis(3)); continue; }
                        Ensure::Failed(e) => return Err(e),
                        Ensure::Ready => { cur = want; rate = want.rate as f64; }
                        Ensure::Reloaded => {
                            cur = want;
                            rate = want.rate as f64;
                            base = Some(v.pts);
                            clock = 0.0; last = Instant::now(); stalled = false;
                            last_v_ms = -1; last_a_end = 0.0; abuf_ms = 0.0; aclock_ok = false;
                            let mut s = p.stats.lock().unwrap();
                            s.reloads += 1; s.width = want.w; s.height = want.h;
                            drop(s);
                            log("decoder reloaded, timeline re-anchored on this keyframe");
                            continue;
                        }
                    }
                }
            }
        }
        let now = Instant::now();
        let dt = now.duration_since(last).as_secs_f64() * 1000.0;
        last = now;
        // stall: no video available although the next frame is due
        let due_gap = clock - last_v_ms as f64;
        if pv.is_none() && due_gap > 50.0 {
            if !stalled { stalled = true; let mut s = p.stats.lock().unwrap(); s.stalls += 1; log(&format!("stall at {:.0} ms (video queue empty)", clock)); }
            p.stats.lock().unwrap().stall_ms += dt;
        } else {
            if stalled { stalled = false; log(&format!("resumed at {:.0} ms", clock)); }
            clock += dt;
        }
        // audio clock (played position) = end of fed audio - what is still in NDL's buffer
        if let Some((avail, total)) = sink.audio_space() {
            abuf_ms = ((total - avail).max(0) as f64) / 4.0 / rate * 1000.0;
        }
        let aclock = last_a_end - abuf_ms;
        if !aclock_ok && tune.vclock_audio && aclock > 300.0 && (aclock - clock).abs() < 500.0 { aclock_ok = true; log(&format!("video now follows the audio clock (aclock {:.0} wall {:.0})", aclock, clock)); }
        if aclock_ok && ((aclock - clock).abs() > 1500.0 || pa.is_none() && a_done) { aclock_ok = false; log(&format!("audio clock lost (aclock {:.0} wall {:.0}), using wall clock", aclock, clock)); }
        let vclock = if aclock_ok && !stalled { aclock } else { clock };
        // video
        let mut fed_any = false;
        while let Some(v) = &pv {
            let ms = (v.pts - b) / 90;
            if (ms as f64) > vclock + tune.vlead_ms { break; }
            let ok = sink.video(&v.data, ms);
            let mut s = p.stats.lock().unwrap();
            if ok { s.fed_v += 1 } else { s.v_err += 1 }
            last_v_ms = ms;
            drop(s);
            pv = p.rx_v.try_recv().ok();
            fed_any = true;
            if pv.is_none() { break; }
        }
        // audio: keep about alead_ms queued in NDL, paced by the wall clock
        while let Some(a) = &pa {
            let ms = (a.pts - b) as f64 / 90.0;
            let dur = a.pcm.len() as f64 / 2.0 / rate * 1000.0;
            // before the first keyframe, or hopelessly late (never let audio back-pressure stall the demuxer)
            if ms + dur < 0.0 || (ms + dur < clock - 500.0 && !stalled) { pa = p.rx_a.try_recv().ok(); p.stats.lock().unwrap().a_dropped += 1; continue; }
            if ms > clock + tune.alead_ms || stalled { break; }
            if let Some((avail, _)) = sink.audio_space() { if avail < (a.pcm.len() * 2) as i64 { break; } }
            let ok = sink.audio(&a.pcm, ms as i64);
            if ok { last_a_end = ms + dur; }
            let mut s = p.stats.lock().unwrap();
            if ok { s.fed_a += 1 } else { s.a_err += 1 }
            drop(s);
            pa = p.rx_a.try_recv().ok();
            fed_any = true;
        }
        if last_sample.elapsed() >= Duration::from_millis(500) {
            last_sample = Instant::now();
            if let Some(q) = sink.video_queue() { vq = q; }
            let mut s = p.stats.lock().unwrap();
            s.clock_ms = clock; s.last_v_ms = last_v_ms; s.last_a_end_ms = last_a_end; s.abuf_ms = abuf_ms; s.vqueue = vq;
            s.clock_src = if aclock_ok { "audio" } else { "wall" };
            let newest = p.newest_v.load(Ordering::Relaxed);
            s.buffered_ahead_ms = if newest == i64::MIN { 0 } else { (newest - b) / 90 - clock as i64 };
            if last_a_end > 0.0 {
                let vshow = last_v_ms as f64 - (vq.max(0) as f64) * 1000.0 / 60.0;
                let av = vshow - aclock;
                s.av_ms = Some(av);
                s.aclock_vs_wall_ms = Some(aclock - clock);
                let t = t_start.elapsed().as_secs_f64();
                if s.samples.len() < 20_000 { s.samples.push((t, av, aclock - clock)); }
            }
        }
        if !fed_any { std::thread::sleep(Duration::from_millis(2)); }
    }
    Ok(())
}

/// Headless sink: simulates an audio device draining at real time and NDL's load time (started at creation,
/// in parallel with the network, like the TV's NdlSink). Used on desktops and for TV dry runs.
pub struct NullSink { pub buf_bytes: f64, pub last: Instant, pub rate: f64, created: Instant, load_ms: u64, loaded: Format, lazy: bool }
impl NullSink {
    /// lazy: the load happens when the first keyframe is ready (the N3 order) instead of at creation.
    pub fn new(guess: Format, load_ms: u64, lazy: bool) -> Self {
        NullSink { buf_bytes: 0.0, last: Instant::now(), rate: guess.rate as f64, created: Instant::now(), load_ms, loaded: guess, lazy }
    }
}
impl Sink for NullSink {
    fn ensure(&mut self, f: Format) -> Ensure {
        if self.lazy {
            self.lazy = false;
            log(&format!("sim: load for {}x{} {} Hz ({} ms, not preloaded)", f.w, f.h, f.rate, self.load_ms));
            std::thread::sleep(Duration::from_millis(self.load_ms));
            self.loaded = f; self.rate = f.rate as f64; self.last = Instant::now();
            return Ensure::Ready;
        }
        if self.created.elapsed() < Duration::from_millis(self.load_ms) { return Ensure::Pending; }
        if f == self.loaded { return Ensure::Ready; }
        log(&format!("sim: reload for {}x{} {} Hz ({} ms)", f.w, f.h, f.rate, self.load_ms));
        std::thread::sleep(Duration::from_millis(self.load_ms));
        self.loaded = f; self.rate = f.rate as f64; self.buf_bytes = 0.0; self.last = Instant::now();
        Ensure::Reloaded
    }
    fn video(&mut self, _d: &[u8], _p: i64) -> bool { true }
    fn audio(&mut self, pcm: &[i16], _p: i64) -> bool { self.drain(); self.buf_bytes += (pcm.len() * 2) as f64; true }
    fn audio_space(&mut self) -> Option<(i64, i64)> { self.drain(); let total = 64_000i64; Some((total - self.buf_bytes as i64, total)) }
    fn video_queue(&mut self) -> Option<i32> { Some(0) }
}
impl NullSink {
    fn drain(&mut self) {
        let el = self.last.elapsed().as_secs_f64();
        self.last = Instant::now();
        self.buf_bytes = (self.buf_bytes - el * self.rate * 4.0).max(0.0);
    }
}

/// Summarise A/V offset samples: (first-minute mean, last-minute mean, min, max, n).
pub fn drift_summary(samples: &[(f64, f64, f64)], pick: impl Fn(&(f64, f64, f64)) -> f64) -> Option<(f64, f64, f64, f64, usize)> {
    if samples.len() < 4 { return None; }
    let t_end = samples.last()?.0;
    let t0 = samples.first()?.0;
    let mean = |it: Vec<f64>| if it.is_empty() { f64::NAN } else { it.iter().sum::<f64>() / it.len() as f64 };
    // skip the first 10 s of start-up
    let steady: Vec<_> = samples.iter().filter(|s| s.0 > t0 + 10.0).collect();
    let first = mean(steady.iter().filter(|s| s.0 <= t0 + 70.0).map(|s| pick(s)).collect());
    let last = mean(steady.iter().filter(|s| s.0 >= t_end - 60.0).map(|s| pick(s)).collect());
    let min = steady.iter().map(|s| pick(s)).fold(f64::INFINITY, f64::min);
    let max = steady.iter().map(|s| pick(s)).fold(f64::NEG_INFINITY, f64::max);
    Some((first, last, min, max, steady.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::sync_channel;

    struct Mock { pending_until: Instant, loaded: Format, ensures: Vec<Format>, video: Vec<(i64, i32)>, cur_h: i32 }
    impl Sink for Mock {
        fn ensure(&mut self, f: Format) -> Ensure {
            if Instant::now() < self.pending_until { return Ensure::Pending; }
            self.ensures.push(f);
            let r = if f == self.loaded { Ensure::Ready } else { Ensure::Reloaded };
            self.loaded = f; self.cur_h = f.h;
            r
        }
        fn video(&mut self, _d: &[u8], pts: i64) -> bool { self.video.push((pts, self.cur_h)); true }
        fn audio(&mut self, _p: &[i16], _t: i64) -> bool { true }
        fn audio_space(&mut self) -> Option<(i64, i64)> { None }
        fn video_queue(&mut self) -> Option<i32> { Some(0) }
    }

    /// 1080p for 0.5 s, then a 720p keyframe: one reload, timeline restarts at 0 on the new keyframe.
    #[test]
    fn reload_on_resolution_change_reanchors() {
        let (tx_v, rx_v) = sync_channel(1000);
        let (_tx_a, rx_a) = sync_channel::<AFrame>(10);
        let base = 900_000i64;
        for i in 0..60i64 {
            let key = i == 0 || i == 30;
            let dims = if i == 0 { Some((1920, 1080)) } else if i == 30 { Some((1280, 720)) } else { None };
            tx_v.send(VFrame { gen: 0, pts: base + i * 1500, key, dims, data: vec![] }).unwrap();
        }
        drop(tx_v);
        drop(_tx_a);
        let p = Pipeline { vod: None, rx_v, rx_a, net: Default::default(), stats: Arc::new(Mutex::new(Stats { width: 1920, height: 1080, rate: 44100, ..Default::default() })),
            stop: Arc::new(AtomicBool::new(false)), newest_v: Arc::new(AtomicI64::new(i64::MIN)) };
        let mut m = Mock { pending_until: Instant::now() + Duration::from_millis(150), loaded: Format { w: 1920, h: 1080, rate: 44100 }, ensures: vec![], video: vec![], cur_h: 1080 };
        let t = Instant::now();
        let tune = Tune { vclock_audio: false, ..Default::default() };
        pace(&p, &mut m, &tune, &Arc::new(Mutex::new(vec![]))).unwrap();
        assert!(t.elapsed() >= Duration::from_millis(150), "waited for the pending load");
        assert_eq!(m.ensures.len(), 2);
        assert_eq!(m.ensures[1], Format { w: 1280, h: 720, rate: 44100 });
        assert_eq!(p.stats.lock().unwrap().reloads, 1);
        assert_eq!(m.video.len(), 60);
        assert_eq!(m.video[0], (0, 1080));
        assert_eq!(m.video[29].0, 29 * 1500 / 90);
        assert_eq!(m.video[30], (0, 720), "re-anchored on the 720p keyframe");
        assert_eq!(m.video[59].0, 29 * 1500 / 90);
    }

    #[test]
    fn failed_load_is_an_error() {
        struct Bad;
        impl Sink for Bad {
            fn ensure(&mut self, _f: Format) -> Ensure { Ensure::Failed("no decoder".into()) }
            fn video(&mut self, _d: &[u8], _p: i64) -> bool { true }
            fn audio(&mut self, _p: &[i16], _t: i64) -> bool { true }
            fn audio_space(&mut self) -> Option<(i64, i64)> { None }
            fn video_queue(&mut self) -> Option<i32> { None }
        }
        let (tx_v, rx_v) = sync_channel(4);
        let (_tx_a, rx_a) = sync_channel::<AFrame>(1);
        tx_v.send(VFrame { gen: 0, pts: 0, key: true, dims: None, data: vec![] }).unwrap();
        let p = Pipeline { vod: None, rx_v, rx_a, net: Default::default(), stats: Default::default(), stop: Arc::new(AtomicBool::new(false)), newest_v: Arc::new(AtomicI64::new(i64::MIN)) };
        assert_eq!(pace(&p, &mut Bad, &Tune::default(), &Arc::new(Mutex::new(vec![]))), Err("no decoder".into()));
    }
}
