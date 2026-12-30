//! One playback session: the sink (decoder) starts loading at once while the network opens the stream
//! (daemon lookup, master playlist, first segment), then the pacer feeds it. Stop and join to end it;
//! dropping the sink unloads the decoder (used for Back and for suspend).
use crate::player::{self, Format, Sink, Stats};
use crate::{hls, log, monitor, now_ms, summary, Tune};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Phase { #[default] Opening, Starting, Playing, Ended, Failed(String) }

#[derive(Clone, Default)]
pub struct Shared {
    pub phase: Phase,
    pub label: String,
    pub title: String,
    pub stats: Option<Arc<Mutex<Stats>>>,
    /// Past stream controls (pause, seek, position); None for live.
    pub vod: Option<Arc<hls::VodCtl>>,
}

pub type SinkFactory = Box<dyn FnMut(Format) -> Box<dyn Sink> + Send>;

pub struct Session {
    #[cfg_attr(not(feature = "tv"), allow(dead_code))]
    pub slug: String,
    pub stop: Arc<AtomicBool>,
    pub shared: Arc<Mutex<Shared>>,
    handle: Option<JoinHandle<()>>,
}

/// Last PCM rate seen, so the next preload guesses right (Kick channels use 48 kHz or 44.1 kHz AAC). /tmp survives
/// Quick Start+ standby; after a reboot the guess falls back to 48 kHz.
pub const RATE_FILE: &str = "/tmp/kickplayer.rate";

/// Decoder format to load before anything is known: the variant we will most likely pick and the last audio rate.
pub fn guess_format(tune: &Tune) -> Format {
    let (w, h) = match tune.height { h if h <= 480 => (852, 480), h if h <= 720 => (1280, 720), _ => (1920, 1080) };
    let rate = std::fs::read_to_string(RATE_FILE).ok().and_then(|s| s.trim().parse().ok()).filter(|r| [44100, 48000].contains(r)).unwrap_or(48000);
    Format { w, h, rate }
}

impl Session {
    pub fn start(mut tune: Tune, slug: &str, t0_ms: u64, make_sink: SinkFactory) -> Session {
        tune.slug = slug.to_string();
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (st, sh) = (stop.clone(), shared.clone());
        let handle = std::thread::Builder::new().name("session".into()).spawn(move || run(tune, t0_ms, st, sh, make_sink)).ok();
        Session { slug: slug.to_string(), stop, shared, handle }
    }
    pub fn snapshot(&self) -> Shared { self.shared.lock().unwrap().clone() }
    pub fn finished(&self) -> bool { self.handle.as_ref().map(|h| h.is_finished()).unwrap_or(true) }
    /// Stop and wait: the sink is dropped (decoder unloaded) before this returns.
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() { let _ = h.join(); }
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() { let _ = h.join(); }
    }
}

fn run(mut tune: Tune, t0_ms: u64, stop: Arc<AtomicBool>, shared: Arc<Mutex<Shared>>, mut make_sink: SinkFactory) {
  loop {
    if run_once(&mut tune, t0_ms, &stop, &shared, &mut make_sink) { continue; }
    break;
  }
}

/// One playback. Returns true when a VOD seek asked for a reload at another position.
fn run_once(tune: &mut Tune, t0_ms: u64, stop: &Arc<AtomicBool>, shared: &Arc<Mutex<Shared>>, make_sink: &mut SinkFactory) -> bool {
    let stop = stop.clone();
    let shared = shared.clone();
    let marks = Arc::new(Mutex::new(vec![("session start".to_string(), now_ms())]));
    // 1. the decoder load starts now, in parallel with the network
    let mut sink = make_sink(guess_format(&tune));
    // 2. network: daemon lookup, master playlist, fetch + demux threads
    let mut m = vec![];
    let opened = player::open(&tune, stop.clone(), &mut m);
    // a seek restarts the decoder at the new position: the sink is dropped (unloaded) and loaded again
    let mut reseek = false;
    marks.lock().unwrap().extend(m);
    let (p, o) = match opened {
        Ok(x) => x,
        Err(e) => {
            log(&format!("open failed: {e}"));
            shared.lock().unwrap().phase = Phase::Failed(friendly(&tune.slug, &e));
            return false;
        }
    };
    {
        let mut s = shared.lock().unwrap();
        s.phase = Phase::Starting;
        s.title = o.title.clone();
        s.label = format!("{} {}x{}", o.variant.name, o.variant.width, o.variant.height);
        s.stats = Some(p.stats.clone());
    }
    let res = Arc::new(Mutex::new(vec![]));
    { let (s, n, st, r) = (p.stats.clone(), p.net.clone(), stop.clone(), res.clone()); std::thread::spawn(move || monitor(s, n, st, r)); }
    // phase -> Playing once the first keyframe is fed (watched from here so the pacer stays UI-agnostic)
    {
        let (stats, sh, st) = (p.stats.clone(), shared.clone(), stop.clone());
        std::thread::spawn(move || {
            while !st.load(Ordering::Relaxed) {
                let (started, rate) = { let s = stats.lock().unwrap(); (s.started_at_ms.is_some(), s.rate) };
                if started {
                    { let mut s = sh.lock().unwrap(); if s.phase == Phase::Starting { s.phase = Phase::Playing; } }
                    if rate > 0 { let _ = std::fs::write(RATE_FILE, rate.to_string()); }
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        });
    }
    shared.lock().unwrap().vod = p.vod.clone();
    let r = player::pace(&p, &mut *sink, &tune, &marks);
    if let (Some(t), Some(c)) = (tune.vod.as_mut(), p.vod.as_ref()) {
        let pend = c.seek_seg.swap(usize::MAX, Ordering::Relaxed);
        if pend != usize::MAX && !stop.load(Ordering::Relaxed) {
            let starts = c.starts.lock().unwrap().clone();
            t.start_ms = starts.get(pend).copied().unwrap_or(t.start_ms);
            reseek = true;
            log(&format!("seek: reloading the decoder at {:.0} s", t.start_ms as f64 / 1000.0));
        }
    }
    let ended_by_stream = !stop.load(Ordering::Relaxed);
    if reseek {
        // stop only this playback's threads; the session itself goes on at the new position
        p.stop.store(true, Ordering::Relaxed);
        drop(sink); // unload the decoder now
        drop(p);
        shared.lock().unwrap().phase = Phase::Starting;
        return true;
    }
    stop.store(true, Ordering::Relaxed);
    p.stop.store(true, Ordering::Relaxed);
    drop(sink); // unload the decoder now
    let s = p.stats.lock().unwrap().clone();
    let n: hls::NetStats = p.net.lock().unwrap().clone();
    let mut all = marks.lock().unwrap().clone();
    all.extend(crate::take_global_marks());
    all.sort_by_key(|m| m.1);
    summary(t0_ms, &all, &s, &n, &res.lock().unwrap());
    let mut sh = shared.lock().unwrap();
    sh.phase = match r {
        Err(e) => { log(&format!("decoder failed: {e}")); Phase::Failed(format!("The video decoder could not start ({e}).")) }
        Ok(()) if ended_by_stream => Phase::Ended,
        Ok(()) => Phase::Ended,
    };
    false
}

fn friendly(slug: &str, e: &str) -> String {
    if e.contains("offline") { format!("{slug} is offline right now.") }
    else if e.contains("daemon") || e.contains("8787") || e.contains("Connection refused") { "The Kick service on the TV is not answering. Try again in a moment.".into() }
    else { format!("Couldn't open the stream: {e}") }
}
