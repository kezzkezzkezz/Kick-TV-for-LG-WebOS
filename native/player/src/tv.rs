//! TV front end: the kick-ui app shell drawn into one ARGB streaming texture (LG's SDL 2.0.10 fork), remote keys,
//! lifecycle (suspend/resume), and the NDL DirectMedia sink with an asynchronous start-up load.
use crate::life::{self, Life, Lifecycle};
use crate::player::{Ensure, Format, Sink};
use crate::session::{Phase, Session};
use crate::{log, now_ms, push_mark, Tune};
use kick_ui::app::{key_from_lg, Action, App, Key};
use kick_ui::canvas::Canvas;
use kick_ui::text::Fonts;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[repr(C)] #[derive(Clone, Copy)] struct VideoInfo { width: c_int, height: c_int, vtype: c_int, unknown1: c_int }
#[repr(C)] #[derive(Clone, Copy)] struct PcmInfo { atype: c_int, unknown1: c_int, format: *const c_char, layout: *const c_char, channel_mode: *const c_char, sample_rate: c_int }
#[repr(C)] #[derive(Clone, Copy)] union AudioInfo { atype: c_int, pcm: PcmInfo, padding: [u8; 32] }
#[repr(C)] struct DataInfo { video: VideoInfo, audio: AudioInfo }

extern "C" {
    fn SDL_Init(flags: u32) -> c_int;
    fn SDL_Quit();
    fn SDL_SetHint(n: *const c_char, v: *const c_char) -> c_int;
    fn SDL_GetError() -> *const c_char;
    fn SDL_CreateWindow(t: *const c_char, x: c_int, y: c_int, w: c_int, h: c_int, f: u32) -> *mut c_void;
    fn SDL_DestroyWindow(w: *mut c_void);
    fn SDL_CreateRenderer(w: *mut c_void, i: c_int, f: u32) -> *mut c_void;
    fn SDL_DestroyRenderer(r: *mut c_void);
    fn SDL_CreateTexture(r: *mut c_void, format: u32, access: c_int, w: c_int, h: c_int) -> *mut c_void;
    fn SDL_UpdateTexture(t: *mut c_void, rect: *const c_void, pixels: *const c_void, pitch: c_int) -> c_int;
    fn SDL_SetTextureBlendMode(t: *mut c_void, m: c_int) -> c_int;
    fn SDL_RenderCopy(r: *mut c_void, t: *mut c_void, s: *const c_void, d: *const c_void) -> c_int;
    fn SDL_RenderPresent(r: *mut c_void);
    fn SDL_DestroyTexture(t: *mut c_void);
    fn SDL_PollEvent(e: *mut [u8; 64]) -> c_int;
    fn SDL_Delay(ms: u32);
    fn NDL_DirectMediaInit(app_id: *const c_char, cb: *const c_void) -> c_int;
    fn NDL_DirectMediaQuit() -> c_int;
    fn NDL_DirectMediaGetError() -> *const c_char;
    fn NDL_DirectMediaLoad(d: *mut DataInfo, cb: extern "C" fn(c_int, i64, *const c_char)) -> c_int;
    fn NDL_DirectMediaUnload() -> c_int;
    fn NDL_DirectVideoPlay(b: *const c_void, s: u32, pts: i64) -> c_int;
    fn NDL_DirectAudioPlay(b: *const c_void, s: u32, pts: i64) -> c_int;
    fn NDL_DirectAudioGetAvailableBufferSize(avail: *mut c_int) -> c_int;
    fn NDL_DirectAudioGetTotalBufferSize(total: *mut c_int) -> c_int;
    fn NDL_DirectVideoGetRenderBufferLength(len: *mut c_int) -> c_int;
}

const PIXELFORMAT_ARGB8888: u32 = 0x1636_2004;
const TEXTUREACCESS_STREAMING: c_int = 1;

fn cs(s: &str) -> CString { CString::new(s.replace('\0', "")).unwrap_or_default() }
fn sdl_err() -> String { unsafe { CStr::from_ptr(SDL_GetError()).to_string_lossy().into_owned() } }
fn ndl_err() -> String { unsafe { let p = NDL_DirectMediaGetError(); if p.is_null() { "?".into() } else { CStr::from_ptr(p).to_string_lossy().into_owned() } } }

extern "C" fn ndl_cb(t: c_int, n: i64, s: *const c_char) {
    let sv = if s.is_null() { String::new() } else { unsafe { CStr::from_ptr(s).to_string_lossy().into_owned() } };
    log(&format!("NDL callback type=0x{:02x} num={} str={}", t, n, sv));
    match t { 0x16 => push_mark("NDL load completed"), 0x1a => push_mark("NDL playing (first frame)"), 0x17 => push_mark("NDL unloaded"), _ => {} }
}

// ---- NDL: one process-wide init, loads serialised by a lock ----
static NDL_LOCK: Mutex<bool> = Mutex::new(false); // true once NDL_DirectMediaInit succeeded
static APPID: Mutex<String> = Mutex::new(String::new());

fn ndl_load(f: Format) -> Result<Format, String> {
    let mut inited = NDL_LOCK.lock().unwrap();
    unsafe {
        if !*inited {
            let appid = APPID.lock().unwrap().clone();
            let t = Instant::now();
            let r = NDL_DirectMediaInit(cs(&appid).as_ptr(), std::ptr::null());
            log(&format!("NDL_DirectMediaInit({appid}) -> {r} {} in {} ms", if r != 0 { ndl_err() } else { "ok".into() }, t.elapsed().as_millis()));
            if r != 0 { return Err(format!("init {r}: {}", ndl_err())); }
            *inited = true;
        }
        let (fmt, lay, mode) = (cs("S16LE"), cs("interleaved"), cs("stereo"));
        let rate_enum = match f.rate { 48000 => 1, 44100 => 2, 32000 => 3, 24000 => 4, 22050 => 5, 16000 => 6, _ => 2 };
        let mut info = DataInfo { video: VideoInfo { width: f.w, height: f.h, vtype: 1, unknown1: 0 },
            audio: AudioInfo { pcm: PcmInfo { atype: 1, unknown1: 0, format: fmt.as_ptr(), layout: lay.as_ptr(), channel_mode: mode.as_ptr(), sample_rate: rate_enum } } };
        let t = Instant::now();
        let r = NDL_DirectMediaLoad(&mut info, ndl_cb);
        log(&format!("NDL_DirectMediaLoad(h264 {}x{} + pcm {} Hz) -> {r} {} in {} ms", f.w, f.h, f.rate, if r != 0 { ndl_err() } else { "ok".into() }, t.elapsed().as_millis()));
        if r != 0 { return Err(format!("load {r}: {}", ndl_err())); }
        push_mark("NDL loaded");
        let z = [0u16; 8];
        NDL_DirectAudioPlay(z.as_ptr() as *const c_void, 4, 0);
    }
    Ok(f)
}
fn ndl_unload() {
    let _g = NDL_LOCK.lock().unwrap();
    let t = Instant::now();
    let r = unsafe { NDL_DirectMediaUnload() };
    log(&format!("NDL_DirectMediaUnload -> {r} in {} ms", t.elapsed().as_millis()));
}

enum NdlState { Idle, Loading(JoinHandle<Result<Format, String>>), Loaded(Format), Failed(String) }

/// NDL sink. With preload, the load runs on its own thread from creation (in parallel with the network);
/// gate holds it back until the window exists.
struct NdlSink { st: NdlState, total: Option<i64>, verr_logged: u32, aerr_logged: u32 }
impl NdlSink {
    fn new(guess: Format, preload: bool, gate: Arc<AtomicBool>) -> NdlSink {
        let st = if preload {
            match std::thread::Builder::new().name("ndl-load".into()).spawn(move || {
                while !gate.load(Ordering::Relaxed) { std::thread::sleep(Duration::from_millis(5)); }
                push_mark("NDL preload start");
                ndl_load(guess)
            }) { Ok(h) => NdlState::Loading(h), Err(e) => NdlState::Failed(e.to_string()) }
        } else { NdlState::Idle };
        NdlSink { st, total: None, verr_logged: 0, aerr_logged: 0 }
    }
}
impl Sink for NdlSink {
    fn ensure(&mut self, f: Format) -> Ensure {
        if let NdlState::Loading(h) = &self.st { if !h.is_finished() { return Ensure::Pending; } }
        let st = std::mem::replace(&mut self.st, NdlState::Idle);
        let (next, res) = match st {
            NdlState::Loading(h) => match h.join().unwrap_or_else(|_| Err("load thread panicked".into())) {
                Ok(g) if g == f => (NdlState::Loaded(g), Ensure::Ready),
                Ok(g) => {
                    log(&format!("preloaded {}x{} {} Hz but the stream is {}x{} {} Hz: reloading", g.w, g.h, g.rate, f.w, f.h, f.rate));
                    ndl_unload();
                    match ndl_load(f) { Ok(x) => (NdlState::Loaded(x), Ensure::Reloaded), Err(e) => (NdlState::Failed(e.clone()), Ensure::Failed(e)) }
                }
                Err(e) => (NdlState::Failed(e.clone()), Ensure::Failed(e)),
            },
            NdlState::Idle => match ndl_load(f) { Ok(x) => (NdlState::Loaded(x), Ensure::Ready), Err(e) => (NdlState::Failed(e.clone()), Ensure::Failed(e)) },
            NdlState::Loaded(g) if g == f => (NdlState::Loaded(g), Ensure::Ready),
            NdlState::Loaded(_) => {
                ndl_unload();
                match ndl_load(f) { Ok(x) => (NdlState::Loaded(x), Ensure::Reloaded), Err(e) => (NdlState::Failed(e.clone()), Ensure::Failed(e)) }
            }
            NdlState::Failed(e) => (NdlState::Failed(e.clone()), Ensure::Failed(e)),
        };
        if res == Ensure::Reloaded { self.total = None; }
        self.st = next;
        res
    }
    fn video(&mut self, d: &[u8], pts: i64) -> bool {
        let r = unsafe { NDL_DirectVideoPlay(d.as_ptr() as *const c_void, d.len() as u32, pts) };
        if r != 0 && self.verr_logged < 10 { self.verr_logged += 1; log(&format!("NDL_DirectVideoPlay -> {r} ({})", ndl_err())); }
        r == 0
    }
    fn audio(&mut self, pcm: &[i16], pts: i64) -> bool {
        let r = unsafe { NDL_DirectAudioPlay(pcm.as_ptr() as *const c_void, (pcm.len() * 2) as u32, pts) };
        if r != 0 && self.aerr_logged < 10 { self.aerr_logged += 1; log(&format!("NDL_DirectAudioPlay -> {r} ({})", ndl_err())); }
        r == 0
    }
    fn audio_space(&mut self) -> Option<(i64, i64)> {
        if self.total.is_none() {
            let mut t: c_int = 0;
            if unsafe { NDL_DirectAudioGetTotalBufferSize(&mut t) } == 0 && t > 0 { self.total = Some(t as i64); log(&format!("NDL audio buffer total {t} bytes")); } else { return None; }
        }
        let mut a: c_int = 0;
        if unsafe { NDL_DirectAudioGetAvailableBufferSize(&mut a) } == 0 { Some((a as i64, self.total.unwrap())) } else { None }
    }
    fn video_queue(&mut self) -> Option<i32> {
        let mut l: c_int = 0;
        if unsafe { NDL_DirectVideoGetRenderBufferLength(&mut l) } == 0 { Some(l) } else { None }
    }
}
impl Drop for NdlSink {
    fn drop(&mut self) {
        match std::mem::replace(&mut self.st, NdlState::Idle) {
            NdlState::Loading(h) => { if let Ok(Ok(_)) = h.join() { ndl_unload(); } }
            NdlState::Loaded(_) => ndl_unload(),
            _ => {}
        }
    }
}

/// LG's SDL fork puts keysym.scancode at byte 20 and keysym.sym at 24 (upstream: 16 and 20).
fn key_of(ev: &[u8; 64]) -> (i32, i32) {
    (i32::from_ne_bytes([ev[20], ev[21], ev[22], ev[23]]), i32::from_ne_bytes([ev[24], ev[25], ev[26], ev[27]]))
}

/// Start playing a past stream (VOD) from start_ms.
fn start_vod_session(tune: &Tune, slug: &str, channel_id: u64, uuid: &str, start_ms: u64, t0_ms: u64, gate: &Arc<AtomicBool>) -> Session {
    log(&format!("play past stream {uuid} of {slug} from {:.0} s", start_ms as f64 / 1000.0));
    push_mark("vod play requested");
    let mut t = tune.clone();
    t.url = None;
    t.vod = Some(crate::hls::VodTarget { channel_id, uuid: uuid.to_string(), start_ms });
    let (preload, gate) = (t.preload, gate.clone());
    Session::start(t, slug, t0_ms, Box::new(move |guess| -> Box<dyn Sink> { Box::new(NdlSink::new(guess, preload, gate.clone())) }))
}

fn start_session(tune: &Tune, slug: &str, t0_ms: u64, gate: &Arc<AtomicBool>) -> Session {
    log(&format!("play {slug}"));
    push_mark("play requested");
    let (preload, gate) = (tune.preload, gate.clone());
    Session::start(tune.clone(), slug, t0_ms, Box::new(move |guess| -> Box<dyn Sink> { Box::new(NdlSink::new(guess, preload, gate.clone())) }))
}

/// Carry out a UI action on the playback session. Returns true when the app should exit.
fn apply_action(act: Action, session: &mut Option<Session>, app: &mut App, tune: &Tune, gate: &Arc<AtomicBool>, resume_slug: &mut Option<String>, dirty: &mut bool) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    match act {
        Action::None => {}
        Action::Redraw => *dirty = true,
        Action::Play(slug) => {
            if let Some(s) = session.take() { s.stop(); }
            *session = Some(start_session(tune, &slug, now_ms(), gate));
            *dirty = true;
        }
        Action::PlayVod => {
            if let Some(s) = session.take() { s.stop(); }
            if let Some(v) = app.player.vod.clone() {
                let cid = if v.vod.channel_id > 0 { v.vod.channel_id } else { app.data.find(&v.slug).map(|s| s.channel_id).unwrap_or(0) };
                *session = Some(start_vod_session(tune, &v.slug, cid, &v.vod.uuid, v.start_ms, now_ms(), gate));
            }
            *dirty = true;
        }
        Action::SeekVod => {
            if let (Some(s), Some(t)) = (session.as_ref(), app.player.seek_to) {
                if let Some(c) = s.snapshot().vod {
                    match c.seek(t) {
                        Some(base) => log(&format!("seek to {:.0} s (segment at {:.0} s)", t as f64 / 1000.0, base as f64 / 1000.0)),
                        None => log("seek ignored: playlist not loaded yet"),
                    }
                }
            }
            app.player.seek_to = None;
            *dirty = true;
        }
        Action::Pause(p) => {
            if let Some(c) = session.as_ref().and_then(|s| s.snapshot().vod) { c.paused.store(p, Relaxed); log(if p { "vod paused" } else { "vod resumed" }); }
            *dirty = true;
        }
        Action::Stop => { if let Some(s) = session.take() { log(&format!("stop {}", s.slug)); s.stop(); } *resume_slug = None; *dirty = true; }
        Action::Exit => { log("exit"); return true; }
    }
    false
}

/// Copy the session state into the player view. Returns true when something visible changed.
fn sync_player(app: &mut App, sess: &Session) -> bool {
    let sh = sess.snapshot();
    let before = (app.player.loading, app.player.error.clone(), app.player.status.clone(), app.player.stats.clone(), app.player.pos_ms, app.player.dur_ms, app.player.paused);
    match &sh.phase {
        Phase::Opening => { app.player.loading = true; app.player.status = "Connecting…".into(); }
        Phase::Starting => { app.player.loading = true; app.player.status = format!("{}  ·  starting", sh.label); }
        Phase::Playing => { app.player.loading = false; app.player.status = format!("{}  ·  live  ·  OK for stats  ·  Right: chat  ·  Back to return", sh.label); }
        Phase::Ended => { app.player.loading = false; app.player.error = Some(if app.player.vod.is_some() { "This past stream has finished.".into() } else { "The stream ended.".into() }); }
        Phase::Failed(e) => { app.player.loading = false; app.player.error = Some(e.clone()); }
    }
    if app.player.show_stats {
        if let Some(st) = &sh.stats {
            let s = st.lock().unwrap().clone();
            app.player.stats = Some(format!("{} {}x{}   fed {} frames   stalls {}   abuf {:.0} ms   vq {}   A/V {}   clock {}   ahead {:.1} s   reloads {}",
                s.variant, s.width, s.height, s.fed_v, s.stalls, s.abuf_ms, s.vqueue, s.av_ms.map(|v| format!("{v:+.0} ms")).unwrap_or("-".into()), s.clock_src, s.buffered_ahead_ms as f64 / 1000.0, s.reloads));
        }
    }
    if let (Some(_), Some(c)) = (&app.player.vod, &sh.vod) {
        use std::sync::atomic::Ordering::Relaxed;
        let d = c.dur_ms.load(Relaxed);
        if d > 0 { app.player.dur_ms = d; }
        // while a seek is waiting, keep showing the requested position
        if app.player.seek_to.is_none() && !app.player.loading { app.player.pos_ms = c.pos_ms.load(Relaxed); }
        if !app.player.loading { app.player.seek_to = None; }
        app.player.paused = c.paused.load(Relaxed);
        if matches!(sh.phase, Phase::Playing) {
            let t = |ms: u64| kick_ui::vod::fmt_dur(ms / 1000);
            app.player.status = format!("{}  ·  past stream  ·  {} / {}{}  ·  OK pause  ·  Left/Right seek  ·  Back to return", sh.label,
                t(app.player.pos_ms), t(app.player.dur_ms), if app.player.paused { "  ·  paused" } else { "" });
        }
    }
    before != (app.player.loading, app.player.error.clone(), app.player.status.clone(), app.player.stats.clone(), app.player.pos_ms, app.player.dur_ms, app.player.paused)
}

/// Loop phases, for finding stalls on the TV: each phase's slowest pass, and a log line for any pass over 300 ms
/// (once a key took 38 s to reach the screen while the UI itself rendered in 40 ms).
const PHASES: [&str; 6] = ["poll+handle", "apply", "render", "upload", "present", "delay"];
fn note(ph: &mut [f64; 6], i: usize, ms: f64) {
    if ms > ph[i] { ph[i] = ms; }
    if ms > 300.0 { log(&format!("SLOW {}: {ms:.0} ms", PHASES[i])); }
}

pub fn run(tune: Tune, stop: Arc<AtomicBool>, t0_ms: u64) -> i32 {
    push_mark("process start");
    *APPID.lock().unwrap() = std::env::var("APPID").unwrap_or_else(|_| "com.tvcontrol.nativeplayer".into());
    let gate = Arc::new(AtomicBool::new(false));
    // Real data: requests go to kick-daemon on worker threads (backend.rs); replies are applied each loop.
    let mut app = App::live();
    let backend = crate::backend::Backend::start(&tune.daemon);
    app.set_time(now_ms());
    // Deep link: start the session (network) before SDL init; the NDL load waits on the gate for the window.
    let mut session: Option<Session> = None;
    if !tune.slug.is_empty() {
        let _ = app.open_player(&tune.slug);
        session = Some(start_session(&tune, &tune.slug, t0_ms, &gate));
    }
    unsafe {
        SDL_SetHint(cs("SDL_WEBOS_ACCESS_POLICY_KEYS_BACK").as_ptr(), cs("true").as_ptr());
        SDL_SetHint(cs("SDL_WEBOS_ACCESS_POLICY_KEYS_EXIT").as_ptr(), cs("true").as_ptr());
        SDL_SetHint(cs("SDL_WEBOS_CURSOR_SLEEP_TIME").as_ptr(), cs("2000").as_ptr());
        if SDL_Init(0x20 | 0x4000) != 0 { log(&format!("SDL_Init failed: {}", sdl_err())); return 3; }
        let win = SDL_CreateWindow(cs("Kick").as_ptr(), 0, 0, 1920, 1080, 0x1 | 0x4);
        if win.is_null() { log(&format!("CreateWindow failed: {}", sdl_err())); SDL_Quit(); return 3; }
        let ren = SDL_CreateRenderer(win, -1, 0x2 | 0x4);
        if ren.is_null() { log(&format!("CreateRenderer failed: {}", sdl_err())); SDL_DestroyWindow(win); SDL_Quit(); return 3; }
        let tex = SDL_CreateTexture(ren, PIXELFORMAT_ARGB8888, TEXTUREACCESS_STREAMING, 1920, 1080);
        if tex.is_null() { log(&format!("CreateTexture failed: {}", sdl_err())); SDL_DestroyRenderer(ren); SDL_DestroyWindow(win); SDL_Quit(); return 3; }
        // No blending: the texture's straight-alpha pixels replace the graphics plane, so transparent areas show video.
        SDL_SetTextureBlendMode(tex, 0);
        push_mark("window ready");
        gate.store(true, Ordering::Relaxed);
        let tf = Instant::now();
        let mut fonts = match Fonts::load_default() { Ok(f) => f, Err(e) => { log(&format!("fonts: {e}")); SDL_DestroyTexture(tex); SDL_DestroyRenderer(ren); SDL_DestroyWindow(win); SDL_Quit(); return 3; } };
        log(&format!("fonts loaded in {} ms", tf.elapsed().as_millis()));
        let mut cv = Canvas::new(1920, 1080);
        let mut ev = [0u8; 64];
        let mut lc = Lifecycle::default();
        let mut resume_slug: Option<String> = None;
        let mut resume_vod: Option<u64> = None;
        let mut dirty = true;
        let mut osd_was = app.osd_visible();
        let mut last_sync = Instant::now() - Duration::from_secs(1);
        let (mut frames, mut render_ms_max, mut render_ms_sum) = (0u64, 0f64, 0f64);
        let mut first_frame = true;
        let mut script = tune.keys.as_deref().map(crate::keyscript::Script::new);
        if script.is_some() { log("key script active"); }
        let mut key_at: Option<Instant> = None;
        let mut chat_drawn = Instant::now();
        let (mut lat_n, mut lat_sum, mut lat_max) = (0u64, 0f64, 0f64);
        let mut ph = [0f64; 6];
        // Left/Right held on a past stream: after 600 ms the 10 s step becomes 60 s, then 60 s more every 500 ms
        let mut held: Option<(bool, Instant, Instant)> = None; // (right, pressed at, last long step)
                'main: while !stop.load(Ordering::Relaxed) {
            app.set_time(now_ms());
            let t_poll = Instant::now();
            while SDL_PollEvent(&mut ev) != 0 {
                let ty = u32::from_ne_bytes([ev[0], ev[1], ev[2], ev[3]]);
                let mut act = Action::None;
                match ty {
                    0x100 => { log("SDL_QUIT"); break 'main; }
                    0x300 => {
                        let (sc, sym) = key_of(&ev);
                        let k = key_from_lg(sc, sym);
                        log(&format!("KEY down scancode={sc} sym=0x{sym:x} -> {k:?}"));
                        if let Some(k) = k {
                            key_at = Some(Instant::now());
                            act = app.handle(k);
                            if app.playing_vod() && (k == Key::Left || k == Key::Right) && matches!(act, Action::SeekVod) {
                                let right = k == Key::Right;
                                if held.map(|h| h.0) != Some(right) { held = Some((right, Instant::now(), Instant::now())); }
                            } else if k != Key::Left && k != Key::Right { held = None; }
                        }
                    }
                    0x301 => {
                        let (sc, sym) = key_of(&ev);
                        if let (Some(k), Some((right, _, _))) = (key_from_lg(sc, sym), held) {
                            if (k == Key::Right && right) || (k == Key::Left && !right) { held = None; }
                        }
                    }
                    _ => {
                        let we = life::window_event_id(&ev);
                        if ty == life::SDL_WINDOWEVENT || (0x101..=0x106).contains(&ty) {
                            log(&format!("event type=0x{ty:x} window_event={we} raw={:02x?}", &ev[..24]));
                        }
                        match lc.on(ty, we) {
                            Some(Life::Suspend) => {
                                push_mark("suspend");
                                if let Some(s) = session.take() {
                                    log(&format!("suspend: stopping {} and unloading the decoder", s.slug));
                                    resume_slug = Some(s.slug.clone());
                                    resume_vod = s.snapshot().vod.map(|c| c.pos_ms.load(Ordering::Relaxed));
                                    s.stop();
                                    app.player.loading = true;
                                    app.player.status = "Paused".into();
                                }
                            }
                            Some(Life::Resume) => {
                                push_mark("resume");
                                if let (Some(slug), Some(p)) = (resume_slug.take(), app.playing().map(|s| s.to_string())) {
                                    if slug == p {
                                        match (resume_vod.take(), app.player.vod.clone()) {
                                            (Some(pos), Some(v)) => {
                                                let cid = if v.vod.channel_id > 0 { v.vod.channel_id } else { app.data.find(&v.slug).map(|s| s.channel_id).unwrap_or(0) };
                                                log(&format!("resume: restarting past stream at {:.0} s", pos as f64 / 1000.0));
                                                session = Some(start_vod_session(&tune, &slug, cid, &v.vod.uuid, pos, now_ms(), &gate));
                                            }
                                            _ => { log(&format!("resume: restarting {slug} at the live edge")); session = Some(start_session(&tune, &slug, now_ms(), &gate)); }
                                        }
                                    }
                                }
                                dirty = true;
                            }
                            None => {}
                        }
                    }
                }
                match apply_action(act, &mut session, &mut app, &tune, &gate, &mut resume_slug, &mut dirty) { true => break 'main, false => {} }
            }
            if let Some((right, at, last)) = held {
                if !app.playing_vod() { held = None; }
                else if at.elapsed() >= Duration::from_millis(600) && last.elapsed() >= Duration::from_millis(500) {
                    let act = app.vod_hold(right);
                    held = Some((right, at, Instant::now()));
                    if apply_action(act, &mut session, &mut app, &tune, &gate, &mut resume_slug, &mut dirty) { break 'main; }
                }
            }
            note(&mut ph, 0, t_poll.elapsed().as_secs_f64() * 1000.0);
            if let Some(sc) = script.as_mut() {
                if let Some(step) = sc.poll(Instant::now()) {
                    log(&format!("SCRIPT {step:?}"));
                    key_at = Some(Instant::now());
                    let act = match step { crate::keyscript::Step::Key(k) => app.handle(k), crate::keyscript::Step::Play(s) => app.open_player(&s), crate::keyscript::Step::Wait(_) => Action::None };
                    if apply_action(act, &mut session, &mut app, &tune, &gate, &mut resume_slug, &mut dirty) { break 'main; }
                }
            }
            if let Some(s) = &session {
                if last_sync.elapsed() >= Duration::from_millis(250) { last_sync = Instant::now(); if sync_player(&mut app, s) { dirty = true; } }
            }
            // daemon replies, images, chat; then hand new requests to the backend
            let t_apply = Instant::now();
            for _ in 0..64 {
                match backend.rx.try_recv() { Ok(r) => { if app.apply(r) { dirty = true; } } Err(_) => break }
            }
            note(&mut ph, 1, t_apply.elapsed().as_secs_f64() * 1000.0);
            // chat lines arrive in bursts: redraw at most 4 times a second for them
            if app.chat.dirty && app.playing().is_some() && chat_drawn.elapsed() >= Duration::from_millis(250) { app.chat.dirty = false; chat_drawn = Instant::now(); if app.chat.visible { dirty = true; } }
            for r in app.take_out() { backend.send(r); }
            let osd = app.osd_visible();
            if osd != osd_was { osd_was = osd; dirty = true; }
            if app.toast.is_some() { dirty |= app.set_time(now_ms()); }
            for r in app.take_out() { backend.send(r); }
            if dirty {
                let t = Instant::now();
                kick_ui::render::render(&app, &mut cv, &mut fonts);
                for w in app.imgs.take_wants() { backend.image(w); }
                let tr = t.elapsed().as_secs_f64() * 1000.0;
                note(&mut ph, 2, tr);
                let t_up = Instant::now();
                SDL_UpdateTexture(tex, std::ptr::null(), cv.px.as_ptr() as *const c_void, 1920 * 4);
                note(&mut ph, 3, t_up.elapsed().as_secs_f64() * 1000.0);
                let t_pr = Instant::now();
                SDL_RenderCopy(ren, tex, std::ptr::null(), std::ptr::null());
                SDL_RenderPresent(ren);
                note(&mut ph, 4, t_pr.elapsed().as_secs_f64() * 1000.0);
                let tt = t.elapsed().as_secs_f64() * 1000.0;
                if first_frame { first_frame = false; push_mark("first UI frame"); log(&format!("first UI frame: render {tr:.1} ms, total {tt:.1} ms")); }
                frames += 1; render_ms_sum += tt; render_ms_max = render_ms_max.max(tt);
                if let Some(k) = key_at.take() {
                    let l = k.elapsed().as_secs_f64() * 1000.0;
                    lat_n += 1; lat_sum += l; lat_max = lat_max.max(l);
                    log(&format!("key->present {l:.1} ms (render {tr:.1} ms)"));
                }
                dirty = false;
            }
            let t_d = Instant::now();
            SDL_Delay(16);
            note(&mut ph, 5, t_d.elapsed().as_secs_f64() * 1000.0);
        }
        log(&format!("slowest pass per phase (ms): {}", PHASES.iter().zip(ph.iter()).map(|(n, m)| format!("{n} {m:.0}")).collect::<Vec<_>>().join("  ")));
        if lat_n > 0 { log(&format!("key->present over {lat_n} keys: avg {:.1} ms, max {:.1} ms", lat_sum / lat_n as f64, lat_max)); }
        log(&format!("ui frames {frames}, avg {:.1} ms, max {:.1} ms (render + upload + present)", render_ms_sum / frames.max(1) as f64, render_ms_max));
        if let Some(s) = session.take() { s.stop(); }
        if *NDL_LOCK.lock().unwrap() { NDL_DirectMediaQuit(); }
        SDL_DestroyTexture(tex); SDL_DestroyRenderer(ren); SDL_DestroyWindow(win); SDL_Quit();
        log("clean exit");
    }
    let _ = Key::Ok;
    0
}
