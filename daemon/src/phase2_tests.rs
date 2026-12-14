//! Phase 2 tests against a local mock of kick.com / api.kick.com / id.kick.com / web.kick.com / 7tv.io / image CDNs.
use crate::http::tests::{send, setup, EXT, J, LAN, LOOP};
use crate::kick::Kick;
use axum::body::Bytes;
use axum::extract::{Path, Query};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

fn hdr(h: &HeaderMap, k: &str) -> String {
    h.get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_string()
}
fn j(v: Value) -> Response {
    axum::Json(v).into_response()
}

pub async fn mock_kick() -> (Kick, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let h2 = hits.clone();
    let app = Router::new()
        .route("/api/v2/channels/followed", get(|h: HeaderMap, Query(q): Query<HashMap<String, String>>| async move {
            let ck = hdr(&h, "cookie");
            if !ck.starts_with("session_token=SECRET") || !hdr(&h, "authorization").starts_with("Bearer SECRET") || hdr(&h, "referer") != "https://kick.com/" {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            match q.get("cursor").map(String::as_str) {
                None => j(json!({"channels": [{"channel_slug": "xqc", "user_username": "xQc"}, {"channel_slug": "AdinRoss", "user_username": "AdinRoss"}], "nextCursor": "p 2"})),
                Some("p 2") => j(json!({"channels": [{"slug": "trainwreckstv", "user": {"username": "Trainwreckstv"}}], "nextCursor": null})),
                _ => StatusCode::BAD_REQUEST.into_response(),
            }
        }))
        .route("/api/v2/channels/{slug}", get(|Path(slug): Path<String>| async move {
            if slug == "nobody" {
                return StatusCode::NOT_FOUND.into_response();
            }
            j(json!({"id": 668, "user_id": 676, "slug": slug, "user": {"username": "xQc", "profile_pic": "https://files.kick.com/p.webp"}, "chatroom": {"id": 9}, "followers_count": 10,
                "playback_url": "https://pb.m3u8", "livestream": {"is_live": true, "viewer_count": 3, "session_title": "live", "categories": [{"name": "GTA"}], "thumbnail": {"srcset": "https://images.kick.com/t?height=160 160w, https://images.kick.com/t?height=360 360w"}, "created_at": "2026-12-13"}}))
        }))
        .route("/api/v2/channels/{slug}/follow", post(|h: HeaderMap| async move { if hdr(&h, "x-xsrf-token").starts_with("SECRET") { StatusCode::OK } else { StatusCode::UNAUTHORIZED } })
            .delete(|h: HeaderMap| async move { if hdr(&h, "x-xsrf-token").starts_with("SECRET") { StatusCode::NO_CONTENT } else { StatusCode::UNAUTHORIZED } }))
        .route("/stream/livestreams/en", get(|Query(q): Query<HashMap<String, String>>| async move {
            assert_eq!(q.get("limit").map(String::as_str), Some("48"));
            j(json!({"data": [
                {"channel": {"slug": "xqc", "user": {"username": "xQc"}}, "viewer_count": 50, "session_title": "a", "categories": [{"name": "Just Chatting", "slug": "just-chatting"}], "thumbnail": {"src": "https://images.kick.com/1"}, "language": "en"},
                {"channel": {"slug": "gta", "user": {"username": "G"}}, "viewer_count": 5, "categories": [{"name": "GTA V", "slug": "gta-v"}]},
                {"channel": {}, "viewer_count": 1}
            ], "next_page_url": if q.get("page").map(String::as_str) == Some("1") { json!("https://kick.com/next") } else { Value::Null }}))
        }))
        .route("/api/v1/subcategories", get(|| async { j(json!({"data": [{"name": "Just Chatting", "slug": "just-chatting", "viewers": 1000, "extra": 1}, {"name": "Slots", "slug": "slots"}]})) }))
        .route("/api/search", get(|Query(q): Query<HashMap<String, String>>| async move {
            j(json!({"channels": [{"slug": "xqc", "user": {"username": q.get("searched_word").cloned().unwrap_or_default()}, "isLive": true, "followersCount": 7}]}))
        }))
        .route("/v3/emote-sets/global", get(|h: HeaderMap| async move {
            assert!(h.get("referer").is_none(), "7tv gets no Referer");
            j(json!({"emotes": [{"name": "KEKW", "id": "01"}, {"name": 5, "id": "x"}, {"name": "OMEGALUL", "id": "02"}]}))
        }))
        .route("/v3/users/kick/{id}", get(|Path(id): Path<String>| async move { if id == "676" { j(json!({"emote_set": {"emotes": [{"name": "xqcL", "id": "03"}]}})) } else { StatusCode::NOT_FOUND.into_response() } }))
        .route("/api/v1/realtime/channels/{id}/chat/connection", post(|h: HeaderMap, Path(id): Path<String>, body: Bytes| async move {
            assert_eq!(hdr(&h, "x-app-platform"), "web");
            let b: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(b["capabilities"]["accepted_providers"][0]["provider"], "pusher");
            j(json!({"provider": "pusher", "channel": id, "key": "pusherkey"}))
        }))
        .route("/oauth/token", post(|h: HeaderMap, body: Bytes| async move {
            assert_eq!(hdr(&h, "content-type"), "application/x-www-form-urlencoded");
            assert!(h.get("referer").is_none());
            let f: HashMap<String, String> = form_urlencoded::parse(&body).into_owned().collect();
            let ok = match f.get("grant_type").map(String::as_str) {
                Some("authorization_code") => f.get("code").map(String::as_str) == Some("goodcode") && f.get("code_verifier").map_or(false, |v| v.len() == 64) && f.get("client_secret").map(String::as_str) == Some("sec"),
                Some("refresh_token") => f.get("refresh_token").map(String::as_str) == Some("RT1"),
                _ => false,
            };
            if !ok {
                return (StatusCode::BAD_REQUEST, "invalid_grant").into_response();
            }
            let at = if f["grant_type"] == "refresh_token" { "AT2" } else { "AT1" };
            j(json!({"access_token": at, "refresh_token": if at == "AT1" { json!("RT1") } else { Value::Null }, "expires_in": 3600, "scope": "user:read channel:read chat:write", "token_type": "Bearer"}))
        }))
        .route("/public/v1/users", get(|h: HeaderMap| async move {
            if !hdr(&h, "authorization").starts_with("Bearer AT") { return StatusCode::UNAUTHORIZED.into_response(); }
            j(json!({"data": [{"user_id": 42, "name": "kezz", "profile_picture": ""}]}))
        }))
        .route("/public/v1/chat", post(|h: HeaderMap, body: Bytes| async move {
            if hdr(&h, "authorization") != "Bearer AT2" { return StatusCode::UNAUTHORIZED.into_response(); }
            let b: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(b["broadcaster_user_id"], 676);
            assert_eq!(b["type"], "user");
            j(json!({"data": {"is_sent": b["content"] != "refuse me", "message_id": "m1"}}))
        }))
        .route("/img/{name}", get(move |Path(name): Path<String>| {
            let hits = h2.clone();
            async move {
                hits.fetch_add(1, Ordering::SeqCst);
                match name.as_str() {
                    "a.webp" => ([("content-type", "image/webp")], vec![7u8; 1000]).into_response(),
                    "big.jpg" => ([("content-type", "image/jpeg")], vec![0u8; 3 * 1024 * 1024]).into_response(),
                    "page.html" => ([("content-type", "text/html")], "<html>").into_response(),
                    _ => StatusCode::NOT_FOUND.into_response(),
                }
            }
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut o = HashMap::new();
    o.insert("*".to_string(), format!("http://{addr}"));
    (Kick::with_overrides(o), hits)
}

fn v(b: &str) -> Value {
    serde_json::from_str(b).unwrap_or(Value::Null)
}

#[tokio::test]
async fn kick_read_methods_match_service_js_shapes() {
    let (_s, app, _) = setup("p2read", None).await;
    let (_, _, b) = send(&app, "POST", "/rpc/categories", &[J], "{}", LOOP).await;
    assert_eq!(v(&b)["categories"], json!([{"name": "Just Chatting", "slug": "just-chatting", "viewers": 1000}, {"name": "Slots", "slug": "slots", "viewers": 0}]));
    let (_, _, b) = send(&app, "POST", "/rpc/browse", &[J], r#"{"page":0}"#, LOOP).await;
    let r = v(&b);
    assert_eq!(r["ok"], true);
    assert_eq!(r["streams"].as_array().unwrap().len(), 2, "slug-less stream dropped");
    assert_eq!(r["more"], true);
    let (_, _, b) = send(&app, "POST", "/rpc/browse", &[J], r#"{"page":2,"category":"gta-v"}"#, LOOP).await;
    let r = v(&b);
    assert_eq!(r["streams"].as_array().unwrap().len(), 1);
    assert_eq!(r["streams"][0]["slug"], "gta");
    assert_eq!(r["more"], false);
    let (_, _, b) = send(&app, "POST", "/rpc/channel", &[J], r#"{"slug":"xqc"}"#, LOOP).await;
    let c = &v(&b)["channel"];
    assert_eq!((c["live"].clone(), c["userId"].clone(), c["thumb"].clone()), (json!(true), json!(676), json!("https://images.kick.com/t?height=360")));
    let (_, _, b) = send(&app, "POST", "/rpc/channel", &[J], r#"{"slug":"nobody"}"#, LOOP).await;
    assert_eq!(v(&b)["channel"], json!({"slug": "nobody", "name": "nobody", "live": false, "missing": true}));
    let (_, _, b) = send(&app, "POST", "/rpc/channel", &[J], r#"{"slug":"../etc"}"#, LOOP).await;
    assert_eq!(v(&b)["error"], "bad slug");
    let (_, _, b) = send(&app, "POST", "/rpc/search", &[J], r#"{"q":" x q&c "}"#, LOOP).await;
    assert_eq!(v(&b)["channels"][0], json!({"slug": "xqc", "name": "x q&c", "avatar": "", "live": true, "followers": 7}));
    let (_, _, b) = send(&app, "POST", "/rpc/search", &[J], r#"{"q":""}"#, LOOP).await;
    assert_eq!(v(&b)["error"], "bad query");
    let (_, _, b) = send(&app, "POST", "/rpc/sevenTv", &[J], r#"{"global":true}"#, LOOP).await;
    assert_eq!(v(&b)["emotes"], json!([["KEKW", "01"], ["OMEGALUL", "02"]]));
    let (_, _, b) = send(&app, "POST", "/rpc/emotes", &[J], r#"{"userId":676}"#, LOOP).await;
    assert_eq!(v(&b)["emotes"], json!([["xqcL", "03"]]));
    let (_, _, b) = send(&app, "POST", "/rpc/sevenTv", &[J], r#"{"userId":1}"#, LOOP).await;
    assert_eq!(v(&b)["emotes"], json!([]));
    let (_, _, b) = send(&app, "POST", "/rpc/sevenTv", &[J], r#"{"userId":"1"}"#, LOOP).await;
    assert_eq!(v(&b)["error"], "bad user");
    let (_, _, b) = send(&app, "POST", "/rpc/chatConnection", &[J], r#"{"channelId":668}"#, LOOP).await;
    let r = v(&b);
    assert_eq!(r["status"], 200);
    assert!(r["body"].as_str().unwrap().contains("pusherkey"));
    let (_, _, b) = send(&app, "POST", "/rpc/fetch", &[J], r#"{"path":"/api/v1/subcategories"}"#, LOOP).await;
    assert_eq!(v(&b)["status"], 200);
    let (_, _, b) = send(&app, "POST", "/rpc/fetch", &[J], r#"{"path":"/oauth/token"}"#, LOOP).await;
    assert_eq!(v(&b)["error"], "bad path");
}

#[tokio::test]
async fn channel_batch_matches_channel_per_slug() {
    let (_s, app, _) = setup("p2batch", None).await;
    let (_, _, one) = send(&app, "POST", "/rpc/channel", &[J], r#"{"slug":"xqc"}"#, LOOP).await;
    let (st, _, b) = send(&app, "POST", "/rpc/channelBatch", &[J], r#"{"slugs":["xqc","nobody","XQC","amouranth"]}"#, LOOP).await;
    assert_eq!(st, 200);
    let r = v(&b);
    assert_eq!(r["ok"], true);
    let ch = r["channels"].as_array().unwrap();
    assert_eq!(ch.len(), 3, "case-insensitive duplicates dropped");
    assert_eq!(ch[0], v(&one)["channel"], "same object as /rpc/channel");
    assert_eq!(ch[1], json!({"slug": "nobody", "name": "nobody", "live": false, "missing": true}));
    assert_eq!(ch[2]["slug"], "amouranth");
    for bad in [r#"{"slugs":[]}"#, r#"{"slugs":"xqc"}"#, r#"{}"#] {
        let (_, _, b) = send(&app, "POST", "/rpc/channelBatch", &[J], bad, LOOP).await;
        assert_eq!(v(&b)["error"], "bad slugs", "{bad}");
    }
    let (_, _, b) = send(&app, "POST", "/rpc/channelBatch", &[J], r#"{"slugs":["ok","../etc"]}"#, LOOP).await;
    assert_eq!(v(&b)["error"], "bad slug");
    let many: Vec<String> = (0..61).map(|i| format!("c{i}")).collect();
    let (_, _, b) = send(&app, "POST", "/rpc/channelBatch", &[J], &json!({"slugs": many}).to_string(), LOOP).await;
    assert_eq!(v(&b)["error"], "bad slugs");
    // older clients are unaffected: unknown methods still 404 and /rpc/channel is unchanged
    let (st, _, _) = send(&app, "POST", "/rpc/channelBatchX", &[J], "{}", LOOP).await;
    assert_eq!(st, 404);
}

#[tokio::test]
async fn session_sync_returns_count_and_prunes_unfollowed() {
    let (s, app, _) = setup("p2sync", Some(r#"{"channels":[{"slug":"gone","name":"gone","pinned":false,"src":"kick","added":1},{"slug":"mine","name":"mine","pinned":true,"src":"manual","added":1}]}"#)).await;
    let (c, _, b) = send(&app, "POST", "/api/session", &[J, ("origin", EXT)], r#"{"token":"Bearer SECRETabc%7C123"}"#, LAN).await;
    assert_eq!(c, StatusCode::OK, "{b}");
    assert_eq!(v(&b), json!({"ok": true, "count": 3}));
    let slugs: Vec<String> = s.lock().data.channels.iter().map(|c| c.slug.clone()).collect();
    assert_eq!(slugs, vec!["mine", "xqc", "adinross", "trainwreckstv"]);
    assert_eq!(s.lock().data.follow_sync["count"], 3);
    let (_, _, b) = send(&app, "POST", "/rpc/syncFollows", &[J], "{}", LOOP).await;
    assert_eq!(v(&b)["count"], 3);
    let (_, _, b) = send(&app, "POST", "/rpc/follow", &[J], r#"{"slug":"newguy","follow":true}"#, LOOP).await;
    assert_eq!(v(&b)["sync"], "synced");
    let (_, _, b) = send(&app, "POST", "/rpc/follow", &[J], r#"{"slug":"newguy","follow":false}"#, LOOP).await;
    assert_eq!(v(&b)["sync"], "synced");
    let (c, _, b) = send(&app, "POST", "/api/session", &[J], r#"{"token":"WRONGTOKEN123456"}"#, LAN).await;
    assert_eq!(c, StatusCode::BAD_REQUEST);
    assert_eq!(v(&b)["error"], "Kick rejected the session token (401). Copy a fresh one.");
    assert_eq!(s.lock().data.follow_sync["ok"], false);
    assert_eq!(s.lock().data.follow_sync["count"], 3);
    let (_, _, b) = send(&app, "POST", "/rpc/follow", &[J], r#"{"slug":"x2","follow":true}"#, LOOP).await;
    assert_eq!(v(&b)["sync"], "local-only (401)");
    let (_, _, dbg) = send(&app, "GET", "/api/debug", &[], "", LAN).await;
    assert!(!dbg.contains("SECRET") && !dbg.contains("WRONGTOKEN"));
}

#[tokio::test]
async fn oauth_pkce_flow_refresh_and_chat() {
    let (s, app, path) = setup("p2oauth", None).await;
    send(&app, "POST", "/api/config", &[J], r#"{"clientId":"cid","clientSecret":"sec","redirectMode":"localhost"}"#, LAN).await;
    let (c, h, _) = send(&app, "GET", "/oauth/start", &[], "", LAN).await;
    assert_eq!(c, StatusCode::FOUND);
    let loc = h["location"].to_str().unwrap().to_string();
    let q = crate::oauth::qs_parse(loc.split_once('?').unwrap().1);
    assert_eq!(q["code_challenge_method"], "S256");
    assert_eq!(q["scope"], crate::oauth::SCOPES);
    assert_eq!(q["redirect_uri"], "http://localhost:18787/oauth/callback");
    let state = q["state"].as_str().unwrap().to_string();
    let pending = s.lock().data.pending.get(&state).cloned().unwrap();
    assert_eq!(crate::oauth::challenge(pending["verifier"].as_str().unwrap()), q["code_challenge"].as_str().unwrap());
    let (c, _, b) = send(&app, "GET", &format!("/oauth/callback?code=badcode&state={state}"), &[], "", LAN).await;
    assert_eq!(c, StatusCode::BAD_REQUEST);
    assert!(b.contains("Sign-in failed"));
    let (c, _, b) = send(&app, "GET", "/oauth/callback?code=goodcode&state=wrong", &[], "", LAN).await;
    assert_eq!(c, StatusCode::BAD_REQUEST);
    assert!(b.contains("state mismatch"));
    let (c, _, b) = send(&app, "POST", "/api/oauth/paste", &[J], &format!(r#"{{"url":"http://localhost:8787/oauth/callback?code=goodcode&state={state}#x"}}"#), LAN).await;
    assert_eq!(c, StatusCode::OK, "{b}");
    let st = &v(&b)["state"];
    assert_eq!((st["signedIn"].clone(), st["user"]["name"].clone()), (json!(true), json!("kezz")));
    assert!(!b.contains("AT1") && !b.contains("RT1"));
    assert!(s.lock().data.pending.is_empty());
    s.flush().unwrap();
    let disk = std::fs::read_to_string(&path).unwrap();
    assert!(disk.contains(r#""access_token":"AT1""#) && disk.contains(r#""refresh_token":"RT1""#));
    // chat: nothing playing
    let (c, _, b) = send(&app, "POST", "/api/chat", &[J], r#"{"content":"hi"}"#, LAN).await;
    assert_eq!((c, v(&b)["error"].clone()), (StatusCode::BAD_REQUEST, json!("Nothing is playing on the TV")));
    send(&app, "POST", "/rpc/setPlaying", &[J], r#"{"slug":"xqc","userId":676}"#, LOOP).await;
    // AT1 is rejected by the chat mock -> 401 -> refresh with RT1 -> AT2 -> retry succeeds
    let (c, _, b) = send(&app, "POST", "/api/chat", &[J], r#"{"content":"  hello   world  "}"#, LAN).await;
    assert_eq!(c, StatusCode::OK, "{b}");
    assert_eq!(s.lock().data.oauth["access_token"], "AT2");
    assert_eq!(s.lock().data.oauth["refresh_token"], "RT1", "old refresh token kept when none returned");
    assert_eq!(s.lock().chat_log.back().unwrap()["text"], "hello world");
    let (_, _, b) = send(&app, "POST", "/rpc/sendChat", &[J], r#"{"content":"refuse me"}"#, LOOP).await;
    assert!(v(&b)["error"].as_str().unwrap().starts_with("Kick refused the message (200)"));
    // expiry forces refresh before the call
    s.lock().data.oauth["expires_at"] = json!(0);
    let (_, _, b) = send(&app, "POST", "/rpc/sendChat", &[J], r#"{"content":"again"}"#, LOOP).await;
    assert_eq!(v(&b)["ok"], true);
    let (_, _, dbg) = send(&app, "GET", "/api/debug", &[], "", LAN).await;
    assert!(!dbg.contains("AT1") && !dbg.contains("AT2") && !dbg.contains("RT1"));
}

#[tokio::test]
async fn image_proxy_caches_bounds_and_blocks_ssrf() {
    let (kick, hits) = mock_kick().await;
    let dir = std::env::temp_dir().join(format!("kd-p2img-{}-{}", std::process::id(), crate::util::now_ms()));
    std::fs::create_dir_all(&dir).unwrap();
    let st = crate::state::AppState::new_with_kick(crate::config::Config { bind: "127.0.0.1:18787".parse().unwrap(), data: dir.join("d.json") }, Default::default(), kick);
    let app = crate::http::router(st.clone());
    let u = crate::kick::enc("https://files.kick.com/img/a.webp");
    let (c, h, b) = send(&app, "GET", &format!("/img?u={u}"), &[], "", LOOP).await;
    assert_eq!(c, StatusCode::OK);
    assert_eq!(h["content-type"], "image/webp");
    assert_eq!(h["cache-control"], "max-age=60");
    assert_eq!(h["access-control-allow-origin"], "*");
    assert_eq!(h["x-kick-daemon-cache"], "miss");
    assert_eq!(b.len(), 1000);
    let (_, h, _) = send(&app, "GET", &format!("/img?u={u}"), &[], "", LOOP).await;
    assert_eq!(h["x-kick-daemon-cache"], "hit");
    assert_eq!(hits.load(Ordering::SeqCst), 1, "second request served from cache");
    let big = crate::kick::enc("https://images.kick.com/img/big.jpg");
    let (c, _, _) = send(&app, "GET", &format!("/img?u={big}"), &[], "", LOOP).await;
    assert_eq!(c, StatusCode::BAD_GATEWAY, "over the 2 MiB per-image cap");
    let html = crate::kick::enc("https://files.kick.com/img/page.html");
    let (c, _, _) = send(&app, "GET", &format!("/img?u={html}"), &[], "", LOOP).await;
    assert_eq!(c, StatusCode::BAD_GATEWAY, "non-image content refused");
    for bad in ["http://169.254.169.254/latest", "https://10.1.1.1/a", "https://evil.com/a.jpg", "https://files.kick.com.evil.com/a", "https://files.kick.com:22/a"] {
        let (c, _, _) = send(&app, "GET", &format!("/img?u={}", crate::kick::enc(bad)), &[], "", LOOP).await;
        assert_eq!(c, StatusCode::BAD_REQUEST, "{bad}");
    }
    let (_, _, b) = send(&app, "GET", "/health", &[], "", LOOP).await;
    let hc = &v(&b)["imgCache"];
    assert_eq!((hc["entries"].clone(), hc["bytes"].clone(), hc["hits"].clone()), (json!(1), json!(1000), json!(1)));
}
