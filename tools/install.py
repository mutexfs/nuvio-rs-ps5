#!/usr/bin/env python3
"""Put Nuvio RS on a PS5 over the network, or update it.

    python tools/install.py 192.168.1.50         only looks, changes nothing
    python tools/install.py 192.168.1.50 --go    uploads what is different

The PS5 needs an FTP server (port 2121) and ShadowMountPlus (port 10101), and
Nuvio has to be closed. Only files that differ are sent, and each one is read
back and compared.

The PS5 learns about new pictures only when an app is added. When one
of those changed, the tile is taken off the home screen and added again. Logins
and settings live in /data/nuvio-rs and are not touched.
"""
# SPDX-License-Identifier: GPL-3.0-or-later
import argparse
import ftplib
import io
import json
import os
import sys
import time
import urllib.error
import urllib.request

ID = "PPSA98787"
ROOT = "/data/homebrew/" + ID
HERE = os.path.dirname(os.path.abspath(__file__))
NEEDED = ["eboot.bin", "sce_module/libc.prx", "assets/cacert.pem", "assets/ps5-streambuf.elf",
          "assets/ps5-usenet.elf", "sce_sys/param.json", "sce_sys/icon0.png"]

p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
p.add_argument("address", help="the PS5's address in your network")
p.add_argument("--go", action="store_true", help="really do it")
p.add_argument("--app", default=os.path.join(HERE, "..", "pkg", ID), help="the PPSA98787 folder")
p.add_argument("--ftp-port", type=int, default=2121)
args = p.parse_args()


def stop(why):
    print("STOPPED:", why)
    sys.exit(1)


def api(what, **body):
    req = urllib.request.Request("http://%s:10101/api/v1/%s" % (args.address, what), json.dumps(body).encode(),
                                 {"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            raw = r.read().decode("utf8", "replace")
    except urllib.error.HTTPError as e:
        return {"error": e.read()[:200].decode("utf8", "replace")}
    except OSError as e:
        stop("ShadowMountPlus does not answer on port 10101 (%s)" % e)
    try:
        return json.loads(raw)
    except ValueError:
        return {"text": raw}


def is_open():
    a = api("debug-log", max_bytes=131072)
    log = a.get("text") or json.dumps(a)
    return log.rfind("[GAME] started: " + ID) > log.rfind("[GAME] finalizing stopped application: " + ID)


def connect():
    f = ftplib.FTP()
    try:
        f.connect(args.address, args.ftp_port, timeout=30)
        f.login("anonymous", "anonymous")
    except ftplib.all_errors as e:
        stop("no FTP server on port %d (%s)" % (args.ftp_port, e))
    f.voidcmd("TYPE I")
    return f


def size(f, path):
    try:
        return f.size(path)
    except ftplib.all_errors:
        return None


def read(f, path):
    b = io.BytesIO()
    try:
        f.retrbinary("RETR " + path, b.write, 1 << 20)
    except ftplib.error_perm:
        return None
    return b.getvalue()


local = {}
for r, _, fs in os.walk(args.app):
    for n in fs:
        full = os.path.join(r, n)
        local[os.path.relpath(full, args.app).replace("\\", "/")] = full
missing = [n for n in NEEDED if n not in local]
if missing:
    stop("the app folder is not complete, build it first or use the release zip. Missing: " + ", ".join(missing))

info = api("games/info", title_id=ID)
known = bool(info.get("installed"))
opened = is_open()
print("on the home screen:", known, "| Nuvio is", "OPEN" if opened else "closed")
ftp = connect()
changed = []
for name, full in sorted(local.items()):
    with open(full, "rb") as f:
        data = f.read()
    there = size(ftp, ROOT + "/" + name)
    have = read(ftp, ROOT + "/" + name) if there == len(data) else None
    if name == "sce_sys/param.json" and have is not None:
        # "SDR only" in Nuvio's settings changes this number; that is not another version.
        have = have.replace(b'"attribute": 1107296256', b'"attribute": 1644167168')
    if have != data:
        changed.append(name)
        print("  %-28s %s" % (name, "new" if there is None else "different"))
no_music = "sce_sys/snd0.at9" not in local and size(ftp, ROOT + "/sce_sys/snd0.at9") is not None
if no_music:
    print("  sce_sys/snd0.at9             will be removed")
if not changed and not no_music and known:
    print("everything is already up to date")
    sys.exit(0)
if not args.go:
    print("nothing was changed; add --go to do it")
    sys.exit(0)
if opened:
    stop("close Nuvio first")

for d in ("", "/assets", "/sce_module", "/sce_sys"):
    try:
        ftp.mkd(ROOT + d)
    except ftplib.all_errors:
        pass
for name in changed:
    with open(local[name], "rb") as f:
        data = f.read()
    path = ROOT + "/" + name
    ftp.storbinary("STOR " + path + ".new", io.BytesIO(data), 1 << 20)
    if read(ftp, path + ".new") != data:
        ftp.delete(path + ".new")
        stop(name + " did not arrive whole; try again")
    if size(ftp, path) is not None:
        ftp.delete(path)
    ftp.rename(path + ".new", path)
    print("uploaded", name)
if no_music:
    ftp.delete(ROOT + "/sce_sys/snd0.at9")
ftp.quit()

look = no_music or any(n.startswith("sce_sys/") for n in changed)
if known and not look:
    print("done; the tile did not have to change")
    sys.exit(0)
if known:
    if info.get("path") != ROOT or info.get("source_type") != "folder" or not info.get("can_uninstall") or info.get("save_data_size_bytes"):
        stop("the files are there, but the tile is not the plain folder it should be. Add it again in ShadowMountPlus yourself")
    if is_open():
        stop("Nuvio was opened meanwhile; close it and run this again")
    api("games/uninstall", title_id=ID)
    for _ in range(30):
        time.sleep(2)
        if not api("games/info", title_id=ID).get("installed"):
            break
    else:
        stop("the tile was not removed; nothing is lost, look at the PS5")
    if size(connect(), ROOT + "/eboot.bin") is None:
        stop("the app folder is gone; run this again to upload it")
for _ in range(4):
    api("scan", reset_attempts=True)
    for _ in range(20):
        time.sleep(3)
        if api("games/info", title_id=ID).get("installed"):
            print("done; Nuvio RS is on the home screen")
            sys.exit(0)
stop("the files are there but the tile is not back yet; open ShadowMountPlus and scan")
