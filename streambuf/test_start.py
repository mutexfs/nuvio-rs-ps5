"""Opening a film the way the player does: start, end, start again, resume. 40 ms per answer (Docker, see test_update.sh)."""
import http.server, random, socketserver, subprocess, threading, time, urllib.parse, urllib.request

RTT, RATE = 0.040, 12e6
FILM = random.Random(7).randbytes(120_000_000)
CONNS, REQS = 0, []


class Web(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    wbufsize = 0

    def log_message(self, *a): pass

    def setup(self):
        global CONNS
        CONNS += 1
        time.sleep(RTT * 3)
        super().setup()

    def do_HEAD(self):
        time.sleep(RTT)
        self.send_response(200); self.send_header("Content-Length", str(len(FILM))); self.send_header("Accept-Ranges", "bytes"); self.end_headers()

    def do_GET(self):
        time.sleep(RTT)
        a, b = self.headers["Range"].split("=")[1].split("-")
        a, b = int(a), min(int(b or len(FILM)), len(FILM) - 1)
        REQS.append((a, b))
        self.send_response(206); self.send_header("Content-Range", "bytes %d-%d/%d" % (a, b, len(FILM))); self.send_header("Content-Length", str(b - a + 1)); self.end_headers()
        t = time.time()
        try:
            for k in range(a, b + 1, 65536):
                self.wfile.write(FILM[k:min(b + 1, k + 65536)]); t += 65536 / RATE; time.sleep(max(0, t - time.time()))
        except OSError:
            self.close_connection = True


class Server(socketserver.ThreadingTCPServer):
    allow_reuse_address = True; daemon_threads = True


threading.Thread(target=Server(("127.0.0.1", 9601), Web).serve_forever, daemon=True).start()
subprocess.run(["pkill", "sb"]); time.sleep(0.5)
p = subprocess.Popen(["/tmp/sb"], stdout=open("/tmp/sb.out", "w"), stderr=subprocess.STDOUT); time.sleep(1.5)
bad = 0
for lap in range(3):
    url = "http://127.0.0.1:8787/proxy?url=" + urllib.parse.quote("http://127.0.0.1:9601/film%d.mkv" % lap, safe="") + "&conns=8"
    t0 = time.time(); at = []
    for a, n in ((0, 300_000), (len(FILM) - 1_500_000, 1_500_000), (262_144, 2_000_000), (70_000_001, 1_000_000), (70_000_001 + 9_000_000, 500_000)):
        r = urllib.request.urlopen(urllib.request.Request(url, headers={"Range": "bytes=%d-" % a}), timeout=30)
        got = r.read(n); bad += got != FILM[a:a + n]; r.close(); at.append(time.time() - t0)
    print("start %.2f, end %.2f, start again %.2f, resume %.2f, jump %.2f s" % tuple(at), "connections", CONNS, flush=True)

# Looks at other places while a film is read at 4 MB/s, of a line that gives 12 per connection.
def watch(url, looks):
    """Longest wait of the reader, and the times of the looks."""
    gaps, times, stop = [], [], []
    def look(k):
        rnd = random.Random(k)
        while not stop:
            a = rnd.randrange(0, len(FILM) - 2_100_000) // 262144 * 262144; t = time.time()
            got = urllib.request.urlopen(urllib.request.Request(url + "&peek=1", headers={"Range": "bytes=%d-%d" % (a, a + 2097151)}), timeout=30).read()
            assert got == FILM[a:a + 2097152], "wrong bytes in a look"
            times.append(time.time() - t); time.sleep(0.1)
    r = urllib.request.urlopen(urllib.request.Request(url, headers={"Range": "bytes=20000000-"}), timeout=30)
    pos = 20_000_000; r.read(8_000_000); pos += 8_000_000
    th = threading.Thread(target=look, args=(5,), daemon=True)
    if looks: th.start()
    due = time.time()
    while pos < 60_000_000:
        t = time.time(); got = r.read(400_000); gaps.append(time.time() - t)
        assert got == FILM[pos:pos + 400_000], "wrong bytes for the film"
        pos += 400_000; due += 0.1; time.sleep(max(0, due - time.time()))
    stop.append(1); r.close()
    if looks: th.join()
    return max(gaps), times
link = lambda n: "http://127.0.0.1:8787/proxy?url=" + urllib.parse.quote("http://127.0.0.1:9601/look%d.mkv" % n, safe="") + "&conns=8"
quiet, _ = watch(link(1), False)
before = len(REQS); busy, times = watch(link(2), True)
print("film alone: longest wait %.0f ms | with %d looks: %.0f ms, a look takes %.0f ms" % (quiet * 1000, len(times), busy * 1000, sorted(times)[len(times) // 2] * 1000))
assert busy < 0.35 and len(times) > 10, "the film waited for a look"
# Too much is cut short, nobody listening is no harm, and what is there already is not asked for again.
r = urllib.request.urlopen(urllib.request.Request(link(2) + "&peek=1", headers={"Range": "bytes=0-"})); assert len(r.read()) == 4 << 20
for _ in range(5): urllib.request.urlopen(urllib.request.Request(link(2) + "&peek=1", headers={"Range": "bytes=70000000-73000000"})).close()
time.sleep(1); n = len(REQS)
urllib.request.urlopen(urllib.request.Request(link(2) + "&peek=1", headers={"Range": "bytes=59000000-59400000"})).read(); assert len(REQS) == n
print("PASS looking at other places")
# What the player shows: the speed of the line, and what is ready in front of the reader.
import json
ask = lambda: json.load(urllib.request.urlopen("http://127.0.0.1:8787/ahead", timeout=5))
a = ask(); r = urllib.request.urlopen(urllib.request.Request(link(3), headers={"Range": "bytes=20000000-"})); r.read(24_000_000); time.sleep(4)
b = ask(); print("ready %.0f MB, downloaded %.0f MB" % (b["ahead"] / 1e6, (b["down"] - a["down"]) / 1e6))
assert 16e6 < b["ahead"] < 51e6 and b["down"] - a["down"] > 24e6 + b["ahead"]; r.close()
r = urllib.request.urlopen(urllib.request.Request(link(3), headers={"Range": "bytes=118000000-"})); r.read(); r.close(); assert ask()["ahead"] < 4e6
print("PASS what is ready")
p.terminate(); time.sleep(1)
out = open("/tmp/sb.out").read()
print("PASS" if not bad else "FAIL %d" % bad, "opening like the player | memory:", "clean" if "ERROR" not in out and "runtime error" not in out else out[-1500:])
