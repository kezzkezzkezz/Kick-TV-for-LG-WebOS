// Node test for chat emoji rendering in app/app.js (run: node scripts/tools/test_chat_emoji.js)
var fs = require("fs"), path = require("path"), vm = require("vm");
var src = fs.readFileSync(path.join(__dirname, "..", "..", "app", "app.js"), "utf8");
function extract(name) {
  var start = src.indexOf("function " + name + "(");
  if (start < 0) throw new Error("missing " + name);
  var depth = 0, i = src.indexOf("{", start);
  for (var j = i; j < src.length; j++) { if (src[j] === "{") depth++; else if (src[j] === "}") { depth--; if (!depth) return src.slice(start, j + 1); } }
}
var reLine = src.split("\n").filter(function (l) { return l.indexOf("var EMOJI_RE = ") === 0; })[0];
if (!reLine) throw new Error("missing EMOJI_RE");

// minimal DOM
function Node(type) { this.nodeType = type; this.childNodes = []; this.parentNode = null; }
Node.prototype.appendChild = function (n) { n.parentNode = this; this.childNodes.push(n); return n; };
Node.prototype.replaceChild = function (n, old) { var i = this.childNodes.indexOf(old); this.childNodes[i] = n; n.parentNode = this; old.parentNode = null; return old; };
function Text(t) { Node.call(this, 3); this.nodeValue = t; }
Text.prototype = Object.create(Node.prototype);
function Elem(tag) { Node.call(this, 1); this.tagName = tag; this.attrs = {}; }
Elem.prototype = Object.create(Node.prototype);
Elem.prototype.setAttribute = function (k, v) { this.attrs[k] = v; };
var document = {
  createElement: function (t) { return new Elem(t); },
  createTextNode: function (t) { return new Text(t); }
};
function el(tag, cls, text) { var e = document.createElement(tag); if (cls) e.className = cls; if (text != null) e.textContent = text; return e; }
var P = { emotes: {}, gEmotes: { KEKW: "37226" } };

var code = reLine + "\n" + ["emojiIconId", "emojiImg", "appendEmoji", "appendWords", "appendText", "emoteImg"].map(extract).join("\n") +
  "\nthis.api = { appendText: appendText, emojiIconId: emojiIconId, appendEmoji: appendEmoji };";
var ctx = { document: document, el: el, P: P, EMOJI_BASE: "https://cdn.jsdelivr.net/gh/jdecked/twemoji@15.1.0/assets/72x72/", emojiImgs: {} };
vm.createContext(ctx);
vm.runInContext(code, ctx);

function render(text) {
  var root = new Elem("div");
  ctx.api.appendText(root, text);
  return root.childNodes.map(function (n) {
    if (n.nodeType === 3) return { text: n.nodeValue };
    return { img: n.className === "emo" ? "emoji" : "emote", src: n.src, alt: n.alt, node: n };
  });
}
function summary(parts) { return parts.map(function (p) { return p.text != null ? JSON.stringify(p.text) : "[" + p.img + " " + p.src.split("/").pop() + "]"; }).join(" "); }
function loneSurrogates(parts) {
  return parts.some(function (p) { if (p.text == null) return false; for (var i = 0; i < p.text.length; i++) { var c = p.text.charCodeAt(i); if (c >= 0xD800 && c <= 0xDBFF) { var d = p.text.charCodeAt(i + 1); if (!(d >= 0xDC00 && d <= 0xDFFF)) return true; i++; } else if (c >= 0xDC00 && c <= 0xDFFF) return true; } return false; });
}
var fails = 0;
function check(name, cond, detail) { console.log((cond ? "PASS " : "FAIL ") + name + (cond ? "" : "  -> " + detail)); if (!cond) fails++; }

var cases = [
  // the live rayj chat line that showed two diamonds: U+1F922 nauseated face (not in the TV fonts)
  ["\uD83E\uDD22", "[emoji 1f922.png]"],
  ["\uD83E\uDD14\uD83D\uDE02this", "[emoji 1f914.png] [emoji 1f602.png] \"this\""],
  ["\uD83D\uDE02\uD83E\uDD23\uD83D\uDE02", "[emoji 1f602.png] [emoji 1f923.png] [emoji 1f602.png]"],
  ["\uD83D\uDC53 ON \uD83E\uDD77\uD83C\uDFFE", "[emoji 1f453.png] \" ON \" [emoji 1f977-1f3fe.png]"],
  ["hi \u2764\uFE0F there", "\"hi \" [emoji 2764.png] \" there\""],
  ["\uD83C\uDDE6\uD83C\uDDFA", "[emoji 1f1e6-1f1fa.png]"],
  ["\uD83D\uDC68\u200D\uD83D\uDC69\u200D\uD83D\uDC67\u200D\uD83D\uDC66", "[emoji 1f468-200d-1f469-200d-1f467-200d-1f466.png]"],
  ["1\uFE0F\u20E3", "[emoji 31-20e3.png]"],
  ["[emote:37226:KEKW]\uD83E\uDD22 [emote:1:x]", "[emote https://files.kick.com/emotes/37226/fullsize] [emoji 1f922.png] \" \" [emote https://files.kick.com/emotes/1/fullsize]"],
  ["KEKW \uD83E\uDD14", "[emote https://cdn.7tv.app/emote/37226/1x.webp] \" \" [emoji 1f914.png]"],
  ["plain text, no emoji \u2019", "\"plain text, no emoji \u2019\""],
  ["\u0631\u0648\u062D \u0643\u0645\u0644\u0644\u0644", "\"\u0631\u0648\u062D \u0643\u0645\u0644\u0644\u0644\""]
];
cases.forEach(function (c) {
  var parts = render(c[0]);
  var got = "", buf = "";
  parts.forEach(function (p) { if (p.text != null) buf += p.text; else { if (buf) { got += (got ? " " : "") + JSON.stringify(buf); buf = ""; } got += (got ? " " : "") + "[" + p.img + " " + (p.img === "emoji" ? p.src.split("/").pop() : p.src) + "]"; } });
  if (buf) got += (got ? " " : "") + JSON.stringify(buf);
  check("render " + JSON.stringify(c[0]), got === c[1], got);
  check("no split surrogate pairs " + JSON.stringify(c[0]), !loneSurrogates(parts), "lone surrogate in text");
});

// image load failure puts the original emoji text back
var parts = render("\uD83E\uDD22");
var img = parts[0].node, par = img.parentNode;
img.onerror();
check("onerror restores text", par.childNodes.length === 1 && par.childNodes[0].nodeValue === "\uD83E\uDD22", JSON.stringify(par.childNodes.map(function (n) { return n.nodeValue; })));

// Twemoji files exist for the emoji seen in rayj chat
var ids = ["1f922", "1f914", "1f923", "1f602", "1f977-1f3fe", "1f453"];
var https = require("https");
var pending = ids.length;
ids.forEach(function (id) {
  https.request({ method: "HEAD", host: "cdn.jsdelivr.net", path: "/gh/jdecked/twemoji@15.1.0/assets/72x72/" + id + ".png" }, function (r) {
    check("twemoji " + id + " exists", r.statusCode === 200, "status " + r.statusCode);
    if (--pending === 0) done();
  }).on("error", function (e) { console.log("SKIP network check " + id + ": " + e.message); if (--pending === 0) done(); }).end();
});
function done() { console.log(fails ? fails + " FAILED" : "all passed"); process.exit(fails ? 1 : 0); }
