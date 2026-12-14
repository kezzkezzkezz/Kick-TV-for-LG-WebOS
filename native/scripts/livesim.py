# Local "live" HLS simulator for headless tests: serves segs/*.ts as a sliding live window that advances
# one segment every SEG seconds from server start. No tokens, no network.
import http.server, os, sys, time, glob
SEG = 2.0
ROOT = sys.argv[2] if len(sys.argv) > 2 else os.path.dirname(os.path.abspath(__file__))
segs = sorted(glob.glob(os.path.join(ROOT, "segs", "s*.ts")))
START = int(os.environ.get("START_SEG", "5"))
T0 = time.time()
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def send(self, code, body, ctype):
        self.send_response(code); self.send_header("Content-Type", ctype); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
    def do_GET(self):
        time.sleep(float(os.environ.get("DELAY", "0")))  # mimic the TV's request latency
        p = self.path.split("?")[0]
        if p == "/master.m3u8":
            b = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=6000000,RESOLUTION=1920x1080,FRAME-RATE=60.000,VIDEO=\"1080p60\"\nmedia.m3u8\n"
            return self.send(200, b.encode(), "application/vnd.apple.mpegurl")
        if p == "/media.m3u8":
            edge = min(START + int((time.time() - T0) / SEG), len(segs) - 1)
            first = max(0, edge - 3)
            lines = ["#EXTM3U", "#EXT-X-VERSION:3", "#EXT-X-TARGETDURATION:2", "#EXT-X-MEDIA-SEQUENCE:%d" % first]
            for i in range(first, edge + 1):
                lines += ["#EXTINF:2.000,", "s%03d.ts" % i]
            if edge == len(segs) - 1 and os.environ.get("END") == "1": lines.append("#EXT-X-ENDLIST")
            return self.send(200, ("\n".join(lines) + "\n").encode(), "application/vnd.apple.mpegurl")
        f = os.path.join(ROOT, "segs", os.path.basename(p))
        if os.path.exists(f):
            return self.send(200, open(f, "rb").read(), "video/mp2t")
        self.send(404, b"no", "text/plain")
http.server.ThreadingHTTPServer((os.environ.get("BIND", "127.0.0.1"), int(sys.argv[1]) if len(sys.argv) > 1 else 8899), H).serve_forever()
