//! Past streams (VODs) of a channel: parsing Kick's two list shapes, and display formatting.
//!
//! - kick.com/api/v2/channels/<slug>/videos (through kick-daemon /rpc/fetch): a JSON array; "duration" is in
//!   milliseconds; the per-video thumbnail is the channel's live thumbnail, and "source" is empty now.
//! - web.kick.com/api/v1/channels/<channelId>/videos: {"data":[...]}, "duration" in seconds, a signed
//!   per-video thumbnail, "id" is the video uuid. Used for the thumbnails (and as the list when v2 fails).
//! The playable HLS master of one past stream comes from
//! web.kick.com/api/v1/channels/<channelId>/videos/<uuid> ("recording_url").
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Vod {
    /// Video uuid (the id in kick.com/<slug>/videos/<uuid>).
    pub uuid: String,
    pub title: String,
    /// Signed thumbnail URL (web list), else the channel thumbnail.
    pub thumb: String,
    /// "YYYY-MM-DD HH:MM:SS" UTC (v2) or ISO "YYYY-MM-DDTHH:MM:SSZ" (web).
    pub start: String,
    pub duration_s: u64,
    pub views: u64,
    pub channel_id: u64,
    /// Still broadcasting: not a past stream, left out of the list.
    pub live: bool,
    /// "public", or e.g. subscriber-only.
    pub status: String,
    pub private: bool,
}

impl Vod {
    pub fn playable(&self) -> bool { !self.private && (self.status.is_empty() || self.status == "public") }
}

fn s(v: Option<&Value>) -> String { v.and_then(Value::as_str).unwrap_or("").to_string() }
fn n(v: Option<&Value>) -> u64 {
    match v { Some(Value::Number(x)) => x.as_u64().or_else(|| x.as_f64().map(|f| f.max(0.0) as u64)).unwrap_or(0), Some(Value::String(x)) => x.parse().unwrap_or(0), _ => 0 }
}
fn thumb(v: Option<&Value>) -> String {
    match v { Some(Value::String(x)) => x.clone(), Some(o) => { let a = s(o.get("src")); if a.is_empty() { s(o.get("url")) } else { a } } None => String::new() }
}

/// Parse either list shape. Live entries are dropped. Err when the JSON is neither shape.
pub fn parse_list(text: &str) -> Result<Vec<Vod>, String> {
    let j: Value = serde_json::from_str(text).map_err(|_| "bad video list".to_string())?;
    let (arr, web) = if let Some(a) = j.as_array() { (a, false) }
        else if let Some(a) = j.get("data").and_then(Value::as_array) { (a, true) }
        else { return Err(j.get("message").and_then(Value::as_str).filter(|m| !m.is_empty()).unwrap_or("no video list").to_string()) };
    let mut out = vec![];
    for x in arr {
        let v = if web {
            Vod {
                uuid: s(x.get("id")),
                title: s(x.get("title")),
                thumb: thumb(x.get("thumbnail")),
                start: s(x.get("start_time")),
                duration_s: n(x.get("duration")),
                views: n(x.get("viewer_count")),
                channel_id: n(x.get("channel").and_then(|c| c.get("id"))),
                live: x.get("is_live") == Some(&Value::Bool(true)),
                status: s(x.get("status")),
                private: false,
            }
        } else {
            let vid = x.get("video");
            let uuid = vid.map(|v| s(v.get("uuid"))).unwrap_or_default();
            Vod {
                uuid,
                title: s(x.get("session_title")),
                thumb: thumb(x.get("thumbnail")),
                start: { let a = s(x.get("start_time")); if a.is_empty() { s(x.get("created_at")) } else { a } },
                duration_s: n(x.get("duration")) / 1000,
                views: { let a = n(x.get("views")); if a > 0 { a } else { vid.map(|v| n(v.get("views"))).unwrap_or(0) } },
                channel_id: n(x.get("channel_id")),
                live: x.get("is_live") == Some(&Value::Bool(true)),
                status: vid.map(|v| s(v.get("status"))).unwrap_or_default(),
                private: vid.map(|v| v.get("is_private") == Some(&Value::Bool(true)) || v.get("is_pruned") == Some(&Value::Bool(true)) || !s(v.get("deleted_at")).is_empty()).unwrap_or(false),
            }
        };
        if v.live || v.uuid.is_empty() { continue; }
        out.push(v);
    }
    Ok(out)
}

/// Copy the signed per-video thumbnails from the web list into the v2 list (matched by uuid).
pub fn merge_thumbs(list: &mut [Vod], web: &[Vod]) {
    for v in list.iter_mut() {
        if let Some(w) = web.iter().find(|w| w.uuid == v.uuid) {
            if w.thumb.contains("/videos/") { v.thumb = w.thumb.clone(); }
            if v.views == 0 { v.views = w.views; }
        }
    }
}

/// recording_url from the web video detail reply, or why it can't play.
pub fn recording_url(text: &str) -> Result<String, String> {
    let j: Value = serde_json::from_str(text).map_err(|_| "bad video reply".to_string())?;
    let d = j.get("data").unwrap_or(&j);
    let status = s(d.get("status"));
    let url = s(d.get("recording_url"));
    if !url.is_empty() && url.starts_with("https://") { return Ok(url); }
    if !status.is_empty() && status != "public" { return Err(format!("This past stream is {status} on Kick.")); }
    Err("Kick didn't give a playback link for this past stream (it may be subscriber-only, private or expired).".into())
}

/// "1:02:03" or "12:34".
pub fn fmt_dur(sec: u64) -> String {
    let (h, m, s) = (sec / 3600, sec / 60 % 60, sec % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
/// "28 Dec 2026" from a Kick start time.
pub fn fmt_date(start: &str) -> String {
    let b = start.as_bytes();
    if b.len() < 10 { return start.to_string(); }
    let y = &start[0..4];
    let m: usize = start[5..7].parse().unwrap_or(0);
    let d: u32 = start[8..10].parse().unwrap_or(0);
    if m == 0 || m > 12 || d == 0 { return start.to_string(); }
    format!("{d} {} {y}", MONTHS[m - 1])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn v2_list_real_rayj() {
        let l = parse_list(include_str!("../fixtures/videos-v2-rayj.json")).unwrap();
        assert_eq!(l.len(), 29, "30 entries, the live one dropped");
        let v = &l[0];
        assert_eq!(v.uuid, "01a2becc-7c90-7486-963c-edb13e41dfb5");
        assert_eq!(v.duration_s, 5670);
        assert_eq!(v.views, 684);
        assert_eq!(v.channel_id, 47881351);
        assert!(v.playable());
        assert_eq!(fmt_date(&v.start), "28 Dec 2026");
    }
    #[test]
    fn web_list_real_rayj_and_thumb_merge() {
        let w = parse_list(include_str!("../fixtures/videos-web-rayj.json")).unwrap();
        assert_eq!(w.len(), 29);
        assert_eq!(w[0].duration_s, 5670);
        assert!(w[0].thumb.contains("/videos/01a2becc"));
        let mut l = parse_list(include_str!("../fixtures/videos-v2-rayj.json")).unwrap();
        merge_thumbs(&mut l, &w);
        assert!(l[0].thumb.contains("/videos/01a2becc") && l[0].thumb.contains("cwt="));
    }
    #[test]
    fn recording_and_formats() {
        let ok = r#"{"data":{"recording_url":"https://stream.kick.com/a/master.m3u8","status":"public"},"message":"Success"}"#;
        assert_eq!(recording_url(ok).unwrap(), "https://stream.kick.com/a/master.m3u8");
        assert!(recording_url(r#"{"data":{"recording_url":"","status":"subscriber_only"}}"#).unwrap_err().contains("subscriber_only"));
        assert!(recording_url(r#"{"data":{"recording_url":"","status":"public"}}"#).is_err());
        assert_eq!(fmt_dur(37664), "10:27:44");
        assert_eq!(fmt_dur(754), "12:34");
        assert_eq!(fmt_date("2026-12-28T22:36:42Z"), "28 Dec 2026");
        assert!(parse_list(r#"{"error":"Not Found","message":"Channel not found.","status":404}"#).is_err());
    }
}
