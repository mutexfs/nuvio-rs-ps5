"""Fonts for the subtitles: copied from a drive, listed, and nothing else (Docker, see test_update.sh)."""
import json, os, subprocess, time, urllib.request

DRIVE, HOME = "/mnt/usb0/fonts", "/data/nuvio-rs/fonts"
os.makedirs(DRIVE, exist_ok=True)
os.makedirs(HOME, exist_ok=True)
for name, size in (("Good One.ttf", 200_001), ("b.OTF", 7), ("notes.txt", 5), (".hidden.ttf", 5), ("empty.ttf", 0), ("huge.ttf", 33 << 20)):
    with open(DRIVE + "/" + name, "wb") as f:
        f.truncate(size)
os.makedirs(DRIVE + "/folder.ttf", exist_ok=True)
subprocess.run(["pkill", "sb"]); time.sleep(0.5)
p = subprocess.Popen(["/tmp/sb"], stdout=open("/tmp/sb.out", "w"), stderr=subprocess.STDOUT); time.sleep(1.5)
ask = lambda: sorted((i["n"], i["s"]) for i in json.load(urllib.request.urlopen("http://127.0.0.1:8787/fonts"))["items"])
want = [("Good One.ttf", 200_001), ("b.OTF", 7)]
assert ask() == want, ask()
with open(DRIVE + "/b.OTF", "wb") as f:
    f.write(b"longer than before")
assert ask() == [want[0], ("b.OTF", 18)], ask()
os.rename(DRIVE, "/mnt/usb0/gone")
assert ask() == [want[0], ("b.OTF", 18)], "fonts stay when the drive is gone"
assert not os.path.exists(HOME + "/.part") and p.poll() is None
print("PASS fonts")
