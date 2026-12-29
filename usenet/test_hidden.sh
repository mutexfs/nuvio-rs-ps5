#!/usr/bin/env bash
# The Usenet helper built for this PC with a memory checker, then ${1:-test_hidden.py}.
set -uo pipefail
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq >/dev/null; apt-get install -y -qq --no-install-recommends python3-jsonschema python3-jinja2 >/dev/null 2>&1
git clone -q --depth 1 --branch mbedtls-3.6 https://github.com/Mbed-TLS/mbedtls.git /tmp/m 2>/dev/null
git -C /tmp/m submodule update --init --depth 1 framework >/dev/null 2>&1
printf '#define MBEDTLS_THREADING_C\n#define MBEDTLS_THREADING_PTHREAD\n' >> /tmp/m/include/mbedtls/mbedtls_config.h
make -C /tmp/m/library -j8 CC=gcc static >/tmp/m.log 2>&1 || tail -5 /tmp/m.log
gcc -std=gnu11 -O1 -g -fsanitize=address,undefined -D_GNU_SOURCE -DMBEDTLS_NO_PLATFORM_ENTROPY -I/tmp/m/include -I/work -include strings.h -include sys/random.h \
  /work/ps5_usenet.c /work/nntp.c /work/nzb.c /work/rar.c /work/yenc.c /tmp/m/library/libmbedtls.a /tmp/m/library/libmbedx509.a /tmp/m/library/libmbedcrypto.a -lpthread -o /tmp/un 2>&1 | grep -E "error|undefined" | head -40
python3 /work/${1:-test_hidden.py} ${2:-}
