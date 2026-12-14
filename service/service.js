/* com.tvcontrol.kick.service - Node 8.12 compatible (ES5 style). Forked from barisahmet/kick-tv-webos (MIT). */
var https = require("https"), http = require("http"), os = require("os"), fs = require("fs"), crypto = require("crypto"), qs = require("querystring");
var handlers = {};
function register(n, f) { handlers[n] = f; }

var UA = "Mozilla/5.0 (Web0S; Linux/SmartTV) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/87.0.4280.88 Safari/537.36";
var CHROME_CIPHERS = ["TLS_AES_128_GCM_SHA256","TLS_AES_256_GCM_SHA384","TLS_CHACHA20_POLY1305_SHA256","ECDHE-ECDSA-AES128-GCM-SHA256","ECDHE-RSA-AES128-GCM-SHA256","ECDHE-ECDSA-AES256-GCM-SHA384","ECDHE-RSA-AES256-GCM-SHA384","ECDHE-ECDSA-CHACHA20-POLY1305","ECDHE-RSA-CHACHA20-POLY1305","AES128-GCM-SHA256","AES256-GCM-SHA384"].join(":");
var CURVE_CHOICES = ["X25519:prime256v1:secp384r1", "prime256v1:secp384r1", "prime256v1"];
var TLS_CURVES = (function () {
  for (var i = 0; i < CURVE_CHOICES.length; i++) { try { require("tls").createSecureContext({ ecdhCurve: CURVE_CHOICES[i] }); return CURVE_CHOICES[i]; } catch (e) {} }
  return null;
})();
var AGENT = new https.Agent({ keepAlive: true, maxSockets: 8 });
var MAX_BODY = 8388608;

/* Generic HTTPS request using the same Chrome-like TLS fingerprint the original app uses to get past Cloudflare. */
function req(o, cb) {
  var done = false, timer = null, r = null;
  function fin(err, status, body, headers) { if (done) return; done = true; if (timer) clearTimeout(timer); cb(err, status, body, headers); }
  var headers = { "User-Agent": UA, "Accept": "application/json, text/plain, */*", "Accept-Language": "en-US,en;q=0.9" };
  if (o.referer !== false) headers.Referer = "https://kick.com/";
  var k; if (o.headers) for (k in o.headers) if (o.headers.hasOwnProperty(k)) headers[k] = o.headers[k];
  var body = o.body;
  if (body != null) headers["Content-Length"] = Buffer.byteLength(body, "utf8");
  var opts = { host: o.host || "kick.com", path: o.path, method: o.method || (body != null ? "POST" : "GET"), headers: headers, ciphers: CHROME_CIPHERS, agent: AGENT };
  if (TLS_CURVES) opts.ecdhCurve = TLS_CURVES;
  try {
    r = https.request(opts, function (res) {
      if (!o.binary) res.setEncoding("utf8");
      var buf = "", bufs = [], n = 0;
      res.on("data", function (d) { n += o.binary ? d.length : Buffer.byteLength(d, "utf8"); if (n > MAX_BODY) { fin("too large"); try { r.abort(); } catch (e) {} return; } if (o.binary) bufs.push(d); else buf += d; });
      res.on("end", function () { fin(null, res.statusCode, o.binary ? Buffer.concat(bufs) : buf, res.headers); });
      res.on("error", function (e) { fin(String(e && e.message || e)); });
      res.on("aborted", function () { fin("response aborted"); });
    });
  } catch (e) { return fin(String(e && e.message || e)); }
  timer = setTimeout(function () { fin("timeout"); try { r.abort(); } catch (e) {} }, o.timeout || 12000);
  r.on("error", function (e) { fin(String(e && e.message || e)); });
  if (body != null) r.write(body);
  r.end();
}
function kickGet(path, cb, host, extraHeaders) { req({ host: host, path: path, headers: extraHeaders }, cb); }
function pj(s) { try { return JSON.parse(s); } catch (e) { return null; } }
function now() { return Date.now(); }
function b64url(buf) { return buf.toString("base64").replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, ""); }
var SLUG_RE = /^[A-Za-z0-9_-]{1,40}$/;

/* ---------------- persistent data ---------------- */
var DATA_PATHS = ["/media/developer/tvcontrol-kick-data.json", __dirname + "/../tvcontrol-kick-data.json"];
var data = { clientId: "", clientSecret: "", redirectMode: "lan", oauth: null, user: null, sessionToken: "", channels: [], followSync: null, pending: {} };
var dataPath = null;
(function load() {
  for (var i = 0; i < DATA_PATHS.length; i++) {
    try { var o = JSON.parse(fs.readFileSync(DATA_PATHS[i], "utf8")); if (o && typeof o === "object") { mergeData(o); dataPath = DATA_PATHS[i]; return; } } catch (e) {}
  }
})();
function mergeData(o) {
  var k; for (k in o) if (o.hasOwnProperty(k) && data.hasOwnProperty(k)) data[k] = o[k];
  if (!Array.isArray(data.channels)) data.channels = [];
  if (!data.pending || typeof data.pending !== "object") data.pending = {};
}
var rev = 1, saveTimer = null;
function changed() { rev++; save(); pushAll({ event: "state", rev: rev }); }
function save() {
  clearTimeout(saveTimer);
  saveTimer = setTimeout(function () {
    var s = JSON.stringify(data);
    var paths = dataPath ? [dataPath].concat(DATA_PATHS) : DATA_PATHS;
    for (var i = 0; i < paths.length; i++) {
      try { fs.writeFileSync(paths[i] + ".tmp", s, { mode: 384 }); fs.renameSync(paths[i] + ".tmp", paths[i]); dataPath = paths[i]; return; } catch (e) { log("save failed " + paths[i] + ": " + e.message); }
    }
  }, 150);
}
var logs = [];
function log(m) { logs.push(new Date().toISOString() + " " + String(m).slice(0, 400)); if (logs.length > 80) logs.shift(); }

/* ---------------- channels list ---------------- */
function findCh(slug) { slug = String(slug || "").toLowerCase(); for (var i = 0; i < data.channels.length; i++) if (data.channels[i].slug === slug) return i; return -1; }
function addCh(slug, src, name) {
  slug = String(slug || "").toLowerCase().replace(/^https?:\/\/(www\.)?kick\.com\//, "").replace(/[\/?#].*$/, "");
  if (!SLUG_RE.test(slug)) return false;
  var i = findCh(slug);
  if (i === -1) data.channels.push({ slug: slug, name: name || slug, pinned: false, src: src || "manual", added: now() });
  else { if (src === "manual") data.channels[i].src = "manual"; if (name) data.channels[i].name = name; }
  return true;
}
function removeCh(slug) { var i = findCh(slug); if (i !== -1) { data.channels.splice(i, 1); return true; } return false; }

/* ---------------- Kick official OAuth 2.1 + PKCE ---------------- */
var PORT = 8787;
function lanAddresses() {
  var out = [], ifs = os.networkInterfaces();
  Object.keys(ifs).forEach(function (n) { (ifs[n] || []).forEach(function (a) { if ((a.family === "IPv4" || a.family === 4) && !a.internal) out.push(a.address); }); });
  out.sort(function (a, b) { return (/^(10\.|192\.168\.|172\.)/.test(a) ? 0 : 1) - (/^(10\.|192\.168\.|172\.)/.test(b) ? 0 : 1); });
  return out;
}
function lanIp() { return lanAddresses()[0] || "10.1.1.252"; }
function redirectUri(mode) { return (mode === "localhost" ? "http://localhost:" : "http://" + lanIp() + ":") + PORT + "/oauth/callback"; }
var SCOPES = "user:read channel:read chat:write";
function oauthStartUrl() {
  var verifier = b64url(crypto.randomBytes(48));
  var challenge = b64url(crypto.createHash("sha256").update(verifier).digest());
  var state = b64url(crypto.randomBytes(16));
  var ru = redirectUri(data.redirectMode);
  data.pending = {}; data.pending[state] = { verifier: verifier, redirect: ru, at: now() };
  save();
  return "https://id.kick.com/oauth/authorize?" + qs.stringify({ response_type: "code", client_id: data.clientId, redirect_uri: ru, scope: SCOPES, code_challenge: challenge, code_challenge_method: "S256", state: state });
}
function tokenRequest(params, cb) {
  var body = qs.stringify(params);
  req({ host: "id.kick.com", path: "/oauth/token", method: "POST", body: body, referer: false, headers: { "Content-Type": "application/x-www-form-urlencoded", "Accept": "application/json" } }, function (err, st, b) {
    if (err) return cb(err);
    var j = pj(b);
    if (st !== 200 || !j || !j.access_token) return cb("token endpoint " + st + ": " + String(b || "").slice(0, 200));
    data.oauth = { access_token: j.access_token, refresh_token: j.refresh_token || (data.oauth && data.oauth.refresh_token) || "", expires_at: now() + ((+j.expires_in || 3600) * 1000), scope: j.scope || SCOPES, token_type: j.token_type || "Bearer" };
    cb(null);
  });
}
function exchangeCode(code, state, cb) {
  var p = data.pending && data.pending[state];
  if (!p) return cb("Sign-in session expired or state mismatch. Start sign-in again.");
  tokenRequest({ grant_type: "authorization_code", client_id: data.clientId, client_secret: data.clientSecret, redirect_uri: p.redirect, code_verifier: p.verifier, code: code }, function (err) {
    if (err) { log("oauth exchange failed: " + err); return cb(err); }
    data.pending = {};
    fetchUser(function () { changed(); cb(null); });
  });
}
function withToken(cb) {
  if (!data.oauth || !data.oauth.access_token) return cb("Not signed in with Kick");
  if (data.oauth.expires_at - now() > 60000) return cb(null, data.oauth.access_token);
  if (!data.oauth.refresh_token) return cb("Kick sign-in expired. Sign in again.");
  tokenRequest({ grant_type: "refresh_token", client_id: data.clientId, client_secret: data.clientSecret, refresh_token: data.oauth.refresh_token }, function (err) {
    if (err) { log("refresh failed: " + err); return cb("Could not refresh Kick sign-in: " + err); }
    save(); cb(null, data.oauth.access_token);
  });
}
function kickApi(method, path, bodyObj, cb) {
  withToken(function (err, tok) {
    if (err) return cb(err);
    var o = { host: "api.kick.com", path: path, method: method, referer: false, headers: { "Authorization": "Bearer " + tok, "Accept": "application/json" } };
    if (bodyObj) { o.body = JSON.stringify(bodyObj); o.headers["Content-Type"] = "application/json"; }
    req(o, function (e, st, b) {
      if (e) return cb(e);
      if (st === 401 && data.oauth) { data.oauth.expires_at = 0; }
      cb(null, st, pj(b), b);
    });
  });
}
function fetchUser(cb) {
  kickApi("GET", "/public/v1/users", null, function (err, st, j) {
    if (!err && st === 200 && j && Array.isArray(j.data) && j.data[0]) {
      data.user = { id: j.data[0].user_id, name: j.data[0].name, pic: j.data[0].profile_picture || "" };
    } else log("users fetch: " + (err || st));
    cb && cb();
  });
}

/* ---------------- Followed channels (kick.com session token) ---------------- */
function sessionHeaders() {
  var t = String(data.sessionToken || "").trim();
  var dec = t; try { dec = decodeURIComponent(t); } catch (e) {}
  return { "Authorization": "Bearer " + dec, "Cookie": "session_token=" + encodeURIComponent(dec), "X-XSRF-TOKEN": dec };
}
function cleanToken(t) {
  t = String(t || "").trim().replace(/^authorization:\s*/i, "").replace(/^bearer\s+/i, "").replace(/^session_token=/i, "").replace(/;.*$/, "").trim();
  return t;
}
function syncFollowed(cb) {
  if (!data.sessionToken) return cb("Paste your kick.com session token first");
  var all = [], pages = 0;
  function page(cursor) {
    var p = "/api/v2/channels/followed" + (cursor ? "?cursor=" + encodeURIComponent(cursor) : "");
    kickGet(p, function (err, st, b) {
      if (err) return finish("network: " + err);
      var j = pj(b);
      if (st !== 200 || !j) return finish(st === 401 || st === 403 ? "Kick rejected the session token (" + st + "). Copy a fresh one." : "Kick answered " + st);
      var list = Array.isArray(j) ? j : (j.channels || j.data || []);
      for (var i = 0; i < list.length; i++) {
        var c = list[i] || {};
        var slug = c.channel_slug || c.slug || (c.channel && c.channel.slug);
        if (slug) all.push({ slug: String(slug).toLowerCase(), name: c.user_username || (c.user && c.user.username) || slug });
      }
      var next = j.nextCursor || j.next_cursor || (j.meta && j.meta.next_cursor);
      pages++;
      if (next && list.length && pages < 20) page(next); else finish(null);
    }, "kick.com", sessionHeaders());
  }
  function finish(err) {
    if (err) { data.followSync = { at: now(), ok: false, error: err, count: data.followSync && data.followSync.count || 0 }; log("follow sync: " + err); changed(); return cb(err); }
    var seen = {}, i;
    for (i = 0; i < all.length; i++) { seen[all[i].slug] = true; addCh(all[i].slug, "kick", all[i].name); }
    for (i = data.channels.length - 1; i >= 0; i--) if (data.channels[i].src === "kick" && !seen[data.channels[i].slug]) data.channels.splice(i, 1);
    data.followSync = { at: now(), ok: true, count: all.length };
    changed(); cb(null, all.length);
  }
  page(null);
}
function kickFollow(slug, follow, cb) {
  if (!data.sessionToken) return cb(null, "local");
  var h = sessionHeaders(); h["Content-Type"] = "application/json";
  req({ host: "kick.com", path: "/api/v2/channels/" + encodeURIComponent(slug) + "/follow", method: follow ? "POST" : "DELETE", body: follow ? "{}" : null, headers: h }, function (err, st) {
    if (err || st >= 300) { log("kick follow " + slug + ": " + (err || st)); return cb(null, "local-only (" + (err || st) + ")"); }
    cb(null, "synced");
  });
}

/* ---------------- Chat send ---------------- */
var playing = null; /* {slug, name, userId, channelId, title} */
var chatLog = [];
function sendChat(content, cb) {
  content = String(content || "").replace(/\s+/g, " ").trim();
  if (!content) return cb("Message is empty");
  if (content.length > 500) content = content.slice(0, 500);
  if (!playing || !playing.userId) return cb("Nothing is playing on the TV");
  kickApi("POST", "/public/v1/chat", { broadcaster_user_id: +playing.userId, content: content, type: "user" }, function (err, st, j, raw) {
    if (err) return cb(err);
    if (st !== 200 || (j && j.data && j.data.is_sent === false)) { log("chat send " + st + " " + String(raw).slice(0, 200)); return cb("Kick refused the message (" + st + "): " + ((j && j.message) || "")); }
    chatLog.push({ at: now(), to: playing.slug, text: content }); if (chatLog.length > 20) chatLog.shift();
    pushAll({ event: "chatSent", text: content });
    cb(null);
  });
}

/* ---------------- Public state ---------------- */
function publicState() {
  return {
    rev: rev, port: PORT, ip: lanIp(), url: "http://" + lanIp() + ":" + PORT, server: !!server,
    clientId: data.clientId, hasSecret: !!data.clientSecret, redirectMode: data.redirectMode,
    redirectLan: redirectUri("lan"), redirectLocal: redirectUri("localhost"),
    signedIn: !!(data.oauth && data.oauth.access_token), user: data.user, scope: data.oauth ? data.oauth.scope : "",
    hasSession: !!data.sessionToken, followSync: data.followSync,
    channels: data.channels, playing: playing, dataPath: dataPath
  };
}

/* ---------------- Kick read helpers (projected for the TV UI) ---------------- */
function thumbOf(t) { if (!t) return ""; if (typeof t === "string") return t; if (t.url) return t.url; if (t.src) return t.src; var s = t.srcset || t.srcSet || ""; var m = /(https:[^\s,]+height=360)/.exec(s) || /(https:[^\s,]+)/.exec(s); return m ? m[1] : ""; }
function liteStream(c) {
  var ch = c.channel || {}, u = ch.user || {}, cat = (c.categories && c.categories[0]) || {};
  return { slug: ch.slug || c.slug, name: u.username || ch.slug, avatar: u.profile_pic || u.profilePic || "", live: true, viewers: c.viewer_count || 0, title: c.session_title || "", category: cat.name || "", categorySlug: cat.slug || "", thumb: thumbOf(c.thumbnail), lang: c.language || "" };
}
function liteChannel(slug, j) {
  var ls = j.livestream, live = !!(ls && ls.is_live), cat = live && ls.categories && ls.categories[0] || {};
  return { slug: j.slug || slug, name: (j.user && j.user.username) || slug, avatar: (j.user && (j.user.profile_pic || j.user.profilePic)) || "", live: live, viewers: live ? ls.viewer_count || 0 : 0, title: live ? ls.session_title || "" : "", category: cat.name || "", thumb: live ? thumbOf(ls.thumbnail) : "", playbackUrl: j.playback_url || "", channelId: j.id || null, userId: j.user_id || (j.user && j.user.id) || null, chatroomId: (j.chatroom && j.chatroom.id) || null, followers: j.followers_count || j.followersCount || 0, startedAt: live ? ls.created_at || ls.start_time : null };
}

/* ---------------- Luna handlers ---------------- */
var subs = [];
function pushAll(o) { for (var i = subs.length - 1; i >= 0; i--) { try { subs[i].respond(o); } catch (e) { subs.splice(i, 1); } } }
function ok(m, o) { o = o || {}; o.ok = true; o.returnValue = true; m.respond(o); }
function bad(m, e) { m.respond({ ok: false, returnValue: true, error: String(e) }); }

register("status", function (m) { ok(m, { node: process.version, openssl: process.versions.openssl, curves: TLS_CURVES || "default", server: !!server, port: PORT, ip: lanIp(), dataPath: dataPath }); });
register("heartbeat", function (m) {
  startServer();
  if (m.isSubscription) { subs.push(m); }
  ok(m, { event: "hello", rev: rev, subscribed: !!m.isSubscription });
});
register("getState", function (m) { startServer(); ok(m, { state: publicState() }); });
register("fetch", function (m) {
  var p = m.payload && m.payload.path;
  if (typeof p !== "string" || !/^[\x21-\x7e]+$/.test(p) || (p.indexOf("/api/") !== 0 && p.indexOf("/stream/") !== 0)) return bad(m, "bad path");
  kickGet(p, function (e, st, b) { if (e) return bad(m, e); ok(m, { status: st, body: b }); });
});
register("browse", function (m) {
  var pl = m.payload || {}, page = Math.max(1, +pl.page || 1), cat = pl.category && /^[a-z0-9-]{1,60}$/.test(pl.category) ? pl.category : "";
  kickGet("/stream/livestreams/en?page=" + page + "&limit=48&sort=desc" + (cat ? "&subcategory=" + cat : ""), function (e, st, b) {
    if (e) return bad(m, e); var j = pj(b); if (st !== 200 || !j || !Array.isArray(j.data)) return bad(m, "kick " + st);
    var out = []; for (var i = 0; i < j.data.length; i++) { var s = liteStream(j.data[i]); if (s.slug && (!cat || !s.categorySlug || s.categorySlug === cat)) out.push(s); }
    ok(m, { streams: out, more: j.data.length > 0 && !!j.next_page_url });
  });
});
register("categories", function (m) {
  kickGet("/api/v1/subcategories?page=1&limit=24", function (e, st, b) {
    if (e) return bad(m, e); var j = pj(b); if (st !== 200 || !j || !Array.isArray(j.data)) return bad(m, "kick " + st);
    ok(m, { categories: j.data.map(function (c) { return { name: c.name, slug: c.slug, viewers: c.viewers || 0 }; }) });
  });
});
register("channel", function (m) {
  var slug = m.payload && m.payload.slug; if (!SLUG_RE.test(slug || "")) return bad(m, "bad slug");
  kickGet("/api/v2/channels/" + encodeURIComponent(slug), function (e, st, b) {
    if (e) return bad(m, e); var j = pj(b); if (st === 404) return ok(m, { channel: { slug: slug, name: slug, live: false, missing: true } });
    if (st !== 200 || !j) return bad(m, "kick " + st); ok(m, { channel: liteChannel(slug, j) });
  });
});
register("search", function (m) {
  var q = String((m.payload && m.payload.q) || "").trim(); if (q.length < 1 || q.length > 40) return bad(m, "bad query");
  kickGet("/api/search?searched_word=" + encodeURIComponent(q), function (e, st, b) {
    if (e) return bad(m, e); var j = pj(b); if (st !== 200 || !j) return bad(m, "kick " + st);
    var out = (j.channels || []).slice(0, 30).map(function (c) { var u = c.user || {}; return { slug: c.slug, name: u.username || c.slug, avatar: u.profilePic || u.profile_pic || "", live: !!(c.isLive || c.is_live), followers: c.followersCount || c.followers_count || 0 }; });
    ok(m, { channels: out });
  });
});
var CHAT_CLIENT_ID = b64url(crypto.randomBytes(12));
register("chatConnection", function (m) {
  var id = m.payload && m.payload.channelId; if (typeof id !== "number" || id <= 0) return bad(m, "bad channel id");
  req({ host: "web.kick.com", path: "/api/v1/realtime/channels/" + id + "/chat/connection", method: "POST", headers: { "Content-Type": "application/json", "x-app-platform": "web" }, body: JSON.stringify({ client: { id: CHAT_CLIENT_ID, type: "web" }, capabilities: { accepted_providers: [{ provider: "pusher" }] } }) }, function (e, st, b) {
    if (e) return bad(m, e); ok(m, { status: st, body: b });
  });
});
register("sevenTv", function (m) {
  var pl = m.payload || {}, global = pl.global === true, uid = pl.userId;
  if (!global && !(typeof uid === "number" && uid > 0)) return bad(m, "bad user");
  req({ host: "7tv.io", path: global ? "/v3/emote-sets/global" : "/v3/users/kick/" + uid, referer: false }, function (e, st, b) {
    if (e) return bad(m, e); if (st !== 200) return ok(m, { emotes: [] });
    var j = pj(b), set = global ? j : (j && j.emote_set), em = (set && set.emotes) || [], out = [];
    for (var i = 0; i < em.length && out.length < 3000; i++) if (em[i] && typeof em[i].name === "string" && typeof em[i].id === "string") out.push([em[i].name, em[i].id]);
    ok(m, { emotes: out });
  });
});
register("setPlaying", function (m) {
  var p = m.payload || {};
  playing = p.slug ? { slug: String(p.slug), name: String(p.name || p.slug), userId: +p.userId || null, channelId: +p.channelId || null, title: String(p.title || "").slice(0, 200), at: now() } : null;
  rev++; ok(m, {});
});
register("sendChat", function (m) { sendChat(m.payload && m.payload.content, function (e) { if (e) return bad(m, e); ok(m, {}); }); });
register("channels", function (m) {
  var p = m.payload || {}, a = p.action, slug = p.slug, i;
  if (a === "add") { if (!addCh(slug, "manual", p.name)) return bad(m, "bad name"); }
  else if (a === "remove") removeCh(slug);
  else if (a === "pin") { i = findCh(slug); if (i !== -1) data.channels[i].pinned = !data.channels[i].pinned; }
  else if (a === "restore" && Array.isArray(p.list) && !data.channels.length) { p.list.forEach(function (c) { if (c && c.slug) { addCh(c.slug, c.src || "manual", c.name); var k = findCh(c.slug); if (k !== -1) data.channels[k].pinned = !!c.pinned; } }); }
  changed(); ok(m, { channels: data.channels });
});
register("follow", function (m) {
  var p = m.payload || {}, slug = String(p.slug || "").toLowerCase();
  if (!SLUG_RE.test(slug)) return bad(m, "bad slug");
  if (p.follow) addCh(slug, "manual", p.name); else removeCh(slug);
  changed();
  kickFollow(slug, !!p.follow, function (e, how) { ok(m, { following: !!p.follow, sync: how }); });
});
register("syncFollowed", function (m) { syncFollowed(function (e, n) { if (e) return bad(m, e); ok(m, { count: n }); }); });
register("log", function (m) { var p = m.payload || {}; log("[tv] " + String(p.msg || "")); ok(m, {}); });
register("serverStop", function (m) { stopServer(); ok(m, {}); });

/* ---------------- Companion web server ---------------- */
var server = null;
function startServer() {
  if (server) return;
  var s = http.createServer(handleHttp);
  s.on("error", function (e) { log("server error " + (e && e.message)); if (server === s) server = null; });
  s.listen(PORT, "0.0.0.0", function () { server = s; log("companion listening on " + PORT); });
  server = s;
}
function stopServer() { if (server) { try { server.close(); } catch (e) {} server = null; } }
function readBody(rq, cb) {
  var n = 0, chunks = [], dead = false;
  rq.on("data", function (c) { n += c.length; if (n > 65536) { dead = true; rq.destroy(); return; } chunks.push(c); });
  rq.on("end", function () { if (dead) return; var s = Buffer.concat(chunks).toString("utf8"); var j = pj(s); if (!j) j = qs.parse(s); cb(j || {}); });
}
/* CORS for the browser extension (Kick TV Token Sync). Only browser-extension origins get CORS headers; web pages keep the old behaviour. */
var corsOrigin = "";
function extOrigin(rq) { var o = String((rq.headers && rq.headers.origin) || ""); return /^(chrome|moz|safari-web)-extension:\/\/[a-z0-9-]{1,80}$/i.test(o) ? o : ""; }
function corsHeaders(origin) {
  if (origin === undefined) origin = corsOrigin;
  if (!origin) return {};
  return { "Access-Control-Allow-Origin": origin, "Vary": "Origin", "Access-Control-Allow-Methods": "GET, POST, OPTIONS", "Access-Control-Allow-Headers": "Content-Type, Accept", "Access-Control-Allow-Private-Network": "true", "Access-Control-Max-Age": "600" };
}
function sendJson(rs, code, o) { var h = { "Content-Type": "application/json", "Cache-Control": "no-store" }, c = corsHeaders(rs.corsOrigin), k; for (k in c) h[k] = c[k]; rs.writeHead(code, h); rs.end(JSON.stringify(o)); }
function sendHtml(rs, code, h) { rs.writeHead(code, { "Content-Type": "text/html; charset=utf-8", "Cache-Control": "no-store", "Referrer-Policy": "no-referrer" }); rs.end(h); }
function esc(s) { return String(s).replace(/[&<>"']/g, function (c) { return { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]; }); }
function resultPage(title, msg, good) {
  return "<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'><title>Kick TV</title><body style='font:17px system-ui;background:#0b0e0f;color:#e7e9ea;padding:28px;max-width:520px;margin:auto'><h2 style='color:" + (good ? "#53fc18" : "#ff6b6b") + "'>" + esc(title) + "</h2><p>" + esc(msg) + "</p><p><a style='color:#53fc18' href='/'>Back to the companion page</a></p></body>";
}
function handleOAuthCallbackQuery(query, cb) {
  var q = qs.parse(query || "");
  if (q.error) return cb(String(q.error_description || q.error));
  if (!q.code || !q.state) return cb("The URL has no code. Copy the full address after signing in.");
  exchangeCode(String(q.code), String(q.state), cb);
}
function handleHttp(rq, rs) {
  var parts = String(rq.url || "/").split("?"), path = parts[0], query = parts.slice(1).join("?");
  corsOrigin = extOrigin(rq);
  rs.corsOrigin = corsOrigin;
  if (rq.method === "OPTIONS") { var oh = corsHeaders(rs.corsOrigin); rs.writeHead(corsOrigin ? 204 : 404, oh); return rs.end(); }
  if (rq.method === "GET" && (path === "/" || path === "/index.html")) return sendHtml(rs, 200, companionPage());
  if (rq.method === "GET" && path === "/api/state") return sendJson(rs, 200, { ok: true, state: publicState(), chatLog: chatLog });
  if (rq.method === "GET" && path === "/img") return proxyImage(qs.parse(query).u, rs);
  if (rq.method === "GET" && path === "/api/debug") return sendJson(rs, 200, { ok: true, logs: logs, node: process.version, rev: rev });
  if (rq.method === "GET" && path === "/oauth/start") {
    if (!data.clientId || !data.clientSecret) return sendHtml(rs, 400, resultPage("Add your app keys first", "Enter your Kick Client ID and Client Secret on the companion page, then press Sign in with Kick.", false));
    rs.writeHead(302, { Location: oauthStartUrl(), "Cache-Control": "no-store" }); return rs.end();
  }
  if (rq.method === "GET" && path === "/oauth/callback") {
    return handleOAuthCallbackQuery(query, function (e) {
      if (e) return sendHtml(rs, 400, resultPage("Sign-in failed", e, false));
      sendHtml(rs, 200, resultPage("Signed in to Kick", "Signed in as " + (data.user ? data.user.name : "your account") + ". You can now send chat from the TV or this page.", true));
    });
  }
  if (rq.method !== "POST") { rs.writeHead(404); return rs.end(); }
  readBody(rq, function (b) {
    if (path === "/api/config") {
      if (typeof b.clientId === "string") data.clientId = b.clientId.trim().slice(0, 200);
      if (typeof b.clientSecret === "string" && b.clientSecret.trim()) data.clientSecret = b.clientSecret.trim().slice(0, 400);
      if (b.redirectMode === "lan" || b.redirectMode === "localhost") data.redirectMode = b.redirectMode;
      changed(); return sendJson(rs, 200, { ok: true, state: publicState() });
    }
    if (path === "/api/oauth/paste") {
      var u = String(b.url || "").trim(), qi = u.indexOf("?");
      return handleOAuthCallbackQuery(qi === -1 ? u : u.slice(qi + 1).split("#")[0], function (e) { sendJson(rs, e ? 400 : 200, e ? { ok: false, error: e } : { ok: true, state: publicState() }); });
    }
    if (path === "/api/logout") { data.oauth = null; data.user = null; changed(); return sendJson(rs, 200, { ok: true }); }
    if (path === "/api/session") {
      var t = cleanToken(b.token);
      if (b.clear) { data.sessionToken = ""; changed(); return sendJson(rs, 200, { ok: true }); }
      if (t.length < 10) return sendJson(rs, 400, { ok: false, error: "That does not look like a session token" });
      data.sessionToken = t; changed();
      return syncFollowed(function (e, n) { sendJson(rs, e ? 400 : 200, e ? { ok: false, error: e } : { ok: true, count: n }); });
    }
    if (path === "/api/sync") return syncFollowed(function (e, n) { sendJson(rs, e ? 400 : 200, e ? { ok: false, error: e } : { ok: true, count: n }); });
    if (path === "/api/channels") {
      var a = b.action, i;
      if (a === "add") { var names = String(b.slug || "").split(/[\s,;]+/), added = 0; names.forEach(function (n) { if (n && addCh(n, "manual")) added++; }); if (!added) return sendJson(rs, 400, { ok: false, error: "Type a Kick username" }); }
      else if (a === "remove") removeCh(b.slug);
      else if (a === "pin") { i = findCh(b.slug); if (i !== -1) data.channels[i].pinned = !data.channels[i].pinned; }
      changed(); return sendJson(rs, 200, { ok: true, channels: data.channels });
    }
    if (path === "/api/chat") return sendChat(b.content, function (e) { sendJson(rs, e ? 400 : 200, e ? { ok: false, error: e } : { ok: true }); });
    sendJson(rs, 404, { ok: false, error: "not found" });
  });
}

/* Image proxy: the TV webview gets blocked by Cloudflare on web.kick.com thumbnails, so fetch them with the service's TLS. */
var imgCache = {}, imgOrder = [];
function proxyImage(u, rs) {
  var m = /^https:\/\/([a-z0-9.-]+\.(kick\.com|7tv\.app|7tv\.io))(\/[\x21-\x7e]*)$/i.exec(String(u || ""));
  if (!m) { rs.writeHead(400); return rs.end(); }
  var hit = imgCache[u];
  if (hit && now() - hit.at < 90000) { rs.writeHead(200, { "Content-Type": hit.type, "Cache-Control": "max-age=60", "Access-Control-Allow-Origin": "*" }); return rs.end(hit.buf); }
  req({ host: m[1], path: m[3], binary: true, headers: { "Accept": "image/avif,image/webp,image/apng,image/*,*/*;q=0.8" } }, function (e, st, b, h) {
    if (e || st !== 200) { rs.writeHead(502); return rs.end(); }
    var type = (h && h["content-type"]) || "image/jpeg";
    imgCache[u] = { buf: b, type: type, at: now() }; imgOrder.push(u);
    while (imgOrder.length > 120) delete imgCache[imgOrder.shift()];
    rs.writeHead(200, { "Content-Type": type, "Cache-Control": "max-age=60", "Access-Control-Allow-Origin": "*" }); rs.end(b);
  });
}
function companionPage() {
  var st = JSON.stringify(publicState()).replace(/</g, "\\u003c");
  return '<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="referrer" content="no-referrer"><title>Kick TV companion</title><style>' +
  "*{box-sizing:border-box}body{font:16px/1.45 -apple-system,system-ui,sans-serif;background:#0b0e0f;color:#e7e9ea;margin:0 auto;padding:18px 16px 60px;max-width:600px}" +
  "h1{font-size:24px;margin:0}h1 b{color:#53fc18}h2{font-size:18px;margin:0 0 8px}.card{background:#15181a;border:1px solid #24292c;border-radius:14px;padding:16px;margin-top:16px}" +
  "p,li{color:#a9adb0}ol{padding-left:20px;margin:6px 0 10px}code{background:#23272a;border-radius:6px;padding:1px 6px;color:#e7e9ea;word-break:break-all}" +
  "input[type=text],input[type=password],textarea{width:100%;background:#0f1213;color:#e7e9ea;border:1px solid #3a3f43;border-radius:10px;padding:11px;font:inherit;margin:4px 0 10px}textarea{min-height:70px}" +
  "input:focus,textarea:focus{outline:0;border-color:#53fc18}button,.btn{display:inline-block;background:#53fc18;color:#0b0e0f;font:inherit;font-weight:700;border:0;border-radius:10px;padding:11px 16px;text-decoration:none;margin:4px 6px 4px 0;cursor:pointer}" +
  "button.ghost{background:#2a2f33;color:#e7e9ea}.ok{color:#53fc18;font-weight:700}.err{color:#ff6b6b;font-weight:700}.msg{min-height:1.2em;margin-top:6px}" +
  ".row{display:flex;align-items:center;padding:8px 0;border-top:1px solid #23272a}.row span{flex:1}.row button{padding:6px 10px;font-size:14px}.pin{color:#53fc18}.tag{font-size:12px;color:#8a8f93;margin-left:6px}label{display:block;margin:4px 0;color:#c7cacc}" +
  "</style></head><body><h1><b>KICK</b> TV companion</h1><p id=status></p>" +
  '<div class=card><h2>1. Sign in with Kick (chat)</h2><ol><li>On your phone or PC open <a class=ok href="https://kick.com/settings/developer" target=_blank>kick.com/settings/developer</a> and create an app.</li><li>Add this Redirect URL: <code id=ru></code> and tick scopes <code>user:read</code> <code>channel:read</code> <code>chat:write</code>.</li><li>Paste the Client ID and Client Secret below, press <b>Save</b>, then <b>Sign in with Kick</b>.</li></ol>' +
  '<label><input type=radio name=rm value=lan> Redirect to the TV (<span id=rlan></span>)</label><label><input type=radio name=rm value=localhost> Kick only accepts localhost (<span id=rloc></span>)</label>' +
  '<input type=text id=cid placeholder="Client ID" autocapitalize=off autocomplete=off spellcheck=false><input type=password id=csec placeholder="Client Secret (leave blank to keep the saved one)" autocomplete=off>' +
  '<button id=save>Save</button><a class=btn id=signin href="/oauth/start">Sign in with Kick</a><button class=ghost id=logout>Sign out</button><div class=msg id=m1></div>' +
  '<details id=pastebox><summary>Redirect went to localhost and failed to load?</summary><p>Copy the full address from your browser bar (it starts with <code>http://localhost:8787/oauth/callback?code=</code>) and paste it here.</p><textarea id=pasteurl autocapitalize=off spellcheck=false></textarea><button id=paste>Finish sign-in</button></details></div>' +
  '<div class=card><h2>2. Sync followed channels</h2><ol><li>On a computer, sign in at kick.com, open DevTools (F12) &rarr; Application &rarr; Cookies &rarr; https://kick.com.</li><li>Copy the value of <code>session_token</code> (or an <code>Authorization: Bearer ...</code> header from any kick.com/api request).</li><li>Paste it here and press <b>Sync</b>. The TV keeps it and re-syncs on demand.</li></ol>' +
  '<textarea id=tok placeholder="session_token value" autocapitalize=off spellcheck=false></textarea><button id=savetok>Save &amp; Sync</button><button class=ghost id=sync>Sync again</button><button class=ghost id=cleartok>Forget token</button><div class=msg id=m2></div></div>' +
  '<div class=card><h2>3. Manage channels</h2><input type=text id=addname placeholder="Kick username(s), e.g. xqc, adinross" autocapitalize=off spellcheck=false><button id=add>Add to TV</button><div class=msg id=m3></div><div id=list></div></div>' +
  '<div class=card><h2>4. Send chat from phone</h2><p id=np>Nothing playing on the TV.</p><textarea id=chat placeholder="Message" maxlength=500></textarea><button id=send>Send</button><div class=msg id=m4></div></div>' +
  "<script>var S=" + st + ";(" + companionClient.toString() + ")()<\/script></body></html>";
}
function companionClient() {
  function $(i) { return document.getElementById(i); }
  function msg(id, t, good) { var e = $(id); e.textContent = t || ""; e.className = "msg " + (good ? "ok" : "err"); }
  function post(p, body, cb) {
    fetch(p, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body || {}) }).then(function (r) { return r.json(); }).then(function (j) { cb(j); }, function () { cb({ ok: false, error: "Could not reach the TV. Is the Kick app open?" }); });
  }
  function render() {
    $("ru").textContent = S.redirectMode === "localhost" ? S.redirectLocal : S.redirectLan;
    $("rlan").textContent = S.redirectLan; $("rloc").textContent = S.redirectLocal;
    var rs = document.getElementsByName("rm"); for (var i = 0; i < rs.length; i++) rs[i].checked = rs[i].value === S.redirectMode;
    if (document.activeElement !== $("cid")) $("cid").value = S.clientId || "";
    $("csec").placeholder = S.hasSecret ? "Client Secret saved (leave blank to keep)" : "Client Secret";
    $("pastebox").open = S.redirectMode === "localhost";
    var bits = [];
    bits.push(S.signedIn ? "Kick: signed in as " + ((S.user && S.user.name) || "you") : "Kick: not signed in");
    if (S.followSync) bits.push(S.followSync.ok ? "Follows: " + S.followSync.count + " synced " + new Date(S.followSync.at).toLocaleString() : "Follows: " + S.followSync.error);
    else bits.push(S.hasSession ? "Follows: token saved" : "Follows: no token yet");
    $("status").innerHTML = bits.map(function (b) { return "<span>" + b.replace(/</g, "&lt;") + "</span>"; }).join("<br>");
    var L = $("list"); L.innerHTML = "";
    var chs = S.channels.slice().sort(function (a, b) { return (b.pinned - a.pinned) || (a.slug < b.slug ? -1 : 1); });
    if (!chs.length) L.innerHTML = "<p>No channels yet.</p>";
    chs.forEach(function (c) {
      var r = document.createElement("div"); r.className = "row";
      var s = document.createElement("span"); s.textContent = (c.pinned ? "\u2605 " : "") + (c.name || c.slug); if (c.pinned) s.className = "pin";
      var t = document.createElement("i"); t.className = "tag"; t.textContent = c.src === "kick" ? "followed" : "added"; s.appendChild(t);
      var p = document.createElement("button"); p.className = "ghost"; p.textContent = c.pinned ? "Unpin" : "Pin"; p.onclick = function () { post("/api/channels", { action: "pin", slug: c.slug }, refresh); };
      var d = document.createElement("button"); d.className = "ghost"; d.textContent = "Remove"; d.onclick = function () { post("/api/channels", { action: "remove", slug: c.slug }, refresh); };
      r.appendChild(s); r.appendChild(p); r.appendChild(d); L.appendChild(r);
    });
    $("np").textContent = S.playing ? "Playing on TV: " + S.playing.name + (S.playing.title ? " - " + S.playing.title : "") : "Nothing playing on the TV.";
    $("send").disabled = !S.playing || !S.signedIn;
    if (!S.signedIn) msg("m4", "Sign in with Kick (step 1) to send chat.", false);
  }
  function refresh() { fetch("/api/state").then(function (r) { return r.json(); }).then(function (j) { if (j && j.state) { S = j.state; render(); } }, function () {}); }
  var rs = document.getElementsByName("rm");
  for (var i = 0; i < rs.length; i++) rs[i].onchange = function () { post("/api/config", { redirectMode: this.value }, function (j) { if (j.state) { S = j.state; render(); } }); };
  $("save").onclick = function () { post("/api/config", { clientId: $("cid").value, clientSecret: $("csec").value }, function (j) { $("csec").value = ""; if (j.state) { S = j.state; render(); } msg("m1", j.ok ? "Saved. Now press Sign in with Kick." : j.error, j.ok); }); };
  $("signin").onclick = function (e) { if (!S.clientId || !S.hasSecret) { e.preventDefault(); msg("m1", "Save your Client ID and Secret first.", false); } };
  $("logout").onclick = function () { post("/api/logout", {}, function () { refresh(); msg("m1", "Signed out.", true); }); };
  $("paste").onclick = function () { msg("m1", "Finishing sign-in...", true); post("/api/oauth/paste", { url: $("pasteurl").value }, function (j) { msg("m1", j.ok ? "Signed in!" : j.error, j.ok); refresh(); }); };
  $("savetok").onclick = function () { msg("m2", "Syncing...", true); post("/api/session", { token: $("tok").value }, function (j) { $("tok").value = ""; msg("m2", j.ok ? "Synced " + j.count + " followed channels." : j.error, j.ok); refresh(); }); };
  $("sync").onclick = function () { msg("m2", "Syncing...", true); post("/api/sync", {}, function (j) { msg("m2", j.ok ? "Synced " + j.count + " followed channels." : j.error, j.ok); refresh(); }); };
  $("cleartok").onclick = function () { post("/api/session", { clear: true }, function () { msg("m2", "Token forgotten.", true); refresh(); }); };
  $("add").onclick = function () { post("/api/channels", { action: "add", slug: $("addname").value }, function (j) { if (j.ok) $("addname").value = ""; msg("m3", j.ok ? "Added." : j.error, j.ok); refresh(); }); };
  $("send").onclick = function () { var t = $("chat").value; if (!t.trim()) return; msg("m4", "Sending...", true); post("/api/chat", { content: t }, function (j) { if (j.ok) $("chat").value = ""; msg("m4", j.ok ? "Sent to chat." : j.error, j.ok); }); };
  render(); setInterval(refresh, 5000);
}

/* ---------------- boot ---------------- */
if (process.env.KICK_STANDALONE !== "1") {
  var Service = require("webos-service");
  var luna = new Service("com.tvcontrol.kick.service");
  Object.keys(handlers).forEach(function (n) {
    luna.register(n, handlers[n], function (m) { var i = subs.indexOf(m); if (i !== -1) subs.splice(i, 1); });
  });
  startServer();
} else {
  startServer();
}
if (typeof module !== "undefined") module.exports = { handlers: handlers };
