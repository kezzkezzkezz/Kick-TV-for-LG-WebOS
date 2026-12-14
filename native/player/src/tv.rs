//! TV front end: SDL2 window + OSD (LG's SDL 2.0.10 fork), remote keys, and the NDL DirectMedia sink.
use crate::player::{self, Sink};
use crate::{log, monitor, now_ms, summary, Tune};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[repr(C)] #[derive(Clone, Copy)] struct Rect { x: c_int, y: c_int, w: c_int, h: c_int }
#[repr(C)] #[derive(Clone, Copy)] struct Color { r: u8, g: u8, b: u8, a: u8 }
#[repr(C)] struct Surface { flags: u32, format: *mut c_void, w: c_int, h: c_int }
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
    fn SDL_SetRenderDrawColor(r: *mut c_void, a: u8, b: u8, c: u8, d: u8) -> c_int;
    fn SDL_SetRenderDrawBlendMode(r: *mut c_void, m: c_int) -> c_int;
    fn SDL_RenderClear(r: *mut c_void) -> c_int;
    fn SDL_RenderFillRect(r: *mut c_void, rc: *const Rect) -> c_int;
    fn SDL_RenderCopy(r: *mut c_void, t: *mut c_void, s: *const Rect, d: *const Rect) -> c_int;
    fn SDL_RenderPresent(r: *mut c_void);
    fn SDL_CreateTextureFromSurface(r: *mut c_void, s: *mut Surface) -> *mut c_void;
    fn SDL_DestroyTexture(t: *mut c_void);
    fn SDL_FreeSurface(s: *mut Surface);
    fn SDL_PollEvent(e: *mut [u8; 64]) -> c_int;
    fn SDL_Delay(ms: u32);
    fn TTF_Init() -> c_int;
    fn TTF_OpenFont(p: *const c_char, s: c_int) -> *mut c_void;
    fn TTF_CloseFont(f: *mut c_void);
    fn TTF_RenderUTF8_Blended(f: *mut c_void, t: *const c_char, c: Color) -> *mut Surface;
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

fn cs(s: &str) -> CString { CString::new(s.replace('\0', "")).unwrap_or_default() }
fn sdl_err() -> String { unsafe { CStr::from_ptr(SDL_GetError()).to_string_lossy().into_owned() } }
fn ndl_err() -> String { unsafe { let p = NDL_DirectMediaGetError(); if p.is_null() { "?".into() } else { CStr::from_ptr(p).to_string_lossy().into_owned() } } }

static MARKS: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());
extern "C" fn ndl_cb(t: c_int, n: i64, s: *const c_char) {
    let sv = if s.is_null() { String::new() } else { unsafe { CStr::from_ptr(s).to_string_lossy().into_owned() } };
    log(&format!("NDL callback type=0x{:02x} num={} str={}", t, n, sv));
    let name = match t { 0x16 => "NDL load completed", 0x1a => "NDL playing (first frame)", _ => "" };
    if !name.is_empty() { MARKS.lock().unwrap().push((name.into(), now_ms())); }
}

struct NdlSink { total: Option<i64>, verr_logged: u32, aerr_logged: u32 }
impl Sink for NdlSink {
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

struct Text { tex: *mut c_void, w: c_int, h: c_int }
unsafe fn text(r: *mut c_void, f: *mut c_void, s: &str, c: Color) -> Option<Text> {
    if f.is_null() || s.is_empty() { return None; }
    let c_ = cs(s);
    let surf = TTF_RenderUTF8_Blended(f, c_.as_ptr(), c);
    if surf.is_null() { return None; }
    let (w, h) = ((*surf).w, (*surf).h);
    let tex = SDL_CreateTextureFromSurface(r, surf);
    SDL_FreeSurface(surf);
    if tex.is_null() { None } else { Some(Text { tex, w, h }) }
}
unsafe fn draw(r: *mut c_void, t: &Option<Text>, x: c_int, y: c_int) {
    if let Some(t) = t { SDL_RenderCopy(r, t.tex, std::ptr::null(), &Rect { x, y, w: t.w, h: t.h }); }
}
fn free(t: &mut Option<Text>) { if let Some(t) = t.take() { unsafe { SDL_DestroyTexture(t.tex) } } }

/// LG's SDL fork puts keysym.scancode at byte 20 and keysym.sym at 24 (upstream: 16 and 20).
fn key_of(ev: &[u8; 64]) -> (i32, i32) {
    (i32::from_ne_bytes([ev[20], ev[21], ev[22], ev[23]]), i32::from_ne_bytes([ev[24], ev[25], ev[26], ev[27]]))
}
pub fn is_back(sc: i32, sym: i32) -> bool { sc == 482 || sym == 0x4000010e || sym == 27 }

pub fn run(tune: Tune, stop: Arc<AtomicBool>, t0_ms: u64) -> i32 {
    MARKS.lock().unwrap().push(("process start".into(), t0_ms));
    let appid = std::env::var("APPID").unwrap_or_else(|_| "com.tvcontrol.nativeplayer".into());
    unsafe {
        SDL_SetHint(cs("SDL_WEBOS_ACCESS_POLICY_KEYS_BACK").as_ptr(), cs("true").as_ptr());
        SDL_SetHint(cs("SDL_WEBOS_ACCESS_POLICY_KEYS_EXIT").as_ptr(), cs("true").as_ptr());
        SDL_SetHint(cs("SDL_WEBOS_CURSOR_SLEEP_TIME").as_ptr(), cs("2000").as_ptr());
        if SDL_Init(0x20 | 0x4000) != 0 { log(&format!("SDL_Init failed: {}", sdl_err())); return 3; }
        let win = SDL_CreateWindow(cs("Kick").as_ptr(), 0, 0, 1920, 1080, 0x1 | 0x4);
        if win.is_null() { log(&format!("CreateWindow failed: {}", sdl_err())); SDL_Quit(); return 3; }
        let ren = SDL_CreateRenderer(win, -1, 0x2 | 0x4);
        if ren.is_null() { log(&format!("CreateRenderer failed: {}", sdl_err())); SDL_DestroyWindow(win); SDL_Quit(); return 3; }
        MARKS.lock().unwrap().push(("window ready".into(), now_ms()));
        TTF_Init();
        let font_big = TTF_OpenFont(cs("/usr/share/fonts/LG_Smart_UI-SemiBold.ttf").as_ptr(), 48);
        let font = TTF_OpenFont(cs("/usr/share/fonts/LG_Smart_UI-Regular.ttf").as_ptr(), 30);
        let white = Color { r: 255, g: 255, b: 255, a: 255 };
        let green = Color { r: 83, g: 252, b: 24, a: 255 };
        let mut title = text(ren, font_big, &format!("Kick  ·  {}", tune.slug), green);
        let mut status = text(ren, font, "Loading…", white);
        let present = |title: &Option<Text>, status: &Option<Text>, stats: &Option<Text>, osd: bool, video: bool| {
            SDL_SetRenderDrawBlendMode(ren, 0);
            if video { SDL_SetRenderDrawColor(ren, 0, 0, 0, 0) } else { SDL_SetRenderDrawColor(ren, 12, 14, 16, 255) };
            SDL_RenderClear(ren);
            if osd {
                SDL_SetRenderDrawColor(ren, 0, 0, 0, 170);
                SDL_RenderFillRect(ren, &Rect { x: 0, y: 900, w: 1920, h: 180 });
                SDL_SetRenderDrawBlendMode(ren, 1);
                SDL_SetRenderDrawColor(ren, 83, 252, 24, 255);
                SDL_RenderFillRect(ren, &Rect { x: 80, y: 930, w: 8, h: 56 });
                draw(ren, title, 110, 928);
                draw(ren, status, 110, 1000);
            }
            if stats.is_some() {
                SDL_SetRenderDrawBlendMode(ren, 0);
                SDL_SetRenderDrawColor(ren, 0, 0, 0, 170);
                SDL_RenderFillRect(ren, &Rect { x: 60, y: 60, w: 1800, h: 60 });
                SDL_SetRenderDrawBlendMode(ren, 1);
                draw(ren, stats, 80, 72);
            }
            SDL_RenderPresent(ren);
        };
        present(&title, &status, &None, true, false);

        // open the stream (daemon lookup, master playlist, fetch + demux threads)
        let mut marks = vec![];
        let opened = player::open(&tune, stop.clone(), &mut marks);
        MARKS.lock().unwrap().extend(marks);
        let (p, o) = match opened {
            Ok(x) => x,
            Err(e) => {
                log(&format!("open failed: {e}"));
                free(&mut status);
                status = text(ren, font, &format!("Can't play: {e}  (Back to exit)"), white);
                present(&title, &status, &None, true, false);
                let t = Instant::now();
                let mut ev = [0u8; 64];
                'w: while t.elapsed() < Duration::from_secs(20) && !stop.load(Ordering::Relaxed) {
                    while SDL_PollEvent(&mut ev) != 0 {
                        let ty = u32::from_ne_bytes([ev[0], ev[1], ev[2], ev[3]]);
                        if ty == 0x100 { break 'w; }
                        if ty == 0x300 { let (sc, sym) = key_of(&ev); log(&format!("KEY down scancode={sc} sym=0x{sym:x}")); if is_back(sc, sym) { break 'w; } }
                    }
                    SDL_Delay(50);
                }
                free(&mut title); free(&mut status);
                SDL_DestroyRenderer(ren); SDL_DestroyWindow(win); SDL_Quit();
                return 2;
            }
        };
        free(&mut status);
        let label = format!("{}  ·  {} {}x{}{}", o.variant.name, if o.title.is_empty() { "live" } else { "LIVE" }, o.variant.width, o.variant.height,
            if o.title.is_empty() { String::new() } else { format!("  ·  {}", o.title.chars().take(70).collect::<String>()) });
        status = text(ren, font, &label, white);

        // wait for the first decoded audio so NDL is loaded with the right PCM rate (Kick: 44.1 kHz)
        let tw = Instant::now();
        while p.stats.lock().unwrap().rate == 0 && tw.elapsed() < Duration::from_secs(6) && !stop.load(Ordering::Relaxed) { SDL_Delay(10); }
        let rate = { let r = p.stats.lock().unwrap().rate; if r == 0 { 44100 } else { r } };
        let r = NDL_DirectMediaInit(cs(&appid).as_ptr(), std::ptr::null());
        log(&format!("NDL_DirectMediaInit({appid}) -> {r} {}", if r != 0 { ndl_err() } else { "ok".into() }));
        let (fmt, lay, mode) = (cs("S16LE"), cs("interleaved"), cs("stereo"));
        let rate_enum = match rate { 48000 => 1, 44100 => 2, 32000 => 3, 24000 => 4, 22050 => 5, 16000 => 6, _ => 2 };
        let mut info = DataInfo { video: VideoInfo { width: o.variant.width, height: o.variant.height, vtype: 1, unknown1: 0 },
            audio: AudioInfo { pcm: PcmInfo { atype: 1, unknown1: 0, format: fmt.as_ptr(), layout: lay.as_ptr(), channel_mode: mode.as_ptr(), sample_rate: rate_enum } } };
        let r2 = NDL_DirectMediaLoad(&mut info, ndl_cb);
        log(&format!("NDL_DirectMediaLoad(h264 {}x{} + pcm {} Hz) -> {r2} {}", o.variant.width, o.variant.height, rate, if r2 != 0 { ndl_err() } else { "ok".into() }));
        MARKS.lock().unwrap().push(("NDL loaded".into(), now_ms()));
        let ndl_ok = r2 == 0;
        if ndl_ok {
            let z = [0u16; 8];
            NDL_DirectAudioPlay(z.as_ptr() as *const c_void, 4, 0);
        }

        let stats = p.stats.clone();
        let net = p.net.clone();
        let res = Arc::new(Mutex::new(vec![]));
        { let (s, n, st, r) = (stats.clone(), net.clone(), stop.clone(), res.clone()); std::thread::spawn(move || monitor(s, n, st, r)); }
        let marks_arc = Arc::new(Mutex::new(vec![]));
        let feeder = if ndl_ok {
            let (tune2, m2) = (tune.clone(), marks_arc.clone());
            Some(std::thread::Builder::new().name("feed".into()).spawn(move || {
                let mut sink = NdlSink { total: None, verr_logged: 0, aerr_logged: 0 };
                player::pace(&p, &mut sink, &tune2, &m2);
            }).unwrap())
        } else { None };

        let mut ev = [0u8; 64];
        let mut osd_until = Instant::now() + Duration::from_secs(5);
        let mut stats_on = false;
        let mut stats_tex: Option<Text> = None;
        let mut last_draw = Instant::now() - Duration::from_secs(1);
        let mut drawn_osd = true;
        let mut frames = 0u64;
        let mut back_seen = false;
        while !stop.load(Ordering::Relaxed) {
            while SDL_PollEvent(&mut ev) != 0 {
                let ty = u32::from_ne_bytes([ev[0], ev[1], ev[2], ev[3]]);
                match ty {
                    0x100 => { log("SDL_QUIT"); stop.store(true, Ordering::Relaxed); }
                    0x300 | 0x301 => {
                        let (sc, sym) = key_of(&ev);
                        log(&format!("KEY {} scancode={sc} sym=0x{sym:x}", if ty == 0x300 { "down" } else { "up" }));
                        if ty == 0x300 {
                            if is_back(sc, sym) { log(&format!("BACK (scancode {sc}, sym 0x{sym:x}) -> exit")); back_seen = true; stop.store(true, Ordering::Relaxed); }
                            else if sc == 40 { stats_on = !stats_on; if !stats_on { free(&mut stats_tex); } last_draw = Instant::now() - Duration::from_secs(1); }
                            else { osd_until = Instant::now() + Duration::from_secs(4); }
                        }
                    }
                    0x200 => log(&format!("window event {:02x?}", &ev[..24])),
                    _ => {}
                }
            }
            let osd = Instant::now() < osd_until || !ndl_ok;
            let need = (osd != drawn_osd) || (stats_on && last_draw.elapsed() >= Duration::from_millis(1000)) || (osd && last_draw.elapsed() >= Duration::from_millis(1000));
            if need {
                if stats_on {
                    let s = stats.lock().unwrap().clone();
                    let line = format!("{} {}x{}  fed {} frames  stalls {}  abuf {:.0} ms  vq {}  A/V {}  clock {}  ahead {:.1} s",
                        s.variant, s.width, s.height, s.fed_v, s.stalls, s.abuf_ms, s.vqueue, s.av_ms.map(|v| format!("{v:+.0} ms")).unwrap_or("-".into()), s.clock_src, s.buffered_ahead_ms as f64 / 1000.0);
                    free(&mut stats_tex);
                    stats_tex = text(ren, font, &line, white);
                }
                present(&title, &status, &stats_tex, osd, ndl_ok);
                drawn_osd = osd;
                last_draw = Instant::now();
                frames += 1;
            }
            SDL_Delay(20);
        }
        log(&format!("exit requested (back={back_seen}), ui redraws {frames}"));
        stop.store(true, Ordering::Relaxed);
        if let Some(f) = feeder { let _ = f.join(); }
        let mut all = MARKS.lock().unwrap().clone();
        all.extend(marks_arc.lock().unwrap().iter().cloned());
        all.sort_by_key(|m| m.1);
        let s = stats.lock().unwrap().clone();
        let n = net.lock().unwrap().clone();
        summary(t0_ms, &all, &s, &n, &res.lock().unwrap());
        if ndl_ok { log(&format!("NDL_DirectMediaUnload -> {}", NDL_DirectMediaUnload())); }
        NDL_DirectMediaQuit();
        free(&mut title); free(&mut status); free(&mut stats_tex);
        if !font.is_null() { TTF_CloseFont(font); }
        if !font_big.is_null() { TTF_CloseFont(font_big); }
        SDL_DestroyRenderer(ren); SDL_DestroyWindow(win); SDL_Quit();
        log("clean exit");
    }
    0
}
