//! kick.com session_token: followed-channel sync and follow/unfollow. The token is only ever sent to kick.com.
use crate::kick::{enc, Req};
use crate::state::AppState;
use crate::util::{self, truthy};
use reqwest::Method;
use serde_json::{json, Value};

/// decodeURIComponent, falling back to the input when it is malformed (like the try/catch in service.js).
pub fn decode_uri_component(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok());
            match hex {
                Some(v) => {
                    out.push(v);
                    i += 3;
                }
                None => return s.to_string(),
            }
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

pub fn session_headers(token: &str) -> Vec<(String, String)> {
    let dec = decode_uri_component(token.trim());
    vec![("Authorization".into(), format!("Bearer {dec}")), ("Cookie".into(), format!("session_token={}", enc(&dec))), ("X-XSRF-TOKEN".into(), dec)]
}

/// Pull (slug, name) pairs out of one page of /api/v2/channels/followed, plus the next cursor.
pub fn parse_followed_page(j: &Value) -> (Vec<(String, Value)>, Option<String>) {
    let empty = Vec::new();
    let list = match j {
        Value::Array(a) => a,
        _ => ["channels", "data"].iter().find_map(|k| j.get(*k).filter(|v| truthy(Some(v)))).and_then(Value::as_array).unwrap_or(&empty),
    };
    let null = Value::Null;
    let mut out = Vec::new();
    for c in list {
        let slug = [c.get("channel_slug"), c.get("slug"), c.get("channel").and_then(|x| x.get("slug"))].into_iter().flatten().find(|v| truthy(Some(v)));
        if let Some(slug) = slug {
            let slug_s = util::js_string(Some(slug)).to_lowercase();
            let user = c.get("user").unwrap_or(&null);
            let name = [c.get("user_username"), user.get("username")].into_iter().flatten().find(|v| truthy(Some(v))).cloned().unwrap_or_else(|| slug.clone());
            out.push((slug_s, name));
        }
    }
    let next = [j.get("nextCursor"), j.get("next_cursor"), j.get("meta").and_then(|m| m.get("next_cursor"))].into_iter().flatten().find(|v| truthy(Some(v))).map(|v| util::js_string(Some(v)));
    let next = if list.is_empty() { None } else { next };
    (out, next)
}

pub async fn sync(s: &AppState) -> Result<usize, String> {
    let token = s.lock().data.session_token.clone();
    if token.is_empty() {
        return Err("Paste your kick.com session token first".into());
    }
    let headers = session_headers(&token);
    let mut all: Vec<(String, Value)> = Vec::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    let result: Result<(), String> = loop {
        let path = format!("/api/v2/channels/followed{}", cursor.as_ref().map(|c| format!("?cursor={}", enc(c))).unwrap_or_default());
        let r = match s.kick.request(Req::get("kick.com", &path).headers(headers.clone())).await {
            Ok(r) => r,
            Err(e) => break Err(format!("network: {e}")),
        };
        let Some(j) = r.json().filter(|_| r.status == 200) else {
            break Err(if r.status == 401 || r.status == 403 { format!("Kick rejected the session token ({}). Copy a fresh one.", r.status) } else { format!("Kick answered {}", r.status) });
        };
        let (items, next) = parse_followed_page(&j);
        all.extend(items);
        pages += 1;
        match next {
            Some(n) if pages < 20 => cursor = Some(n),
            _ => break Ok(()),
        }
    };
    let now = util::now_ms();
    if let Err(e) = result {
        s.change(|i| {
            let count = i.data.follow_sync.get("count").filter(|v| truthy(Some(v))).cloned().unwrap_or(json!(0));
            i.data.follow_sync = json!({"at": now, "ok": false, "error": e, "count": count});
            i.log(&format!("follow sync: {e}"));
        });
        return Err(e);
    }
    let n = all.len();
    s.change(|i| {
        let mut seen = std::collections::HashSet::new();
        for (slug, name) in &all {
            seen.insert(slug.clone());
            let name_s = util::js_string(Some(name));
            i.data.add_channel(slug, "kick", Some(&name_s), now);
        }
        i.data.channels.retain(|c| !(c.src == "kick" && !seen.contains(&c.slug)));
        i.data.follow_sync = json!({"at": now, "ok": true, "count": n});
    });
    Ok(n)
}

/// POST/DELETE kick.com/api/v2/channels/<slug>/follow with the session token; never fails the local change.
pub async fn kick_follow(s: &AppState, slug: &str, follow: bool) -> String {
    let token = s.lock().data.session_token.clone();
    if token.is_empty() {
        return "local".into();
    }
    let path = format!("/api/v2/channels/{}/follow", enc(slug));
    let mut r = Req::get("kick.com", &path).method(if follow { Method::POST } else { Method::DELETE }).headers(session_headers(&token)).header("Content-Type", "application/json");
    if follow {
        r.body = Some(b"{}".to_vec());
    }
    match s.kick.request(r).await {
        Ok(resp) if resp.status < 300 => "synced".into(),
        Ok(resp) => {
            s.log(format!("kick follow {slug}: {}", resp.status));
            format!("local-only ({})", resp.status)
        }
        Err(e) => {
            s.log(format!("kick follow {slug}: {e}"));
            format!("local-only ({e})")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_headers_and_decoding() {
        assert_eq!(decode_uri_component("abc%7C123"), "abc|123");
        assert_eq!(decode_uri_component("bad%zz"), "bad%zz");
        let h = session_headers("abc%7C123");
        assert_eq!(h[0].1, "Bearer abc|123");
        assert_eq!(h[1].1, "session_token=abc%7C123");
        assert_eq!(h[2].1, "abc|123");
    }

    #[test]
    fn followed_page_shapes() {
        let (items, next) = parse_followed_page(&json!({"channels": [{"channel_slug": "XQC", "user_username": "xQc"}, {"slug": "a", "user": {"username": "A"}}, {"channel": {"slug": "b"}}, {"nope": 1}], "nextCursor": "p2"}));
        assert_eq!(items, vec![("xqc".into(), json!("xQc")), ("a".into(), json!("A")), ("b".into(), json!("b"))]);
        assert_eq!(next.as_deref(), Some("p2"));
        let (items, next) = parse_followed_page(&json!([{"slug": "z"}]));
        assert_eq!(items.len(), 1);
        assert!(next.is_none());
        let (items, next) = parse_followed_page(&json!({"data": [], "meta": {"next_cursor": "x"}}));
        assert!(items.is_empty() && next.is_none());
    }
}
