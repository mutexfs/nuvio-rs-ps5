"""Plays scrambled posts from a make-believe Usenet server (runs in Docker, see test_hidden.sh)."""
import hashlib
import http.server
import json
import os
import random
import socketserver
import struct
import subprocess
import threading
import time
import urllib.error
import urllib.request
import zlib

random.seed(5)
ART = {}
GO = threading.Event() # cleared: the news server keeps everybody waiting
GO.set()


def vint(n):
    out = b""
    while True:
        out += bytes([(n & 127) | (128 if n > 127 else 0)])
        n >>= 7
        if not n:
            return out


def head(body):
    h = vint(len(body)) + body
    return struct.pack("<I", zlib.crc32(h)) + h


def rar5(data, size, enc=False):
    parts = [data[i:i + size] for i in range(0, len(data), size)]
    out = []
    for i, p in enumerate(parts):
        flags = 2 | (8 if i else 0) | (16 if i + 1 < len(parts) else 0)
        name = b"film.mkv"
        extra = b""
        if enc:
            extra = vint(3) + vint(1) + b"\0\0"
            flags |= 1
        body = vint(2) + vint(flags) + (vint(len(extra)) if enc else b"") + vint(len(p)) + vint(0) + vint(len(data)) + vint(32) + vint(0) + vint(0) + vint(len(name)) + name + extra
        main = vint(1) + vint(0) + (vint(1) if not i else vint(3) + vint(i))
        out.append(b"Rar!\x1a\x07\x01\0" + head(main) + head(body) + p + head(vint(5) + vint(0) + vint(0)))
    return out


def rar4(data, size):
    parts = [data[i:i + size] for i in range(0, len(data), size)]
    out = []
    for i, p in enumerate(parts):
        name = b"film.mkv"
        fl = 0x8000 | (1 if i else 0) | (2 if i + 1 < len(parts) else 0)
        h = struct.pack("<BHHIIBIIBBHI", 0x74, fl, 32 + len(name), len(p), len(data), 0, 0, 0, 20, 0x30, len(name), 0) + name
        out.append(b"Rar!\x1a\x07\0" + b"\0\0" + struct.pack("<BHH", 0x73, 1, 13) + b"\0" * 6 + b"\0\0" + h + p)
    return out


def post(files, seg=20000, edit=None):
    x = "<nzb>"
    for name, data in files:
        x += '<file subject="&quot;%s&quot; yEnc (1/9)"><segments>' % name
        n = -(-len(data) // seg)
        lines = []
        for i in range(n):
            d = data[i * seg:(i + 1) * seg]
            mid = "%032x@t" % random.getrandbits(128)
            e = b""
            for k in range(0, len(d), 128):
                for c in d[k:k + 128]:
                    c = (c + 42) & 255
                    e += bytes([61, (c + 64) & 255]) if c in (0, 10, 13, 61, 46) else bytes([c])
                e += b"\r\n"
            ART[mid] = b"=ybegin part=%d total=%d line=128 size=%d name=x\r\n=ypart begin=%d end=%d\r\n" % (i + 1, n, len(data), i * seg + 1, i * seg + len(d)) + e + b"=yend size=%d part=%d pcrc32=%08x\r\n" % (len(d), i + 1, zlib.crc32(d))
            lines.append('<segment bytes="%d" number="%d">%s</segment>' % (len(d), i + 1, mid))
        x += "".join(edit(name, lines) if edit else lines) + "</segments></file>"
    return (x + "</nzb>").encode()


TRIM = None
LOGINS = 99   # how many the server allows at once
HANG_UP = 0   # drops the connection after so many pieces
ON = 0


class News(socketserver.StreamRequestHandler):
    def handle(self):
        global ON
        if ON >= LOGINS:
            return self.wfile.write(b"502 too many connections\r\n")
        ON += 1
        try:
            self.serve()
        except OSError:
            pass
        finally:
            ON -= 1

    def serve(self):
        served = 0
        self.wfile.write(b"200 hi\r\n")
        for line in self.rfile:
            w = line.decode("latin1").strip()
            if w.upper().startswith("AUTHINFO USER"):
                self.wfile.write(b"381 more\r\n")
            elif w.upper().startswith("AUTHINFO"):
                self.wfile.write(b"281 ok\r\n")
            elif w.upper().startswith(("BODY", "ARTICLE")):
                GO.wait(30)
                served += 1
                if HANG_UP and served > HANG_UP:
                    return
                b = ART.get(w.split("<")[-1].rstrip(">"))
                if TRIM is not None and b and b not in TRIM:  # cut short the first time, without a checksum
                    TRIM.add(b)
                    b = b"\r\n".join(b.split(b"\r\n")[:-12]) + b"\r\n=yend size=20000 part=1\r\n"
                self.wfile.write(b"430 no\r\n" if b is None else b"222 body\r\n" + b + b".\r\n")
            elif w.upper() == "QUIT":
                return
            else:
                self.wfile.write(b"200 ok\r\n")


class Server(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True


threading.Thread(target=Server(("127.0.0.1", 1119), News).serve_forever, daemon=True).start()
os.makedirs("/data/usenet", exist_ok=True)
json.dump({"host": "127.0.0.1", "port": 1119, "tls": False, "user": "a", "pass": "b", "conns": 6, "indexers": [{"name": n, "url": "http://127.0.0.1:1120/%s/api" % n, "api_key": "k"} for n in ("one", "two", "three")]}, open("/data/usenet/config.json", "w"))
helper = subprocess.Popen(["/tmp/un"], stdout=open("/tmp/un.out", "w"), stderr=subprocess.STDOUT)
time.sleep(2)
B = "http://127.0.0.1:8788"


LIST, LISTS = b"", 0


class Index(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass

    def do_GET(self):
        global LISTS
        if self.path.endswith(".nzb"):
            LISTS += 1
            b = LIST
            self.send_response(200); self.send_header("Content-Length", str(len(b))); self.end_headers(); self.wfile.write(b)
            return
        time.sleep(1)
        who = self.path.split("/")[1]
        b = ("<rss><channel>" + "".join('<item><title>%s %d</title><link>http://127.0.0.1:1120/%s%d.nzb</link><enclosure url="http://127.0.0.1:1120/%s%d.nzb" length="5000000000" type="application/x-nzb"/></item>' % (who, i, who, i, who, i) for i in range(3)) + "</channel></rss>").encode()
        self.send_response(200); self.send_header("Content-Length", str(len(b))); self.end_headers(); self.wfile.write(b)


threading.Thread(target=http.server.ThreadingHTTPServer(("127.0.0.1", 1120), Index).serve_forever, daemon=True).start()


def play(files, want, rng=None, edit=None):
    try:
        j = json.load(urllib.request.urlopen(urllib.request.Request(B + "/nzb", post(files, edit=edit), method="POST"), timeout=20))
        r = urllib.request.Request(j["stream_url"], headers={"Range": "bytes=%d-%d" % rng} if rng else {})
        got = urllib.request.urlopen(r, timeout=60).read()
        want = want[rng[0]:rng[1] + 1] if rng and want else want
        return "PLAYS" if got == want else "WRONG BYTES %d of %d" % (len(got), len(want or b""))
    except urllib.error.HTTPError as e:
        return e.read().decode()
    except Exception as e:
        return "NO ANSWER %s" % e


def search():
    t = time.time()
    j = json.load(urllib.request.urlopen(B + "/stream/movie/tt1234567.json", timeout=20))["streams"]
    return "%d results, %s" % (len(j), "together" if time.time() - t < 1.9 else "one after the other")


film = b"\x1a\x45\xdf\xa3" + random.randbytes(1500000)
rnd = lambda: "%032x" % random.getrandbits(128)
bad = 0


def check(what, result, want):
    global bad
    ok = want in result
    bad += not ok
    print("PASS" if ok else "FAIL", what, "->", result[:90], flush=True)


check("three slow indexers are asked", search(), "9 results, together")
r5 = [(rnd(), p) for p in rar5(film, 100000)]
par = [(rnd(), b"PAR2\0PKT" + random.randbytes(90000)) for _ in range(3)]
mix = r5 + par
random.shuffle(mix)
check("scrambled names and order, RAR5 + repair files", play(mix, film), "PLAYS")
check("the same, jumping into the middle", play(mix, film, (733333, 901234)), "PLAYS")
check("a part is missing", play([f for f in mix if f is not r5[4]], film), "missing")
check("scrambled RAR4 in posted order", play([(rnd(), p) for p in rar4(film, 100000)], film), "PLAYS")
check("unknown pieces (the Limitless case)", play([(rnd(), random.randbytes(100000)) for _ in range(12)], film), "packed")
check("scrambled, locked with a password", play([(rnd(), p) for p in rar5(film, 100000, True)], film), "packed")
check("normal names", play([("film.part%02d.rar" % (i + 1), p) for i, p in enumerate(rar5(film, 100000))], film), "PLAYS")
check("one plain file with extras", play([("film.mkv", film), ("a.nfo", b"x" * 500), ("b.par2", b"y" * 5000)], film), "PLAYS")
check("one plain file, scrambled name", play([(rnd(), film)] + par, film), "PLAYS")
# Sizes near 2^64: the first sends an unchecked parser back to the start, for ever.
# Neither is an archive then, so the file is served as it is.
loop = b"Rar!\x1a\x07\x01\0" + head(vint(3) + vint(2) + vint(2**64 - 17)) + b"\0" * 100
name = b"Rar!\x1a\x07\x01\0" + head(vint(2) + vint(2) + vint(9) + vint(0) * 5 + vint(2**64 - 1)) + b"\0" * 100
check("RAR5 with an absurd data size", play([("film.part01.rar", loop)], loop), "PLAYS")
check("RAR5 with an absurd name length", play([("film.part01.rar", name)], name), "PLAYS")
# What the list of pieces says: repeated ones do no harm, a gap is told before anything plays.
one = [("film.mkv", film), ("a.nfo", b"x" * 500)]
LIST = post(one)
def from_index(n):
    j = json.load(urllib.request.urlopen(B + "/stream/movie/tt1234567.json", timeout=20))["streams"]
    return "PLAYS" if urllib.request.urlopen(j[n]["url"], timeout=60).read() == film else "WRONG BYTES"
check("a source of an indexer", from_index(0), "PLAYS")
check("the same after a new search", from_index(0), "PLAYS")
check("  its list was downloaded once", str(LISTS), "1")
for i in range(40): open("/data/usenet/nzb/%016x.nzb" % i, "wb").write(b"x"); os.utime("/data/usenet/nzb/%016x.nzb" % i, (1000 + i, 1000 + i))
check("another one", from_index(1), "PLAYS")
check("  at most 30 lists are kept, the last ones", str((len(os.listdir("/data/usenet/nzb")), LISTS, from_index(0), LISTS)), "(30, 2, 'PLAYS', 2)")
only = lambda name, change: lambda n, l: change(l) if n == name else l
check("pieces listed twice and out of order", play(one, film, None, only("film.mkv", lambda l: l[40:] + l[:50] + l[7:9])), "PLAYS")
check("the same, jumping", play(one, film, (1200000, 1300000), only("film.mkv", lambda l: l[:3] + l)), "PLAYS")
check("a piece in the middle is not listed", play(one, film, None, only("film.mkv", lambda l: l[:30] + l[31:])), "missing")
check("the first piece is not listed", play(one, film, None, only("film.mkv", lambda l: l[1:])), "missing")
check("the last piece is not listed", play(one, film, None, only("film.mkv", lambda l: l[:-1])), "missing")
check("a gap in a file that is not needed", play(one + [("b.par2", b"y" * 90000)], film, None, only("b.par2", lambda l: l[2:])), "PLAYS")
cut = [("film.mkv.%03d" % (i + 1), film[i * 100000:(i + 1) * 100000]) for i in range(-(-len(film) // 100000))]
check(".001 set", play(cut, film), "PLAYS")
check(".001 set, a part is missing", play(cut[:4] + cut[5:], film), "missing")
check(".001 set, the first part is missing", play(cut[1:], film), "missing")
check(".001 set, a gap inside a part", play(cut, film, None, only("film.mkv.005", lambda l: l[:2] + l[3:])), "missing")
check(".001 set, a part cut short", play(cut, film, None, only("film.mkv.005", lambda l: l[:-1])), "missing")
check(".001 set, a part posted twice, once damaged", play(cut[:5] + [cut[4]] + cut[5:], film, None, (lambda seen: lambda n, l: l[1:] if n == "film.mkv.005" and not seen.append(1) and len(seen) == 1 else l)([])), "PLAYS")
named = [("film.part%02d.rar" % (i + 1), p) for i, p in enumerate(rar5(film, 100000))]
check("RAR set, a gap inside a part", play(named, film, None, only("film.part06.rar", lambda l: l[:2] + l[3:])), "missing")


def add(files):
    return json.load(urllib.request.urlopen(urllib.request.Request(B + "/nzb", post(files), method="POST"), timeout=20))["stream_url"]


def answer(url):
    try:
        return "PLAYS" if urllib.request.urlopen(url, timeout=60).read() == film else "WRONG BYTES"
    except urllib.error.HTTPError as e:
        return e.read().decode()
    except Exception as e:
        return "NO ANSWER %s" % e


# Many other sources are opened while videos are being read.
small = [("other.mkv", film[:30000])]
for what, files in (("plain file", one), ("RAR set", named), (".001 set", cut)):
    url = add(files)
    GO.clear()
    got = []
    ts = [threading.Thread(target=lambda: got.append(answer(url))) for _ in range(3)]
    [t.start() for t in ts]
    time.sleep(0.5)
    try:
        for _ in range(40):
            add(small)
    except OSError as e:
        got.append("NO ANSWER %s" % e)
    GO.set()
    [t.join() for t in ts]
    check("in use while 40 others are opened: " + what, "PLAYS" if got == ["PLAYS"] * 3 else str(got), "PLAYS")
    check("  and it can still be opened again", answer(url), "PLAYS")
# More videos in use at once than there are places.
GO.clear()
urls, got = [], []
ts = []
try:
    for _ in range(24):
        u = add(one); t = threading.Thread(target=lambda u=u: got.append(answer(u))); t.start(); ts.append(t); time.sleep(0.05)
except OSError as e:
    got.append("NO ANSWER %s" % e)
GO.set()
[t.join() for t in ts]
check("24 in use at once", "PLAYS" if got == ["PLAYS"] * 24 else str(sorted(set(got))), "PLAYS")
TRIM = set()
check("every piece arrives cut short the first time", play(one, film), "PLAYS")
TRIM = None


reload = lambda: urllib.request.urlopen(urllib.request.Request(B + "/reload", b"", method="POST"), timeout=20).read()
LOGINS = 0
reload(); time.sleep(0.5)
LOGINS = 2
check("the server allows two logins of six", play(one, film), "PLAYS")
check("the same, a scrambled set", play(mix, film), "PLAYS")
LOGINS = 99
HANG_UP = 7
check("the server hangs up after every seven pieces", play(one, film), "PLAYS")
check("the same, a scrambled set", play(mix, film), "PLAYS")
HANG_UP = 0
def stress():
    a = random.randrange(0, len(film) - 1); b = min(len(film) - 1, a + random.randrange(1, 400000))
    try:
        r = urllib.request.urlopen(urllib.request.Request(jump, headers={"Range": "bytes=%d-%d" % (a, b)}), timeout=60)
        if random.random() < 0.5: r.read(random.randrange(1, 50000)); r.close(); return
        said.append(r.read() == film[a:b + 1])
    except Exception as e:
        said.append(str(e))
for what, files in (("plain file", one), ("scrambled set", mix)):
    jump, said = add(files), []
    for _ in range(12):
        ts = [threading.Thread(target=stress) for _ in range(12)]; [t.start() for t in ts]; [t.join() for t in ts]
    check("144 wild jumps, half of them given up: " + what, "PLAYS" if set(said) == {True} else str(set(said)), "PLAYS")
urllib.request.urlopen(B + "/warm", timeout=5).read()


def hurt(which, how):
    """Changes pieces of film.mkv on the server or in the list."""
    def edit(n, l):
        for i in which if n == "film.mkv" else ():
            l[i] = how(l[i])
        return l
    return edit


def gone(line):
    ART.pop(line.split(">")[1].split("<")[0])
    return line


def shorter(line):
    mid = line.split(">")[1].split("<")[0]
    d = film[600000:607000]
    ART[mid] = b"=ybegin part=31 total=76 line=128 size=%d name=x\r\n=ypart begin=600001 end=607000\r\n" % len(film) + b"".join(split_lines(d)) + b"=yend size=7000 part=31 pcrc32=%08x\r\n" % zlib.crc32(d)
    return line


def split_lines(d):
    for k in range(0, len(d), 128):
        yield b"".join(bytes([61, (c + 106) & 255]) if (c + 42) & 255 in (0, 10, 13, 61, 46) else bytes([(c + 42) & 255]) for c in d[k:k + 128]) + b"\r\n"


hole = lambda a, b: film[:a] + bytes(b - a) + film[b:]
check("a piece is gone: a blank, and it goes on", play(one, hole(600000, 620000), None, hurt([30], gone)), "PLAYS")
check("a piece was posted too short: the same", play(one, hole(607000, 620000), None, hurt([30], shorter)), "PLAYS")
check("jumping into the blank", play(one, hole(607000, 620000), (610000, 700000), hurt([30], shorter)), "PLAYS")
check("too many are gone", play(one, film, None, hurt(range(30, 45), gone)), "NO ANSWER")
small_one = lambda n, l: l[:30] + ['<segment bytes="7000" number="31">nothing@t</segment>'] + l[30:] if n == "film.mkv" else l
check("listed twice, the bad and smaller one first", play(one, film, None, small_one), "PLAYS")


# A comment in front of the file (RAR4 keeps it in a block with data behind its header).
def comment(p, size):
    return p[:20] + struct.pack("<HBHHI", 0, 0x7A, 0x8000, 11 + 5, size) + b"\0" * 5 + random.randbytes(size) + p[20:]


said = rar4(film, 100000)
check("RAR4 with a comment", play([("film.rar", comment(said[0], 700))] + [("film.r%02d" % i, p) for i, p in enumerate(said[1:])], film), "PLAYS")
bad4 = comment(said[0], 700)
bad4 = bad4[:27] + struct.pack("<I", 0xFFFFFFF0) + bad4[31:]
check("RAR4 with an absurd comment size", play([("film.rar", bad4)], bad4), "PLAYS")
helper.terminate()
out = open("/tmp/un.out").read()
print("memory checker:", "clean" if "ERROR" not in out and "runtime error" not in out else out[-1500:])
print("ALL GOOD" if not bad else "%d FAILED" % bad)
print("\n".join(l for l in open("/data/usenet/usenet.log").read().splitlines() if "set" in l)[-1500:])
