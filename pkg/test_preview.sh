#!/usr/bin/env bash
# The pictures over the bar, built for this PC twice: with a memory checker and at full speed.
# docker run --rm -v "<repo>/pkg:/work" debian:trixie bash /work/test_preview.sh
set -uo pipefail
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq >/dev/null; apt-get install -y -qq --no-install-recommends gcc libc6-dev python3 ffmpeg pkg-config libavformat-dev libavcodec-dev libavutil-dev >/dev/null 2>&1
L="$(pkg-config --cflags --libs libavformat libavcodec libavutil) -lm -lpthread"
gcc -std=gnu11 -O1 -g -Wall -Wextra -fsanitize=address,undefined -fno-sanitize-recover=undefined -I/work /work/test_preview.c $L -o /tmp/tp || exit 1
export ASAN_OPTIONS=detect_leaks=1
python3 /work/test_preview.py || exit 1
gcc -std=gnu11 -O2 -g -Wall -Wextra -I/work /work/test_preview.c $L -o /tmp/tp || exit 1
echo "--- at full speed"
python3 /work/test_preview.py
