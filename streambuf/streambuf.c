/* ps5-streambuf v0.2.0 — Phase 1.5 multi-connection HTTP/HTTPS Range proxy + RAM chunk cache.
 * Runs standalone on PS5 (127.0.0.1:8787). GPL-3.0-or-later.
 *
 * Features:
 *   - HTTP + HTTPS/TLS (mbedTLS 3.6 LTS + PS5 CA bundle)
 *   - Follows 301/302/303/307/308 redirects (up to 5 hops, e.g. TorBox CDN edges)
 *   - 4 MiB aligned chunks, 128 MiB RAM LRU cache (32 slots)
 *   - Parallel prefetch connections (default 6, range 1..8)
 *
 * Endpoints:
 *   GET  /health
 *   GET  /ahead   what is ready in front of the reader, and what was downloaded so far
 *   GET  /proxy?url=https%3A%2F%2F...&conns=6   (supports HEAD & Range: bytes=a-b)
 *        &peek=1: a look at another place, up to 4 MiB. The reader's own downloads go on, and
 *                 both together keep to `conns`. peek=2: only while the reader downloads nothing.
 *   POST /shutdown
 */
#define _POSIX_C_SOURCE 200809L
#define _DEFAULT_SOURCE

#include <arpa/inet.h>
#include <dirent.h>
#include <errno.h>
#include <ctype.h>
#include <fcntl.h>
#include <netdb.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <pthread.h>
#include <signal.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>

#include "mbedtls/ctr_drbg.h"
#include "mbedtls/entropy.h"
#include "mbedtls/error.h"
#include "mbedtls/ssl.h"
#include "mbedtls/x509_crt.h"
#include "psa/crypto.h"

#if !defined(MBEDTLS_THREADING_C) || !defined(MBEDTLS_THREADING_PTHREAD)
#error "build mbedtls with MBEDTLS_THREADING_C and MBEDTLS_THREADING_PTHREAD"
#endif

#define SB_VERSION        "0.8.9"
#define SB_PORT           8787
#define SB_CHUNK_SIZE     (2u * 1024u * 1024u)   /* 2 MiB aligned chunks */
#define SB_CACHE_SLOTS    64                     /* 64 * 2 MiB = 128 MiB RAM cache */
#define SB_DEFAULT_CONNS  8
#define SB_MAX_CONNS      12
#define SB_MAX_REDIRECTS  5
#define SB_URL_MAX        8192   /* add-on links can carry a whole configuration */
#define SB_TARGET_MAX     16384  /* the same link percent-encoded */
#define SB_REQ_MAX        32768
#define SB_FETCH_MAX_BYTES (16u * 1024u * 1024u) /* 16 MiB cap for /fetch (JSON / images) */
#ifndef SB_DRIVES
#define SB_DRIVES         "/mnt"
#endif
#define SB_FILE_BLOCK     (1024 * 1024)
#define SB_LOG_PATH       "/data/streambuf/streambuf.log"

/* ---------- Logging & stats ---------- */
static pthread_mutex_t g_log_mu = PTHREAD_MUTEX_INITIALIZER;
static pthread_mutex_t g_stat_mu = PTHREAD_MUTEX_INITIALIZER;
static FILE *g_log_fp = NULL;
static volatile int g_stop = 0;
static int g_listen_fd = -1;

static uint64_t g_requests = 0;
static uint64_t g_cache_hits = 0;
static uint64_t g_cache_misses = 0;
static uint64_t g_bytes_served = 0;
static uint64_t g_upstream_bytes = 0;
static uint64_t g_down = 0; /* the same, but while it arrives */
static uint64_t g_errors = 0;
static uint64_t g_conn_new = 0, g_conn_again = 0;

/* ---------- Shared TLS state ---------- */
static mbedtls_x509_crt g_cacert;
static int g_ca_loaded = 0;
static pthread_mutex_t g_rng_mu = PTHREAD_MUTEX_INITIALIZER;
static mbedtls_ctr_drbg_context g_ctr_drbg;
static int g_rng_ready = 0;

static void sb_log(const char *fmt, ...) {
    char buf[1024];
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(buf, sizeof(buf), fmt, ap);
    va_end(ap);

    pthread_mutex_lock(&g_log_mu);
    fprintf(stdout, "[streambuf] %s\n", buf);
    fflush(stdout);
    if (g_log_fp) {
        fprintf(g_log_fp, "%s\n", buf);
        fflush(g_log_fp);
    }
    pthread_mutex_unlock(&g_log_mu);
}

int mbedtls_hardware_poll(void *data, unsigned char *output, size_t len, size_t *olen) {
    (void)data;
    int fd = open("/dev/urandom", O_RDONLY);
    if (fd >= 0) {
        size_t got = 0;
        while (got < len) {
            ssize_t n = read(fd, output + got, len - got);
            if (n <= 0) break;
            got += (size_t)n;
        }
        close(fd);
        if (got == len) {
            *olen = got;
            return 0;
        }
    }
    struct timespec ts;
    ts.tv_sec = 0; ts.tv_nsec = 0;
    clock_gettime(CLOCK_REALTIME, &ts);
    uint64_t s = ((uint64_t)ts.tv_sec << 32) ^ (uint64_t)ts.tv_nsec ^ (uint64_t)(uintptr_t)&ts ^ (uint64_t)getpid();
    for (size_t i = 0; i < len; i++) {
        s ^= s << 13; s ^= s >> 7; s ^= s << 17;
        output[i] = (unsigned char)(s & 0xFF);
    }
    *olen = len;
    return 0;
}

static int sb_entropy_cb(void *data, unsigned char *out, size_t len) {
    size_t olen = 0;
    return mbedtls_hardware_poll(data, out, len, &olen);
}

static int sb_rng_cb(void *ctx, unsigned char *out, size_t len) {
    (void)ctx;
    pthread_mutex_lock(&g_rng_mu);
    int rc = mbedtls_ctr_drbg_random(&g_ctr_drbg, out, len);
    pthread_mutex_unlock(&g_rng_mu);
    return rc;
}

/* The certificate authorities are part of this program (cacert.pem, put next to
 * this file while building), so they are there wherever the app is installed. */
__asm__(".section .rodata\n"
        ".global nuvio_ca_pem\nnuvio_ca_pem:\n.incbin \"/work/cacert.pem\"\n.byte 0\n"
        ".global nuvio_ca_pem_end\nnuvio_ca_pem_end:\n"
        ".text\n");
extern const unsigned char nuvio_ca_pem[], nuvio_ca_pem_end[];

static int tls_global_init(void) {
    psa_status_t pst = psa_crypto_init();
    if (pst != PSA_SUCCESS) {
        sb_log("psa_crypto_init failed: %d", (int)pst);
        return -1;
    }
    mbedtls_x509_crt_init(&g_cacert);
    mbedtls_ctr_drbg_init(&g_ctr_drbg);

    const char *pers = "ps5-streambuf";
    int rc = mbedtls_ctr_drbg_seed(&g_ctr_drbg, sb_entropy_cb, NULL,
                                   (const unsigned char *)pers, strlen(pers));
    if (rc != 0) {
        sb_log("ctr_drbg_seed failed: -0x%04x", -rc);
        return -1;
    }
    g_rng_ready = 1;

    rc = mbedtls_x509_crt_parse(&g_cacert, nuvio_ca_pem, (size_t)(nuvio_ca_pem_end - nuvio_ca_pem));
    if (rc == 0) {
        g_ca_loaded = 1;
        sb_log("TLS CA bundle loaded");
    } else {
        sb_log("TLS CA bundle failed (%d): secure connections are refused", rc);
    }
    return 0;
}

/* ---------- URL helpers ---------- */
typedef struct {
    char scheme[16];
    char host[256];
    char port[16];
    char path[SB_URL_MAX];
    char raw[SB_URL_MAX];
    char host_line[280];   /* for the Host header: with the port when it is not the usual one */
    char login[400];       /* a whole Authorization line, or empty */
} ParsedUrl;

static int hex_val(char c) {
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'a' && c <= 'f') return c - 'a' + 10;
    if (c >= 'A' && c <= 'F') return c - 'A' + 10;
    return -1;
}

static int url_decode(const char *src, char *dst, size_t dst_sz) {
    size_t j = 0;
    for (size_t i = 0; src[i] && j + 1 < dst_sz; i++) {
        if (src[i] == '+') {
            dst[j++] = ' ';
        } else if (src[i] == '%' && src[i+1] && src[i+2]) {
            int h1 = hex_val(src[i+1]), h2 = hex_val(src[i+2]);
            if (h1 >= 0 && h2 >= 0) {
                dst[j++] = (char)((h1 << 4) | h2);
                i += 2;
            } else {
                dst[j++] = src[i];
            }
        } else {
            dst[j++] = src[i];
        }
    }
    dst[j] = '\0';
    return 0;
}

/* "user:password" out of a link as a Basic login line. */
static int login_line(const char *s, size_t len, char *dst, size_t cap) {
    static const char b64[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    unsigned char raw[256];
    size_t n = 0;
    int colon = 0;
    for (size_t i = 0; i < len; i++) {
        if (n + 2 >= sizeof(raw)) return -1;
        if (s[i] == ':') colon = 1;
        if (s[i] == '%' && i + 2 < len && hex_val(s[i + 1]) >= 0 && hex_val(s[i + 2]) >= 0) {
            raw[n++] = (unsigned char)(hex_val(s[i + 1]) << 4 | hex_val(s[i + 2]));
            i += 2;
        } else {
            raw[n++] = (unsigned char)s[i];
        }
    }
    if (!colon) raw[n++] = ':';
    size_t at = (size_t)snprintf(dst, cap, "Authorization: Basic ");
    if (at + (n + 2) / 3 * 4 + 3 > cap) return -1;
    for (size_t i = 0; i < n; i += 3) {
        unsigned v = (unsigned)raw[i] << 16 | (i + 1 < n ? (unsigned)raw[i + 1] << 8 : 0) | (i + 2 < n ? raw[i + 2] : 0);
        dst[at++] = b64[v >> 18];
        dst[at++] = b64[v >> 12 & 63];
        dst[at++] = i + 1 < n ? b64[v >> 6 & 63] : '=';
        dst[at++] = i + 2 < n ? b64[v & 63] : '=';
    }
    memcpy(dst + at, "\r\n", 3);
    return 0;
}

static int same_server(const ParsedUrl *a, const ParsedUrl *b) {
    return strcasecmp(a->scheme, b->scheme) == 0 && strcasecmp(a->host, b->host) == 0 && strcmp(a->port, b->port) == 0;
}

static int parse_url(const char *url, ParsedUrl *out) {
    memset(out, 0, sizeof(*out));
    snprintf(out->raw, sizeof(out->raw), "%s", url);

    const char *sep = strstr(url, "://");
    if (!sep) return -1;
    size_t slen = (size_t)(sep - url);
    if (slen == 0 || slen >= sizeof(out->scheme)) return -1;
    memcpy(out->scheme, url, slen);
    out->scheme[slen] = '\0';

    const char *p = sep + 3;
    size_t hplen = strcspn(p, "/?");
    const char *slash = p[hplen] ? p + hplen : NULL;
    char hostport[1024];
    if (hplen == 0 || hplen >= sizeof(hostport)) return -1;

    memcpy(hostport, p, hplen);
    hostport[hplen] = '\0';
    /* "user:password@host": the login is not the host, and must not get into the log. */
    char *at = strrchr(hostport, '@');
    if (at) {
        if (at > hostport && login_line(hostport, (size_t)(at - hostport), out->login, sizeof(out->login)) != 0) return -1;
        memmove(hostport, at + 1, strlen(at + 1) + 1);
    }
    if (!hostport[0] || strlen(hostport) >= 256) return -1;

    char *colon = strrchr(hostport, ':');
    if (colon) {
        *colon = '\0';
        snprintf(out->host, sizeof(out->host), "%s", hostport);
        snprintf(out->port, sizeof(out->port), "%s", colon + 1);
    } else {
        snprintf(out->host, sizeof(out->host), "%s", hostport);
        snprintf(out->port, sizeof(out->port), "%s",
                 strcasecmp(out->scheme, "https") == 0 ? "443" : "80");
    }

    int usual = strcmp(out->port, strcasecmp(out->scheme, "https") == 0 ? "443" : "80") == 0;
    snprintf(out->host_line, sizeof(out->host_line), usual ? "%s" : "%s:%s", out->host, out->port);

    /* A space would end the address in the request. */
    size_t j = 0;
    if (!slash || *slash != '/') out->path[j++] = '/';
    for (const char *s = slash; s && *s; s++) {
        if (j + 4 > sizeof(out->path)) return -1;
        if ((unsigned char)*s <= ' ' || *s == 0x7F) j += (size_t)snprintf(out->path + j, 4, "%%%02X", (unsigned char)*s);
        else out->path[j++] = *s;
    }
    out->path[j] = '\0';
    return 0;
}

/* Takes "." and ".." out of a path; what follows '?' stays. */
static void clean_path(char *path) {
    size_t end = strcspn(path, "?"), r = 0, w = 0;
    while (r < end) { /* always at a '/' */
        size_t n = 1;
        while (r + n < end && path[r + n] != '/') n++;
        int one = n == 2 && path[r + 1] == '.', two = n == 3 && path[r + 1] == '.' && path[r + 2] == '.';
        if (two) while (w > 0 && path[--w] != '/') {}
        if (one || two) {
            if (r + n >= end) path[w++] = '/';
        } else {
            memmove(path + w, path + r, n);
            w += n;
        }
        r += n;
    }
    memmove(path + w, path + end, strlen(path + end) + 1);
}

static int resolve_redirect(const ParsedUrl *base, const char *loc, ParsedUrl *out) {
    char full[SB_URL_MAX];
    size_t word = strspn(loc, "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789+-.");
    int n;
    if (word > 0 && strncmp(loc + word, "://", 3) == 0) {
        n = snprintf(full, sizeof(full), "%s", loc);
    } else if (loc[0] == '/' && loc[1] == '/') {
        n = snprintf(full, sizeof(full), "%s:%s", base->scheme, loc);
    } else if (!loc[0] || (word > 0 && loc[word] == ':')) {
        return -1; /* nothing, or something like "mailto:" */
    } else {
        /* Next to the old address; "/x" from the top, "?x" the same file. */
        size_t keep = loc[0] == '/' ? 0 : strcspn(base->path, "?");
        if (loc[0] != '/' && loc[0] != '?') while (keep > 0 && base->path[keep - 1] != '/') keep--;
        char path[SB_URL_MAX];
        n = snprintf(path, sizeof(path), "%.*s%s", (int)keep, base->path, loc);
        if (n < 0 || (size_t)n >= sizeof(path)) return -1;
        clean_path(path);
        n = snprintf(full, sizeof(full), "%s://%s%s", base->scheme, base->host_line, path);
    }
    if (n < 0 || (size_t)n >= sizeof(full) || parse_url(full, out) != 0) return -1;
    /* The login is for this server only. */
    if (!out->login[0] && same_server(base, out)) memcpy(out->login, base->login, sizeof(out->login));
    return 0;
}

static int get_query_param(const char *query, const char *key, char *dst, size_t dst_sz) {
    if (!query || !key) return -1;
    size_t klen = strlen(key);
    const char *p = query;
    while (*p) {
        const char *amp = strchr(p, '&');
        size_t len = amp ? (size_t)(amp - p) : strlen(p);
        if (len > klen && strncmp(p, key, klen) == 0 && p[klen] == '=') {
            size_t vlen = len - klen - 1;
            char enc[SB_TARGET_MAX];
            if (vlen >= sizeof(enc)) vlen = sizeof(enc) - 1;
            memcpy(enc, p + klen + 1, vlen);
            enc[vlen] = '\0';
            url_decode(enc, dst, dst_sz);
            return 0;
        }
        if (!amp) break;
        p = amp + 1;
    }
    return -1;
}

static int contains_ci(const char *haystack, const char *needle) {
    size_t nlen = strlen(needle);
    for (; *haystack; haystack++) {
        if (strncasecmp(haystack, needle, nlen) == 0) return 1;
    }
    return 0;
}

/* ---------- Socket + TLS connection wrapper ---------- */
typedef struct {
    int fd;
    int use_tls;
    mbedtls_ssl_context ssl;
    mbedtls_ssl_config conf;
} SbConn;

static void set_timeouts(int fd, int sec) {
    struct timeval tv;
    tv.tv_sec = sec;
    tv.tv_usec = 0;
    setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
    setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));
    int buf = 1024 * 1024;
    setsockopt(fd, SOL_SOCKET, SO_RCVBUF, &buf, sizeof(buf));
    setsockopt(fd, SOL_SOCKET, SO_SNDBUF, &buf, sizeof(buf));
}

static uint64_t now_ms(void) {
    struct timespec ts;
    ts.tv_sec = 0; ts.tv_nsec = 0;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000u + (uint64_t)(ts.tv_nsec / 1000000u);
}

/* Download servers block an address that opens too many connections, and
 * knocking on keeps it blocked. After a failure the host gets a rest. */
#define SB_REST_SLOTS 8
#define SB_REST_MS 15000u
static struct { char host[256]; uint64_t until; } g_rest[SB_REST_SLOTS];
static pthread_mutex_t g_rest_mu = PTHREAD_MUTEX_INITIALIZER;

static int host_resting(const char *host) {
    int yes = 0;
    uint64_t now = now_ms();
    pthread_mutex_lock(&g_rest_mu);
    for (int i = 0; i < SB_REST_SLOTS; i++)
        if (g_rest[i].until > now && strcmp(g_rest[i].host, host) == 0) yes = 1;
    pthread_mutex_unlock(&g_rest_mu);
    return yes;
}

static void host_rest(const char *host) {
    int slot = 0;
    pthread_mutex_lock(&g_rest_mu);
    for (int i = 0; i < SB_REST_SLOTS; i++) {
        if (strcmp(g_rest[i].host, host) == 0) { slot = i; break; }
        if (g_rest[i].until < g_rest[slot].until) slot = i;
    }
    snprintf(g_rest[slot].host, sizeof(g_rest[slot].host), "%s", host);
    g_rest[slot].until = now_ms() + SB_REST_MS;
    pthread_mutex_unlock(&g_rest_mu);
}

static int tcp_connect_host(const char *host, const char *port) {
    struct addrinfo hints, *res = NULL, *rp;
    memset(&hints, 0, sizeof(hints));
    hints.ai_family = AF_UNSPEC;
    hints.ai_socktype = SOCK_STREAM;

    if (getaddrinfo(host, port, &hints, &res) != 0) {
        return -1;
    }
    int fd = -1;
    for (rp = res; rp; rp = rp->ai_next) {
        fd = socket(rp->ai_family, rp->ai_socktype, rp->ai_protocol);
        if (fd < 0) continue;
        set_timeouts(fd, 5); /* a server that is there answers at once */
        int one = 1;
        setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof(one));
        if (connect(fd, rp->ai_addr, rp->ai_addrlen) == 0) {
            set_timeouts(fd, 15);
            break;
        }
        close(fd);
        fd = -1;
    }
    freeaddrinfo(res);
    return fd;
}

/* Blocking sockets: EAGAIN means the time is up, so do not ask for another try. */
static int bio_send(void *ctx, const unsigned char *buf, size_t len) {
    int fd = *(int *)ctx;
    for (;;) {
        ssize_t n = send(fd, buf, len, MSG_NOSIGNAL);
        if (n < 0) {
            if (errno == EINTR) continue;
            if (errno == EAGAIN || errno == EWOULDBLOCK) return MBEDTLS_ERR_SSL_TIMEOUT;
            sb_log("bio_send errno=%d", errno);
            return -1;
        }
        return (int)n;
    }
}

static int bio_recv(void *ctx, unsigned char *buf, size_t len) {
    int fd = *(int *)ctx;
    for (;;) {
        ssize_t n = recv(fd, buf, len, 0);
        if (n < 0) {
            if (errno == EINTR) continue;
            if (errno == EAGAIN || errno == EWOULDBLOCK) return MBEDTLS_ERR_SSL_TIMEOUT;
            sb_log("bio_recv errno=%d", errno);
            return -1;
        }
        return (int)n;
    }
}

static void conn_close(SbConn *c) {
    if (c->use_tls) {
        mbedtls_ssl_close_notify(&c->ssl);
        mbedtls_ssl_free(&c->ssl);
        mbedtls_ssl_config_free(&c->conf);
        c->use_tls = 0;
    }
    if (c->fd >= 0) {
        close(c->fd);
        c->fd = -1;
    }
}

/* A DNS that keeps the console away from PSN often drops YouTube too. Only the
 * names trailers need are then asked for at dns.google; everything else stays
 * with the console's own DNS. */
static int trailer_host(const char *h) {
    static const char tail[] = ".googlevideo.com";
    size_t n = strlen(h), t = sizeof(tail) - 1;
    if (strcasecmp(h, "www.youtube.com") == 0) return 1;
    if (n <= t || strcasecmp(h + n - t, tail) != 0) return 0;
    for (; *h; h++)
        if (!isalnum((unsigned char)*h) && *h != '-' && *h != '.') return 0;
    return 1;
}
static int trailer_lookup(const char *host, char *ip, size_t ip_sz);

static int conn_connect(SbConn *c, const ParsedUrl *u) {
    memset(c, 0, sizeof(*c));
    c->fd = -1;
    c->use_tls = (strcasecmp(u->scheme, "https") == 0);

    if (host_resting(u->host)) return -1;
    uint64_t t0 = now_ms();
    c->fd = tcp_connect_host(u->host, u->port);
    if (c->fd < 0 && trailer_host(u->host)) {
        char ip[64];
        if (trailer_lookup(u->host, ip, sizeof(ip)) == 0) c->fd = tcp_connect_host(ip, u->port);
    }
    if (c->fd < 0) {
        sb_log("connect failed host=%s errno=%d ms=%llu", u->host, errno, (unsigned long long)(now_ms() - t0));
        /* Only silence is a block; a refusal or a DNS hiccup may pass at once. */
        if (now_ms() - t0 > 3000) host_rest(u->host);
        return -1;
    }

    if (!c->use_tls) return 0;

    mbedtls_ssl_init(&c->ssl);
    mbedtls_ssl_config_init(&c->conf);

    if (mbedtls_ssl_config_defaults(&c->conf, MBEDTLS_SSL_IS_CLIENT,
                                    MBEDTLS_SSL_TRANSPORT_STREAM,
                                    MBEDTLS_SSL_PRESET_DEFAULT) != 0) {
        conn_close(c);
        return -1;
    }
    mbedtls_ssl_conf_rng(&c->conf, sb_rng_cb, NULL);
    if (g_ca_loaded) {
        mbedtls_ssl_conf_ca_chain(&c->conf, &g_cacert, NULL);
        mbedtls_ssl_conf_authmode(&c->conf, MBEDTLS_SSL_VERIFY_REQUIRED);
    } else {
        conn_close(c); /* never talk to a server that cannot be checked */
        return -1;
    }

    if (mbedtls_ssl_setup(&c->ssl, &c->conf) != 0) {
        conn_close(c);
        return -1;
    }
    if (mbedtls_ssl_set_hostname(&c->ssl, u->host) != 0) {
        conn_close(c);
        return -1;
    }
    mbedtls_ssl_set_bio(&c->ssl, &c->fd, bio_send, bio_recv, NULL);

    int rc;
    while ((rc = mbedtls_ssl_handshake(&c->ssl)) != 0) {
        if (rc != MBEDTLS_ERR_SSL_WANT_READ && rc != MBEDTLS_ERR_SSL_WANT_WRITE) {
            char eb[128] = {0};
            mbedtls_strerror(rc, eb, sizeof(eb));
            sb_log("TLS handshake failed host=%s rc=-0x%04x (%s)", u->host, -rc, eb);
            conn_close(c);
            return -1;
        }
    }
    return 0;
}

static int conn_send_all(SbConn *c, const void *buf, size_t len) {
    const uint8_t *p = (const uint8_t *)buf;
    while (len > 0) {
        ssize_t n;
        if (c->use_tls) {
            int rc = mbedtls_ssl_write(&c->ssl, p, len);
            if (rc == MBEDTLS_ERR_SSL_WANT_READ || rc == MBEDTLS_ERR_SSL_WANT_WRITE) continue;
            if (rc <= 0) return -1;
            n = rc;
        } else {
            n = send(c->fd, p, len, MSG_NOSIGNAL);
            if (n < 0) {
                if (errno == EINTR) continue;
                return -1;
            }
            if (n == 0) return -1;
        }
        p += n;
        len -= (size_t)n;
    }
    return 0;
}

static ssize_t conn_recv(SbConn *c, void *buf, size_t len) {
    if (c->use_tls) {
        for (;;) {
            int rc = mbedtls_ssl_read(&c->ssl, (unsigned char *)buf, len);
            if (rc == MBEDTLS_ERR_SSL_WANT_READ || rc == MBEDTLS_ERR_SSL_WANT_WRITE) continue;
            if (rc == MBEDTLS_ERR_SSL_PEER_CLOSE_NOTIFY) return 0;
            if (rc < 0) return -1;
            return (ssize_t)rc;
        }
    }
    for (;;) {
        ssize_t n = recv(c->fd, buf, len, 0);
        if (n < 0 && errno == EINTR) continue;
        return n;
    }
}

#define SB_NAMES 8
static struct { char host[256]; char ip[64]; uint64_t until; } g_names[SB_NAMES];
static pthread_mutex_t g_names_mu = PTHREAD_MUTEX_INITIALIZER;

static int trailer_lookup(const char *host, char *ip, size_t ip_sz) {
    int found = 0;
    pthread_mutex_lock(&g_names_mu);
    for (int i = 0; i < SB_NAMES && !found; i++)
        if (g_names[i].until > now_ms() && strcasecmp(g_names[i].host, host) == 0) {
            snprintf(ip, ip_sz, "%s", g_names[i].ip);
            found = 1;
        }
    pthread_mutex_unlock(&g_names_mu);
    if (found) return 0;

    enum { CAP = 8192 };
    ParsedUrl *u = calloc(1, sizeof(*u));
    SbConn *c = calloc(1, sizeof(*c));
    char *b = malloc(CAP);
    if (u && c && b) {
        char req[600];
        snprintf(b, CAP, "https://dns.google/resolve?type=A&name=%s", host);
        int n = snprintf(req, sizeof(req),
                         "GET /resolve?type=A&name=%s HTTP/1.0\r\nHost: dns.google\r\nConnection: close\r\n\r\n", host);
        if (n > 0 && n < (int)sizeof(req) && parse_url(b, u) == 0 && conn_connect(c, u) == 0) {
            size_t have = 0;
            if (conn_send_all(c, req, (size_t)n) == 0) {
                ssize_t got;
                while (have < CAP - 1 && (got = conn_recv(c, b + have, CAP - 1 - have)) > 0) have += (size_t)got;
            }
            conn_close(c);
            b[have] = 0;
            /* The first answer that is an address; aliases are names. */
            for (char *p = b; !found && (p = strstr(p, "\"data\":")) != NULL;) {
                p += 7;
                while (*p == ' ') p++;
                if (*p != '"') continue;
                char *e = strchr(++p, '"');
                struct in_addr a;
                if (!e || e - p >= 16) continue;
                *e = 0;
                if (inet_pton(AF_INET, p, &a) == 1 && a.s_addr != 0) {
                    snprintf(ip, ip_sz, "%s", p);
                    found = 1;
                }
                *e = '"';
            }
        }
    }
    free(u);
    free(c);
    free(b);
    sb_log("trailer lookup host=%s %s", host, found ? "ok" : "failed");
    if (!found) return -1;
    pthread_mutex_lock(&g_names_mu);
    int slot = 0;
    for (int i = 0; i < SB_NAMES; i++)
        if (g_names[i].until < g_names[slot].until) slot = i;
    snprintf(g_names[slot].host, sizeof(g_names[slot].host), "%s", host);
    snprintf(g_names[slot].ip, sizeof(g_names[slot].ip), "%s", ip);
    g_names[slot].until = now_ms() + 5 * 60 * 1000;
    pthread_mutex_unlock(&g_names_mu);
    return 0;
}

static int send_all_fd(int fd, const void *buf, size_t len) {
    const uint8_t *p = (const uint8_t *)buf;
    while (len > 0) {
        ssize_t n = send(fd, p, len, MSG_NOSIGNAL);
        if (n < 0) {
            if (errno == EINTR) continue;
            return -1;
        }
        if (n == 0) return -1;
        p += n;
        len -= (size_t)n;
    }
    return 0;
}

static ssize_t read_http_headers_conn(SbConn *c, char *hdr, size_t hdr_cap, char *leftover, size_t *leftover_len) {
    size_t used = 0;
    *leftover_len = 0;
    while (used + 1 < hdr_cap) {
        ssize_t n = conn_recv(c, hdr + used, hdr_cap - 1 - used);
        if (n < 0) return -1;
        if (n == 0) break;
        used += (size_t)n;
        hdr[used] = '\0';
        char *end = strstr(hdr, "\r\n\r\n");
        if (end) {
            size_t hlen = (size_t)(end + 4 - hdr);
            size_t rem = used - hlen;
            if (rem > 0) {
                memcpy(leftover, hdr + hlen, rem);
                *leftover_len = rem;
            }
            hdr[hlen] = '\0';
            return (ssize_t)hlen;
        }
    }
    return -1;
}

static int parse_status_code(const char *hdr) {
    const char *sp = strchr(hdr, ' ');
    if (!sp) return 0;
    return atoi(sp + 1);
}

static int is_redirect(int code) {
    return code == 301 || code == 302 || code == 303 || code == 307 || code == 308;
}

static int get_header_val(const char *hdr, const char *name, char *dst, size_t dst_sz) {
    size_t nlen = strlen(name);
    const char *p = hdr;
    while (*p) {
        const char *eol = strstr(p, "\r\n");
        size_t len = eol ? (size_t)(eol - p) : strlen(p);
        if (len > nlen && strncasecmp(p, name, nlen) == 0 && p[nlen] == ':') {
            const char *v = p + nlen + 1;
            while (*v == ' ' || *v == '\t') v++;
            size_t vlen = (size_t)((p + len) - v);
            if (vlen >= dst_sz) vlen = dst_sz - 1;
            memcpy(dst, v, vlen);
            dst[vlen] = '\0';
            return 0;
        }
        if (!eol) break;
        p = eol + 2;
    }
    return -1;
}

/* ---------- Upstream HTTP/HTTPS probe + range fetch with redirect support ---------- */
typedef struct {
    int64_t total_size;
    int accept_ranges;
    char content_type[128];
    ParsedUrl final_url;
} MetaInfo;

static void conn_free(SbConn *c);
static void pool_put(SbConn *c, const ParsedUrl *u);

static int probe_upstream(const ParsedUrl *orig, MetaInfo *meta) {
    memset(meta, 0, sizeof(*meta));
    meta->total_size = -1;
    snprintf(meta->content_type, sizeof(meta->content_type), "application/octet-stream");
    ParsedUrl cur = *orig;

    for (int hop = 0; hop <= SB_MAX_REDIRECTS; hop++) {
        SbConn *c = (SbConn *)calloc(1, sizeof(*c));
        if (!c) return -1;
        if (conn_connect(c, &cur) != 0) { free(c); return -1; }

        char req[SB_URL_MAX + 1400];
        int rlen = snprintf(req, sizeof(req),
            "HEAD %s HTTP/1.1\r\n"
            "Host: %s\r\n%s"
            "Connection: keep-alive\r\n"
            "User-Agent: ps5-streambuf/%s\r\n\r\n",
            cur.path, cur.host_line, cur.login, SB_VERSION);
        if (conn_send_all(c, req, (size_t)rlen) != 0) { conn_free(c); return -1; }

        char hdr[8192], left[8192];
        size_t lrem = 0;
        if (read_http_headers_conn(c, hdr, sizeof(hdr), left, &lrem) < 0) { conn_free(c); return -1; }

        int code = parse_status_code(hdr);
        char val[SB_URL_MAX];
        /* The download that follows goes on with this connection. */
        int keep = code >= 200 && code < 300 && lrem == 0 && strncmp(hdr, "HTTP/1.1", 8) == 0 &&
                   !(get_header_val(hdr, "Connection", val, sizeof(val)) == 0 && contains_ci(val, "close"));
        if (keep) pool_put(c, &cur); else conn_free(c);
        if (is_redirect(code) && get_header_val(hdr, "Location", val, sizeof(val)) == 0) {
            ParsedUrl next;
            if (resolve_redirect(&cur, val, &next) != 0) return -1;
            cur = next;
            continue;
        }
        if (code >= 200 && code < 300) {
            if (get_header_val(hdr, "Content-Length", val, sizeof(val)) == 0) {
                meta->total_size = strtoll(val, NULL, 10);
            }
            if (get_header_val(hdr, "Accept-Ranges", val, sizeof(val)) == 0 && contains_ci(val, "bytes")) {
                meta->accept_ranges = 1;
            }
            if (get_header_val(hdr, "Content-Type", val, sizeof(val)) == 0) {
                snprintf(meta->content_type, sizeof(meta->content_type), "%s", val);
            }
        }
        break;
    }

    if (meta->total_size < 0 || !meta->accept_ranges) {
        /* Fallback probe: GET Range: bytes=0-0 (also handles servers that block HEAD) */
        for (int hop = 0; hop <= SB_MAX_REDIRECTS; hop++) {
            SbConn c;
            if (conn_connect(&c, &cur) != 0) return -1;
            char req[SB_URL_MAX + 1400];
            int rlen = snprintf(req, sizeof(req),
                "GET %s HTTP/1.1\r\n"
                "Host: %s\r\n%s"
                "Range: bytes=0-0\r\n"
                "Connection: close\r\n"
                "User-Agent: ps5-streambuf/%s\r\n\r\n",
                cur.path, cur.host_line, cur.login, SB_VERSION);
            if (conn_send_all(&c, req, (size_t)rlen) != 0) { conn_close(&c); return -1; }

            char hdr[8192], left[8192];
            size_t lrem = 0;
            if (read_http_headers_conn(&c, hdr, sizeof(hdr), left, &lrem) < 0) { conn_close(&c); return -1; }
            conn_close(&c);

            int code = parse_status_code(hdr);
            char val[SB_URL_MAX];
            if (is_redirect(code) && get_header_val(hdr, "Location", val, sizeof(val)) == 0) {
                ParsedUrl next;
                if (resolve_redirect(&cur, val, &next) != 0) return -1;
                cur = next;
                continue;
            }
            if (code == 206) {
                meta->accept_ranges = 1;
                if (get_header_val(hdr, "Content-Range", val, sizeof(val)) == 0) {
                    char *sl = strchr(val, '/');
                    if (sl && sl[1] != '*') meta->total_size = strtoll(sl + 1, NULL, 10);
                }
                if (get_header_val(hdr, "Content-Type", val, sizeof(val)) == 0) {
                    snprintf(meta->content_type, sizeof(meta->content_type), "%s", val);
                }
                break;
            } else if (code == 200) {
                if (get_header_val(hdr, "Content-Length", val, sizeof(val)) == 0) {
                    meta->total_size = strtoll(val, NULL, 10);
                }
                break;
            }
            return -1;
        }
    }

    meta->final_url = cur;
    return 0;
}

/* ---------- Probe results, kept for a while ----------
 * A player opens a new connection for every jump. Asking the server again each
 * time (HEAD, redirects, a TLS handshake per hop) made every jump slow. */
#define SB_PROBE_SLOTS 24
#define SB_PROBE_TTL_MS (10u * 60u * 1000u)
typedef struct {
    uint64_t at;
    char url[SB_URL_MAX];
    MetaInfo meta;
} ProbeEnt;
static ProbeEnt g_probe[SB_PROBE_SLOTS];
static pthread_mutex_t g_probe_mu = PTHREAD_MUTEX_INITIALIZER;

static void probe_forget(const char *url) {
    pthread_mutex_lock(&g_probe_mu);
    for (int i = 0; i < SB_PROBE_SLOTS; i++)
        if (g_probe[i].at && strcmp(g_probe[i].url, url) == 0) g_probe[i].at = 0;
    pthread_mutex_unlock(&g_probe_mu);
}

static int probe_cached(const ParsedUrl *u, MetaInfo *meta) {
    uint64_t now = now_ms();
    pthread_mutex_lock(&g_probe_mu);
    for (int i = 0; i < SB_PROBE_SLOTS; i++) {
        if (g_probe[i].at && now - g_probe[i].at < SB_PROBE_TTL_MS && strcmp(g_probe[i].url, u->raw) == 0) {
            *meta = g_probe[i].meta;
            pthread_mutex_unlock(&g_probe_mu);
            return 0;
        }
    }
    pthread_mutex_unlock(&g_probe_mu);
    int rc = probe_upstream(u, meta);
    if (rc != 0 || meta->total_size <= 0 || !meta->accept_ranges) return rc;
    pthread_mutex_lock(&g_probe_mu);
    int slot = 0;
    for (int i = 0; i < SB_PROBE_SLOTS; i++)
        if (g_probe[i].at < g_probe[slot].at) slot = i;
    snprintf(g_probe[slot].url, sizeof(g_probe[slot].url), "%s", u->raw);
    g_probe[slot].meta = *meta;
    g_probe[slot].at = now_ms();
    pthread_mutex_unlock(&g_probe_mu);
    return 0;
}

/* ---------- Idle upstream connections ---------- */
#ifndef MSG_DONTWAIT
#define MSG_DONTWAIT 0x80 /* hidden by the SDK headers under _POSIX_C_SOURCE */
#endif
#define SB_POOL_SLOTS 24
#define SB_POOL_TTL_MS 45000u /* new connections are what download servers refuse first */
static struct {
    SbConn *c;
    ParsedUrl u;
    uint64_t at;
} g_pool[SB_POOL_SLOTS];
static pthread_mutex_t g_pool_mu = PTHREAD_MUTEX_INITIALIZER;

static void conn_free(SbConn *c) {
    if (c) { conn_close(c); free(c); }
}

static SbConn *pool_take(const ParsedUrl *u) {
    SbConn *found = NULL, *dead[SB_POOL_SLOTS];
    int ndead = 0;
    uint64_t now = now_ms();
    pthread_mutex_lock(&g_pool_mu);
    for (int i = 0; i < SB_POOL_SLOTS; i++) {
        if (!g_pool[i].c) continue;
        if (now - g_pool[i].at > SB_POOL_TTL_MS) {
            dead[ndead++] = g_pool[i].c;
            g_pool[i].c = NULL;
        } else if (!found && strcmp(g_pool[i].u.host, u->host) == 0 && strcmp(g_pool[i].u.port, u->port) == 0 &&
                   strcasecmp(g_pool[i].u.scheme, u->scheme) == 0) {
            found = g_pool[i].c;
            g_pool[i].c = NULL;
        }
    }
    pthread_mutex_unlock(&g_pool_mu);
    for (int i = 0; i < ndead; i++) conn_free(dead[i]);
    if (found) {
        char x;
        ssize_t n = recv(found->fd, &x, 1, MSG_PEEK | MSG_DONTWAIT);
        /* 0 = closed by the server. Waiting bytes are only fine for TLS tickets. */
        if (n == 0 || (n > 0 && !found->use_tls)) { conn_free(found); found = NULL; }
    }
    return found;
}

static void pool_put(SbConn *c, const ParsedUrl *u) {
    pthread_mutex_lock(&g_pool_mu);
    for (int i = 0; i < SB_POOL_SLOTS; i++) {
        if (!g_pool[i].c) {
            g_pool[i].c = c;
            g_pool[i].u = *u;
            g_pool[i].at = now_ms();
            pthread_mutex_unlock(&g_pool_mu);
            return;
        }
    }
    pthread_mutex_unlock(&g_pool_mu);
    conn_free(c);
}

/* Where a download goes. One request covers several chunks: servers count
 * requests, and a big remux in 2 MiB pieces is hundreds of them a minute. */
typedef struct Sink {
    /* Room for the byte at `off`. */
    uint8_t *(*at)(struct Sink *k, size_t off, size_t *room);
    /* Called as bytes arrive, so a reader can use them at once. */
    void (*progress)(struct Sink *k, size_t have);
    /* Nobody needs the rest: `left` bytes are still to come. */
    int (*drop)(struct Sink *k, size_t left);
} Sink;

static int fetch_once(const ParsedUrl *orig, int64_t start, int64_t end, Sink *sink, size_t *out_len, size_t base) {
    size_t want = (size_t)(end - start + 1);
    *out_len = 0;
    ParsedUrl cur = *orig;
    uint64_t t0 = now_ms();
    int allow_pool = 1;

    for (int hop = 0; hop <= SB_MAX_REDIRECTS; hop++) {
        SbConn *c = allow_pool ? pool_take(&cur) : NULL;
        int reused = c != NULL;
        pthread_mutex_lock(&g_stat_mu);
        if (reused) g_conn_again++; else g_conn_new++;
        uint64_t made = g_conn_new, again = g_conn_again;
        pthread_mutex_unlock(&g_stat_mu);
        if ((made + again) % 100 == 0)
            sb_log("connections: new=%llu used again=%llu t=%llus", (unsigned long long)made, (unsigned long long)again, (unsigned long long)(now_ms() / 1000));
        if (!c) {
            c = (SbConn *)calloc(1, sizeof(*c));
            if (!c) return -1;
            if (conn_connect(c, &cur) != 0) {
                free(c);
                sb_log("fetch connect fail host=%s range=%lld-%lld", cur.host, (long long)start, (long long)end);
                return -2;
            }
        }

        char req[SB_URL_MAX + 1400];
        int rlen = snprintf(req, sizeof(req),
            "GET %s HTTP/1.1\r\n"
            "Host: %s\r\n%s"
            "Range: bytes=%lld-%lld\r\n"
            "Connection: keep-alive\r\n"
            "User-Agent: ps5-streambuf/%s\r\n\r\n",
            cur.path, cur.host_line, cur.login, (long long)start, (long long)end, SB_VERSION);
        char hdr[8192], left[8192];
        size_t lrem = 0;
        if (conn_send_all(c, req, (size_t)rlen) != 0 ||
            read_http_headers_conn(c, hdr, sizeof(hdr), left, &lrem) < 0) {
            conn_free(c);
            if (reused) { allow_pool = 0; hop--; continue; } /* it went stale: use a fresh one */
            sb_log("fetch no answer host=%s range=%lld-%lld", cur.host, (long long)start, (long long)end);
            return -1;
        }

        int code = parse_status_code(hdr);
        if (is_redirect(code)) {
            char loc[SB_URL_MAX];
            int ok = (get_header_val(hdr, "Location", loc, sizeof(loc)) == 0);
            conn_free(c);
            if (!ok) { sb_log("fetch redirect no Location code=%d host=%s", code, cur.host); return -1; }
            ParsedUrl next;
            if (resolve_redirect(&cur, loc, &next) != 0) return -1;
            cur = next;
            continue;
        }
        /* A 200 is the whole file from byte 0: only right when that was asked for. */
        if (code != 206 && !(code == 200 && start == 0)) {
            sb_log("fetch bad status=%d host=%s range=%lld-%lld", code, cur.host, (long long)start, (long long)end);
            conn_free(c);
            return -1;
        }
        char val[128];
        int keep = code == 206 && get_header_val(hdr, "Content-Length", val, sizeof(val)) == 0 &&
                   strtoll(val, NULL, 10) == (long long)want && lrem <= want;
        if (get_header_val(hdr, "Connection", val, sizeof(val)) == 0 && contains_ci(val, "close")) keep = 0;

        size_t got = 0, told = 0, from_left = 0;
        if (lrem > want) lrem = want;
        while (got < want && !g_stop) {
            if (sink->drop(sink, want - got)) break;
            size_t room = 0;
            uint8_t *dst = sink->at(sink, base + got, &room);
            if (room > want - got) room = want - got;
            ssize_t n;
            if (from_left < lrem) {
                n = (ssize_t)(room < lrem - from_left ? room : lrem - from_left);
                memcpy(dst, left + from_left, (size_t)n);
                from_left += (size_t)n;
            } else {
                n = conn_recv(c, dst, room);
            }
            if (n < 0) {
                sb_log("fetch recv err host=%s got=%zu/%zu", cur.host, got, want);
                break;
            }
            if (n == 0) break;
            __atomic_fetch_add(&g_down, (uint64_t)n, __ATOMIC_RELAXED);
            got += (size_t)n;
            if (got - told >= 65536u || got == want || (size_t)n == room) {
                told = got;
                sink->progress(sink, base + got);
            }
        }
        if (keep && got == want) pool_put(c, &cur);
        else conn_free(c);
        if (got == 0) {
            sb_log("fetch empty host=%s code=%d range=%lld-%lld", cur.host, code, (long long)start, (long long)end);
            return -1;
        }

        uint64_t dt = now_ms() - t0;
        if (dt > 1500 && got / dt < 2000) { /* under 16 Mbit/s */
            sb_log("fetch slow host=%s code=%d bytes=%zu ms=%llu reused=%d",
                   cur.host, code, got, (unsigned long long)dt, reused);
        }

        pthread_mutex_lock(&g_stat_mu);
        g_upstream_bytes += got;
        pthread_mutex_unlock(&g_stat_mu);

        *out_len = got;
        return 0;
    }
    sb_log("fetch too many redirects host=%s", cur.host);
    return -1;
}

/* Whole range or failure; a dropped connection continues where it stopped. */
static int fetch_range(const ParsedUrl *orig, int64_t start, int64_t end, Sink *sink) {
    size_t want = (size_t)(end - start + 1), have = 0;
    for (int tries = 0; tries < 3 && have < want && !g_stop && !sink->drop(sink, want - have); tries++) {
        size_t got = 0;
        int rc = fetch_once(orig, start + (int64_t)have, end, sink, &got, have);
        /* Nobody there: let the reader ask for a new link, often to another server. */
        if (rc == -2 && tries > 0) break;
        if (rc != 0) {
            struct timespec ts = {0, 150000000L};
            if (tries < 2) nanosleep(&ts, NULL);
            continue;
        }
        have += got;
    }
    return have == want ? 0 : -1;
}

/* ---------- 128 MiB LRU chunk cache ---------- */
typedef struct {
    int valid;
    int loading;
    int failed;
    uint64_t last_use;
    char url[SB_URL_MAX];
    int64_t chunk_idx;
    size_t len;
    uint8_t *data;
} CacheSlot;

static CacheSlot g_cache[SB_CACHE_SLOTS];
static uint64_t g_clock = 0;
static pthread_mutex_t g_cache_mu = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t g_cache_cv = PTHREAD_COND_INITIALIZER;

static int cache_init(void) {
    for (int i = 0; i < SB_CACHE_SLOTS; i++) {
        g_cache[i].data = (uint8_t *)malloc(SB_CHUNK_SIZE);
        if (!g_cache[i].data) return -1;
    }
    return 0;
}

/* Any slot for this chunk, including one whose download failed. */
static int cache_find(const char *url, int64_t chunk_idx) {
    for (int i = 0; i < SB_CACHE_SLOTS; i++) {
        if ((g_cache[i].valid || g_cache[i].loading || g_cache[i].failed) &&
            g_cache[i].chunk_idx == chunk_idx &&
            strcmp(g_cache[i].url, url) == 0) {
            return i;
        }
    }
    return -1;
}

static int cache_evict_pick(void) {
    int best = -1;
    uint64_t oldest = UINT64_MAX;
    for (int i = 0; i < SB_CACHE_SLOTS; i++) {
        if (g_cache[i].loading) continue;
        if (!g_cache[i].valid) return i;
        if (g_cache[i].last_use < oldest) {
            oldest = g_cache[i].last_use;
            best = i;
        }
    }
    return best;
}

#define SB_JOB_CHUNKS 8  /* 16 MiB in one request */
#define SB_AHEAD      24 /* chunks to have ready in front of the reader */
typedef struct {
    Sink sink; /* first: the callbacks get the job through it */
    ParsedUrl url;
    int64_t chunk_idx;
    int64_t total_size;
    int slots[SB_JOB_CHUNKS]; /* already marked as loading for this job */
    int count;
    int done; /* chunks handed over */
    uint64_t jump;
} FetchJob;

/* Downloads run in lanes. After a jump the old ones finish first, so their
 * connections are used again instead of opening as many new ones. */
#define SB_LANE_WAITERS 128
static pthread_mutex_t g_lane_mu = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t g_lane_cv = PTHREAD_COND_INITIALIZER;
static int g_lane_max = SB_DEFAULT_CONNS;
static int g_lane_busy = 0;
static int g_peeks = 0; /* looks at other places, part of g_lane_busy */
static const FetchJob *g_lane_wait[SB_LANE_WAITERS];
/* Under g_cache_mu. */
static volatile uint64_t g_jump = 0;
static int64_t g_jump_at = -1, g_jump_from = 0;
static char g_jump_url[SB_URL_MAX]; /* of the film that is read */

static int lane_is_next(const FetchJob *job) {
    for (int i = 0; i < SB_LANE_WAITERS; i++) {
        const FetchJob *o = g_lane_wait[i];
        if (!o || o == job) continue;
        if (o->jump > job->jump || (o->jump == job->jump && o->chunk_idx < job->chunk_idx)) return 0;
    }
    return 1;
}

static void lane_enter(const FetchJob *job) {
    pthread_mutex_lock(&g_lane_mu);
    int slot = -1;
    for (int i = 0; i < SB_LANE_WAITERS && slot < 0; i++)
        if (!g_lane_wait[i]) slot = i;
    if (slot >= 0) g_lane_wait[slot] = job;
    while (!g_stop && (g_lane_busy >= g_lane_max || !lane_is_next(job)))
        pthread_cond_wait(&g_lane_cv, &g_lane_mu);
    if (slot >= 0) g_lane_wait[slot] = NULL;
    g_lane_busy++;
    /* The next one may have a lane too. */
    pthread_cond_broadcast(&g_lane_cv);
    pthread_mutex_unlock(&g_lane_mu);
}

static void lane_leave(void) {
    pthread_mutex_lock(&g_lane_mu);
    g_lane_busy--;
    pthread_cond_broadcast(&g_lane_cv);
    pthread_mutex_unlock(&g_lane_mu);
}

static uint8_t *job_at(Sink *k, size_t off, size_t *room) {
    FetchJob *job = (FetchJob *)k;
    *room = SB_CHUNK_SIZE - off % SB_CHUNK_SIZE;
    return g_cache[job->slots[off / SB_CHUNK_SIZE]].data + off % SB_CHUNK_SIZE;
}

static void job_progress(Sink *k, size_t have) {
    FetchJob *job = (FetchJob *)k;
    int64_t size = job->total_size - job->chunk_idx * (int64_t)SB_CHUNK_SIZE;
    pthread_mutex_lock(&g_cache_mu);
    while (job->done < job->count) {
        CacheSlot *cs = &g_cache[job->slots[job->done]];
        size_t base = (size_t)job->done * SB_CHUNK_SIZE;
        size_t n = have > base ? have - base : 0;
        if (n > SB_CHUNK_SIZE) n = SB_CHUNK_SIZE;
        if (n > cs->len) cs->len = n;
        if (n < SB_CHUNK_SIZE && (int64_t)have < size) break;
        if (n == 0) break;
        cs->valid = 1;
        cs->loading = 0;
        job->done++;
    }
    pthread_cond_broadcast(&g_cache_cv);
    pthread_mutex_unlock(&g_cache_mu);
}

/* After a jump: a short rest is worth finishing (it keeps the connection),
 * a long one would hold up the new place. */
static int job_drop(Sink *k, size_t left) {
    return ((FetchJob *)k)->jump != g_jump && left > 2 * SB_CHUNK_SIZE;
}

static void *prefetch_worker(void *arg) {
    FetchJob *job = (FetchJob *)arg;
    int64_t start = job->chunk_idx * (int64_t)SB_CHUNK_SIZE;
    int64_t end = start + (int64_t)job->count * (int64_t)SB_CHUNK_SIZE - 1;
    if (end >= job->total_size) end = job->total_size - 1;

    lane_enter(job);
    int stale = job->jump != g_jump;
    int rc = stale ? -1 : fetch_range(&job->url, start, end, &job->sink);
    lane_leave();
    if (rc != 0) stale = stale || job->jump != g_jump;

    pthread_mutex_lock(&g_cache_mu);
    int failed = job->done < job->count;
    for (int i = job->done; i < job->count; i++) {
        CacheSlot *cs = &g_cache[job->slots[i]];
        cs->loading = 0;
        cs->valid = 0;
        cs->len = 0;
        /* Given up, not failed: forget it, so a reader asks again. */
        cs->failed = !stale;
        if (stale) { cs->url[0] = 0; cs->chunk_idx = -1; }
    }
    if (failed && !stale) {
        pthread_mutex_lock(&g_stat_mu);
        g_errors++;
        pthread_mutex_unlock(&g_stat_mu);
    }
    pthread_cond_broadcast(&g_cache_cv);
    pthread_mutex_unlock(&g_cache_mu);

    free(job);
    return NULL;
}

static int spawn_detached(void *(*fn)(void *), void *arg) {
    pthread_attr_t attr;
    pthread_attr_init(&attr);
    pthread_attr_setstacksize(&attr, 512u * 1024u);
    pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED);
    pthread_t th;
    int rc = pthread_create(&th, &attr, fn, arg);
    if (rc != 0) free(arg);
    pthread_attr_destroy(&attr);
    return rc;
}

/* Starts downloads for this chunk and the next ones. Slots are claimed here,
 * under the lock, so the reader can wait for them and read as they fill up.
 * After a jump the requests start small, so jumping on costs little. */
static void schedule_locked(const ParsedUrl *u, int64_t first, int64_t total_size) {
    int64_t total_chunks = (total_size + (int64_t)SB_CHUNK_SIZE - 1) / (int64_t)SB_CHUNK_SIZE;
    if (first < g_jump_at || first > g_jump_at + 1) {
        g_jump++;
        g_jump_from = first;
    }
    g_jump_at = first;
    snprintf(g_jump_url, sizeof(g_jump_url), "%s", u->raw);
    int64_t run = first - g_jump_from;
    int64_t ahead = first + (run < 1 ? 6 : run < 6 ? 14 : SB_AHEAD);
    if (ahead > total_chunks) ahead = total_chunks;
    int64_t ci = first;
    while (ci < ahead) {
        int have = cache_find(u->raw, ci);
        if (have >= 0 && !g_cache[have].failed) { ci++; continue; }
        int64_t d = ci - g_jump_from;
        int want = d < 2 ? 2 : d < 14 ? 4 : SB_JOB_CHUNKS;
        /* Whole requests only, or a moving reader would ask for crumbs. */
        if (ci != first && ci + want > ahead && ahead < total_chunks) break;
        FetchJob *job = (FetchJob *)calloc(1, sizeof(*job));
        if (!job) break;
        job->sink.at = job_at;
        job->sink.progress = job_progress;
        job->sink.drop = job_drop;
        job->url = *u;
        job->chunk_idx = ci;
        job->total_size = total_size;
        job->jump = g_jump;
        while (job->count < want && ci < total_chunks) {
            have = cache_find(u->raw, ci);
            if (have >= 0 && !g_cache[have].failed) break;
            int slot = have >= 0 ? have : cache_evict_pick();
            if (slot < 0) break;
            CacheSlot *cs = &g_cache[slot];
            cs->valid = 0;
            cs->loading = 1;
            cs->failed = 0;
            cs->chunk_idx = ci;
            cs->len = 0;
            cs->last_use = ++g_clock;
            snprintf(cs->url, sizeof(cs->url), "%s", u->raw);
            job->slots[job->count++] = slot;
            ci++;
        }
        if (job->count == 0) { free(job); break; }
        int slots[SB_JOB_CHUNKS], count = job->count;
        memcpy(slots, job->slots, sizeof(slots));
        if (spawn_detached(prefetch_worker, job) != 0) {
            for (int i = 0; i < count; i++) {
                g_cache[slots[i]].loading = 0;
                g_cache[slots[i]].failed = 1;
            }
            break;
        }
    }
}

/* A player that opens a file looks at its end next: there is the list of places to jump to. */
static void schedule_tail(const ParsedUrl *u, int64_t total_size) {
    int64_t total = (total_size + (int64_t)SB_CHUNK_SIZE - 1) / (int64_t)SB_CHUNK_SIZE;
    if (total < 16) return;
    pthread_mutex_lock(&g_cache_mu);
    FetchJob *job = cache_find(u->raw, total - 1) < 0 && cache_find(u->raw, total - 2) < 0 ? (FetchJob *)calloc(1, sizeof(*job)) : NULL;
    for (int64_t ci = total - 2; job && ci < total; ci++) {
        int slot = cache_evict_pick();
        if (slot < 0) break;
        CacheSlot *cs = &g_cache[slot];
        cs->valid = 0;
        cs->loading = 1;
        cs->failed = 0;
        cs->chunk_idx = ci;
        cs->len = 0;
        cs->last_use = ++g_clock;
        snprintf(cs->url, sizeof(cs->url), "%s", u->raw);
        job->slots[job->count++] = slot;
    }
    if (job && job->count == 0) { free(job); job = NULL; }
    if (job) {
        job->sink.at = job_at;
        job->sink.progress = job_progress;
        job->sink.drop = job_drop;
        job->url = *u;
        job->chunk_idx = total - 2;
        job->total_size = total_size;
        job->jump = g_jump;
        int slots[SB_JOB_CHUNKS], count = job->count;
        memcpy(slots, job->slots, sizeof(slots));
        if (spawn_detached(prefetch_worker, job) != 0)
            for (int i = 0; i < count; i++) { g_cache[slots[i]].loading = 0; g_cache[slots[i]].failed = 1; }
    }
    pthread_mutex_unlock(&g_cache_mu);
}

/* Copies what is there of a chunk from `coff` on, waiting for the first bytes. */
static int read_chunk(const ParsedUrl *u, int64_t chunk_idx, size_t coff, int64_t total_size,
                      uint8_t *out_buf, size_t cap, size_t *out_len) {
    int waited = 0;
    pthread_mutex_lock(&g_cache_mu);
    schedule_locked(u, chunk_idx, total_size);
    while (!g_stop) {
        int idx = cache_find(u->raw, chunk_idx);
        if (idx < 0) {
            /* Every slot was busy, or a jump gave it up. */
            schedule_locked(u, chunk_idx, total_size);
            if (cache_find(u->raw, chunk_idx) < 0) pthread_cond_wait(&g_cache_cv, &g_cache_mu);
            waited = 1;
            continue;
        }
        CacheSlot *cs = &g_cache[idx];
        if ((cs->valid || cs->loading) && cs->len > coff) {
            size_t n = cs->len - coff;
            if (n > cap) n = cap;
            memcpy(out_buf, cs->data + coff, n);
            *out_len = n;
            cs->last_use = ++g_clock;
            pthread_mutex_unlock(&g_cache_mu);
            pthread_mutex_lock(&g_stat_mu);
            if (waited) g_cache_misses++; else g_cache_hits++;
            pthread_mutex_unlock(&g_stat_mu);
            return 0;
        }
        if (!cs->loading) break; /* failed, or the offset is past its end */
        waited = 1;
        pthread_cond_wait(&g_cache_cv, &g_cache_mu);
    }
    pthread_mutex_unlock(&g_cache_mu);
    return -1;
}

static void send_json(int cfd, int code, const char *status, const char *json);

/* A look at another place, for the pictures while the bar is moved. It is not a jump: nothing
 * is given up for it, nothing is loaded ahead, and it takes no room from the reader. */
#define SB_PEEK_MAX (4 * 1024 * 1024)
typedef struct {
    Sink sink; /* first */
    int cfd;
    int gone;
    size_t len, sent;
    uint8_t *buf;
} Peek;

static uint8_t *peek_at(Sink *k, size_t off, size_t *room) {
    Peek *p = (Peek *)k;
    *room = p->len - off;
    return p->buf + off;
}

static void peek_progress(Sink *k, size_t have) {
    Peek *p = (Peek *)k;
    if (!p->gone && have > p->sent && send_all_fd(p->cfd, p->buf + p->sent, have - p->sent) != 0) p->gone = 1;
    p->sent = have;
}

/* A short rest is read even when nobody listens any more: it keeps the connection. */
static int peek_drop(Sink *k, size_t left) { return g_stop || (((Peek *)k)->gone && left > 1024 * 1024); }

/* A look counts as one of the connections. `idle`: only when the reader needs none. 0 when it may go on. */
static int peek_enter(int idle) {
    int64_t waited = 0;
    pthread_mutex_lock(&g_lane_mu);
    for (;;) {
        int waiting = 0;
        for (int i = 0; idle && i < SB_LANE_WAITERS; i++) waiting += g_lane_wait[i] != NULL;
        if (g_peeks == 0 && (idle ? g_lane_busy == 0 && !waiting : g_lane_busy < g_lane_max)) break;
        if (g_stop || waited >= (idle ? 2500 : 8000)) { pthread_mutex_unlock(&g_lane_mu); return -1; }
        pthread_mutex_unlock(&g_lane_mu);
        struct timespec ts = {0, 10000000L};
        nanosleep(&ts, NULL);
        waited += 10;
        pthread_mutex_lock(&g_lane_mu);
    }
    g_peeks++;
    g_lane_busy++;
    pthread_mutex_unlock(&g_lane_mu);
    return 0;
}

static void peek_leave(void) {
    pthread_mutex_lock(&g_lane_mu);
    g_peeks--;
    g_lane_busy--;
    pthread_cond_broadcast(&g_lane_cv);
    pthread_mutex_unlock(&g_lane_mu);
}

/* `idle`: it has its line already, and a server that refuses is not asked a second time. */
static void serve_peek(int cfd, const ParsedUrl *u, int64_t pos, int64_t end, int idle) {
    Peek p;
    memset(&p, 0, sizeof(p));
    p.buf = (uint8_t *)malloc((size_t)(end - pos + 1));
    if (!p.buf) return;
    /* What the reader has already need not be asked for again. */
    while (pos <= end && !p.gone) {
        size_t off = (size_t)(pos % (int64_t)SB_CHUNK_SIZE), n = 0;
        pthread_mutex_lock(&g_cache_mu);
        int i = cache_find(u->raw, pos / (int64_t)SB_CHUNK_SIZE);
        if (i >= 0 && g_cache[i].valid && g_cache[i].len > off) {
            n = g_cache[i].len - off;
            if ((int64_t)n > end - pos + 1) n = (size_t)(end - pos + 1);
            memcpy(p.buf, g_cache[i].data + off, n);
        }
        pthread_mutex_unlock(&g_cache_mu);
        if (n == 0) break;
        if (send_all_fd(cfd, p.buf, n) != 0) p.gone = 1;
        pos += (int64_t)n;
    }
    if (pos <= end && !p.gone) {
        p.sink.at = peek_at;
        p.sink.progress = peek_progress;
        p.sink.drop = peek_drop;
        p.cfd = cfd;
        p.len = (size_t)(end - pos + 1);
        size_t got = 0;
        int rc = -1;
        if (idle) rc = fetch_once(u, pos, end, &p.sink, &got, 0);
        else if (peek_enter(0) == 0) {
            rc = fetch_range(u, pos, end, &p.sink);
            peek_leave();
        }
        if (rc != 0) sb_log("peek failed host=%s", u->host);
    }
    free(p.buf);
}

typedef struct {
    SbConn *c;
    char   *left;
    size_t  left_len;
    size_t  left_pos;
} BufReader;

static ssize_t br_read(BufReader *br, uint8_t *dst, size_t n) {
    if (br->left_pos < br->left_len) {
        size_t avail = br->left_len - br->left_pos;
        size_t cp = avail < n ? avail : n;
        memcpy(dst, br->left + br->left_pos, cp);
        br->left_pos += cp;
        return (ssize_t)cp;
    }
    return conn_recv(br->c, dst, n);
}

static int br_read_line(BufReader *br, char *line, size_t cap) {
    size_t i = 0;
    while (i + 1 < cap) {
        uint8_t ch = 0;
        ssize_t n = br_read(br, &ch, 1);
        if (n <= 0) return -1;
        if (ch == '\n') break;
        if (ch != '\r') line[i++] = (char)ch;
    }
    line[i] = '\0';
    return (int)i;
}

#define SB_FWD_MAX_BODY (1024u * 1024u)

/* Extra request data for /fetch (loopback clients only). `headers` holds
 * complete CRLF-terminated lines and may carry credentials: never log it. */
typedef struct {
    char    headers[6144];
    int     has_auth;
    char   *body;
    size_t  body_len;
} FwdReq;

static int peer_is_loopback(int fd) {
    struct sockaddr_in sa;
    socklen_t sl = sizeof(sa);
    memset(&sa, 0, sizeof(sa));
    if (getpeername(fd, (struct sockaddr *)&sa, &sl) != 0) return 0;
    return sa.sin_family == AF_INET && (ntohl(sa.sin_addr.s_addr) >> 24) == 127;
}

/* Collects X-Fwd-* headers. Returns -1 when they do not fit. */
static int fwd_collect(const char *hdr, FwdReq *f) {
    static const char *const names[] = { "Authorization", "apikey", "Content-Type", "Accept", "Prefer" };
    size_t used = 0;
    char val[4096], key[64];
    for (size_t i = 0; i < sizeof(names) / sizeof(names[0]); i++) {
        snprintf(key, sizeof(key), "X-Fwd-%s", names[i]);
        if (get_header_val(hdr, key, val, sizeof(val)) != 0 || !val[0]) continue;
        int n = snprintf(f->headers + used, sizeof(f->headers) - used, "%s: %s\r\n", names[i], val);
        if (n < 0 || (size_t)n >= sizeof(f->headers) - used) return -1;
        used += (size_t)n;
        if (i < 2) f->has_auth = 1;
    }
    return 0;
}

static void handle_fetch(int cfd, const char *method, const char *query, const FwdReq *fwd) {
    char raw_url[SB_URL_MAX];
    if (get_query_param(query, "url", raw_url, sizeof(raw_url)) != 0) {
        send_json(cfd, 400, "Bad Request", "{\"error\":\"missing url param\"}");
        return;
    }
    ParsedUrl cur;
    if (parse_url(raw_url, &cur) != 0) {
        send_json(cfd, 400, "Bad Request", "{\"error\":\"invalid url\"}");
        return;
    }
    if (strcasecmp(cur.scheme, "http") != 0 && strcasecmp(cur.scheme, "https") != 0) {
        send_json(cfd, 400, "Bad Request", "{\"error\":\"only http:// and https:// supported\"}");
        return;
    }

    uint64_t t0 = now_ms();
    int is_head = (strcmp(method, "HEAD") == 0);
    int has_auth = fwd && fwd->has_auth;
    char first_host[256];
    snprintf(first_host, sizeof(first_host), "%s", cur.host);
    if (has_auth && (strcasecmp(cur.scheme, "https") != 0 || !g_ca_loaded)) {
        /* Never send credentials in clear text or to an unverified server. */
        send_json(cfd, 502, "Bad Gateway", "{\"error\":\"secure connection unavailable\"}");
        return;
    }

    /* A new secure connection costs far more than the request itself, above all
     * when many start at once. Only GET may be sent again after a stale one. */
    int may_reuse = strcmp(method, "GET") == 0;
    for (int hop = 0; hop <= SB_MAX_REDIRECTS; hop++) {
        SbConn *c = may_reuse ? pool_take(&cur) : NULL;
        int reused = c != NULL;
        if (!c) c = (SbConn *)calloc(1, sizeof(*c));
        if (!c) {
            send_json(cfd, 500, "Internal Server Error", "{\"error\":\"oom\"}");
            return;
        }
        if (!reused && conn_connect(c, &cur) != 0) {
            free(c);
            sb_log("direct fetch connect fail host=%s", cur.host);
            pthread_mutex_lock(&g_stat_mu);
            g_errors++;
            pthread_mutex_unlock(&g_stat_mu);
            send_json(cfd, 502, "Bad Gateway", "{\"error\":\"upstream connect failed\"}");
            return;
        }

        set_timeouts(c->fd, 30); /* the app waits this long for slow add-ons */

        char req[SB_URL_MAX + 7168];
        char clen_line[64] = "";
        if (fwd && (fwd->body_len > 0 || strcmp(method, "POST") == 0)) {
            snprintf(clen_line, sizeof(clen_line), "Content-Length: %zu\r\n", fwd->body_len);
        }
        int rlen = snprintf(req, sizeof(req),
            "%s %s HTTP/1.1\r\n"
            "Host: %s\r\n%s"
            "%s%s"
            "Accept-Encoding: identity\r\n"
            "Connection: keep-alive\r\n"
            "User-Agent: ps5-streambuf/%s\r\n\r\n",
            method, cur.path, cur.host_line, has_auth ? "" : cur.login, fwd ? fwd->headers : "", clen_line, SB_VERSION);
        if (rlen < 0 || (size_t)rlen >= sizeof(req)) {
            conn_free(c);
            send_json(cfd, 400, "Bad Request", "{\"error\":\"request too large\"}");
            return;
        }
        if (conn_send_all(c, req, (size_t)rlen) != 0 ||
            (fwd && fwd->body_len > 0 && conn_send_all(c, fwd->body, fwd->body_len) != 0)) {
            if (reused) { conn_free(c); may_reuse = 0; hop--; continue; }
            conn_free(c);
            send_json(cfd, 502, "Bad Gateway", "{\"error\":\"upstream send failed\"}");
            return;
        }

        char hdr[8192], left[8192];
        size_t lrem = 0;
        if (read_http_headers_conn(c, hdr, sizeof(hdr), left, &lrem) < 0) {
            if (reused) { conn_free(c); may_reuse = 0; hop--; continue; }
            conn_free(c);
            send_json(cfd, 502, "Bad Gateway", "{\"error\":\"upstream header read failed\"}");
            return;
        }

        int code = parse_status_code(hdr);
        if (is_redirect(code)) {
            char loc[SB_URL_MAX];
            int ok = (get_header_val(hdr, "Location", loc, sizeof(loc)) == 0);
            conn_free(c);
            if (!ok) {
                send_json(cfd, 502, "Bad Gateway", "{\"error\":\"redirect without Location\"}");
                return;
            }
            ParsedUrl next;
            if (resolve_redirect(&cur, loc, &next) != 0) {
                send_json(cfd, 502, "Bad Gateway", "{\"error\":\"invalid redirect\"}");
                return;
            }
            if (fwd && (fwd->has_auth || fwd->body_len > 0) &&
                (strcasecmp(next.host, first_host) != 0 || strcasecmp(next.scheme, "https") != 0)) {
                /* Credentials and bodies stay with the server they were meant for. */
                send_json(cfd, 502, "Bad Gateway", "{\"error\":\"cross-host redirect refused\"}");
                return;
            }
            cur = next;
            continue;
        }

        char ctype[128] = "application/octet-stream";
        (void)get_header_val(hdr, "Content-Type", ctype, sizeof(ctype));
        char val[128];
        int chunked = (get_header_val(hdr, "Transfer-Encoding", val, sizeof(val)) == 0 &&
                       contains_ci(val, "chunked"));
        int64_t cl = -1;
        if (!chunked && get_header_val(hdr, "Content-Length", val, sizeof(val)) == 0) {
            cl = strtoll(val, NULL, 10);
        }

        if (is_head) {
            conn_free(c);
            char resp[512];
            int n;
            if (cl >= 0) {
                n = snprintf(resp, sizeof(resp),
                    "HTTP/1.1 %d OK\r\n"
                    "Content-Type: %s\r\n"
                    "Content-Length: %lld\r\n"
                    "Connection: close\r\n\r\n",
                    code > 0 ? code : 502, ctype, (long long)cl);
            } else {
                n = snprintf(resp, sizeof(resp),
                    "HTTP/1.1 %d OK\r\n"
                    "Content-Type: %s\r\n"
                    "Connection: close\r\n\r\n",
                    code > 0 ? code : 502, ctype);
            }
            send_all_fd(cfd, resp, (size_t)n);
            return;
        }

        if (cl > (int64_t)SB_FETCH_MAX_BYTES) {
            conn_free(c);
            send_json(cfd, 413, "Payload Too Large", "{\"error\":\"response exceeds 16MB fetch cap\"}");
            return;
        }

        size_t cap = (cl > 0 && cl <= (int64_t)SB_FETCH_MAX_BYTES) ? (size_t)cl : 65536u;
        size_t len = 0;
        uint8_t *body = (uint8_t *)malloc(cap ? cap : 1u);
        if (!body) {
            conn_free(c);
            send_json(cfd, 500, "Internal Server Error", "{\"error\":\"oom\"}");
            return;
        }

        BufReader br = { c, left, lrem, 0 };
        int whole = 0;
        if (code == 204 || code == 304) { cl = 0; chunked = 0; } /* these never have a body */
        if (chunked) {
            char line[64];
            while (len < SB_FETCH_MAX_BYTES && br_read_line(&br, line, sizeof(line)) >= 0) {
                unsigned long chunk_sz = strtoul(line, NULL, 16);
                if (chunk_sz == 0) {
                    whole = br_read_line(&br, line, sizeof(line)) == 0;
                    break;
                }
                if (chunk_sz > SB_FETCH_MAX_BYTES - len) chunk_sz = SB_FETCH_MAX_BYTES - len;
                if (len + chunk_sz > cap) {
                    size_t ncap = cap;
                    while (ncap < len + chunk_sz) ncap *= 2u;
                    if (ncap > SB_FETCH_MAX_BYTES) ncap = SB_FETCH_MAX_BYTES;
                    uint8_t *nb = (uint8_t *)realloc(body, ncap);
                    if (!nb) break;
                    body = nb;
                    cap = ncap;
                }
                size_t got = 0;
                while (got < chunk_sz) {
                    ssize_t r = br_read(&br, body + len + got, chunk_sz - got);
                    if (r <= 0) break;
                    got += (size_t)r;
                }
                len += got;
                if (got < chunk_sz) break;
                (void)br_read_line(&br, line, sizeof(line));
            }
        } else {
            size_t want = (cl >= 0) ? (size_t)cl : SB_FETCH_MAX_BYTES;
            while (len < want) {
                if (len == cap) {
                    if (cap >= SB_FETCH_MAX_BYTES) break;
                    size_t ncap = cap * 2u;
                    if (ncap > SB_FETCH_MAX_BYTES) ncap = SB_FETCH_MAX_BYTES;
                    uint8_t *nb = (uint8_t *)realloc(body, ncap);
                    if (!nb) break;
                    body = nb;
                    cap = ncap;
                }
                ssize_t r = br_read(&br, body + len, (want < cap ? want : cap) - len);
                if (r <= 0) break;
                len += (size_t)r;
            }
            whole = cl >= 0 && len == want;
        }
        if (whole && br.left_pos == br.left_len && strncmp(hdr, "HTTP/1.1", 8) == 0 &&
            !(get_header_val(hdr, "Connection", val, sizeof(val)) == 0 && contains_ci(val, "close")))
            pool_put(c, &cur);
        else
            conn_free(c);

        char resp[512];
        const char *reason = (code >= 200 && code < 300) ? "OK" :
                             (code == 404) ? "Not Found" : "Upstream";
        int n = snprintf(resp, sizeof(resp),
            "HTTP/1.1 %d %s\r\n"
            "Content-Type: %s\r\n"
            "Content-Length: %zu\r\n"
            "Connection: close\r\n\r\n",
            code > 0 ? code : 502, reason, ctype, len);
        send_all_fd(cfd, resp, (size_t)n);
        if (len > 0) send_all_fd(cfd, body, len);
        free(body);

        uint64_t dt = now_ms() - t0;
        if (code < 200 || code >= 300 || dt > 1500) {
            sb_log("direct fetch host=%s code=%d bytes=%zu ms=%llu",
                   cur.host, code, len, (unsigned long long)dt);
        }
        pthread_mutex_lock(&g_stat_mu);
        g_bytes_served += len;
        g_upstream_bytes += len;
        pthread_mutex_unlock(&g_stat_mu);
        return;
    }

    send_json(cfd, 502, "Bad Gateway", "{\"error\":\"too many redirects\"}");
}

/* ---------- HTTP client handler ---------- */
static void send_json(int cfd, int code, const char *status, const char *json) {
    char hdr[512];
    int n = snprintf(hdr, sizeof(hdr),
        "HTTP/1.1 %d %s\r\n"
        "Content-Type: application/json\r\n"
        "Content-Length: %zu\r\n"
        "Connection: close\r\n\r\n",
        code, status, strlen(json));
    send_all_fd(cfd, hdr, (size_t)n);
    send_all_fd(cfd, json, strlen(json));
}

/* ---- films on a connected drive ----------------------------------------
 * GET /files/list             the drives
 * GET /files/list?path=/mnt/usb0/Films
 * GET /files/list?subs=1&path=...   subtitle files too
 * GET /fonts                  fonts for the subtitles, new ones taken from a USB drive
 * GET /files/get?path=...     the file itself, with Range
 * Only for apps on this PS5, only below the drive folders, only reading. */
#define SB_FILES_MAX 4000

static int drive_path_ok(const char *p) {
    size_t i = 0;
    if (strncmp(p, SB_DRIVES "/usb", sizeof(SB_DRIVES "/usb") - 1) == 0) i = sizeof(SB_DRIVES "/usb") - 1;
    else if (strncmp(p, SB_DRIVES "/ext", sizeof(SB_DRIVES "/ext") - 1) == 0) i = sizeof(SB_DRIVES "/ext") - 1;
    else return 0;
    if (p[i] < '0' || p[i] > '9' || (p[i + 1] != '\0' && p[i + 1] != '/')) return 0;
    for (const char *s = p; (s = strstr(s, "/..")) != NULL; s += 3)
        if (s[3] == '\0' || s[3] == '/') return 0;
    return 1;
}

static int is_video_name(const char *n) {
    static const char *const ext[] = {"mkv", "mp4", "m4v", "mov", "webm", "ts", "m2ts", "mts", "avi", "flv", NULL};
    const char *dot = strrchr(n, '.');
    for (int i = 0; dot && ext[i]; i++)
        if (strcasecmp(dot + 1, ext[i]) == 0) return 1;
    return 0;
}

static int is_sub_name(const char *n) {
    static const char *const ext[] = {"srt", "vtt", "ass", "ssa", NULL};
    const char *dot = strrchr(n, '.');
    for (int i = 0; dot && ext[i]; i++)
        if (strcasecmp(dot + 1, ext[i]) == 0) return 1;
    return 0;
}

typedef struct { char *s; size_t len, cap; int bad; } Text;

static void text_add(Text *t, const char *s, size_t n) {
    if (t->bad) return;
    if (t->len + n + 1 > t->cap) {
        size_t cap = (t->cap ? t->cap * 2 : 65536) + n;
        char *ns = (char *)realloc(t->s, cap);
        if (!ns) { t->bad = 1; return; }
        t->s = ns;
        t->cap = cap;
    }
    memcpy(t->s + t->len, s, n);
    t->len += n;
    t->s[t->len] = '\0';
}

static int utf8_ok(const char *s) {
    const unsigned char *p = (const unsigned char *)s;
    while (*p) {
        int n = *p < 0x80 ? 0 : (*p >= 0xC2 && *p < 0xE0) ? 1 : (*p >= 0xE0 && *p < 0xF0) ? 2 : (*p >= 0xF0 && *p < 0xF5) ? 3 : -1;
        if (n < 0) return 0;
        p++;
        while (n-- > 0) if ((*p++ & 0xC0) != 0x80) return 0;
    }
    return 1;
}

static void text_item(Text *t, const char *name, int dir, long long size) {
    char num[64];
    text_add(t, t->s[t->len - 1] == '[' ? "{\"n\":\"" : ",{\"n\":\"", t->s[t->len - 1] == '[' ? 6 : 7);
    for (const char *c = name; *c; c++) {
        if (*c == '"' || *c == '\\') { text_add(t, "\\", 1); text_add(t, c, 1); }
        else if ((unsigned char)*c < 0x20) text_add(t, " ", 1);
        else text_add(t, c, 1);
    }
    int n = snprintf(num, sizeof(num), "\",\"d\":%s,\"s\":%lld}", dir ? "true" : "false", size);
    text_add(t, num, (size_t)n);
}

static int dir_has_entries(const char *path) {
    DIR *d = opendir(path);
    int any = 0;
    struct dirent *e;
    while (d && !any && (e = readdir(d)) != NULL) any = strcmp(e->d_name, ".") != 0 && strcmp(e->d_name, "..") != 0;
    if (d) closedir(d);
    return any;
}

static void files_list(int cfd, const char *path, int subs) {
    Text t = {0};
    int more = 0;
    text_add(&t, "{\"items\":[", 10);
    if (path[0] == '\0') {
        for (int i = 0; i < 16 && !t.bad; i++) {
            char p[64];
            snprintf(p, sizeof(p), "%s/%s%d", SB_DRIVES, i < 8 ? "usb" : "ext", i % 8);
            if (dir_has_entries(p)) text_item(&t, p + sizeof(SB_DRIVES), 1, 0);
        }
    } else {
        DIR *d = opendir(path);
        if (!d) {
            free(t.s);
            send_json(cfd, 404, "Not Found", "{\"error\":\"folder not found\"}");
            return;
        }
        int count = 0;
        struct dirent *e;
        while (!t.bad && (e = readdir(d)) != NULL) {
            char full[4096];
            struct stat st;
            if (e->d_name[0] == '.' || e->d_name[0] == '$' || strcasecmp(e->d_name, "System Volume Information") == 0) continue;
            if (!utf8_ok(e->d_name)) continue;
            if (snprintf(full, sizeof(full), "%s/%s", path, e->d_name) >= (int)sizeof(full) || stat(full, &st) != 0) continue;
            int dir = S_ISDIR(st.st_mode);
            if (!dir && !(S_ISREG(st.st_mode) && (is_video_name(e->d_name) || (subs && is_sub_name(e->d_name))))) continue;
            if (count++ >= SB_FILES_MAX) { more = 1; break; }
            text_item(&t, e->d_name, dir, dir ? 0 : (long long)st.st_size);
        }
        closedir(d);
    }
    text_add(&t, more ? "],\"more\":true}" : "],\"more\":false}", more ? 14 : 15);
    if (t.bad) send_json(cfd, 500, "Error", "{\"error\":\"out of memory\"}");
    else send_json(cfd, 200, "OK", t.s);
    free(t.s);
}

#ifndef SB_FONTS
#define SB_FONTS "/data/nuvio-rs/fonts"
#endif
#define SB_FONT_MAX   (32LL * 1024 * 1024)
#define SB_FONT_COUNT 40

static int is_font_name(const char *n) {
    const char *dot = strrchr(n, '.');
    return n[0] != '.' && strlen(n) < 120 && utf8_ok(n) && dot && (strcasecmp(dot, ".ttf") == 0 || strcasecmp(dot, ".otf") == 0);
}

/* Copies one font from a drive, unless it is there already. */
static void font_copy(const char *from, const char *to, long long size) {
    struct stat st;
    if (stat(to, &st) == 0 && (long long)st.st_size == size) return;
    int in = open(from, O_RDONLY), out = in >= 0 ? open(SB_FONTS "/.part", O_WRONLY | O_CREAT | O_TRUNC, 0666) : -1;
    char *buf = (char *)malloc(65536);
    long long left = size;
    while (in >= 0 && out >= 0 && buf && left > 0) {
        ssize_t r = read(in, buf, left < 65536 ? (size_t)left : 65536);
        if (r <= 0 || write(out, buf, (size_t)r) != r) break;
        left -= r;
    }
    free(buf);
    if (in >= 0) close(in);
    if (out >= 0) close(out);
    if (left != 0 || rename(SB_FONTS "/.part", to) != 0) (void)unlink(SB_FONTS "/.part");
}

/* GET /fonts: the fonts for subtitles. New ones come from the folder "fonts" of a USB drive. */
static void handle_fonts(int cfd) {
    Text t = {0};
    struct dirent *e;
    struct stat st;
    char dir[64], from[512], to[512];
    if (!peer_is_loopback(cfd)) { send_json(cfd, 403, "Forbidden", "{\"error\":\"loopback only\"}"); return; }
    mkdir("/data/nuvio-rs", 0777);
    mkdir(SB_FONTS, 0777);
    for (int i = 0, n = 0; i < 16; i++) {
        snprintf(dir, sizeof(dir), "%s/%s%d/fonts", SB_DRIVES, i < 8 ? "usb" : "ext", i % 8);
        DIR *d = opendir(dir);
        while (d && n < SB_FONT_COUNT && (e = readdir(d)) != NULL) {
            if (!is_font_name(e->d_name)) continue;
            snprintf(from, sizeof(from), "%s/%s", dir, e->d_name);
            snprintf(to, sizeof(to), "%s/%s", SB_FONTS, e->d_name);
            if (stat(from, &st) != 0 || !S_ISREG(st.st_mode) || st.st_size <= 0 || st.st_size > SB_FONT_MAX) continue;
            font_copy(from, to, (long long)st.st_size);
            n++;
        }
        if (d) closedir(d);
    }
    text_add(&t, "{\"items\":[", 10);
    DIR *d = opendir(SB_FONTS);
    for (int n = 0; d && n < SB_FONT_COUNT && !t.bad && (e = readdir(d)) != NULL;) {
        if (!is_font_name(e->d_name)) continue;
        snprintf(to, sizeof(to), "%s/%s", SB_FONTS, e->d_name);
        if (stat(to, &st) != 0 || !S_ISREG(st.st_mode)) continue;
        text_item(&t, e->d_name, 0, (long long)st.st_size);
        n++;
    }
    if (d) closedir(d);
    text_add(&t, "]}", 2);
    if (t.bad) send_json(cfd, 500, "Error", "{\"error\":\"out of memory\"}");
    else send_json(cfd, 200, "OK", t.s);
    free(t.s);
}

/* "bytes=a-b", "bytes=a-" or "bytes=-n". 0 none, 1 good, -1 outside the file. */
static int parse_range(const char *hdr, int64_t total, int64_t *start, int64_t *end) {
    char r[128];
    *start = 0;
    *end = total - 1;
    if (get_header_val(hdr, "Range", r, sizeof(r)) != 0 || strncasecmp(r, "bytes=", 6) != 0) return 0;
    const char *spec = r + 6, *dash = strchr(spec, '-');
    if (!dash) return 0;
    if (spec[0] == '-') {
        int64_t n = strtoll(spec + 1, NULL, 10);
        *start = total > n ? total - n : 0;
    } else {
        *start = strtoll(spec, NULL, 10);
        if (dash[1] != '\0') *end = strtoll(dash + 1, NULL, 10);
    }
    if (*end >= total) *end = total - 1;
    return (*start < 0 || *start >= total || *end < *start) ? -1 : 1;
}

#define SB_TRAILER "/data/nuvio-rs/trailer.ts"
#define SB_TRAILER_END "/data/nuvio-rs/trailer.end"

/* Empty transport packets, for the part a trailer does not need. */
static void null_packets(uint8_t *b, size_t n, int64_t pos) {
    static const uint8_t head[4] = {0x47, 0x1F, 0xFF, 0x10};
    for (size_t i = 0; i < n; i++) {
        int at = (int)((pos + (int64_t)i) % 188);
        b[i] = at < 4 ? head[at] : 0xFF;
    }
}

/* `grow` > 0: the size of a file that is still being written. */
static void files_get(int cfd, const char *method, const char *hdr, const char *path, int64_t grow) {
    struct stat st;
    int fd = open(path, O_RDONLY);
    if (fd < 0 || fstat(fd, &st) != 0 || !S_ISREG(st.st_mode) || !(is_video_name(path) || is_sub_name(path)) || st.st_size <= 0) {
        sb_log("file not opened errno=%d", errno);
        if (fd >= 0) close(fd);
        send_json(cfd, 404, "Not Found", "{\"error\":\"file not found\"}");
        return;
    }
    int64_t total = grow > (int64_t)st.st_size ? grow : (int64_t)st.st_size, pos, end;
    int waited = 0;
    int part = parse_range(hdr, total, &pos, &end);
    if (part < 0) {
        close(fd);
        send_json(cfd, 416, "Range Not Satisfiable", "{\"error\":\"bad range\"}");
        return;
    }
    char resp[512], range[128] = "";
    if (part) snprintf(range, sizeof(range), "Content-Range: bytes %lld-%lld/%lld\r\n", (long long)pos, (long long)end, (long long)total);
    int n = snprintf(resp, sizeof(resp),
        "HTTP/1.1 %s\r\nContent-Type: application/octet-stream\r\nAccept-Ranges: bytes\r\n%s"
        "Content-Length: %lld\r\nConnection: close\r\n\r\n",
        part ? "206 Partial Content" : "200 OK", range, (long long)(end - pos + 1));
    uint8_t *buf = (uint8_t *)malloc(SB_FILE_BLOCK);
    if (buf && send_all_fd(cfd, resp, (size_t)n) == 0 && strcmp(method, "HEAD") != 0) {
        while (pos <= end && !g_stop) {
            /* Whole blocks from the drive after the first read. */
            size_t want = SB_FILE_BLOCK - (size_t)(pos % SB_FILE_BLOCK);
            if ((int64_t)want > end - pos + 1) want = (size_t)(end - pos + 1);
            ssize_t r = pread(fd, buf, want, (off_t)pos);
            if (r < 0 && errno == EINTR) continue;
            if (r == 0 && grow > 0) {
                struct stat es;
                int done = stat(SB_TRAILER_END, &es) == 0 && es.st_size > 0;
                r = pread(fd, buf, want, (off_t)pos);
                if (r == 0 && done) {
                    null_packets(buf, want, pos);
                    r = (ssize_t)want;
                } else if (r == 0 && waited++ < 3000) {
                    struct timespec nap = {0, 20000000};
                    nanosleep(&nap, NULL);
                    continue;
                }
            }
            if (r > 0) waited = 0;
            if (r <= 0) {
                sb_log("drive read failed at %lld errno=%d", (long long)pos, r < 0 ? errno : 0);
                break;
            }
            if (send_all_fd(cfd, buf, (size_t)r) != 0) break; /* the player jumped or left */
            pos += r;
            pthread_mutex_lock(&g_stat_mu);
            g_bytes_served += (uint64_t)r;
            pthread_mutex_unlock(&g_stat_mu);
        }
    }
    free(buf);
    close(fd);
}

static void handle_files(int cfd, const char *method, const char *target, const char *query, const char *hdr) {
    char path[4096] = "";
    char subs[8] = "";
    int list = strcmp(target, "/files/list") == 0;
    int want_subs = get_query_param(query, "subs", subs, sizeof(subs)) == 0 && subs[0] == '1';
    int given = get_query_param(query, "path", path, sizeof(path)) == 0 && path[0] != '\0';
    if (!peer_is_loopback(cfd)) send_json(cfd, 403, "Forbidden", "{\"error\":\"loopback only\"}");
    else if (!list && strcmp(path, SB_TRAILER) == 0) {
        char size[32] = "";
        int64_t grow = get_query_param(query, "total", size, sizeof(size)) == 0 ? strtoll(size, NULL, 10) : 0;
        files_get(cfd, method, hdr, path, grow > 0 && grow < 400000000 ? grow : 0);
    }
    else if (given ? !drive_path_ok(path) : !list) send_json(cfd, 403, "Forbidden", "{\"error\":\"not a drive\"}");
    else if (list) files_list(cfd, given ? path : "", want_subs);
    else files_get(cfd, method, hdr, path, 0);
}

/* Only programs on this console may ask. The port is closed to the network, and
 * this also turns away web pages opened in the console's browser. */
static int header_is_local(const char *hdr, const char *name) {
    size_t nlen = strlen(name);
    for (const char *p = strstr(hdr, "\r\n"); p; p = strstr(p, "\r\n")) {
        p += 2;
        if (strncasecmp(p, name, nlen) != 0 || p[nlen] != ':') continue;
        p += nlen + 1;
        while (*p == ' ' || *p == '\t') p++;
        if (strncasecmp(p, "http://", 7) == 0) p += 7;
        size_t n = strncasecmp(p, "127.0.0.1", 9) == 0 || strncasecmp(p, "localhost", 9) == 0 ? 9 : 0;
        return n > 0 && (p[n] == ':' || p[n] == '\r' || p[n] == '\0' || p[n] == ' ');
    }
    return 1; /* not sent */
}

#include "update.h"

static void *handle_client(void *arg) {
    int cfd = *(int *)arg;
    free(arg);
    set_timeouts(cfd, 30);
    int one = 1;
    setsockopt(cfd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof(one));

    SbConn cc;
    memset(&cc, 0, sizeof(cc));
    cc.fd = cfd;
    cc.use_tls = 0;

    char hdr[SB_REQ_MAX], left[SB_REQ_MAX];
    size_t lrem = 0;
    if (read_http_headers_conn(&cc, hdr, sizeof(hdr), left, &lrem) < 0) {
        close(cfd);
        return NULL;
    }

    char method[16] = {0}, target[SB_TARGET_MAX] = {0};
    if (sscanf(hdr, "%15s %16383s", method, target) != 2) {
        send_json(cfd, 400, "Bad Request", "{\"error\":\"bad request\"}");
        close(cfd);
        return NULL;
    }

    if (!header_is_local(hdr, "Host") || !header_is_local(hdr, "Origin")) {
        send_json(cfd, 403, "Forbidden", "{\"error\":\"this console only\"}");
        close(cfd);
        return NULL;
    }

    char *q = strchr(target, '?');
    char query[SB_TARGET_MAX] = {0};
    if (q) {
        snprintf(query, sizeof(query), "%s", q + 1);
        *q = '\0';
    }

    /* Only the app asks for these: it is open. */
    if (strcmp(target, "/health") == 0 || strcmp(target, "/update") == 0) __atomic_store_n(&g_up_seen, 1, __ATOMIC_RELAXED);

    if (strcmp(target, "/health") == 0) {
        char body[640];
        pthread_mutex_lock(&g_stat_mu);
        snprintf(body, sizeof(body),
            "{\"ok\":true,\"version\":\"%s\",\"port\":%d,\"tls\":%s,\"ca_loaded\":%s,"
            "\"chunk_mb\":%u,\"cache_slots\":%d,\"cache_mb\":%u,\"default_conns\":%d,"
            "\"requests\":%llu,\"cache_hits\":%llu,\"cache_misses\":%llu,"
            "\"bytes_served\":%llu,\"upstream_bytes\":%llu,\"errors\":%llu}",
            SB_VERSION, SB_PORT, g_rng_ready ? "true" : "false", g_ca_loaded ? "true" : "false",
            (unsigned)(SB_CHUNK_SIZE / 1048576),
            SB_CACHE_SLOTS, (unsigned)((SB_CACHE_SLOTS * SB_CHUNK_SIZE) / 1048576),
            SB_DEFAULT_CONNS,
            (unsigned long long)g_requests,
            (unsigned long long)g_cache_hits,
            (unsigned long long)g_cache_misses,
            (unsigned long long)g_bytes_served,
            (unsigned long long)g_upstream_bytes,
            (unsigned long long)g_errors);
        pthread_mutex_unlock(&g_stat_mu);
        send_json(cfd, 200, "OK", body);
        close(cfd);
        return NULL;
    }

    if (strcmp(target, "/ahead") == 0) {
        uint64_t ready = 0;
        pthread_mutex_lock(&g_cache_mu);
        /* Without the chunk that is being read: how much of it is left is not known here. */
        for (int64_t ci = g_jump_at + 1; g_jump_at >= 0; ci++) {
            int i = cache_find(g_jump_url, ci);
            if (i < 0 || g_cache[i].failed) break;
            ready += g_cache[i].len;
            if (!g_cache[i].valid) break;
        }
        pthread_mutex_unlock(&g_cache_mu);
        char body[96];
        snprintf(body, sizeof(body), "{\"ahead\":%llu,\"down\":%llu}", (unsigned long long)ready,
                 (unsigned long long)__atomic_load_n(&g_down, __ATOMIC_RELAXED));
        send_json(cfd, 200, "OK", body);
        close(cfd);
        return NULL;
    }

    if (strcmp(target, "/relaunch") == 0) {
        handle_relaunch(cfd, method);
        return NULL;
    }

    if (strcmp(target, "/fonts") == 0 && strcmp(method, "GET") == 0) {
        handle_fonts(cfd);
        close(cfd);
        return NULL;
    }

    if (strcmp(target, "/output") == 0) {
        handle_output(cfd, method, query);
        return NULL;
    }

    if (strcmp(target, "/update") == 0) {
        handle_update(cfd, method, query);
        return NULL;
    }

    if (strcmp(target, "/shutdown") == 0 && strcmp(method, "POST") == 0) {
        send_json(cfd, 200, "OK", "{\"ok\":true,\"stopping\":true}");
        close(cfd);
        g_stop = 1;
        if (g_listen_fd >= 0) {
            shutdown(g_listen_fd, SHUT_RDWR);
            close(g_listen_fd);
            g_listen_fd = -1;
        }
        return NULL;
    }

    if (strcmp(target, "/fetch") == 0 &&
        (strcmp(method, "POST") == 0 || strcmp(method, "DELETE") == 0 ||
         contains_ci(hdr, "\r\nX-Fwd-"))) {
        if (!peer_is_loopback(cfd)) {
            send_json(cfd, 403, "Forbidden", "{\"error\":\"loopback only\"}");
            close(cfd);
            return NULL;
        }
        FwdReq *fwd = (FwdReq *)calloc(1, sizeof(*fwd));
        char clv[32];
        long long want = 0;
        if (get_header_val(hdr, "Content-Length", clv, sizeof(clv)) == 0) want = strtoll(clv, NULL, 10);
        int ok = fwd != NULL && want >= 0 && want <= (long long)SB_FWD_MAX_BODY && fwd_collect(hdr, fwd) == 0;
        if (ok && want > 0) {
            fwd->body = (char *)malloc((size_t)want);
            ok = fwd->body != NULL;
            if (ok) {
                size_t have = lrem < (size_t)want ? lrem : (size_t)want;
                memcpy(fwd->body, left, have);
                while (have < (size_t)want) {
                    ssize_t r = conn_recv(&cc, fwd->body + have, (size_t)want - have);
                    if (r <= 0) break;
                    have += (size_t)r;
                }
                fwd->body_len = have;
                ok = have == (size_t)want;
            }
        }
        pthread_mutex_lock(&g_stat_mu);
        g_requests++;
        pthread_mutex_unlock(&g_stat_mu);
        if (ok) handle_fetch(cfd, method, query, fwd);
        else send_json(cfd, 400, "Bad Request", "{\"error\":\"bad forwarded request\"}");
        if (fwd) {
            if (fwd->body) {
                memset(fwd->body, 0, fwd->body_len);
                free(fwd->body);
            }
            memset(fwd, 0, sizeof(*fwd));
            free(fwd);
        }
        close(cfd);
        return NULL;
    }

    if (strcmp(target, "/fetch") == 0 &&
        (strcmp(method, "GET") == 0 || strcmp(method, "HEAD") == 0)) {
        pthread_mutex_lock(&g_stat_mu);
        g_requests++;
        pthread_mutex_unlock(&g_stat_mu);
        handle_fetch(cfd, method, query, NULL);
        close(cfd);
        return NULL;
    }

    if ((strcmp(target, "/files/list") == 0 || strcmp(target, "/files/get") == 0) &&
        (strcmp(method, "GET") == 0 || strcmp(method, "HEAD") == 0)) {
        pthread_mutex_lock(&g_stat_mu);
        g_requests++;
        pthread_mutex_unlock(&g_stat_mu);
        handle_files(cfd, method, target, query, hdr);
        close(cfd);
        return NULL;
    }

    if (strcmp(target, "/proxy") != 0 ||
        (strcmp(method, "GET") != 0 && strcmp(method, "HEAD") != 0)) {
        send_json(cfd, 404, "Not Found", "{\"error\":\"not found\"}");
        close(cfd);
        return NULL;
    }

    pthread_mutex_lock(&g_stat_mu);
    g_requests++;
    pthread_mutex_unlock(&g_stat_mu);

    char raw_url[SB_URL_MAX];
    if (get_query_param(query, "url", raw_url, sizeof(raw_url)) != 0) {
        send_json(cfd, 400, "Bad Request", "{\"error\":\"missing url param\"}");
        close(cfd);
        return NULL;
    }

    int conns = SB_DEFAULT_CONNS;
    char cstr[16];
    if (get_query_param(query, "conns", cstr, sizeof(cstr)) == 0) {
        conns = atoi(cstr);
        if (conns < 1) conns = 1;
        if (conns > SB_MAX_CONNS) conns = SB_MAX_CONNS;
    }

    ParsedUrl u;
    if (parse_url(raw_url, &u) != 0) {
        send_json(cfd, 400, "Bad Request", "{\"error\":\"invalid url\"}");
        close(cfd);
        return NULL;
    }
    if (strcasecmp(u.scheme, "http") != 0 && strcasecmp(u.scheme, "https") != 0) {
        send_json(cfd, 400, "Bad Request", "{\"error\":\"only http:// and https:// supported\"}");
        close(cfd);
        return NULL;
    }

    MetaInfo meta;
        if (probe_cached(&u, &meta) != 0 || meta.total_size <= 0 || !meta.accept_ranges) {
            sb_log("probe failed scheme=%s host=%s port=%s total=%lld accept_ranges=%d",
                   u.scheme, u.host, u.port, (long long)meta.total_size, meta.accept_ranges);
            pthread_mutex_lock(&g_stat_mu);
            g_errors++;
            pthread_mutex_unlock(&g_stat_mu);
            send_json(cfd, 502, "Bad Gateway", "{\"error\":\"upstream probe failed or no range support\"}");
            close(cfd);
            return NULL;
        }

    /* Cache & fetch against the resolved final URL (after redirects!) */
    ParsedUrl fetch_u = meta.final_url;

    int64_t r_start = 0, r_end = meta.total_size - 1;
    int is_partial = 0;
    char rhdr[128];
    if (get_header_val(hdr, "Range", rhdr, sizeof(rhdr)) == 0 &&
        strncasecmp(rhdr, "bytes=", 6) == 0) {
        const char *spec = rhdr + 6;
        const char *dash = strchr(spec, '-');
        if (dash) {
            is_partial = 1;
            if (spec[0] != '-') {
                r_start = strtoll(spec, NULL, 10);
                if (dash[1] != '\0') r_end = strtoll(dash + 1, NULL, 10);
            } else {
                int64_t suffix = strtoll(dash + 1, NULL, 10);
                r_start = meta.total_size > suffix ? meta.total_size - suffix : 0;
            }
        }
    }
    if (r_start < 0 || r_start >= meta.total_size || r_end < r_start) {
        send_json(cfd, 416, "Range Not Satisfiable", "{\"error\":\"bad range\"}");
        close(cfd);
        return NULL;
    }
    if (r_end >= meta.total_size) r_end = meta.total_size - 1;
    char peek[8];
    int is_peek = is_partial && get_query_param(query, "peek", peek, sizeof(peek)) == 0 && (peek[0] == '1' || peek[0] == '2');
    int is_idle = is_peek && peek[0] == '2';
    if (is_peek && r_end - r_start >= SB_PEEK_MAX) r_end = r_start + SB_PEEK_MAX - 1;
    int64_t content_len = r_end - r_start + 1;

    if (is_idle && peek_enter(1) != 0) {
        send_json(cfd, 503, "Busy", "{\"error\":\"the reader goes first\"}");
        close(cfd);
        return NULL;
    }

    char resp[1024];
    int n;
    if (is_partial) {
        n = snprintf(resp, sizeof(resp),
            "HTTP/1.1 206 Partial Content\r\n"
            "Content-Type: %s\r\n"
            "Accept-Ranges: bytes\r\n"
            "Content-Range: bytes %lld-%lld/%lld\r\n"
            "Content-Length: %lld\r\n"
            "Connection: close\r\n\r\n",
            meta.content_type, (long long)r_start, (long long)r_end,
            (long long)meta.total_size, (long long)content_len);
    } else {
        n = snprintf(resp, sizeof(resp),
            "HTTP/1.1 200 OK\r\n"
            "Content-Type: %s\r\n"
            "Accept-Ranges: bytes\r\n"
            "Content-Length: %lld\r\n"
            "Connection: close\r\n\r\n",
            meta.content_type, (long long)content_len);
    }
    if (send_all_fd(cfd, resp, (size_t)n) != 0 || strcmp(method, "HEAD") == 0) {
        if (is_idle) peek_leave();
        close(cfd);
        return NULL;
    }

    if (is_peek) {
        serve_peek(cfd, &fetch_u, r_start, r_end, is_idle);
        if (is_idle) peek_leave();
        close(cfd);
        return NULL;
    }

    uint8_t *work = (uint8_t *)malloc(SB_CHUNK_SIZE);
    if (!work) {
        close(cfd);
        return NULL;
    }

    pthread_mutex_lock(&g_lane_mu);
    g_lane_max = conns;
    pthread_mutex_unlock(&g_lane_mu);

    int64_t pos = r_start;
    int renewed = 0;
    int tail = r_start == 0;
    while (pos <= r_end && !g_stop) {
        int64_t ci = pos / (int64_t)SB_CHUNK_SIZE;
        size_t coff = (size_t)(pos % (int64_t)SB_CHUNK_SIZE);
        size_t clen = 0;

        if (read_chunk(&fetch_u, ci, coff, meta.total_size, work, SB_CHUNK_SIZE / 2, &clen) != 0) {
            /* The resolved link may have expired: resolve it again, once. */
            int64_t size = meta.total_size;
            probe_forget(u.raw);
            int fresh = 0;
            while (!fresh && renewed < 4 && !g_stop) {
                if (renewed++ > 0) {
                    struct timespec ts = {2, 0};
                    nanosleep(&ts, NULL);
                }
                char x;
                if (recv(cfd, &x, 1, MSG_PEEK | MSG_DONTWAIT) == 0) break; /* the player left */
                fresh = probe_cached(&u, &meta) == 0 && meta.total_size == size;
            }
            if (fresh) {
                fetch_u = meta.final_url;
                sb_log("link renewed host=%s try=%d", fetch_u.host, renewed);
                continue;
            }
            sb_log("chunk fetch failed idx=%lld host=%s", (long long)ci, fetch_u.host);
            break;
        }
        if (tail) { tail = 0; schedule_tail(&fetch_u, meta.total_size); }
        int64_t remain = r_end - pos + 1;
        size_t to_send = (int64_t)clen < remain ? clen : (size_t)remain;
        if (send_all_fd(cfd, work, to_send) != 0) {
            break;
        }
        renewed = 0;
        pos += (int64_t)to_send;
        pthread_mutex_lock(&g_stat_mu);
        g_bytes_served += to_send;
        pthread_mutex_unlock(&g_stat_mu);
    }

    free(work);
    close(cfd);
    return NULL;
}

/* Opens the port. After rest mode or a lost network the old one can be dead. */
static int open_listener(void) {
    int lfd = socket(AF_INET, SOCK_STREAM, 0);
    if (lfd < 0) return -1;
    int one = 1;
    setsockopt(lfd, SOL_SOCKET, SO_REUSEADDR, &one, sizeof(one));
    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(0x7f000001u) /* 127.0.0.1 */;
    addr.sin_port = htons(SB_PORT);
    if (bind(lfd, (struct sockaddr *)&addr, sizeof(addr)) != 0 || listen(lfd, 32) != 0) {
        int e = errno;
        close(lfd);
        errno = e;
        return -1;
    }
    return lfd;
}

/* accept() failed. Never spin: this runs with system rights, and a busy loop
 * here makes the whole console sluggish. */
static void listener_failed(int *fails) {
    int e = errno;
    if (*fails == 0) sb_log("accept failed errno=%d", e);
    struct timespec rest = { .tv_sec = *fails < 5 ? 0 : 1, .tv_nsec = *fails < 5 ? 100000000L : 0 };
    nanosleep(&rest, NULL);
    if (++*fails < 5 || e == EMFILE || e == ENFILE || g_stop) return;
    if (g_listen_fd >= 0) { close(g_listen_fd); g_listen_fd = -1; }
    int fd = open_listener();
    if (fd < 0) return;
    g_listen_fd = fd;
    *fails = 0;
    sb_log("port %d opened again", SB_PORT);
}

int main(void) {
    signal(SIGPIPE, SIG_IGN);
    mkdir("/data/streambuf", 0777);
    struct stat old_log;
    if (stat(SB_LOG_PATH, &old_log) == 0 && old_log.st_size > 4 * 1024 * 1024) (void)rename(SB_LOG_PATH, SB_LOG_PATH ".old");
    g_log_fp = fopen(SB_LOG_PATH, "a");

    if (tls_global_init() != 0) {
        sb_log("tls_global_init failed");
        return 1;
    }
    if (cache_init() != 0) {
        sb_log("cache_init failed (need %u MB)",
               (unsigned)((SB_CACHE_SLOTS * SB_CHUNK_SIZE) / 1048576));
        return 1;
    }

    g_listen_fd = open_listener();
    if (g_listen_fd < 0) {
        sb_log("port :%d failed errno=%d", SB_PORT, errno);
        return 1;
    }
    sb_log("ready v%s on 127.0.0.1:%d (tls=on ca=%d chunk=%uMB cache=%uMB default_conns=%d)",
           SB_VERSION, SB_PORT, g_ca_loaded,
           (unsigned)(SB_CHUNK_SIZE / 1048576),
           (unsigned)((SB_CACHE_SLOTS * SB_CHUNK_SIZE) / 1048576),
           SB_DEFAULT_CONNS);

    /* The app reads this line in the file to see which version it ships. */
    sb_log("NUVIO_HELPER_VERSION=" SB_VERSION ";");

    int fails = 0;
    while (!g_stop) {
        struct sockaddr_in ca;
        socklen_t calen = sizeof(ca);
        int cfd = accept(g_listen_fd, (struct sockaddr *)&ca, &calen);
        if (cfd < 0) {
            if (g_stop) break;
            if (errno != EINTR) listener_failed(&fails);
            continue;
        }
        fails = 0;
        int *arg = (int *)malloc(sizeof(int));
        if (!arg) { close(cfd); continue; }
        *arg = cfd;
        if (spawn_detached(handle_client, arg) != 0) close(cfd);
    }

    /* Never in the middle of replacing the files of the app. */
    for (int i = 0; i < 100; i++) {
        pthread_mutex_lock(&g_up_mu);
        int now = strcmp(g_up.state, "install") == 0;
        pthread_mutex_unlock(&g_up_mu);
        if (!now) break;
        struct timespec w = {0, 200000000L};
        nanosleep(&w, NULL);
    }
    sb_log("stopped cleanly");
    if (g_log_fp) fclose(g_log_fp);
    return 0;
}
