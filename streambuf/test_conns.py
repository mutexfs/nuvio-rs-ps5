"""Film and looks together keep to the number of connections (Docker, see test_update.sh)."""
import http.server, socketserver, subprocess, threading, time, urllib.parse, urllib.request, urllib.error
SIZE = 400_000_000
LOCK, NOW, MOST, SLOW = threading.Lock(), [0], [0], [0.0]
BESIDE = []


class Web(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, *a): pass
    def do_HEAD(self): self.do_GET()
    def do_GET(self):
        r = self.headers.get("Range")
        a, b = (r.split("=")[1].split("-") if r else ("0", ""))
        a, b = int(a), min(int(b or SIZE - 1), SIZE - 1)
        self.send_response(206 if r else 200); self.send_header("Accept-Ranges", "bytes")
        if r: self.send_header("Content-Range", f"bytes {a}-{b}/{SIZE}")
        self.send_header("Content-Length", str(b - a + 1)); self.end_headers()
        if self.command == "HEAD": return
        if a == 300_000_000: BESIDE.append(NOW[0])
        with LOCK: NOW[0] += 1; MOST[0] = max(MOST[0], NOW[0])
        try:
            left = b - a + 1
            while left > 0:
                n = min(left, 262144); self.wfile.write(b"x" * n); left -= n; time.sleep(SLOW[0])
        except OSError: self.close_connection = True
        finally:
            with LOCK: NOW[0] -= 1


class S(socketserver.ThreadingTCPServer): allow_reuse_address = True; daemon_threads = True


threading.Thread(target=S(("127.0.0.1", 9655), Web).serve_forever, daemon=True).start()
subprocess.run(["pkill", "sb"]); time.sleep(0.5)
p = subprocess.Popen(["/tmp/sb"], stdout=open("/tmp/sb.out", "w"), stderr=subprocess.STDOUT); time.sleep(1.5)


def look(n, conns, at, kind):
    u = "http://127.0.0.1:8787/proxy?url=" + urllib.parse.quote(f"http://127.0.0.1:9655/{n}.mkv", safe="") + f"&conns={conns}&peek={kind}"
    try: return len(urllib.request.urlopen(urllib.request.Request(u, headers={"Range": f"bytes={at}-{at + 786431}"}), timeout=30).read())
    except urllib.error.HTTPError as e: return -e.code


for conns in (1, 2, 6):
    MOST[0], SLOW[0] = 0, 0.004
    u = "http://127.0.0.1:8787/proxy?url=" + urllib.parse.quote(f"http://127.0.0.1:9655/f{conns}.mkv", safe="") + f"&conns={conns}"
    film = urllib.request.urlopen(urllib.request.Request(u, headers={"Range": "bytes=0-"})); film.read(3_000_000)
    busy = look(f"f{conns}", conns, 300_000_000, 2)
    got = []
    ts = [threading.Thread(target=lambda i=i: got.append(look(f"f{conns}", conns, 200_000_000 + i * 5_000_000, 1))) for i in range(3)]
    [t.start() for t in ts]; [t.join() for t in ts]
    # The film stands still: when it has everything ahead, the collecting gets its turn.
    SLOW[0] = 0; t0 = time.time(); idle = -503
    while idle == -503 and time.time() - t0 < 20: idle = look(f"f{conns}", conns, 300_000_000, 2)
    film.close()
    assert busy in (-503, 786432) and idle == 786432, (conns, busy, idle)
    assert BESIDE and max(BESIDE) == 0, ("collecting while the film downloads", BESIDE)
    assert all(g in (786432,) for g in got) or conns == 1, (conns, got)
    assert MOST[0] <= conns, ("connections", MOST[0], "of", conns)
    print("PASS most at once", MOST[0], "of", conns, "| looks", got)
assert p.poll() is None
print("PASS connections")