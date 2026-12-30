//! HLS: master/media playlist parsing, the live refresh loop, and channel lookup through kick-daemon.
use crate::log;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq)]
pub struct Variant { pub url: String, pub name: String, pub width: i32, pub height: i32, pub bandwidth: u64, pub fps: f32 }

#[derive(Debug, Clone, PartialEq)]
pub struct MediaSeg { pub seq: u64, pub url: String, pub dur: f32, pub discont: bool }

#[derive(Debug, Default, PartialEq)]
pub struct Media { pub target: f32, pub seq0: u64, pub segs: Vec<MediaSeg>, pub ended: bool }

pub fn resolve(base: &str, u: &str) -> String {
    if u.starts_with("http://") || u.starts_with("https://") { return u.to_string(); }
    let scheme_end = base.find("://").map(|i| i + 3).unwrap_or(0);
    if u.starts_with('/') {
        let host_end = base[scheme_end..].find('/').map(|i| i + scheme_end).unwrap_or(base.len());
        return format!("{}{}", &base[..host_end], u);
    }
    let path = base.split('?').next().unwrap_or(base);
    let dir = &path[..path.rfind('/').map(|i| i + 1).unwrap_or(path.len())];
    format!("{dir}{u}")
}

fn attr<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let mut rest = line.split_once(':')?.1;
    while !rest.is_empty() {
        let (k, after) = rest.split_once('=')?;
        let (v, next) = if let Some(s) = after.strip_prefix('"') {
            let e = s.find('"')?;
            (&s[..e], s[e + 1..].trim_start_matches(','))
        } else {
            match after.find(',') { Some(e) => (&after[..e], &after[e + 1..]), None => (after, "") }
        };
        if k.trim() == key { return Some(v); }
        rest = next;
    }
    None
}

pub fn parse_master(base: &str, text: &str) -> Vec<Variant> {
    let mut out = vec![];
    let mut pending: Option<(String, i32, i32, u64, f32)> = None;
    let mut names = std::collections::HashMap::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with("#EXT-X-MEDIA:") && attr(line, "TYPE") == Some("VIDEO") {
            if let (Some(g), Some(n)) = (attr(line, "GROUP-ID"), attr(line, "NAME")) { names.insert(g.to_string(), n.to_string()); }
        } else if line.starts_with("#EXT-X-STREAM-INF:") {
            let (w, h) = attr(line, "RESOLUTION").and_then(|r| r.split_once('x')).map(|(a, b)| (a.parse().unwrap_or(0), b.parse().unwrap_or(0))).unwrap_or((0, 0));
            let bw = attr(line, "BANDWIDTH").and_then(|b| b.parse().ok()).unwrap_or(0);
            let fps = attr(line, "FRAME-RATE").and_then(|b| b.parse().ok()).unwrap_or(0.0);
            let name = attr(line, "VIDEO").and_then(|g| names.get(g).cloned()).unwrap_or_else(|| format!("{h}p"));
            pending = Some((name, w, h, bw, fps));
        } else if !line.is_empty() && !line.starts_with('#') {
            if let Some((name, width, height, bandwidth, fps)) = pending.take() {
                out.push(Variant { url: resolve(base, line), name, width, height, bandwidth, fps });
            }
        }
    }
    out
}

pub fn parse_media(base: &str, text: &str) -> Media {
    let mut m = Media { target: 2.0, ..Default::default() };
    let mut dur = 0.0f32;
    let mut disc = false;
    let mut seq = 0u64;
    for line in text.lines().map(str::trim) {
        if let Some(v) = line.strip_prefix("#EXT-X-TARGETDURATION:") { m.target = v.parse().unwrap_or(2.0); }
        else if let Some(v) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") { m.seq0 = v.parse().unwrap_or(0); seq = m.seq0; }
        else if let Some(v) = line.strip_prefix("#EXTINF:") { dur = v.split(',').next().and_then(|d| d.parse().ok()).unwrap_or(2.0); }
        else if line == "#EXT-X-DISCONTINUITY" { disc = true; }
        else if line == "#EXT-X-ENDLIST" { m.ended = true; }
        else if !line.is_empty() && !line.starts_with('#') {
            m.segs.push(MediaSeg { seq, url: resolve(base, line), dur, discont: disc });
            seq += 1;
            disc = false;
        }
    }
    m
}

/// Pick the variant whose height is closest to (and not above) the wanted height; prefer higher fps.
pub fn pick(vs: &[Variant], want_h: i32) -> Option<&Variant> {
    vs.iter().filter(|v| v.height <= want_h && v.height > 0)
        .max_by(|a, b| (a.height, (a.fps * 10.0) as i32, a.bandwidth).cmp(&(b.height, (b.fps * 10.0) as i32, b.bandwidth)))
        .or_else(|| vs.iter().min_by_key(|v| v.height))
}

pub fn host_of(u: &str) -> &str {
    let s = u.find("://").map(|i| i + 3).unwrap_or(0);
    let e = u[s..].find(['/', '?']).map(|i| i + s).unwrap_or(u.len());
    &u[s..e]
}

/// POST /rpc/channel to kick-daemon on 127.0.0.1:8787 and return (playbackUrl, live, title).
pub fn daemon_channel(daemon: &str, slug: &str) -> Result<(String, bool, String), String> {
    let body = format!("{{\"slug\":\"{}\"}}", slug.replace(['"', '\\'], ""));
    let mut s = std::net::TcpStream::connect(daemon).map_err(|e| format!("daemon connect: {e}"))?;
    s.set_read_timeout(Some(Duration::from_secs(20))).ok();
    write!(s, "POST /rpc/channel HTTP/1.1\r\nHost: {daemon}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).map_err(|e| e.to_string())?;
    let mut resp = String::new();
    s.read_to_string(&mut resp).map_err(|e| format!("daemon read: {e}"))?;
    let json = resp.split_once("\r\n\r\n").map(|x| x.1).unwrap_or("");
    let json = if resp.to_ascii_lowercase().contains("transfer-encoding: chunked") { dechunk(json) } else { json.to_string() };
    if !json.contains("\"ok\":true") {
        let err = json_str(&json, "error").unwrap_or_else(|| "daemon error".into());
        return Err(err);
    }
    let url = json_str(&json, "playbackUrl").unwrap_or_default();
    let live = json.contains("\"live\":true");
    Ok((url, live, json_str(&json, "title").unwrap_or_default()))
}

fn dechunk(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some((len, after)) = rest.split_once("\r\n") {
        let n = usize::from_str_radix(len.trim(), 16).unwrap_or(0);
        if n == 0 || after.len() < n { break; }
        out.push_str(&after[..n]);
        rest = after[n..].trim_start_matches("\r\n");
    }
    out
}

/// Minimal JSON string field reader (handles \" \\ \/ and \uXXXX escapes).
pub fn json_str(j: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\":\"");
    let start = j.find(&pat)? + pat.len();
    let mut out = String::new();
    let mut it = j[start..].chars();
    while let Some(c) = it.next() {
        match c {
            '"' => return Some(out),
            '\\' => match it.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'u' => {
                    let h: String = it.by_ref().take(4).collect();
                    out.push(u32::from_str_radix(&h, 16).ok().and_then(char::from_u32).unwrap_or('?'));
                }
                o => out.push(o),
            },
            c => out.push(c),
        }
    }
    None
}

/// A past stream to play: Kick channel id + video uuid, and where to start (ms).
#[derive(Clone, Debug, PartialEq)]
pub struct VodTarget { pub channel_id: u64, pub uuid: String, pub start_ms: u64 }

/// Shared VOD playback state between the session, the fetch thread and the UI.
pub struct VodCtl {
    pub paused: AtomicBool,
    /// Index of the segment to jump to (a seek inside the loaded playlist), usize::MAX = none.
    pub jump: std::sync::atomic::AtomicUsize,
    /// Segment a seek asked for; read by the session, which reloads the decoder there.
    pub seek_seg: std::sync::atomic::AtomicUsize,
    /// Generation of the fetch position: bumped on every jump so stale queued segments are dropped.
    pub gen: std::sync::atomic::AtomicUsize,
    pub pos_ms: std::sync::atomic::AtomicU64,
    pub dur_ms: std::sync::atomic::AtomicU64,
    /// Media time (ms) of the segment the current generation started at.
    pub base_ms: std::sync::atomic::AtomicU64,
    pub ended: AtomicBool,
    pub starts: Mutex<Vec<u64>>,
}
impl Default for VodCtl {
    fn default() -> Self {
        VodCtl { paused: AtomicBool::new(false), jump: std::sync::atomic::AtomicUsize::new(usize::MAX), gen: std::sync::atomic::AtomicUsize::new(0), seek_seg: std::sync::atomic::AtomicUsize::new(usize::MAX),
            pos_ms: Default::default(), dur_ms: Default::default(), base_ms: Default::default(), ended: AtomicBool::new(false), starts: Mutex::new(vec![]) }
    }
}
impl VodCtl {
    /// Ask the fetch thread to continue from the segment containing ms. Returns that segment's start.
    pub fn seek(&self, ms: u64) -> Option<u64> {
        let starts = self.starts.lock().unwrap();
        if starts.is_empty() { return None; }
        let dur = self.dur_ms.load(Ordering::Relaxed);
        let ms = if dur > 0 { ms.min(dur.saturating_sub(1000)) } else { ms };
        let i = starts.iter().rposition(|s| *s <= ms).unwrap_or(0);
        let base = starts[i];
        self.gen.fetch_add(1, Ordering::Relaxed);
        self.base_ms.store(base, Ordering::Relaxed);
        self.pos_ms.store(base, Ordering::Relaxed);
        self.jump.store(i, Ordering::Relaxed);
        self.seek_seg.store(i, Ordering::Relaxed);
        Some(base)
    }
}

/// Look up the HLS master of a past stream: web.kick.com/api/v1/channels/<id>/videos/<uuid> -> recording_url.
/// (kick.com/api/v2/channels/<slug>/videos no longer fills "source".)
pub fn vod_recording_url(agent: &ureq::Agent, t: &VodTarget) -> Result<String, String> {
    if t.channel_id == 0 || t.uuid.is_empty() || !t.uuid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') { return Err("bad video id".into()); }
    let url = format!("https://web.kick.com/api/v1/channels/{}/videos/{}", t.channel_id, t.uuid);
    let body = get(agent, &url, 1 << 20).map_err(|e| if e.contains("404") { "This past stream is no longer on Kick.".to_string() } else { e })?;
    kick_ui::vod::recording_url(&String::from_utf8_lossy(&body))
}

/// Index of the segment containing ms, and that segment's start (ms).
pub fn segment_at(segs: &[MediaSeg], ms: u64) -> (usize, u64) {
    let mut t = 0f64;
    for (i, s) in segs.iter().enumerate() {
        let end = t + s.dur as f64 * 1000.0;
        if (ms as f64) < end { return (i, t.round() as u64); }
        t = end;
    }
    let last = segs.len().saturating_sub(1);
    let start: f64 = segs.iter().take(last).map(|s| s.dur as f64 * 1000.0).sum();
    (last, start.round() as u64)
}

pub fn total_ms(segs: &[MediaSeg]) -> u64 { (segs.iter().map(|s| s.dur as f64).sum::<f64>() * 1000.0).round() as u64 }

fn starts_of(segs: &[MediaSeg]) -> Vec<u64> {
    let mut t = 0f64; let mut v = vec![];
    for s in segs { v.push(t.round() as u64); t += s.dur as f64 * 1000.0; }
    v
}

/// VOD fetch: the playlist is complete (ENDLIST), so load it once and download segments in order from the
/// start segment, following jumps (seeks) requested through ctl.
pub fn run_vod_fetch(agent: ureq::Agent, media_url: String, start_ms: u64, tx: SyncSender<Seg>, stop: Arc<AtomicBool>, stats: Arc<Mutex<NetStats>>, ctl: Arc<VodCtl>) {
    let mut m = None;
    for attempt in 0..5 {
        if stop.load(Ordering::Relaxed) { return; }
        match get(&agent, &media_url, 8 << 20) {
            Ok(b) => { m = Some(parse_media(&media_url, &String::from_utf8_lossy(&b))); break; }
            Err(e) => { stats.lock().unwrap().errors += 1; log(&format!("vod playlist error ({attempt}): {e}")); std::thread::sleep(Duration::from_millis(800)); }
        }
    }
    let Some(m) = m else { log("vod playlist failing, giving up"); return };
    if m.segs.is_empty() { log("vod playlist has no segments"); return; }
    ctl.dur_ms.store(total_ms(&m.segs), Ordering::Relaxed);
    *ctl.starts.lock().unwrap() = starts_of(&m.segs);
    let (mut i, base) = segment_at(&m.segs, start_ms);
    ctl.base_ms.store(base, Ordering::Relaxed);
    ctl.pos_ms.store(base, Ordering::Relaxed);
    log(&format!("vod playlist: {} segs, {:.0} s, endlist {}, starting at segment {} ({:.0} s)", m.segs.len(), total_ms(&m.segs) as f64 / 1000.0, m.ended, i, base as f64 / 1000.0));
    let mut fails = 0;
    while !stop.load(Ordering::Relaxed) {
        let j = ctl.jump.swap(usize::MAX, Ordering::Relaxed);
        if j != usize::MAX { i = j.min(m.segs.len() - 1); ctl.ended.store(false, Ordering::Relaxed); log(&format!("vod seek: continuing at segment {i}")); }
        if i >= m.segs.len() {
            ctl.ended.store(true, Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(100));
            // stay alive so a seek back after the end still works
            continue;
        }
        let sg = &m.segs[i];
        let gen = ctl.gen.load(Ordering::Relaxed);
        let ts = Instant::now();
        match get(&agent, &sg.url, 64 << 20) {
            Ok(data) => {
                fails = 0;
                let dl_ms = ts.elapsed().as_millis() as u64;
                { let mut s = stats.lock().unwrap(); s.segs += 1; s.bytes += data.len() as u64; s.dl_ms += dl_ms; s.last_seq = sg.seq; }
                if ctl.gen.load(Ordering::Relaxed) != gen { continue; } // seeked while downloading
                // a full queue while paused must not hide a later seek: retry, watching for jumps
                let mut seg = Some(Seg { seq: sg.seq, data, discont: sg.discont, dl_ms, gen });
                let mut jumped = false;
                while let Some(x) = seg.take() {
                    if stop.load(Ordering::Relaxed) { return; }
                    if ctl.gen.load(Ordering::Relaxed) != gen { jumped = true; break; }
                    match tx.try_send(x) {
                        Ok(()) => {}
                        Err(std::sync::mpsc::TrySendError::Full(x)) => { seg = Some(x); std::thread::sleep(Duration::from_millis(50)); }
                        Err(_) => return,
                    }
                }
                if !jumped { i += 1; }
            }
            Err(e) => {
                fails += 1;
                stats.lock().unwrap().errors += 1;
                log(&format!("vod segment {} error ({fails}): {e}", sg.seq));
                if fails > 10 { log("vod segment failing, giving up"); return; }
                std::thread::sleep(Duration::from_millis(700));
            }
        }
    }
}

pub struct Seg { pub seq: u64, pub data: Vec<u8>, pub discont: bool, pub dl_ms: u64, pub gen: usize }

#[derive(Default, Clone)]
pub struct NetStats { pub reloads: u64, pub segs: u64, pub bytes: u64, pub dl_ms: u64, pub seq_gaps: u64, pub errors: u64, pub stale_reloads: u64, pub last_seq: u64, pub edge_seq: u64 }

pub fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(6))
        .timeout_read(Duration::from_secs(10))
        .user_agent(concat!("Mozilla/5.0 (Web0S; Linux/SmartTV) KickTV-native/", env!("CARGO_PKG_VERSION")))
        .build()
}

pub fn get(agent: &ureq::Agent, url: &str, max: u64) -> Result<Vec<u8>, String> {
    let r = agent.get(url).set("Origin", "https://kick.com").set("Referer", "https://kick.com/").call().map_err(|e| match e {
        ureq::Error::Status(c, _) => format!("HTTP {c} from {}", host_of(url)),
        ureq::Error::Transport(t) => format!("transport {} ({})", t.kind(), host_of(url)),
    })?;
    let mut v = Vec::with_capacity(1 << 20);
    r.into_reader().take(max).read_to_end(&mut v).map_err(|e| format!("read: {e}"))?;
    Ok(v)
}

/// Live refresh loop: reload the media playlist about once per segment, fetch each new segment once, in order.
/// Starts `start_back` segments behind the live edge.
pub fn run_fetch(agent: ureq::Agent, media_url: String, start_back: usize, tx: SyncSender<Seg>, stop: Arc<AtomicBool>, stats: Arc<Mutex<NetStats>>) {
    let mut next: Option<u64> = None;
    let mut fails = 0;
    while !stop.load(Ordering::Relaxed) {
        let t0 = Instant::now();
        let m = match get(&agent, &media_url, 2 << 20).map(|b| parse_media(&media_url, &String::from_utf8_lossy(&b))) {
            Ok(m) => { fails = 0; m }
            Err(e) => {
                fails += 1;
                stats.lock().unwrap().errors += 1;
                log(&format!("playlist error ({fails}): {e}"));
                if fails > 20 { log("playlist failing, giving up"); break; }
                std::thread::sleep(Duration::from_millis(1000));
                continue;
            }
        };
        let mut new = 0;
        {
            let mut s = stats.lock().unwrap();
            s.reloads += 1;
            s.edge_seq = m.segs.last().map(|x| x.seq).unwrap_or(0);
        }
        if next.is_none() && !m.segs.is_empty() {
            let i = m.segs.len().saturating_sub(start_back.max(1));
            next = Some(m.segs[i].seq);
            log(&format!("playlist: {} segs (seq {}..{}), target {}s, starting at seq {}", m.segs.len(), m.seq0, m.seq0 + m.segs.len() as u64 - 1, m.target, m.segs[i].seq));
        }
        for sg in &m.segs {
            if stop.load(Ordering::Relaxed) { return; }
            let n = next.unwrap();
            if sg.seq < n { continue; }
            if sg.seq > n {
                stats.lock().unwrap().seq_gaps += sg.seq - n;
                log(&format!("sequence gap: wanted {n}, oldest available {}", sg.seq));
            }
            let ts = Instant::now();
            match get(&agent, &sg.url, 32 << 20) {
                Ok(data) => {
                    let dl_ms = ts.elapsed().as_millis() as u64;
                    {
                        let mut s = stats.lock().unwrap();
                        s.segs += 1; s.bytes += data.len() as u64; s.dl_ms += dl_ms; s.last_seq = sg.seq;
                    }
                    if tx.send(Seg { seq: sg.seq, data, discont: sg.discont || sg.seq > n, dl_ms, gen: 0 }).is_err() { return; }
                    new += 1;
                    next = Some(sg.seq + 1);
                }
                Err(e) => {
                    stats.lock().unwrap().errors += 1;
                    log(&format!("segment {} error: {e}", sg.seq));
                    break; // retry on the next reload
                }
            }
        }
        if m.ended { log("playlist ended (stream offline)"); break; }
        if new == 0 { stats.lock().unwrap().stale_reloads += 1; }
        // Reload roughly once per segment duration; sooner when the playlist was stale.
        let seg = m.segs.last().map(|s| s.dur).unwrap_or(m.target).max(0.5);
        let wait = if new == 0 { Duration::from_secs_f32(seg / 2.0) } else { Duration::from_secs_f32(seg) };
        let el = t0.elapsed();
        if el < wait { std::thread::sleep(wait - el); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const MASTER: &str = "#EXTM3U\n#EXT-X-MEDIA:TYPE=VIDEO,GROUP-ID=\"chunked\",NAME=\"1080p60\",AUTOSELECT=YES,DEFAULT=YES\n#EXT-X-STREAM-INF:BANDWIDTH=8955360,RESOLUTION=1920x1080,CODECS=\"avc1.64002A,mp4a.40.2\",VIDEO=\"chunked\",FRAME-RATE=60.000\nhttps://a.example/1080.m3u8\n#EXT-X-MEDIA:TYPE=VIDEO,GROUP-ID=\"720p60\",NAME=\"720p60\"\n#EXT-X-STREAM-INF:BANDWIDTH=3422999,RESOLUTION=1280x720,CODECS=\"avc1.4D401F,mp4a.40.2\",VIDEO=\"720p60\",FRAME-RATE=60.000\nv/720.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=630000,RESOLUTION=640x360,FRAME-RATE=30.000\n/360.m3u8\n";
    #[test]
    fn master() {
        let v = parse_master("https://h.example/api/x.m3u8?token=t", MASTER);
        assert_eq!(v.len(), 3);
        assert_eq!((v[0].name.as_str(), v[0].width, v[0].height), ("1080p60", 1920, 1080));
        assert_eq!(v[1].url, "https://h.example/api/v/720.m3u8");
        assert_eq!(v[2].url, "https://h.example/360.m3u8");
        assert_eq!(pick(&v, 1080).unwrap().height, 1080);
        assert_eq!(pick(&v, 720).unwrap().height, 720);
        assert_eq!(pick(&v, 100).unwrap().height, 360);
    }
    #[test]
    fn media() {
        let t = "#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXT-X-MEDIA-SEQUENCE:17078\n#EXTINF:2.000,live\nhttps://s/1.ts\n#EXT-X-DISCONTINUITY\n#EXTINF:2.000,live\nhttps://s/2.ts\n#EXT-X-PREFETCH:https://s/3.ts\n";
        let m = parse_media("https://s/p.m3u8", t);
        assert_eq!(m.segs.len(), 2);
        assert_eq!((m.segs[1].seq, m.segs[1].discont, m.segs[0].discont), (17079, true, false));
        assert_eq!(m.target, 6.0);
    }
    #[test]
    fn real_vod_playlist_is_complete_and_seekable() {
        let t = include_str!("../fixtures/vod-720p60-xqc.m3u8");
        let m = parse_media("https://stream.kick.com/x/720p60/playlist.m3u8", t);
        assert!(m.ended, "VOD playlist has ENDLIST");
        assert!(m.segs.len() > 3000);
        assert_eq!(m.segs[1].url, "https://stream.kick.com/x/720p60/1.ts");
        let total = total_ms(&m.segs);
        assert!((total as i64 - 37_665_000).abs() < 5_000, "total {total}");
        assert_eq!(segment_at(&m.segs, 0), (0, 0));
        let (i, base) = segment_at(&m.segs, 1_800_000);
        assert!(i > 0 && base <= 1_800_000 && 1_800_000 - base < 12_000);
        assert_eq!(segment_at(&m.segs, total + 10_000).0, m.segs.len() - 1);
        let c = VodCtl::default();
        assert_eq!(c.seek(5_000), None, "no playlist yet");
        *c.starts.lock().unwrap() = starts_of(&m.segs);
        c.dur_ms.store(total, Ordering::Relaxed);
        let b = c.seek(1_800_000).unwrap();
        assert_eq!(c.seek_seg.load(Ordering::Relaxed), i);
        assert_eq!(b, base);
        c.seek(total + 60_000);
        assert!(c.seek_seg.load(Ordering::Relaxed) >= m.segs.len() - 2, "seek past the end clamps to the end");
    }

    #[test]
    fn json() {
        let j = r#"{"ok":true,"title":"caf\u00e9 \"x\"","playbackUrl":"https:\/\/h\/a.m3u8?token=x"}"#;
        assert_eq!(json_str(j, "playbackUrl").unwrap(), "https://h/a.m3u8?token=x");
        assert_eq!(json_str(j, "title").unwrap(), "café \"x\"");
        assert_eq!(host_of("https://h.example:443/x?y"), "h.example:443");
    }
}
