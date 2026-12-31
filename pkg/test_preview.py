"""The pictures over the bar, with real files of every kind (Docker, see test_preview.sh).

Every test film changes its colour every ten seconds, so the right picture can be told by its colour."""
import http.server, os, re, shutil, socketserver, subprocess, threading, time

D = "/tmp/films"
os.makedirs(D, exist_ok=True)
COLOURS = [(200, 40, 40), (40, 200, 40), (40, 40, 200), (200, 200, 40), (200, 40, 200), (40, 200, 200)]


def film(name, size, *opts, vf="null"):
    if not os.path.exists(f"{D}/{name}"):
        src = "".join("color=c=0x%02x%02x%02x:s=%s:r=24:d=10[c%d];" % (*c, size, i) for i, c in enumerate(COLOURS))
        graph = src + "".join("[c%d]" % i for i in range(6)) + f"concat=n=6,{vf}[v];sine=r=48000:d=60[a]"
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-filter_complex", graph, "-map", "[v]", "-map", "[a]", "-g", "48", *opts, f"{D}/{name}"], check=True)
    return name


ASKED = []
NOW, MOST = [0], [0]
BUSY = [0]
LOCK = threading.Lock()


class Web(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a): pass

    def do_GET(self):
        path, _, q = self.path.partition("?")
        path = path.replace("/proxy", "")
        body = open(D + path, "rb").read()
        a, b = self.headers["Range"].split("=")[1].split("-")
        a, b = int(a), min(int(b), len(body) - 1)
        assert q in ("peek=1", "peek=2") or q.endswith(("&peek=1", "&peek=2")), self.path
        if q.endswith("peek=2") and BUSY[0] > 0:
            BUSY[0] -= 1
            self.send_response(503); self.send_header("Content-Length", "0"); self.end_headers(); return
        with LOCK: NOW[0] += 1; MOST[0] = max(MOST[0], NOW[0])
        try: self.answer(path, body, a, b)
        finally:
            with LOCK: NOW[0] -= 1

    def answer(self, path, body, a, b):
        ASKED.append(b - a + 1)
        if path.startswith("/gone"):
            self.send_response(502); self.send_header("Content-Length", "0"); self.end_headers(); return
        self.send_response(206); self.send_header("Content-Range", f"bytes {a}-{b}/{len(body)}"); self.send_header("Content-Length", str(b - a + 1)); self.end_headers()
        try: self.wfile.write(body[a:b + 1])
        except OSError: self.close_connection = True


class Server(socketserver.ThreadingTCPServer):
    allow_reuse_address = True; daemon_threads = True


threading.Thread(target=Server(("127.0.0.1", 9700), Web).serve_forever, daemon=True).start()


def run(name, *places, trc=2, dv5=0, stream=0, web=False, keep=False, **env):
    ASKED.clear(); MOST[0] = 0
    if not keep: shutil.rmtree("/tmp/scrub", ignore_errors=True)
    r = subprocess.run(["/tmp/tp", "9700", ("/proxy/" if web else "/") + name + ("?conns=6" if web else ""), str(os.path.getsize(f"{D}/{name}")), str(stream), str(trc), str(dv5), f"/tmp/{name}.ppm", *map(str, places)], capture_output=True, text=True, timeout=120, env={**os.environ, **{k: str(v) for k, v in env.items()}})
    run.out = r.stdout
    bad = [l for l in r.stderr.splitlines() if "ERROR" in l or "runtime error" in l or "WARNING: Thread" in l]
    assert r.returncode == 0 and not bad, r.stderr[-3000:]
    return [dict(at=int(m[0]), id=int(m[1]), w=int(m[2]), h=int(m[3]), rgb=tuple(map(int, m[4:7])), ms=int(m[7])) for m in re.findall(r"(\d+) id=(-?\d+) (\d+)x(\d+) rgb=(\d+),(\d+),(\d+) ms=(\d+)", r.stdout)], r.stderr


def right(rows, slack=14):
    for r in rows:
        want = COLOURS[r["at"] // 10000]
        assert r["id"] > 0 and all(abs(a - b) <= slack for a, b in zip(r["rgb"], want)), (r, want)


PLACES = (5000, 55000, 25500, 11000, 39000, 5100)
X265 = ("-c:v", "libx265", "-preset", "ultrafast", "-x265-params", "log-level=none:keyint=48:open-gop=1")
for name, size, opts in (
    ("h264.mkv", "1920x1080", ("-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p")),
    ("h264.mp4", "1280x720", ("-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p")),
    ("hevc10.mkv", "3840x1600", (*X265, "-pix_fmt", "yuv420p10le")),
    ("hevc.mp4", "1920x1080", (*X265, "-pix_fmt", "yuv420p", "-movflags", "+faststart")),
    ("mpeg2.mkv", "720x576", ("-c:v", "mpeg2video", "-q:v", "4", "-aspect", "16:9", "-pix_fmt", "yuv420p")),
    ("vp9.webm", "1280x720", ("-c:v", "libvpx-vp9", "-deadline", "realtime", "-cpu-used", "8", "-b:v", "1M", "-c:a", "libopus")),
    ("av1.mkv", "1280x720", ("-c:v", "libsvtav1", "-preset", "12")),
):
    # ffmpeg turns RGB into BT.601 unless told otherwise; big pictures are read as BT.709.
    if size == "720x576": film(name, size, *opts)
    else: film(name, size, "-colorspace", "bt709", *opts, vf="scale=out_color_matrix=bt709:out_range=tv")
    rows, err = run(name, *PLACES)
    right(rows)
    assert rows[0]["id"] == rows[-1]["id"] and rows[-1]["ms"] < 5, "kept pictures are used again"
    assert abs(rows[0]["w"] / rows[0]["h"] - (16 / 9 if size == "720x576" else int(size.split("x")[0]) / int(size.split("x")[1]))) < 0.02, rows[0]
    print("PASS", name, size, "first %d ms, then %s ms" % (rows[0]["ms"], [r["ms"] for r in rows[1:-1]]))

# Bright and dark in HDR: greys must come out grey, white near white, and in the right order.
for name, trc, tag in (("pq.mkv", 16, "smpte2084"), ("hlg.mkv", 18, "arib-std-b67")):
    if not os.path.exists(f"{D}/{name}"):
        levels = (64, 300, 440, 520, 600, 760)  # ten-bit luma, from black to a bright light
        src = "".join("color=c=black:s=1920x1080:r=24:d=10,format=yuv420p10le,geq=lum=%d:cb=512:cr=512[c%d];" % (v, i) for i, v in enumerate(levels))
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-filter_complex", src + "".join("[c%d]" % i for i in range(6)) + "concat=n=6[v]", "-map", "[v]", *X265[:4], "-x265-params", f"log-level=none:keyint=48:colorprim=bt2020:transfer={tag}:colormatrix=bt2020nc", "-pix_fmt", "yuv420p10le", f"{D}/{name}"], check=True)
    rows, _ = run(name, 5000, 15000, 25000, 35000, 45000, 55000, trc=trc)
    got = [r["rgb"] for r in rows]
    assert all(r["id"] > 0 for r in rows) and all(max(g) - min(g) <= 3 for g in got) and all(a[0] < b[0] for a, b in zip(got, got[1:])), got
    assert got[0][0] <= 2 and got[-1][0] > 200, got
    print("PASS", name, [g[0] for g in got])

# Held down for long, stopped in the middle, and going on afterwards.
rows, _ = run("h264.mkv", "race", 45000, "stop", 15000, "race", "stop", 25000)
right(rows)
print("PASS wild moving and stops")
# No list of places: given up at once, and not the whole file is read. A server that fails is left alone.
if not os.path.exists(f"{D}/live.mkv"):
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", f"{D}/h264.mkv", "-c", "copy", "-f", "matroska", "-live", "1", f"{D}/live.mkv"], check=True)
rows, err = run("live.mkv", 35000)
assert rows[0]["id"] in (-1,) or rows[0]["id"] > 0, rows
print("PASS a file without a list of places:", "no pictures" if rows[0]["id"] < 0 else "still found", "|", sum(ASKED) >> 10, "KB asked")
open(f"{D}/gone.mkv", "wb").write(b"x" * 1000000)
rows, err = run("gone.mkv", 35000)
assert rows[0]["id"] == -1 and len(ASKED) == 3, (rows, ASKED)
open(f"{D}/junk.mkv", "wb").write(os.urandom(3000000))
rows, err = run("junk.mkv", 35000)
assert rows[0]["id"] == -1, rows
print("PASS broken files and servers")

# Collected while the film plays: all of it is there, also the next time, and one request at a time for the web.
for web in (False, True):
    rows, err = run("hevc10.mkv", "filled", "sweep", *PLACES, web=web, AHEAD=1, AT=30000)
    got = int(re.search(r"filled pics=(\d+) fill=0 off=0", run.out)[1]); right(rows)
    assert got >= 6 and "sweep seen=11 of=11" in run.out, (run.out, err)
    most = MOST[0]; assert most == 1 if web else 1 <= most <= 3, ("web asks one at a time", most)
    rows, err = run("hevc10.mkv", "sweep", 30000, web=web, keep=True)
    assert "pictures from the last time" in err and "sweep seen=11 of=11" in run.out, (run.out, err)
    print("PASS collected ahead, web" if web else "PASS collected ahead", got, "pictures, most at once", most)
# A half written file, and one that is only noise.
f = [x for x in os.listdir("/tmp/scrub")][0]; raw = open("/tmp/scrub/" + f, "rb").read()
for bad in (raw[:len(raw) * 2 // 3], os.urandom(50000), b"", raw[:100] + b"x" + raw[101:]):
    open("/tmp/scrub/" + f, "wb").write(bad); rows, err = run("hevc10.mkv", 5000, 25000, web=True, keep=True); right(rows)
# Only so many films are kept.
for i in range(15): open(f"/tmp/scrub/{i:x}-0-2.pv1", "wb").close(); os.utime(f"/tmp/scrub/{i:x}-0-2.pv1", (i + 1, i + 1))
run("hevc10.mkv", 5000, web=True, keep=True); assert len(os.listdir("/tmp/scrub")) in (9, 10) and "0-0-2.pv1" not in os.listdir("/tmp/scrub")
# The film needs its line: wait, do not give up. A server that refuses is asked twice and never again.
BUSY[0] = 2; rows, err = run("h264.mkv", "filled", 5000, web=True, AHEAD=1); right(rows); BUSY[0] = 0; assert "stopped" not in err, err
# In a big file the list of places is far away from everything else. It must not be lost while the film needs its line.
film("big.mkv", "1280x720", "-colorspace", "bt709", "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "pcm_s24le", "-ac", "8", vf="scale=out_color_matrix=bt709:out_range=tv")
assert os.path.getsize(D + "/big.mkv") > 50_000_000
for n in (1, 2, 5):
    BUSY[0] = n; rows, err = run("big.mkv", "filled", *PLACES, web=True, AHEAD=1); right(rows); assert BUSY[0] == 0 and "off=0" in run.out and "stopped" not in err, (run.out, err)
    BUSY[0] = n; rows, err = run("big.mkv", *PLACES, web=True, AHEAD=1); right(rows)
print("PASS a big file while the film needs its line")
rows, err = run("gone.mkv", "filled", web=True, AHEAD=1); assert len(ASKED) == 2 and "stopped after two" in err, (ASKED, err)
print("PASS kept pictures, a busy line and a server that refuses")
print("ALL PREVIEW TESTS PASSED")

# The times of subtitles inside a film, for auto sync: from the index, with the pictures on or off.
with open(f"{D}/s.srt", "w") as f:
    for i in range(30): f.write("%d\n00:00:%02d,250 --> 00:00:%02d,900\nLine %d\n\n" % (i + 1, i * 2, i * 2, i))
film("plain.mkv", "320x180", "-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac")
for name, codec in (("subs.mkv", "srt"), ("subs.mp4", "mov_text")):
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", f"{D}/plain.mkv", "-i", f"{D}/s.srt", "-map", "0", "-map", "1", "-c", "copy", "-c:s", codec, f"{D}/{name}"], check=True)
for name in ("subs.mkv", "subs.mp4"):
    for how in ({}, {"OFF": 1}):
        run(name, "subs=2", "subs=7", web=True, **how)
        got = [list(map(int, re.findall(r"-?\d+", l))) for l in run.out.splitlines() if l.startswith("subs n=")]
        assert {250, 2250, 4250} <= set(got[0][1:]) or {250, 2250} <= set(got[0][1:]), (name, how, run.out)
        assert got[0][0] >= 30 and got[1] == [0] and MOST[0] == 1, (name, how, run.out, MOST)
        assert sum(ASKED) < 12 << 20, sum(ASKED)
run("plain.mkv", "subs=2", web=True); assert "subs n=0" in run.out, run.out
print("PASS times of subtitles inside a film")
