"""Makes pkg/assets/emoji.pack: small colour pictures for the emoji that add-ons write.

Needs Pillow and a copy of https://github.com/googlefonts/noto-emoji with
2D/png/72 and third_party/region-flags/png:

    python tools/make_emoji.py <noto-emoji folder>

The pack: "NVE1", number of pictures (u32), then for each one a key (u64), its
place and its length (u32, u32), sorted by key, then the PNG files. A key is up to three
characters of 21 bits, without U+FE0F and U+200D. src/emoji.rs reads it.
"""
import io
import re
import struct
import sys
from pathlib import Path

from PIL import Image

SIZE = 56  # as big as a line of text on a 4K screen


def key(cps):
    return sum(c << (21 * i) for i, c in enumerate(cps))


def small(path):
    if path.stat().st_size < 50:  # a link to another flag
        path = path.parent / path.read_text().strip()
    im = Image.open(path).convert("RGBA")
    im.thumbnail((SIZE, SIZE), Image.LANCZOS)
    out = Image.new("RGBA", (SIZE, SIZE))
    out.paste(im, ((SIZE - im.width) // 2, (SIZE - im.height) // 2))
    buf = io.BytesIO()
    out.quantize(64, method=Image.Quantize.FASTOCTREE).save(buf, "PNG", optimize=True)
    return buf.getvalue()


def main():
    src = Path(sys.argv[1])
    pics = {}
    for p in sorted((src / "2D/png/72").glob("emoji_u*.png")):
        cps = [int(c, 16) for c in p.stem[len("emoji_u"):].split("_")]
        if 0x200D in cps or any(0x1F3FB <= c <= 0x1F3FF for c in cps):
            continue  # people in every skin colour: the plain one is shown
        cps = [c for c in cps if c != 0xFE0F]
        if len(cps) > 2 or (len(cps) == 1 and (cps[0] < 0x2000 or 0x1F1E6 <= cps[0] <= 0x1F1FF or cps[0] > 0x1FFFF)):
            continue
        pics[key(cps)] = small(p)
    for p in sorted((src / "third_party/region-flags/png").glob("*.png")):
        if re.fullmatch("[A-Z]{2}", p.stem):
            pics[key([0x1F1E6 + ord(c) - 65 for c in p.stem])] = small(p)
    at = 8 + 16 * len(pics)
    head, body = b"NVE1" + struct.pack("<I", len(pics)), b""
    for k in sorted(pics):
        head += struct.pack("<QII", k, at + len(body), len(pics[k]))
        body += pics[k]
    out = Path(__file__).parent.parent / "pkg/assets/emoji.pack"
    out.write_bytes(head + body)
    print(len(pics), "pictures,", len(head + body), "bytes")


main()
