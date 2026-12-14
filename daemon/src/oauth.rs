//! Official Kick OAuth 2.1 + PKCE (S256), token refresh, /public/v1 calls and chat send. Never logs tokens.
use crate::kick::Req;
use crate::state::AppState;
use crate::util::{self, truthy};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use reqwest::Method;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

pub const SCOPES: &str = "user:read channel:read chat:write";

pub fn b64url(b: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(b)
}
pub fn rand_bytes(n: usize) -> Vec<u8> {
    let mut v = vec![0u8; n];
    getrandom::getrandom(&mut v).expect("os rng");
    v
}
pub fn challenge(verifier: &str) -> String {
    b64url(&Sha256::digest(verifier.as_bytes()))
}

/// Node querystring.stringify (encodeURIComponent on keys and values).
pub fn qs_stringify(pairs: &[(&str, &str)]) -> String {
    pairs.iter().map(|(k, v)| format!("{}={}", crate::kick::enc(k), crate::kick::enc(v))).collect::<Vec<_>>().join("&")
}

/// Node querystring.parse: first value wins for duplicates.
pub fn qs_parse(q: &str) -> Map<String, Value> {
    let mut m = Map::new();
    for (k, v) in form_urlencoded::parse(q.as_bytes()) {
        m.entry(k.into_owned()).or_insert(Value::String(v.into_owned()));
    }
    m
}

pub fn redirect_uri(s: &AppState, mode: &str) -> String {
    let port = s.cfg.bind.port();
    if mode == "localhost" {
        format!("http://localhost:{port}/oauth/callback")
    } else {
        format!("http://{}:{port}/oauth/callback", util::lan_ip())
    }
}

pub fn start_url(s: &AppState) -> String {
    let verifier = b64url(&rand_bytes(48));
    let ch = challenge(&verifier);
    let state = b64url(&rand_bytes(16));
    let (cid, mode) = {
        let g = s.lock();
        (g.data.client_id.clone(), g.data.redirect_mode.clone())
    };
    let ru = redirect_uri(s, &mode);
    let now = util::now_ms();
    s.save_only(|i| {
        i.data.pending = Map::new();
        i.data.pending.insert(state.clone(), json!({"verifier": verifier, "redirect": ru, "at": now}));
    });
    format!(
        "https://id.kick.com/oauth/authorize?{}",
        qs_stringify(&[("response_type", "code"), ("client_id", &cid), ("redirect_uri", &ru), ("scope", SCOPES), ("code_challenge", &ch), ("code_challenge_method", "S256"), ("state", &state)])
    )
}

async fn token_request(s: &AppState, params: &[(&str, &str)]) -> Result<(), String> {
    let body = qs_stringify(params);
    let r = s
        .kick
        .request(Req::post("id.kick.com", "/oauth/token", body).no_referer().header("Content-Type", "application/x-www-form-urlencoded").header("Accept", "application/json"))
        .await?;
    let j = r.json().unwrap_or(Value::Null);
    let at = j.get("access_token").filter(|v| truthy(Some(v))).cloned();
    let Some(at) = at.filter(|_| r.status == 200) else {
        return Err(format!("token endpoint {}: {}", r.status, util::truncate_chars(&r.text(), 200)));
    };
    let expires_in = util::js_number_or_null(j.get("expires_in")).as_f64().unwrap_or(3600.0);
    let now = util::now_ms();
    s.save_only(|i| {
        let old_rt = i.data.oauth.get("refresh_token").filter(|v| truthy(Some(v))).cloned();
        let rt = j.get("refresh_token").filter(|v| truthy(Some(v))).cloned().or(old_rt).unwrap_or(json!(""));
        i.data.oauth = json!({
            "access_token": at, "refresh_token": rt,
            "expires_at": now + (expires_in * 1000.0) as i64,
            "scope": j.get("scope").filter(|v| truthy(Some(v))).cloned().unwrap_or(json!(SCOPES)),
            "token_type": j.get("token_type").filter(|v| truthy(Some(v))).cloned().unwrap_or(json!("Bearer"))
        });
    });
    Ok(())
}

pub async fn exchange_code(s: &AppState, code: &str, state: &str) -> Result<(), String> {
    let (p, cid, secret) = {
        let g = s.lock();
        (g.data.pending.get(state).cloned(), g.data.client_id.clone(), g.data.client_secret.clone())
    };
    let Some(p) = p.filter(|v| v.is_object()) else { return Err("Sign-in session expired or state mismatch. Start sign-in again.".into()) };
    let redirect = util::js_string(p.get("redirect"));
    let verifier = util::js_string(p.get("verifier"));
    let params = [("grant_type", "authorization_code"), ("client_id", cid.as_str()), ("client_secret", secret.as_str()), ("redirect_uri", redirect.as_str()), ("code_verifier", verifier.as_str()), ("code", code)];
    if let Err(e) = token_request(s, &params).await {
        s.log(format!("oauth exchange failed: {e}"));
        return Err(e);
    }
    s.save_only(|i| i.data.pending = Map::new());
    fetch_user(s).await;
    s.change(|_| ());
    Ok(())
}

pub async fn handle_callback_query(s: &AppState, query: &str) -> Result<(), String> {
    let q = qs_parse(query);
    if truthy(q.get("error")) {
        let d = q.get("error_description").filter(|v| truthy(Some(v))).or(q.get("error"));
        return Err(util::js_string(d));
    }
    let (Some(code), Some(state)) = (q.get("code").filter(|v| truthy(Some(v))), q.get("state").filter(|v| truthy(Some(v)))) else {
        return Err("The URL has no code. Copy the full address after signing in.".into());
    };
    exchange_code(s, &util::js_string(Some(code)), &util::js_string(Some(state))).await
}

pub async fn with_token(s: &AppState) -> Result<String, String> {
    let (oauth, cid, secret) = {
        let g = s.lock();
        (g.data.oauth.clone(), g.data.client_id.clone(), g.data.client_secret.clone())
    };
    let at = oauth.get("access_token").filter(|v| truthy(Some(v))).map(|v| util::js_string(Some(v)));
    let Some(at) = at else { return Err("Not signed in with Kick".into()) };
    let exp = oauth.get("expires_at").and_then(Value::as_f64).unwrap_or(0.0);
    if exp - util::now_ms() as f64 > 60_000.0 {
        return Ok(at);
    }
    let rt = oauth.get("refresh_token").filter(|v| truthy(Some(v))).map(|v| util::js_string(Some(v)));
    let Some(rt) = rt else { return Err("Kick sign-in expired. Sign in again.".into()) };
    let params = [("grant_type", "refresh_token"), ("client_id", cid.as_str()), ("client_secret", secret.as_str()), ("refresh_token", rt.as_str())];
    if let Err(e) = token_request(s, &params).await {
        s.log(format!("refresh failed: {e}"));
        return Err(format!("Could not refresh Kick sign-in: {e}"));
    }
    let g = s.lock();
    Ok(util::js_string(g.data.oauth.get("access_token")))
}

/// Authenticated call to api.kick.com. A 401 marks the token expired so the next call refreshes.
pub async fn kick_api(s: &AppState, method: Method, path: &str, body: Option<Value>) -> Result<(u16, Option<Value>, String), String> {
    let tok = with_token(s).await?;
    let mut r = Req::get("api.kick.com", path).method(method).no_referer().header("Authorization", &format!("Bearer {tok}")).header("Accept", "application/json");
    if let Some(b) = body {
        r.body = Some(b.to_string().into_bytes());
        r = r.header("Content-Type", "application/json");
    }
    let resp = s.kick.request(r).await?;
    if resp.status == 401 {
        let mut g = s.lock();
        if g.data.oauth.is_object() {
            g.data.oauth["expires_at"] = json!(0);
        }
    }
    Ok((resp.status, resp.json(), resp.text()))
}

pub async fn fetch_user(s: &AppState) {
    match kick_api(s, Method::GET, "/public/v1/users", None).await {
        Ok((200, Some(j), _)) if j.get("data").and_then(|d| d.get(0)).is_some() => {
            let u = &j["data"][0];
            let user = json!({"id": u.get("user_id").cloned().unwrap_or(Value::Null), "name": u.get("name").cloned().unwrap_or(Value::Null),
                "pic": u.get("profile_picture").filter(|v| truthy(Some(v))).cloned().unwrap_or(json!(""))});
            s.save_only(|i| i.data.user = user);
        }
        Ok((st, _, _)) => s.log(format!("users fetch: {st}")),
        Err(e) => s.log(format!("users fetch: {e}")),
    }
}

/// service.js sendChat(), plus one retry after a 401 (the retry refreshes the token first).
pub async fn send_chat(s: &AppState, content: &str) -> Result<(), String> {
    let content: String = content.split_whitespace().collect::<Vec<_>>().join(" ");
    if content.is_empty() {
        return Err("Message is empty".into());
    }
    let content = if content.encode_utf16().count() > 500 { util::truncate_chars(&content, 500) } else { content };
    let playing = s.lock().playing.clone();
    let uid = playing.as_ref().and_then(|p| p.get("userId")).filter(|v| truthy(Some(v))).cloned();
    let (Some(p), Some(uid)) = (playing, uid) else { return Err("Nothing is playing on the TV".into()) };
    let body = json!({"broadcaster_user_id": uid, "content": content, "type": "user"});
    let mut res = kick_api(s, Method::POST, "/public/v1/chat", Some(body.clone())).await?;
    if res.0 == 401 {
        res = kick_api(s, Method::POST, "/public/v1/chat", Some(body)).await?;
    }
    let (st, j, raw) = res;
    let refused = j.as_ref().and_then(|j| j.get("data")).and_then(|d| d.get("is_sent")) == Some(&Value::Bool(false));
    if st != 200 || refused {
        s.log(format!("chat send {st} {}", util::truncate_chars(&raw, 200)));
        let m = j.as_ref().and_then(|j| j.get("message")).filter(|v| truthy(Some(v))).map(|v| util::js_string(Some(v))).unwrap_or_default();
        return Err(format!("Kick refused the message ({st}): {m}"));
    }
    let slug = p.get("slug").cloned().unwrap_or(Value::Null);
    {
        let mut g = s.lock();
        g.chat_log.push_back(json!({"at": util::now_ms(), "to": slug, "text": content}));
        while g.chat_log.len() > 20 {
            g.chat_log.pop_front();
        }
    }
    s.broadcast(json!({"event": "chatSent", "text": content}));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_s256_matches_rfc7636_vector() {
        assert_eq!(challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        let v = b64url(&rand_bytes(48));
        assert_eq!(v.len(), 64);
        assert!(v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
    }

    #[test]
    fn querystring_matches_node() {
        assert_eq!(qs_stringify(&[("scope", SCOPES), ("redirect_uri", "http://10.1.1.252:8787/oauth/callback")]), "scope=user%3Aread%20channel%3Aread%20chat%3Awrite&redirect_uri=http%3A%2F%2F10.1.1.252%3A8787%2Foauth%2Fcallback");
        let m = qs_parse("code=a%2Bb&state=s+1&code=dup");
        assert_eq!(m["code"], "a+b");
        assert_eq!(m["state"], "s 1");
    }
}
