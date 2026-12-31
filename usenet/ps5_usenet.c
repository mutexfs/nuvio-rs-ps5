/* ps5-usenet v0.1.0 — Standalone multi-connection NNTP-over-TLS -> HTTP Range streamer.
 * Runs on PS5 (127.0.0.1:8788). Reads credentials from /data/usenet/config.json (never logged).
 *
 * Endpoints:
 *   GET  /health
 *   GET  /ahead   what is ready in front of the reader, and what was downloaded so far
 *   POST /nzb          (raw NZB XML body -> returns stream_url)
 *   GET  /stream/<id>  (HEAD & Range: bytes=a-b, multi-conn NNTP prefetch + RAM LRU cache)
 *        ?peek=1: a look at another place. The reader's own pieces go first.
 *   POST /reload       (reload /data/usenet/config.json)
 *   POST /shutdown
 */
#define _POSIX_C_SOURCE 200809L
#define _DEFAULT_SOURCE

#include "nntp.h"
#include "nzb.h"
#include "rar.h"
#include "yenc.h"

#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netdb.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <pthread.h>
#include <signal.h>
#include <stdarg.h>
#include <stdint.h>
#include <ctype.h>
#include <dirent.h>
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
#include "mbedtls/error.h"
#include "mbedtls/ssl.h"
#include "mbedtls/x509_crt.h"
#include "psa/crypto.h"

#if !defined(MBEDTLS_THREADING_C) || !defined(MBEDTLS_THREADING_PTHREAD)
#error "build mbedtls with MBEDTLS_THREADING_C and MBEDTLS_THREADING_PTHREAD"
#endif

#define UN_VERSION      "0.8.5"
#define UN_PORT         8788
#define UN_CONF_PATH    "/data/usenet/config.json"
#define UN_LOG_PATH     "/data/usenet/usenet.log"
#define UN_SEG_STEP     (1024u * 1024u)          /* slot buffers grow in 1 MiB steps */
#define UN_MAX_SEG_BUF  (32u * 1024u * 1024u)    /* largest decoded article we accept */
#define UN_CACHE_BUDGET (192u * 1024u * 1024u)   /* total decoded cache, all slots */
#define UN_CACHE_SLOTS  96                    /* ~72 MiB decoded segment LRU cache */
#define UN_MAX_NZBS     8
#define UN_MAX_CONNS    16
#define UN_KEEP_CONNS   4                     /* stay logged in while the app is open */
#define UN_TAIL         3                     /* pieces at the end with the list of places */
#define UN_LISTS        30                    /* NZB files kept in UN_LIST_DIR */
#define UN_LIST_DIR     "/data/usenet/nzb"
#define UN_AHEAD_BYTES  (64u * 1024u * 1024u) /* asked for in front of the reader, at most */
#define UN_MAX_INDEXERS 4
#define UN_MAX_RESULTS  256
#define UN_MAX_REDIRECT 5

static pthread_mutex_t g_log_mu = PTHREAD_MUTEX_INITIALIZER;
static pthread_mutex_t g_stat_mu = PTHREAD_MUTEX_INITIALIZER;
static pthread_mutex_t g_cfg_mu = PTHREAD_MUTEX_INITIALIZER;
static FILE *g_log_fp = NULL;
static volatile int g_stop = 0;
static int g_listen_fd = -1;

static uint64_t g_requests = 0;
static uint64_t g_articles_ok = 0;
static uint64_t g_articles_err = 0;
static uint64_t g_bytes_served = 0;
static uint64_t g_down = 0; /* from the news server, while it arrives */

/* ---------- Config (never prints user/pass or API keys) ---------- */
typedef struct {
    char name[64];
    char url[512];
    char api_key[256];
} IndexerCfg;

typedef struct {
    int loaded;
    char host[256];
    char port[16];
    int use_tls;
    char user[256];
    char pass[256];
    int conns;
    IndexerCfg indexers[UN_MAX_INDEXERS];
    int indexer_count;
} UsenetConfig;

static UsenetConfig g_cfg;

static void un_log(const char *fmt, ...) {
    char buf[1024];
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(buf, sizeof(buf), fmt, ap);
    va_end(ap);

    pthread_mutex_lock(&g_log_mu);
    fprintf(stdout, "[usenet] %s\n", buf);
    fflush(stdout);
    if (g_log_fp) {
        fprintf(g_log_fp, "%s\n", buf);
        fflush(g_log_fp);
    }
    pthread_mutex_unlock(&g_log_mu);
}

/* Tiny JSON field extractors (zero external deps) */
static int json_get_str(const char *json, const char *key, char *dst, size_t dst_sz) {
    char pat[128];
    snprintf(pat, sizeof(pat), "\"%s\"", key);
    const char *p = strstr(json, pat);
    if (!p) return -1;
    p = strchr(p + strlen(pat), ':');
    if (!p) return -1;
    p++;
    while (*p == ' ' || *p == '\t' || *p == '\r' || *p == '\n') p++;
    if (*p != '"') return -1;
    p++;
    size_t j = 0;
    while (*p && *p != '"' && j + 1 < dst_sz) {
        if (*p == '\\' && p[1]) { p++; }
        dst[j++] = *p++;
    }
    dst[j] = '\0';
    return 0;
}

static int json_get_int(const char *json, const char *key, int def_val) {
    char pat[128];
    snprintf(pat, sizeof(pat), "\"%s\"", key);
    const char *p = strstr(json, pat);
    if (!p) return def_val;
    p = strchr(p + strlen(pat), ':');
    if (!p) return def_val;
    p++;
    while (*p == ' ' || *p == '\t' || *p == '\r' || *p == '\n') p++;
    return atoi(p);
}

static int json_get_bool(const char *json, const char *key, int def_val) {
    char pat[128];
    snprintf(pat, sizeof(pat), "\"%s\"", key);
    const char *p = strstr(json, pat);
    if (!p) return def_val;
    p = strchr(p + strlen(pat), ':');
    if (!p) return def_val;
    p++;
    while (*p == ' ' || *p == '\t' || *p == '\r' || *p == '\n') p++;
    if (strncmp(p, "true", 4) == 0) return 1;
    if (strncmp(p, "false", 5) == 0) return 0;
    return def_val;
}

static int load_config(void) {
    FILE *f = fopen(UN_CONF_PATH, "rb");
    if (!f) {
        pthread_mutex_lock(&g_cfg_mu);
        memset(&g_cfg, 0, sizeof(g_cfg));
        pthread_mutex_unlock(&g_cfg_mu);
        un_log("config not found at %s (waiting for user config)", UN_CONF_PATH);
        return -1;
    }
    char buf[4096];
    size_t n = fread(buf, 1, sizeof(buf) - 1, f);
    fclose(f);
    buf[n] = '\0';

    UsenetConfig c;
    memset(&c, 0, sizeof(c));
    int port_i = json_get_int(buf, "port", 563);
    snprintf(c.port, sizeof(c.port), "%d", port_i > 0 ? port_i : 563);
    c.use_tls = json_get_bool(buf, "tls", 1);
    c.conns = json_get_int(buf, "conns", 8);
    if (c.conns < 1) c.conns = 1;
    if (c.conns > UN_MAX_CONNS) c.conns = UN_MAX_CONNS;

    if (json_get_str(buf, "host", c.host, sizeof(c.host)) == 0 &&
        json_get_str(buf, "user", c.user, sizeof(c.user)) == 0 &&
        json_get_str(buf, "pass", c.pass, sizeof(c.pass)) == 0 &&
        c.host[0] && c.user[0] && c.pass[0]) {
        c.loaded = 1;
    }

    /* Optional Newznab indexers array (never logs api_key or URL query) */
    const char *ip = strstr(buf, "\"indexers\"");
    if (ip) {
        const char *arr = strchr(ip, '[');
        const char *arr_end = arr ? strchr(arr, ']') : NULL;
        const char *obj = arr;
        while (obj && arr_end && obj < arr_end && c.indexer_count < UN_MAX_INDEXERS) {
            const char *ob = strchr(obj, '{');
            if (!ob || ob >= arr_end) break;
            const char *oe = strchr(ob, '}');
            if (!oe || oe >= arr_end) break;
            size_t olen = (size_t)(oe - ob + 1);
            char tmp[1024];
            if (olen >= sizeof(tmp)) olen = sizeof(tmp) - 1;
            memcpy(tmp, ob, olen);
            tmp[olen] = '\0';
            IndexerCfg ix;
            memset(&ix, 0, sizeof(ix));
            json_get_str(tmp, "name", ix.name, sizeof(ix.name));
            json_get_str(tmp, "url", ix.url, sizeof(ix.url));
            json_get_str(tmp, "api_key", ix.api_key, sizeof(ix.api_key));
            if (ix.url[0] && ix.api_key[0]) {
                if (!ix.name[0]) snprintf(ix.name, sizeof(ix.name), "Indexer%d", c.indexer_count + 1);
                c.indexers[c.indexer_count++] = ix;
            }
            obj = oe + 1;
        }
    }

    if (c.loaded) {
        pthread_mutex_lock(&g_cfg_mu);
        g_cfg = c;
        pthread_mutex_unlock(&g_cfg_mu);
        un_log("config loaded: host=%s port=%s tls=%d conns=%d indexers=%d",
               c.host, c.port, c.use_tls, c.conns, c.indexer_count);
        return 0;
    }
    un_log("config incomplete at %s (need host, user, pass)", UN_CONF_PATH);
    return -1;
}

/* ---------- Shared TLS state (exact verified setup from v0.2.1) ---------- */
static mbedtls_x509_crt g_cacert;
static int g_ca_loaded = 0;
static pthread_mutex_t g_rng_mu = PTHREAD_MUTEX_INITIALIZER;
static mbedtls_ctr_drbg_context g_ctr_drbg;
static int g_rng_ready = 0;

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
        if (got == len) { *olen = got; return 0; }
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

static int entropy_cb(void *data, unsigned char *out, size_t len) {
    size_t olen = 0;
    return mbedtls_hardware_poll(data, out, len, &olen);
}

static int rng_cb(void *ctx, unsigned char *out, size_t len) {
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
        un_log("psa_crypto_init failed: %d", (int)pst);
        return -1;
    }
    mbedtls_x509_crt_init(&g_cacert);
    mbedtls_ctr_drbg_init(&g_ctr_drbg);
    const char *pers = "ps5-usenet";
    if (mbedtls_ctr_drbg_seed(&g_ctr_drbg, entropy_cb, NULL,
                              (const unsigned char *)pers, strlen(pers)) != 0) {
        return -1;
    }
    g_rng_ready = 1;
    if (mbedtls_x509_crt_parse(&g_cacert, nuvio_ca_pem, (size_t)(nuvio_ca_pem_end - nuvio_ca_pem)) == 0) {
        g_ca_loaded = 1;
        un_log("TLS CA loaded");
    }
    return 0;
}

/* ---------- TLS / TCP connection wrapper for NntpIo ---------- */
typedef struct {
    int fd;
    int use_tls;
    mbedtls_ssl_context ssl;
    mbedtls_ssl_config conf;
} UnConn;

/* Blocking sockets: EAGAIN means the time is up, so do not ask for another try. */
static int bio_send(void *ctx, const unsigned char *buf, size_t len) {
    int fd = *(int *)ctx;
    for (;;) {
        ssize_t n = send(fd, buf, len, MSG_NOSIGNAL);
        if (n < 0) {
            if (errno == EINTR) continue;
            if (errno == EAGAIN || errno == EWOULDBLOCK) return MBEDTLS_ERR_SSL_TIMEOUT;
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
            return -1;
        }
        return (int)n;
    }
}

static void unconn_close(UnConn *c) {
    if (c->use_tls) {
        mbedtls_ssl_close_notify(&c->ssl);
        mbedtls_ssl_free(&c->ssl);
        mbedtls_ssl_config_free(&c->conf);
        c->use_tls = 0;
    }
    if (c->fd >= 0) { close(c->fd); c->fd = -1; }
}

static int unconn_connect(UnConn *c, const UsenetConfig *cfg) {
    memset(c, 0, sizeof(*c));
    c->fd = -1;
    struct addrinfo hints, *res = NULL, *rp;
    memset(&hints, 0, sizeof(hints));
    hints.ai_family = AF_UNSPEC;
    hints.ai_socktype = SOCK_STREAM;
    if (getaddrinfo(cfg->host, cfg->port, &hints, &res) != 0) return -1;

    int fd = -1;
    for (rp = res; rp; rp = rp->ai_next) {
        fd = socket(rp->ai_family, rp->ai_socktype, rp->ai_protocol);
        if (fd < 0) continue;
        struct timeval tv = { 15, 0 };
        setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
        setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));
        int one = 1, buf = 1024 * 1024;
        setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof(one));
        setsockopt(fd, SOL_SOCKET, SO_RCVBUF, &buf, sizeof(buf));
        if (connect(fd, rp->ai_addr, rp->ai_addrlen) == 0) break;
        close(fd);
        fd = -1;
    }
    freeaddrinfo(res);
    if (fd < 0) return -1;
    c->fd = fd;
    c->use_tls = cfg->use_tls;
    if (!c->use_tls) return 0;

    mbedtls_ssl_init(&c->ssl);
    mbedtls_ssl_config_init(&c->conf);
    if (mbedtls_ssl_config_defaults(&c->conf, MBEDTLS_SSL_IS_CLIENT,
                                    MBEDTLS_SSL_TRANSPORT_STREAM,
                                    MBEDTLS_SSL_PRESET_DEFAULT) != 0) {
        unconn_close(c);
        return -1;
    }
    mbedtls_ssl_conf_rng(&c->conf, rng_cb, NULL);
    if (g_ca_loaded) {
        mbedtls_ssl_conf_ca_chain(&c->conf, &g_cacert, NULL);
        mbedtls_ssl_conf_authmode(&c->conf, MBEDTLS_SSL_VERIFY_REQUIRED);
    } else {
        unconn_close(c); /* never talk to a server that cannot be checked */
        return -1;
    }
    if (mbedtls_ssl_setup(&c->ssl, &c->conf) != 0 ||
        mbedtls_ssl_set_hostname(&c->ssl, cfg->host) != 0) {
        unconn_close(c);
        return -1;
    }
    mbedtls_ssl_set_bio(&c->ssl, &c->fd, bio_send, bio_recv, NULL);
    int rc;
    while ((rc = mbedtls_ssl_handshake(&c->ssl)) != 0) {
        if (rc != MBEDTLS_ERR_SSL_WANT_READ && rc != MBEDTLS_ERR_SSL_WANT_WRITE) {
            char eb[128] = {0};
            mbedtls_strerror(rc, eb, sizeof(eb));
            un_log("NNTP TLS handshake fail host=%s rc=-0x%04x (%s)", cfg->host, -rc, eb);
            unconn_close(c);
            return -1;
        }
    }
    return 0;
}

static int unconn_send_all(void *ctx, const void *buf, size_t len) {
    UnConn *c = (UnConn *)ctx;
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
            if (n < 0 && errno == EINTR) continue;
            if (n <= 0) return -1;
        }
        p += n;
        len -= (size_t)n;
    }
    return 0;
}

static ssize_t unconn_recv_some(void *ctx, void *buf, size_t len) {
    UnConn *c = (UnConn *)ctx;
    if (c->use_tls) {
        for (;;) {
            int rc = mbedtls_ssl_read(&c->ssl, (unsigned char *)buf, len);
            if (rc == MBEDTLS_ERR_SSL_WANT_READ || rc == MBEDTLS_ERR_SSL_WANT_WRITE) continue;
            if (rc == MBEDTLS_ERR_SSL_PEER_CLOSE_NOTIFY) return 0;
            if (rc < 0) return -1;
            __atomic_fetch_add(&g_down, (uint64_t)rc, __ATOMIC_RELAXED);
            return (ssize_t)rc;
        }
    }
    for (;;) {
        ssize_t n = recv(c->fd, buf, len, 0);
        if (n < 0 && errno == EINTR) continue;
        if (n > 0) __atomic_fetch_add(&g_down, (uint64_t)n, __ATOMIC_RELAXED);
        return n;
    }
}

/* ---------- In-memory NZB registry + 32-segment LRU cache ---------- */
/* Counted: the list holds one, and so does every request that reads from it. It is
 * freed with the last one, also when it was taken off the list long before. */
typedef struct {
    int refs;
    uint64_t last_use;
    char id[32];
    char token[24];
    NzbDoc doc;
    const NzbFile *video;
    uint64_t seg_size_est;
    uint64_t total_size_est;
    uint64_t payload_offset;   /* non-zero for single-file RAR4/RAR5 store-mode unwrap */
    struct Volume *vols;       /* parts of a split set, NULL for a plain file */
    size_t nvols;
} ActiveNzb;

/* One part of a split set: `len` bytes of the video start at `off` in the part. */
typedef struct Volume {
    const NzbFile *file;
    uint64_t off, len;
} Volume;
#define UN_MAX_VOLS 2000
/* Cache index of a segment: parts share one id. */
#define UN_MAX_FOUND 64
#define VOL_SEG(v, s) ((size_t)(v) * 1000000u + (size_t)(s))

static ActiveNzb *g_nzbs[UN_MAX_NZBS];
static uint32_t g_next_id = 1;
static uint64_t g_nzb_clock = 0;
static pthread_mutex_t g_nzb_mu = PTHREAD_MUTEX_INITIALIZER;

/* With g_nzb_mu held. */
static void nzb_unref(ActiveNzb *n) {
    if (--n->refs > 0) return;
    nzb_free(&n->doc);
    free(n->vols);
    free(n);
}

/* Takes over `doc`. The place of the one unused for longest is taken, and of one
 * that is being read only when all are. */
static int nzb_add(NzbDoc *doc, const NzbFile *vf, const char *token, char *id, size_t id_sz) {
    ActiveNzb *n = (ActiveNzb *)calloc(1, sizeof(*n));
    if (!n) { nzb_free(doc); return -1; }
    n->refs = 1;
    n->doc = *doc;
    n->video = vf;
    n->total_size_est = vf->approx_total_bytes;
    snprintf(n->token, sizeof(n->token), "%s", token);
    pthread_mutex_lock(&g_nzb_mu);
    int at = 0;
    for (int i = 0; i < UN_MAX_NZBS; i++) {
        const ActiveNzb *a = g_nzbs[i], *b = g_nzbs[at];
        if (!a) { at = i; break; }
        if ((a->refs > 1) != (b->refs > 1) ? b->refs > 1 : a->last_use < b->last_use) at = i;
    }
    if (g_nzbs[at]) nzb_unref(g_nzbs[at]);
    g_nzbs[at] = n;
    n->last_use = ++g_nzb_clock;
    snprintf(n->id, sizeof(n->id), "%u", g_next_id++);
    snprintf(id, id_sz, "%s", n->id);
    pthread_mutex_unlock(&g_nzb_mu);
    return 0;
}

/* Has to be given back with nzb_put. */
static ActiveNzb *nzb_get(const char *id) {
    ActiveNzb *n = NULL;
    pthread_mutex_lock(&g_nzb_mu);
    for (int i = 0; i < UN_MAX_NZBS && !n; i++)
        if (g_nzbs[i] && strcmp(g_nzbs[i]->id, id) == 0) n = g_nzbs[i];
    if (n) { n->refs++; n->last_use = ++g_nzb_clock; }
    pthread_mutex_unlock(&g_nzb_mu);
    return n;
}

static void nzb_put(ActiveNzb *n) {
    pthread_mutex_lock(&g_nzb_mu);
    n->last_use = ++g_nzb_clock;
    nzb_unref(n);
    pthread_mutex_unlock(&g_nzb_mu);
}

/* A piece in memory: waiting for a connection, arriving, here, or not to be had (`rc`). */
enum { SEG_EMPTY = 0, SEG_QUEUED, SEG_LOADING, SEG_HERE, SEG_FAILED };
typedef struct {
    int state;
    int rc;
    int tries;
    int waiting;        /* requests that need it now; it stays in its place meanwhile */
    uint64_t reader;    /* the newest request goes first, and in it the first piece */
    uint64_t order;
    uint64_t want;      /* room it probably needs */
    uint64_t t_queued, t_taken, t_first; /* for the log */
    char msgid[256];
    char nzb_id[32];
    size_t seg_idx;
    size_t len;         /* while it arrives: what is there so far */
    uint64_t file_size; /* of the whole posted file, from the article */
    uint64_t part_len;  /* of this piece once it is complete, 0 when it does not say */
    uint64_t last_use;
    uint8_t *data;
    size_t cap;
} SegSlot;

static SegSlot g_cache[UN_CACHE_SLOTS];
static uint64_t g_clock = 0;
static size_t g_cache_bytes = 0;
static pthread_mutex_t g_cache_mu = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t g_cache_cv = PTHREAD_COND_INITIALIZER; /* a piece moved on */
static pthread_cond_t g_job_cv = PTHREAD_COND_INITIALIZER;   /* a piece is waiting */

/* Article sizes differ a lot between posts (0.7 MiB up to several MiB), so slot
 * buffers are sized on demand. Call with g_cache_mu held and the slot loading. */
static int slot_reserve(int slot, size_t want) {
    want = (want + UN_SEG_STEP - 1) / UN_SEG_STEP * UN_SEG_STEP;
    if (want == 0) want = UN_SEG_STEP;
    if (want > UN_MAX_SEG_BUF) want = UN_MAX_SEG_BUF;
    SegSlot *me = &g_cache[slot];
    if (me->data && me->cap >= want) return 0;
    free(me->data);
    me->data = NULL;
    g_cache_bytes -= me->cap;
    me->cap = 0;
    while (g_cache_bytes + want > UN_CACHE_BUDGET) {
        int victim = -1;
        for (int i = 0; i < UN_CACHE_SLOTS; i++) {
            if (i == slot || g_cache[i].state == SEG_LOADING || !g_cache[i].data) continue;
            if (victim < 0 || g_cache[i].last_use < g_cache[victim].last_use) victim = i;
        }
        if (victim < 0) break;
        free(g_cache[victim].data);
        g_cache[victim].data = NULL;
        g_cache_bytes -= g_cache[victim].cap;
        g_cache[victim].cap = 0;
        if (g_cache[victim].state == SEG_HERE) g_cache[victim].state = SEG_EMPTY;
    }
    me->data = (uint8_t *)malloc(want);
    if (!me->data) return -1;
    me->cap = want;
    g_cache_bytes += want;
    return 0;
}

/* ---------- Persistent NNTP-over-TLS connection pool ---------- */
typedef struct {
    int in_use;
    int alive;
    uint64_t used_ms; /* last answer */
    UnConn uc;
    NntpClient nc;
    NntpIo io;
} PoolSlot;

static PoolSlot g_pool[UN_MAX_CONNS];
static pthread_mutex_t g_pool_mu = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t g_pool_cv = PTHREAD_COND_INITIALIZER;

static uint64_t now_ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * 1000u + (uint64_t)t.tv_nsec / 1000000u;
}

static void pool_close_slot(PoolSlot *s) {
    if (s->alive) {
        nntp_quit(&s->nc);
        unconn_close(&s->uc);
        s->alive = 0;
    }
}

static void pool_reset_all(void) {
    pthread_mutex_lock(&g_pool_mu);
    for (int i = 0; i < UN_MAX_CONNS; i++) {
        if (!g_pool[i].in_use) pool_close_slot(&g_pool[i]);
    }
    pthread_mutex_unlock(&g_pool_mu);
}

static int pool_open_slot(PoolSlot *s, const UsenetConfig *cfg, int *out_banner, int *out_auth) {
    uint64_t t0 = now_ms();
    pool_close_slot(s);
    if (unconn_connect(&s->uc, cfg) != 0) return -11;
    s->io.ctx = &s->uc;
    s->io.send_all = unconn_send_all;
    s->io.recv_some = unconn_recv_some;
    nntp_init(&s->nc, s->io);

    int bcode = 0, acode = 0;
    int rc = nntp_read_banner(&s->nc, &bcode);
    if (out_banner) *out_banner = bcode;
    if (rc != 0) { unconn_close(&s->uc); return rc; }

    rc = nntp_auth(&s->nc, cfg->user, cfg->pass, &acode);
    if (out_auth) *out_auth = acode;
    if (rc != 0) { unconn_close(&s->uc); return rc; }

    s->alive = 1;
    s->used_ms = now_ms();
    un_log("logged in after %llu ms", (unsigned long long)(s->used_ms - t0));
    return 0;
}

static int pool_acquire(const UsenetConfig *cfg, int *out_idx) {
    int limit = cfg->conns > 0 ? (cfg->conns <= UN_MAX_CONNS ? cfg->conns : UN_MAX_CONNS) : 1;
    pthread_mutex_lock(&g_pool_mu);
    for (;;) {
        /* Prefer an already-authenticated alive socket first */
        for (int i = 0; i < limit; i++) {
            if (!g_pool[i].in_use && g_pool[i].alive) {
                g_pool[i].in_use = 1;
                *out_idx = i;
                pthread_mutex_unlock(&g_pool_mu);
                return 0;
            }
        }
        /* Otherwise take any idle slot to open a fresh connection */
        for (int i = 0; i < limit; i++) {
            if (!g_pool[i].in_use) {
                g_pool[i].in_use = 1;
                *out_idx = i;
                pthread_mutex_unlock(&g_pool_mu);
                return 0;
            }
        }
        pthread_cond_wait(&g_pool_cv, &g_pool_mu);
    }
}

static void pool_release(int idx, int keep_alive) {
    pthread_mutex_lock(&g_pool_mu);
    if (!keep_alive) pool_close_slot(&g_pool[idx]);
    g_pool[idx].used_ms = now_ms();
    g_pool[idx].in_use = 0;
    pthread_cond_signal(&g_pool_cv);
    pthread_mutex_unlock(&g_pool_mu);
}

typedef struct { uint8_t *data; size_t cap; } GrowBuf;

static int grow_copy(GrowBuf *out, const uint8_t *src, size_t len) {
    if (out->cap < len) {
        free(out->data);
        out->cap = 0;
        out->data = (uint8_t *)malloc(len);
        if (!out->data) return -12;
        out->cap = len;
    }
    memcpy(out->data, src, len);
    return 0;
}

/* ---------- Fetching: one worker per connection, the most urgent piece first ---------- */
static int spawn_detached(void *(*fn)(void *), void *arg);
static uint64_t g_reader = 0, g_order = 0; /* under g_cache_mu, like the workers' numbers */
static int g_workers = 0, g_workers_want = 0, g_workers_idle = 0;
static int g_pipe_bad = 0; /* connections lost with a second piece asked for */

#define UN_WARM_MS 150000u /* the app asks again every minute */
static pthread_cond_t g_keep_cv = PTHREAD_COND_INITIALIZER;
static uint64_t g_warm_until = 0, g_open_after = 0; /* under g_pool_mu */
static int g_streams = 0;

static uint64_t reader_new(void) {
    pthread_mutex_lock(&g_cache_mu);
    uint64_t r = ++g_reader;
    pthread_mutex_unlock(&g_cache_mu);
    return r;
}

static int conn_count(void) {
    pthread_mutex_lock(&g_cfg_mu);
    int n = g_cfg.conns > 0 ? g_cfg.conns : 6;
    pthread_mutex_unlock(&g_cfg_mu);
    return n > UN_MAX_CONNS ? UN_MAX_CONNS : n;
}

static int slot_find(const char *nzb_id, size_t key) {
    for (int i = 0; i < UN_CACHE_SLOTS; i++)
        if (g_cache[i].state != SEG_EMPTY && g_cache[i].seg_idx == key && strcmp(g_cache[i].nzb_id, nzb_id) == 0) return i;
    return -1;
}

static void slot_queue(SegSlot *s, uint64_t reader) {
    s->state = SEG_QUEUED;
    s->rc = 0;
    s->tries = 0;
    s->len = 0;
    s->reader = reader;
    s->order = ++g_order;
    s->t_queued = now_ms();
    s->t_taken = s->t_first = 0;
    pthread_cond_signal(&g_job_cv);
}

static void job_return(int slot);

/* The next piece for a worker, or -1. */
static int job_take(int calm_only) {
    int best = -1;
    for (int i = 0; i < UN_CACHE_SLOTS; i++) {
        const SegSlot *s = &g_cache[i], *b = best < 0 ? NULL : &g_cache[best];
        if (s->state != SEG_QUEUED) continue;
        if (!b || (s->waiting > 0) > (b->waiting > 0) ||
            ((s->waiting > 0) == (b->waiting > 0) && (s->reader > b->reader || (s->reader == b->reader && s->order < b->order)))) best = i;
    }
    /* Behind another piece is no place for one that somebody waits for. */
    if (best < 0 || (calm_only && g_cache[best].waiting > 0)) return -1;
    g_cache[best].state = SEG_LOADING;
    g_cache[best].t_taken = now_ms();
    return best;
}

/* What one connection is doing. */
typedef struct {
    PoolSlot *p;
    int me;
    int cur;
    int next; /* asked for already, its answer comes after `cur` */
    int broken;
} Lane;

static void slot_facts(SegSlot *s, const YencState *y) {
    s->file_size = y->total_size;
    s->part_len = y->seen_part && y->part_end >= y->part_begin ? y->part_end - y->part_begin + 1 : 0;
}

static void job_progress(void *ctx, size_t have, const YencState *y) {
    Lane *l = (Lane *)ctx;
    SegSlot *s = &g_cache[l->cur];
    pthread_mutex_lock(&g_cache_mu);
    s->len = have;
    if (!s->t_first) s->t_first = now_ms();
    slot_facts(s, y);
    /* Halfway, the next one is asked for, so the line is never quiet. Not sooner: after a jump
     * it would only be in the way. */
    int next = -1;
    if (l->next < 0 && !l->broken && have * 2 >= s->want && g_pipe_bad < 3 && g_workers_idle == 0 && l->me < g_workers_want)
        next = job_take(1);
    pthread_cond_broadcast(&g_cache_cv);
    pthread_mutex_unlock(&g_cache_mu);
    if (next < 0) return;
    if (nntp_ask_body(&l->p->nc, g_cache[next].msgid) == 0) l->next = next;
    else { job_return(next); l->broken = 1; }
}

/* The end of a try. `again`: worth another one. */
static void job_done(int slot, int rc, size_t got, const YencState *y, int again) {
    SegSlot *s = &g_cache[slot];
    pthread_mutex_lock(&g_cache_mu);
    if (rc == 0) {
        s->state = SEG_HERE;
        s->len = got;
        slot_facts(s, y);
        s->last_use = ++g_clock;
    } else if (again && ++s->tries < 2) {
        s->state = SEG_QUEUED;
        s->len = 0;
        pthread_cond_signal(&g_job_cv);
    } else {
        s->state = SEG_FAILED;
        s->rc = rc;
        s->len = 0;
    }
    pthread_cond_broadcast(&g_cache_cv);
    pthread_mutex_unlock(&g_cache_mu);
    if (rc != 0 && again) return;
    pthread_mutex_lock(&g_stat_mu);
    if (rc == 0) g_articles_ok++; else g_articles_err++;
    pthread_mutex_unlock(&g_stat_mu);
}

/* Back in the queue, through no fault of its own. */
static void job_return(int slot) {
    pthread_mutex_lock(&g_cache_mu);
    g_cache[slot].state = SEG_QUEUED;
    g_cache[slot].len = 0;
    pthread_cond_signal(&g_job_cv);
    pthread_cond_broadcast(&g_cache_cv);
    pthread_mutex_unlock(&g_cache_mu);
}

/* Reads the piece that was asked for on this connection. 0: the connection is still good. */
static int job_read(Lane *l) {
    int slot = l->cur;
    SegSlot *s = &g_cache[slot];
    pthread_mutex_lock(&g_cache_mu);
    size_t want = s->want > UN_MAX_SEG_BUF ? UN_MAX_SEG_BUF : (size_t)s->want;
    int ok = slot_reserve(slot, want) == 0;
    uint8_t *buf = s->data;
    size_t cap = s->cap;
    pthread_mutex_unlock(&g_cache_mu);
    YencState y;
    memset(&y, 0, sizeof(y));
    if (!ok) {
        un_log("no memory for a %zu byte article", want);
        job_done(slot, -12, 0, &y, 0);
        return -1; /* its answer is on the way: a new connection is simpler than skipping it */
    }
    size_t got = 0;
    int rc = nntp_read_body_yenc(&l->p->nc, buf, cap, &got, &y, job_progress, l);
    if (rc == 1) {
        un_log("article checksum differs, length ok (%zu bytes)", got);
        rc = 0;
    }
    if (rc == 0 && got == 0) rc = -4;
    if (rc == 0) {
        job_done(slot, 0, got, &y, 0);
        return 0;
    }
    if (rc == -3 && cap < UN_MAX_SEG_BUF) { /* the list was wrong about its size */
        pthread_mutex_lock(&g_cache_mu);
        s->want = (uint64_t)cap * 2;
        pthread_mutex_unlock(&g_cache_mu);
        job_return(slot);
        return 0;
    }
    if (rc == -3 || rc == -4 || rc == -430 || rc == -423 || rc == -420 || rc == -451) {
        /* The server answered in full: the article is unusable, the connection is fine. */
        un_log("article unusable rc=%d decoded=%zu", rc, got);
        job_done(slot, rc, got, &y, 0);
        return 0;
    }
    un_log("article fetch rc=%d", rc);
    job_done(slot, rc, got, &y, 1);
    return rc == -5 ? 0 : -1;
}

static void *seg_worker(void *arg) {
    int me = *(int *)arg;
    free(arg);
    int conn = -1, cur = -1, asked = 0;
    while (!g_stop) {
        if (cur < 0) {
            pthread_mutex_lock(&g_cache_mu);
            if (me < g_workers_want) cur = job_take(0);
            if (cur < 0 && conn < 0) {
                g_workers_idle++;
                pthread_cond_wait(&g_job_cv, &g_cache_mu);
                g_workers_idle--;
            }
            pthread_mutex_unlock(&g_cache_mu);
            if (cur < 0) {
                if (conn >= 0) pool_release(conn, 1);
                conn = -1;
                continue;
            }
            asked = 0;
        }
        UsenetConfig cfg;
        pthread_mutex_lock(&g_cfg_mu);
        cfg = g_cfg;
        pthread_mutex_unlock(&g_cfg_mu);
        YencState none;
        memset(&none, 0, sizeof(none));
        if (!cfg.loaded) { job_done(cur, -10, 0, &none, 0); cur = -1; continue; }
        if (conn < 0 && pool_acquire(&cfg, &conn) != 0) { job_return(cur); cur = -1; continue; }
        PoolSlot *p = &g_pool[conn];
        if (!p->alive) {
            int rc = pool_open_slot(p, &cfg, NULL, NULL);
            if (rc != 0) {
                /* The server may allow fewer connections than were set: the others do the work. */
                int others = 0;
                pthread_mutex_lock(&g_pool_mu);
                for (int i = 0; i < UN_MAX_CONNS; i++) others += i != conn && g_pool[i].alive;
                pthread_mutex_unlock(&g_pool_mu);
                pool_release(conn, 0);
                conn = -1;
                if (others) job_return(cur); else job_done(cur, rc, 0, &none, 1);
                cur = -1;
                struct timespec rest = { others ? 3 : 0, others ? 0 : 200000000L };
                nanosleep(&rest, NULL);
                continue;
            }
        }
        if (!asked && nntp_ask_body(&p->nc, g_cache[cur].msgid) != 0) {
            pool_close_slot(p);
            job_done(cur, -1, 0, &none, 1);
            cur = -1;
            continue;
        }
        Lane l = { p, me, cur, -1, 0 };
        if (job_read(&l) == 0 && !l.broken) {
            p->used_ms = now_ms();
        } else {
            pool_close_slot(p);
            if (l.next >= 0) {
                pthread_mutex_lock(&g_cache_mu);
                g_pipe_bad++;
                pthread_mutex_unlock(&g_cache_mu);
                job_return(l.next);
                l.next = -1;
            }
        }
        cur = l.next;
        asked = cur >= 0;
    }
    return NULL;
}

/* A place for this piece and in the queue, unless it is there. g_cache_mu held; -1 when all places are taken. */
static int seg_queue(const char *nzb_id, size_t key, const NzbSegment *seg, uint64_t reader) {
    int slot = slot_find(nzb_id, key);
    if (slot >= 0) {
        if (g_cache[slot].state == SEG_QUEUED && g_cache[slot].reader < reader) {
            g_cache[slot].reader = reader;
            g_cache[slot].order = ++g_order;
        }
        return slot;
    }
    uint64_t oldest = UINT64_MAX;
    for (int i = 0; i < UN_CACHE_SLOTS; i++) {
        const SegSlot *s = &g_cache[i];
        if (s->waiting > 0 || s->state == SEG_QUEUED || s->state == SEG_LOADING) continue;
        if (s->state == SEG_EMPTY) { slot = i; break; }
        if (s->last_use < oldest) { oldest = s->last_use; slot = i; }
    }
    if (slot < 0) return -1;
    SegSlot *s = &g_cache[slot];
    s->seg_idx = key;
    s->file_size = s->part_len = 0;
    s->last_use = ++g_clock;
    s->want = seg->bytes;
    snprintf(s->nzb_id, sizeof(s->nzb_id), "%s", nzb_id);
    snprintf(s->msgid, sizeof(s->msgid), "%s", seg->msgid);
    slot_queue(s, reader);
    int conns = conn_count();
    g_workers_want = conns;
    while (g_workers < conns) {
        int *me = (int *)malloc(sizeof(int));
        if (!me) break;
        *me = g_workers;
        if (spawn_detached(seg_worker, me) != 0) break;
        g_workers++;
    }
    return slot;
}

static void prefetch_seg(const char *nzb_id, size_t key, const NzbSegment *seg) {
    pthread_mutex_lock(&g_cache_mu);
    (void)seg_queue(nzb_id, key, seg, ++g_reader);
    pthread_mutex_unlock(&g_cache_mu);
}

static int prefetch_ahead(void) {
    int n = conn_count();
    return n < 4 ? 4 : n;
}

/* Where the film is read. g_cache_mu. */
static char g_at_id[32];
static size_t g_at_vol, g_at_seg;

/* What the reader will need next. Few at first: after a jump the start counts, and the next jump may be near. */
static void schedule_seg_prefetch(const char *nzb_id, const Volume *vols, size_t nvols, size_t vol, size_t seg, uint64_t reader, int run) {
    /* All pieces share one line: the more at once, the later the first one is here. */
    int ahead = prefetch_ahead();
    if (run == 0) ahead = 2;
    else if (run == 1) ahead = 4;
    else if (run >= 4) ahead *= 2;
    uint64_t bytes = 0;
    pthread_mutex_lock(&g_cache_mu);
    snprintf(g_at_id, sizeof(g_at_id), "%s", nzb_id);
    g_at_vol = vol;
    g_at_seg = seg;
    for (int k = 0; k <= ahead && bytes < UN_AHEAD_BYTES; k++) {
        const NzbSegment *sg = &vols[vol].file->segments[seg];
        if (seg_queue(nzb_id, VOL_SEG(vol, seg), sg, reader) < 0) break;
        bytes += sg->bytes;
        if (++seg >= vols[vol].file->segment_count) {
            if (++vol >= nvols) break;
            seg = 0;
        }
    }
    pthread_mutex_unlock(&g_cache_mu);
}

/* The reader is gone: what nobody else waits for need not be downloaded. */
static void reader_end(uint64_t reader) {
    pthread_mutex_lock(&g_cache_mu);
    for (int i = 0; i < UN_CACHE_SLOTS; i++)
        if (g_cache[i].state == SEG_QUEUED && g_cache[i].reader == reader && g_cache[i].waiting == 0) g_cache[i].state = SEG_EMPTY;
    pthread_cond_broadcast(&g_cache_cv);
    pthread_mutex_unlock(&g_cache_mu);
}

#ifndef MSG_DONTWAIT
#define MSG_DONTWAIT 0x80 /* hidden by the SDK headers under _POSIX_C_SOURCE */
#endif
static int client_gone(int fd) {
    char c;
    ssize_t n = recv(fd, &c, 1, MSG_PEEK | MSG_DONTWAIT);
    return n == 0 || (n < 0 && errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR);
}

#define RC_GONE (-99)
/* Copies the piece from `from` on: all of it when `whole`, otherwise what has arrived, at least a byte.
 * `total` is its length once it is complete, 0 before. A piece that failed earlier gets one more chance. */
static int seg_read(int cfd, const char *nzb_id, size_t key, const NzbSegment *seg, uint64_t reader, size_t from, int whole,
                    GrowBuf *out, size_t *n, size_t *total, uint64_t *file_size, uint64_t *part_len) {
    int asked = 0, rc = 0;
    *n = *total = 0;
    pthread_mutex_lock(&g_cache_mu);
    for (;;) {
        int i = slot_find(nzb_id, key);
        if (i < 0) {
            i = seg_queue(nzb_id, key, seg, reader);
            asked = i >= 0;
        }
        SegSlot *s = i >= 0 ? &g_cache[i] : NULL;
        if (s && s->state == SEG_FAILED) {
            if (asked) { rc = s->rc; break; }
            slot_queue(s, reader);
            asked = 1;
        }
        if (s && (s->state == SEG_HERE || (s->state == SEG_LOADING && !whole && s->len > from))) {
            size_t len = s->len > from ? s->len - from : 0;
            if (len && (rc = grow_copy(out, s->data + from, len)) != 0) break;
            *n = len;
            if (s->state == SEG_HERE) *total = s->len;
            if (file_size) *file_size = s->file_size;
            if (part_len) *part_len = s->part_len;
            s->last_use = ++g_clock;
            break;
        }
        if (s) s->waiting++;
        struct timespec until;
        clock_gettime(CLOCK_REALTIME, &until);
        until.tv_nsec += 250000000L;
        if (until.tv_nsec >= 1000000000L) { until.tv_nsec -= 1000000000L; until.tv_sec++; }
        (void)pthread_cond_timedwait(&g_cache_cv, &g_cache_mu, &until);
        if (s) s->waiting--;
        if (g_stop || (cfd >= 0 && client_gone(cfd))) { rc = RC_GONE; break; }
    }
    pthread_mutex_unlock(&g_cache_mu);
    return rc;
}

/* What the start of a stream waited for. */
static void stream_log(const char *nzb_id, size_t key, int64_t from, uint64_t ms) {
    unsigned conn = 0, answer = 0, busy = 0;
    pthread_mutex_lock(&g_cache_mu);
    int i = slot_find(nzb_id, key);
    if (i >= 0 && g_cache[i].t_taken >= g_cache[i].t_queued) conn = (unsigned)(g_cache[i].t_taken - g_cache[i].t_queued);
    if (i >= 0 && g_cache[i].t_first >= g_cache[i].t_taken) answer = (unsigned)(g_cache[i].t_first - g_cache[i].t_taken);
    for (int k = 0; k < UN_CACHE_SLOTS; k++) busy += g_cache[k].state == SEG_LOADING;
    pthread_mutex_unlock(&g_cache_mu);
    un_log("stream from %lld: first bytes after %llu ms (its piece: %u ms for a connection, %u ms for the answer; %u arriving)",
           (long long)from, (unsigned long long)ms, conn, answer, busy);
}

static int get_seg_copy(const char *nzb_id, size_t key, const char *msgid, uint64_t hint,
                        GrowBuf *out, size_t *out_len, YencState *out_y) {
    NzbSegment seg;
    memset(&seg, 0, sizeof(seg));
    seg.bytes = hint;
    snprintf(seg.msgid, sizeof(seg.msgid), "%s", msgid);
    size_t total = 0;
    uint64_t size = 0;
    int rc = seg_read(-1, nzb_id, key, &seg, reader_new(), 0, 1, out, out_len, &total, &size, NULL);
    if (out_y) { memset(out_y, 0, sizeof(*out_y)); out_y->total_size = size; }
    return rc;
}

/* The start of a file as soon as it arrives. 1: it is a video, played as it is, and `part` and `size` are known. */
static int seg_peek_video(const char *nzb_id, size_t key, const NzbSegment *seg, GrowBuf *wb, uint64_t *part, uint64_t *size) {
    size_t n = 0, total = 0;
    int rc = seg_read(-1, nzb_id, key, seg, reader_new(), 0, 0, wb, &n, &total, size, part);
    if (rc != 0 || n < 16) return 0;
    return *part >= n && *size >= *part && (is_direct_video_magic(wb->data, n) || memcmp(wb->data, "RIFF", 4) == 0);
}

/* The same piece under another number. */
static void seg_rename(const char *nzb_id, size_t from, size_t to) {
    pthread_mutex_lock(&g_cache_mu);
    int i = slot_find(nzb_id, from);
    if (i >= 0 && slot_find(nzb_id, to) < 0) g_cache[i].seg_idx = to;
    pthread_mutex_unlock(&g_cache_mu);
}

/* ---------- Staying logged in ---------- */
static void *fill_one(void *arg) {
    int idx = *(int *)arg;
    free(arg);
    UsenetConfig cfg;
    pthread_mutex_lock(&g_cfg_mu);
    cfg = g_cfg;
    pthread_mutex_unlock(&g_cfg_mu);
    pool_release(idx, cfg.loaded && pool_open_slot(&g_pool[idx], &cfg, NULL, NULL) == 0);
    return NULL;
}

/* A video is about to start: log in on every connection at the same time. */
static void pool_fill(void) {
    pthread_mutex_lock(&g_cfg_mu);
    int loaded = g_cfg.loaded;
    pthread_mutex_unlock(&g_cfg_mu);
    int conns = conn_count();
    for (int i = 0; loaded && i < conns; i++) {
        pthread_mutex_lock(&g_pool_mu);
        int take = !g_pool[i].in_use && !g_pool[i].alive;
        if (take) g_pool[i].in_use = 1;
        pthread_mutex_unlock(&g_pool_mu);
        if (!take) continue;
        int *idx = (int *)malloc(sizeof(int));
        if (idx) *idx = i;
        if (!idx || spawn_detached(fill_one, idx) != 0) pool_release(i, 0);
    }
}

/* Keeps a few connections logged in while the app is open or a video plays, and lets go of the rest:
 * the account has a limit that other devices share. */
static void *pool_keeper(void *arg) {
    (void)arg;
    unsigned fails = 0;
    while (!g_stop) {
        pthread_mutex_lock(&g_pool_mu);
        struct timespec until;
        clock_gettime(CLOCK_REALTIME, &until);
        until.tv_sec += 5;
        (void)pthread_cond_timedwait(&g_keep_cv, &g_pool_mu, &until);
        uint64_t now = now_ms();
        int streams = g_streams > 0, awake = streams || now < g_warm_until, have = 0;
        pthread_mutex_unlock(&g_pool_mu);
        for (int i = 0; i < UN_MAX_CONNS; i++) {
            PoolSlot *p = &g_pool[i];
            pthread_mutex_lock(&g_pool_mu);
            uint64_t idle = now > p->used_ms ? now - p->used_ms : 0;
            int mine = !p->in_use && p->alive && idle > (awake ? 45000u : 20000u);
            if (p->alive || p->in_use) have++;
            int drop = mine && (!awake || (!streams && have > UN_KEEP_CONNS));
            if (mine) p->in_use = 1;
            pthread_mutex_unlock(&g_pool_mu);
            if (!mine) continue;
            int ok = !drop && nntp_ping(&p->nc) == 0;
            if (!ok) have--;
            pool_release(i, ok);
        }
        UsenetConfig cfg;
        pthread_mutex_lock(&g_cfg_mu);
        cfg = g_cfg;
        pthread_mutex_unlock(&g_cfg_mu);
        int keep = cfg.conns > 0 && cfg.conns < UN_KEEP_CONNS ? cfg.conns : UN_KEEP_CONNS;
        while (awake && cfg.loaded && have < keep && !g_stop) {
            int idx = -1;
            pthread_mutex_lock(&g_pool_mu);
            if (now_ms() >= g_open_after)
                for (int i = 0; i < keep && idx < 0; i++) if (!g_pool[i].in_use && !g_pool[i].alive) idx = i;
            if (idx >= 0) g_pool[idx].in_use = 1;
            pthread_mutex_unlock(&g_pool_mu);
            if (idx < 0) break;
            int rc = pool_open_slot(&g_pool[idx], &cfg, NULL, NULL);
            pool_release(idx, rc == 0);
            if (rc == 0) { fails = 0; have++; continue; }
            /* Wrong password, no network, too many logins: not again right away. */
            if (fails < 5) fails++;
            un_log("staying logged in failed rc=%d", rc);
            pthread_mutex_lock(&g_pool_mu);
            g_open_after = now_ms() + (15000u << fails);
            pthread_mutex_unlock(&g_pool_mu);
        }
    }
    return NULL;
}

/* ---------- Split sets (multi-part RAR in store mode, or plain .001 parts) ---------- */
static int volume_head(const char *id, Volume *vols, size_t v, GrowBuf *wb, RarEntry *re, size_t *seg_sz) {
    size_t got = 0;
    YencState y;
    memset(&y, 0, sizeof(y));
    memset(re, 0, sizeof(*re));
    const NzbSegment *sg = &vols[v].file->segments[0];
    int rc = get_seg_copy(id, VOL_SEG(v, 0), sg->msgid, sg->bytes, wb, &got, &y);
    if (rc != 0 || got == 0) {
        un_log("part %zu header failed rc=%d", v, rc);
        return rc != 0 ? rc : -1;
    }
    if (seg_sz) *seg_sz = got;
    if (rar_detect(wb->data, got) == RAR_VER_NONE) {
        vols[v].off = 0;
        vols[v].len = y.total_size > 0 ? y.total_size : (uint64_t)got * vols[v].file->segment_count;
        return 0;
    }
    if (rar_parse_first_file(wb->data, got, re) != 0 || !re->is_store || re->is_encrypted) {
        un_log("part %zu cannot be streamed: store=%d enc=%d", v, re->is_store, re->is_encrypted);
        return -20;
    }
    vols[v].off = re->data_offset;
    vols[v].len = re->pack_size;
    return 0;
}

static uint64_t volumes_total(const Volume *vols, size_t n) {
    uint64_t sum = 0;
    for (size_t i = 0; i < n; i++) sum += vols[i].len;
    return sum;
}

/* Finds where the video sits in every part. Only the first, second and last
 * part differ in a normal set; when the sizes do not add up, all are read. */
static int volumes_prepare(const char *id, Volume *vols, size_t n, GrowBuf *wb, size_t *seg_sz, uint64_t *total) {
    RarEntry first, re;
    if (n > 1) prefetch_seg(id, VOL_SEG(1, 0), &vols[1].file->segments[0]);
    if (n > 2) prefetch_seg(id, VOL_SEG(n - 1, 0), &vols[n - 1].file->segments[0]);
    int rc = volume_head(id, vols, 0, wb, &first, seg_sz);
    if (rc != 0) return rc;
    int rar = first.version != RAR_VER_NONE;
    if (rar && first.split_before) { un_log("the first part is missing"); return -430; }
    if (!rar && !is_direct_video_magic(wb->data, *seg_sz)) return -20;
    if (n > 1 && (rc = volume_head(id, vols, 1, wb, &re, NULL)) != 0) return rc;
    if (n > 2 && (rc = volume_head(id, vols, n - 1, wb, &re, NULL)) != 0) return rc;
    for (size_t i = 2; i + 1 < n; i++) { vols[i].off = vols[1].off; vols[i].len = vols[1].len; }
    *total = volumes_total(vols, n);
    if (rar && first.unpack_size > 0 && *total != first.unpack_size) {
        un_log("parts add up to %llu of %llu, reading all headers", (unsigned long long)*total,
               (unsigned long long)first.unpack_size);
        int ahead = prefetch_ahead();
        for (size_t i = 2; i + 1 < n; i++) {
            for (size_t k = i; k < i + (size_t)ahead && k + 1 < n; k++)
                prefetch_seg(id, VOL_SEG(k, 0), &vols[k].file->segments[0]);
            if ((rc = volume_head(id, vols, i, wb, &re, NULL)) != 0) return rc;
        }
        *total = volumes_total(vols, n);
        if (*total != first.unpack_size) {
            un_log("set incomplete: %llu of %llu", (unsigned long long)*total, (unsigned long long)first.unpack_size);
            return -430;
        }
    }
    un_log("split set ready: parts=%zu rar=%d entry='%s' size=%llu", n, (int)first.version, first.filename,
           (unsigned long long)*total);
    return 0;
}

/* 0 when the list names every segment the video needs from this part. */
static int volume_whole(const Volume *v, uint64_t seg_sz) {
    if (!v->file->gap && (v->len == 0 || (v->off + v->len - 1) / seg_sz < v->file->segment_count)) return 0;
    un_log("segments are not listed: '%s' has %zu, last number %d", v->file->filename, v->file->segment_count,
           v->file->segments[v->file->segment_count - 1].number);
    return -430;
}

/* Many posts have scrambled names, so the parts are recognised by what is in them.
 * Returns the number of parts in order, 0 when the file is played as it is, or a
 * negative error. */
static int hidden_set(const char *id, const NzbDoc *doc, const NzbFile *vf, const NzbFile **out, size_t cap, GrowBuf *wb) {
    if (doc->file_count < 3 || nzb_is_video_name(vf->filename)) return 0;
    RarEntry lead, re;
    size_t got = 0, count = 0, same = 0;
    /* These heads get their own cache keys: the order is not known yet. */
    Volume probe = { vf, 0, 0 };
    size_t vk = 0;
    for (size_t k = 0; k < doc->file_count; k++) {
        const NzbFile *f = &doc->files[k];
        if (f == vf) vk = k;
        if (f->approx_total_bytes >= vf->approx_total_bytes / 10 * 9 && !nzb_is_extra_name(f->filename)) same++;
    }
#define HEAD_KEY(k) VOL_SEG(UN_MAX_VOLS + (k), 0)
    uint64_t part = 0, size = 0;
    if (seg_peek_video(id, HEAD_KEY(vk), &vf->segments[0], wb, &part, &size)) {
        seg_rename(id, HEAD_KEY(vk), 0);
        return 0;
    }
    int rc = get_seg_copy(id, HEAD_KEY(vk), vf->segments[0].msgid, vf->segments[0].bytes, wb, &got, NULL);
    if (rc != 0 || got < 8) return rc != 0 ? rc : -1;
    if (is_direct_video_magic(wb->data, got) || memcmp(wb->data, "RIFF", 4) == 0) return 0;
    if (rar_detect(wb->data, got) == RAR_VER_NONE) {
        if (same < 3) return 0;
        un_log("unknown set: files=%zu alike=%zu magic=%02X%02X%02X%02X", doc->file_count, same, wb->data[0], wb->data[1], wb->data[2], wb->data[3]);
        return -20;
    }
    if (rar_parse_first_file(wb->data, got, &lead) != 0 || !lead.is_store || lead.is_encrypted) return -20;
    if (!lead.split_before && !lead.split_after) return 0;
    uint64_t *num = (uint64_t *)calloc(cap, sizeof(*num));
    if (!num) return -1;
    int ahead = prefetch_ahead();
    for (size_t k = 0; k < doc->file_count && count < cap; k++) {
        for (size_t j = k; j < k + (size_t)ahead && j < doc->file_count; j++)
            if (doc->files[j].segment_count && !nzb_is_extra_name(doc->files[j].filename))
                prefetch_seg(id, HEAD_KEY(j), &doc->files[j].segments[0]);
        probe.file = &doc->files[k];
        if (!probe.file->segment_count || nzb_is_extra_name(probe.file->filename)) continue;
        rc = get_seg_copy(id, HEAD_KEY(k), probe.file->segments[0].msgid, probe.file->segments[0].bytes, wb, &got, NULL);
        if (rc != 0) { /* may be repair data, may be a part: the sizes tell later */
            un_log("hidden set: file %zu unreadable rc=%d", k, rc);
            continue;
        }
        if (rar_parse_first_file(wb->data, got, &re) != 0 || strcmp(re.filename, lead.filename) != 0) continue;
        /* RAR4 does not say its number in front: the first part is known, the others keep their order. */
        uint64_t n = re.version == RAR_VER_5 ? re.volume : re.split_before ? k + 1 : 0;
        size_t at = count;
        while (at > 0 && num[at - 1] > n) at--;
        if (at > 0 && num[at - 1] == n) continue; /* posted twice */
        for (size_t j = count; j > at; j--) { out[j] = out[j - 1]; num[j] = num[j - 1]; }
        out[at] = probe.file;
        num[at] = n;
        count++;
    }
#undef HEAD_KEY
    int whole = count > 1 && num[0] == 0 && (lead.version != RAR_VER_5 || num[count - 1] == count - 1);
    un_log("hidden set: RAR%d parts=%zu last=%llu", (int)lead.version, count, count ? (unsigned long long)num[count - 1] : 0ULL);
    free(num);
    return whole ? (int)count : -430;
}

/* ---------- HTTP helpers ---------- */
static int send_all_fd(int fd, const void *buf, size_t len) {
    const uint8_t *p = (const uint8_t *)buf;
    while (len > 0) {
        ssize_t n = send(fd, p, len, MSG_NOSIGNAL);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return -1;
        p += n;
        len -= (size_t)n;
    }
    return 0;
}

static void send_json(int cfd, int code, const char *status, const char *json) {
    char hdr[512];
    int n = snprintf(hdr, sizeof(hdr),
        "HTTP/1.1 %d %s\r\n"
        "Content-Type: application/json; charset=utf-8\r\n"
        "Content-Length: %zu\r\n"
        "Connection: close\r\n\r\n",
        code, status, strlen(json));
    send_all_fd(cfd, hdr, (size_t)n);
    send_all_fd(cfd, json, strlen(json));
}

/* ---------- Minimal HTTP/HTTPS GET with redirects (for Newznab & NZB fetch) ---------- */
typedef struct {
    char scheme[16];
    char host[256];
    char port[16];
    char path[2048];
} SimpleUrl;

static int parse_simple_url(const char *url, SimpleUrl *u) {
    memset(u, 0, sizeof(*u));
    const char *sep = strstr(url, "://");
    if (!sep) return -1;
    size_t sl = (size_t)(sep - url);
    if (sl == 0 || sl >= sizeof(u->scheme)) return -1;
    memcpy(u->scheme, url, sl); u->scheme[sl] = '\0';
    const char *p = sep + 3;
    const char *slash = strchr(p, '/');
    size_t hl = slash ? (size_t)(slash - p) : strlen(p);
    if (hl == 0 || hl >= 280) return -1;
    char hp[280];
    memcpy(hp, p, hl); hp[hl] = '\0';
    char *col = strrchr(hp, ':');
    if (col) {
        *col = '\0';
        snprintf(u->host, sizeof(u->host), "%s", hp);
        snprintf(u->port, sizeof(u->port), "%s", col + 1);
    } else {
        snprintf(u->host, sizeof(u->host), "%s", hp);
        snprintf(u->port, sizeof(u->port), "%s", strcasecmp(u->scheme, "https") == 0 ? "443" : "80");
    }
    snprintf(u->path, sizeof(u->path), "%s", slash ? slash : "/");
    return 0;
}

static const char *find_ci(const char *hay, const char *needle);

static char *http_get_body(const char *url, size_t max_bytes, size_t *out_len) {
    *out_len = 0;
    char cur_url[2400];
    snprintf(cur_url, sizeof(cur_url), "%s", url);

    for (int hop = 0; hop <= UN_MAX_REDIRECT; hop++) {
        SimpleUrl u;
        if (parse_simple_url(cur_url, &u) != 0) return NULL;
        UsenetConfig tc;
        memset(&tc, 0, sizeof(tc));
        snprintf(tc.host, sizeof(tc.host), "%s", u.host);
        snprintf(tc.port, sizeof(tc.port), "%s", u.port);
        tc.use_tls = (strcasecmp(u.scheme, "https") == 0);

        UnConn c;
        if (unconn_connect(&c, &tc) != 0) return NULL;
        struct timeval tv = { 30, 0 }; /* a search can take an indexer a while */
        setsockopt(c.fd, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
        /* Servers build their links from this, so the port belongs to it. */
        char host_line[280];
        snprintf(host_line, sizeof(host_line), strcmp(u.port, tc.use_tls ? "443" : "80") == 0 ? "%s" : "%s:%s", u.host, u.port);
        char req[2800];
        int rn = snprintf(req, sizeof(req),
            "GET %s HTTP/1.1\r\nHost: %s\r\nUser-Agent: ps5-usenet/%s\r\nConnection: close\r\n\r\n",
            u.path, host_line, UN_VERSION);
        if (unconn_send_all(&c, req, (size_t)rn) != 0) { unconn_close(&c); return NULL; }

        char *raw = (char *)malloc(max_bytes + 8192);
        if (!raw) { unconn_close(&c); return NULL; }
        size_t got = 0;
        while (got < max_bytes + 8191) {
            ssize_t n = unconn_recv_some(&c, raw + got, (max_bytes + 8191) - got);
            if (n <= 0) break;
            got += (size_t)n;
        }
        unconn_close(&c);
        raw[got] = '\0';

        char *sep = strstr(raw, "\r\n\r\n");
        if (!sep) { free(raw); return NULL; }
        *sep = '\0';
        const char *sp = strchr(raw, ' ');
        int code = sp ? atoi(sp + 1) : 0;
        if (code == 301 || code == 302 || code == 303 || code == 307 || code == 308) {
            const char *loc = find_ci(raw, "\r\nLocation:");
            if (!loc) { free(raw); return NULL; }
            loc += 11;
            while (*loc == ' ' || *loc == '\t') loc++;
            const char *eol = strstr(loc, "\r\n");
            size_t llen = eol ? (size_t)(eol - loc) : strlen(loc);
            if (llen == 0 || llen >= sizeof(cur_url)) { free(raw); return NULL; }
            if (loc[0] == '/' && loc[1] == '/') {
                snprintf(cur_url, sizeof(cur_url), "%s:%.*s", u.scheme, (int)llen, loc);
            } else if (loc[0] == '/') {
                snprintf(cur_url, sizeof(cur_url), "%s://%s%.*s", u.scheme, host_line, (int)llen, loc);
            } else {
                memcpy(cur_url, loc, llen); cur_url[llen] = '\0';
            }
            free(raw);
            continue;
        }
        if (code < 200 || code >= 300) { free(raw); return NULL; }
        char *body = sep + 4;
        size_t blen = got - (size_t)(body - raw);
        if (find_ci(raw, "Transfer-Encoding:") && find_ci(raw, "chunked")) {
            char *dec = (char *)malloc(blen + 1);
            if (!dec) { free(raw); return NULL; }
            size_t di = 0, bi = 0;
            while (bi < blen) {
                char *eol = strstr(body + bi, "\r\n");
                if (!eol) break;
                size_t csz = (size_t)strtoull(body + bi, NULL, 16);
                bi = (size_t)(eol + 2 - body);
                if (csz == 0 || csz > blen - bi) break;
                memcpy(dec + di, body + bi, csz);
                di += csz;
                bi += csz;
                if (bi + 2 <= blen && body[bi] == '\r' && body[bi + 1] == '\n') bi += 2;
            }
            dec[di] = '\0';
            free(raw);
            *out_len = di;
            return dec;
        }
        memmove(raw, body, blen);
        raw[blen] = '\0';
        *out_len = blen;
        return raw;
    }
    return NULL;
}

/* ---------- Newznab XML result cache (maps short token -> NZB URL) ---------- */
typedef struct {
    int used;
    char token[24];
    char title[256];
    char indexer[64];
    uint64_t size;
    char nzb_url[1536];
} NzbResult;

static NzbResult g_results[UN_MAX_RESULTS];
static uint32_t g_next_tok = 1;
static pthread_mutex_t g_res_mu = PTHREAD_MUTEX_INITIALIZER;

static void xml_unesc_simple(const char *s, size_t len, char *out, size_t cap) {
    size_t j = 0;
    for (size_t i = 0; i < len && j + 1 < cap; ) {
        if (s[i] == '&') {
            if (len - i >= 5 && strncmp(s + i, "&amp;", 5) == 0) { out[j++] = '&'; i += 5; continue; }
            if (len - i >= 4 && strncmp(s + i, "&lt;", 4) == 0) { out[j++] = '<'; i += 4; continue; }
            if (len - i >= 4 && strncmp(s + i, "&gt;", 4) == 0) { out[j++] = '>'; i += 4; continue; }
            if (len - i >= 6 && strncmp(s + i, "&quot;", 6) == 0) { out[j++] = '"'; i += 6; continue; }
        }
        out[j++] = s[i++];
    }
    out[j] = '\0';
}

static void json_esc(const char *s, char *out, size_t cap) {
    size_t j = 0;
    for (size_t i = 0; s[i] && j + 2 < cap; i++) {
        unsigned char c = (unsigned char)s[i];
        if (c == '"' || c == '\\') { out[j++] = '\\'; out[j++] = (char)c; }
        else if (c < 0x20) { out[j++] = ' '; }
        else { out[j++] = (char)c; }
    }
    out[j] = '\0';
}

static int cmp_nzb_size_desc(const void *a, const void *b) {
    const NzbResult *ra = (const NzbResult *)a;
    const NzbResult *rb = (const NzbResult *)b;
    if (ra->size < rb->size) return 1;
    if (ra->size > rb->size) return -1;
    return 0;
}

static int parse_newznab_xml(const char *xml, const char *indexer_name, NzbResult *out, int max_out) {
    int count = 0;
    const char *p = xml;
    while (count < max_out) {
        const char *it = strstr(p, "<item>");
        if (!it) break;
        const char *ie = strstr(it, "</item>");
        if (!ie) break;

        NzbResult r;
        memset(&r, 0, sizeof(r));
        snprintf(r.indexer, sizeof(r.indexer), "%s", indexer_name);

        const char *t1 = strstr(it, "<title>");
        const char *t2 = t1 ? strstr(t1 + 7, "</title>") : NULL;
        if (t1 && t2 && t2 < ie) xml_unesc_simple(t1 + 7, (size_t)(t2 - (t1 + 7)), r.title, sizeof(r.title));

        const char *l1 = strstr(it, "<link>");
        const char *l2 = l1 ? strstr(l1 + 6, "</link>") : NULL;
        if (l1 && l2 && l2 < ie) xml_unesc_simple(l1 + 6, (size_t)(l2 - (l1 + 6)), r.nzb_url, sizeof(r.nzb_url));

        const char *en = strstr(it, "<enclosure");
        if (en && en < ie) {
            const char *en_end = strchr(en, '>');
            if (en_end && en_end < ie) {
                const char *ln = find_ci(en, "length=\"");
                if (ln && ln < en_end) r.size = strtoull(ln + 8, NULL, 10);
                if (!r.nzb_url[0]) {
                    const char *uu = find_ci(en, "url=\"");
                    const char *ue = uu ? strchr(uu + 5, '"') : NULL;
                    if (uu && ue && ue < en_end) xml_unesc_simple(uu + 5, (size_t)(ue - (uu + 5)), r.nzb_url, sizeof(r.nzb_url));
                }
            }
        }
        if (r.title[0] && r.nzb_url[0]) {
            out[count++] = r;
        }
        p = ie + 7;
    }
    return count;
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

static const char *find_ci(const char *hay, const char *needle) {
    size_t nlen = strlen(needle);
    for (; *hay; hay++) {
        if (strncasecmp(hay, needle, nlen) == 0) return hay;
    }
    return NULL;
}

/* ---------- Series lookup ----------
 * Most indexers cannot search a series by IMDb id, only by TVDB id or name. */
typedef struct {
    char imdb[32];
    unsigned long tvdb;
    char name[160];
} ShowInfo;
static ShowInfo g_shows[64];
static int g_show_next = 0;
static pthread_mutex_t g_show_mu = PTHREAD_MUTEX_INITIALIZER;

/* Value of the first "key":"text" or "key":number in a JSON text. */
static int json_first(const char *j, const char *key, char *out, size_t cap) {
    char pat[48];
    snprintf(pat, sizeof(pat), "\"%s\":", key);
    const char *p = strstr(j, pat);
    if (!p) return -1;
    p += strlen(pat);
    while (*p == ' ') p++;
    int quoted = *p == '"';
    if (quoted) p++;
    size_t n = 0;
    while (*p && n + 1 < cap && (quoted ? *p != '"' : (*p >= '0' && *p <= '9'))) {
        if (*p == '\\' && p[1]) p++;
        out[n++] = *p++;
    }
    out[n] = '\0';
    return n > 0 ? 0 : -1;
}

static int show_lookup(const char *imdb_digits, ShowInfo *out) {
    memset(out, 0, sizeof(*out));
    pthread_mutex_lock(&g_show_mu);
    for (int i = 0; i < 64; i++) {
        if (g_shows[i].imdb[0] && strcmp(g_shows[i].imdb, imdb_digits) == 0) {
            *out = g_shows[i];
            pthread_mutex_unlock(&g_show_mu);
            return 0;
        }
    }
    pthread_mutex_unlock(&g_show_mu);

    char url[256], num[24];
    size_t len = 0;
    snprintf(url, sizeof(url), "https://api.tvmaze.com/lookup/shows?imdb=tt%s", imdb_digits);
    char *j = http_get_body(url, 1024u * 1024u, &len);
    if (j) {
        (void)json_first(j, "name", out->name, sizeof(out->name));
        if (json_first(j, "thetvdb", num, sizeof(num)) == 0) out->tvdb = strtoul(num, NULL, 10);
        free(j);
    }
    if (!out->tvdb || !out->name[0]) {
        snprintf(url, sizeof(url), "https://v3-cinemeta.strem.io/meta/series/tt%s.json", imdb_digits);
        j = http_get_body(url, 4u * 1024u * 1024u, &len);
        if (j) {
            if (!out->name[0]) (void)json_first(j, "name", out->name, sizeof(out->name));
            if (!out->tvdb && json_first(j, "tvdb_id", num, sizeof(num)) == 0) out->tvdb = strtoul(num, NULL, 10);
            free(j);
        }
    }
    un_log("show tt%s tvdb=%lu name=%s", imdb_digits, out->tvdb, out->name[0] ? out->name : "?");
    if (!out->tvdb && !out->name[0]) return -1;
    snprintf(out->imdb, sizeof(out->imdb), "%s", imdb_digits);
    pthread_mutex_lock(&g_show_mu);
    g_shows[g_show_next++ % 64] = *out;
    pthread_mutex_unlock(&g_show_mu);
    return 0;
}

static void query_escape(const char *src, char *dst, size_t cap) {
    size_t n = 0;
    for (; *src && n + 4 < cap; src++) {
        unsigned char c = (unsigned char)*src;
        if ((c >= '0' && c <= '9') || (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z')) dst[n++] = (char)c;
        else if (c == '\'') continue; /* release names leave it out */
        else if (c < 0x80) dst[n++] = '+';
        else n += (size_t)snprintf(dst + n, cap - n, "%%%02X", c);
    }
    dst[n] = '\0';
}

/* A name search also finds other shows: the release must start with this name. */
static int same_show(const char *release, const char *show) {
    for (;;) {
        while (*show && !isalnum((unsigned char)*show)) show++;
        while (*release && !isalnum((unsigned char)*release)) release++;
        if (!*show) return 1;
        if (tolower((unsigned char)*show) != tolower((unsigned char)*release)) return 0;
        show++;
        release++;
    }
}

/* One indexer search; returns how many results were added. */
static int newznab_search(const char *base, const char *key, const char *name, const char *query,
                          NzbResult *out, int cap) {
    char qurl[1536];
    snprintf(qurl, sizeof(qurl), "%s?%s&apikey=%s", base, query, key);
    size_t blen = 0;
    char *xml = http_get_body(qurl, 2u * 1024u * 1024u, &blen);
    if (!xml) { un_log("newznab query failed indexer=%s", name); return 0; }
    int got = parse_newznab_xml(xml, name, out, cap);
    if (got == 0) {
        const char *err = strstr(xml, "<error");
        const char *d = err ? strstr(err, "description=\"") : NULL;
        if (d) un_log("newznab indexer=%s says: %.80s", name, d + 13);
    }
    free(xml);
    return got;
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

/* Sends the video, or the asked part of it. The caller holds `n` and closes `cfd`. */
static void serve_stream(int cfd, const char *method, const char *hdr, ActiveNzb *n, int peek) {
    const NzbFile *vf = n->video;
    const char *id_copy = n->id;
    pthread_mutex_lock(&g_nzb_mu);
    uint64_t seg_sz = n->seg_size_est;
    uint64_t total_sz = n->total_size_est;
    uint64_t payload_off = n->payload_offset;
    Volume *vols = n->vols;
    size_t nvols = n->nvols;
    pthread_mutex_unlock(&g_nzb_mu);

    GrowBuf wb = {0};

    if (seg_sz == 0) {
        const NzbFile **set = (const NzbFile **)calloc(UN_MAX_VOLS, sizeof(*set));
        int gap = 0;
        size_t cnt = set ? nzb_split_set(&n->doc, set, UN_MAX_VOLS, &gap) : 0;
        if (gap) {
            un_log("split set: a part is not in the list");
            free(set);
            send_json(cfd, 502, "Bad Gateway", "{\"error\":\"missing\"}");
            return;
        }
        if (set && cnt < 2) {
            int hs = hidden_set(id_copy, &n->doc, vf, set, UN_MAX_VOLS, &wb);
            if (hs < 0) {
                free(set);
                free(wb.data);
                send_json(cfd, hs == -20 ? 415 : 502, hs == -20 ? "Unsupported Media Type" : "Bad Gateway", hs == -20 ? "{\"error\":\"packed\"}"
                    : hs == -430 || hs == -423 || hs == -420 || hs == -451 ? "{\"error\":\"missing\"}" : "{\"error\":\"unreadable\"}");
                return;
            }
            cnt = (size_t)hs;
            /* One file: its first pieces come side by side. Not sooner: the numbers of a set are not known before. */
            pthread_mutex_lock(&g_cache_mu);
            uint64_t early = ++g_reader;
            for (size_t k = 0; cnt == 0 && k < 3 && k < vf->segment_count; k++)
                (void)seg_queue(id_copy, k, &vf->segments[k], early);
            for (size_t k = vf->segment_count > UN_TAIL ? vf->segment_count - UN_TAIL : 0; cnt == 0 && k < vf->segment_count; k++)
                (void)seg_queue(id_copy, k, &vf->segments[k], early);
            pthread_mutex_unlock(&g_cache_mu);
        }
        Volume *v = cnt > 1 ? (Volume *)calloc(cnt, sizeof(*v)) : NULL;
        if (v) {
            for (size_t i = 0; i < cnt; i++) v[i].file = set[i];
            size_t sz = 0;
            uint64_t tot = 0;
            int rc = volumes_prepare(id_copy, v, cnt, &wb, &sz, &tot);
            for (size_t i = 0; i < cnt && rc == 0; i++) rc = volume_whole(&v[i], sz);
            if (rc != 0) {
                free(v);
                free(set);
                free(wb.data);
                send_json(cfd, rc == -20 ? 415 : 502, rc == -20 ? "Unsupported Media Type" : "Bad Gateway", rc == -20 ? "{\"error\":\"packed\"}"
                    : rc == -430 || rc == -423 || rc == -420 || rc == -451 ? "{\"error\":\"missing\"}" : "{\"error\":\"unreadable\"}");
                return;
            }
            seg_sz = sz;
            total_sz = tot;
            payload_off = 0;
            pthread_mutex_lock(&g_nzb_mu);
            if (n->vols) { free(v); vols = n->vols; } /* another request was first */
            else { n->vols = vols = v; n->nvols = cnt; }
            nvols = cnt;
            n->seg_size_est = seg_sz;
            n->total_size_est = total_sz;
            n->payload_offset = 0;
            pthread_mutex_unlock(&g_nzb_mu);
        }
        free(set);
    }

    /* A video that starts right away: no need to wait for the whole first piece. */
    uint64_t part = 0, whole = 0;
    if (seg_sz == 0 && seg_peek_video(id_copy, 0, &vf->segments[0], &wb, &part, &whole)) {
        Volume all = { vf, 0, whole };
        if (volume_whole(&all, part) != 0) {
            free(wb.data);
            send_json(cfd, 502, "Bad Gateway", "{\"error\":\"missing\"}");
            return;
        }
        seg_sz = part;
        total_sz = whole;
        payload_off = 0;
        pthread_mutex_lock(&g_nzb_mu);
        n->seg_size_est = seg_sz;
        n->total_size_est = total_sz;
        n->payload_offset = 0;
        pthread_mutex_unlock(&g_nzb_mu);
    }

    /* Probe seg 0 once to learn exact decoded segment size, magic, & RAR store unwrap */
    if (seg_sz == 0) {
        size_t got = 0;
        YencState y;
        memset(&y, 0, sizeof(y));
        int rc = get_seg_copy(id_copy, 0, vf->segments[0].msgid, vf->segments[0].bytes, &wb, &got, &y);
        if (rc != 0 || got == 0) {
            un_log("seg0 failed id=%s rc=%d num0=%d segs=%zu seg0_bytes=%llu files=%zu file='%s'",
                   id_copy, rc, vf->segments[0].number, vf->segment_count,
                   (unsigned long long)vf->segments[0].bytes, n->doc.file_count, vf->filename);
            for (size_t fi = 0; fi < n->doc.file_count && fi < 12; fi++) {
                un_log("  file %zu segs=%zu bytes=%llu '%s'", fi, n->doc.files[fi].segment_count,
                       (unsigned long long)n->doc.files[fi].approx_total_bytes, n->doc.files[fi].filename);
            }
            free(wb.data);
            send_json(cfd, 502, "Bad Gateway", rc == -430 || rc == -423 || rc == -420 || rc == -451
                ? "{\"error\":\"missing\"}" : "{\"error\":\"unreadable\"}");
            return;
        }
        const uint8_t *work = wb.data;
        if (got > 8 && (memcmp(work, "7z\xBC\xAF", 4) == 0 || memcmp(work, "PAR2", 4) == 0 || memcmp(work, "PK\x03\x04", 4) == 0)) {
            un_log("packed file cannot be streamed: '%s'", vf->filename);
            free(wb.data);
            send_json(cfd, 415, "Unsupported Media Type", "{\"error\":\"packed\"}");
            return;
        }
        seg_sz = got;
        total_sz = y.total_size > 0 ? y.total_size : (uint64_t)got * vf->segment_count;
        payload_off = 0;
        un_log("seg0 id=%s num0=%d num1=%d numN=%d file='%s' files=%zu segs=%zu seg0_got=%zu y_total=%llu pbegin=%llu pend=%llu pcrc_ok=%d magic=%02X%02X%02X%02X%02X%02X%02X%02X",
               id_copy,
               vf->segments[0].number,
               vf->segment_count > 1 ? vf->segments[1].number : -1,
               vf->segments[vf->segment_count - 1].number,
               vf->filename, n->doc.file_count, vf->segment_count, got,
               (unsigned long long)y.total_size,
               (unsigned long long)y.part_begin, (unsigned long long)y.part_end,
               y.has_pcrc32 ? (y.running_crc == y.expected_pcrc32) : -1,
               got>0?work[0]:0, got>1?work[1]:0, got>2?work[2]:0, got>3?work[3]:0,
               got>4?work[4]:0, got>5?work[5]:0, got>6?work[6]:0, got>7?work[7]:0);

        RarEntry re;
        if (rar_detect(work, got) != RAR_VER_NONE && rar_parse_first_file(work, got, &re) == 0) {
            un_log("RAR%d entry='%s' store=%d enc=%d split_after=%d off=%llu unp=%llu",
                   (int)re.version, re.filename, re.is_store, re.is_encrypted,
                   re.split_after, (unsigned long long)re.data_offset, (unsigned long long)re.unpack_size);
            if (re.is_store && !re.is_encrypted && re.data_offset < total_sz) {
                payload_off = re.data_offset;
                if (!re.split_after && re.unpack_size > 0 && re.unpack_size <= total_sz - payload_off) {
                    total_sz = re.unpack_size;
                } else {
                    total_sz -= payload_off;
                }
            }
        }
        Volume all = { vf, payload_off, total_sz };
        if (volume_whole(&all, seg_sz) != 0) {
            free(wb.data);
            send_json(cfd, 502, "Bad Gateway", "{\"error\":\"missing\"}");
            return;
        }
        pthread_mutex_lock(&g_nzb_mu);
        n->seg_size_est = seg_sz;
        n->total_size_est = total_sz;
        n->payload_offset = payload_off;
        pthread_mutex_unlock(&g_nzb_mu);
    }

    int64_t r_start = 0, r_end = (int64_t)total_sz - 1;
    int is_partial = 0;
    const char *rp = find_ci(hdr, "Range:");
    if (rp) {
        const char *eq = find_ci(rp, "bytes=");
        if (eq) {
            eq += 6;
            const char *dash = strchr(eq, '-');
            if (dash) {
                is_partial = 1;
                r_start = strtoll(eq, NULL, 10);
                if (dash[1] >= '0' && dash[1] <= '9') r_end = strtoll(dash + 1, NULL, 10);
            }
        }
    }
    if (r_end >= (int64_t)total_sz) r_end = (int64_t)total_sz - 1;
    int64_t clen = r_end - r_start + 1;

    char resp[512];
    int rn = is_partial
        ? snprintf(resp, sizeof(resp),
            "HTTP/1.1 206 Partial Content\r\n"
            "Content-Type: video/x-matroska\r\n"
            "Accept-Ranges: bytes\r\n"
            "Content-Range: bytes %lld-%lld/%lld\r\n"
            "Content-Length: %lld\r\nConnection: close\r\n\r\n",
            (long long)r_start, (long long)r_end, (long long)total_sz, (long long)clen)
        : snprintf(resp, sizeof(resp),
            "HTTP/1.1 200 OK\r\n"
            "Content-Type: video/x-matroska\r\n"
            "Accept-Ranges: bytes\r\n"
            "Content-Length: %lld\r\nConnection: close\r\n\r\n",
            (long long)clen);
    if (send_all_fd(cfd, resp, (size_t)rn) != 0 || strcmp(method, "HEAD") == 0) {
        free(wb.data);
        return;
    }

    Volume single = { vf, payload_off, total_sz };
    if (!vols) { vols = &single; nvols = 1; }
    int64_t pos = r_start;
    size_t vi = 0;
    uint64_t vbase = 0; /* position of part vi in the video */
    int blanks = 0, run = 0;
    /* Number 0 comes after everybody else's. */
    uint64_t reader = peek ? 0 : reader_new(), t0 = now_ms();
    while (pos <= r_end && !g_stop) {
        while (vi < nvols && (uint64_t)pos >= vbase + vols[vi].len) vbase += vols[vi++].len;
        if (vi >= nvols) break;
        const NzbFile *file = vols[vi].file;
        uint64_t in_vol = (uint64_t)pos - vbase;
        uint64_t raw_pos = in_vol + vols[vi].off;
        size_t si = (size_t)(raw_pos / seg_sz);
        size_t soff = (size_t)(raw_pos % seg_sz);
        if (si >= file->segment_count) break;
        if (run == 0 && r_start == 0 && !peek) {
            /* The player looks at the end next: there is the list of places to jump to. */
            const NzbFile *lf = vols[nvols - 1].file;
            pthread_mutex_lock(&g_cache_mu);
            for (size_t k = lf->segment_count > UN_TAIL ? lf->segment_count - UN_TAIL : 0; k < lf->segment_count; k++)
                (void)seg_queue(id_copy, VOL_SEG(nvols - 1, k), &lf->segments[k], reader);
            pthread_mutex_unlock(&g_cache_mu);
        }
        if (!peek) schedule_seg_prefetch(id_copy, vols, nvols, vi, si, reader, run);
        else {
            /* This piece and the next, when that much is asked for. */
            pthread_mutex_lock(&g_cache_mu);
            for (size_t k = 0; k < 2 && si + k < file->segment_count && (k == 0 || pos + (int64_t)(seg_sz - soff) <= r_end); k++)
                (void)seg_queue(id_copy, VOL_SEG(vi, si + k), &file->segments[si + k], reader);
            pthread_mutex_unlock(&g_cache_mu);
        }
        /* The piece goes out while it arrives, up to `lim`: the end of the part or of the request. */
        uint64_t left = vols[vi].len - in_vol;
        if (left > (uint64_t)(r_end - pos + 1)) left = (uint64_t)(r_end - pos + 1);
        uint64_t lim = soff + left;
        size_t at = soff, total = 0;
        int rc = 0, sent = 1;
        while (at < lim && total == 0 && rc == 0 && sent) {
            size_t n = 0;
            rc = seg_read(cfd, id_copy, VOL_SEG(vi, si), &file->segments[si], reader, at, 0, &wb, &n, &total, NULL, NULL);
            if (rc != 0 || n == 0) continue;
            if (n > lim - at) n = (size_t)(lim - at);
            if (run == 0 && at == soff && !peek)
                stream_log(id_copy, VOL_SEG(vi, si), r_start, now_ms() - t0);
            sent = send_all_fd(cfd, wb.data, n) == 0;
            at += n;
        }
        if (!sent || rc == RC_GONE) break;
        run++;
        int gone = rc == -430 || rc == -423 || rc == -420 || rc == -451 || rc == -4;
        if (at < lim && at < seg_sz && si + 1 < file->segment_count && (rc == 0 || gone) && blanks < 8) {
            /* A damaged piece costs a moment of the picture, not the rest of the film. */
            un_log("stream part %zu seg %zu is damaged (rc=%d, %zu bytes of %llu, listed %llu), left blank", vi, si, rc, at,
                   (unsigned long long)seg_sz, (unsigned long long)file->segments[si].bytes);
            static const uint8_t zero[16384];
            uint64_t to = lim < seg_sz ? lim : seg_sz;
            while (at < to && sent) {
                size_t n = to - at < sizeof(zero) ? (size_t)(to - at) : sizeof(zero);
                sent = send_all_fd(cfd, zero, n) == 0;
                at += n;
            }
            if (!sent) break;
            rc = 0;
            blanks++;
        }
        if (rc != 0 || at == soff) {
            un_log("stream part %zu seg %zu fetch failed (rc=%d, %zu bytes of %llu, wanted from %zu)", vi, si, rc, at, (unsigned long long)seg_sz, soff);
            break;
        }
        pos += (int64_t)(at - soff);
        pthread_mutex_lock(&g_stat_mu); g_bytes_served += at - soff; pthread_mutex_unlock(&g_stat_mu);
    }

    reader_end(reader);
    if (pos - r_start > 8 * 1024 * 1024)
        un_log("stream sent %lld MB in %llu ms", (long long)((pos - r_start) >> 20), (unsigned long long)(now_ms() - t0));
    free(wb.data);
}

/* ---------- One indexer's answer ---------- */
#define UN_ASK 32
typedef struct {
    const IndexerCfg *ix;
    const char *imdb;
    const ShowInfo *show;
    int season, ep, episode;
    int started, got;
    pthread_t th;
    NzbResult out[UN_ASK];
} IndexerAsk;

static void *indexer_ask(void *arg) {
    IndexerAsk *a = (IndexerAsk *)arg;
    const char *base = a->ix->url, *key = a->ix->api_key, *iname = a->ix->name;
    char query[640];
    int got = 0;
    NzbResult *dst = a->out;
    int room = UN_ASK;
    if (!a->episode) {
        snprintf(query, sizeof(query), "t=movie&imdbid=%s", a->imdb);
        got = newznab_search(base, key, iname, query, dst, room);
    } else {
        if (a->show->tvdb) {
            snprintf(query, sizeof(query), "t=tvsearch&tvdbid=%lu&season=%d&ep=%d", a->show->tvdb, a->season, a->ep);
            got = newznab_search(base, key, iname, query, dst, room);
        }
        if (got == 0 && a->show->name[0]) {
            char q[480];
            query_escape(a->show->name, q, sizeof(q));
            snprintf(query, sizeof(query), "t=tvsearch&q=%s&season=%d&ep=%d", q, a->season, a->ep);
            int n = newznab_search(base, key, iname, query, dst, room);
            for (int k = 0; k < n; k++)
                if (same_show(dst[k].title, a->show->name)) {
                    if (got != k) dst[got] = dst[k];
                    got++;
                }
        }
        if (got == 0) {
            snprintf(query, sizeof(query), "t=tvsearch&imdbid=%s&season=%d&ep=%d", a->imdb, a->season, a->ep);
            got = newznab_search(base, key, iname, query, dst, room);
        }
    }
    un_log("newznab indexer=%s tt%s s%d e%d results=%d", iname, a->imdb, a->season, a->ep, got);
    a->got = got;
    return NULL;
}

/* ---------- NZB files of the last videos: the same source opens at once the next time ---------- */
static void list_path(const char *url, char *out, size_t cap) {
    uint64_t h = 1469598103934665603ULL; /* the link holds a key, so only a number is kept */
    for (const unsigned char *p = (const unsigned char *)url; *p; p++) h = (h ^ *p) * 1099511628211ULL;
    snprintf(out, cap, UN_LIST_DIR "/%016llx.nzb", (unsigned long long)h);
}

static char *list_load(const char *url, size_t *len) {
    char path[96];
    list_path(url, path, sizeof(path));
    FILE *f = fopen(path, "rb");
    if (!f) return NULL;
    char *d = NULL;
    long n = -1;
    if (fseek(f, 0, SEEK_END) == 0 && (n = ftell(f)) > 0 && n < 48L * 1024 * 1024 && fseek(f, 0, SEEK_SET) == 0 &&
        (d = (char *)malloc((size_t)n + 1)) != NULL) {
        if (fread(d, 1, (size_t)n, f) == (size_t)n) { d[n] = 0; *len = (size_t)n; }
        else { free(d); d = NULL; }
    }
    fclose(f);
    if (d) (void)utimes(path, NULL); /* the oldest ones go first */
    return d;
}

static void list_save(const char *url, const char *d, size_t len) {
    char path[96], tmp[112];
    list_path(url, path, sizeof(path));
    snprintf(tmp, sizeof(tmp), "%s.new", path);
    mkdir(UN_LIST_DIR, 0777);
    FILE *f = fopen(tmp, "wb");
    if (!f) return;
    int ok = fwrite(d, 1, len, f) == len;
    ok = fclose(f) == 0 && ok;
    if (!ok || rename(tmp, path) != 0) { (void)unlink(tmp); return; }
    for (;;) {
        DIR *dir = opendir(UN_LIST_DIR);
        if (!dir) return;
        int count = 0;
        time_t old = 0;
        char oldest[384] = {0};
        for (struct dirent *e; (e = readdir(dir)) != NULL;) {
            if (e->d_name[0] == '.') continue;
            char p[384];
            struct stat st;
            snprintf(p, sizeof(p), UN_LIST_DIR "/%s", e->d_name);
            if (stat(p, &st) != 0) continue;
            count++;
            if (!oldest[0] || st.st_mtime < old) { old = st.st_mtime; snprintf(oldest, sizeof(oldest), "%s", p); }
        }
        closedir(dir);
        if (count <= UN_LISTS || unlink(oldest) != 0) return;
    }
}

static void *handle_client(void *arg) {
    int cfd = *(int *)arg;
    free(arg);
    struct timeval tv = { 30, 0 };
    setsockopt(cfd, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
    setsockopt(cfd, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));
    int one = 1;
    setsockopt(cfd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof(one));

    char hdr[8192];
    size_t used = 0, body_rem = 0;
    char *body_start = NULL;
    while (used + 1 < sizeof(hdr)) {
        ssize_t n = recv(cfd, hdr + used, sizeof(hdr) - 1 - used, 0);
        if (n <= 0) { close(cfd); return NULL; }
        used += (size_t)n;
        hdr[used] = '\0';
        char *end = strstr(hdr, "\r\n\r\n");
        if (end) {
            body_start = end + 4;
            body_rem = used - (size_t)(body_start - hdr);
            *end = '\0';
            break;
        }
    }
    if (!body_start) { close(cfd); return NULL; }

    char method[16] = {0}, target[1024] = {0};
    if (sscanf(hdr, "%15s %1023s", method, target) != 2) {
        send_json(cfd, 400, "Bad Request", "{\"error\":\"bad request\"}");
        close(cfd);
        return NULL;
    }

    if (!header_is_local(hdr, "Host") || !header_is_local(hdr, "Origin")) {
        send_json(cfd, 403, "Forbidden", "{\"error\":\"this console only\"}");
        close(cfd);
        return NULL;
    }

    if (strcmp(target, "/health") != 0 && strcmp(target, "/warm") != 0 && strcmp(target, "/ahead") != 0) {
        un_log("req %s %s", method, target);
    }

    /* Web pages of other programs get no access. */
    if (strcmp(method, "OPTIONS") == 0) {
        send_json(cfd, 405, "Method Not Allowed", "{\"error\":\"method not allowed\"}");
        close(cfd);
        return NULL;
    }

    if (strcmp(target, "/health") == 0) {
        UsenetConfig cfg;
        pthread_mutex_lock(&g_cfg_mu); cfg = g_cfg; pthread_mutex_unlock(&g_cfg_mu);
        int pool_alive = 0, pool_busy = 0;
        pthread_mutex_lock(&g_pool_mu);
        for (int i = 0; i < UN_MAX_CONNS; i++) {
            if (g_pool[i].alive) pool_alive++;
            if (g_pool[i].in_use) pool_busy++;
        }
        pthread_mutex_unlock(&g_pool_mu);
        char json[768];
        pthread_mutex_lock(&g_stat_mu);
        snprintf(json, sizeof(json),
            "{\"ok\":true,\"version\":\"%s\",\"port\":%d,\"tls\":%s,\"ca_loaded\":%s,"
            "\"configured\":%s,\"host\":\"%s\",\"conns\":%d,\"indexers\":%d,\"pool_alive\":%d,\"pool_busy\":%d,"
            "\"requests\":%llu,\"articles_ok\":%llu,\"articles_err\":%llu,\"bytes_served\":%llu}",
            UN_VERSION, UN_PORT, g_rng_ready ? "true" : "false", g_ca_loaded ? "true" : "false",
            cfg.loaded ? "true" : "false", cfg.loaded ? cfg.host : "", cfg.conns,
            cfg.indexer_count, pool_alive, pool_busy,
            (unsigned long long)g_requests, (unsigned long long)g_articles_ok,
            (unsigned long long)g_articles_err, (unsigned long long)g_bytes_served);
        pthread_mutex_unlock(&g_stat_mu);
        send_json(cfd, 200, "OK", json);
        close(cfd);
        return NULL;
    }

    if (strcmp(target, "/ahead") == 0) {
        uint64_t ready = 0;
        pthread_mutex_lock(&g_cache_mu);
        /* Without the piece that is being read. */
        size_t vol = g_at_vol, seg = g_at_seg + 1;
        while (g_at_id[0]) {
            int i = slot_find(g_at_id, VOL_SEG(vol, seg));
            if (i < 0 && seg > 0) { /* on in the next part? */
                vol++;
                seg = 0;
                continue;
            }
            if (i < 0 || (g_cache[i].state != SEG_HERE && g_cache[i].state != SEG_LOADING)) break;
            ready += g_cache[i].len;
            if (g_cache[i].state != SEG_HERE) break;
            seg++;
        }
        pthread_mutex_unlock(&g_cache_mu);
        char json[96];
        snprintf(json, sizeof(json), "{\"ahead\":%llu,\"down\":%llu}", (unsigned long long)ready,
                 (unsigned long long)__atomic_load_n(&g_down, __ATOMIC_RELAXED));
        send_json(cfd, 200, "OK", json);
        close(cfd);
        return NULL;
    }

    /* The app is open: stay logged in for a while. */
    if (strcmp(target, "/warm") == 0) {
        pthread_mutex_lock(&g_pool_mu);
        g_warm_until = now_ms() + UN_WARM_MS;
        pthread_cond_signal(&g_keep_cv);
        pthread_mutex_unlock(&g_pool_mu);
        send_json(cfd, 200, "OK", "{\"ok\":true}");
        close(cfd);
        return NULL;
    }

    /* Stremio / Nuvio Addon Manifest */
    if (strcmp(target, "/manifest.json") == 0) {
        static const char *manifest =
            "{\"id\":\"local.ps5.usenet\",\"version\":\"" UN_VERSION "\","
            "\"name\":\"PS5 Usenet (Native)\","
            "\"description\":\"Direct NNTP-over-TLS streaming on PS5 (zero PC required)\","
            "\"resources\":[\"stream\"],"
            "\"types\":[\"movie\",\"series\"],"
            "\"idPrefixes\":[\"tt\"],"
            "\"catalogs\":[]}";
        send_json(cfd, 200, "OK", manifest);
        close(cfd);
        return NULL;
    }

    /* Stremio / Nuvio Stream Lookup: /stream/movie/tt1234567.json or /stream/series/tt1234567:1:2.json */
    if ((strncmp(target, "/stream/movie/", 14) == 0 || strncmp(target, "/stream/series/", 15) == 0) &&
        strcmp(method, "GET") == 0) {
        int is_series = (target[8] == 's');
        const char *spec = target + (is_series ? 15 : 14);
        char clean[128];
        snprintf(clean, sizeof(clean), "%s", spec);
        char *dot = strstr(clean, ".json");
        if (dot) *dot = '\0';

        char imdb_digits[32] = {0};
        int season = 0, ep = 0;
        if (clean[0] == 't' && clean[1] == 't') {
            size_t k = 0;
            const char *p = clean + 2;
            while (*p >= '0' && *p <= '9' && k + 1 < sizeof(imdb_digits)) imdb_digits[k++] = *p++;
            if (is_series && *p == ':') {
                season = atoi(p + 1);
                const char *c2 = strchr(p + 1, ':');
                if (c2) ep = atoi(c2 + 1);
            }
        }
        UsenetConfig cfg;
        pthread_mutex_lock(&g_cfg_mu); cfg = g_cfg; pthread_mutex_unlock(&g_cfg_mu);
        if (!imdb_digits[0] || cfg.indexer_count == 0) {
            send_json(cfd, 200, "OK", "{\"streams\":[]}");
            close(cfd);
            return NULL;
        }

        NzbResult *found = (NzbResult *)calloc(UN_MAX_FOUND, sizeof(NzbResult));
        if (!found) { send_json(cfd, 500, "Err", "{\"streams\":[]}"); close(cfd); return NULL; }
        int total_found = 0;
        ShowInfo show;
        memset(&show, 0, sizeof(show));
        int episode = is_series && season > 0 && ep > 0;
        if (episode) (void)show_lookup(imdb_digits, &show);
        /* All indexers at the same time; the answers stay in the order of the settings. */
        IndexerAsk *ask = (IndexerAsk *)calloc((size_t)cfg.indexer_count, sizeof(*ask));
        pthread_attr_t attr;
        pthread_attr_init(&attr);
        pthread_attr_setstacksize(&attr, 512u * 1024u);
        for (int i = 0; ask && i < cfg.indexer_count; i++) {
            ask[i].ix = &cfg.indexers[i];
            ask[i].imdb = imdb_digits;
            ask[i].show = &show;
            ask[i].season = season;
            ask[i].ep = ep;
            ask[i].episode = episode;
            ask[i].started = i + 1 < cfg.indexer_count && pthread_create(&ask[i].th, &attr, indexer_ask, &ask[i]) == 0;
        }
        pthread_attr_destroy(&attr);
        for (int i = cfg.indexer_count - 1; ask && i >= 0; i--) if (!ask[i].started) (void)indexer_ask(&ask[i]);
        for (int i = 0; ask && i < cfg.indexer_count; i++) {
            if (ask[i].started) pthread_join(ask[i].th, NULL);
            for (int k = 0; k < ask[i].got && total_found < UN_MAX_FOUND; k++) found[total_found++] = ask[i].out[k];
        }
        free(ask);

        /* Default sort by file size descending (largest first) */
        if (total_found > 1) {
            qsort(found, (size_t)total_found, sizeof(NzbResult), cmp_nzb_size_desc);
        }

        char *resp = (char *)malloc(65536);
        if (!resp) { free(found); send_json(cfd, 500, "Err", "{\"streams\":[]}"); close(cfd); return NULL; }
        size_t off = (size_t)snprintf(resp, 65536, "{\"streams\":[");
        for (int i = 0; i < total_found && off + 1024 < 65536; i++) {
            char tok[24];
            pthread_mutex_lock(&g_res_mu);
            uint32_t tid = g_next_tok++;
            int slot = (int)((tid - 1) % UN_MAX_RESULTS);
            snprintf(tok, sizeof(tok), "u%u", tid);
            g_results[slot] = found[i];
            g_results[slot].used = 1;
            snprintf(g_results[slot].token, sizeof(g_results[slot].token), "%s", tok);
            pthread_mutex_unlock(&g_res_mu);

            char etitle[320];
            json_esc(found[i].title, etitle, sizeof(etitle));
            double gb = (double)found[i].size / (1024.0 * 1024.0 * 1024.0);
            off += (size_t)snprintf(resp + off, 65536 - off,
                "%s{\"name\":\"PS5 Usenet\\n%s\",\"title\":\"%s\\n%.2f GB\","
                "\"url\":\"http://127.0.0.1:%d/play/%s\"}",
                i > 0 ? "," : "", found[i].indexer, etitle, gb, UN_PORT, tok);
        }
        snprintf(resp + off, 65536 - off, "]}");
        send_json(cfd, 200, "OK", resp);
        free(resp);
        free(found);
        close(cfd);
        return NULL;
    }

    /* On-demand NZB grab + cached redirect: /play/<token> */
    if (strncmp(target, "/play/", 6) == 0 &&
        (strcmp(method, "GET") == 0 || strcmp(method, "HEAD") == 0)) {
        const char *tok = target + 6;
        /* Reuse already-loaded NZB for this token so reconnects/seeks are instant (<1 ms) */
        char cached_id[32] = {0};
        pthread_mutex_lock(&g_nzb_mu);
        for (int i = 0; i < UN_MAX_NZBS; i++) {
            if (g_nzbs[i] && g_nzbs[i]->token[0] && strcmp(g_nzbs[i]->token, tok) == 0) {
                snprintf(cached_id, sizeof(cached_id), "%s", g_nzbs[i]->id);
                g_nzbs[i]->last_use = ++g_nzb_clock;
                break;
            }
        }
        pthread_mutex_unlock(&g_nzb_mu);
        if (cached_id[0]) {
            char redir[256];
            int rn = snprintf(redir, sizeof(redir),
                "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:%d/stream/%s\r\n"
                "Content-Length: 0\r\nConnection: close\r\n\r\n",
                UN_PORT, cached_id);
            send_all_fd(cfd, redir, (size_t)rn);
            close(cfd);
            return NULL;
        }

        char nzb_url[1536] = {0};
        pthread_mutex_lock(&g_res_mu);
        for (int i = 0; i < UN_MAX_RESULTS; i++) {
            if (g_results[i].used && strcmp(g_results[i].token, tok) == 0) {
                snprintf(nzb_url, sizeof(nzb_url), "%s", g_results[i].nzb_url);
                break;
            }
        }
        pthread_mutex_unlock(&g_res_mu);
        if (!nzb_url[0]) {
            send_json(cfd, 404, "Not Found", "{\"error\":\"play token expired\"}");
            close(cfd);
            return NULL;
        }
        pool_fill(); /* logs in while the list of pieces downloads */
        uint64_t nzb_t0 = now_ms();
        size_t xlen = 0;
        char *xml = list_load(nzb_url, &xlen);
        int kept = xml != NULL;
        if (!xml) xml = http_get_body(nzb_url, 48u * 1024u * 1024u, &xlen);
        un_log("play tok=%s list of pieces: %zu bytes in %llu ms%s", tok, xlen, (unsigned long long)(now_ms() - nzb_t0), kept ? ", from the console" : "");
        if (!xml || xlen == 0) {
            un_log("play tok=%s nzb download failed (len=%zu)", tok, xlen);
            free(xml);
            send_json(cfd, 502, "Bad Gateway", "{\"error\":\"nzb download failed\"}");
            close(cfd);
            return NULL;
        }
        NzbDoc doc;
        if (nzb_parse(xml, xlen, &doc) != 0) {
            un_log("play tok=%s nzb parse failed (len=%zu)", tok, xlen);
            free(xml);
            send_json(cfd, 502, "Bad Gateway", "{\"error\":\"nzb parse failed\"}");
            close(cfd);
            return NULL;
        }
        if (!kept) list_save(nzb_url, xml, xlen);
        free(xml);
        const NzbFile *vf = nzb_pick_video_file(&doc);
        if (!vf || vf->segment_count == 0) {
            nzb_free(&doc);
            send_json(cfd, 502, "Bad Gateway", "{\"error\":\"no playable file\"}");
            close(cfd);
            return NULL;
        }
        char nid[32];
        if (nzb_add(&doc, vf, tok, nid, sizeof(nid)) != 0) {
            send_json(cfd, 503, "Service Unavailable", "{\"error\":\"out of memory\"}");
            close(cfd);
            return NULL;
        }

        char redir[256];
        int rn = snprintf(redir, sizeof(redir),
            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:%d/stream/%s\r\n"
            "Content-Length: 0\r\nConnection: close\r\n\r\n",
            UN_PORT, nid);
        send_all_fd(cfd, redir, (size_t)rn);
        close(cfd);
        return NULL;
    }

    if (strcmp(target, "/probe") == 0 && strcmp(method, "POST") == 0) {
        UsenetConfig cfg;
        pthread_mutex_lock(&g_cfg_mu); cfg = g_cfg; pthread_mutex_unlock(&g_cfg_mu);
        if (!cfg.loaded) {
            send_json(cfd, 400, "Bad Request", "{\"ok\":false,\"error\":\"not configured\"}");
            close(cfd);
            return NULL;
        }
        int idx = -1;
        if (pool_acquire(&cfg, &idx) != 0) {
            send_json(cfd, 502, "Bad Gateway", "{\"ok\":false,\"error\":\"pool acquire failed\"}");
            close(cfd);
            return NULL;
        }
        struct timespec t0, t1;
        clock_gettime(CLOCK_MONOTONIC, &t0);
        int bcode = 0, acode = 0;
        int rc = pool_open_slot(&g_pool[idx], &cfg, &bcode, &acode);
        clock_gettime(CLOCK_MONOTONIC, &t1);
        long ms = (t1.tv_sec - t0.tv_sec) * 1000L + (t1.tv_nsec - t0.tv_nsec) / 1000000L;
        pool_release(idx, rc == 0);
        char json[256];
        snprintf(json, sizeof(json),
            "{\"ok\":%s,\"rc\":%d,\"host\":\"%s\",\"banner_code\":%d,\"auth_code\":%d,\"handshake_ms\":%ld}",
            rc == 0 ? "true" : "false", rc, cfg.host, bcode, acode, ms);
        send_json(cfd, rc == 0 ? 200 : 502, rc == 0 ? "OK" : "Bad Gateway", json);
        close(cfd);
        return NULL;
    }

    if (strcmp(target, "/reload") == 0 && strcmp(method, "POST") == 0) {
        pool_reset_all();
        int rc = load_config();
        pthread_mutex_lock(&g_pool_mu);
        g_open_after = 0;
        g_pipe_bad = 0;
        pthread_cond_signal(&g_keep_cv);
        pthread_mutex_unlock(&g_pool_mu);
        send_json(cfd, rc == 0 ? 200 : 400, rc == 0 ? "OK" : "Bad Request",
                  rc == 0 ? "{\"ok\":true,\"configured\":true}" : "{\"ok\":false,\"configured\":false}");
        close(cfd);
        return NULL;
    }

    if (strcmp(target, "/shutdown") == 0 && strcmp(method, "POST") == 0) {
        send_json(cfd, 200, "OK", "{\"ok\":true,\"stopping\":true}");
        close(cfd);
        g_stop = 1;
        if (g_listen_fd >= 0) { shutdown(g_listen_fd, SHUT_RDWR); close(g_listen_fd); g_listen_fd = -1; }
        return NULL;
    }

    if (strcmp(target, "/nzb") == 0 && strcmp(method, "POST") == 0) {
        size_t clen = 0;
        const char *cl = find_ci(hdr, "Content-Length:");
        if (cl) clen = (size_t)strtoull(cl + 15, NULL, 10);
        if (clen == 0 || clen > 32u * 1024u * 1024u) {
            send_json(cfd, 400, "Bad Request", "{\"error\":\"invalid Content-Length\"}");
            close(cfd);
            return NULL;
        }
        char *xml = (char *)malloc(clen + 1);
        if (!xml) { close(cfd); return NULL; }
        size_t got = body_rem < clen ? body_rem : clen;
        if (got > 0) memcpy(xml, body_start, got);
        while (got < clen) {
            ssize_t n = recv(cfd, xml + got, clen - got, 0);
            if (n <= 0) break;
            got += (size_t)n;
        }
        xml[got] = '\0';

        NzbDoc doc;
        if (nzb_parse(xml, got, &doc) != 0) {
            free(xml);
            send_json(cfd, 400, "Bad Request", "{\"error\":\"nzb parse failed\"}");
            close(cfd);
            return NULL;
        }
        free(xml);

        const NzbFile *vf = nzb_pick_video_file(&doc);
        if (!vf || vf->segment_count == 0) {
            nzb_free(&doc);
            send_json(cfd, 400, "Bad Request", "{\"error\":\"no playable file in nzb\"}");
            close(cfd);
            return NULL;
        }

        char id_copy[32], fn_copy[256];
        snprintf(fn_copy, sizeof(fn_copy), "%s", vf->filename);
        size_t scount = vf->segment_count;
        if (nzb_add(&doc, vf, "", id_copy, sizeof(id_copy)) != 0) {
            send_json(cfd, 503, "Service Unavailable", "{\"error\":\"out of memory\"}");
            close(cfd);
            return NULL;
        }

        char json[640];
        snprintf(json, sizeof(json),
            "{\"ok\":true,\"id\":\"%s\",\"filename\":\"%s\",\"segments\":%zu,"
            "\"stream_url\":\"http://127.0.0.1:%d/stream/%s\"}",
            id_copy, fn_copy, scount, UN_PORT, id_copy);
        send_json(cfd, 200, "OK", json);
        close(cfd);
        return NULL;
    }

    if (strncmp(target, "/stream/", 8) == 0 &&
        (strcmp(method, "GET") == 0 || strcmp(method, "HEAD") == 0)) {
        pthread_mutex_lock(&g_stat_mu); g_requests++; pthread_mutex_unlock(&g_stat_mu);
        char *q = strchr(target, '?');
        int peek = q && strcmp(q, "?peek=1") == 0;
        if (peek) *q = 0;
        ActiveNzb *n = nzb_get(target + 8);
        if (n) {
            pthread_mutex_lock(&g_pool_mu); g_streams++; pthread_mutex_unlock(&g_pool_mu);
            pool_fill();
            serve_stream(cfd, method, hdr, n, peek);
            pthread_mutex_lock(&g_pool_mu); g_streams--; pthread_mutex_unlock(&g_pool_mu);
            nzb_put(n);
        } else {
            send_json(cfd, 404, "Not Found", "{\"error\":\"nzb id not found\"}");
        }
        close(cfd);
        return NULL;
    }

    send_json(cfd, 404, "Not Found", "{\"error\":\"not found\"}");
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
    addr.sin_port = htons(UN_PORT);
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
    if (*fails == 0) un_log("accept failed errno=%d", e);
    struct timespec rest = { .tv_sec = *fails < 5 ? 0 : 1, .tv_nsec = *fails < 5 ? 100000000L : 0 };
    nanosleep(&rest, NULL);
    if (++*fails < 5 || e == EMFILE || e == ENFILE || g_stop) return;
    if (g_listen_fd >= 0) { close(g_listen_fd); g_listen_fd = -1; }
    int fd = open_listener();
    if (fd < 0) return;
    g_listen_fd = fd;
    *fails = 0;
    un_log("port %d opened again", UN_PORT);
}

int main(void) {
    /* Ids must not repeat after a restart: the streaming buffer remembers links. */
    g_next_tok = g_next_id = ((uint32_t)time(NULL) % 1000000u) * 1000u + 1u;
    signal(SIGPIPE, SIG_IGN);
    mkdir("/data/usenet", 0777);
    struct stat old_log;
    if (stat(UN_LOG_PATH, &old_log) == 0 && old_log.st_size > 4 * 1024 * 1024) (void)rename(UN_LOG_PATH, UN_LOG_PATH ".old");
    g_log_fp = fopen(UN_LOG_PATH, "a");

    if (tls_global_init() != 0) { un_log("tls init failed"); return 1; }
    (void)load_config();

    g_listen_fd = open_listener();
    if (g_listen_fd < 0) {
        un_log("bind/listen :%d failed errno=%d", UN_PORT, errno);
        return 1;
    }
    un_log("ready v%s on 127.0.0.1:%d (tls=on ca=%d cache=%d segs)", UN_VERSION, UN_PORT, g_ca_loaded, UN_CACHE_SLOTS);

    /* The app reads this line in the file to see which version it ships. */
    un_log("NUVIO_HELPER_VERSION=" UN_VERSION ";");

    (void)spawn_detached(pool_keeper, NULL);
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
    un_log("stopped cleanly");
    if (g_log_fp) fclose(g_log_fp);
    return 0;
}
