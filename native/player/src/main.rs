//! kickplayer: Kick TV native app for rooted LG webOS 5 (milestone N1 app shell on the N3 player).
//! UI: software-rendered kick-ui screens (Following, Browse, Categories, Search, Channel) with real data from
//! kick-daemon (backend.rs: /rpc + /events), cached images, and Kick chat in the player overlay (chat_ws.rs).
//! Playback: HLS over rustls, MPEG-TS demux, H.264 to the hardware decoder through libNDL_directmedia,
//! AAC decoded in software (symphonia) and fed to NDL as 16-bit PCM.
mod aac;
mod backend;
mod chat_ws;
mod daemon;
mod h264;
mod hls;
#[cfg_attr(not(feature = "tv"), allow(dead_code))]
mod keyscript;
#[cfg_attr(not(feature = "tv"), allow(dead_code))]
mod life;
mod player;
mod session;
mod shots;
mod ts;
#[cfg(feature = "tv")]
mod tv;

use std::fs::OpenOptions;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static LOG: OnceLock<Mutex<Option<std::fs::File>>> = OnceLock::new();
static T0: OnceLock<Instant> = OnceLock::new();
/// Timeline marks from places without a session handle (NDL callbacks, the UI thread).
static GLOBAL_MARKS: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());
pub fn push_mark(name: &str) { GLOBAL_MARKS.lock().unwrap().push((name.to_string(), now_ms())); }
pub fn take_global_marks() -> Vec<(String, u64)> { std::mem::take(&mut *GLOBAL_MARKS.lock().unwrap()) }

pub fn now_ms() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0) }
pub fn uptime_s() -> f64 { T0.get().map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0) }

pub fn log(s: &str) {
    let line = format!("{:9.3} {}", uptime_s(), s);
    if let Some(m) = LOG.get() {
        if let Ok(mut g) = m.lock() {
            if let Some(f) = g.as_mut() { let _ = writeln!(f, "{line}"); let _ = f.flush(); }
        }
    }
    eprintln!("{line}");
}

#[derive(Clone, Debug)]
pub struct Tune {
    pub slug: String,
    pub url: Option<String>,
    pub daemon: String,
    pub height: i32,
    pub start_back: usize,
    pub vlead_ms: f64,
    pub alead_ms: f64,
    pub vclock_audio: bool,
    pub runsecs: f64,
    pub headless: bool,
    pub vqueue: usize,
    pub log_path: Option<String>,
    /// Start the decoder load at session start, in parallel with the network (false: load once the first keyframe is ready).
    pub preload: bool,
    /// Headless only: simulated decoder load time.
    pub sim_load_ms: u64,
    /// Play a past stream instead of the live channel.
    pub vod: Option<crate::hls::VodTarget>,
    /// On-TV test aid: scripted remote keys (see keyscript.rs).
    pub keys: Option<String>,
}

impl Default for Tune {
    fn default() -> Self {
        Tune { slug: String::new(), url: None, daemon: "127.0.0.1:8787".into(), height: 1080, start_back: 2, vlead_ms: 0.0, alead_ms: 250.0,
            vclock_audio: true, runsecs: 0.0, headless: false, vqueue: 480, log_path: None, preload: true, sim_load_ms: 1800, keys: None, vod: None }
    }
}

impl Tune {
    fn set(&mut self, k: &str, v: &str) {
        match k {
            "slug" => self.slug = v.trim().to_lowercase(),
            "url_file" => self.url = std::fs::read_to_string(v).ok().map(|s| s.trim().to_string()),
            "daemon" => self.daemon = v.into(),
            "height" => self.height = v.parse().unwrap_or(self.height),
            "start_back" => self.start_back = v.parse().unwrap_or(self.start_back),
            "vlead_ms" => self.vlead_ms = v.parse().unwrap_or(self.vlead_ms),
            "alead_ms" => self.alead_ms = v.parse().unwrap_or(self.alead_ms),
            "vclock" => self.vclock_audio = v != "wall",
            "runsecs" => self.runsecs = v.parse().unwrap_or(self.runsecs),
            "log" => self.log_path = Some(v.into()),
            "keys" => self.keys = Some(v.to_string()),
            "preload" => self.preload = !matches!(v, "0" | "false" | "no"),
            "sim_load_ms" => self.sim_load_ms = v.parse().unwrap_or(self.sim_load_ms),
            // headless tests: "<channelId>:<uuid>[:<start seconds>]"
            "vod" => {
                let p: Vec<&str> = v.split(':').collect();
                if p.len() >= 2 { self.vod = Some(crate::hls::VodTarget { channel_id: p[0].parse().unwrap_or(0), uuid: p[1].to_string(), start_ms: p.get(2).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0) * 1000 }); }
            }
            _ => {}
        }
    }
    /// Sources, later wins: built-in defaults, <appdir>/tune (key=value lines), webOS launch params JSON, CLI flags.
    fn load() -> Tune {
        let mut t = Tune::default();
        let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.to_path_buf())).unwrap_or_default();
        if let Ok(s) = std::fs::read_to_string(dir.join("tune")) {
            for l in s.lines() { if let Some((k, v)) = l.split_once('=') { t.set(k.trim(), v.trim()); } }
        }
        let args: Vec<String> = std::env::args().skip(1).collect();
        let mut i = 0;
        while i < args.len() {
            let a = &args[i];
            if a.starts_with('{') {
                // webOS passes launch params as a JSON string in argv[1]
                for k in ["slug", "height", "runsecs", "preload", "keys", "url_file"] {
                    if let Some(v) = hls::json_str(a, k) { t.set(k, &v); }
                    else if let Some(v) = json_num(a, k) { t.set(k, &v); }
                }
            } else if a == "--headless" {
                t.headless = true;
            } else if let Some(k) = a.strip_prefix("--") {
                if let Some(v) = args.get(i + 1) { t.set(&k.replace('-', "_"), v); i += 1; }
            } else if t.slug.is_empty() {
                t.set("slug", a);
            }
            i += 1;
        }
        t
    }
}

fn json_num(j: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\":");
    let s = &j[j.find(&pat)? + pat.len()..];
    let n: String = s.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    if n.is_empty() { None } else { Some(n) }
}

pub fn proc_cpu_ticks() -> u64 {
    std::fs::read_to_string("/proc/self/stat").ok().and_then(|s| {
        let rest = &s[s.rfind(')')? + 2..];
        let f: Vec<&str> = rest.split_whitespace().collect();
        Some(f.get(11)?.parse::<u64>().ok()? + f.get(12)?.parse::<u64>().ok()?)
    }).unwrap_or(0)
}
pub fn proc_status_kb(key: &str) -> u64 {
    std::fs::read_to_string("/proc/self/status").ok().and_then(|s| {
        s.lines().find(|l| l.starts_with(key)).and_then(|l| l.split_whitespace().nth(1)?.parse().ok())
    }).unwrap_or(0)
}

/// Every 5 s: one metrics line. Returns (cpu % samples, rss samples) at the end.
pub fn monitor(stats: Arc<Mutex<player::Stats>>, net: Arc<Mutex<hls::NetStats>>, stop: Arc<AtomicBool>, out: Arc<Mutex<Vec<(f64, u64)>>>) {
    let mut last_t = Instant::now();
    let mut last_cpu = proc_cpu_ticks();
    let mut last_v = 0u64;
    while !stop.load(Ordering::Relaxed) {
        for _ in 0..50 { if stop.load(Ordering::Relaxed) { return; } std::thread::sleep(Duration::from_millis(100)); }
        let el = last_t.elapsed().as_secs_f64();
        let cpu = proc_cpu_ticks();
        let cpu_pct = (cpu - last_cpu) as f64 / 100.0 / el * 100.0;
        last_cpu = cpu; last_t = Instant::now();
        let rss = proc_status_kb("VmRSS:");
        out.lock().unwrap().push((cpu_pct, rss));
        let s = stats.lock().unwrap().clone();
        let n = net.lock().unwrap().clone();
        let fps = (s.fed_v - last_v) as f64 / el;
        last_v = s.fed_v;
        log(&format!("STAT t={:.0}s fps={:.1} fedV={} fedA={} vErr={} aErr={} aacErr={} ccErr={} stalls={} stallMs={:.0} clock={} {:.0}ms abuf={:.0}ms vq={} av={} aclk-wall={} ahead={}ms rss={}KB cpu={:.0}% segs={} reloads={} stale={} gaps={} netErr={} behindEdge={} dlKbps={:.0}",
            uptime_s(), fps, s.fed_v, s.fed_a, s.v_err, s.a_err, s.aac_err, s.cc_err, s.stalls, s.stall_ms, s.clock_src, s.clock_ms, s.abuf_ms, s.vqueue,
            s.av_ms.map(|v| format!("{v:.0}ms")).unwrap_or("-".into()), s.aclock_vs_wall_ms.map(|v| format!("{v:.0}ms")).unwrap_or("-".into()),
            s.buffered_ahead_ms, rss, cpu_pct, n.segs, n.reloads, n.stale_reloads, n.seq_gaps, n.errors, n.edge_seq.saturating_sub(n.last_seq),
            if n.dl_ms > 0 { n.bytes as f64 * 8.0 / n.dl_ms as f64 } else { 0.0 }));
    }
}

pub fn summary(t0_ms: u64, marks: &[(String, u64)], stats: &player::Stats, net: &hls::NetStats, res: &[(f64, u64)]) {
    log("==== SUMMARY ====");
    for (m, t) in marks { log(&format!("mark +{} ms  {}", t.saturating_sub(t0_ms), m)); }
    let play_s = stats.started_at_ms.map(|s| (now_ms() - s) as f64 / 1000.0).unwrap_or(0.0);
    log(&format!("variant {} {}x{}, audio {} Hz; played {:.1} s; video fed {} ({:.2} fps avg); audio frames fed {}", stats.variant, stats.width, stats.height, stats.rate, play_s, stats.fed_v, stats.fed_v as f64 / play_s.max(0.001), stats.fed_a));
    log(&format!("errors: NDL video {} audio {}, AAC decode {}, TS continuity {}; audio dropped {}; pre-key video skipped {}; stalls {} ({:.0} ms); discontinuities {}", stats.v_err, stats.a_err, stats.aac_err, stats.cc_err, stats.a_dropped, stats.v_skipped_prekey, stats.stalls, stats.stall_ms, stats.discont));
    log(&format!("network: {} segments, {} reloads ({} stale), {} sequence gaps, {} errors, avg {:.0} kb/s download", net.segs, net.reloads, net.stale_reloads, net.seq_gaps, net.errors, if net.dl_ms > 0 { net.bytes as f64 * 8.0 / net.dl_ms as f64 } else { 0.0 }));
    if let Some((f, l, mn, mx, n)) = player::drift_summary(&stats.samples, |s| s.1) {
        log(&format!("A/V offset (video shown - audio played, est.): first-minute mean {f:.1} ms, last-minute mean {l:.1} ms, drift {:.1} ms, range {mn:.0}..{mx:.0} ms over {n} samples", l - f));
    }
    if let Some((f, l, mn, mx, _)) = player::drift_summary(&stats.samples, |s| s.2) {
        log(&format!("audio clock vs wall clock: first-minute {f:.1} ms, last-minute {l:.1} ms, drift {:.1} ms, range {mn:.0}..{mx:.0}", l - f));
    }
    if !res.is_empty() {
        let steady: Vec<_> = res.iter().skip(2).collect();
        let cpu = steady.iter().map(|r| r.0).sum::<f64>() / steady.len().max(1) as f64;
        let rss = steady.iter().map(|r| r.1).max().unwrap_or(0);
        log(&format!("resources: avg CPU {:.1}% of one core (steady), max VmRSS {} KB, VmHWM {} KB", cpu, rss, proc_status_kb("VmHWM:")));
    }
}

fn main() {
    let _ = T0.set(Instant::now());
    let t0_ms = now_ms();
    if std::env::args().nth(1).as_deref() == Some("--epoch-ms") {
        // busybox date has no %N; test scripts use this to timestamp the launch request
        println!("{t0_ms}");
        return;
    }
    {
        let a: Vec<String> = std::env::args().collect();
        if let Some(i) = a.iter().position(|s| s == "--shots") {
            let dir = a.get(i + 1).cloned().unwrap_or_else(|| "shots".into());
            let opt = |k: &str| a.iter().position(|s| s == k).and_then(|j| a.get(j + 1)).cloned();
            let daemon = opt("--daemon").unwrap_or_else(|| "127.0.0.1:8787".into());
            std::process::exit(shots::run(&dir, &daemon, opt("--video-bg").as_deref(), opt("--scene").as_deref().unwrap_or("all")));
        }
    }
    let tune = Tune::load();
    let paths = tune.log_path.clone().map(|p| vec![p]).unwrap_or_else(|| vec!["/tmp/kickplayer.log".into(), "/media/developer/temp/kickplayer.log".into()]);
    for p in paths {
        if let Ok(f) = OpenOptions::new().create(true).write(true).truncate(true).open(&p) { let _ = LOG.set(Mutex::new(Some(f))); break; }
    }
    log(&format!("kickplayer {} start pid={} epoch_ms={} slug={} height={} headless={} start_back={} preload={} vlead={} alead={} vclock={} runsecs={}",
        env!("CARGO_PKG_VERSION"), std::process::id(), t0_ms, tune.slug, tune.height, tune.headless, tune.start_back, tune.preload, tune.vlead_ms, tune.alead_ms,
        if tune.vclock_audio { "audio" } else { "wall" }, tune.runsecs));
    let stop = Arc::new(AtomicBool::new(false));
    if tune.runsecs > 0.0 {
        let (st, secs) = (stop.clone(), tune.runsecs);
        std::thread::spawn(move || { std::thread::sleep(Duration::from_secs_f64(secs)); log("runsecs reached -> stop"); st.store(true, Ordering::Relaxed); });
    }
    #[cfg(feature = "tv")]
    if !tune.headless {
        let code = tv::run(tune, stop, t0_ms);
        std::process::exit(code);
    }
    headless(tune, stop, t0_ms);
}

/// Headless: the same session path as the TV with a simulated sink (decoder load time sim_load_ms, in parallel
/// with the network when preload is on). Prints the start-up timeline and the usual summary.
fn headless(tune: Tune, stop: Arc<AtomicBool>, t0_ms: u64) {
    if tune.slug.is_empty() && tune.url.is_none() { log("headless needs a slug or --url-file"); std::process::exit(2); }
    let (load_ms, preload) = (tune.sim_load_ms, tune.preload);
    let slug = tune.slug.clone();
    let sess = session::Session::start(tune, &slug, t0_ms, Box::new(move |guess| -> Box<dyn player::Sink> {
        Box::new(player::NullSink::new(guess, load_ms, !preload))
    }));
    let mut last_phase = session::Phase::Opening;
    while !stop.load(Ordering::Relaxed) && !sess.finished() {
        let ph = sess.snapshot().phase;
        if ph != last_phase { log(&format!("phase {:?}", ph)); push_mark(&format!("phase {:?}", ph)); last_phase = ph; }
        std::thread::sleep(Duration::from_millis(10));
    }
    let failed = matches!(sess.snapshot().phase, session::Phase::Failed(_));
    sess.stop();
    std::process::exit(if failed { 2 } else { 0 });
}
