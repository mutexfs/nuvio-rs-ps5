"""Updates a make-believe app from a make-believe release server (runs in Docker, see test_update.sh)."""
import hashlib, http.server, io, json, os, random, shutil, socket, socketserver, subprocess, threading, time, urllib.request, zipfile

random.seed(3)
APP, UP = "/data/homebrew/PPSA98787", "/data/nuvio-rs/update"
SERVE, CUT = {}, {"after": None, "slow": 0}


class Web(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        pass

    def do_GET(self, body=True):
        d = SERVE.get(self.path)
        if d is None:
            self.send_response(404); self.send_header("Content-Length", "0"); self.end_headers(); return
        a, b = 0, len(d) - 1
        r = self.headers.get("Range")
        if r:
            x, y = r.split("=")[1].split("-"); a = int(x); b = min(int(y or b), b)
        self.send_response(206 if r else 200)
        self.send_header("Accept-Ranges", "bytes")
        self.send_header("Content-Length", str(b - a + 1))
        if r:
            self.send_header("Content-Range", "bytes %d-%d/%d" % (a, b, len(d)))
        self.end_headers()
        if not body:
            return
        part = d[a:b + 1]
        if CUT["slow"]:
            time.sleep(CUT["slow"])
        if CUT["after"] and len(part) > CUT["after"] and random.random() < 0.5:
            self.wfile.write(part[:CUT["after"]]); self.wfile.flush(); self.connection.close(); return
        self.wfile.write(part)

    def do_HEAD(self):
        self.do_GET(False)


class Srv(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    allow_reuse_address = True

    def handle_error(self, *a):
        pass


threading.Thread(target=Srv(("127.0.0.1", 9500), Web).serve_forever, daemon=True).start()


def files(tag, big=5_000_000):
    rnd = random.Random(tag)
    text = (("%s line of text, " % tag) * 40000).encode()
    return {"eboot.bin": rnd.randbytes(big) + tag.encode(), "sce_module/libc.prx": b"same in both" * 999, "sce_sys/param.json": b'{"v":"%s"}' % tag.encode(),
            "assets/ps5-streambuf.elf": text, "assets/ps5-usenet.elf": bytes(300000) + tag.encode(), "assets/cacert.pem": b"", "sce_sys/icon0.png": rnd.randbytes(70000)}


def zipped(f, prefix="PPSA98787/", extra=(), method=zipfile.ZIP_DEFLATED):
    b = io.BytesIO()
    with zipfile.ZipFile(b, "w", method) as z:
        for i, (n, d) in enumerate(f.items()):
            z.writestr(zipfile.ZipInfo(prefix + n), d, zipfile.ZIP_STORED if i == 3 and method else method)
        z.writestr("SETUP.txt", "not part of the app")
        for n, d in extra:
            z.writestr(n, d)
    return b.getvalue()


def sign(v, z, key="good", size=None, sha=None):
    t = "nuvio-rs-update 1\nversion %s\nsize %d\nsha256 %s\n" % (v, size or len(z), sha or hashlib.sha256(z).hexdigest())
    s = subprocess.run(["openssl", "dgst", "-sha256", "-sign", "/tmp/k/%s.pem" % key], input=t.encode(), capture_output=True, check=True).stdout
    return (t + "sig %s\n" % s.hex()).encode()


def offer(v, z, sig):
    SERVE.clear()
    p = "/v%s/Nuvio-RS-PS5-v%s.zip" % (v, v)
    SERVE[p] = z
    if sig is not None:
        SERVE[p + ".sig"] = sig


def install(f):
    shutil.rmtree("/data/homebrew", ignore_errors=True)
    for n, d in f.items():
        os.makedirs(os.path.dirname(APP + "/" + n), exist_ok=True)
        open(APP + "/" + n, "wb").write(d)
    open("/data/mount.lnk", "w").write(APP)


def on_disk():
    out = {}
    for r, _, fs in os.walk(APP):
        for n in fs:
            p = os.path.join(r, n); out[os.path.relpath(p, APP)] = open(p, "rb").read()
    return out


def status():
    return json.load(urllib.request.urlopen("http://127.0.0.1:8787/update", timeout=5))


def press(v, cur="0.14.7"):
    s = socket.create_connection(("127.0.0.1", 8787))
    s.sendall(("POST /update?version=%s&current=%s HTTP/1.1\r\nHost: 127.0.0.1:8787\r\nContent-Length: 0\r\n\r\n" % (v, cur)).encode())
    return s, s.recv(4096)


def until(*states, t=60):
    end = time.time() + t
    while time.time() < end:
        s = status()
        if s["state"] in states:
            return s
        time.sleep(0.05)
    raise SystemExit("FAIL: still %r, wanted %r" % (s, states))


os.makedirs("/data/nuvio-rs", exist_ok=True)
helper = subprocess.Popen(["/tmp/sb"], stderr=open("/tmp/asan.txt", "w"))
for _ in range(100):
    try:
        status(); break
    except OSError:
        time.sleep(0.1)

OLD, NEW = files("old"), files("new")
good = zipped(NEW)

# 1. A good update: nothing changes while the app is open.
install(OLD); offer("0.14.8", good, sign("0.14.8", good))
s, _ = press("0.14.8"); until("ready"); time.sleep(1)
assert on_disk() == OLD
s.close(); until("done")
assert on_disk() == NEW and not os.path.exists(UP + "/new")
assert open(UP + "/old/eboot.bin", "rb").read() == OLD["eboot.bin"] and not os.path.exists(UP + "/old/sce_module/libc.prx")
print("PASS good update, old version kept, unchanged files left alone")

# 2. The connection breaks again and again.
install(OLD); CUT["after"] = 300000
s, _ = press("0.14.8"); until("ready"); s.close(); until("done"); CUT["after"] = None
assert on_disk() == NEW
print("PASS broken connections")


def refused(name, want, v="0.14.8"):
    install(OLD)
    s, a = press(v); st = until("failed"); s.close()
    assert st["error"] == want and on_disk() == OLD and not os.path.exists(UP + "/new"), (name, st)
    print("PASS refused:", name, "->", want)


bad = bytearray(good); bad[len(bad) // 2] ^= 1
offer("0.14.8", bytes(bad), sign("0.14.8", good)); refused("one changed bit", "signature")
offer("0.14.8", good, sign("0.14.8", good, "other")); refused("signed by somebody else", "signature")
offer("0.14.8", good, None); refused("no signature", "unsigned")
offer("0.14.8", good, sign("0.14.8", good).replace(b"version 0.14.8", b"version 0.14.9")); refused("changed text", "signature")
offer("0.14.9", good, sign("0.14.8", good)); refused("old release under a new number", "signature", "0.14.9")
offer("0.14.8", good, b"garbage\nsig 00\n"); refused("garbage signature", "signature")
offer("0.14.8", good, sign("0.14.8", good) + b"\0\0"); refused("signature with zeros", "signature")
offer("0.14.8", good[:-5000], sign("0.14.8", good)); refused("cut off", "signature")
for n in ("PPSA98787/../../evil", "PPSA98787//evil", "PPSA98787/.hidden", "PPSA98787/a/../b", "PPSA98787/a b"):
    z = zipped(NEW, extra=[(n, b"x")]); offer("0.14.8", z, sign("0.14.8", z)); refused("signed, but with the name " + n, "unpack")
z = zipped({k: v for k, v in NEW.items() if k != "eboot.bin"}); offer("0.14.8", z, sign("0.14.8", z)); refused("no program in it", "unpack")
z = zipped(NEW, "PPSA00000/"); offer("0.14.8", z, sign("0.14.8", z)); refused("another app", "unpack")
offer("0.14.8", good, sign("0.14.8", good)); open("/tmp/x", "w").close()
for v, cur in (("0.14.7", "0.14.7"), ("0.14.6", "0.14.7"), ("../x", "0.14.7"), ("0.14.8", ""), ("99999999.1.1", "0.14.7")):
    s, a = press(v, cur); assert b" 400 " in a, a; s.close()
print("PASS older, equal and strange versions refused")
for web in ("Origin: https://evil.example", "Host: evil.example"):
    s = socket.create_connection(("127.0.0.1", 8787)); s.sendall(("POST /update?version=0.14.8&current=0.14.7 HTTP/1.1\r\n%s\r\nContent-Length: 0\r\n\r\n" % web).encode())
    assert b" 403 " in s.recv(999); s.close()
print("PASS web pages cannot start it")

# 3. Installed somewhere else.
for link in ("/mnt/usb0/homebrew/PPSA98787", "/data/homebrew/PPSA00000", "/data/../mnt/PPSA98787", ""):
    install(OLD); open("/data/mount.lnk", "w").write(link)
    s, _ = press("0.14.8"); st = until("failed"); s.close(); assert st["error"] == "place", st
print("PASS unusual places are left alone")

# 4. The app is closed while it downloads.
install(OLD); CUT["slow"] = 0.4
s, _ = press("0.14.8"); time.sleep(0.6); s.close(); st = until("failed"); CUT["slow"] = 0
assert st["error"] == "download" and on_disk() == OLD
print("PASS closed too early")

# 5. One file cannot be replaced: everything goes back.
install(OLD); os.remove(APP + "/sce_sys/icon0.png"); os.makedirs(APP + "/sce_sys/icon0.png/x"); before = on_disk()
s, _ = press("0.14.8"); until("ready"); s.close(); st = until("failed")
assert st["error"] == "swap" and on_disk() == before, st
print("PASS half an update is undone")

# HDR or not is one bit in param.json. An update keeps "SDR only", and nothing else in the file changes.
def output(hdr):
    try:
        return json.load(urllib.request.urlopen(urllib.request.Request("http://127.0.0.1:8787/output?hdr=" + hdr, b"", method="POST"), timeout=5)).get("was")
    except urllib.error.HTTPError as e:
        return e.code
PARAM = b'{\n  "ageLevel": {"default": 0},\n  "attribute": 1644167168,\n  "attribute2": 0,\n  "attribute3": 524352,\n  "v": "%s"\n}\n'
SDR = PARAM.replace(b"1644167168", b"1107296256")
param = lambda: open(APP + "/sce_sys/param.json", "rb").read()
install(dict(OLD, **{"sce_sys/param.json": PARAM % b"old"}))
assert (output("1"), param()) == (True, PARAM % b"old")
assert (output("0"), param()) == (True, SDR % b"old") and (output("0"), param()) == (False, SDR % b"old")
assert (output("1"), param()) == (False, PARAM % b"old") and output("2") == 409 and output("") == 409
output("0")
hz = zipped(dict(NEW, **{"sce_sys/param.json": PARAM % b"new"})); offer("0.14.8", hz, sign("0.14.8", hz))
s, _ = press("0.14.8"); until("ready"); assert output("1") == 409 and param() == SDR % b"old"; s.close(); until("done"); assert param() == SDR % b"new"
output("1"); offer("0.14.8", hz, sign("0.14.8", hz)); s, _ = press("0.14.8"); until("ready"); s.close(); until("done"); assert param() == PARAM % b"new"
for odd in (b"", b"{}", b'{"attribute": "x"}', b'{"attribute2": 5}', b'{"attribute"', b'{"attribute":99999999999}', b"\0" * 50, b"x" * 70000):
    open(APP + "/sce_sys/param.json", "wb").write(odd); assert output("0") == 409 and param() == odd, odd[:20]
os.remove(APP + "/sce_sys/param.json"); assert output("0") == 409 and not os.path.exists(APP + "/sce_sys/param.json.new")
print("PASS HDR or SDR for the whole app")

# The app asks to be opened again: once, only after it closed, and after the update when there is one.
def again():
    s = socket.create_connection(("127.0.0.1", 8787)); s.sendall(b"POST /relaunch HTTP/1.1\r\nHost: 127.0.0.1:8787\r\nContent-Length: 0\r\n\r\n")
    assert b" 200 " in s.recv(999); return s
opened = lambda: open("/tmp/opened").read().count("open") if os.path.exists("/tmp/opened") else 0
def wait_open(n):
    end = time.time() + 15
    while opened() < n and time.time() < end: time.sleep(0.05)
    time.sleep(2.5); assert opened() == n, (opened(), n)
assert opened() == 0
r = again(); time.sleep(2.5); assert opened() == 0; r.close(); wait_open(1)
print("PASS restart without an update")
install(OLD); offer("0.14.8", good, sign("0.14.8", good))
s, _ = press("0.14.8"); until("ready"); r = again(); time.sleep(1); assert on_disk() == OLD and opened() == 1
s.close(); r.close(); seen = 0
while opened() < 2:
    seen += 1; assert seen < 600; time.sleep(0.02)
assert on_disk() == NEW; wait_open(2); assert status()["state"] == "idle"
print("PASS restart with an update: opened once, after every file is in place")
# Closed by hand and opened again at once: the old version asks, waits for the end, and closes.
install(OLD); s, _ = press("0.14.8"); until("ready"); s.close(); r = again(); until("done"); assert on_disk() == NEW; time.sleep(2.5); assert opened() == 2
r.close(); wait_open(3)
s, _ = press("0.14.8"); until("ready"); s.close(); until("done"); r = again(); r.close(); wait_open(4); assert status()["state"] == "idle"
print("PASS opened too early, and just after the end")
# It cannot be installed: the old version comes back, but not when it is open already.
def broken():
    install(OLD); os.remove(APP + "/sce_sys/icon0.png"); os.makedirs(APP + "/sce_sys/icon0.png/x")
broken(); s, _ = press("0.14.8"); until("ready"); r = again(); s.close(); r.close(); until("failed", "idle"); wait_open(5)
broken(); s, _ = press("0.14.8"); until("ready"); s.close(); r = again(); until("failed"); r.close(); wait_open(5)
# Two at once, and closing without asking.
r, r2 = again(), again(); r.close(); time.sleep(2.5); assert opened() == 5; r2.close(); wait_open(6)
install(OLD); s, _ = press("0.14.8"); until("ready"); s.close(); until("done"); wait_open(6)
s = socket.create_connection(("127.0.0.1", 8787)); s.sendall(b"POST /relaunch HTTP/1.1\r\nOrigin: https://evil.example\r\nContent-Length: 0\r\n\r\n"); assert b" 403 " in s.recv(999); s.close(); wait_open(6)
print("PASS restart after a failure, twice at once, and never unasked")
# What the console says: that it restarts, and only without a sign of the app to open it by hand.
said = lambda: open("/tmp/opened.said").read().splitlines()
time.sleep(2.5); a = len(said()); r = again(); time.sleep(1); assert len(said()) == a; r.close(); time.sleep(1); assert [l for l in said()[a:]] == ["Nuvio RS is restarting. It opens again by itself."], said()[a:]
wait_open(7); assert len(said()) == a + 2 and "Please open it yourself" in said()[-1], said()[a:]
a = len(said()); r = again(); r.close()
while opened() < 8: time.sleep(0.02)
status(); time.sleep(3); assert len(said()) == a + 1, said()[a:]
print("PASS messages of the console")

# 6. Two presses, then a new helper is started during the swap.
install(OLD); offer("0.14.8", good, sign("0.14.8", good))
s, _ = press("0.14.8"); s2, _ = press("0.14.8"); until("ready"); s.close(); time.sleep(1); assert status()["state"] == "ready"
s2.close(); until("install")
urllib.request.urlopen(urllib.request.Request("http://127.0.0.1:8787/shutdown", b"", method="POST"), timeout=5).read()
helper.wait(30); assert on_disk() == NEW
print("PASS a stop during the swap waits for it")

# 7. The real release, unpacked by the helper's own code, is checked by its CRCs and names.
err = open("/tmp/asan.txt").read()
assert "ERROR: AddressSanitizer" not in err and "runtime error" not in err, err[:3000]
print("PASS memory checker\nALL UPDATE TESTS PASSED")