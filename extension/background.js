/* Kick TV Token Sync - MV3 background service worker.
 * Reads the kick.com "session_token" cookie and POSTs it to the TV companion server
 * (POST <tvUrl>/api/session  {"token": "..."}), exactly like the phone page's "Save & Sync".
 * The raw token is never logged, stored by the extension, or shown in the UI; only a SHA-256 hash of the
 * last successfully synced token is kept, to skip redundant syncs. */
"use strict";

const DEFAULT_TV_URL = "http://10.1.1.252:8787";
const ALARM_NAME = "kick-tv-sync";
const ALARM_MINUTES = 15;
const FETCH_TIMEOUT_MS = 25000; // the TV calls Kick to sync follows before it answers
const COOKIE_DEBOUNCE_MS = 1500;

/* ---------- storage ---------- */
async function getSettings() {
  const s = await chrome.storage.local.get(["tvUrl", "lastSyncAt", "lastSyncOk", "lastSyncMessage", "followedCount", "lastSyncedHash", "lastSyncedUrl", "lastAttemptAt"]);
  return Object.assign({ tvUrl: DEFAULT_TV_URL }, s);
}
function normaliseTvUrl(u) {
  u = String(u || "").trim();
  if (!u) return DEFAULT_TV_URL;
  if (!/^https?:\/\//i.test(u)) u = "http://" + u;
  let url;
  try { url = new URL(u); } catch (e) { throw new Error("That is not a valid URL"); }
  if (url.protocol !== "http:" && url.protocol !== "https:") throw new Error("TV URL must start with http://");
  return url.origin;
}

/* ---------- cookie ---------- */
function isKickDomain(d) {
  d = String(d || "").toLowerCase().replace(/^\./, "");
  return d === "kick.com" || d.endsWith(".kick.com");
}
/* Returns the cookie value exactly as the browser stores it (same as copying it from DevTools > Application > Cookies).
 * The TV service URL-decodes it itself (sessionHeaders), so we must NOT decode it here. */
async function readSessionCookie() {
  let list = [];
  try { list = await chrome.cookies.getAll({ domain: "kick.com", name: "session_token" }); } catch (e) { list = []; }
  list = (list || []).filter((c) => c && c.name === "session_token" && isKickDomain(c.domain) && c.value);
  if (!list.length) return null;
  const score = (c) => (c.domain.replace(/^\./, "").toLowerCase() === "kick.com" ? 2 : 0) + (c.domain.startsWith(".") ? 1 : 0);
  list.sort((a, b) => score(b) - score(a) || (b.expirationDate || 0) - (a.expirationDate || 0));
  return list[0].value;
}
async function sha256Hex(text) {
  const buf = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return Array.from(new Uint8Array(buf)).map((b) => b.toString(16).padStart(2, "0")).join("");
}

/* ---------- sync ---------- */
let running = null;
let rerun = null;

function syncNow(opts) {
  opts = opts || {};
  if (running) {
    if (opts.force) rerun = Object.assign({}, rerun || {}, opts);
    return running.then((r) => (rerun ? runQueued() : r));
  }
  running = doSync(opts).finally(() => { running = null; });
  return running.then((r) => (rerun ? runQueued() : r));
}
function runQueued() {
  const o = rerun; rerun = null;
  return syncNow(o);
}

async function record(fields) {
  fields.lastAttemptAt = Date.now();
  await chrome.storage.local.set(fields);
}

async function doSync(opts) {
  const s = await getSettings();
  let tvUrl;
  try { tvUrl = normaliseTvUrl(s.tvUrl); } catch (e) { tvUrl = DEFAULT_TV_URL; }
  const token = await readSessionCookie();
  if (!token) {
    await record({ lastSyncOk: false, lastSyncMessage: "No kick.com session_token cookie found. Sign in at kick.com in this browser." , cookiePresent: false });
    return { ok: false, reason: "no-cookie" };
  }
  const hash = await sha256Hex(token);
  if (!opts.force && s.lastSyncOk && s.lastSyncedHash === hash && s.lastSyncedUrl === tvUrl) {
    await chrome.storage.local.set({ cookiePresent: true, lastCheckAt: Date.now() });
    return { ok: true, skipped: true };
  }

  let res, body = null;
  const ctl = new AbortController();
  const timer = setTimeout(() => ctl.abort(), FETCH_TIMEOUT_MS);
  try {
    res = await fetch(tvUrl + "/api/session", {
      method: "POST",
      headers: { "Content-Type": "application/json", "Accept": "application/json" },
      body: JSON.stringify({ token: token }),
      cache: "no-store",
      credentials: "omit",
      signal: ctl.signal
    });
    try { body = await res.json(); } catch (e) { body = null; }
  } catch (e) {
    clearTimeout(timer);
    const why = (e && e.name === "AbortError") ? "timed out" : "not reachable";
    await record({ cookiePresent: true, lastSyncOk: false, lastSyncMessage: "TV " + why + " at " + tvUrl + ". Will retry every " + ALARM_MINUTES + " minutes and when the token changes." });
    return { ok: false, reason: "unreachable" };
  }
  clearTimeout(timer);

  if (res.ok && body && body.ok) {
    const count = typeof body.count === "number" ? body.count : null;
    await record({
      cookiePresent: true, lastSyncOk: true, lastSyncAt: Date.now(),
      lastSyncMessage: count === null ? "Synced to TV." : "Synced " + count + " followed channel" + (count === 1 ? "" : "s") + " to the TV.",
      followedCount: count, lastSyncedHash: hash, lastSyncedUrl: tvUrl
    });
    return { ok: true };
  }
  const err = (body && body.error) ? String(body.error) : ("TV answered HTTP " + res.status);
  // Token saved but Kick refused it? Keep lastSyncedHash unset for this token so a later retry can succeed if Kick was just unreachable.
  await record({ cookiePresent: true, lastSyncOk: false, lastSyncMessage: err });
  return { ok: false, reason: "rejected" };
}

/* ---------- scheduling ---------- */
async function ensureAlarm() {
  const a = await chrome.alarms.get(ALARM_NAME);
  if (!a || a.periodInMinutes !== ALARM_MINUTES) await chrome.alarms.create(ALARM_NAME, { delayInMinutes: 1, periodInMinutes: ALARM_MINUTES });
}
async function initDefaults() {
  const s = await chrome.storage.local.get(["tvUrl"]);
  if (!s.tvUrl) await chrome.storage.local.set({ tvUrl: DEFAULT_TV_URL });
}

chrome.runtime.onInstalled.addListener(() => { initDefaults().then(ensureAlarm).then(() => syncNow({ reason: "installed" })); });
chrome.runtime.onStartup.addListener(() => { ensureAlarm().then(() => syncNow({ reason: "startup" })); });
chrome.alarms.onAlarm.addListener((alarm) => { if (alarm && alarm.name === ALARM_NAME) syncNow({ reason: "alarm" }); });

let cookieTimer = null;
chrome.cookies.onChanged.addListener((info) => {
  const c = info && info.cookie;
  if (!c || c.name !== "session_token" || !isKickDomain(c.domain)) return;
  // Overwrites fire a "removed" (cause "overwrite") followed by the new value; ignore the removal half.
  if (info.removed && info.cause === "overwrite") return;
  if (info.removed) {
    chrome.storage.local.set({ cookiePresent: false });
    return; // signed out: leave the TV's saved token alone
  }
  clearTimeout(cookieTimer);
  cookieTimer = setTimeout(() => syncNow({ reason: "cookie-changed" }), COOKIE_DEBOUNCE_MS);
});

chrome.runtime.onMessage.addListener((msg, sender, sendResponse) => {
  if (!msg || typeof msg !== "object") return;
  if (msg.type === "SYNC_NOW") {
    syncNow({ force: true, reason: "popup" }).then(async (r) => sendResponse(Object.assign({ result: r }, await statusForPopup()))).catch((e) => sendResponse({ error: String(e && e.message || e) }));
    return true;
  }
  if (msg.type === "GET_STATUS") {
    ensureAlarm();
    statusForPopup().then(sendResponse);
    return true;
  }
  if (msg.type === "SET_TV_URL") {
    (async () => {
      let url;
      try { url = normaliseTvUrl(msg.tvUrl); } catch (e) { return sendResponse({ ok: false, error: e.message }); }
      const prev = (await getSettings()).tvUrl;
      await chrome.storage.local.set({ tvUrl: url });
      if (url !== prev) await syncNow({ force: true, reason: "url-changed" });
      sendResponse(Object.assign({ ok: true, tvUrl: url }, await statusForPopup()));
    })();
    return true;
  }
});

async function statusForPopup() {
  const s = await getSettings();
  const token = await readSessionCookie();
  let inSync = false;
  if (token && s.lastSyncedHash) inSync = (await sha256Hex(token)) === s.lastSyncedHash && !!s.lastSyncOk;
  return {
    tvUrl: s.tvUrl || DEFAULT_TV_URL,
    cookiePresent: !!token,
    inSync: inSync,
    lastSyncAt: s.lastSyncAt || null,
    lastAttemptAt: s.lastAttemptAt || null,
    lastSyncOk: s.lastSyncOk === undefined ? null : s.lastSyncOk,
    lastSyncMessage: s.lastSyncMessage || "",
    followedCount: typeof s.followedCount === "number" ? s.followedCount : null
  };
}

// Service worker (re)start: make sure the alarm exists.
ensureAlarm();
