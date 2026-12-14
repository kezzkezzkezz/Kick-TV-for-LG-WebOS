//! Pipeline: fetch thread -> demux/decode thread -> pacer (feeds the sink: NDL on the TV, a simulator headless).
use crate::aac::Aac;
use crate::hls::{self, NetStats, Seg};
use crate::ts::{Demux, Es};
use crate::{log, now_ms, Tune};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub struct VFrame { pub pts: i64, pub key: bool, pub data: Vec<u8> }
pub struct AFrame { pub pts: i64, pub pcm: Vec<i16> }

/// Where decoded media goes. pts arguments are milliseconds from the first keyframe.
pub trait Sink {
    fn video(&mut self, data: &[u8], pts_ms: i64) -> bool;
    fn audio(&mut self, pcm: &[i16], pts_ms: i64) -> bool;
    /// Bytes NDL can still take, and the total audio buffer size, when known.
    fn audio_space(&mut self) -> Option<(i64, i64)>;
    fn video_queue(&mut self) -> Option<i32>;
    /// Called once the stream's PCM rate is known.
    fn set_rate(&mut self, _rate: u32) {}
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
    pub samples: Vec<(f64, f64, f64)>, // (t_s, av_ms, aclock_vs_wall_ms)
}

pub struct Pipeline {
    pub rx_v: Receiver<VFrame>,
    pub rx_a: Receiver<AFrame>,
    pub net: Arc<Mutex<NetStats>>,
    pub stats: Arc<Mutex<Stats>>,
    pub stop: Arc<AtomicBool>,
    pub newest_v: Arc<AtomicI64>,
}

#[cfg_attr(not(feature = "tv"), allow(dead_code))]
pub struct Opened { pub variant: hls::Variant, pub title: String }

/// Resolve the stream, open the playlist and start the fetch + demux threads.
pub fn open(tune: &Tune, stop: Arc<AtomicBool>, marks: &mut Vec<(String, u64)>) -> Result<(Pipeline, Opened), String> {
    let (pb, title) = if let Some(u) = &tune.url {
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
    {
        let (url, stop, net, back) = (v.url.clone(), stop.clone(), net.clone(), tune.start_back);
        std::thread::Builder::new().name("fetch".into()).spawn(move || hls::run_fetch(agent, url, back, tx_seg, stop, net)).map_err(|e| e.to_string())?;
    }
    {
        let (stats, newest) = (stats.clone(), newest_v.clone());
        std::thread::Builder::new().name("demux".into()).spawn(move || demux_loop(rx_seg, tx_v, tx_a, stats, newest)).map_err(|e| e.to_string())?;
    }
    Ok((Pipeline { rx_v, rx_a, net, stats, stop, newest_v }, Opened { variant: v, title }))
}

fn demux_loop(rx: Receiver<Seg>, tx_v: std::sync::mpsc::SyncSender<VFrame>, tx_a: std::sync::mpsc::SyncSender<AFrame>, stats: Arc<Mutex<Stats>>, newest: Arc<AtomicI64>) {
    let mut d = Demux::default();
    let mut aac = Aac::new();
    let mut adj: i64 = 0; // discontinuity adjustment, 90 kHz
    let mut last_v: Option<i64> = None;
    let mut first_seg = true;
    while let Ok(seg) = rx.recv() {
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
                Es::Video { pts, key, data } => { let p = pts + adj; last_v = Some(pts + adj); vv.push(VFrame { pts: p, key, data }); }
                Es::Audio { pts, data } => {
                    let base = pts + adj;
                    aac.decode_pes(&data, |k, pcm, rate| {
                        let rate = rate.max(1) as i64;
                        aa.push(AFrame { pts: base + (k as i64) * 1024 * 90_000 / rate, pcm: pcm.to_vec() });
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
pub fn pace(p: &Pipeline, sink: &mut dyn Sink, tune: &Tune, marks: &Arc<Mutex<Vec<(String, u64)>>>) {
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
    while !p.stop.load(Ordering::Relaxed) {
        if pv.is_none() && !v_done { match p.rx_v.try_recv() { Ok(f) => pv = Some(f), Err(TryRecvError::Disconnected) => v_done = true, Err(_) => {} } }
        if pa.is_none() && !a_done { match p.rx_a.try_recv() { Ok(f) => pa = Some(f), Err(TryRecvError::Disconnected) => a_done = true, Err(_) => {} } }
        if v_done && pv.is_none() { log("stream ended"); break; }
        let Some(b) = base else {
            match &pv {
                Some(v) if !v.key => { pv = None; p.stats.lock().unwrap().v_skipped_prekey += 1; continue; }
                Some(v) => {
                    base = Some(v.pts);
                    last = Instant::now();
                    marks.lock().unwrap().push(("first keyframe fed".into(), now_ms()));
                    p.stats.lock().unwrap().started_at_ms = Some(now_ms());
                }
                None => { std::thread::sleep(Duration::from_millis(3)); }
            }
            continue;
        };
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
        if let Some(r) = { let s = p.stats.lock().unwrap(); if s.rate > 0 { Some(s.rate as f64) } else { None } } {
            if r != rate { sink.set_rate(r as u32); }
            rate = r;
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
}

/// Headless sink: simulates an audio device draining at real time (used on desktops and for TV dry runs).
pub struct NullSink { pub buf_bytes: f64, pub last: Instant, pub rate: f64 }
impl Sink for NullSink {
    fn video(&mut self, _d: &[u8], _p: i64) -> bool { true }
    fn audio(&mut self, pcm: &[i16], _p: i64) -> bool { self.drain(); self.buf_bytes += (pcm.len() * 2) as f64; true }
    fn audio_space(&mut self) -> Option<(i64, i64)> { self.drain(); let total = 64_000i64; Some((total - self.buf_bytes as i64, total)) }
    fn video_queue(&mut self) -> Option<i32> { Some(0) }
    fn set_rate(&mut self, rate: u32) { self.drain(); self.rate = rate as f64; }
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
