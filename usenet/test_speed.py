"""Times playing from a make-believe Usenet server with real-life delays (Docker, see test_speed.sh).
40 ms for every answer, 6 MB/s per connection, pieces of 750 KB."""
import json, os, random, socket, socketserver, subprocess, sys, threading, time, urllib.request, zlib

RTT, RATE, SEG, CONNS = 0.040, 6e6, 750_000, 10
random.seed(1)
raw = random.randbytes(SEG)
film_segs = 160
TAB = bytes((i + 42) & 255 for i in range(256))


def article(i):
    d = b"\x1a\x45\xdf\xa3" + raw[4:] if i == 0 else raw[:-4] + i.to_bytes(4, "big")
    e = d.translate(TAB)
    out = [e[k:k + 128].replace(b"=", b"=}").replace(b"\0", b"=@").replace(b"\n", b"=J").replace(b"\r", b"=M").replace(b".", b"=n") for k in range(0, SEG, 128)]
    return d, b"222 body\r\n=ybegin part=%d total=%d line=128 size=%d name=x\r\n=ypart begin=%d end=%d\r\n" % (i + 1, film_segs, SEG * film_segs, i * SEG + 1, (i + 1) * SEG) + b"\r\n".join(out) + b"\r\n=yend size=%d part=%d pcrc32=%08x\r\n.\r\n" % (SEG, i + 1, zlib.crc32(d))


data = [article(i) for i in range(film_segs)]
asked, logins, quits = 0, 0, 0


class News(socketserver.BaseRequestHandler):
    def handle(self):
        global asked, logins, quits
        s = self.request
        s.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        time.sleep(RTT * 3)  # connecting and TLS
        s.sendall(b"200 hi\r\n")
        f = s.makefile("rb")
        free = 0
        q, cv = [], threading.Condition()

        def lines():
            for l in f:
                with cv: q.append((time.time() + RTT, l)); cv.notify()
            with cv: q.append((0, None)); cv.notify()
        threading.Thread(target=lines, daemon=True).start()
        try:
            while True:
                with cv:
                    while not q: cv.wait()
                    at, l = q.pop(0)
                if l is None: return
                time.sleep(max(0, at - time.time()))
                w = l.decode("latin1").strip().upper()
                if w.startswith("AUTHINFO USER"): s.sendall(b"381 more\r\n")
                elif w.startswith("AUTHINFO"): logins += 1; s.sendall(b"281 ok\r\n")
                elif w == "DATE": s.sendall(b"111 20260101000000\r\n")
                elif w == "QUIT": quits += 1; s.sendall(b"205 bye\r\n"); return
                elif w.startswith("BODY"):
                    asked += 1
                    b = data[int(l.split(b"<")[1].split(b"@")[0])][1]
                    t = time.time()
                    for k in range(0, len(b), 32768):
                        s.sendall(b[k:k + 32768])
                        t += 32768 / RATE
                        time.sleep(max(0, t - time.time()))
        except OSError:
            pass


class Server(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True


threading.Thread(target=Server(("127.0.0.1", 1119), News).serve_forever, daemon=True).start()
os.makedirs("/data/usenet", exist_ok=True)
json.dump({"host": "127.0.0.1", "port": 1119, "tls": False, "user": "a", "pass": "b", "conns": CONNS}, open("/data/usenet/config.json", "w"))
helper = subprocess.Popen(["/tmp/un"], stdout=open("/tmp/un.out", "w"), stderr=subprocess.STDOUT)
time.sleep(1.5)
B = "http://127.0.0.1:8788"
nzb = ('<nzb><file subject="&quot;film.mkv&quot; yEnc (1/9)"><segments>' + "".join('<segment bytes="%d" number="%d">%d@t</segment>' % (int(SEG * 1.03), i + 1, i) for i in range(film_segs)) + "</segments></file></nzb>").encode()
whole = b"".join(d for d, _ in data)


def read(url, at, marks):
    t0 = time.time(); out = []; got = 0
    r = urllib.request.urlopen(urllib.request.Request(url, headers={"Range": "bytes=%d-" % at}), timeout=60)
    for m in marks:
        want = max(1, int(m * 1e6)); buf = r.read(want - got); got += len(buf); out.append(time.time() - t0)
        assert buf == whole[at + got - len(buf):at + got], "wrong bytes"
    return r, out


def warm():
    try: urllib.request.urlopen(B + "/warm", timeout=5).read()
    except Exception: pass


rows = {}
for lap in range(3):
    warm(); time.sleep(2)
    t0 = time.time()
    url = json.load(urllib.request.urlopen(urllib.request.Request(B + "/nzb", nzb, method="POST")))["stream_url"]
    r, a = read(url, 0, (0, 0.3, 2, 20))
    r.close()
    r, b = read(url, 60_300_000, (0, 0.3, 2, 20))
    r.close()
    r, c = read(url, 100_000_000, (0, 2)); r.close()
    r, d = read(url, 30_000_000, (0, 2)); r.close()
    rows[lap] = (a, b, c, d)
    print("%s play: first %.2f, 0.3 MB %.2f, 2 MB %.2f, 20 MB %.2f s | jump: %.2f, %.2f, %.2f, %.2f s | next jumps to 2 MB: %.2f, %.2f s" % (("first start," if lap == 0 else "again,      "), *a, *b, c[1], d[1]), flush=True)

# What the player shows: the speed of the line, and what is ready in front of the reader.
ask = lambda: json.load(urllib.request.urlopen(B + "/ahead", timeout=5))
a = ask(); url2 = json.load(urllib.request.urlopen(urllib.request.Request(B + "/nzb", nzb.replace(b"film.mkv", b"other.mkv"), method="POST")))["stream_url"]
r, _ = read(url2, 0, (20,)); time.sleep(3); b = ask(); r.close()
print("ready %.0f MB, downloaded %.0f MB" % (b["ahead"] / 1e6, (b["down"] - a["down"]) / 1e6), flush=True)
assert 5e6 < b["ahead"] < 40e6 and b["down"] - a["down"] > 5e6
print("PASS what is ready", flush=True)

# Looks at other places while the film is read at 6 MB/s.
def watch(at, looks):
    gaps, times, stop = [], [], []
    def look():
        rnd = random.Random(3)
        while not stop:
            a = rnd.randrange(0, len(whole) - 2_100_000) // 262144 * 262144; t = time.time()
            got = urllib.request.urlopen(urllib.request.Request(url + "?peek=1", headers={"Range": "bytes=%d-%d" % (a, a + 2097151)}), timeout=60).read()
            assert got == whole[a:a + 2097152], "wrong bytes in a look"
            times.append(time.time() - t); time.sleep(0.1)
    r = urllib.request.urlopen(urllib.request.Request(url, headers={"Range": "bytes=%d-" % at}), timeout=60)
    r.read(9_000_000); pos = at + 9_000_000
    th = threading.Thread(target=look, daemon=True)
    if looks: th.start()
    due = time.time(); end = pos + 36_000_000
    while pos < end:
        t = time.time(); got = r.read(600_000); gaps.append(time.time() - t)
        assert got == whole[pos:pos + 600_000], "wrong bytes for the film"
        pos += 600_000; due += 0.1; time.sleep(max(0, due - time.time()))
    stop.append(1); r.close()
    if looks: th.join()
    return max(gaps), times
def fresh(k):  # nothing of it is in memory yet
    return json.load(urllib.request.urlopen(urllib.request.Request(B + "/nzb", nzb.replace(b"film.mkv", b"film%d.mkv" % k), method="POST")))["stream_url"]
url = fresh(1); quiet, _ = watch(60_000_000, False)
url = fresh(2); was = asked; busy, times = watch(60_000_000, True); cold = [t for t in times if t > 0.03]; assert len(cold) > 5, "the looks came from memory"
print("film alone: longest wait %.0f ms | with %d looks: %.0f ms, %d of them not in memory, those take %.0f ms" % (quiet * 1000, len(times), busy * 1000, len(cold), sorted(cold)[len(cold) // 2] * 1000), flush=True)
assert busy < 0.35 and len(times) > 5, "the film waited for a look"
print("PASS looking at other places")
print("pieces asked:", asked, "logins:", logins)
if len(sys.argv) > 1:
    before = quits; time.sleep(float(sys.argv[1])); print("logged out by itself:", quits - before)
helper.terminate()
