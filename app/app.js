/* com.tvcontrol.kick - TV-friendly Kick client. ES5 only (webOS 5 / Chromium 68). */
(function () {
"use strict";
var SVC = "luna://com.tvcontrol.kick.service/";
var K = { LEFT: 37, UP: 38, RIGHT: 39, DOWN: 40, OK: 13, BACK: 461, BACK2: 8, ESC: 27, PLAY: 415, PAUSE: 19, STOP: 413, RED: 403, GREEN: 404 };
function $(id) { return document.getElementById(id); }
function el(tag, cls, text) { var e = document.createElement(tag); if (cls) e.className = cls; if (text != null) e.textContent = text; return e; }
function fmt(n) { n = +n || 0; return n >= 1e6 ? (n / 1e6).toFixed(1).replace(/\.0$/, "") + "M" : n >= 1e3 ? (n / 1e3).toFixed(n >= 1e4 ? 0 : 1).replace(/\.0$/, "") + "K" : String(n); }
function img(u) { return u ? "http://127.0.0.1:8787/img?u=" + encodeURIComponent(u) : ""; }
function tlog(m) { try { call("log", { msg: String(m).slice(0, 300) }, function () {}); } catch (e) {} }
window.onerror = function (msg, src, line, col) { tlog("JS error: " + msg + " @" + String(src).split("/").pop() + ":" + line + ":" + col); };

/* ---------- Backend transport ----------
   Primary: kick-daemon (Rust) on http://127.0.0.1:8787 via XHR POST /rpc/<method> + EventSource /events.
   Fallback: the Luna service com.tvcontrol.kick.service (Node), used automatically when the daemon is
   unreachable, or always when localStorage "tvc.kick.transport" is "luna". */
var DAEMON = "http://127.0.0.1:8787";
var TRANSPORT_KEY = "tvc.kick.transport";
var useHttp = (function () { try { return localStorage.getItem(TRANSPORT_KEY) !== "luna"; } catch (e) { return true; } })();
var httpDownUntil = 0, httpOkOnce = false;
function lunaCall(method, payload, cb, timeout) {
  var B = window.WebOSServiceBridge || window.PalmServiceBridge;
  if (!B) { cb("nobridge"); return null; }
  var b = new B(), done = false, t = setTimeout(function () { if (!done) { done = true; cb("timeout"); } }, timeout || 15000);
  b.onservicecallback = function (s) {
    if (done) return; done = true; clearTimeout(t);
    var j = null; try { j = JSON.parse(s); } catch (e) {}
    if (!j) return cb("parse");
    if (j.ok === false || j.returnValue === false) return cb(j.error || j.errorText || "error", j);
    cb(null, j);
  };
  b.call(SVC + method, JSON.stringify(payload || {}));
  return b;
}
function httpCall(method, payload, cb, timeout, unreachable) {
  var x = new XMLHttpRequest(), done = false;
  var t = setTimeout(function () { if (!done) { done = true; try { x.abort(); } catch (e) {} cb("timeout"); } }, timeout || 15000);
  x.onreadystatechange = function () {
    if (x.readyState !== 4 || done) return;
    done = true; clearTimeout(t);
    if (x.status === 0 || x.status === 403 || x.status === 415) { if (x.status) tlog("transport: daemon refused file:// request (" + x.status + "), using Luna"); unreachable(); return; }
    var j = null; try { j = JSON.parse(x.responseText); } catch (e) {}
    if (!j) return cb("parse");
    if (!httpOkOnce) { httpOkOnce = true; setTimeout(function () { tlog("transport: kick-daemon http (file:// XHR ok, status " + x.status + ")"); }, 0); }
    if (j.ok === false || j.returnValue === false) return cb(j.error || j.errorText || "error", j);
    cb(null, j);
  };
  try {
    x.open("POST", DAEMON + "/rpc/" + method, true);
    x.setRequestHeader("Content-Type", "application/json");
    x.send(JSON.stringify(payload || {}));
  } catch (e) { if (!done) { done = true; clearTimeout(t); unreachable(); } }
  return x;
}
function call(method, payload, cb, timeout) {
  if (useHttp && Date.now() >= httpDownUntil) {
    return httpCall(method, payload, cb, timeout, function () {
      httpDownUntil = Date.now() + 30000;
      lunaCall(method, payload, cb, timeout);
    });
  }
  return lunaCall(method, payload, cb, timeout);
}
function onBeat(j) {
  if ((j.event === "state" || j.event === "hello") && j.rev !== stateRev && (j.event === "state" || stateRev)) refreshState();
  if (j.event === "chatSent") chatNote("You (phone): " + j.text, true);
}
var hbBridge = null, hbSource = null;
function lunaHeartbeat() {
  var B = window.WebOSServiceBridge || window.PalmServiceBridge; if (!B) return;
  var b = new B(); hbBridge = b;
  b.onservicecallback = function (s) {
    if (hbBridge !== b) return;
    var j = null; try { j = JSON.parse(s); } catch (e) {}
    if (!j) return;
    if (j.returnValue === false) { setTimeout(function () { if (hbBridge === b) lunaHeartbeat(); }, 3000); return; }
    onBeat(j);
  };
  b.call(SVC + "heartbeat", JSON.stringify({ subscribe: true }));
}
function stopLunaHeartbeat() { var b = hbBridge; hbBridge = null; if (b) { try { b.cancel(); } catch (e) {} } }
/* EventSource on kick-daemon; on failure (or a lost stream that does not come back within 10 s) use the
   Luna heartbeat, and retry the daemon once a minute so the app moves back when the daemon returns. */
function esHeartbeat(retry) {
  var opened = false, es = null;
  try { es = new EventSource(DAEMON + "/events"); } catch (e) { es = null; }
  if (!es) { if (!hbBridge) lunaHeartbeat(); return; }
  hbSource = es;
  function giveUp(why) {
    if (hbSource !== es) return;
    hbSource = null;
    try { es.close(); } catch (e) {}
    if (!retry) tlog("events: EventSource " + why + ", using Luna heartbeat");
    if (!hbBridge) lunaHeartbeat();
    setTimeout(function () { if (!hbSource) esHeartbeat(true); }, 60000);
  }
  es.onopen = function () {
    opened = true;
    if (hbBridge) { stopLunaHeartbeat(); tlog("events: back on kick-daemon EventSource"); refreshState(); }
  };
  es.onmessage = function (ev) { var j = null; try { j = JSON.parse(ev.data); } catch (e) {} if (j) onBeat(j); };
  es.onerror = function () {
    if (opened && es.readyState !== 2) { /* stream dropped; EventSource reconnects by itself */
      opened = false;
      setTimeout(function () { if (!opened) giveUp("lost"); }, 10000);
      return;
    }
    giveUp(opened ? "closed" : "failed");
  };
}
function heartbeat() {
  if (useHttp && window.EventSource) esHeartbeat(false);
  else lunaHeartbeat();
}

/* ---------- state ---------- */
var S = { view: "browse", svc: null, channels: {}, cats: [], cat: "", browse: [], bpage: 1, bmore: true, bloading: false, results: null, query: "" };
var stateRev = 0;
var LS_KEY = "tvc.kick.channels";
function refreshState(cb) {
  call("getState", {}, function (e, j) {
    if (e) { cb && cb(e); return; }
    S.svc = j.state; stateRev = j.state.rev;
    try {
      if (j.state.channels.length) localStorage.setItem(LS_KEY, JSON.stringify(j.state.channels));
      else { var bak = JSON.parse(localStorage.getItem(LS_KEY) || "[]"); if (bak.length) { call("channels", { action: "restore", list: bak }, function () { refreshState(); }); } }
    } catch (x) {}
    renderRailUser();
    if (S.view === "account") renderAccount();
    if (S.view === "following" && layer === "main") renderFollowing();
    cb && cb(null);
  });
}
function followingSet() { var o = {}, l = (S.svc && S.svc.channels) || []; for (var i = 0; i < l.length; i++) o[l[i].slug] = l[i]; return o; }

/* ---------- focus / spatial navigation ---------- */
var layer = "main"; var focusEl = null;
function layerRoot() { return layer === "osk" ? $("oskbox") : layer === "qmenu" ? $("qmenu") : layer === "player" ? $("osdbtns") : $("app"); }
function setFocus(e, noScroll) {
  if (!e) return;
  if (focusEl) focusEl.classList.remove("focus");
  focusEl = e; e.classList.add("focus");
  if (!noScroll && e.scrollIntoView && layer === "main") { try { e.scrollIntoView({ block: "nearest", inline: "nearest", behavior: "smooth" }); } catch (x) { e.scrollIntoView(false); } }
  var p = e.parentNode;
  if (p && p.classList && p.classList.contains("chips")) { var off = e.offsetLeft - p.clientWidth / 2 + e.offsetWidth / 2; p.scrollLeft = Math.max(0, off); }
  if (layer === "main" && e.getAttribute("data-nav")) { /* sidebar */ }
  if (layer === "main" && S.view === "browse" && e.classList.contains("card")) maybeLoadMore(e);
}
function focusables() { var r = layerRoot(); var l = r.querySelectorAll(".focusable"), out = []; for (var i = 0; i < l.length; i++) { if (l[i].offsetParent !== null) out.push(l[i]); } return out; }
function move(dir) {
  var list = focusables(); if (!list.length) return;
  if (!focusEl || list.indexOf(focusEl) === -1) { setFocus(list[0]); return; }
  var a = focusEl.getBoundingClientRect(), ax = a.left + a.width / 2, ay = a.top + a.height / 2, best = null, bs = 1e12;
  for (var i = 0; i < list.length; i++) {
    var c = list[i]; if (c === focusEl) continue;
    var b = c.getBoundingClientRect(), bx = b.left + b.width / 2, by = b.top + b.height / 2, dx = bx - ax, dy = by - ay, primary, ortho;
    var T = 30, ov;
    if (dir === "left") { if (b.right > a.left + T) continue; primary = a.left - b.right; ov = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top); ortho = ov > 0 ? 0 : Math.abs(dy); }
    else if (dir === "right") { if (b.left < a.right - T) continue; primary = b.left - a.right; ov = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top); ortho = ov > 0 ? 0 : Math.abs(dy); }
    else if (dir === "up") { if (b.bottom > a.top + T) continue; primary = a.top - b.bottom; ov = Math.min(a.right, b.right) - Math.max(a.left, b.left); ortho = ov > 0 ? 0 : Math.abs(dx); }
    else { if (b.top < a.bottom - T) continue; primary = b.top - a.bottom; ov = Math.min(a.right, b.right) - Math.max(a.left, b.left); ortho = ov > 0 ? 0 : Math.abs(dx); }
    primary = Math.max(1, primary + T);
    if (primary <= 0) continue;
    var score = primary + ortho * 2 + (Math.abs(dir === "left" || dir === "right" ? dy : dx)) * 0.05;
    if (score < bs) { bs = score; best = c; }
  }
  if (best) setFocus(best);
}

/* ---------- toast ---------- */
var toastT = null;
function toast(m) { var t = $("toast"); t.textContent = m; t.className = "show"; clearTimeout(toastT); toastT = setTimeout(function () { t.className = ""; }, 3200); }

/* ---------- views ---------- */
var TITLES = { following: "Following", browse: "Browse", search: "Search", account: "Account" };
function setView(v, focusContent) {
  S.view = v;
  var items = document.querySelectorAll(".ritem");
  for (var i = 0; i < items.length; i++) items[i].classList.toggle("active", items[i].getAttribute("data-nav") === v);
  $("title").textContent = TITLES[v]; $("sub").textContent = "";
  $("content").innerHTML = "";
  if (v === "browse") renderBrowse(true);
  else if (v === "following") renderFollowing();
  else if (v === "search") renderSearch();
  else renderAccount();
  if (focusContent) focusFirstContent();
}
function focusFirstContent() { var f = $("content").querySelector(".focusable"); if (f) setFocus(f); }
function scroller() { var s = el("div", "scroller"); $("content").appendChild(s); return s; }
function card(ch, opts) {
  opts = opts || {};
  var c = el("div", "card focusable" + (ch.live ? "" : " off")); c.tabIndex = -1;
  var th = el("div", "th");
  if (ch.live && ch.thumb) th.style.backgroundImage = "url(" + img(ch.thumb) + ")";
  else { var av = el("div", "av", ch.avatar ? "" : String(ch.name || ch.slug || "?").charAt(0).toUpperCase()); if (ch.avatar) av.style.backgroundImage = "url(" + img(ch.avatar) + ")"; th.appendChild(av); }
  if (ch.live) { th.appendChild(el("div", "badge", "LIVE")); var vc = el("div", "vc"); vc.innerHTML = "<b>&#9679;</b>" + fmt(ch.viewers) + " watching"; th.appendChild(vc); }
  if (opts.pinned) th.appendChild(el("div", "pin", "\u2605"));
  c.appendChild(th);
  var m = el("div", "meta"); m.appendChild(el("div", "nm", ch.name || ch.slug));
  m.appendChild(el("div", "tt", ch.live ? (ch.title || "") : (opts.sub || "Offline")));
  m.appendChild(el("div", "ct", ch.live ? (ch.category || "") : (ch.followers ? fmt(ch.followers) + " followers" : "")));
  c.appendChild(m);
  c.onclick = function () { openPlayer(ch.slug, ch); };
  c._ok = c.onclick;
  return c;
}

/* Browse */
function renderBrowse(reset) {
  var sc = scroller();
  var chips = el("div", "chips"); chips.id = "chips"; sc.appendChild(chips);
  var grid = el("div", "grid"); grid.id = "bgrid"; sc.appendChild(grid);
  drawChips();
  if (!S.cats.length) call("categories", {}, function (e, j) { if (!e) { S.cats = j.categories.slice(0, 14); drawChips(); } });
  if (reset || !S.browse.length) { S.browse = []; S.bpage = 1; S.bmore = true; loadBrowse(); } else drawBrowse();
}
function drawChips() {
  var chips = $("chips"); if (!chips) return; var hadFocus = focusEl && focusEl.parentNode === chips ? focusEl.getAttribute("data-cat") : null;
  chips.innerHTML = "";
  var all = [{ name: "All live", slug: "" }].concat(S.cats);
  all.forEach(function (c) {
    var x = el("div", "chip focusable" + (S.cat === c.slug ? " sel" : ""), c.name); x.tabIndex = -1; x.setAttribute("data-cat", c.slug);
    x._ok = function () { if (S.cat === c.slug) return; S.cat = c.slug; drawChips(); S.browse = []; S.bpage = 1; S.bmore = true; $("bgrid").innerHTML = ""; loadBrowse(); };
    chips.appendChild(x);
    if (hadFocus !== null && hadFocus === c.slug) setFocus(x, true);
  });
}
function loadBrowse() {
  if (S.bloading || !S.bmore) return; S.bloading = true;
  $("sub").textContent = "Loading live channels...";
  var cat = S.cat, page = S.bpage;
  call("browse", { page: page, category: cat }, function (e, j) {
    S.bloading = false; if (S.view !== "browse" || cat !== S.cat) return;
    if (e) { $("sub").textContent = "Could not load (" + e + ")"; if (!S.browse.length) toast("Kick did not answer. Press OK on a category to retry."); return; }
    var seen = {}; S.browse.forEach(function (s) { seen[s.slug] = 1; });
    var added = j.streams.filter(function (s) { if (seen[s.slug]) return false; seen[s.slug] = 1; return true; });
    S.browse = S.browse.concat(added); S.bpage = page + 1; S.bmore = j.more && added.length > 0 && S.browse.length < 300;
    appendBrowse(added);
    $("sub").textContent = S.browse.length + " live channels";
    if (layer === "main" && (!focusEl || !document.body.contains(focusEl))) focusFirstContent();
  });
}
function drawBrowse() { $("bgrid").innerHTML = ""; appendBrowse(S.browse); }
function appendBrowse(list) { var g = $("bgrid"); if (!g) return; var fs = followingSet(); list.forEach(function (s) { g.appendChild(card(s, { pinned: fs[s.slug] && fs[s.slug].pinned })); }); }
function maybeLoadMore(e) { var cards = $("bgrid") ? $("bgrid").children : []; for (var i = Math.max(0, cards.length - 7); i < cards.length; i++) if (cards[i] === e) { loadBrowse(); break; } }

/* Following */
var followCache = {}, followLoading = false;
function renderFollowing() {
  var keepSlug = focusEl && focusEl._slug;
  $("content").innerHTML = "";
  var sc = scroller(), list = (S.svc && S.svc.channels) || [];
  if (!list.length) {
    var em = el("div", "empty"); em.innerHTML = "You are not following anyone on this TV yet.<br><br>Open <b>Account</b> and scan the QR code with your phone to sync your Kick follows or add channels. You can also press <b>Follow</b> while watching a stream.";
    sc.appendChild(em); var b = el("div", "btn focusable", "Open Account"); b.tabIndex = -1; b._ok = function () { setView("account", true); }; sc.appendChild(b); $("sub").textContent = ""; return;
  }
  var live = [], off = [];
  list.forEach(function (c) { var d = followCache[c.slug] || { slug: c.slug, name: c.name || c.slug, live: false }; d._pinned = c.pinned; (d.live ? live : off).push(d); });
  live.sort(function (a, b) { return (b._pinned - a._pinned) || (b.viewers - a.viewers); });
  off.sort(function (a, b) { return (b._pinned - a._pinned) || (String(a.name).toLowerCase() < String(b.name).toLowerCase() ? -1 : 1); });
  $("sub").textContent = live.length + " live \u00b7 " + list.length + " followed";
  var h1 = el("div", "section"); h1.innerHTML = "Live now<i>" + live.length + "</i>"; sc.appendChild(h1);
  var g1 = el("div", "grid"); sc.appendChild(g1);
  if (!live.length) g1.appendChild(el("div", "empty", followLoading ? "Checking who is live..." : "Nobody you follow is live right now."));
  live.forEach(function (c) { var x = card(c, { pinned: c._pinned }); x._slug = c.slug; g1.appendChild(x); });
  if (off.length) {
    var h2 = el("div", "section"); h2.innerHTML = "Offline<i>" + off.length + "</i>"; sc.appendChild(h2);
    var g2 = el("div", "grid"); sc.appendChild(g2);
    off.forEach(function (c) { var x = card(c, { pinned: c._pinned, sub: "Offline" }); x._slug = c.slug; g2.appendChild(x); });
  }
  if (keepSlug && layer === "main") { var all = sc.querySelectorAll(".card"); for (var i = 0; i < all.length; i++) if (all[i]._slug === keepSlug) { setFocus(all[i], true); break; } }
  loadFollowingData();
}
var followFetchedAt = 0;
function loadFollowingData() {
  if (followLoading || Date.now() - followFetchedAt < 60000) return;
  var list = ((S.svc && S.svc.channels) || []).map(function (c) { return c.slug; }); if (!list.length) return;
  followLoading = true; var idx = 0, active = 0, done = 0;
  function next() {
    while (active < 5 && idx < list.length) {
      (function (slug) { active++; call("channel", { slug: slug }, function (e, j) { active--; done++; if (!e && j.channel) followCache[slug] = j.channel; if (done === list.length) { followLoading = false; followFetchedAt = Date.now(); if (S.view === "following" && layer === "main") renderFollowing(); } else next(); }); })(list[idx++]);
    }
  }
  next();
}

/* Search */
function renderSearch() {
  var sc = scroller();
  var bar = el("div", "searchbar focusable"); bar.tabIndex = -1; bar.id = "sbar";
  bar.innerHTML = S.query ? "<b></b>" : "Press OK to type a channel name"; if (S.query) bar.firstChild.textContent = S.query;
  bar._ok = function () { openOsk("Search Kick channels", S.query, function (t) { S.query = t.trim(); if (S.query) doSearch(); else renderSearchResults(); renderSearchBar(); }); };
  sc.appendChild(bar);
  var g = el("div", "grid"); g.id = "sgrid"; sc.appendChild(g);
  renderSearchResults();
}
function renderSearchBar() { var b = $("sbar"); if (!b) return; b.innerHTML = S.query ? "<b></b>" : "Press OK to type a channel name"; if (S.query) b.firstChild.textContent = S.query; }
function doSearch() {
  $("sub").textContent = "Searching..."; var q = S.query;
  call("search", { q: q }, function (e, j) { if (q !== S.query) return; S.results = e ? [] : j.channels; $("sub").textContent = e ? "Search failed (" + e + ")" : S.results.length + " channels"; renderSearchResults(); });
}
function renderSearchResults() {
  var g = $("sgrid"); if (!g) return; g.innerHTML = "";
  if (!S.results) return;
  if (!S.results.length) { g.appendChild(el("div", "empty", "No channels found.")); return; }
  var fs = followingSet();
  S.results.forEach(function (c) { var x = card({ slug: c.slug, name: c.name, avatar: c.avatar, live: false, followers: c.followers }, { pinned: fs[c.slug] && fs[c.slug].pinned, sub: c.live ? "\u25cf Live now - press OK" : "Offline" }); if (c.live) x.classList.remove("off"); g.appendChild(x); });
  if (layer === "main" && S.view === "search") { var f = g.querySelector(".card"); if (f) setFocus(f); }
}

/* Account */
function renderAccount() {
  if (S.view !== "account") return;
  var keep = focusEl && focusEl.id;
  $("content").innerHTML = "";
  var sc = scroller(), st = S.svc || {};
  var wrap = el("div", "acct"); sc.appendChild(wrap);
  var q = el("div", "acol qrbox"); var cv = el("canvas"); cv.id = "qr"; cv.width = 420; cv.height = 420; q.appendChild(cv); wrap.appendChild(q);
  var col = el("div", "acol"); wrap.appendChild(col);
  col.appendChild(el("div", "kv", "Scan with your phone (same Wi-Fi) or open:"));
  col.appendChild(el("div", "url", st.url || "http://10.1.1.252:8787"));
  var k1 = el("div", "kv"); k1.innerHTML = "Kick account: " + (st.signedIn ? "<span class=g>Signed in as <b></b></span>" : "<span class=r>Not signed in</span>"); if (st.signedIn) k1.querySelector("b").textContent = (st.user && st.user.name) || "you"; col.appendChild(k1);
  var k2 = el("div", "kv"), fsy = st.followSync;
  k2.innerHTML = "Followed channels: " + (fsy ? (fsy.ok ? "<span class=g>" + fsy.count + " synced from Kick</span>" : "<span class=r>sync failed</span>") : (st.hasSession ? "token saved" : "<span class=r>not synced</span>")) + " \u00b7 " + ((st.channels || []).length) + " on this TV"; col.appendChild(k2);
  col.appendChild(el("div", "kv", "Chat: " + (st.signedIn ? "you can send messages from the TV or your phone" : "sign in on the companion page to send messages")));
  var steps = el("div", "steps"); steps.innerHTML = "1. On your phone open the address above.<br>2. Sign in with Kick (needs a free app from kick.com/settings/developer).<br>3. Paste your kick.com session token to sync who you follow.";
  col.appendChild(steps);
  var b1 = el("div", "btn focusable", "Sync follows now"); b1.id = "bsync"; b1.tabIndex = -1; b1._ok = function () { toast("Syncing follows..."); call("syncFollowed", {}, function (e, j) { toast(e ? "Sync failed: " + e : "Synced " + j.count + " followed channels"); followFetchedAt = 0; refreshState(); }, 60000); }; col.appendChild(b1);
  var b2 = el("div", "btn focusable", "Refresh"); b2.id = "brefresh"; b2.tabIndex = -1; b2._ok = function () { refreshState(); toast("Refreshed"); }; col.appendChild(b2);
  drawQr(cv, st.url || "http://10.1.1.252:8787");
  if (keep && $(keep) && layer === "main") setFocus($(keep), true);
}
function drawQr(cv, text) {
  try {
    var qr = qrcode(0, "M"); qr.addData(text); qr.make();
    var n = qr.getModuleCount(), ctx = cv.getContext("2d"), s = Math.floor(420 / n), off = Math.floor((420 - s * n) / 2);
    ctx.fillStyle = "#fff"; ctx.fillRect(0, 0, 420, 420); ctx.fillStyle = "#0B0E0F";
    for (var r = 0; r < n; r++) for (var c = 0; c < n; c++) if (qr.isDark(r, c)) ctx.fillRect(off + c * s, off + r * s, s, s);
  } catch (e) { tlog("qr " + e); }
}
function renderRailUser() { var st = S.svc || {}; $("railuser").textContent = st.signedIn ? "Signed in as " + ((st.user && st.user.name) || "Kick user") : "Not signed in"; }

/* ---------- on-screen keyboard ---------- */
var osk = { text: "", cb: null, prevLayer: "main", prevFocus: null, shift: false };
var OSK_ROWS = ["1234567890", "qwertyuiop", "asdfghjkl'", "zxcvbnm,.?", "!@#_-:)("];
function openOsk(label, text, cb) {
  osk.text = text || ""; osk.cb = cb; osk.prevLayer = layer; osk.prevFocus = focusEl;
  $("osklabel").textContent = label; drawOsk(); $("osk").classList.remove("hidden"); layer = "osk";
  setFocus($("oskkeys").querySelector(".key"));
}
function drawOsk() {
  $("osktext").textContent = osk.text + "\u2502";
  var k = $("oskkeys"); k.innerHTML = "";
  OSK_ROWS.forEach(function (row) { var d = el("div"); for (var i = 0; i < row.length; i++) { var ch = osk.shift ? row.charAt(i).toUpperCase() : row.charAt(i); d.appendChild(key(ch, "", (function (c) { return function () { osk.text += c; if (osk.shift) { osk.shift = false; redraw(); } else upd(); }; })(ch))); } k.appendChild(d); });
  var d2 = el("div");
  d2.appendChild(key("Shift", "wide", function () { osk.shift = !osk.shift; redraw(); }));
  d2.appendChild(key("Space", "xwide", function () { osk.text += " "; upd(); }));
  d2.appendChild(key("Delete", "wide", function () { osk.text = osk.text.slice(0, -1); upd(); }));
  d2.appendChild(key("Clear", "wide", function () { osk.text = ""; upd(); }));
  d2.appendChild(key("Done", "wide", function () { closeOsk(true); }));
  k.appendChild(d2);
  function upd() { $("osktext").textContent = osk.text + "\u2502"; }
  function redraw() { var lbl = focusEl && focusEl.textContent; drawOsk(); var ks = $("oskkeys").querySelectorAll(".key"); for (var i = 0; i < ks.length; i++) if (ks[i].textContent.toLowerCase() === String(lbl).toLowerCase()) { setFocus(ks[i]); return; } setFocus(ks[0]); }
}
function key(label, cls, fn) { var b = el("div", "key focusable " + cls, label); b._ok = fn; return b; }
function closeOsk(accept) {
  $("osk").classList.add("hidden"); layer = osk.prevLayer;
  if (osk.prevFocus && document.body.contains(osk.prevFocus)) setFocus(osk.prevFocus, true);
  if (accept && osk.cb) osk.cb(osk.text);
}

/* ---------- player ---------- */
var P = { slug: null, ch: null, hls: null, gen: 0, req: 0, offT: null, failed: false, chatOn: true, osdT: null, ws: null, room: null, emotes: {}, gEmotes: {}, subBadges: [] };
function clearChatPanel(status) { stopChat(); $("chatlist").innerHTML = ""; $("chatstat").textContent = status || ""; }
function openPlayer(slug, hint) {
  stopOfflinePoll(); P.gen++; P.failed = false; stopHls();
  clearChatPanel("");
  P.slug = slug; P.ch = hint || { slug: slug, name: slug };
  $("player").classList.remove("hidden"); $("app").classList.add("hidden");
  layer = "player"; $("pmsg").textContent = "Loading " + (P.ch.name || slug) + "..."; $("pmsg").classList.remove("hidden");
  fillOsd(); showOsd(); setFocus($("osdbtns").children[0]);
  var gen = P.gen, rq = ++P.req;
  call("channel", { slug: slug }, function (e, j) {
    if (gen !== P.gen || rq !== P.req || P.slug !== slug) return;
    if (e || !j.channel) { $("pmsg").textContent = "Could not load channel (" + e + ") \u00b7 retrying automatically\u2026"; startOfflinePoll(); return; }
    var c = j.channel; P.ch = c; fillOsd();
    call("setPlaying", { slug: c.slug, name: c.name, userId: c.userId, channelId: c.channelId, title: c.title }, function () {});
    if (c.missing) showMissingMsg(c);
    else if (!isLiveCh(c)) { showOfflineMsg(c); startOfflinePoll(); }
    else startHls(c.playbackUrl);
    if (P.chatOn) startChat();
    else if (c.missing) $("chatstat").textContent = "Offline";
  });
}
/* ---------- offline -> live detection ---------- */
var OFFLINE_POLL_MS = 15000;
function isLiveCh(c) { return !!(c && c.live && c.playbackUrl); }
function stopOfflinePoll() { if (P.offT) { clearInterval(P.offT); P.offT = null; } }
function startOfflinePoll() {
  stopOfflinePoll();
  if (!P.slug) return;
  var gen = P.gen;
  P.offT = setInterval(function () {
    if (gen !== P.gen || !P.slug) { stopOfflinePoll(); return; }
    checkLive(false);
  }, OFFLINE_POLL_MS);
}
function isMissing(c) { return !!(c && c.missing); }
function showMissingMsg(c) {
  stopOfflinePoll();
  $("pmsg").textContent = "Channel " + ((c && c.slug) || P.slug || "") + " not found";
  $("pmsg").classList.remove("hidden");
}
function showOfflineMsg(c, text) {
  var name = (c && (c.name || c.slug)) || P.slug || "This channel";
  $("pmsg").textContent = text || (name + " is offline \u00b7 checking automatically\u2026");
  $("pmsg").classList.remove("hidden");
}
/* Apply fresh channel data. Starts playback if the channel is live now. Returns true if live. */
function applyChannel(c, manual) {
  var wasChat = !!P.ch && !!P.ch.channelId;
  if (isMissing(c)) { P.ch = c; fillOsd(); showMissingMsg(c); return false; }
  P.ch = c; fillOsd();
  if (isLiveCh(c)) {
    stopOfflinePoll(); P.failed = false;
    $("pmsg").textContent = "Starting " + (c.name || c.slug) + "..."; $("pmsg").classList.remove("hidden");
    call("setPlaying", { slug: c.slug, name: c.name, userId: c.userId, channelId: c.channelId, title: c.title }, function () {});
    startHls(c.playbackUrl);
    if (manual) toast((c.name || c.slug) + " is live");
    else chatNote((c.name || c.slug) + " just went live", false);
    if (P.chatOn && (!P.ws || !wasChat)) startChat();
    return true;
  }
  return false;
}
/* Re-fetch live status for the open channel (manual = user pressed Go Live). */
function checkLive(manual, reloadIfLive) {
  var slug = P.slug; if (!slug) return;
  var gen = P.gen, rq = ++P.req;
  if (manual) { $("pmsg").textContent = "Checking if " + ((P.ch && P.ch.name) || slug) + " is live..."; $("pmsg").classList.remove("hidden"); }
  call("channel", { slug: slug }, function (e, j) {
    if (gen !== P.gen || rq !== P.req || P.slug !== slug) return;
    if (e || !j.channel) {
      if (manual) { toast("Could not check live status (" + e + ")"); showOfflineMsg(P.ch, "Could not reach Kick \u00b7 checking automatically\u2026"); }
      if (!P.offT && (!P.hls || P.failed)) startOfflinePoll();
      return;
    }
    var c = j.channel;
    if (isMissing(c)) {
      if (P.hls) stopHls();
      P.ch = c; fillOsd(); P.failed = false;
      showMissingMsg(c);
      if (manual) toast("Channel " + (c.slug || slug) + " not found");
      if (P.chatOn) { clearChatPanel("Offline"); }
      return;
    }
    if (isLiveCh(c)) {
      /* already playing fine? then nothing to start */
      if (P.hls && !P.failed && !reloadIfLive) { P.ch = c; fillOsd(); stopOfflinePoll(); return; }
      applyChannel(c, manual);
      return;
    }
    if (P.hls && !P.failed) {
      /* stream ended but player still holds hls: treat as ended */
      stopHls();
    }
    P.ch = c; fillOsd();
    var name = c.name || slug;
    if (manual) { showOfflineMsg(c, name + " is still offline \u00b7 checking every 15s"); toast(name + " is still offline \u2014 checking every 15s"); }
    else showOfflineMsg(c, P.failed ? (name + " stream ended \u00b7 checking automatically\u2026") : null);
    if (!P.offT) startOfflinePoll();
  });
}
function streamEnded(reason) {
  if (!P.slug || P.failed) return;
  P.failed = true;
  tlog("stream ended: " + reason);
  showOfflineMsg(P.ch, ((P.ch && (P.ch.name || P.ch.slug)) || P.slug) + " stream ended \u00b7 checking automatically\u2026");
  startOfflinePoll();
  checkLive(false);
}
function startHls(url) {
  stopOfflinePoll(); P.req++;
  var v = $("video"); stopHls();
  if (window.Hls && Hls.isSupported()) {
    var h = new Hls(hlsConfig());
    P.hls = h; P.retries = 0;
    h.on(Hls.Events.MANIFEST_PARSED, function () { drawQuality(); try { v.play(); } catch (e) {} });
    h.on(Hls.Events.LEVEL_SWITCHED, function () { drawQuality(); });
    var first = true; h.on(Hls.Events.FRAG_BUFFERED, function () { $("pmsg").classList.add("hidden"); if (first && lowLatency()) { first = false; setTimeout(function () { goLive(true); }, 400); } });
    h.on(Hls.Events.ERROR, function (ev, d) {
      if (!d || !d.fatal || P.hls !== h) return;
      tlog("hls fatal " + d.type + " " + d.details);
      if (d.type === Hls.ErrorTypes.NETWORK_ERROR && P.retries++ < 4) { $("pmsg").textContent = "Reconnecting..."; $("pmsg").classList.remove("hidden"); setTimeout(function () { try { h.startLoad(); } catch (x) {} }, 1500); }
      else if (d.type === Hls.ErrorTypes.MEDIA_ERROR && P.retries++ < 4) { try { h.recoverMediaError(); } catch (x) {} }
      else { streamEnded(d.type + " " + d.details); }
    });
    h.loadSource(url); h.attachMedia(v);
  } else { v.src = url; try { v.play(); } catch (e) {} }
  v.onplaying = function () { $("pmsg").classList.add("hidden"); };
}
/* Low-latency tuning (original Kick TV LL preset used liveSyncDurationCount 2, maxLiveSyncPlaybackRate 1.5, maxBufferLength 10; this goes tighter). */
var LL_KEY = "tvc.kick.lowlatency";
function lowLatency() { try { return localStorage.getItem(LL_KEY) !== "0"; } catch (e) { return true; } }
function hlsConfig() {
  var base = { enableWorker: true, manifestLoadingMaxRetry: 4, manifestLoadingRetryDelay: 1000, levelLoadingMaxRetry: 4, levelLoadingRetryDelay: 1000, fragLoadingMaxRetry: 6, fragLoadingRetryDelay: 1000 };
  /* NOTE: liveMaxLatencyDuration must stay well above the normal latency of Kick's ~2s-segment live
     playlists. With 6, hls.js "synchronizeToLiveEdge" re-seeked to liveSyncPosition on every playlist
     refresh (~4s), stalling the video for ~1.3s each time (looked like the screen saver toggling). */
  if (lowLatency()) { base.lowLatencyMode = true; base.liveSyncDuration = 2.5; base.liveMaxLatencyDuration = 12; base.maxLiveSyncPlaybackRate = 1.5; base.maxBufferLength = 8; base.maxMaxBufferLength = 12; base.backBufferLength = 8; }
  else { base.lowLatencyMode = false; base.liveSyncDurationCount = 3; base.maxBufferLength = 30; base.backBufferLength = 30; }
  return base;
}
function liveEdge() {
  var v = $("video"), t = NaN;
  if (P.hls) { try { t = P.hls.liveSyncPosition; } catch (e) {} }
  if (typeof t !== "number" || !isFinite(t) || !t) { var s = v.seekable; if (s && s.length) t = s.end(s.length - 1) - 2.5; }
  return t;
}
function latency() { var v = $("video"), s = v.seekable; return s && s.length ? s.end(s.length - 1) - v.currentTime : NaN; }
function goLive(quiet) {
  if (!P.slug) return;
  var v = $("video");
  if (!P.hls || P.failed || !P.ch || !P.ch.live) {
    /* offline, never started, or playback errored/ended: re-check the channel now */
    checkLive(true, true);
    if (!P.offT && !isMissing(P.ch)) startOfflinePoll();
    return;
  }
  if (v.readyState < 2 && v.networkState === 3) { startHls(P.ch.playbackUrl); if (!quiet) toast("Reloading stream"); return; }
  var t = liveEdge();
  /* skip a pointless seek (which stalls playback on this TV) when already at the live sync point */
  if (typeof t === "number" && isFinite(t) && t > 0 && Math.abs(v.currentTime - t) > 1) { try { v.currentTime = t; } catch (e) {} }
  try { v.play(); } catch (e) {}
  if (!quiet) toast("Jumped to live");
}
function drawLatency() { var l = latency(); $("latlabel").textContent = lowLatency() ? "On" : "Off"; $("osdlat").textContent = isFinite(l) ? " · " + l.toFixed(1) + "s behind live" : ""; }
setInterval(function () {
  if (!P.slug || !P.hls) return;
  var v = $("video"), l = latency();
  drawLatency();
  if (lowLatency() && !v.paused && !v.seeking && v.readyState >= 3 && isFinite(l) && l > 9) goLive(true);
}, 4000);
function stopHls() { if (P.hls) { try { P.hls.destroy(); } catch (e) {} P.hls = null; } var v = $("video"); try { v.pause(); v.removeAttribute("src"); v.load(); } catch (e) {} }
function closePlayer() {
  stopOfflinePoll(); P.gen++; P.failed = false;
  stopHls(); stopChat(); P.slug = null; $("qmenu").classList.add("hidden");
  call("setPlaying", {}, function () {});
  $("player").classList.add("hidden"); $("app").classList.remove("hidden"); layer = "main";
  if (P.returnFocus && document.body.contains(P.returnFocus)) setFocus(P.returnFocus, true); else focusFirstContent();
  if (S.view === "following") renderFollowing();
}
function fillOsd() {
  var c = P.ch || {};
  $("osdname").textContent = c.name || c.slug || "";
  $("osdtitle").textContent = c.title || (c.live === false ? "Offline" : "");
  $("osdmeta").textContent = c.live ? "\u25cf LIVE \u00b7 " + fmt(c.viewers) + " watching" + (c.category ? " \u00b7 " + c.category : "") : ""; drawLatency();
  $("osdav").style.backgroundImage = c.avatar ? "url(" + img(c.avatar) + ")" : "";
  var f = followingSet()[c.slug]; $("followbtn").textContent = f ? "Unfollow" : "Follow";
  $("chatlabel").textContent = P.chatOn ? "On" : "Off";
  $("player").classList.toggle("withchat", P.chatOn); $("chat").classList.toggle("hidden", !P.chatOn);
}
function showOsd() { $("osd").classList.remove("fade"); clearTimeout(P.osdT); P.osdT = setTimeout(function () { if (layer === "player") $("osd").classList.add("fade"); }, 6000); }
function drawQuality() {
  var h = P.hls; if (!h) return;
  var lv = h.levels || [], cur = h.autoLevelEnabled ? -1 : h.currentLevel;
  $("qlabel").textContent = cur === -1 ? "Auto" + (lv[h.currentLevel] ? " (" + lv[h.currentLevel].height + "p)" : "") : (lv[cur] ? lv[cur].height + "p" : "Auto");
}
function openQuality() {
  var h = P.hls; if (!h || !h.levels || !h.levels.length) { toast("No quality options for this stream"); return; }
  var m = $("qmenu"); m.innerHTML = ""; var cur = h.autoLevelEnabled ? -1 : h.currentLevel;
  var opts = [{ i: -1, l: "Auto" }]; for (var i = h.levels.length - 1; i >= 0; i--) opts.push({ i: i, l: h.levels[i].height + "p" + (h.levels[i].frameRate ? Math.round(h.levels[i].frameRate) : "") });
  var first = null;
  opts.forEach(function (o) { var x = el("div", "qitem focusable" + (o.i === cur ? " cur" : ""), o.l); x._ok = function () { h.currentLevel = o.i; if (o.i === -1) h.nextLevel = -1; closeQuality(); setTimeout(drawQuality, 300); toast("Quality: " + o.l); }; m.appendChild(x); if (o.i === cur || !first) first = o.i === cur ? x : (first || x); });
  m.classList.remove("hidden"); layer = "qmenu"; setFocus(first);
}
function closeQuality() { $("qmenu").classList.add("hidden"); layer = "player"; setFocus($("osdbtns").children[0]); }
function osdAction(a) {
  if (a === "back") closePlayer();
  else if (a === "quality") openQuality();
  else if (a === "golive") goLive(false);
  else if (a === "lowlat") { try { localStorage.setItem(LL_KEY, lowLatency() ? "0" : "1"); } catch (e) {} drawLatency(); toast("Low latency " + (lowLatency() ? "on" : "off")); if (P.ch && P.ch.playbackUrl && P.ch.live) startHls(P.ch.playbackUrl); }
  else if (a === "chat") { P.chatOn = !P.chatOn; fillOsd(); if (P.chatOn) startChat(); else stopChat(); }
  else if (a === "send") {
    if (!S.svc || !S.svc.signedIn) { toast("Sign in on the companion page (Account) to send chat"); return; }
    openOsk("Send a message to " + (P.ch.name || P.slug) + "'s chat", "", function (t) {
      t = t.trim(); if (!t) return;
      call("sendChat", { content: t }, function (e) { if (e) toast("Not sent: " + e); else { toast("Message sent"); chatNote("You: " + t, true); } });
    });
  } else if (a === "follow") {
    var c = P.ch, f = !!followingSet()[c.slug];
    call("follow", { slug: c.slug, name: c.name, follow: !f }, function (e, j) {
      if (e) { toast("Failed: " + e); return; }
      toast((f ? "Unfollowed " : "Following ") + c.name + (j.sync === "synced" ? " (synced to Kick)" : ""));
      followCache[c.slug] = c; refreshState(function () { fillOsd(); });
    });
  }
}

/* ---------- chat (Pusher, adapted from Kick TV chat-overlay.js) ---------- */
var COLORS = ["#53FC18", "#FF7A7A", "#7AC8FF", "#FFD25A", "#C79BFF", "#FF9FE0", "#5FFFD0", "#FFB067"];
function stopChat() { if (P.ws) { try { P.ws.onclose = null; P.ws.close(); } catch (e) {} P.ws = null; } clearTimeout(P.chatRetry); clearTimeout(P.pingT); }
function startChat() {
  stopChat(); var c = P.ch;
  $("chatlist").innerHTML = ""; $("chatstat").textContent = "";
  if (!c || !c.channelId) { if (c && c.missing) $("chatstat").textContent = "Offline"; return; }
  loadSubBadges(c.slug || P.slug);
  $("chatstat").textContent = "Connecting...";
  loadEmotes(c.userId);
  call("chatConnection", { channelId: c.channelId }, function (e, j) {
    if (P.ch !== c || !P.chatOn) return;
    var url = null, d = null;
    if (!e) { try { d = JSON.parse(j.body).data; } catch (x) {} }
    if (d && d.connections) for (var i = 0; i < d.connections.length; i++) { var k = d.connections[i], cr = k && k.credentials; if (k && k.provider === "pusher" && cr && /^[a-zA-Z0-9_-]+$/.test(cr.app_key) && /^[a-z0-9-]+$/.test(cr.cluster)) { url = "wss://ws-" + cr.cluster + ".pusher.com/app/" + cr.app_key + "?protocol=7&client=js&version=8.4.0&flash=false"; break; } }
    if (!url) { $("chatstat").textContent = "Unavailable"; tlog("chat connection failed " + e); P.chatRetry = setTimeout(startChat, 10000); return; }
    openWs(url, c);
  });
}
function openWs(url, c) {
  var ws; try { ws = new WebSocket(url); } catch (e) { $("chatstat").textContent = "Unavailable"; return; }
  P.ws = ws;
  ws.onmessage = function (ev) {
    var m; try { m = JSON.parse(ev.data); } catch (e) { return; }
    if (m.event === "pusher:connection_established") {
      $("chatstat").textContent = "Live";
      ["chatrooms." + c.chatroomId + ".v2", "chatrooms." + c.chatroomId].forEach(function (ch) { ws.send(JSON.stringify({ event: "pusher:subscribe", data: { auth: "", channel: ch } })); });
      ping();
    } else if (m.event === "pusher:ping") ws.send(JSON.stringify({ event: "pusher:pong", data: {} }));
    else if (/ChatMessageEvent$/.test(m.event || "")) { var d; try { d = JSON.parse(m.data); } catch (e) { return; } addMsg(d); }
  };
  ws.onclose = function () { if (P.ws === ws) { $("chatstat").textContent = "Reconnecting..."; P.chatRetry = setTimeout(startChat, 3000); } };
  ws.onerror = function () { try { ws.close(); } catch (e) {} };
  function ping() { clearTimeout(P.pingT); P.pingT = setTimeout(function () { if (P.ws === ws) { try { ws.send(JSON.stringify({ event: "pusher:ping", data: {} })); } catch (e) {} ping(); } }, 60000); }
}
var seenMsg = {};
function addMsg(d) {
  if (!d || !d.content) return; if (d.id) { if (seenMsg[d.id]) return; seenMsg[d.id] = 1; }
  var s = d.sender || {}, line = el("div", "cm");
  var u = el("span", "u", (s.username || "?") + ":"); u.style.color = (s.identity && s.identity.color) || COLORS[(s.id || 0) % COLORS.length];
  appendBadges(line, s.identity); line.appendChild(u);
  appendText(line, String(d.content));
  pushLine(line);
}
function chatNote(t, me) { if (!P.slug) return; var l = el("div", "cm " + (me ? "me" : "note"), t); pushLine(l); }
function pushLine(line) { var L = $("chatlist"); L.appendChild(line); while (L.children.length > 70) L.removeChild(L.firstChild); L.scrollTop = L.scrollHeight; }
function emoteImg(src, alt) { var i = el("img"); i.src = src; i.alt = alt; i.onerror = function () { if (this.parentNode) this.parentNode.replaceChild(document.createTextNode(alt), this); }; return i; }
function appendText(parent, text) {
  var re = /\[emote:(\d+):([^\]]+)\]/g, last = 0, m;
  while ((m = re.exec(text)) !== null) { if (m.index > last) appendWords(parent, text.slice(last, m.index)); parent.appendChild(emoteImg("https://files.kick.com/emotes/" + m[1] + "/fullsize", m[2])); last = re.lastIndex; }
  if (last < text.length) appendWords(parent, text.slice(last));
}
/* Unicode emoji -> Twemoji PNG images.
   The TV's emoji fonts (Noto Color Emoji Subset / Noto Emoji / Droid Emoji) only cover emoji up to
   about Unicode 6/7. Inside the chat panel, Chromium 68 draws an emoji that no font covers as two
   diamonds with a question mark (one per UTF-16 surrogate), e.g. U+1F922, U+1F914, U+1F923.
   Drawing emoji as images makes them all show, including flags, skin tones, keycaps and ZWJ
   sequences. The matcher is the emoji regexp from twemoji (MIT). If an image fails to load, the
   original text is put back. Matches start and end on code-point boundaries, so surrogate pairs
   are never split. */
var EMOJI_RE = /(?:\ud83d\udc68\ud83c\udffb\u200d\u2764\ufe0f\u200d\ud83d\udc8b\u200d\ud83d\udc68\ud83c[\udffb-\udfff]|\ud83d\udc68\ud83c\udffc\u200d\u2764\ufe0f\u200d\ud83d\udc8b\u200d\ud83d\udc68\ud83c[\udffb-\udfff]|\ud83d\udc68\ud83c\udffd\u200d\u2764\ufe0f\u200d\ud83d\udc8b\u200d\ud83d\udc68\ud83c[\udffb-\udfff]|\ud83d\udc68\ud83c\udffe\u200d\u2764\ufe0f\u200d\ud83d\udc8b\u200d\ud83d\udc68\ud83c[\udffb-\udfff]|\ud83d\udc68\ud83c\udfff\u200d\u2764\ufe0f\u200d\ud83d\udc8b\u200d\ud83d\udc68\ud83c[\udffb-\udfff]|\ud83d\udc69\ud83c\udffb\u200d\u2764\ufe0f\u200d\ud83d\udc8b\u200d\ud83d\udc68\ud83c[\udffb-\udfff]|\ud83d\udc69\ud83c\udffb\u200d\u2764\ufe0f\u200d\ud83d\udc8b\u200d\ud83d\udc69\ud83c[\udffb-\udfff]|\ud83d\udc69\ud83c\udffc\u200d\u2764\ufe0f\u200d\ud83d\udc8b\u200d\ud83d\udc68\ud83c[\udffb-\udfff]|\ud83d\udc69\ud83c\udffc\u200d\u2764\ufe0f\u200d\ud83d\udc8b\u200d\ud83d\udc69\ud83c[\udffb-\udfff]|\ud83d\udc69\ud83c\udffd\u200d\u2764\ufe0f\u200d\ud83d\udc8b\u200d\ud83d\udc68\ud83c[\udffb-\udfff]|\ud83d\udc69\ud83c\udffd\u200d\u2764\ufe0f\u200d\ud83d\udc8b\u200d\ud83d\udc69\ud83c[\udffb-\udfff]|\ud83d\udc69\ud83c\udffe\u200d\u2764\ufe0f\u200d\ud83d\udc8b\u200d\ud83d\udc68\ud83c[\udffb-\udfff]|\ud83d\udc69\ud83c\udffe\u200d\u2764\ufe0f\u200d\ud83d\udc8b\u200d\ud83d\udc69\ud83c[\udffb-\udfff]|\ud83d\udc69\ud83c\udfff\u200d\u2764\ufe0f\u200d\ud83d\udc8b\u200d\ud83d\udc68\ud83c[\udffb-\udfff]|\ud83d\udc69\ud83c\udfff\u200d\u2764\ufe0f\u200d\ud83d\udc8b\u200d\ud83d\udc69\ud83c[\udffb-\udfff]|\ud83e\uddd1\ud83c\udffb\u200d\u2764\ufe0f\u200d\ud83d\udc8b\u200d\ud83e\uddd1\ud83c[\udffc-\udfff]|\ud83e\uddd1\ud83c\udffc\u200d\u2764\ufe0f\u200d\ud83d\udc8b\u200d\ud83e\uddd1\ud83c[\udffb\udffd-\udfff]|\ud83e\uddd1\ud83c\udffd\u200d\u2764\ufe0f\u200d\ud83d\udc8b\u200d\ud83e\uddd1\ud83c[\udffb\udffc\udffe\udfff]|\ud83e\uddd1\ud83c\udffe\u200d\u2764\ufe0f\u200d\ud83d\udc8b\u200d\ud83e\uddd1\ud83c[\udffb-\udffd\udfff]|\ud83e\uddd1\ud83c\udfff\u200d\u2764\ufe0f\u200d\ud83d\udc8b\u200d\ud83e\uddd1\ud83c[\udffb-\udffe]|\ud83d\udc68\ud83c\udffb\u200d\u2764\ufe0f\u200d\ud83d\udc68\ud83c[\udffb-\udfff]|\ud83d\udc68\ud83c\udffb\u200d\ud83e\udd1d\u200d\ud83d\udc68\ud83c[\udffc-\udfff]|\ud83d\udc68\ud83c\udffc\u200d\u2764\ufe0f\u200d\ud83d\udc68\ud83c[\udffb-\udfff]|\ud83d\udc68\ud83c\udffc\u200d\ud83e\udd1d\u200d\ud83d\udc68\ud83c[\udffb\udffd-\udfff]|\ud83d\udc68\ud83c\udffd\u200d\u2764\ufe0f\u200d\ud83d\udc68\ud83c[\udffb-\udfff]|\ud83d\udc68\ud83c\udffd\u200d\ud83e\udd1d\u200d\ud83d\udc68\ud83c[\udffb\udffc\udffe\udfff]|\ud83d\udc68\ud83c\udffe\u200d\u2764\ufe0f\u200d\ud83d\udc68\ud83c[\udffb-\udfff]|\ud83d\udc68\ud83c\udffe\u200d\ud83e\udd1d\u200d\ud83d\udc68\ud83c[\udffb-\udffd\udfff]|\ud83d\udc68\ud83c\udfff\u200d\u2764\ufe0f\u200d\ud83d\udc68\ud83c[\udffb-\udfff]|\ud83d\udc68\ud83c\udfff\u200d\ud83e\udd1d\u200d\ud83d\udc68\ud83c[\udffb-\udffe]|\ud83d\udc69\ud83c\udffb\u200d\u2764\ufe0f\u200d\ud83d\udc68\ud83c[\udffb-\udfff]|\ud83d\udc69\ud83c\udffb\u200d\u2764\ufe0f\u200d\ud83d\udc69\ud83c[\udffb-\udfff]|\ud83d\udc69\ud83c\udffb\u200d\ud83e\udd1d\u200d\ud83d\udc68\ud83c[\udffc-\udfff]|\ud83d\udc69\ud83c\udffb\u200d\ud83e\udd1d\u200d\ud83d\udc69\ud83c[\udffc-\udfff]|\ud83d\udc69\ud83c\udffc\u200d\u2764\ufe0f\u200d\ud83d\udc68\ud83c[\udffb-\udfff]|\ud83d\udc69\ud83c\udffc\u200d\u2764\ufe0f\u200d\ud83d\udc69\ud83c[\udffb-\udfff]|\ud83d\udc69\ud83c\udffc\u200d\ud83e\udd1d\u200d\ud83d\udc68\ud83c[\udffb\udffd-\udfff]|\ud83d\udc69\ud83c\udffc\u200d\ud83e\udd1d\u200d\ud83d\udc69\ud83c[\udffb\udffd-\udfff]|\ud83d\udc69\ud83c\udffd\u200d\u2764\ufe0f\u200d\ud83d\udc68\ud83c[\udffb-\udfff]|\ud83d\udc69\ud83c\udffd\u200d\u2764\ufe0f\u200d\ud83d\udc69\ud83c[\udffb-\udfff]|\ud83d\udc69\ud83c\udffd\u200d\ud83e\udd1d\u200d\ud83d\udc68\ud83c[\udffb\udffc\udffe\udfff]|\ud83d\udc69\ud83c\udffd\u200d\ud83e\udd1d\u200d\ud83d\udc69\ud83c[\udffb\udffc\udffe\udfff]|\ud83d\udc69\ud83c\udffe\u200d\u2764\ufe0f\u200d\ud83d\udc68\ud83c[\udffb-\udfff]|\ud83d\udc69\ud83c\udffe\u200d\u2764\ufe0f\u200d\ud83d\udc69\ud83c[\udffb-\udfff]|\ud83d\udc69\ud83c\udffe\u200d\ud83e\udd1d\u200d\ud83d\udc68\ud83c[\udffb-\udffd\udfff]|\ud83d\udc69\ud83c\udffe\u200d\ud83e\udd1d\u200d\ud83d\udc69\ud83c[\udffb-\udffd\udfff]|\ud83d\udc69\ud83c\udfff\u200d\u2764\ufe0f\u200d\ud83d\udc68\ud83c[\udffb-\udfff]|\ud83d\udc69\ud83c\udfff\u200d\u2764\ufe0f\u200d\ud83d\udc69\ud83c[\udffb-\udfff]|\ud83d\udc69\ud83c\udfff\u200d\ud83e\udd1d\u200d\ud83d\udc68\ud83c[\udffb-\udffe]|\ud83d\udc69\ud83c\udfff\u200d\ud83e\udd1d\u200d\ud83d\udc69\ud83c[\udffb-\udffe]|\ud83e\uddd1\ud83c\udffb\u200d\u2764\ufe0f\u200d\ud83e\uddd1\ud83c[\udffc-\udfff]|\ud83e\uddd1\ud83c\udffb\u200d\ud83e\udd1d\u200d\ud83e\uddd1\ud83c[\udffb-\udfff]|\ud83e\uddd1\ud83c\udffc\u200d\u2764\ufe0f\u200d\ud83e\uddd1\ud83c[\udffb\udffd-\udfff]|\ud83e\uddd1\ud83c\udffc\u200d\ud83e\udd1d\u200d\ud83e\uddd1\ud83c[\udffb-\udfff]|\ud83e\uddd1\ud83c\udffd\u200d\u2764\ufe0f\u200d\ud83e\uddd1\ud83c[\udffb\udffc\udffe\udfff]|\ud83e\uddd1\ud83c\udffd\u200d\ud83e\udd1d\u200d\ud83e\uddd1\ud83c[\udffb-\udfff]|\ud83e\uddd1\ud83c\udffe\u200d\u2764\ufe0f\u200d\ud83e\uddd1\ud83c[\udffb-\udffd\udfff]|\ud83e\uddd1\ud83c\udffe\u200d\ud83e\udd1d\u200d\ud83e\uddd1\ud83c[\udffb-\udfff]|\ud83e\uddd1\ud83c\udfff\u200d\u2764\ufe0f\u200d\ud83e\uddd1\ud83c[\udffb-\udffe]|\ud83e\uddd1\ud83c\udfff\u200d\ud83e\udd1d\u200d\ud83e\uddd1\ud83c[\udffb-\udfff]|\ud83d\udc68\u200d\u2764\ufe0f\u200d\ud83d\udc8b\u200d\ud83d\udc68|\ud83d\udc69\u200d\u2764\ufe0f\u200d\ud83d\udc8b\u200d\ud83d[\udc68\udc69]|\ud83e\udef1\ud83c\udffb\u200d\ud83e\udef2\ud83c[\udffc-\udfff]|\ud83e\udef1\ud83c\udffc\u200d\ud83e\udef2\ud83c[\udffb\udffd-\udfff]|\ud83e\udef1\ud83c\udffd\u200d\ud83e\udef2\ud83c[\udffb\udffc\udffe\udfff]|\ud83e\udef1\ud83c\udffe\u200d\ud83e\udef2\ud83c[\udffb-\udffd\udfff]|\ud83e\udef1\ud83c\udfff\u200d\ud83e\udef2\ud83c[\udffb-\udffe]|\ud83d\udc68\u200d\u2764\ufe0f\u200d\ud83d\udc68|\ud83d\udc69\u200d\u2764\ufe0f\u200d\ud83d[\udc68\udc69]|\ud83e\uddd1\u200d\ud83e\udd1d\u200d\ud83e\uddd1|\ud83d\udc6b\ud83c[\udffb-\udfff]|\ud83d\udc6c\ud83c[\udffb-\udfff]|\ud83d\udc6d\ud83c[\udffb-\udfff]|\ud83d\udc8f\ud83c[\udffb-\udfff]|\ud83d\udc91\ud83c[\udffb-\udfff]|\ud83e\udd1d\ud83c[\udffb-\udfff]|\ud83d[\udc6b-\udc6d\udc8f\udc91]|\ud83e\udd1d)|(?:\ud83d[\udc68\udc69]|\ud83e\uddd1)(?:\ud83c[\udffb-\udfff])?\u200d(?:\u2695\ufe0f|\u2696\ufe0f|\u2708\ufe0f|\ud83c[\udf3e\udf73\udf7c\udf84\udf93\udfa4\udfa8\udfeb\udfed]|\ud83d[\udcbb\udcbc\udd27\udd2c\ude80\ude92]|\ud83e[\uddaf-\uddb3\uddbc\uddbd])(?:\u200d\u27a1\ufe0f)?|(?:\ud83c[\udfcb\udfcc]|\ud83d[\udd74\udd75]|\u26f9)((?:\ud83c[\udffb-\udfff]|\ufe0f)\u200d[\u2640\u2642]\ufe0f(?:\u200d\u27a1\ufe0f)?)|(?:\ud83c[\udfc3\udfc4\udfca]|\ud83d[\udc6e\udc70\udc71\udc73\udc77\udc81\udc82\udc86\udc87\ude45-\ude47\ude4b\ude4d\ude4e\udea3\udeb4-\udeb6]|\ud83e[\udd26\udd35\udd37-\udd39\udd3d\udd3e\uddb8\uddb9\uddcd-\uddcf\uddd4\uddd6-\udddd])(?:\ud83c[\udffb-\udfff])?\u200d[\u2640\u2642]\ufe0f(?:\u200d\u27a1\ufe0f)?|(?:\ud83d\udc68\u200d\ud83d\udc68\u200d\ud83d\udc66\u200d\ud83d\udc66|\ud83d\udc68\u200d\ud83d\udc68\u200d\ud83d\udc67\u200d\ud83d[\udc66\udc67]|\ud83d\udc68\u200d\ud83d\udc69\u200d\ud83d\udc66\u200d\ud83d\udc66|\ud83d\udc68\u200d\ud83d\udc69\u200d\ud83d\udc67\u200d\ud83d[\udc66\udc67]|\ud83d\udc69\u200d\ud83d\udc69\u200d\ud83d\udc66\u200d\ud83d\udc66|\ud83d\udc69\u200d\ud83d\udc69\u200d\ud83d\udc67\u200d\ud83d[\udc66\udc67]|\ud83e\uddd1\u200d\ud83e\uddd1\u200d\ud83e\uddd2\u200d\ud83e\uddd2|\ud83d\udc68\u200d\ud83d\udc66\u200d\ud83d\udc66|\ud83d\udc68\u200d\ud83d\udc67\u200d\ud83d[\udc66\udc67]|\ud83d\udc68\u200d\ud83d\udc68\u200d\ud83d[\udc66\udc67]|\ud83d\udc68\u200d\ud83d\udc69\u200d\ud83d[\udc66\udc67]|\ud83d\udc69\u200d\ud83d\udc66\u200d\ud83d\udc66|\ud83d\udc69\u200d\ud83d\udc67\u200d\ud83d[\udc66\udc67]|\ud83d\udc69\u200d\ud83d\udc69\u200d\ud83d[\udc66\udc67]|\ud83e\uddd1\u200d\ud83e\uddd1\u200d\ud83e\uddd2|\ud83e\uddd1\u200d\ud83e\uddd2\u200d\ud83e\uddd2|\ud83c\udff3\ufe0f\u200d\u26a7\ufe0f|\ud83c\udff3\ufe0f\u200d\ud83c\udf08|\ud83d\ude36\u200d\ud83c\udf2b\ufe0f|\u26d3\ufe0f\u200d\ud83d\udca5|\u2764\ufe0f\u200d\ud83d\udd25|\u2764\ufe0f\u200d\ud83e\ude79|\ud83c\udf44\u200d\ud83d\udfeb|\ud83c\udf4b\u200d\ud83d\udfe9|\ud83c\udff4\u200d\u2620\ufe0f|\ud83d\udc15\u200d\ud83e\uddba|\ud83d\udc26\u200d\ud83d\udd25|\ud83d\udc3b\u200d\u2744\ufe0f|\ud83d\udc41\u200d\ud83d\udde8|\ud83d\udc68\u200d\ud83d[\udc66\udc67]|\ud83d\udc69\u200d\ud83d[\udc66\udc67]|\ud83d\udc6f\u200d\u2640\ufe0f|\ud83d\udc6f\u200d\u2642\ufe0f|\ud83d\ude2e\u200d\ud83d\udca8|\ud83d\ude35\u200d\ud83d\udcab|\ud83d\ude42\u200d\u2194\ufe0f|\ud83d\ude42\u200d\u2195\ufe0f|\ud83e\udd3c\u200d\u2640\ufe0f|\ud83e\udd3c\u200d\u2642\ufe0f|\ud83e\uddd1\u200d\ud83e\uddd2|\ud83e\uddde\u200d\u2640\ufe0f|\ud83e\uddde\u200d\u2642\ufe0f|\ud83e\udddf\u200d\u2640\ufe0f|\ud83e\udddf\u200d\u2642\ufe0f|\ud83d\udc08\u200d\u2b1b|\ud83d\udc26\u200d\u2b1b)|[#*0-9]\ufe0f?\u20e3|(?:[©®\u2122\u265f]\ufe0f)|(?:\ud83c[\udc04\udd70\udd71\udd7e\udd7f\ude02\ude1a\ude2f\ude37\udf21\udf24-\udf2c\udf36\udf7d\udf96\udf97\udf99-\udf9b\udf9e\udf9f\udfcd\udfce\udfd4-\udfdf\udff3\udff5\udff7]|\ud83d[\udc3f\udc41\udcfd\udd49\udd4a\udd6f\udd70\udd73\udd76-\udd79\udd87\udd8a-\udd8d\udda5\udda8\uddb1\uddb2\uddbc\uddc2-\uddc4\uddd1-\uddd3\udddc-\uddde\udde1\udde3\udde8\uddef\uddf3\uddfa\udecb\udecd-\udecf\udee0-\udee5\udee9\udef0\udef3]|[\u203c\u2049\u2139\u2194-\u2199\u21a9\u21aa\u231a\u231b\u2328\u23cf\u23ed-\u23ef\u23f1\u23f2\u23f8-\u23fa\u24c2\u25aa\u25ab\u25b6\u25c0\u25fb-\u25fe\u2600-\u2604\u260e\u2611\u2614\u2615\u2618\u2620\u2622\u2623\u2626\u262a\u262e\u262f\u2638-\u263a\u2640\u2642\u2648-\u2653\u2660\u2663\u2665\u2666\u2668\u267b\u267f\u2692-\u2697\u2699\u269b\u269c\u26a0\u26a1\u26a7\u26aa\u26ab\u26b0\u26b1\u26bd\u26be\u26c4\u26c5\u26c8\u26cf\u26d1\u26d3\u26d4\u26e9\u26ea\u26f0-\u26f5\u26f8\u26fa\u26fd\u2702\u2708\u2709\u270f\u2712\u2714\u2716\u271d\u2721\u2733\u2734\u2744\u2747\u2757\u2763\u2764\u27a1\u2934\u2935\u2b05-\u2b07\u2b1b\u2b1c\u2b50\u2b55\u3030\u303d\u3297\u3299])(?:\ufe0f|(?!\ufe0e))|(?:(?:\ud83c[\udfcb\udfcc]|\ud83d[\udd74\udd75\udd90]|\ud83e\udef0|[\u261d\u26f7\u26f9\u270c\u270d])(?:\ufe0f|(?!\ufe0e))|(?:\ud83c\udfc3|\ud83d\udeb6|\ud83e\uddce)(?:\ud83c[\udffb-\udfff])?(?:\u200d\u27a1\ufe0f)?|(?:\ud83c[\udf85\udfc2\udfc4\udfc7\udfca]|\ud83d[\udc42\udc43\udc46-\udc50\udc66-\udc69\udc6e\udc70-\udc78\udc7c\udc81-\udc83\udc85-\udc87\udcaa\udd7a\udd95\udd96\ude45-\ude47\ude4b-\ude4f\udea3\udeb4\udeb5\udec0\udecc]|\ud83e[\udd0c\udd0f\udd18-\udd1c\udd1e\udd1f\udd26\udd30-\udd39\udd3d\udd3e\udd77\uddb5\uddb6\uddb8\uddb9\uddbb\uddcd\uddcf\uddd1-\udddd\udec3-\udec5\udef1-\udef8]|[\u270a\u270b]))(?:\ud83c[\udffb-\udfff])?|(?:\ud83c\udff4\udb40\udc67\udb40\udc62\udb40\udc65\udb40\udc6e\udb40\udc67\udb40\udc7f|\ud83c\udff4\udb40\udc67\udb40\udc62\udb40\udc73\udb40\udc63\udb40\udc74\udb40\udc7f|\ud83c\udff4\udb40\udc67\udb40\udc62\udb40\udc77\udb40\udc6c\udb40\udc73\udb40\udc7f|\ud83c\udde6\ud83c[\udde8-\uddec\uddee\uddf1\uddf2\uddf4\uddf6-\uddfa\uddfc\uddfd\uddff]|\ud83c\udde7\ud83c[\udde6\udde7\udde9-\uddef\uddf1-\uddf4\uddf6-\uddf9\uddfb\uddfc\uddfe\uddff]|\ud83c\udde8\ud83c[\udde6\udde8\udde9\uddeb-\uddee\uddf0-\uddf5\uddf7\uddfa-\uddff]|\ud83c\udde9\ud83c[\uddea\uddec\uddef\uddf0\uddf2\uddf4\uddff]|\ud83c\uddea\ud83c[\udde6\udde8\uddea\uddec\udded\uddf7-\uddfa]|\ud83c\uddeb\ud83c[\uddee-\uddf0\uddf2\uddf4\uddf7]|\ud83c\uddec\ud83c[\udde6\udde7\udde9-\uddee\uddf1-\uddf3\uddf5-\uddfa\uddfc\uddfe]|\ud83c\udded\ud83c[\uddf0\uddf2\uddf3\uddf7\uddf9\uddfa]|\ud83c\uddee\ud83c[\udde8-\uddea\uddf1-\uddf4\uddf6-\uddf9]|\ud83c\uddef\ud83c[\uddea\uddf2\uddf4\uddf5]|\ud83c\uddf0\ud83c[\uddea\uddec-\uddee\uddf2\uddf3\uddf5\uddf7\uddfc\uddfe\uddff]|\ud83c\uddf1\ud83c[\udde6-\udde8\uddee\uddf0\uddf7-\uddfb\uddfe]|\ud83c\uddf2\ud83c[\udde6\udde8-\udded\uddf0-\uddff]|\ud83c\uddf3\ud83c[\udde6\udde8\uddea-\uddec\uddee\uddf1\uddf4\uddf5\uddf7\uddfa\uddff]|\ud83c\uddf4\ud83c\uddf2|\ud83c\uddf5\ud83c[\udde6\uddea-\udded\uddf0-\uddf3\uddf7-\uddf9\uddfc\uddfe]|\ud83c\uddf6\ud83c\udde6|\ud83c\uddf7\ud83c[\uddea\uddf4\uddf8\uddfa\uddfc]|\ud83c\uddf8\ud83c[\udde6-\uddea\uddec-\uddf4\uddf7-\uddf9\uddfb\uddfd-\uddff]|\ud83c\uddf9\ud83c[\udde6\udde8\udde9\uddeb-\udded\uddef-\uddf4\uddf7\uddf9\uddfb\uddfc\uddff]|\ud83c\uddfa\ud83c[\udde6\uddec\uddf2\uddf3\uddf8\uddfe\uddff]|\ud83c\uddfb\ud83c[\udde6\udde8\uddea\uddec\uddee\uddf3\uddfa]|\ud83c\uddfc\ud83c[\uddeb\uddf8]|\ud83c\uddfd\ud83c\uddf0|\ud83c\uddfe\ud83c[\uddea\uddf9]|\ud83c\uddff\ud83c[\udde6\uddf2\uddfc]|\ud83c[\udccf\udd8e\udd91-\udd9a\udde6-\uddff\ude01\ude32-\ude36\ude38-\ude3a\ude50\ude51\udf00-\udf20\udf2d-\udf35\udf37-\udf7c\udf7e-\udf84\udf86-\udf93\udfa0-\udfc1\udfc5\udfc6\udfc8\udfc9\udfcf-\udfd3\udfe0-\udff0\udff4\udff8-\udfff]|\ud83d[\udc00-\udc3e\udc40\udc44\udc45\udc51-\udc65\udc6a\udc6f\udc79-\udc7b\udc7d-\udc80\udc84\udc88-\udc8e\udc90\udc92-\udca9\udcab-\udcfc\udcff-\udd3d\udd4b-\udd4e\udd50-\udd67\udda4\uddfb-\ude44\ude48-\ude4a\ude80-\udea2\udea4-\udeb3\udeb7-\udebf\udec1-\udec5\uded0-\uded2\uded5-\uded7\udedc-\udedf\udeeb\udeec\udef4-\udefc\udfe0-\udfeb\udff0]|\ud83e[\udd0d\udd0e\udd10-\udd17\udd20-\udd25\udd27-\udd2f\udd3a\udd3c\udd3f-\udd45\udd47-\udd76\udd78-\uddb4\uddb7\uddba\uddbc-\uddcc\uddd0\uddde-\uddff\ude70-\ude7c\ude80-\ude88\ude90-\udebd\udebf-\udec2\udece-\udedb\udee0-\udee8]|[\u23e9-\u23ec\u23f0\u23f3\u267e\u26ce\u2705\u2728\u274c\u274e\u2753-\u2755\u2795-\u2797\u27b0\u27bf\ue50a])|\ufe0f/g;
var EMOJI_BASE = "https://cdn.jsdelivr.net/gh/jdecked/twemoji@15.1.0/assets/72x72/";
var emojiImgs = {}; /* url -> true once loaded (the browser HTTP cache keeps the bytes) */
function emojiIconId(raw) {
  var text = raw.indexOf("\u200D") < 0 ? raw.replace(/\uFE0F/g, "") : raw, r = [], p = 0, i, c;
  for (i = 0; i < text.length; i++) {
    c = text.charCodeAt(i);
    if (p) { r.push((0x10000 + ((p - 0xD800) << 10) + (c - 0xDC00)).toString(16)); p = 0; }
    else if (c >= 0xD800 && c <= 0xDBFF) p = c;
    else r.push(c.toString(16));
  }
  return r.join("-");
}
function emojiImg(raw) {
  var url = EMOJI_BASE + emojiIconId(raw) + ".png", i = el("img", "emo");
  i.src = url; i.alt = raw; i.setAttribute("draggable", "false");
  i.onload = function () { emojiImgs[url] = true; };
  i.onerror = function () { if (this.parentNode) this.parentNode.replaceChild(document.createTextNode(this.alt), this); };
  return i;
}
function appendEmoji(parent, text) {
  var re = EMOJI_RE, last = 0, m;
  re.lastIndex = 0;
  while ((m = re.exec(text)) !== null) {
    if (!m[0].length) { re.lastIndex++; continue; }
    if (m.index > last) parent.appendChild(document.createTextNode(text.slice(last, m.index)));
    if (!/^[\uFE0E\uFE0F]+$/.test(m[0])) parent.appendChild(emojiImg(m[0]));
    last = re.lastIndex;
  }
  if (last < text.length) parent.appendChild(document.createTextNode(text.slice(last)));
}
function appendWords(parent, t) {
  var parts = t.split(/(\s+)/);
  for (var i = 0; i < parts.length; i++) { var w = parts[i], id = P.emotes[w] || P.gEmotes[w]; if (id) parent.appendChild(emoteImg("https://cdn.7tv.app/emote/" + id + "/1x.webp", w)); else appendEmoji(parent, w); }
}
function toMap(list) { var o = {}; (list || []).forEach(function (p) { o[p[0]] = p[1]; }); return o; }
function loadEmotes(uid) {
  P.emotes = {};
  if (!Object.keys(P.gEmotes).length) call("sevenTv", { global: true }, function (e, j) { if (!e) P.gEmotes = toMap(j.emotes); });
  if (uid) call("sevenTv", { userId: +uid }, function (e, j) { if (!e) P.emotes = toMap(j.emotes); });
}

/* ---------- chat badges ----------
   Kick sends role badges in sender.identity.badges ({type, text, count, sort_order}) and image badges
   (level, global and channel badges) in sender.identity.badges_v2 ({name, image_url, sort_order, selected}).
   Role badges are drawn as small inline SVGs; subscriber badges use the channel's custom images by
   months subscribed (subscriber_badges from /api/v2/channels/<slug>), like kick.com. */
var BADGE_SVGS = {
  broadcaster: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18"><rect width="18" height="18" rx="4" fill="#E9113C"/><rect x="3" y="5" width="8.5" height="8" rx="1.5" fill="#fff"/><path d="M12.5 8l3-2v6l-3-2z" fill="#fff"/></svg>',
  moderator: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18"><path d="M9 1.5l6.5 2.4v4.6c0 4-2.7 6.9-6.5 8-3.8-1.1-6.5-4-6.5-8V3.9z" fill="#2FBF4A"/><path d="M5.4 9.2l2.4 2.4 4.8-4.8" stroke="#fff" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round"/></svg>',
  vip: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18"><path d="M9 1.8l7.2 5.4L9 16.2 1.8 7.2z" fill="#F32FD0"/><path d="M5.2 7.2h7.6L9 13.4z" fill="#FFB6F0"/></svg>',
  og: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18"><rect width="18" height="18" rx="4" fill="#3A4147"/><text x="9" y="12.6" font-family="Arial,sans-serif" font-size="7.5" font-weight="bold" fill="#fff" text-anchor="middle">OG</text></svg>',
  founder: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18"><circle cx="9" cy="9" r="8" fill="#F5B400"/><path d="M9 3.6l1.6 3.4 3.7.4-2.8 2.5.8 3.7L9 11.7l-3.3 1.9.8-3.7-2.8-2.5 3.7-.4z" fill="#fff"/></svg>',
  verified: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18"><circle cx="9" cy="9" r="8" fill="#3B9BFF"/><path d="M5.2 9.3l2.5 2.5 5.1-5.1" stroke="#fff" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round"/></svg>',
  subscriber: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18"><rect width="18" height="18" rx="4" fill="#53FC18"/><path d="M9 3.8l1.6 3.3 3.6.5-2.6 2.5.6 3.6L9 12l-3.2 1.7.6-3.6-2.6-2.5 3.6-.5z" fill="#0B0E0F"/></svg>',
  sub_gifter: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18"><rect x="2.5" y="7" width="13" height="9" rx="1" fill="#A96BFF"/><rect x="1.5" y="4.8" width="15" height="3" rx="1" fill="#C79BFF"/><rect x="8" y="4.8" width="2" height="11.2" fill="#fff"/><path d="M9 4.8C7 1.6 4.2 2.6 5.4 4.4c.6.8 2.2.6 3.6.4zm0 0c2-3.2 4.8-2.2 3.6-.4-.6.8-2.2.6-3.6.4z" fill="#C79BFF"/></svg>',
  staff: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18"><rect width="18" height="18" rx="4" fill="#53FC18"/><text x="9" y="13" font-family="Arial,sans-serif" font-size="11" font-weight="bold" fill="#0B0E0F" text-anchor="middle">K</text></svg>',
  sidekick: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18"><rect width="18" height="18" rx="4" fill="#53FC18"/><text x="9" y="13" font-family="Arial,sans-serif" font-size="11" font-weight="bold" fill="#0B0E0F" text-anchor="middle">K</text></svg>',
  trainwreckstv: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18"><rect width="18" height="18" rx="4" fill="#FF7A00"/><text x="9" y="12.6" font-family="Arial,sans-serif" font-size="8" font-weight="bold" fill="#fff" text-anchor="middle">TW</text></svg>'
};
var badgeCache = {}; /* src -> true once loaded */
function badgeImg(src, title, subCount) {
  var i = el("img", "badge");
  i.src = src; i.alt = title || ""; i.title = title || "";
  i.onload = function () { badgeCache[src] = true; };
  if (subCount != null) i._subCount = subCount;
  return i;
}
function svgBadge(type, title, subCount) {
  var svg = BADGE_SVGS[type]; if (!svg) return null;
  return badgeImg("data:image/svg+xml;charset=utf-8," + encodeURIComponent(svg), title, subCount);
}
/* highest custom subscriber badge whose months threshold is <= the user's months */
function subBadgeSrc(count) {
  var list = P.subBadges || [], best = null;
  for (var i = 0; i < list.length; i++) if (list[i].months <= count && (!best || list[i].months > best.months)) best = list[i];
  return best ? best.src : null;
}
function appendBadges(line, ident) {
  if (!ident) return;
  var all = [], i, b;
  var a = ident.badges || [], v2 = ident.badges_v2 || [];
  for (i = 0; i < a.length; i++) if (a[i] && a[i].type) all.push({ order: +a[i].sort_order || 0, role: a[i] });
  for (i = 0; i < v2.length; i++) if (v2[i] && v2[i].image_url && v2[i].selected !== false && /^https:\/\//.test(v2[i].image_url)) all.push({ order: +v2[i].sort_order || 0, img: v2[i] });
  all.sort(function (x, y) { return x.order - y.order; });
  for (i = 0; i < all.length; i++) {
    b = all[i]; var node = null;
    if (b.img) node = badgeImg(b.img.image_url, b.img.name === "level" && b.img.metadata ? "Level " + b.img.metadata.level : (b.img.name || ""));
    else if (b.role.type === "subscriber") {
      var count = +b.role.count || 1, src = subBadgeSrc(count);
      node = src ? badgeImg(src, "Subscriber (" + count + " months)", count) : svgBadge("subscriber", "Subscriber (" + count + " months)", count);
      if (node && !src) node._subFallback = true;
      if (node) node.onerror = function () { var f = svgBadge("subscriber", this.title, this._subCount); if (f && this.parentNode) this.parentNode.replaceChild(f, this); };
    } else node = svgBadge(b.role.type, b.role.text || b.role.type);
    if (node) line.appendChild(node);
  }
}
function loadSubBadges(slug) {
  P.subBadges = [];
  if (!slug || !/^[a-zA-Z0-9_-]{1,60}$/.test(slug)) return;
  call("fetch", { path: "/api/v2/channels/" + slug }, function (e, j) {
    if (e || P.slug !== slug || !j || j.status !== 200) return;
    var body = null; try { body = JSON.parse(j.body); } catch (x) {}
    var list = (body && body.subscriber_badges) || [], out = [];
    for (var i = 0; i < list.length; i++) { var b = list[i], src = b && b.badge_image && b.badge_image.src; if (src && /^https:\/\//.test(src)) out.push({ months: +b.months || 0, src: src }); }
    P.subBadges = out;
    /* messages drawn before the list arrived: swap fallback subscriber badges for the custom image */
    var imgs = $("chatlist").getElementsByTagName("img");
    for (var k = 0; k < imgs.length; k++) {
      var im = imgs[k]; if (!im._subFallback) continue;
      var s2 = subBadgeSrc(im._subCount || 1);
      if (s2) { im._subFallback = false; im.onerror = function () { var f = svgBadge("subscriber", this.title, this._subCount); if (f && this.parentNode) this.parentNode.replaceChild(f, this); }; im.src = s2; }
    }
  });
}
/* ---------- keys ---------- */
var lastBack = 0;
/* One physical OK press must activate only once:
   - a held OK auto-repeats keydown (ev.repeat): repeats are ignored for OK.
   - if one press is delivered both as a pointer click and as an Enter keydown, the second
     delivery on the same element within OK_DUP_MS is ignored. Two presses of the same kind
     (OK then OK, or click then click) are never merged, so typing "tt" still works. */
var okGuard = { keyT: 0, keyEl: null, clickT: 0, clickEl: null };
var OK_DUP_MS = 450;
document.addEventListener("keydown", function (ev) {
  var k = ev.keyCode, dir = k === K.LEFT ? "left" : k === K.RIGHT ? "right" : k === K.UP ? "up" : k === K.DOWN ? "down" : null;
  if (layer === "player" || layer === "qmenu") showOsd();
  if (dir) { ev.preventDefault(); move(dir); return; }
  if (k === K.OK) {
    ev.preventDefault(); if (!focusEl) return;
    if (ev.repeat) return;
    var nowK = Date.now();
    if (okGuard.clickEl === focusEl && nowK - okGuard.clickT < OK_DUP_MS) { okGuard.clickT = 0; return; }
    okGuard.keyT = nowK; okGuard.keyEl = focusEl;
    if (focusEl._ok) focusEl._ok(); else if (focusEl.getAttribute("data-nav")) setView(focusEl.getAttribute("data-nav"), true); else if (focusEl.getAttribute("data-act")) osdAction(focusEl.getAttribute("data-act")); return; }
  if (k === K.BACK || k === K.ESC || k === K.BACK2) {
    ev.preventDefault();
    if (layer === "osk") closeOsk(false);
    else if (layer === "qmenu") closeQuality();
    else if (layer === "player") closePlayer();
    else if (focusEl && !focusEl.getAttribute("data-nav")) { var r = document.querySelector('.ritem[data-nav="' + S.view + '"]'); setFocus(r); }
    else { if (Date.now() - lastBack < 2500) { try { window.close(); } catch (e) {} } else { lastBack = Date.now(); toast("Press Back again to exit"); } }
    return;
  }
  if (layer === "player" && (k === K.PAUSE || k === K.PLAY)) { var v = $("video"); if (k === K.PAUSE) v.pause(); else goLive(true); }
  if (layer === "player" && k === K.STOP) closePlayer();
});
document.addEventListener("click", function (ev) { var t = ev.target; while (t && t !== document && !(t.classList && t.classList.contains("focusable"))) t = t.parentNode; if (t && t.classList) {
  var nowC = Date.now();
  if (okGuard.keyEl === t && nowC - okGuard.keyT < OK_DUP_MS) { okGuard.keyT = 0; setFocus(t, true); return; }
  okGuard.clickT = nowC; okGuard.clickEl = t;
  setFocus(t, true); var e2 = { keyCode: 13, preventDefault: function () {} }; if (t._ok) t._ok(); else if (t.getAttribute("data-nav")) setView(t.getAttribute("data-nav"), true); else if (t.getAttribute("data-act")) osdAction(t.getAttribute("data-act")); } });
$("video").addEventListener("ended", function () { if (P.slug && P.hls) streamEnded("video ended"); });
document.addEventListener("visibilitychange", function () { if (document.hidden) { if (P.slug) { stopOfflinePoll(); stopHls(); stopChat(); } } else { refreshState(); if (!P.slug) return; if (P.ch && isLiveCh(P.ch) && !P.failed) { startHls(P.ch.playbackUrl); } else if (isMissing(P.ch)) { checkLive(false); } else { startOfflinePoll(); checkLive(false); } if (P.chatOn) startChat(); } });
/* remember which card opened the player */
var _open = openPlayer; openPlayer = function (slug, hint) { P.returnFocus = focusEl; _open(slug, hint); };


/* ---------- webOS screen saver suppression ----------
   webOS asks registered clients before starting the screen saver. We register once and answer
   ack:false (deny) while a stream is actively playing, ack:true (allow) otherwise, so the
   screen saver still protects the panel on Browse/Following/Search/Account, paused or offline. */
var SS_URI = "luna://com.webos.service.tvpower/power/";
var ssBridge = null, ssRetry = null;
function videoActive() {
  var v = $("video");
  return !!(P.slug && layer !== "main" && P.hls && !P.failed && v && !v.paused && !v.ended && document.hidden !== true && !$("player").classList.contains("hidden"));
}
function ssRespond(ts, ack) {
  var B = window.WebOSServiceBridge || window.PalmServiceBridge; if (!B) return;
  try {
    var b = new B();
    b.onservicecallback = function (r) { tlog("ss response ack=" + ack + " -> " + String(r).slice(0, 120)); };
    b.call(SS_URI + "responseScreenSaverRequest", JSON.stringify({ clientName: "com.tvcontrol.kick", timestamp: ts, ack: !!ack }));
  } catch (e) { tlog("ss respond failed " + e); }
}
function ssRegister() {
  var B = window.WebOSServiceBridge || window.PalmServiceBridge; if (!B) return;
  clearTimeout(ssRetry);
  try {
    ssBridge = new B();
    ssBridge.onservicecallback = function (r) {
      var j = null; try { j = JSON.parse(r); } catch (e) {}
      if (!j) return;
      if (j.returnValue === false) { tlog("ss register failed " + (j.errorText || "")); clearTimeout(ssRetry); ssRetry = setTimeout(ssRegister, 10000); return; }
      if (j.timestamp !== undefined && j.timestamp !== null) {
        var active = videoActive();
        tlog("ss request ts=" + j.timestamp + " playing=" + active);
        ssRespond(j.timestamp, !active);
      }
    };
    ssBridge.call(SS_URI + "registerScreenSaverRequest", JSON.stringify({ clientName: "com.tvcontrol.kick", subscribe: true }));
  } catch (e) { tlog("ss register error " + e); ssRetry = setTimeout(ssRegister, 10000); }
}

/* ---------- boot ---------- */
function params() { try { return JSON.parse(window.PalmSystem && PalmSystem.launchParams || "{}") || {}; } catch (e) { return {}; } }
document.addEventListener("webOSRelaunch", function () { var p = params(); if (p.view) { if (layer === "player") closePlayer(); setView(p.view, true); } if (p.play) openPlayer(p.play); });
heartbeat();
ssRegister();
refreshState(function (e) {
  if (e) tlog("getState failed " + e);
  var p = params(), v = p.view || (S.svc && S.svc.channels && S.svc.channels.length ? "following" : "browse");
  setView(v, true);
  if (!focusEl) setFocus(document.querySelector('.ritem[data-nav="' + v + '"]'));
  if (p.play) openPlayer(p.play);
});
setInterval(function () { if (S.view === "following" && layer === "main") { followFetchedAt = 0; loadFollowingData(); } }, 120000);
window.KickTV = { setView: setView, openPlayer: openPlayer, state: S, P: P };
})();
