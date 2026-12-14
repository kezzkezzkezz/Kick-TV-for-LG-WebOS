//! GET /img?u=<https url>: thumbnail proxy with a strict host allowlist and a byte-bounded TTL/LRU cache.
use crate::kick::Req;
use crate::state::AppState;
use axum::body::{Body, Bytes};
use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const ENTRY_MAX: usize = 2 * 1024 * 1024;
pub const TOTAL_MAX: usize = 12 * 1024 * 1024;
pub const MAX_ENTRIES: usize = 120;
pub const TTL: Duration = Duration::from_secs(90);

/// service.js rule: ^https://([a-z0-9.-]+\.(kick\.com|7tv\.app|7tv\.io))(/[\x21-\x7e]*)$  (case-insensitive).
/// No port, userinfo, IP literal or bare apex domain can pass.
pub fn parse_img_url(u: &str) -> Option<(String, String)> {
    let rest = u.get(..8).filter(|p| p.eq_ignore_ascii_case("https://")).map(|_| &u[8..])?;
    let slash = rest.find('/')?;
    let (host, path) = rest.split_at(slash);
    let host = host.to_ascii_lowercase();
    if !host.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-') {
        return None;
    }
    let ok_suffix = [".kick.com", ".7tv.app", ".7tv.io"].iter().any(|s| host.len() > s.len() && host.ends_with(s));
    if !ok_suffix || !path.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        return None;
    }
    Some((host, path.to_string()))
}

struct Entry {
    bytes: Bytes,
    ctype: String,
    at: Instant,
}

#[derive(Default)]
pub struct Cache {
    map: HashMap<String, Entry>,
    order: VecDeque<String>,
    total: usize,
    pub hits: u64,
    pub misses: u64,
}

impl Cache {
    fn remove(&mut self, k: &str) {
        if let Some(e) = self.map.remove(k) {
            self.total -= e.bytes.len();
        }
        if let Some(i) = self.order.iter().position(|x| x == k) {
            self.order.remove(i);
        }
    }

    pub fn get(&mut self, k: &str, now: Instant) -> Option<(Bytes, String)> {
        let fresh = match self.map.get(k) {
            Some(e) => now.duration_since(e.at) < TTL,
            None => {
                self.misses += 1;
                return None;
            }
        };
        if !fresh {
            self.remove(k);
            self.misses += 1;
            return None;
        }
        if let Some(i) = self.order.iter().position(|x| x == k) {
            let key = self.order.remove(i).unwrap();
            self.order.push_back(key);
        }
        self.hits += 1;
        let e = &self.map[k];
        Some((e.bytes.clone(), e.ctype.clone()))
    }

    pub fn insert(&mut self, k: String, bytes: Bytes, ctype: String, now: Instant) -> bool {
        if bytes.len() > ENTRY_MAX {
            return false;
        }
        self.remove(&k);
        let expired: Vec<String> = self.map.iter().filter(|(_, e)| now.duration_since(e.at) >= TTL).map(|(k, _)| k.clone()).collect();
        for x in expired {
            self.remove(&x);
        }
        self.total += bytes.len();
        self.map.insert(k.clone(), Entry { bytes, ctype, at: now });
        self.order.push_back(k);
        while self.total > TOTAL_MAX || self.map.len() > MAX_ENTRIES {
            match self.order.pop_front() {
                Some(old) => {
                    if let Some(e) = self.map.remove(&old) {
                        self.total -= e.bytes.len();
                    }
                }
                None => break,
            }
        }
        true
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }
    pub fn bytes(&self) -> usize {
        self.total
    }
}

fn image_resp(b: Bytes, t: String, cache: &'static str) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, t),
            (header::CACHE_CONTROL, "max-age=60".to_string()),
            (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*".to_string()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (header::HeaderName::from_static("x-kick-daemon-cache"), cache.to_string()),
        ],
        Body::from(b),
    )
        .into_response()
}

fn acceptable_type(t: &str) -> bool {
    let t = t.to_ascii_lowercase();
    t.starts_with("image/") || t.starts_with("application/octet-stream") || t.starts_with("binary/octet-stream")
}

pub async fn proxy(State(s): State<Arc<AppState>>, Query(q): Query<HashMap<String, String>>) -> Response {
    let u = q.get("u").cloned().unwrap_or_default();
    let Some((host, path)) = parse_img_url(&u) else { return StatusCode::BAD_REQUEST.into_response() };
    let hit = s.img.lock().unwrap_or_else(|e| e.into_inner()).get(&u, Instant::now());
    if let Some((b, t)) = hit {
        return image_resp(b, t, "hit");
    }
    let r = s.kick.request(Req::get(&host, &path).header("Accept", "image/avif,image/webp,image/apng,image/*,*/*;q=0.8").limit(ENTRY_MAX)).await;
    match r {
        Ok(r) if r.status == 200 => {
            let t = r.ctype.clone().unwrap_or_else(|| "image/jpeg".into());
            if !acceptable_type(&t) {
                return StatusCode::BAD_GATEWAY.into_response();
            }
            s.img.lock().unwrap_or_else(|e| e.into_inner()).insert(u, r.body.clone(), t.clone(), Instant::now());
            image_resp(r.body, t, "miss")
        }
        _ => StatusCode::BAD_GATEWAY.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist_matches_service_js_and_blocks_ssrf() {
        assert_eq!(parse_img_url("https://files.kick.com/images/a.webp?x=1").unwrap(), ("files.kick.com".into(), "/images/a.webp?x=1".into()));
        assert!(parse_img_url("https://CDN.7TV.APP/emote/1/2x.webp").is_some());
        assert!(parse_img_url("https://images.7tv.io/x").is_some());
        for bad in [
            "http://files.kick.com/a", "https://kick.com/a", "https://evil.com/a", "https://kick.com.evil.com/a", "https://files.kick.com:8443/a",
            "https://user@files.kick.com/a", "https://10.1.1.252/a", "https://127.0.0.1.kick.com.evil/a", "https://files.kick.com", "https://files.kick.com/a b",
            "https://evilkick.com/a", "https://[::1]/a", "",
        ] {
            assert!(parse_img_url(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn cache_is_byte_bounded_lru_with_ttl() {
        let mut c = Cache::default();
        let t0 = Instant::now();
        let mb = |n: usize| Bytes::from(vec![0u8; n * 1024 * 1024]);
        assert!(!c.insert("huge".into(), mb(3), "image/jpeg".into(), t0), "per-entry cap");
        for i in 0..6 {
            assert!(c.insert(format!("k{i}"), mb(2), "image/webp".into(), t0));
        }
        assert_eq!(c.bytes(), 12 * 1024 * 1024);
        assert!(c.get("k0", t0).is_some()); // k0 becomes most recent
        c.insert("k6".into(), mb(2), "image/webp".into(), t0);
        assert!(c.bytes() <= TOTAL_MAX);
        assert!(c.get("k1", t0).is_none(), "least recently used evicted");
        assert!(c.get("k0", t0).is_some(), "recently used survives");
        assert!(c.get("k0", t0 + TTL).is_none(), "expired after TTL");
        for i in 0..200 {
            c.insert(format!("s{i}"), Bytes::from_static(b"x"), "image/png".into(), t0 + TTL * 2);
        }
        assert!(c.len() <= MAX_ENTRIES);
        assert!(c.bytes() <= TOTAL_MAX);
    }
}
