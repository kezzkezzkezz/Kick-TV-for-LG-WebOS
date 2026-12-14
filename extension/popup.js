/* Popup for Kick TV Token Sync. Never receives or displays the token value. */
"use strict";
const $ = (id) => document.getElementById(id);
let editing = false;

function rel(ts) {
  if (!ts) return "never";
  const d = Date.now() - ts;
  const m = Math.round(d / 60000);
  let r;
  if (d < 45000) r = "just now";
  else if (m < 60) r = m + " min ago";
  else if (m < 60 * 24) r = Math.round(m / 60) + " h ago";
  else r = Math.round(m / 1440) + " d ago";
  const d0 = new Date(ts), today = new Date().toDateString() === d0.toDateString();
  return r + " (" + (today ? d0.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }) : d0.toLocaleString([], { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" })) + ")";
}

function render(s) {
  if (!s) return;
  if (!editing && document.activeElement !== $("tvUrl")) $("tvUrl").value = s.tvUrl || "";
  const c = $("cookie");
  c.textContent = s.cookiePresent ? (s.inSync ? "Present · in sync" : "Present") : "Not found";
  c.className = "v " + (s.cookiePresent ? "ok" : "warn");

  const l = $("last");
  if (s.lastSyncOk === null || s.lastSyncOk === undefined) { l.textContent = "Not synced yet"; l.className = "v"; }
  else if (s.lastSyncOk) { l.textContent = "Success"; l.className = "v ok"; }
  else { l.textContent = "Failed"; l.className = "v err"; }

  $("when").textContent = s.lastSyncOk ? rel(s.lastSyncAt) : (s.lastAttemptAt ? "tried " + rel(s.lastAttemptAt) : "never");
  $("detail").textContent = s.lastSyncMessage || "";
}

function refresh() {
  chrome.runtime.sendMessage({ type: "GET_STATUS" }, (s) => { if (!chrome.runtime.lastError) render(s); });
}

$("tvUrl").addEventListener("input", () => { editing = true; $("urlMsg").textContent = ""; });
$("save").addEventListener("click", () => {
  $("save").disabled = true;
  chrome.runtime.sendMessage({ type: "SET_TV_URL", tvUrl: $("tvUrl").value }, (r) => {
    $("save").disabled = false;
    editing = false;
    const m = $("urlMsg");
    if (chrome.runtime.lastError || !r) { m.textContent = "Could not save."; m.className = "msg err"; return; }
    if (!r.ok) { m.textContent = r.error || "Invalid URL"; m.className = "msg err"; return; }
    m.textContent = "Saved " + r.tvUrl; m.className = "msg ok";
    $("tvUrl").value = r.tvUrl;
    render(r);
  });
});

$("sync").addEventListener("click", () => {
  $("sync").disabled = true;
  $("sync").textContent = "Syncing…";
  chrome.runtime.sendMessage({ type: "SYNC_NOW" }, (r) => {
    $("sync").disabled = false;
    $("sync").textContent = "Sync now";
    if (!chrome.runtime.lastError && r) render(r);
  });
});

refresh();
setInterval(refresh, 3000);
