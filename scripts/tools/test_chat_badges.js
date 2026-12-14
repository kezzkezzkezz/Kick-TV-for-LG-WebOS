// Node test for chat badges in app/app.js (run: node scripts/tools/test_chat_badges.js)
var fs = require("fs"), path = require("path"), vm = require("vm");
var src = fs.readFileSync(path.join(__dirname, "..", "..", "app", "app.js"), "utf8");
function extract(name) {
  var start = src.indexOf("function " + name + "(");
  if (start < 0) throw new Error("missing " + name);
  var depth = 0, i = src.indexOf("{", start);
  for (var j = i; j < src.length; j++) { if (src[j] === "{") depth++; else if (src[j] === "}") { depth--; if (!depth) return src.slice(start, j + 1); } }
}
var svgs = src.slice(src.indexOf("var BADGE_SVGS = "), src.indexOf("var badgeCache"));
function Node() { this.childNodes = []; this.parentNode = null; }
Node.prototype.appendChild = function (n) { n.parentNode = this; this.childNodes.push(n); return n; };
Node.prototype.replaceChild = function (n, old) { var i = this.childNodes.indexOf(old); this.childNodes[i] = n; n.parentNode = this; return old; };
Node.prototype.getElementsByTagName = function (t) { var out = []; this.childNodes.forEach(function (c) { if (c.tagName === t) out.push(c); (c.getElementsByTagName ? c.getElementsByTagName(t).forEach(function (x) { out.push(x); }) : null); }); return out; };
function Elem(tag) { Node.call(this); this.tagName = tag; this.attrs = {}; }
Elem.prototype = Object.create(Node.prototype);
Elem.prototype.setAttribute = function (k, v) { this.attrs[k] = v; };
var document = { createElement: function (t) { return new Elem(t); }, createTextNode: function (t) { return { nodeValue: t }; } };
function el(tag, cls) { var e = document.createElement(tag); if (cls) e.className = cls; return e; }
var chatlist = new Elem("div");
function $(id) { return chatlist; }
var P = { slug: "rayj", subBadges: [] };
var fetchResp = null;
function call(method, payload, cb) { calls.push({ method: method, path: payload.path }); cb(null, fetchResp); }
var calls = [];
var ctx = { document: document, el: el, P: P, badgeCache: {}, $: $, call: call, encodeURIComponent: encodeURIComponent };
vm.createContext(ctx);
vm.runInContext(svgs + "\n" + ["badgeImg", "svgBadge", "subBadgeSrc", "appendBadges", "loadSubBadges"].map(extract).join("\n") + "\nthis.api={appendBadges:appendBadges, loadSubBadges:loadSubBadges, subBadgeSrc:subBadgeSrc};", ctx);

var fails = 0;
function check(name, cond, detail) { console.log((cond ? "PASS " : "FAIL ") + name + (cond ? "" : "  -> " + detail)); if (!cond) fails++; }
function describe(line) {
  return line.childNodes.map(function (n) {
    if (n.src.indexOf("data:image/svg+xml") === 0) { var svg = decodeURIComponent(n.src.split(",")[1]); var t = svg.match(/>([A-Z]+)<\/text>/); return "svg:" + (t ? t[1] : n.title); }
    return n.src;
  }).join(" | ");
}

// custom subscriber badges like silentdestroyer's channel API
P.subBadges = [{ months: 1, src: "https://files.kick.com/sb/1.png" }, { months: 2, src: "https://files.kick.com/sb/2.png" }, { months: 6, src: "https://files.kick.com/sb/6.png" }, { months: 12, src: "https://files.kick.com/sb/12.png" }];

var line = new Elem("div");
ctx.api.appendBadges(line, { color: "#fff", badges: [{ type: "vip", text: "VIP", sort_order: 5 }, { type: "og", text: "OG", sort_order: 7 }, { type: "subscriber", text: "Subscriber", count: 6, sort_order: 9 }], badges_v2: [{ name: "level", image_url: "https://ext.cdn.kick.com/chat/badges/19_x.png", metadata: { level: 19 }, selected: true, sort_order: 1 }] });
check("vip+og+subscriber(6 months custom)+level ordered by sort_order", describe(line) === "https://ext.cdn.kick.com/chat/badges/19_x.png | svg:VIP | svg:OG | https://files.kick.com/sb/6.png", describe(line));

line = new Elem("div");
ctx.api.appendBadges(line, { badges: [{ type: "moderator", text: "Moderator", sort_order: 12 }, { type: "verified", text: "Verified channel", sort_order: 14 }], badges_v2: [] });
check("moderator + verified", describe(line) === "svg:Moderator | svg:Verified channel", describe(line));

line = new Elem("div");
ctx.api.appendBadges(line, { badges: [{ type: "founder", text: "Founder", sort_order: 6 }, { type: "sub_gifter", text: "Sub Gifter", count: 19, sort_order: 8 }, { type: "broadcaster", text: "Broadcaster", sort_order: 0 }], badges_v2: [{ name: "kick_founder22", image_url: "https://ext.cdn.kick.com/chat/badges/kick_founder22_x.png", selected: true, sort_order: 2 }, { name: "hidden", image_url: "https://ext.cdn.kick.com/chat/badges/h.png", selected: false, sort_order: 3 }] });
check("broadcaster, founder image, founder, sub gifter; unselected v2 skipped", describe(line) === "svg:Broadcaster | https://ext.cdn.kick.com/chat/badges/kick_founder22_x.png | svg:Founder | svg:Sub Gifter", describe(line));

line = new Elem("div");
ctx.api.appendBadges(line, { badges: [{ type: "subscriber", text: "Subscriber", count: 8, sort_order: 9 }] });
check("8 months uses 6-month badge", describe(line) === "https://files.kick.com/sb/6.png", describe(line));
line = new Elem("div");
ctx.api.appendBadges(line, { badges: [{ type: "subscriber", text: "Subscriber", count: 40, sort_order: 9 }] });
check("40 months uses 12-month badge", describe(line) === "https://files.kick.com/sb/12.png", describe(line));

P.subBadges = [];
line = new Elem("div");
ctx.api.appendBadges(line, { badges: [{ type: "subscriber", text: "Subscriber", count: 3, sort_order: 9 }] });
check("no custom badges -> default subscriber svg", describe(line) === "svg:Subscriber (3 months)" && line.childNodes[0]._subFallback === true, describe(line));

line = new Elem("div");
ctx.api.appendBadges(line, undefined);
ctx.api.appendBadges(line, { color: "#fff" });
ctx.api.appendBadges(line, { badges: [{ type: "unknown_future_badge", text: "?" }] });
check("missing identity / unknown badge type -> nothing drawn", line.childNodes.length === 0, String(line.childNodes.length));

// loadSubBadges reads subscriber_badges through the backend fetch RPC and upgrades fallback badges already drawn
chatlist.appendChild(line.childNodes[0] || new Elem("span"));
var pending = new Elem("div");
ctx.api.appendBadges(pending, { badges: [{ type: "subscriber", text: "Subscriber", count: 3, sort_order: 9 }] });
chatlist.appendChild(pending);
fetchResp = { status: 200, body: JSON.stringify({ subscriber_badges: [{ months: 1, badge_image: { src: "https://files.kick.com/sb/1.png" } }, { months: 3, badge_image: { src: "https://files.kick.com/sb/3.png" } }] }) };
ctx.api.loadSubBadges("rayj");
check("fetch path", calls.length === 1 && calls[0].method === "fetch" && calls[0].path === "/api/v2/channels/rayj", JSON.stringify(calls));
check("subscriber badges stored", P.subBadges.length === 2, JSON.stringify(P.subBadges));
check("fallback badge upgraded to custom 3-month image", pending.childNodes[0].src === "https://files.kick.com/sb/3.png", pending.childNodes[0].src);

console.log(fails ? fails + " FAILED" : "all passed");
process.exit(fails ? 1 : 0);
