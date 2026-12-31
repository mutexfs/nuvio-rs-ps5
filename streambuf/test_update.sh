#!/usr/bin/env bash
# The stream helper built for this PC with a memory checker, then test_update.py.
set -uo pipefail
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq >/dev/null; apt-get install -y -qq --no-install-recommends python3-jsonschema python3-jinja2 >/dev/null 2>&1
git clone -q --depth 1 --branch mbedtls-3.6 https://github.com/Mbed-TLS/mbedtls.git /tmp/m 2>/dev/null
git -C /tmp/m submodule update --init --depth 1 framework >/dev/null 2>&1
printf '#define MBEDTLS_THREADING_C\n#define MBEDTLS_THREADING_PTHREAD\n' >> /tmp/m/include/mbedtls/mbedtls_config.h
make -C /tmp/m/library -j8 CC=gcc static >/tmp/m.log 2>&1 || tail -5 /tmp/m.log
mkdir -p /tmp/k /data
openssl ecparam -name prime256v1 -genkey -noout -out /tmp/k/good.pem
openssl ecparam -name prime256v1 -genkey -noout -out /tmp/k/other.pem
openssl ec -in /tmp/k/good.pem -pubout -outform DER -out /tmp/k/pub.der 2>/dev/null
python3 -c "d=open('/tmp/k/pub.der','rb').read(); open('/tmp/k/key.h','w').write('static const unsigned char g_update_key[%d]={%s};' % (len(d), ','.join(map(str,d))))"
gcc -std=gnu11 -O1 -g -Wall -Wextra -fsanitize=address,undefined -fno-sanitize-recover=undefined -D_GNU_SOURCE -DMBEDTLS_NO_PLATFORM_ENTROPY -I/tmp/m/include -I/work \
  -DUP_BASE='"http://127.0.0.1:9500/"' -DUP_LINK='"/data/mount.lnk"' -DUP_KEY_FILE='"/tmp/k/key.h"' -DUP_WAIT_S=2 -DUP_TEST_LAUNCH='"/tmp/opened"' \
  /work/streambuf.c /tmp/m/library/libmbedtls.a /tmp/m/library/libmbedx509.a /tmp/m/library/libmbedcrypto.a -lpthread -o /tmp/sb 2>&1 | grep -E "error|update.h.*warning|undefined" | head -20
python3 /work/test_update.py && python3 /work/test_links.py && python3 /work/test_start.py && python3 /work/test_fonts.py && python3 /work/test_conns.py
