/*
 * nuvio_engine.c — Unified bare-metal AGC GPU display + multi-threaded hardware
 * 4K HDR10/DV video playback engine for Nuvio RS (PPSA98787).
 *
 * Uses EVO-PLAYER-PS5's proven modules:
 *   - evo_agc_runtime (native 4K/1080p GPU scanout, HDR10 PQ switching, DV P5/7/8 shaders)
 *   - evo_vdec (libSceVideodec2 HW 4K AVC/HEVC/HEVC-Main10/VP9 + FFmpeg/dav1d SW fallback)
 *   - evo_dovi (Dolby Vision metadata & Profile 5/7/8 support)
 *   - evo_direct_mem / evo_hw
 * Plus our PS5-verified custom POSIX HTTP/1.1 Range AVIOContext (301-308 redirects,
 * IPv4 getaddrinfo override, 512 KiB buffer, 1 MiB SO_RCVBUF).
 */

#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netdb.h>
#include <netinet/in.h>
#include <poll.h>
#include <pthread.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>

#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/channel_layout.h>
#include <libavutil/dict.h>
#include <libavutil/dovi_meta.h>
#include <libavutil/log.h>
#include <libavutil/mem.h>
#include <libavutil/opt.h>
#include <libswresample/swresample.h>
#include <libswscale/swscale.h>

#include "evo_agc_runtime.h"
#include "evo_boot_log.h"
#include "evo_direct_mem.h"
#include "evo_dovi.h"
#include <libavutil/dovi_meta.h>
#include <libavutil/mastering_display_metadata.h>
#include "nuvio_colour.inc"
#include "nuvio_atmos.inc"
#include "evo_hw.h"
#include "evo_vdec.h"
#include "pp_frame.h"

#ifndef FF_PROFILE_HEVC_MAIN_10
#define FF_PROFILE_HEVC_MAIN_10 2
#endif

extern int32_t sceAudioOutInit(void);
extern int32_t sceAudioOutOpen(int32_t user_id, int32_t type, int32_t index,
                               uint32_t len, uint32_t freq, uint32_t param);
extern int32_t sceAudioOutOutput(int32_t handle, const void *ptr);
extern int32_t sceAudioOutClose(int32_t handle);
extern int32_t sceSystemServiceHideSplashScreen(void);

/* Override PS5 NULL-stub getaddrinfo/freeaddrinfo so FFmpeg never jumps to rip=0 on IPv4 literals. */
int getaddrinfo(const char *node, const char *service, const struct addrinfo *hints, struct addrinfo **res) {
    if (!res) return EAI_FAIL;
    *res = NULL;
    struct in_addr ip4;
    const char *host = (node && node[0]) ? node : "127.0.0.1";
    if (strcmp(host, "localhost") == 0) host = "127.0.0.1";
    if (inet_pton(AF_INET, host, &ip4) != 1) return EAI_NONAME;
    int port = service ? atoi(service) : 0;
    struct addrinfo *ai = (struct addrinfo *)calloc(1, sizeof(struct addrinfo));
    struct sockaddr_in *sa = (struct sockaddr_in *)calloc(1, sizeof(struct sockaddr_in));
    if (!ai || !sa) { free(ai); free(sa); return EAI_MEMORY; }
    sa->sin_len = sizeof(struct sockaddr_in);
    sa->sin_family = AF_INET;
    sa->sin_port = htons((uint16_t)port);
    sa->sin_addr = ip4;
    ai->ai_family = AF_INET;
    ai->ai_socktype = (hints && hints->ai_socktype) ? hints->ai_socktype : SOCK_STREAM;
    ai->ai_protocol = (hints && hints->ai_protocol) ? hints->ai_protocol : IPPROTO_TCP;
    ai->ai_addrlen = sizeof(struct sockaddr_in);
    ai->ai_addr = (struct sockaddr *)sa;
    *res = ai;
    return 0;
}

void freeaddrinfo(struct addrinfo *res) {
    while (res) {
        struct addrinfo *next = res->ai_next;
        free(res->ai_addr);
        free(res);
        res = next;
    }
}

const char *gai_strerror(int errcode) {
    (void)errcode;
    return "getaddrinfo error";
}

/* ---- Logging helper ---- */
static void elog(const char *msg) {
    int fd = open("/data/nuvio-rs/nuvio-rs.log", O_WRONLY | O_CREAT | O_APPEND, 0666);
    if (fd >= 0) {
        (void)write(fd, msg, strlen(msg));
        (void)write(fd, "\n", 1);
        close(fd);
    }
}

static void nuvio_av_log_cb(void *ptr, int level, const char *fmt, va_list vl) {
    (void)ptr;
    if (level > AV_LOG_WARNING) return;
    char msg[320];
    char line[360];
    vsnprintf(msg, sizeof(msg), fmt, vl);
    size_t len = strlen(msg);
    while (len > 0 && (msg[len - 1] == '\n' || msg[len - 1] == '\r')) msg[--len] = '\0';
    if (len == 0) return;
    snprintf(line, sizeof(line), "[ffmpeg] %s", msg);
    elog(line);
}

static int64_t now_us(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000000LL + (int64_t)(ts.tv_nsec / 1000);
}

/* Convert 0xAARRGGBB (Rust gfx.rs) -> 0xAABBGGRR (evo_agc_composite_bgra rgba8 T#). */
static void convert_argb_to_abgr(const uint32_t *src, uint32_t *dst, int count) {
    for (int i = 0; i < count; i++) {
        uint32_t p = src[i];
        dst[i] = (p & 0xFF00FF00u) | ((p & 0x000000FFu) << 16) | ((p >> 16) & 0x000000FFu);
    }
}

/* =========================================================================
 * A. Unified GPU Display Bridge
 * ========================================================================= */
static int       g_gfx_ready = 0;
static int       g_vdec_hw_avail = 0;
static int       g_splash_hidden = 0;
static uint32_t *g_ui_abgr = NULL;
static int       g_ui_abgr_cap = 0;
static uint32_t *g_osd_abgr = NULL;
static int       g_osd_abgr_cap = 0;

void nuvio_player_close(void);

int nuvio_gfx_init(void) {
    if (g_gfx_ready) return 0;

    elog("[engine] nuvio_gfx_init start");
    av_log_set_callback(nuvio_av_log_cb);
    evo_hw_probe();
    /* MUST call evo_vdec_probe() early to load libSceVideodec2 (sysmodule 0xCF). */
    g_vdec_hw_avail = evo_vdec_probe();
    evo_vdec_prefer_nv12(1);

    int dm_rc = evo_direct_mem_init(EVO_DIRECT_MEM_POOL_BYTES);
    char buf[256];
    snprintf(buf, sizeof(buf), "[engine] hw_vdec_probe=%d direct_mem_rc=%d model=%s",
             g_vdec_hw_avail, dm_rc, evo_hw_model_name());
    elog(buf);

    /* Try native 4K (3840x2160) SDR scanout first; fall back to 1080p if refused. */
    int agc_w = 3840, agc_h = 2160;
    int rc = evo_agc_runtime_init(agc_w, agc_h, 0);
    if (rc != 0) {
        snprintf(buf, sizeof(buf), "[engine] AGC 4K init rc=%d; trying 1080p", rc);
        elog(buf);
        agc_w = 1920;
        agc_h = 1080;
        rc = evo_agc_runtime_init(agc_w, agc_h, 0);
        if (rc != 0) {
            snprintf(buf, sizeof(buf), "[engine] AGC 1080p init FAILED rc=%d", rc);
            elog(buf);
            return -1;
        }
    }

    g_ui_abgr_cap = 1920 * 1080;
    g_ui_abgr = (uint32_t *)calloc((size_t)g_ui_abgr_cap, sizeof(uint32_t));
    g_osd_abgr_cap = 1920 * 1080;
    g_osd_abgr = (uint32_t *)calloc((size_t)g_osd_abgr_cap, sizeof(uint32_t));
    if (!g_ui_abgr || !g_osd_abgr) {
        elog("[engine] ABGR scratch alloc failed");
        return -2;
    }

    /* Present one clean black frame and dismiss the PS5 splash screen. */
    evo_agc_runtime_set_player_mode(0);
    evo_agc_runtime_frame_begin();
    evo_agc_composite_bgra(g_ui_abgr, 1920, 1080, 1);
    evo_agc_runtime_note_draw();
    evo_agc_runtime_frame_end();
    evo_agc_runtime_present();
    if (!g_splash_hidden) {
        int s_rc = sceSystemServiceHideSplashScreen();
        snprintf(buf, sizeof(buf), "[engine] first black frame + hide_splash=0x%x", (unsigned)s_rc);
        elog(buf);
        g_splash_hidden = 1;
    }

    g_gfx_ready = 1;
    int rw = 0, rh = 0;
    evo_agc_runtime_get_size(&rw, &rh);
    snprintf(buf, sizeof(buf), "[engine] gfx_init OK: %dx%d AGC active, display_hdr=%d, vdec_hw=%d",
             rw, rh, evo_agc_runtime_is_display_hdr(), g_vdec_hw_avail);
    elog(buf);
    return 0;
}

static int g_menu_sharp = 1;

/* Menus with sharp edges on a 4K output, or simply stretched. */
void nuvio_gfx_menu_sharp(int on) { g_menu_sharp = on; }

void nuvio_gfx_present_ui(const uint32_t *argb_1080p, int w, int h) {
    if (!g_gfx_ready || !argb_1080p || w <= 0 || h <= 0) return;
    if (evo_agc_runtime_hdr_output_active()) {
        evo_agc_runtime_set_hdr_output(0);
    }
    int count = w * h;
    if (count > g_ui_abgr_cap) return;
    convert_argb_to_abgr(argb_1080p, g_ui_abgr, count);
    evo_agc_runtime_set_player_mode(0);
    evo_agc_runtime_frame_begin();
    int sharp = g_menu_sharp && evo_agc_composite_menu(g_ui_abgr, w, h) == 0;
    static int said = -1;
    if (said != sharp) {
        said = sharp;
        elog(sharp ? "[gfx] menus: sharp edges" : "[gfx] menus: stretched");
    }
    if (!sharp) evo_agc_composite_bgra(g_ui_abgr, w, h, 1);
    evo_agc_runtime_note_draw();
    evo_agc_runtime_frame_end();
    evo_agc_runtime_present();
}

/* nuvio_ui_gpu.c */
void nuvio_ui_shutdown(void);
int  nuvio_row_draw(const void *quads, int n, int last);
int  nuvio_row_black(void);
void nuvio_player_row(const void *quads, int back, int n);
void nuvio_row_end(void);
void nuvio_log_line(const char *msg) { elog(msg); }

void nuvio_gfx_shutdown(void) {
    nuvio_player_close();
    if (g_gfx_ready) {
        evo_agc_runtime_wait_idle(500);
        nuvio_ui_shutdown();
        evo_agc_runtime_shutdown();
        evo_direct_mem_shutdown();
        g_gfx_ready = 0;
    }
    free(g_ui_abgr);  g_ui_abgr = NULL;  g_ui_abgr_cap = 0;
    free(g_osd_abgr); g_osd_abgr = NULL; g_osd_abgr_cap = 0;
}

/* =========================================================================
 * B. Custom POSIX HTTP/1.1 Range AVIOContext (2 MiB buf, 1 MiB SO_RCVBUF)
 *    Robust for large 4K remuxes: Range validation, Content-Range totals,
 *    bounded reads, and reconnect-and-resume on short/transient reads.
 * ========================================================================= */
#define HTTP_AVIO_BUF_SIZE (2 * 1024 * 1024)
#define HTTP_IO_RETRIES    3
/* A running video keeps asking this long before it gives up: a router that
 * restarts or a weak Wi-Fi should not end the film. */
#define HTTP_PATIENCE_US   60000000LL

typedef struct {
    char    host[128];
    int     port;
    char    path[8192];   /* proxied links carry the whole percent-encoded target */
    int     fd;
    int64_t pos;
    int64_t content_len;
    int     chunked;
    int64_t chunk_rem;
    int     eof;
    volatile int abort_flag;
    int64_t net_blk;      /* block the open connection delivers next */
    int     opens;
} HttpCtx;

static HttpCtx        g_http = { .fd = -1, .content_len = -1 };
static unsigned char *g_avio_buf = NULL;
static AVIOContext   *g_avio = NULL;

static void http_close(HttpCtx *h) {
    if (h->fd >= 0) { close(h->fd); h->fd = -1; }
}

static int parse_http_url(const char *url, HttpCtx *h) {
    memset(h->host, 0, sizeof(h->host));
    memset(h->path, 0, sizeof(h->path));
    h->port = 80;
    if (strncmp(url, "http://", 7) != 0) return -1;
    const char *p = url + 7;
    const char *slash = strchr(p, '/');
    const char *host_end = slash ? slash : (p + strlen(p));
    const char *colon = memchr(p, ':', (size_t)(host_end - p));
    if (colon) {
        size_t hl = (size_t)(colon - p);
        if (hl >= sizeof(h->host)) hl = sizeof(h->host) - 1;
        memcpy(h->host, p, hl);
        h->port = atoi(colon + 1);
    } else {
        size_t hl = (size_t)(host_end - p);
        if (hl >= sizeof(h->host)) hl = sizeof(h->host) - 1;
        memcpy(h->host, p, hl);
    }
    snprintf(h->path, sizeof(h->path), "%s", slash ? slash : "/");
    return 0;
}

static volatile int g_open_cancel = 0;
static volatile int g_io_seek_wait = 0; /* a new jump is waiting for the reader */
static volatile int g_seek_req;         /* set with a jump, cleared by the reader */

static int http_stopped(const HttpCtx *h) { return h->abort_flag || g_open_cancel; }

/* recv() that notices Back and new jumps while the server is silent.
 * The socket times out every half second; 30 s of silence is an error. */
static volatile int64_t g_net_bytes = 0;
static ssize_t http_recv(int fd, void *buf, size_t n) {
    int64_t t0 = now_us();
    for (;;) {
        ssize_t r = recv(fd, buf, n, 0);
        if (r > 0) g_net_bytes += r;
        if (r >= 0) return r;
        if (http_stopped(&g_http) || g_io_seek_wait) return -1;
        int64_t waited = now_us() - t0;
        if (errno == EINTR) continue;
        if ((errno != EAGAIN && errno != EWOULDBLOCK) || waited > 30000000LL) return -1;
    }
}

static int http_read_line(int fd, char *buf, size_t max_len) {
    size_t i = 0;
    while (i + 1 < max_len) {
        char c = 0;
        if (http_recv(fd, &c, 1) <= 0) return -1;
        if (c == '\n') break;
        if (c != '\r') buf[i++] = c;
    }
    buf[i] = '\0';
    return (int)i;
}

/* A plain connect() can hang for over a minute when the service is stuck, and
 * then neither Back nor closing the player works. */
static int connect_soon(int fd, const struct sockaddr_in *sa) {
    int fl = fcntl(fd, F_GETFL, 0);
    if (fl < 0 || fcntl(fd, F_SETFL, fl | O_NONBLOCK) < 0)
        return connect(fd, (const struct sockaddr *)sa, sizeof(*sa));
    int rc = connect(fd, (const struct sockaddr *)sa, sizeof(*sa));
    if (rc != 0 && errno == EINPROGRESS) {
        for (int i = 0; i < 50 && !http_stopped(&g_http); i++) {
            struct pollfd p = { .fd = fd, .events = POLLOUT };
            if (poll(&p, 1, 100) <= 0) continue;
            int err = -1;
            socklen_t len = sizeof(err);
            if (getsockopt(fd, SOL_SOCKET, SO_ERROR, &err, &len) == 0 && err == 0) rc = 0;
            break;
        }
    }
    if (rc == 0 && fcntl(fd, F_SETFL, fl) < 0) rc = -1;
    return rc;
}

static int http_open_at(HttpCtx *h, int64_t offset) {
    for (int hop = 0; hop < 5; hop++) {
        if (http_stopped(h)) return -1;
        http_close(h);
        h->opens++;
        h->eof = 0;
        h->chunked = 0;
        h->chunk_rem = 0;

        int fd = socket(AF_INET, SOCK_STREAM, 0);
        if (fd < 0) return -1;

        int rcvbuf = 1024 * 1024;
        (void)setsockopt(fd, SOL_SOCKET, SO_RCVBUF, &rcvbuf, sizeof(rcvbuf));
        struct timeval tv = { .tv_sec = 0, .tv_usec = 500000 };
        (void)setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
        (void)setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));

        struct sockaddr_in sa;
        memset(&sa, 0, sizeof(sa));
        sa.sin_len = sizeof(sa);
        sa.sin_family = AF_INET;
        sa.sin_port = htons((uint16_t)h->port);
        if (inet_pton(AF_INET, h->host, &sa.sin_addr) != 1) {
            close(fd);
            return -2;
        }
        if (connect_soon(fd, &sa) != 0) {
            close(fd);
            return -3;
        }

        char req[8704];
        int rn = snprintf(req, sizeof(req),
                          "GET %s HTTP/1.1\r\nHost: %s:%d\r\nAccept: */*\r\n"
                          "Range: bytes=%lld-\r\nConnection: close\r\n\r\n",
                          h->path, h->host, h->port, (long long)offset);
        int sent = 0;
        while (sent < rn) {
            ssize_t n = send(fd, req + sent, (size_t)(rn - sent), 0);
            if (n <= 0) { close(fd); return -4; }
            sent += (int)n;
        }

        char line[8192];
        if (http_read_line(fd, line, sizeof(line)) < 0) { close(fd); return -5; }
        int status = 0;
        sscanf(line, "HTTP/%*s %d", &status);

        int64_t cl = -1;
        int64_t cr_start = -1;
        int64_t cr_total = -1;
        char loc[8192] = {0};
        while (1) {
            int ln = http_read_line(fd, line, sizeof(line));
            if (ln < 0) { close(fd); return -6; }
            if (ln == 0) break;
            if (strncasecmp(line, "Content-Length:", 15) == 0) {
                cl = strtoll(line + 15, NULL, 10);
            } else if (strncasecmp(line, "Content-Range:", 14) == 0) {
                const char *p = line + 14;
                while (*p == ' ' || *p == '\t') p++;
                if (strncasecmp(p, "bytes", 5) == 0) p += 5;
                while (*p == ' ' || *p == '\t') p++;
                cr_start = strtoll(p, NULL, 10);
                const char *sl = strchr(line, '/');
                if (sl && sl[1] != '*') {
                    cr_total = strtoll(sl + 1, NULL, 10);
                    if (cr_total > 0) h->content_len = cr_total;
                }
            } else if (strncasecmp(line, "Transfer-Encoding:", 18) == 0 && strstr(line, "chunked")) {
                h->chunked = 1;
            } else if (strncasecmp(line, "Location:", 9) == 0) {
                const char *lp = line + 9;
                while (*lp == ' ' || *lp == '\t') lp++;
                snprintf(loc, sizeof(loc), "%s", lp);
            }
        }

        if ((status == 301 || status == 302 || status == 303 || status == 307 || status == 308) && loc[0]) {
            close(fd);
            char dbg[64];
            snprintf(dbg, sizeof(dbg), "[engine] redirect %d", status); /* target may hold a token */
            elog(dbg);
            if (strncmp(loc, "http://", 7) == 0) {
                if (parse_http_url(loc, h) != 0) return -302;
            } else if (loc[0] == '/') {
                snprintf(h->path, sizeof(h->path), "%s", loc);
            } else {
                return -status;
            }
            continue;
        }
        if (status < 200 || status >= 300) {
            close(fd);
            return -status;
        }
        if (status == 206 && cr_start >= 0 && cr_start != offset) {
            char dbg[160];
            snprintf(dbg, sizeof(dbg), "[engine] range mismatch asked=%lld got=%lld cr_total=%lld",
                     (long long)offset, (long long)cr_start, (long long)cr_total);
            elog(dbg);
            close(fd);
            return -206;
        }
        if (status == 200) {
            /* Full-body response. Content-Length is the TOTAL size, not offset + cl. */
            h->chunked = 0;
            h->chunk_rem = 0;
            if (cl >= 0) {
                h->content_len = cl;
            }
            h->pos = 0;
            h->fd = fd;
            h->eof = 0;
            if (offset > 0 && !h->chunked) {
                /* Server ignored Range: discard up to offset so seeking stays correct. */
                uint8_t *skip = (uint8_t *)malloc(65536);
                if (!skip) { close(fd); h->fd = -1; return -7; }
                int64_t left = offset;
                while (left > 0) {
                    int want = (left > 65536) ? 65536 : (int)left;
                    ssize_t n = http_recv(fd, skip, (size_t)want);
                    if (n <= 0) { break; }
                    left -= n;
                    h->pos += n;
                }
                free(skip);
                if (left > 0) {
                    h->eof = 1;
                    return -208;
                }
            }
            return 0;
        }
        /* 206 Partial Content: keep Content-Range total when present. */
        if (h->content_len < 0 && cl >= 0) h->content_len = offset + cl;
        h->chunked = 0;
        h->chunk_rem = 0;
        h->pos = offset;
        h->fd = fd;
        return 0;
    }
    return -310;
}

static volatile int g_threads_started = 0;

/* A second, less when the player closes or a jump comes. */
static void http_pause(const HttpCtx *h) {
    for (int i = 0; i < 50 && !http_stopped(h) && !g_io_seek_wait; i++) usleep(20000);
}

static int http_reconnect_at(HttpCtx *h, int64_t target) {
    int rc = -1;
    for (int attempt = 0; attempt < HTTP_IO_RETRIES; attempt++) {
        if (http_stopped(h)) return -1;
        if ((rc = http_open_at(h, target)) == 0) {
            if (h->opens > 24) return 0; /* enough lines in the log */
            char dbg[160];
            snprintf(dbg, sizeof(dbg), "[engine] HTTP resume at %lld (attempt %d)",
                     (long long)target, attempt + 1);
            elog(dbg);
            return 0;
        }
        usleep(120000);
    }
    return rc;
}

/* Recently read blocks. Some files keep sound and picture a megabyte apart, so
 * the reader hops back and forth; without this every hop was a new connection. */
#define BLK_SIZE  (256 * 1024)
#define BLK_COUNT 192            /* 48 MiB */
#define BLK_SKIP  16             /* read through short forward hops (4 MiB) */
typedef struct {
    int64_t  idx;                /* -1 = empty */
    int      len;
    uint64_t use;
    uint8_t *data;
} IoBlk;
static IoBlk    g_blk[BLK_COUNT];
static uint64_t g_blk_clock = 0;

static void blk_reset(int release) {
    for (int i = 0; i < BLK_COUNT; i++) {
        g_blk[i].idx = -1;
        g_blk[i].use = 0;
        if (release) { free(g_blk[i].data); g_blk[i].data = NULL; }
    }
}

static IoBlk *blk_find(int64_t idx) {
    for (int i = 0; i < BLK_COUNT; i++)
        if (g_blk[i].idx == idx && g_blk[i].data) { g_blk[i].use = ++g_blk_clock; return &g_blk[i]; }
    return NULL;
}

/* Reads from the network until block `idx` is in the cache. */
static IoBlk *blk_load(HttpCtx *h, int64_t idx) {
    int64_t keep = h->pos;
    /* While opening there is no patience: the next source is tried instead. */
    int64_t give_up = g_threads_started ? now_us() + HTTP_PATIENCE_US : 0;
    for (int attempt = 0; (attempt < HTTP_IO_RETRIES || now_us() < give_up) && !http_stopped(h) && !g_io_seek_wait; attempt++) {
        if (attempt == HTTP_IO_RETRIES) elog("[engine] no data: still trying");
        if (attempt >= HTTP_IO_RETRIES) http_pause(h);
        if (h->fd < 0 || idx < h->net_blk || idx - h->net_blk > BLK_SKIP) {
            http_close(h);
            /* Once a second is enough while the server is away. */
            int rc = attempt < HTTP_IO_RETRIES ? http_reconnect_at(h, idx * BLK_SIZE) : http_open_at(h, idx * BLK_SIZE);
            h->pos = keep;
            if (rc != 0) {
                http_close(h); /* it may have stopped halfway, at the wrong place */
                /* 4xx is a clear no, except "too slow" and "too many requests". */
                int no = rc <= -400 && rc > -500 && rc != -408 && rc != -429;
                if (now_us() < give_up && !no) {
                    if (attempt < HTTP_IO_RETRIES) attempt = HTTP_IO_RETRIES - 1;
                    continue;
                }
                return NULL;
            }
            h->net_blk = idx;
        }
        while (h->net_blk <= idx) {
            IoBlk *b = blk_find(h->net_blk);
            if (!b) {
                b = &g_blk[0];
                for (int i = 1; i < BLK_COUNT; i++) if (g_blk[i].use < b->use) b = &g_blk[i];
                if (!b->data && !(b->data = (uint8_t *)malloc(BLK_SIZE))) return NULL;
            }
            b->idx = -1;
            int64_t left = h->content_len - h->net_blk * BLK_SIZE;
            int want = left > BLK_SIZE ? BLK_SIZE : (int)left, got = 0;
            while (got < want) {
                ssize_t n = http_recv(h->fd, b->data + got, (size_t)(want - got));
                if (n <= 0) break;
                got += (int)n;
            }
            if (got < want) { http_close(h); break; }
            b->idx = h->net_blk;
            b->len = want;
            b->use = ++g_blk_clock;
            if (h->net_blk++ == idx) return b;
        }
    }
    return NULL;
}

static int avio_read_cb(void *opaque, uint8_t *buf, int buf_size) {
    HttpCtx *h = (HttpCtx *)opaque;
    if (http_stopped(h) || buf_size <= 0) return AVERROR_EOF;
    if (h->content_len > 0 && !h->chunked) {
        if (h->pos >= h->content_len) return AVERROR_EOF;
        int64_t idx = h->pos / BLK_SIZE;
        IoBlk *b = blk_find(idx);
        if (!b) b = blk_load(h, idx);
        if (!b) return AVERROR_EOF;
        int off = (int)(h->pos - idx * BLK_SIZE);
        int n = b->len - off;
        if (n <= 0) return AVERROR_EOF;
        if (n > buf_size) n = buf_size;
        memcpy(buf, b->data + off, (size_t)n);
        h->pos += n;
        return n;
    }
    if (h->fd < 0 && !h->eof) {
        if (http_reconnect_at(h, h->pos) != 0) return AVERROR_EOF;
    }
    if (h->eof) return AVERROR_EOF;
    if (h->content_len >= 0) {
        if (h->pos >= h->content_len) {
            h->eof = 1;
            return AVERROR_EOF;
        }
        int64_t rem = h->content_len - h->pos;
        if ((int64_t)buf_size > rem) buf_size = (int)rem;
    }
    if (h->chunked) {
        if (h->chunk_rem == 0) {
            char line[128];
            if (http_read_line(h->fd, line, sizeof(line)) < 0) {
                if (h->content_len >= 0 && h->pos >= h->content_len) { h->eof = 1; return AVERROR_EOF; }
                h->eof = 1;
                return AVERROR_EOF;
            }
            long long sz = strtoll(line, NULL, 16);
            if (sz <= 0) {
                /* Consume optional trailers until blank line. */
                for (int i = 0; i < 16; i++) {
                    int ln = http_read_line(h->fd, line, sizeof(line));
                    if (ln <= 0) break;
                }
                h->eof = 1;
                return AVERROR_EOF;
            }
            h->chunk_rem = sz;
        }
        int want = buf_size;
        if (want > h->chunk_rem) want = (int)h->chunk_rem;
        int got = 0;
        while (got < want) {
            ssize_t n = http_recv(h->fd, buf + got, (size_t)(want - got));
            if (n > 0) {
                got += (int)n;
                if (got > 0) break; /* return short read; FFmpeg buffers */
            } else if (n < 0 && errno == EINTR) {
                continue;
            } else {
                break;
            }
        }
        if (got <= 0) { h->eof = 1; return AVERROR_EOF; }
        h->chunk_rem -= got;
        h->pos += got;
        if (h->chunk_rem == 0) {
            char crlf[8];
            (void)http_read_line(h->fd, crlf, sizeof(crlf));
        }
        return got;
    }
    for (int attempt = 0; attempt < HTTP_IO_RETRIES; attempt++) {
        ssize_t n = http_recv(h->fd, buf, (size_t)buf_size);
        if (n > 0) {
            h->pos += n;
            return (int)n;
        }
        if (n < 0 && errno == EINTR) continue;
        if (h->abort_flag) return AVERROR_EOF;
        /* Known end-of-body? Return clean EOF without reconnecting. */
        if (h->content_len >= 0 && h->pos >= h->content_len) {
            h->eof = 1;
            return AVERROR_EOF;
        }
        /* Short read / timeout / reset before Content-Length: reconnect and resume at pos. */
        http_close(h);
        if (http_reconnect_at(h, h->pos) != 0) {
            h->eof = 1;
            return AVERROR_EOF;
        }
    }
    h->eof = 1;
    return AVERROR_EOF;
}

static int64_t avio_seek_cb(void *opaque, int64_t offset, int whence) {
    HttpCtx *h = (HttpCtx *)opaque;
    if (whence & AVSEEK_SIZE) return h->content_len;
    whence &= 0xFFFF; /* strip AVSEEK_FORCE */
    if (h->abort_flag) return -1;
    int64_t target = offset;
    if (whence == SEEK_CUR) target = h->pos + offset;
    else if (whence == SEEK_END && h->content_len >= 0) target = h->content_len + offset;
    else if (whence != SEEK_SET) return -1;
    if (target < 0) return -1;
    if (h->content_len >= 0 && target > h->content_len) return -1;
    if (h->content_len > 0 && !h->chunked) { h->pos = target; h->eof = 0; return target; } /* connects when it reads */
    if (target == h->pos && h->fd >= 0 && !h->eof) return h->pos;
    if (http_reconnect_at(h, target) != 0) return -1;
    return h->pos;
}

/* =========================================================================
 * C. Bounded Thread-Safe Packet Queue
 * ========================================================================= */
#define PQ_MAX_PACKETS 512
#define VQ_MAX_BYTES   (32 * 1024 * 1024)
#define AQ_MAX_BYTES   (4 * 1024 * 1024)

typedef struct PktNode {
    AVPacket       *pkt;
    int             serial;
    struct PktNode *next;
} PktNode;

typedef struct {
    PktNode        *head;
    PktNode        *tail;
    int             count;
    size_t          bytes;
    int             max_packets;
    size_t          max_bytes;
    int             serial;
    int             abort;
    int             eof;
    pthread_mutex_t mtx;
    pthread_cond_t  cv_not_empty;
    pthread_cond_t  cv_not_full;
} PktQueue;

static void pq_init(PktQueue *q, int max_pkts, size_t max_bytes) {
    memset(q, 0, sizeof(*q));
    q->max_packets = max_pkts;
    q->max_bytes = max_bytes;
    q->serial = 1;
    pthread_mutex_init(&q->mtx, NULL);
    pthread_cond_init(&q->cv_not_empty, NULL);
    pthread_cond_init(&q->cv_not_full, NULL);
}

static void pq_clear_locked(PktQueue *q) {
    PktNode *n = q->head;
    while (n) {
        PktNode *nx = n->next;
        av_packet_free(&n->pkt);
        free(n);
        n = nx;
    }
    q->head = q->tail = NULL;
    q->count = 0;
    q->bytes = 0;
}

static void pq_flush(PktQueue *q, int new_serial) {
    pthread_mutex_lock(&q->mtx);
    pq_clear_locked(q);
    q->serial = new_serial;
    q->eof = 0;
    pthread_cond_broadcast(&q->cv_not_full);
    pthread_cond_broadcast(&q->cv_not_empty);
    pthread_mutex_unlock(&q->mtx);
}

static void pq_abort(PktQueue *q) {
    pthread_mutex_lock(&q->mtx);
    q->abort = 1;
    pthread_cond_broadcast(&q->cv_not_empty);
    pthread_cond_broadcast(&q->cv_not_full);
    pthread_mutex_unlock(&q->mtx);
}

static void pq_destroy(PktQueue *q) {
    pthread_mutex_lock(&q->mtx);
    pq_clear_locked(q);
    pthread_mutex_unlock(&q->mtx);
    pthread_mutex_destroy(&q->mtx);
    pthread_cond_destroy(&q->cv_not_empty);
    pthread_cond_destroy(&q->cv_not_full);
}

/* Takes ownership of src pkt (clones ref into node and unrefs src). Returns 0 ok, -1 aborted. */
static int pq_push(PktQueue *q, AVPacket *src, int serial) {
    AVPacket *dup = av_packet_alloc();
    if (!dup) return -1;
    if (av_packet_ref(dup, src) < 0) {
        av_packet_free(&dup);
        return -1;
    }
    PktNode *node = (PktNode *)malloc(sizeof(PktNode));
    if (!node) {
        av_packet_free(&dup);
        return -1;
    }
    node->pkt = dup;
    node->serial = serial;
    node->next = NULL;
    size_t sz = (size_t)(dup->size > 0 ? dup->size : 0);

    pthread_mutex_lock(&q->mtx);
    /* While paused nothing takes packets: a jump has to end the wait. */
    while (!q->abort && !g_seek_req && q->serial == serial &&
           (q->count >= q->max_packets || q->bytes >= q->max_bytes)) {
        pthread_cond_wait(&q->cv_not_full, &q->mtx);
    }
    if (q->abort || g_seek_req || q->serial != serial) {
        int aborted = q->abort;
        pthread_mutex_unlock(&q->mtx);
        av_packet_free(&dup);
        free(node);
        return aborted ? -1 : 0;
    }
    if (q->tail) q->tail->next = node;
    else q->head = node;
    q->tail = node;
    q->count++;
    q->bytes += sz;
    pthread_cond_signal(&q->cv_not_empty);
    pthread_mutex_unlock(&q->mtx);
    return 0;
}

/* Call after setting g_seek_req. */
static void pq_wake_reader(PktQueue *q) {
    pthread_mutex_lock(&q->mtx);
    pthread_cond_broadcast(&q->cv_not_full);
    pthread_mutex_unlock(&q->mtx);
}

static void pq_set_eof(PktQueue *q) {
    pthread_mutex_lock(&q->mtx);
    q->eof = 1;
    pthread_cond_broadcast(&q->cv_not_empty);
    pthread_mutex_unlock(&q->mtx);
}

/* Returns 1 = got pkt, 2 = serial changed (flush!), 0 = eof, -1 = abort. */
static int pq_pop(PktQueue *q, AVPacket *out, int expected_serial) {
    pthread_mutex_lock(&q->mtx);
    while (!q->abort && q->serial == expected_serial && q->count == 0 && !q->eof) {
        pthread_cond_wait(&q->cv_not_empty, &q->mtx);
    }
    if (q->abort) {
        pthread_mutex_unlock(&q->mtx);
        return -1;
    }
    if (q->serial != expected_serial) {
        pthread_mutex_unlock(&q->mtx);
        return 2;
    }
    if (q->count == 0) {
        pthread_mutex_unlock(&q->mtx);
        return 0;
    }
    PktNode *node = q->head;
    q->head = node->next;
    if (!q->head) q->tail = NULL;
    q->count--;
    size_t sz = (size_t)(node->pkt->size > 0 ? node->pkt->size : 0);
    q->bytes = (q->bytes >= sz) ? (q->bytes - sz) : 0;
    int node_serial = node->serial;
    pthread_cond_signal(&q->cv_not_full);
    pthread_mutex_unlock(&q->mtx);

    if (node_serial != expected_serial) {
        av_packet_free(&node->pkt);
        free(node);
        return 2;
    }
    av_packet_move_ref(out, node->pkt);
    av_packet_free(&node->pkt);
    free(node);
    return 1;
}

/* =========================================================================
 * D. 3-Thread Hardware Playback Session State
 * ========================================================================= */
#define AUDIO_BLK_SAMPLES 2048 /* 42.67 ms @ 48 kHz (matches evo_audio_out.h) */

static AVFormatContext *g_fmt = NULL;
static evo_vdec        *g_vdec = NULL;
static evo_vdec_backend g_vdec_backend = EVO_VDEC_BACKEND_FFMPEG;
static AVCodecContext  *g_actx = NULL;
static int              g_vidx = -1;
static volatile int     g_aidx = -1;
static volatile int     g_sidx = -1; /* active embedded subtitle stream, -1 = off */
static int              g_has_audio = 0;

/* Audio track switch handoff (selector -> demux seek epoch -> audio thread).
 * Selector opens a fresh AVCodecContext and parks it here; the demux thread
 * flushes the seek epoch and marks it ready; the audio thread owns g_actx and
 * performs the actual swap, so the decoder is never freed under a decode. */
static pthread_mutex_t  g_audio_swap_mtx = PTHREAD_MUTEX_INITIALIZER;
static AVCodecContext  *g_pending_actx = NULL;
static int              g_pending_aidx = -1;
static int              g_pending_ready = 0;
static int32_t          g_audio_h = -1;
static int              g_audio_inited = 0;
static int              g_user_id = 0xFF;
static int              g_dv_profile = 0;
static int              g_dv_has_rpu = 0;
static int              g_stream_color_trc = 0;
static int              g_stream_color_space = AVCOL_SPC_UNSPECIFIED;
static int              g_stream_w = 0;
static int              g_stream_h = 0;
static char             g_vcodec_name[32];
static int64_t          g_duration_us = 0;
/* The jump (g_seek_serial) for which everything up to the end was played. */
static volatile int g_video_done = 0;
static volatile int g_audio_done = 0;

static PktQueue         g_vq;
static PktQueue         g_aq;
static int              g_queues_inited = 0;
/* User buffer size (32 = stock limits, applied at the next open). */
static int              g_buffer_mb = 32;
/* Ran out of data: collect some seconds before going on, instead of playing every
 * bit as it comes in and stopping again. */
#define REFILL_MIN_MS 2000
#define REFILL_MAX_MS 8000
static volatile int g_refill = 0;
static int          g_refill_ms = REFILL_MIN_MS;
static int64_t      g_refill_since_us = 0;

static pthread_t        g_demux_th;
static pthread_t        g_audio_th;
static pthread_t        g_video_th;
static volatile int     g_session_abort = 0;
static volatile int     g_paused = 0;
static volatile int     g_eof_reached = 0;

/* Seek coordination (epoch serial prevents pre-seek packets/frames mixing with post-seek) */
static pthread_mutex_t  g_seek_mtx = PTHREAD_MUTEX_INITIALIZER;
static volatile int     g_seek_req = 0;
static volatile int     g_seek_serial = 1;
static volatile int64_t g_seek_target_us = 0;
static volatile int64_t g_seek_wall_us = 0;
static volatile int     g_presented_serial = 0;  /* seek epoch of the picture on screen */
static volatile int64_t g_last_present_us = 0;
static pp_frame         g_last_frame;             /* redrawn under the OSD while waiting */
static evo_dovi_params  g_last_dovi;
static volatile int     g_last_valid = 0;
static volatile int64_t g_v_discard_until_us = -1;
static volatile int64_t g_a_discard_until_us = -1;

/* Clocks (microseconds) */
static volatile int64_t g_audio_clock_us = 0;
static volatile int64_t g_video_clock_us = 0;
static volatile int64_t g_last_pos_us = 0;
static volatile int64_t g_settle_wall_us = 0;
static volatile int64_t g_wall_anchor_pts_us = -1;
static volatile int64_t g_wall_anchor_time_us = -1;
static volatile int     g_audio_clock_valid = 0;
static int              g_drop_streak = 0;
static int              g_dropped = 0;
/* Since the app started, for the line of measurements. */
static int              g_dropped_all = 0;
/* Until then the picture may still be catching up after a jump, a pause or a wait for data. */
static int64_t          g_catch_up_until_us = 0;
#define CATCH_UP_US 3000000LL

/* Handshake slot between video decode thread (producer) and main GPU thread (consumer).
 * Keeps borrowed pp_frame decoder memory alive until evo_agc_blit_yuv() finishes. */
static pthread_mutex_t  g_frame_mtx = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t   g_frame_cv_ready = PTHREAD_COND_INITIALIZER;
static pthread_cond_t   g_frame_cv_consumed = PTHREAD_COND_INITIALIZER;
static int              g_frame_ready = 0;
static int              g_ready_preview = 0;  /* the picture before the place jumped to: shown at once, sets no clock */
static volatile int     g_hold_start = 0;     /* the reader waits until the tracks and the place are chosen */
static volatile int64_t g_seek_data_us = 0;   /* for the log: when the data of the last jump came */
static int              g_ready_serial = 0;
static pp_frame         g_ready_frame;
static evo_dovi_params  g_ready_dovi;
static int              g_ready_has_dovi = 0;
/* The software decoder reuses its pictures, so hold on to the ones in use. */
static AVFrame         *g_ready_av = NULL;   /* belongs to g_ready_frame */
static AVFrame         *g_last_av = NULL;    /* on screen, main thread only */

static void hold_picture(AVFrame **slot, const AVFrame *src) {
    if (!*slot) *slot = av_frame_alloc();
    if (!*slot) return;
    av_frame_unref(*slot);
    if (src && src->buf[0]) (void)av_frame_ref(*slot, src);
}

/* Optional software fallback converter for rare r==2 non-mappable frames */
static struct SwsContext *g_sws_fb = NULL;
static uint8_t           *g_fb_y = NULL, *g_fb_u = NULL, *g_fb_v = NULL;
static int                g_fb_w = 0, g_fb_h = 0, g_fb_fmt = -1;

static char g_err[256];
static char g_info[256];
static int  g_hdr_logged = -1;
static int  g_hdr_allowed = 1;      /* the setting */
static int  g_hdr_refused = 0;      /* the console said no: stay SDR for this video */
static int64_t g_hdr_check_us = 0;

/* `peak`: how bright the TV gets in nits, 0 = the TV fits the picture itself. */
void nuvio_player_set_hdr(int on, int peak) {
    g_hdr_allowed = on ? 1 : 0;
    evo_agc_runtime_set_hdr_peak(peak);
}

/* Pixels are not always square: DVDs store 4:3 and 16:9 in the same 720 pixels. */
static float g_pixel_aspect = 1.0f;

static float pixel_aspect(AVFrame *frame) {
    if (!g_fmt || g_vidx < 0) return 1.0f;
    AVRational r = av_guess_sample_aspect_ratio(g_fmt, g_fmt->streams[g_vidx], frame);
    float a = r.num > 0 && r.den > 0 ? (float)av_q2d(r) : 1.0f;
    /* Nearly square is rounding in the file, far off is a broken header. */
    return (a > 0.99f && a < 1.01f) || a < 0.25f || a > 4.0f ? 1.0f : a;
}

/* The transfer of a picture. Software decoders leave it unset now and then. */
static int picture_trc(const pp_frame *f) {
    if (g_stream_color_trc == AVCOL_TRC_SMPTE2084 || g_stream_color_trc == AVCOL_TRC_ARIB_STD_B67) return g_stream_color_trc;
    return f->color_trc > 0 ? f->color_trc : g_stream_color_trc;
}

/* The stereo port takes 43 ms of sound at a time, so its clock moves in steps of
 * 43 ms. Pictures that follow those steps come in pairs and then wait. Between two
 * steps the time since then is added; the average, and so the lip sync, stays. */
static volatile int64_t g_audio_step_us = 0;  /* 0: small steps, use the clock as it is */
static volatile int64_t g_audio_ahead_us = 0; /* sound clock minus wall clock */

static void audio_clock_step(int64_t pos_us, int64_t step_us) {
    int64_t ahead = pos_us - step_us / 2 - now_us(), d = ahead - g_audio_ahead_us;
    /* The thread does not wake up at exactly the same moment every time. */
    if (g_audio_step_us == 0 || d > 30000 || d < -30000) g_audio_ahead_us = ahead;
    else g_audio_ahead_us += d / 8;
    g_audio_clock_us = pos_us;
    g_audio_step_us = step_us;
}

static int64_t audio_clock_smooth(void) {
    int64_t at = g_audio_clock_us, half = g_audio_step_us / 2;
    if (half == 0) return at;
    int64_t t = g_audio_ahead_us + now_us();
    /* Never further than the sound that was really handed over. */
    return t < at - half ? at - half : t > at + half ? at + half : t;
}

static void set_err(const char *msg, int rc) {
    if (rc < 0) {
        char avbuf[128] = {0};
        av_strerror(rc, avbuf, sizeof(avbuf));
        snprintf(g_err, sizeof(g_err), "%s (%s)", msg, avbuf);
    } else {
        snprintf(g_err, sizeof(g_err), "%s", msg);
    }
}

const char *nuvio_player_last_error(void) { return g_err; }
const char *nuvio_player_stream_info(void) { return g_info; }

void nuvio_player_set_paused(int paused) {
    g_paused = paused ? 1 : 0;
    if (!paused) {
        g_wall_anchor_pts_us = -1;
        g_wall_anchor_time_us = -1;
    }
}

static void reset_clocks_for_pos(int64_t pos_us) {
    g_audio_clock_us = pos_us;
    g_audio_step_us = 0;
    g_video_clock_us = pos_us;
    g_last_pos_us = pos_us;
    g_audio_clock_valid = 0;
    g_settle_wall_us = now_us();
    g_wall_anchor_pts_us = -1;
    g_wall_anchor_time_us = -1;
}

/* =========================================================================
 * D2. Embedded text subtitle cache (demux-thread decode, lock-protected ring)
 * ========================================================================= */
#define SUB_MAX_TRACKS 64 /* discs carry thirty and more */
#define SUB_MAX_CUES   512
#define SUB_TEXT_CAP   512

typedef struct {
    int64_t start_us;
    int64_t end_us;
    char    text[SUB_TEXT_CAP];
} SubCue;

typedef struct {
    int             stream_index;
    int             codec_id;
    int             decodable;
    AVCodecContext *ctx;
    SubCue         *cues;
    int             write_pos;
    int             count;
    struct SubPktRing *ring; /* picture subtitles only */
} SubTrack;

static SubTrack        g_subs[SUB_MAX_TRACKS];
static int             g_nsubs = 0;
static pthread_mutex_t g_sub_mtx = PTHREAD_MUTEX_INITIALIZER;
static SubTrack *sub_find_track_by_stream(int stream_index);
#include "nuvio_subimg.inc"

static int sub_supported_codec(int codec_id) {
    switch (codec_id) {
    case AV_CODEC_ID_SUBRIP:
    case AV_CODEC_ID_ASS:
    case AV_CODEC_ID_SSA:
    case AV_CODEC_ID_WEBVTT:
    case AV_CODEC_ID_MOV_TEXT:
        return 1;
    default:
        return 0;
    }
}

static void sub_trim(char *s) {
    if (!s) return;
    size_t len = strlen(s);
    while (len > 0 && (s[len - 1] == ' ' || s[len - 1] == '\t' ||
                       s[len - 1] == '\r' || s[len - 1] == '\n')) {
        s[--len] = '\0';
    }
    size_t start = 0;
    while (s[start] == ' ' || s[start] == '\t' || s[start] == '\r' || s[start] == '\n') start++;
    if (start > 0) memmove(s, s + start, len - start + 1);
}

/* "<i>", "</i>" or "<00:01.000>", but not the "<" of "I <3 you". */
static int sub_is_tag(const char *s) {
    size_t n = 1;
    if (s[1] >= '0' && s[1] <= '9') n += strspn(s + 1, "0123456789:.");
    else if ((s[1] | 32) >= 'a' && (s[1] | 32) <= 'z') n += strcspn(s + 1, "<>");
    else if (s[1] == '/') n += strcspn(s + 1, "<>");
    return s[n] == '>' && n > 1;
}

static void sub_clean_text(const char *input, char *output, size_t output_size) {
    if (!input || !output || output_size == 0) return;
    size_t w = 0;
    int in_angle = 0, in_brace = 0, drawing = 0;
    for (size_t i = 0; input[i] && w + 1 < output_size; i++) {
        unsigned char c = (unsigned char)input[i];
        if (c == '<' && sub_is_tag(input + i)) { in_angle = 1; continue; }
        if (in_angle && c == '>') { in_angle = 0; continue; }
        if (c == '{') { in_brace = 1; continue; }
        if (in_brace && c == '}') { in_brace = 0; continue; }
        /* {\p1} starts a drawing, {\p0} goes back to words. */
        if (in_brace && c == '\\' && input[i + 1] == 'p' && input[i + 2] >= '0' && input[i + 2] <= '9') drawing = input[i + 2] != '0';
        if (in_angle || in_brace || drawing) continue;
        if (c == '\\' && (input[i + 1] == 'N' || input[i + 1] == 'n')) {
            output[w++] = '\n';
            i++;
            continue;
        }
        if (strncmp(input + i, "&amp;", 5) == 0) { output[w++] = '&'; i += 4; continue; }
        if (strncmp(input + i, "&lt;", 4) == 0) { output[w++] = '<'; i += 3; continue; }
        if (strncmp(input + i, "&gt;", 4) == 0) { output[w++] = '>'; i += 3; continue; }
        if (strncmp(input + i, "&nbsp;", 6) == 0) { output[w++] = ' '; i += 5; continue; }
        if (c == '\t' || c == '\r') c = ' ';
        output[w++] = (char)c;
    }
    output[w] = '\0';
    sub_trim(output);
}

static const char *sub_ass_payload(const char *ass) {
    if (!ass) return NULL;
    int fields_to_skip = (strncmp(ass, "Dialogue:", 9) == 0) ? 9 : 8;
    int commas = 0;
    for (const char *p = ass; *p; p++) {
        if (*p == ',' && ++commas >= fields_to_skip) return p + 1;
    }
    return ass;
}

static void sub_append_line(char *dst, size_t cap, const char *line) {
    if (!dst || !line || !line[0] || cap == 0) return;
    size_t used = strlen(dst);
    if (used > 0 && used + 1 < cap) { dst[used++] = '\n'; dst[used] = '\0'; }
    if (used + 1 >= cap) return;
    snprintf(dst + used, cap - used, "%s", line);
}

static void sub_extract_text(AVSubtitle *sub, char *out, size_t cap) {
    if (!sub || !out || cap == 0) return;
    out[0] = '\0';
    for (unsigned i = 0; i < sub->num_rects; i++) {
        AVSubtitleRect *r = sub->rects ? sub->rects[i] : NULL;
        if (!r) continue;
        const char *raw = NULL;
        if (r->text && r->text[0]) raw = r->text;
        else if (r->ass && r->ass[0]) raw = sub_ass_payload(r->ass);
        if (!raw || !raw[0]) continue;
        char cleaned[SUB_TEXT_CAP];
        sub_clean_text(raw, cleaned, sizeof(cleaned));
        if (cleaned[0]) sub_append_line(out, cap, cleaned);
    }
}

static int sub_payload_has(const uint8_t *data, int size, const char *needle) {
    if (!data || size <= 0 || !needle) return 0;
    size_t nl = strlen(needle);
    if (nl == 0 || (size_t)size < nl) return 0;
    for (int i = 0; i + (int)nl <= size; i++) {
        if (memcmp(data + i, needle, nl) == 0) return 1;
    }
    return 0;
}

static int sub_looks_text(const char *s) {
    if (!s || !s[0]) return 0;
    int printable = 0;
    for (const unsigned char *p = (const unsigned char *)s; *p; p++) {
        if (*p < 0x20 && *p != '\n' && *p != '\r' && *p != '\t') return 0;
        if (*p >= 0x20) printable++;
    }
    return printable > 0;
}

static int sub_copy_packet_text(const uint8_t *data, int size, char *out, size_t cap) {
    if (!data || size <= 0 || !out || cap == 0) return 0;
    size_t n = (size_t)size;
    if (n >= cap) n = cap - 1;
    memcpy(out, data, n);
    out[n] = '\0';
    return 1;
}

static void sub_close_tracks(void) {
    for (int i = 0; i < g_nsubs; i++) {
        if (g_subs[i].ctx) avcodec_free_context(&g_subs[i].ctx);
        free(g_subs[i].cues);
        g_subs[i].cues = NULL;
        if (g_subs[i].ring) { subp_clear(g_subs[i].ring); free(g_subs[i].ring); }
    }
    g_sub_epoch++;
    simg_reset(-1);
    g_simg.shown = 0;
    g_sub_delay_ms = 0;
    memset(g_subs, 0, sizeof(g_subs));
    g_nsubs = 0;
    pthread_mutex_lock(&g_sub_mtx);
    g_sidx = -1;
    pthread_mutex_unlock(&g_sub_mtx);
}

/* When the subtitles inside the film came by, for files whose index does not say. Demux thread writes. */
#define SUB_SEEN 16384
static struct { int32_t stream; int64_t ms; } g_seen[SUB_SEEN];
static int g_seen_n = 0;

static void sub_seen(const AVPacket *pkt, int codec_id) {
    int64_t ts = (pkt->pts != AV_NOPTS_VALUE) ? pkt->pts : pkt->dts;
    if (ts == AV_NOPTS_VALUE || pkt->stream_index < 0 || pkt->stream_index >= (int)g_fmt->nb_streams) return;
    /* A Blu-ray picture without any objects only takes the last one away. */
    if (codec_id == AV_CODEC_ID_HDMV_PGS_SUBTITLE && pkt->size > 13 && pkt->data[0] == 0x16 && pkt->data[13] == 0) return;
    AVRational ms_tb = {1, 1000};
    pthread_mutex_lock(&g_sub_mtx);
    g_seen[g_seen_n % SUB_SEEN].stream = pkt->stream_index;
    g_seen[g_seen_n % SUB_SEEN].ms = av_rescale_q(ts, g_fmt->streams[pkt->stream_index]->time_base, ms_tb);
    if (++g_seen_n >= 4 * SUB_SEEN) g_seen_n -= 2 * SUB_SEEN; /* stays full */
    pthread_mutex_unlock(&g_sub_mtx);
}

/* Up to `cap` times of this track, the latest first. Returns how many. */
int nuvio_subtimes_seen(int stream, int64_t *ms, int cap) {
    int k = 0;
    pthread_mutex_lock(&g_sub_mtx);
    int n = g_seen_n < SUB_SEEN ? g_seen_n : SUB_SEEN;
    for (int i = 1; i <= n && k < cap; i++) {
        int at = (g_seen_n - i) % SUB_SEEN;
        if (g_seen[at].stream == stream) ms[k++] = g_seen[at].ms;
    }
    pthread_mutex_unlock(&g_sub_mtx);
    return k;
}

static void sub_init_tracks(AVFormatContext *fmt) {
    sub_close_tracks();
    g_seen_n = 0;
    if (!fmt) return;
    char lb[160];
    int lb_len = snprintf(lb, sizeof(lb), "[engine] subtitle tracks:");
    for (unsigned i = 0; i < fmt->nb_streams && g_nsubs < SUB_MAX_TRACKS; i++) {
        AVStream *st = fmt->streams[i];
        if (!st || !st->codecpar || st->codecpar->codec_type != AVMEDIA_TYPE_SUBTITLE) continue;
        SubTrack *t = &g_subs[g_nsubs];
        memset(t, 0, sizeof(*t));
        t->stream_index = (int)i;
        t->codec_id = (int)st->codecpar->codec_id;
        int image = sub_is_image(t->codec_id);
        if (image) t->ring = (SubPktRing *)calloc(1, sizeof(SubPktRing));
        else if (sub_supported_codec(t->codec_id)) t->cues = (SubCue *)calloc(SUB_MAX_CUES, sizeof(SubCue));
        if (t->cues || t->ring) {
            const AVCodec *dec = avcodec_find_decoder(st->codecpar->codec_id);
            if (dec) {
                AVCodecContext *c = avcodec_alloc_context3(dec);
                if (c) {
                    if (avcodec_parameters_to_context(c, st->codecpar) >= 0) {
                        c->pkt_timebase = st->time_base;
                        if (avcodec_open2(c, dec, NULL) >= 0) t->ctx = c;
                        else avcodec_free_context(&c);
                    } else {
                        avcodec_free_context(&c);
                    }
                }
            }
            t->decodable = (t->codec_id == AV_CODEC_ID_SUBRIP || t->ctx != NULL) ? 1 : 0;
        }
        if (lb_len > 0 && lb_len < (int)sizeof(lb) - 1) {
            lb_len += snprintf(lb + lb_len, sizeof(lb) - (size_t)lb_len,
                               " %d:%s(%d)", t->stream_index,
                               avcodec_get_name((enum AVCodecID)t->codec_id), t->decodable);
        }
        g_nsubs++;
    }
    if (g_nsubs == 0) snprintf(lb, sizeof(lb), "[engine] subtitle tracks: none");
    elog(lb);
}

static SubTrack *sub_find_track_by_stream(int stream_index) {
    for (int i = 0; i < g_nsubs; i++) {
        if (g_subs[i].stream_index == stream_index) return &g_subs[i];
    }
    return NULL;
}

static void sub_append_cue(SubTrack *t, int64_t start_us, int64_t end_us, const char *text) {
    if (!t || !t->cues || !text || !text[0]) return;
    if (end_us <= start_us) end_us = start_us + 5000000LL;
    pthread_mutex_lock(&g_sub_mtx);
    SubCue *c = &t->cues[t->write_pos];
    c->start_us = start_us;
    c->end_us = end_us;
    snprintf(c->text, sizeof(c->text), "%s", text);
    t->write_pos = (t->write_pos + 1) % SUB_MAX_CUES;
    if (t->count < SUB_MAX_CUES) t->count++;
    pthread_mutex_unlock(&g_sub_mtx);
}

/* Demux-thread only: flush subtitle decoders and drop stale cues for a new seek epoch. */
static void sub_reset_for_seek(void) {
    pthread_mutex_lock(&g_sub_mtx);
    for (int i = 0; i < g_nsubs; i++) {
        g_subs[i].write_pos = 0;
        g_subs[i].count = 0;
        subp_clear(g_subs[i].ring);
    }
    g_sub_epoch++;
    pthread_mutex_unlock(&g_sub_mtx);
    for (int i = 0; i < g_nsubs; i++) {
        /* The UI thread owns the picture decoders. */
        if (g_subs[i].ctx && !g_subs[i].ring) avcodec_flush_buffers(g_subs[i].ctx);
    }
}

/* Demux-thread only: decode one subtitle packet into its track's cue ring. */
static void sub_feed_packet(const AVPacket *pkt) {
    if (!pkt || !g_fmt) return;
    SubTrack *t = sub_find_track_by_stream(pkt->stream_index);
    if (t) sub_seen(pkt, t->codec_id);
    if (!t || !t->decodable) return;
    AVStream *st = (pkt->stream_index >= 0 && pkt->stream_index < (int)g_fmt->nb_streams)
                   ? g_fmt->streams[pkt->stream_index] : NULL;
    if (!st) return;
    AVRational us_tb = {1, 1000000};
    int64_t ts = (pkt->pts != AV_NOPTS_VALUE) ? pkt->pts : pkt->dts;
    int64_t base_us = (ts != AV_NOPTS_VALUE) ? av_rescale_q(ts, st->time_base, us_tb) : 0;
    int64_t dur_us = (pkt->duration > 0) ? av_rescale_q(pkt->duration, st->time_base, us_tb) : 0;
    if (t->ring) { subp_push(t->ring, pkt, base_us, dur_us); return; }
    if (dur_us <= 0) dur_us = 5000000LL;

    /* Matroska SubRip packets carry raw cue text with no timestamp header. */
    int direct_subrip = 0;
    if (t->codec_id == AV_CODEC_ID_SUBRIP && pkt->data && pkt->size > 0) {
        if (!sub_payload_has(pkt->data, pkt->size, "-->")) direct_subrip = 1;
    }
    if (direct_subrip) {
        char raw[SUB_TEXT_CAP], cleaned[SUB_TEXT_CAP];
        if (sub_copy_packet_text(pkt->data, pkt->size, raw, sizeof(raw))) {
            sub_clean_text(raw, cleaned, sizeof(cleaned));
            if (cleaned[0]) sub_append_cue(t, base_us, base_us + dur_us, cleaned);
        }
        return;
    }

    if (t->ctx) {
        AVSubtitle sub;
        memset(&sub, 0, sizeof(sub));
        sub.pts = AV_NOPTS_VALUE;
        int got = 0;
        int rc = avcodec_decode_subtitle2(t->ctx, &sub, &got, pkt);
        if (rc >= 0 && got) {
            int64_t sbase = (sub.pts != AV_NOPTS_VALUE) ? sub.pts : base_us;
            int64_t start_us = sbase + (int64_t)sub.start_display_time * 1000LL;
            int64_t end_us = sbase + (int64_t)sub.end_display_time * 1000LL;
            if (end_us <= start_us || end_us - start_us > 120000000LL) end_us = start_us + dur_us;
            if (end_us <= start_us) end_us = start_us + 5000000LL;
            char text[SUB_TEXT_CAP];
            sub_extract_text(&sub, text, sizeof(text));
            avsubtitle_free(&sub);
            /* Nothing left: a drawing, not a packet to read as raw text. */
            if (text[0]) sub_append_cue(t, start_us, end_us, text);
            return;
        } else {
            avsubtitle_free(&sub);
        }
    }

    /* Fallback for raw text packets (some WebVTT/ASS/SSA muxers). */
    if (pkt->data && pkt->size > 0) {
        char raw[SUB_TEXT_CAP], cleaned[SUB_TEXT_CAP];
        if (sub_copy_packet_text(pkt->data, pkt->size, raw, sizeof(raw)) && sub_looks_text(raw)) {
            const char *src = raw;
            if ((t->codec_id == AV_CODEC_ID_ASS || t->codec_id == AV_CODEC_ID_SSA) &&
                strncmp(raw, "Dialogue:", 9) == 0) {
                src = sub_ass_payload(raw);
            }
            sub_clean_text(src, cleaned, sizeof(cleaned));
            if (cleaned[0]) sub_append_cue(t, base_us, base_us + dur_us, cleaned);
        }
    }
}

/* Blu-ray and broadcast streams (.m2ts/.ts) do not start at zero, and have no
 * index, so a jump can land between two key frames. */
static int     g_is_ts = 0;
static int64_t g_ts_start_us = 0;

/* ---- Thread 1: Demuxer ---- */
static void *demux_thread_fn(void *arg) {
    (void)arg;
    AVPacket *pkt = av_packet_alloc();
    if (!pkt) return NULL;

    AVStream *vst = (g_vidx >= 0) ? g_fmt->streams[g_vidx] : NULL;
    AVStream *ast = (g_aidx >= 0) ? g_fmt->streams[g_aidx] : NULL;
    AVRational us_tb = {1, 1000000};
    int cur_serial = 1;
    int want_key = g_is_ts ? 400 : 0;

    while (g_hold_start && !g_session_abort) usleep(500);
    while (!g_session_abort) {
        int do_seek = 0;
        int64_t seek_us = 0;
        pthread_mutex_lock(&g_seek_mtx);
        if (g_seek_req) {
            do_seek = 1;
            seek_us = g_seek_target_us;
            g_seek_req = 0;
            g_io_seek_wait = 0;
        }
        pthread_mutex_unlock(&g_seek_mtx);

        if (do_seek && vst) {
            int64_t ts = av_rescale_q(seek_us, us_tb, vst->time_base);
            if (ts < 0) ts = 0;
            if (g_is_ts) {
                ts += av_rescale_q(g_ts_start_us, us_tb, vst->time_base);
                want_key = 400;
            }
            g_eof_reached = 0;
            cur_serial = ++g_seek_serial;
            pq_flush(&g_vq, cur_serial);
            if (g_has_audio) pq_flush(&g_aq, cur_serial);
            /* Apply any pending audio-track switch after the queue flush, and
             * before the demux loop reads packets for the new epoch. */
            pthread_mutex_lock(&g_audio_swap_mtx);
            if (g_pending_actx && g_pending_aidx >= 0) {
                g_aidx = g_pending_aidx;
                g_pending_ready = 1;
            }
            pthread_mutex_unlock(&g_audio_swap_mtx);
            sub_reset_for_seek();
            /* Drop any pending decoded frame immediately and wake video thread */
            pthread_mutex_lock(&g_frame_mtx);
            g_frame_ready = 0;
            g_ready_serial = 0;
            pthread_cond_broadcast(&g_frame_cv_consumed);
            pthread_mutex_unlock(&g_frame_mtx);

            int src = av_seek_frame(g_fmt, g_vidx, ts, AVSEEK_FLAG_BACKWARD);
            if (src >= 0) {
                g_v_discard_until_us = seek_us;
                g_a_discard_until_us = seek_us;
                g_seek_wall_us = now_us();
                g_seek_data_us = 0;
                reset_clocks_for_pos(seek_us);
            } else {
                char sb[128];
                snprintf(sb, sizeof(sb), "[engine] seek failed rc=%d target=%lldus", src, (long long)seek_us);
                elog(sb);
            }
            continue;
        }

        int rr = av_read_frame(g_fmt, pkt);
        if (rr < 0) {
            if (g_seek_req) continue; /* the read was interrupted by a new jump */
            if (rr == AVERROR_EOF) {
                pq_set_eof(&g_vq);
                if (g_has_audio) pq_set_eof(&g_aq);
                g_eof_reached = 1;
                /* Wait until aborted or a seek arrives */
                while (!g_session_abort && !g_seek_req) {
                    usleep(10000);
                }
                continue;
            }
            if (!g_session_abort) {
                char eb[128];
                snprintf(eb, sizeof(eb), "[engine] av_read_frame err=%d", rr);
                elog(eb);
                usleep(20000);
            }
            continue;
        }

        if (g_is_ts) {
            int64_t off = av_rescale_q(g_ts_start_us, us_tb, g_fmt->streams[pkt->stream_index]->time_base);
            if (pkt->pts != AV_NOPTS_VALUE) pkt->pts -= off;
            if (pkt->dts != AV_NOPTS_VALUE) pkt->dts -= off;
            /* Sound waits too, so both start together. */
            if (want_key > 0) {
                if (pkt->stream_index == g_vidx && ((pkt->flags & AV_PKT_FLAG_KEY) || want_key == 1)) want_key = 0;
                else {
                    if (pkt->stream_index == g_vidx) want_key--;
                    av_packet_unref(pkt);
                    continue;
                }
            }
        }
        if (pkt->stream_index != g_vidx) atmos_look(g_fmt, pkt);
        if (pkt->stream_index == g_vidx) {
            pq_push(&g_vq, pkt, cur_serial);
        } else if (g_has_audio && pkt->stream_index == g_aidx && ast) {
            pq_push(&g_aq, pkt, cur_serial);
        } else {
            sub_feed_packet(pkt);
        }
        av_packet_unref(pkt);
    }

    av_packet_free(&pkt);
    return NULL;
}

static int vq_full(void) { return g_vq.count >= g_vq.max_packets || g_vq.bytes >= g_vq.max_bytes; }

#include "bs_packer.h"
#include "nuvio_bitstream.inc"

/* 5.1 and 7.1 in stereo. swresample makes room for the case that every speaker is
 * at full volume at once, and that costs a 5.1 film 7.7 dB, all the time. Here the sound keeps
 * its level, and only the moments that really are too loud are turned down. */
#define MIX_FRAMES 8192
#define MIX_AHEAD  96                  /* 2 ms: known before it is played */
#define MIX_TOP    0.98f
#define MIX_FALL   (1.0f / MIX_AHEAD)  /* so it is turned down in time */
#define MIX_RISE   (1.0f / 14400.0f)   /* 0.3 s to come back */

typedef struct {
    float now;
    float sound[(MIX_AHEAD + MIX_FRAMES) * 2]; /* the first MIX_AHEAD are from the time before */
    float gain[MIX_AHEAD + MIX_FRAMES];
} MixLimit;

static void mix_reset(MixLimit *m) {
    m->now = 1.0f;
    for (int i = 0; i < MIX_AHEAD; i++) m->sound[2 * i] = m->sound[2 * i + 1] = 0.0f, m->gain[i] = 1.0f;
}

/* n new frames are in m->sound + 2 * MIX_AHEAD; gives as many, 2 ms later, for bsp_dither(). */
static void mix_limit(MixLimit *m, int n, float *out) {
    const float *in = m->sound;
    float *g = m->gain;
    for (int i = MIX_AHEAD; i < MIX_AHEAD + n; i++) {
        float l = in[2 * i] < 0 ? -in[2 * i] : in[2 * i], r = in[2 * i + 1] < 0 ? -in[2 * i + 1] : in[2 * i + 1];
        float top = l > r ? l : r;
        m->now += MIX_RISE;
        if (m->now > 1.0f) m->now = 1.0f;
        if (top * m->now > MIX_TOP) m->now = MIX_TOP / top;
        g[i] = m->now;
    }
    for (int i = MIX_AHEAD + n - 2; i >= 0; i--)
        if (g[i] > g[i + 1] + MIX_FALL) g[i] = g[i + 1] + MIX_FALL;
    for (int i = 0; i < 2 * n; i++) out[i] = in[i] * g[i / 2];
    memmove(m->sound, m->sound + 2 * n, MIX_AHEAD * 2 * sizeof(float));
    memmove(m->gain, m->gain + n, MIX_AHEAD * sizeof(float));
}

/* ---- Thread 2: Audio Decode + libSceAudioOut (Master Clock) ---- */
static void *audio_thread_fn(void *arg) {
    (void)arg;
    AVPacket *pkt = av_packet_alloc();
    AVFrame  *frm = av_frame_alloc();
    struct SwrContext *swr = NULL;
    int swr_sr = 0, swr_fmt = -1, swr_ch = 0, swr_fine = 0;
    BsDither dither = {0};
    float   *wide     = (float *)calloc(8192 * 2, sizeof(float));
    int16_t *pcm_ring = (int16_t *)calloc(8192 * 2, sizeof(int16_t));
    int16_t *silence  = (int16_t *)calloc(AUDIO_BLK_SAMPLES * 2, sizeof(int16_t));
    MixLimit *mix     = (MixLimit *)malloc(sizeof(MixLimit));
    if (!wide || !pcm_ring || !silence || !mix) {
        free(mix);
        free(wide);
        free(pcm_ring);
        free(silence);
        av_frame_free(&frm);
        av_packet_free(&pkt);
        elog("[engine] audio_thread_fn buffer alloc failed");
        return NULL;
    }
    int pcm_frames = 0;
    AVStream *ast = g_fmt->streams[g_aidx];
    AVRational us_tb = {1, 1000000};
    int64_t played_samples = 0;
    int64_t base_audio_pts_us = -1;
    int my_serial = 1, early = TRUEHD_WAIT;
    const int out_gen = g_out_gen;

    while (!g_session_abort && out_gen == g_out_gen) {
        int cur_ser = g_seek_serial;
        if (my_serial != cur_ser) {
            if (g_actx) avcodec_flush_buffers(g_actx);
            pcm_frames = 0;
            played_samples = 0;
            base_audio_pts_us = -1;
            early = TRUEHD_WAIT;
            my_serial = cur_ser;
        }

        /* Adopt an audio-track switch only after the demux seek epoch flushed
         * the old queue and marked the pending decoder ready. */
        {
            int adopt = 0;
            pthread_mutex_lock(&g_audio_swap_mtx);
            if (g_pending_actx && g_pending_ready) {
                if (g_actx) avcodec_free_context(&g_actx);
                g_actx = g_pending_actx;
                g_pending_actx = NULL;
                if (g_pending_aidx >= 0 && g_pending_aidx < (int)g_fmt->nb_streams) {
                    ast = g_fmt->streams[g_pending_aidx];
                }
                g_pending_aidx = -1;
                g_pending_ready = 0;
                adopt = 1;
            }
            pthread_mutex_unlock(&g_audio_swap_mtx);
            if (adopt) {
                if (swr) swr_free(&swr);
                swr_sr = 0;
                swr_fmt = -1;
                swr_ch = 0;
                pcm_frames = 0;
                played_samples = 0;
                base_audio_pts_us = -1;
                early = TRUEHD_WAIT;
                my_serial = cur_ser;
                elog("[engine] audio track switched");
                /* The new track may go to the receiver as it is. */
                if (bs_pick(g_aidx).mode >= 0) break;
            }
        }

        if (g_paused || g_refill) {
            if (g_audio_h >= 0) sceAudioOutOutput(g_audio_h, silence);
            else usleep(20000);
            continue;
        }

        /* Hold off audio output while video is still fast-forwarding from keyframe -> seek_us (max 2s) */
        if (pcm_frames >= AUDIO_BLK_SAMPLES) {
            if (g_v_discard_until_us >= 0 && (now_us() - g_seek_wall_us) < 2000000LL) {
                if (g_audio_h >= 0) sceAudioOutOutput(g_audio_h, silence);
                else usleep(10000);
                continue;
            }
            if (g_audio_h >= 0) sceAudioOutOutput(g_audio_h, pcm_ring);
            else usleep(42000);
            if (my_serial != g_seek_serial) continue;
            played_samples += AUDIO_BLK_SAMPLES;
            if (base_audio_pts_us >= 0) {
                audio_clock_step(base_audio_pts_us + (played_samples * 1000000LL) / 48000LL,
                                 AUDIO_BLK_SAMPLES * 1000000LL / 48000LL);
                g_last_pos_us = g_audio_clock_us;
                g_audio_clock_valid = 1;
            }
            int rem = pcm_frames - AUDIO_BLK_SAMPLES;
            if (rem > 0) memmove(pcm_ring, pcm_ring + AUDIO_BLK_SAMPLES * 2, (size_t)rem * 4);
            pcm_frames = rem;
            continue;
        }

        if (base_audio_pts_us >= 0 && g_aq.count == 0 && !g_aq.eof) {
            /* No sound here, and the reader waits for the picture, which waits for
             * this clock: go on in silence. */
            if (!vq_full()) { usleep(5000); continue; }
            if (g_audio_h >= 0) sceAudioOutOutput(g_audio_h, silence);
            else usleep(42000);
            if (my_serial != g_seek_serial) continue;
            played_samples += AUDIO_BLK_SAMPLES;
            audio_clock_step(base_audio_pts_us + (played_samples * 1000000LL) / 48000LL,
                             AUDIO_BLK_SAMPLES * 1000000LL / 48000LL);
            g_last_pos_us = g_audio_clock_us;
            continue;
        }
        int pr = pq_pop(&g_aq, pkt, my_serial);
        if (pr < 0) break;
        if (pr == 2) {
            if (g_actx) avcodec_flush_buffers(g_actx);
            pcm_frames = 0;
            played_samples = 0;
            base_audio_pts_us = -1;
            early = TRUEHD_WAIT;
            my_serial = g_seek_serial;
            continue;
        }
        if (pr == 0) {
            /* EOF: the rest, then silence. The clock goes on, because the picture
             * follows it and is often a little longer than the sound. */
            if (pcm_frames > 0) memset(pcm_ring + pcm_frames * 2, 0, (size_t)(AUDIO_BLK_SAMPLES - pcm_frames) * 4);
            else g_audio_done = my_serial;
            if (g_audio_h >= 0) sceAudioOutOutput(g_audio_h, pcm_frames > 0 ? pcm_ring : silence);
            else usleep(42000);
            pcm_frames = 0;
            if (my_serial != g_seek_serial) continue;
            if (base_audio_pts_us < 0 && g_audio_clock_valid) { base_audio_pts_us = g_audio_clock_us; played_samples = 0; }
            if (base_audio_pts_us >= 0) {
                played_samples += AUDIO_BLK_SAMPLES;
                audio_clock_step(base_audio_pts_us + (played_samples * 1000000LL) / 48000LL,
                                 AUDIO_BLK_SAMPLES * 1000000LL / 48000LL);
                g_last_pos_us = g_audio_clock_us;
            }
            continue;
        }

        if (truehd_too_early(pkt, &early)) { av_packet_unref(pkt); continue; }
        if (avcodec_send_packet(g_actx, pkt) == 0) {
            while (!g_session_abort && my_serial == g_seek_serial && avcodec_receive_frame(g_actx, frm) == 0) {
                int64_t pts_us = (frm->best_effort_timestamp != AV_NOPTS_VALUE)
                    ? av_rescale_q(frm->best_effort_timestamp, ast->time_base, us_tb)
                    : -1;
                if (g_a_discard_until_us >= 0 && pts_us >= 0) {
                    if (pts_us < g_a_discard_until_us - 40000) {
                        av_frame_unref(frm);
                        continue;
                    }
                    g_a_discard_until_us = -1;
                    base_audio_pts_us = pts_us;
                    played_samples = 0;
                    pcm_frames = 0;
                } else if (base_audio_pts_us < 0 && pts_us >= 0) {
                    base_audio_pts_us = pts_us;
                    played_samples = 0;
                } else if (base_audio_pts_us >= 0 && pts_us >= 0) {
                    int64_t expected_us = base_audio_pts_us + ((played_samples + pcm_frames) * 1000000LL) / 48000LL;
                    int64_t drift = pts_us - expected_us;
                    if (drift > 150000LL || drift < -150000LL) {
                        base_audio_pts_us = pts_us - ((int64_t)pcm_frames * 1000000LL) / 48000LL;
                        played_samples = 0;
                    }
                }

                int in_ch = frm->ch_layout.nb_channels;
                if (in_ch <= 0 || frm->sample_rate <= 0) { av_frame_unref(frm); continue; }
                if (!swr || swr_sr != frm->sample_rate || swr_fmt != frm->format || swr_ch != in_ch) {
                    if (swr) swr_free(&swr);
                    AVChannelLayout out_ch = AV_CHANNEL_LAYOUT_STEREO;
                    swr = bsp_swr_open(&out_ch, &frm->ch_layout, frm->format, frm->sample_rate,
                                       in_ch > 2 ? 1000.0f : 1.0f, &swr_fine);
                    if (swr) {
                        mix_reset(mix);
                        swr_sr = frm->sample_rate;
                        swr_fmt = frm->format;
                        swr_ch = in_ch;
                        char ab[128];
                        snprintf(ab, sizeof(ab), "[engine] swr: %dch %dHz fmt=%d -> 2ch 48kHz S16",
                                 in_ch, frm->sample_rate, frm->format);
                        elog(ab);
                    } else {
                        av_frame_unref(frm);
                        continue;
                    }
                }
                int space = 8192 - pcm_frames;
                if (space > 0) {
                    int16_t *dst = pcm_ring + pcm_frames * 2;
                    uint8_t *dst_ptr = in_ch > 2 ? (uint8_t *)(mix->sound + 2 * MIX_AHEAD) : swr_fine ? (uint8_t *)wide : (uint8_t *)dst;
                    const uint8_t **src = (const uint8_t **)frm->extended_data;
                    int out_n = swr_convert(swr, &dst_ptr, space, src, frm->nb_samples);
                    if (out_n > 0 && in_ch > 2) mix_limit(mix, out_n, wide);
                    if (out_n > 0 && swr_fine) bsp_dither(&dither, wide, dst, out_n, 2);
                    if (out_n > 0) pcm_frames += out_n;
                }
                av_frame_unref(frm);
            }
        }
        av_packet_unref(pkt);
    }

    if (swr) swr_free(&swr);
    free(mix);
    free(wide);
    free(pcm_ring);
    free(silence);
    av_frame_free(&frm);
    av_packet_free(&pkt);
    return NULL;
}

/* Convert rare r==2 non-mappable AVFrame (e.g. 4:2:2 / RGB) into planar YUV420P. */
static int map_sws_fallback_frame(AVFrame *avf, pp_frame *out) {
    int w = avf->width & ~1;
    int h = avf->height & ~1;
    if (w <= 0 || h <= 0) return -1;
    if (!g_sws_fb || g_fb_w != w || g_fb_h != h || g_fb_fmt != avf->format) {
        g_last_valid = 0;
        if (g_sws_fb) sws_freeContext(g_sws_fb);
        free(g_fb_y); free(g_fb_u); free(g_fb_v);
        g_fb_y = (uint8_t *)malloc((size_t)w * (size_t)h);
        g_fb_u = (uint8_t *)malloc((size_t)(w / 2) * (size_t)(h / 2));
        g_fb_v = (uint8_t *)malloc((size_t)(w / 2) * (size_t)(h / 2));
        g_sws_fb = sws_getContext(avf->width, avf->height, (enum AVPixelFormat)avf->format,
                                  w, h, AV_PIX_FMT_YUV420P, SWS_BILINEAR, NULL, NULL, NULL);
        g_fb_w = w; g_fb_h = h; g_fb_fmt = avf->format;
    }
    if (!g_sws_fb || !g_fb_y || !g_fb_u || !g_fb_v) return -1;
    uint8_t *dst[4] = { g_fb_y, g_fb_u, g_fb_v, NULL };
    int ls[4] = { w, w / 2, w / 2, 0 };
    sws_scale(g_sws_fb, (const uint8_t *const *)avf->data, avf->linesize, 0, avf->height, dst, ls);
    memset(out, 0, sizeof(*out));
    out->format = PP_FRAME_YUV420P;
    out->width = (uint32_t)w;
    out->height = (uint32_t)h;
    out->planes[0] = g_fb_y; out->strides[0] = w;
    out->planes[1] = g_fb_u; out->strides[1] = w / 2;
    out->planes[2] = g_fb_v; out->strides[2] = w / 2;
    out->color_trc = (int)avf->color_trc;
    out->color_space = (int)avf->colorspace;
    return 0;
}

/* Hands a picture to the screen. g_frame_mtx held. */
static void publish_frame(const pp_frame *frm, int serial, int preview) {
    g_ready_frame = *frm;
    hold_picture(&g_ready_av, (const AVFrame *)evo_vdec_ffmpeg_avframe(g_vdec));
    if (frm->dovi && frm->dovi_size == sizeof(evo_dovi_params)) {
        memcpy(&g_ready_dovi, frm->dovi, sizeof(evo_dovi_params));
        g_ready_has_dovi = 1;
        g_ready_frame.dovi = &g_ready_dovi;
    } else {
        g_ready_has_dovi = 0;
        g_ready_frame.dovi = NULL;
    }
    g_ready_serial = serial;
    g_ready_preview = preview;
    g_frame_ready = 1;
    pthread_cond_signal(&g_frame_cv_ready);
}

/* ---- Thread 3: Video Decode (evo_vdec: HW sceVideodec2 + SW FFmpeg/dav1d fallback) ---- */
static void *video_thread_fn(void *arg) {
    (void)arg;
    AVPacket *pkt = av_packet_alloc();
    if (!pkt) return NULL;

    AVStream *vst = g_fmt->streams[g_vidx];
    AVRational us_tb = {1, 1000000};
    int have_pending = 0;
    int my_serial = 1;
    int preview_serial = 0, skipped = 0;
    int64_t preview_us = 0;
    int drained = 0;    /* the jump for which the decoder was told that this was all */

    while (!g_session_abort) {
        if (my_serial != g_seek_serial) {
            skipped = 0;
            evo_vdec_flush(g_vdec);
            if (have_pending) { av_packet_unref(pkt); have_pending = 0; }
            my_serial = g_seek_serial;
        }

        /* After a jump while paused, still decode the one picture to show. */
        if (g_paused && g_presented_serial == my_serial) {
            usleep(10000);
            continue;
        }

        /* Drain decoded frame(s) first */
        pp_frame frm;
        memset(&frm, 0, sizeof(frm));
        int rr = evo_vdec_receive(g_vdec, &frm);
        if (rr == 1 || rr == 2) {
            /* AVI has no field for it: there only the picture itself knows. */
            AVFrame *shape = (AVFrame *)evo_vdec_ffmpeg_avframe(g_vdec);
            if (shape) g_pixel_aspect = pixel_aspect(shape);
            if (my_serial != g_seek_serial) continue;
            if (rr == 2) {
                AVFrame *avf = (AVFrame *)evo_vdec_ffmpeg_avframe(g_vdec);
                int64_t saved_pts = frm.pts_us;
                if (!avf || map_sws_fallback_frame(avf, &frm) != 0) continue;
                frm.pts_us = saved_pts;
            }
            if (g_v_discard_until_us >= 0 && frm.pts_us != INT64_MIN && frm.pts_us >= 0) {
                if (frm.pts_us < g_v_discard_until_us - 40000) {
                    skipped++;
                    if (preview_serial == my_serial) continue;
                    /* The first one is shown while the rest of the way is decoded. */
                    preview_serial = my_serial;
                    preview_us = now_us();
                    pthread_mutex_lock(&g_frame_mtx);
                    while (!g_session_abort && my_serial == g_seek_serial && g_frame_ready)
                        pthread_cond_wait(&g_frame_cv_consumed, &g_frame_mtx);
                    if (!g_session_abort && my_serial == g_seek_serial) {
                        publish_frame(&frm, my_serial, 1);
                        /* Decoding on would write over it. */
                        while (!g_session_abort && my_serial == g_seek_serial && g_frame_ready)
                            pthread_cond_wait(&g_frame_cv_consumed, &g_frame_mtx);
                    }
                    pthread_mutex_unlock(&g_frame_mtx);
                    continue;
                }
                g_v_discard_until_us = -1;
                char jb[160];
                int64_t from = g_seek_wall_us, data = g_seek_data_us;
                snprintf(jb, sizeof(jb), "[engine] jump: data after %lld ms, first picture %lld ms, exact place %lld ms, %d pictures on the way",
                         (long long)(data > from ? (data - from) / 1000 : 0),
                         (long long)(preview_serial == my_serial ? (preview_us - from) / 1000 : (now_us() - from) / 1000),
                         (long long)((now_us() - from) / 1000), skipped);
                elog(jb);
            }

            /* Wait for GPU thread to finish previous frame before publishing new borrowed planes */
            pthread_mutex_lock(&g_frame_mtx);
            while (!g_session_abort && my_serial == g_seek_serial && g_frame_ready) {
                pthread_cond_wait(&g_frame_cv_consumed, &g_frame_mtx);
            }
            if (!g_session_abort && my_serial == g_seek_serial) {
                publish_frame(&frm, my_serial, 0);
            }
            pthread_mutex_unlock(&g_frame_mtx);
            continue;
        }
        if (rr < 0) {
            char eb[96];
            if (g_eof_reached && g_vq.count == 0) g_video_done = my_serial;
            snprintf(eb, sizeof(eb), "[engine] evo_vdec_receive fatal rc=%d", rr);
            elog(eb);
            usleep(20000);
            continue;
        }

        /* Need more input */
        if (!have_pending) {
            int pr = pq_pop(&g_vq, pkt, my_serial);
            if (pr < 0) break;
            if (pr == 2) {
                evo_vdec_flush(g_vdec);
                my_serial = g_seek_serial;
                continue;
            }
            if (pr == 0) {
                /* The decoder still keeps the last pictures back. */
                if (drained != my_serial) {
                    drained = my_serial;
                    (void)evo_vdec_send_ts(g_vdec, NULL, 0, INT64_MIN, INT64_MIN);
                } else {
                    g_video_done = my_serial;
                    usleep(10000);
                }
                continue;
            }
            have_pending = 1;
            if (g_seek_data_us == 0) g_seek_data_us = now_us();
        }

        int64_t pts_us = (pkt->pts != AV_NOPTS_VALUE) ? av_rescale_q(pkt->pts, vst->time_base, us_tb) : INT64_MIN;
        int64_t dts_us = (pkt->dts != AV_NOPTS_VALUE) ? av_rescale_q(pkt->dts, vst->time_base, us_tb) : INT64_MIN;
        int sr = evo_vdec_send_ts(g_vdec, pkt->data, pkt->size, pts_us, dts_us);
        if (sr == 0) {
            av_packet_unref(pkt);
            have_pending = 0;
        } else if (sr > 0) {
            /* Decoder full — loop back and drain receive() */
            usleep(1000);
        } else {
            /* Non-fatal packet error: drop and continue */
            av_packet_unref(pkt);
            have_pending = 0;
        }
    }

    if (have_pending) av_packet_unref(pkt);
    av_packet_free(&pkt);
    return NULL;
}

/* =========================================================================
 * E. Public Player Control API
 * ========================================================================= */
#include "nuvio_preview.inc"

/* Collecting pictures needs a full buffer and a processor that does not decode the film itself. */
static int pv_film_fine(void) {
    if (g_vdec_backend != EVO_VDEC_BACKEND_NATIVE || !g_queues_inited || !g_threads_started) return 0;
    if (g_seek_req || g_refill || g_presented_serial != g_seek_serial) return 0;
    return g_eof_reached || g_vq.count >= g_vq.max_packets * 3 / 4 || g_vq.bytes >= g_vq.max_bytes * 3 / 4 ||
           g_aq.count >= g_aq.max_packets * 3 / 4;
}
static int64_t pv_film_ms(void) { return g_video_clock_us / 1000; }

void nuvio_player_close(void) {
    preview_end();
    nuvio_player_row(NULL, 0, 0);
    nuvio_row_end();
    g_last_valid = 0;
    g_session_abort = 1;
    g_http.abort_flag = 1;
    if (g_queues_inited) {
        pq_abort(&g_vq);
        pq_abort(&g_aq);
    }
    pthread_mutex_lock(&g_frame_mtx);
    g_frame_ready = 0;
    pthread_cond_broadcast(&g_frame_cv_consumed);
    pthread_cond_broadcast(&g_frame_cv_ready);
    pthread_mutex_unlock(&g_frame_mtx);

    if (g_threads_started) {
        pthread_join(g_demux_th, NULL);
        if (g_has_audio) pthread_join(g_audio_th, NULL);
        pthread_join(g_video_th, NULL);
        g_threads_started = 0;
    }

    pthread_mutex_lock(&g_audio_swap_mtx);
    if (g_pending_actx) avcodec_free_context(&g_pending_actx);
    g_pending_aidx = -1;
    g_pending_ready = 0;
    pthread_mutex_unlock(&g_audio_swap_mtx);

    sub_close_tracks();

    atmos_reset();
    bs_port_close(); /* still open when playback never started */
    if (g_audio_h >= 0) {
        sceAudioOutClose(g_audio_h);
        g_audio_h = -1;
    }
    av_frame_free(&g_ready_av);
    av_frame_free(&g_last_av);
    if (g_vdec) { evo_vdec_close(g_vdec); g_vdec = NULL; }
    if (g_actx) { avcodec_free_context(&g_actx); }
    if (g_fmt)  { avformat_close_input(&g_fmt); }
    if (g_avio) { av_freep(&g_avio->buffer); avio_context_free(&g_avio); g_avio_buf = NULL; }
    else if (g_avio_buf) { av_free(g_avio_buf); g_avio_buf = NULL; }
    http_close(&g_http);
    blk_reset(1);
    g_io_seek_wait = 0;

    if (g_queues_inited) {
        pq_destroy(&g_vq);
        pq_destroy(&g_aq);
        g_queues_inited = 0;
    }
    if (g_sws_fb) { sws_freeContext(g_sws_fb); g_sws_fb = NULL; }
    free(g_fb_y); g_fb_y = NULL;
    free(g_fb_u); g_fb_u = NULL;
    free(g_fb_v); g_fb_v = NULL;
    g_fb_w = g_fb_h = 0; g_fb_fmt = -1;

    evo_agc_runtime_set_hdr_static_peak(0);
    if (g_gfx_ready && evo_agc_runtime_hdr_output_active()) {
        evo_agc_runtime_set_hdr_output(0);
    }

    g_vidx = -1;
    g_aidx = -1;
    g_has_audio = 0;
    g_dv_profile = 0;
    g_bs_hold_until_us = 0;
    g_dv_has_rpu = 0;
    g_stream_color_trc = 0;
    g_stream_color_space = AVCOL_SPC_UNSPECIFIED;
    g_paused = 0;
    g_eof_reached = 0;
    g_hdr_logged = -1;
    g_hdr_refused = 0;
    g_hdr_check_us = 0;
    g_session_abort = 0;
    g_http.abort_flag = 0;
}

static volatile int64_t g_duration_hint_us = 0;
static int g_growing = 0; /* a trailer that is still being fetched */

/* Length of the title from the catalog, used when the file does not say. */
void nuvio_player_set_duration_hint(int seconds) {
    g_duration_hint_us = seconds > 0 ? (int64_t)seconds * 1000000LL : 0;
}

/* The stream info pass is skipped, so some files (fragmented MP4 most of all)
 * have no total: use the longest track, then the end of the index, then the hint. */
static int64_t find_duration(AVFormatContext *f) {
    AVRational us_tb = {1, 1000000};
    if (g_growing && g_duration_hint_us > 0) return g_duration_hint_us;
    if (f->duration > 0) return f->duration;
    int64_t best = 0;
    for (unsigned i = 0; i < f->nb_streams; i++) {
        AVStream *st = f->streams[i];
        if (st->duration > 0 && st->duration != AV_NOPTS_VALUE) {
            int64_t d = av_rescale_q(st->duration, st->time_base, us_tb);
            if (d > best) best = d;
        }
        int n = avformat_index_get_entries_count(st);
        const AVIndexEntry *e = n > 1 ? avformat_index_get_entry(st, n - 1) : NULL;
        if (e && e->timestamp > 0) {
            int64_t d = av_rescale_q(e->timestamp, st->time_base, us_tb);
            if (d > best) best = d;
        }
    }
    /* A fragmented file only knows the part it has read so far. */
    if (g_duration_hint_us > 0 && best < g_duration_hint_us / 2) return g_duration_hint_us;
    return best;
}

int nuvio_player_open(const char *url, int user_id) {
    nuvio_player_close();
    g_err[0] = '\0';
    g_info[0] = '\0';
    g_user_id = (user_id >= 0) ? user_id : 0xFF;

    if (!url || !url[0]) {
        set_err("the link is empty. Try another one.", 0);
        return -1;
    }
    if (parse_http_url(url, &g_http) != 0) {
        set_err("this kind of link is not supported. Try another one.", 0);
        return -2;
    }
    g_http.content_len = -1;
    g_http.abort_flag = 0;
    g_http.opens = 0;
    g_http.net_blk = 0;
    blk_reset(0);
    g_presented_serial = 0;

    int hrc = http_open_at(&g_http, 0);
    if (hrc != 0) {
        snprintf(g_err, sizeof(g_err), "http connect rc=%d", hrc);
        elog(g_err);
        const char *why;
        switch (hrc) {
            case -401: case -403: why = "the link was refused or has expired. Try another one."; break;
            case -404: case -410: case -502: why = "the file is not available. Try another one."; break;
            case -415: why = "this upload is packed or locked and cannot be streamed. Try another one."; break;
            case -429: why = "too many requests. Wait a minute and try again."; break;
            default: why = hrc <= -500 ? "the server has a problem. Try another one."
                         : hrc > -100 ? "no answer from the streaming service. Restart Nuvio and try again."
                         : "the link did not open. Try another one."; break;
        }
        snprintf(g_err, sizeof(g_err), "%s", why);
        return -2;
    }
    {
        char mb[128];
        snprintf(mb, sizeof(mb), "[engine] HTTP OK cl=%lld chunked=%d",
                 (long long)g_http.content_len, g_http.chunked);
        elog(mb);
    }

    g_avio_buf = (unsigned char *)av_malloc(HTTP_AVIO_BUF_SIZE);
    if (!g_avio_buf) { set_err("not enough memory. Restart Nuvio and try again.", 0); http_close(&g_http); return -2; }
    g_avio = avio_alloc_context(g_avio_buf, HTTP_AVIO_BUF_SIZE, 0, &g_http, avio_read_cb, NULL, avio_seek_cb);
    if (!g_avio) { set_err("not enough memory. Restart Nuvio and try again.", 0); av_free(g_avio_buf); g_avio_buf = NULL; http_close(&g_http); return -2; }
    /* Looking for the length at the end would wait for the whole download. */
    g_growing = strstr(url, "/files/get?") != NULL && strstr(url, "&total=") != NULL;
    g_avio->seekable = g_growing ? 0 : AVIO_SEEKABLE_NORMAL;

    g_fmt = avformat_alloc_context();
    g_fmt->pb = g_avio;
    g_fmt->flags |= AVFMT_FLAG_CUSTOM_IO;
    /* Large 4K remuxes can carry big Matroska header/attachment blocks before
     * the first video packets; 2 MiB probesize was too tight for some remuxes.
     * 16 MiB covers them while normal streams still probe only as far as needed. */
    g_fmt->probesize = 16 * 1024 * 1024;
    g_fmt->max_analyze_duration = 5 * AV_TIME_BASE;
    if (g_growing) {
        g_fmt->probesize = 1024 * 1024;
        g_fmt->max_analyze_duration = AV_TIME_BASE / 2;
    }
    {
        char pbuf[160];
        snprintf(pbuf, sizeof(pbuf), "[engine] open probe: cl=%lld probesize=%lld avio_buf=%d",
                 (long long)g_http.content_len, (long long)g_fmt->probesize, HTTP_AVIO_BUF_SIZE);
        elog(pbuf);
    }

    int rc = avformat_open_input(&g_fmt, NULL, NULL, NULL);
    if (rc < 0) {
        set_err(rc == AVERROR_INVALIDDATA ? "this is not a video the player knows. Try another one." : "the video did not open. Try another one.", 0);
        {
            char eb[160];
            snprintf(eb, sizeof(eb), "[engine] open failed rc=%d pos=%lld cl=%lld chunked=%d",
                     rc, (long long)g_http.pos, (long long)g_http.content_len, g_http.chunked);
            elog(eb);
        }
        nuvio_player_close();
        return -2;
    }

    /* Transport streams have no header with the picture size: without reading a
     * few frames the decoder is set up for the wrong size and never answers. */
    g_is_ts = g_fmt->iformat && g_fmt->iformat->name && strstr(g_fmt->iformat->name, "mpegts") != NULL;
    g_ts_start_us = 0;
    if (g_is_ts) {
        int64_t t0 = now_us();
        int frc = avformat_find_stream_info(g_fmt, NULL);
        if (g_fmt->start_time != AV_NOPTS_VALUE) g_ts_start_us = g_fmt->start_time;
        char ib[160];
        snprintf(ib, sizeof(ib), "[engine] transport stream: info rc=%d in %lld ms start=%lld ms dur=%lld s",
                 frc, (long long)((now_us() - t0) / 1000), (long long)(g_ts_start_us / 1000),
                 (long long)(g_fmt->duration > 0 ? g_fmt->duration / 1000000LL : 0));
        elog(ib);
    }

    g_avio->seekable = AVIO_SEEKABLE_NORMAL;
    g_duration_us = find_duration(g_fmt);
    g_vidx = av_find_best_stream(g_fmt, AVMEDIA_TYPE_VIDEO, -1, -1, NULL, 0);
    if (g_is_ts) {
        /* Dolby Vision discs carry a small second picture: take the big one. */
        for (unsigned i = 0; g_vidx >= 0 && i < g_fmt->nb_streams; i++) {
            AVCodecParameters *a = g_fmt->streams[i]->codecpar, *b = g_fmt->streams[g_vidx]->codecpar;
            if (a->codec_type == AVMEDIA_TYPE_VIDEO && a->width > b->width) g_vidx = (int)i;
        }
        if (g_vidx >= 0 && g_fmt->streams[g_vidx]->codecpar->width <= 0) {
            elog("[engine] no picture size in transport stream");
            nuvio_player_close();
            snprintf(g_err, sizeof(g_err), "the video in this file could not be read. Try another one.");
            return -4;
        }
    }
    g_aidx = av_find_best_stream(g_fmt, AVMEDIA_TYPE_AUDIO, -1, g_vidx, NULL, 0);
    if (g_vidx < 0) {
        set_err("there is no video in this file. Try another one.", 0);
        nuvio_player_close();
        return -4;
    }

    AVCodecParameters *vpar = g_fmt->streams[g_vidx]->codecpar;
    g_stream_w = vpar->width;
    g_stream_h = vpar->height;
    colour_from_headers(vpar);
    colour_from_dovi(vpar);
    g_stream_color_trc = (int)vpar->color_trc;
    g_pixel_aspect = pixel_aspect(NULL);
    if (g_pixel_aspect != 1.0f) {
        char pb[96];
        snprintf(pb, sizeof(pb), "[engine] pixel shape: %d/1000", (int)(g_pixel_aspect * 1000.0f));
        elog(pb);
    }
    evo_agc_runtime_set_hdr_static_peak(colour_peak(vpar));
    g_dv_profile = evo_dovi_stream_profile(vpar);
    g_dv_has_rpu = evo_dovi_stream_has_rpu(vpar);
    g_stream_color_space = (int)vpar->color_space;
    /* Since avformat_find_stream_info() is skipped, populate HEVC profile & bit depth from hvcC. */
    if (vpar->codec_id == AV_CODEC_ID_HEVC && vpar->extradata &&
        vpar->extradata_size >= 23 && vpar->extradata[0] == 1) {
        int prof = vpar->extradata[1] & 0x1F;
        if (vpar->profile <= 0 && prof > 0) vpar->profile = prof;
        int bd = (vpar->extradata[16] & 0x07) + 8;
        if (vpar->bits_per_raw_sample <= 0 && (bd == 8 || bd == 10)) {
            vpar->bits_per_raw_sample = bd;
        }
    }
    if (vpar->codec_id == AV_CODEC_ID_HEVC &&
        (g_dv_profile == 5 || g_dv_profile == 7 || g_dv_profile == 8)) {
        vpar->profile = FF_PROFILE_HEVC_MAIN_10;
        vpar->bits_per_raw_sample = 10;
    }
    if (g_is_ts && vpar->bits_per_raw_sample <= 0) {
        if (vpar->format == AV_PIX_FMT_YUV420P10LE) vpar->bits_per_raw_sample = 10;
        else if (vpar->format == AV_PIX_FMT_YUV420P) vpar->bits_per_raw_sample = 8;
    }
    snprintf(g_vcodec_name, sizeof(g_vcodec_name), "%s", avcodec_get_name(vpar->codec_id));

    /* Log all tracks */
    {
        char tb[224];
        snprintf(tb, sizeof(tb), "[engine] open OK: nb=%u dur=%llds v=%s %dx%d trc=%d dv_p=%d rpu=%d peak=%d",
                 g_fmt->nb_streams, (long long)(g_duration_us / 1000000LL),
                 g_vcodec_name, g_stream_w, g_stream_h, g_stream_color_trc, g_dv_profile, g_dv_has_rpu, colour_peak(vpar));
        elog(tb);
        snprintf(tb, sizeof(tb), "[engine] vpar: prof=%d bits=%d fmt=%d ext=%d ext0=0x%02x",
                 vpar->profile, vpar->bits_per_raw_sample, (int)vpar->format,
                 vpar->extradata_size, (vpar->extradata && vpar->extradata_size > 0) ? vpar->extradata[0] : 0);
        elog(tb);
    }

    /* Pictures while the bar is moved. A transport stream has no list of places to look them up. */
    preview_film(g_http.host, g_http.port, g_http.path, g_is_ts || g_growing || g_http.chunked ? 0 : g_http.content_len,
                 g_vidx, g_stream_color_trc, g_dv_profile == 5);

    /* Open video decoder via evo_vdec (HW sceVideodec2 preferred, SW FFmpeg/dav1d fallback) */
    evo_vdec_open_params vp;
    memset(&vp, 0, sizeof(vp));
    vp.backend          = EVO_VDEC_BACKEND_NATIVE;
    vp.codec_id         = (int)vpar->codec_id;
    vp.width            = vpar->width;
    vp.height           = vpar->height;
    vp.extradata        = vpar->extradata;
    vp.extradata_size   = vpar->extradata_size;
    vp.avctx_params     = vpar;
    vp.thread_count     = 6;
    vp.thread_type      = FF_THREAD_FRAME | FF_THREAD_SLICE;
    vp.flag2_fast       = 0;
    vp.skip_loop_filter = EVO_VDEC_KEEP;
    vp.skip_frame       = EVO_VDEC_KEEP;
    vp.skip_idct        = EVO_VDEC_KEEP;

    g_vdec = evo_vdec_open(&vp, &g_vdec_backend);
    if (!g_vdec) {
        snprintf(g_err, sizeof(g_err), "vdec open failed (%s): %s",
                 g_vcodec_name, evo_vdec_open_result_name(evo_vdec_last_open_result()));
        elog(g_err);
        nuvio_player_close();
        snprintf(g_err, sizeof(g_err), "the PS5 could not start this video format (%s). Try another one.", g_vcodec_name);
        return -5;
    }
    {
        char vb[96];
        snprintf(vb, sizeof(vb), "[engine] vdec_open ok backend=%d", (int)g_vdec_backend);
        elog(vb);
    }

    /* Open optional audio decoder + libSceAudioOut (48 kHz stereo S16, 2048 samples/block) */
    g_has_audio = 0;
    if (g_aidx >= 0) {
        AVCodecParameters *apar = g_fmt->streams[g_aidx]->codecpar;
        const AVCodec *adec = avcodec_find_decoder(apar->codec_id);
        if (adec) {
            g_actx = avcodec_alloc_context3(adec);
            if (g_actx && avcodec_parameters_to_context(g_actx, apar) >= 0 &&
                avcodec_open2(g_actx, adec, NULL) >= 0) {
                /* The HDMI switch happens here, behind the loading screen. */
                g_bs_failed = 0;
                BsRoute route = bs_pick(g_aidx);
                if (route.mode >= 0 && bs_port_open(&route) != 0) bs_fail(&route);
                if (g_bs_h < 0) pcm_port_open();
                g_has_audio = 1;
                char ab[128];
                snprintf(ab, sizeof(ab), "[engine] audio=%s h=0x%x",
                         avcodec_get_name(apar->codec_id), (unsigned)g_audio_h);
                elog(ab);
            }
        }
    }

    /* Enumerate + open embedded text subtitle decoders (off by default). */
    sub_init_tracks(g_fmt);

    /* Reset queues, clocks, and launch 3 worker threads */
    {
        /* TrueHD is ~1200 packets/s, so the audio queue needs a far larger
         * packet cap or it blocks the demuxer long before video fills up. */
        int scale = g_buffer_mb > 32 ? g_buffer_mb / 32 : 1;
        pq_init(&g_vq, PQ_MAX_PACKETS * scale * 2, (size_t)g_buffer_mb * 1024 * 1024);
        pq_init(&g_aq, 16384 * scale, (size_t)AQ_MAX_BYTES * (size_t)scale);
    }
    g_queues_inited = 1;
    g_session_abort = 0;
    g_paused = 0;
    g_eof_reached = 0;
    g_seek_req = 0;
    g_video_done = g_audio_done = 0;
    g_seek_serial = 1;
    g_seek_wall_us = 0;
    g_v_discard_until_us = -1;
    g_a_discard_until_us = -1;
    g_frame_ready = 0;
    g_ready_serial = 0;
    g_drop_streak = 0;
    g_hdr_logged = -1;
    g_hdr_refused = 0;
    g_hdr_check_us = 0;
    g_last_present_us = now_us();
    reset_clocks_for_pos(0);
    g_refill = 0;
    g_refill_ms = REFILL_MIN_MS;

    pthread_attr_t attr;
    pthread_attr_init(&attr);
    pthread_attr_setstacksize(&attr, 1024 * 1024);
    pthread_create(&g_demux_th, &attr, demux_thread_fn, NULL);
    if (g_has_audio) pthread_create(&g_audio_th, &attr, audio_main_fn, NULL);
    pthread_create(&g_video_th, &attr, video_thread_fn, NULL);
    pthread_attr_destroy(&attr);
    g_threads_started = 1;

    snprintf(g_info, sizeof(g_info), "%s %dx%d [%s]%s",
             g_vcodec_name, g_stream_w, g_stream_h,
             (g_vdec_backend == EVO_VDEC_BACKEND_NATIVE) ? "HW VDEC2" : "SW FF",
             (g_dv_profile > 0) ? " DV" : "");
    {
        char ob[192];
        snprintf(ob, sizeof(ob), "[engine] PLAYING: %s audio=%d", g_info, g_has_audio);
        elog(ob);
    }
    return 0;
}

/* ---- Opening in the background, so the loading screen stays alive ---- */
static pthread_t     g_open_th;
static int           g_open_active = 0;
static volatile int  g_open_done = 0;
static volatile int  g_open_rc = 0;
static char         *g_open_url = NULL;
static int           g_open_user = 0;

static void *open_thread_fn(void *arg) {
    (void)arg;
    g_open_rc = nuvio_player_open(g_open_url, g_open_user);
    g_open_done = 1;
    return NULL;
}

int nuvio_player_open_start(const char *url, int user_id) {
    nuvio_player_close();
    g_open_cancel = 0;
    g_open_done = 0;
    g_open_rc = 0;
    free(g_open_url);
    size_t n = url ? strlen(url) + 1 : 0;
    g_open_url = n ? (char *)malloc(n) : NULL;
    if (!g_open_url) return -1;
    memcpy(g_open_url, url, n);
    g_open_user = user_id;
    pthread_attr_t attr;
    pthread_attr_init(&attr);
    pthread_attr_setstacksize(&attr, 4 * 1024 * 1024);
    int rc = pthread_create(&g_open_th, &attr, open_thread_fn, NULL);
    pthread_attr_destroy(&attr);
    if (rc != 0) return -1;
    g_open_active = 1;
    return 0;
}

/* 1 = still opening, 0 = playing, negative = failed (see last_error). */
int nuvio_player_open_poll(void) {
    if (!g_open_active) return g_open_rc;
    if (!g_open_done) return 1;
    pthread_join(g_open_th, NULL);
    g_open_active = 0;
    return g_open_rc;
}

/* Gives up on opening. Returns once the player is closed. */
void nuvio_player_open_cancel(void) {
    if (g_open_active) {
        g_open_cancel = 1;
        pthread_join(g_open_th, NULL);
        g_open_active = 0;
    }
    nuvio_player_close();
    g_open_cancel = 0;
}

/* What the picture is doing, for the loading indicators. */
#define PLAYER_FIRST_FRAME 1   /* nothing shown yet */
#define PLAYER_SEEKING     2   /* waiting for the picture after a jump */
#define PLAYER_STALLED     4   /* ran out of data */
int nuvio_player_state(int64_t *pos_ms, int64_t *dur_ms, int64_t *file_bytes) {
    if (pos_ms) *pos_ms = g_last_pos_us / 1000;
    if (dur_ms) *dur_ms = g_duration_us / 1000;
    if (file_bytes) *file_bytes = g_http.content_len;
    int st = 0;
    if (g_presented_serial == 0) st |= PLAYER_FIRST_FRAME;
    else if (g_seek_req || g_presented_serial != g_seek_serial) st |= PLAYER_SEEKING;
    else if (!g_paused && !g_eof_reached && now_us() - g_last_present_us > 700000LL) st |= PLAYER_STALLED;
    return st;
}

/* 1 before opening: nothing is read until the tracks and the place are chosen. Then 0. */
void nuvio_player_hold_start(int on) { g_hold_start = on; }

void nuvio_player_set_buffer_mb(int mb) {
    g_buffer_mb = mb < 32 ? 32 : (mb > 128 ? 128 : mb);
}

/* Milliseconds of video queued ahead; *full is set when no more can be read
 * (either queue is at its limit, or the file has ended). */
int nuvio_player_buffered_ms(int *full) {
    if (full) *full = 1;
    if (!g_threads_started || !g_queues_inited || !g_fmt || g_vidx < 0) return 0;
    AVRational ms_tb = {1, 1000};
    int64_t ms = 0;
    pthread_mutex_lock(&g_vq.mtx);
    if (g_vq.head && g_vq.tail) {
        int64_t a = g_vq.head->pkt->dts != AV_NOPTS_VALUE ? g_vq.head->pkt->dts : g_vq.head->pkt->pts;
        int64_t b = g_vq.tail->pkt->dts != AV_NOPTS_VALUE ? g_vq.tail->pkt->dts : g_vq.tail->pkt->pts;
        if (a != AV_NOPTS_VALUE && b != AV_NOPTS_VALUE && b > a) {
            ms = av_rescale_q(b - a, g_fmt->streams[g_vidx]->time_base, ms_tb);
        }
    }
    int is_full = g_vq.eof || g_vq.count >= g_vq.max_packets || g_vq.bytes >= g_vq.max_bytes;
    pthread_mutex_unlock(&g_vq.mtx);
    if (g_has_audio) {
        pthread_mutex_lock(&g_aq.mtx);
        is_full |= g_aq.count >= g_aq.max_packets || g_aq.bytes >= g_aq.max_bytes;
        pthread_mutex_unlock(&g_aq.mtx);
    }
    if (full) *full = is_full;
    return ms > 600000 ? 600000 : (int)ms;
}

/* 1 while picture and sound wait for the buffer. */
static int refill_wait(void) {
    int64_t now = now_us();
    if (g_paused || g_seek_req || g_eof_reached || g_presented_serial != g_seek_serial) { g_refill = 0; return 0; }
    if (!g_refill && now - g_last_present_us < 400000LL) return 0;
    int full = 0, ms = nuvio_player_buffered_ms(&full);
    if (!g_refill) {
        if (ms >= 300 || full || now < g_bs_hold_until_us) return 0;
        g_refill = 1;
        g_refill_since_us = now;
        char b[96];
        snprintf(b, sizeof(b), "[engine] ran out of data: waiting for %d ms", g_refill_ms);
        elog(b);
    }
    if (ms < g_refill_ms && !full && now - g_refill_since_us < 30000000LL) return 1;
    /* It happened again: ask for more the next time. */
    if (g_refill_ms < REFILL_MAX_MS) g_refill_ms *= 2;
    g_refill = 0;
    g_wall_anchor_pts_us = -1;
    return 0;
}

int nuvio_player_seek_rel(int delta_sec) {
    if (!g_threads_started) return -1;
    pthread_mutex_lock(&g_seek_mtx);
    int64_t base = g_seek_req ? g_seek_target_us : g_last_pos_us;
    int64_t target = base + (int64_t)delta_sec * 1000000LL;
    if (target < 0) target = 0;
    if (g_duration_us > 0 && target > g_duration_us) target = g_duration_us;
    g_seek_target_us = target;
    g_last_pos_us = target;
    g_seek_req = 1;
    g_io_seek_wait = 1;
    pthread_mutex_unlock(&g_seek_mtx);
    pq_wake_reader(&g_vq);
    pq_wake_reader(&g_aq);
    return 0;
}

int nuvio_player_seek_to(int64_t pos_ms) {
    if (!g_threads_started) return -1;
    pthread_mutex_lock(&g_seek_mtx);
    int64_t target = pos_ms < 0 ? 0 : pos_ms * 1000LL;
    if (g_duration_us > 0 && target > g_duration_us - 5000000LL) target = g_duration_us - 5000000LL;
    if (target < 0) target = 0;
    g_seek_target_us = target;
    g_last_pos_us = target;
    g_seek_req = 1;
    g_io_seek_wait = 1;
    pthread_mutex_unlock(&g_seek_mtx);
    pq_wake_reader(&g_vq);
    pq_wake_reader(&g_aq);
    return 0;
}

/* =========================================================================
 * E2. Track metadata + audio/subtitle switching APIs
 * ========================================================================= */
typedef struct NuvioTrackInfo {
    int32_t kind;          /* 0 = video, 1 = audio, 2 = subtitle */
    int32_t stream_index;  /* index into AVFormatContext->streams */
    char    codec[32];
    char    language[16];
    char    title[128];
    int32_t channels;
    int32_t sample_rate;
    int32_t width;
    int32_t height;
    int32_t is_default;
    int32_t is_forced;
    int32_t is_selected;
    int32_t decodable;
} NuvioTrackInfo;

static void track_copy_meta(AVDictionary *md, const char *key, char *dst, size_t cap);

/* Chapter i of the file: start in ms and its name. Returns 0, or -1 past the last one. */
int nuvio_player_chapter(int i, int64_t *start_ms, char *title, int cap) {
    if (!g_fmt || i < 0 || i >= (int)g_fmt->nb_chapters || !g_fmt->chapters[i]) return -1;
    AVChapter *c = g_fmt->chapters[i];
    AVRational ms_tb = {1, 1000};
    if (start_ms) *start_ms = av_rescale_q(c->start, c->time_base, ms_tb);
    if (title && cap > 0) track_copy_meta(c->metadata, "title", title, (size_t)cap);
    return 0;
}

static void track_copy_meta(AVDictionary *md, const char *key, char *dst, size_t cap) {
    if (dst && cap > 0) dst[0] = '\0';
    if (!md || !dst || cap == 0) return;
    AVDictionaryEntry *e = av_dict_get(md, key, NULL, 0);
    if (e && e->value) snprintf(dst, cap, "%s", e->value);
}

static int track_stream_at(int ordinal, int *kind_out) {
    if (!g_fmt || ordinal < 0) return -1;
    int n = 0;
    for (unsigned i = 0; i < g_fmt->nb_streams; i++) {
        AVStream *st = g_fmt->streams[i];
        if (!st || !st->codecpar) continue;
        int kind = -1;
        if (st->codecpar->codec_type == AVMEDIA_TYPE_VIDEO) kind = 0;
        else if (st->codecpar->codec_type == AVMEDIA_TYPE_AUDIO) kind = 1;
        else if (st->codecpar->codec_type == AVMEDIA_TYPE_SUBTITLE) kind = 2;
        if (kind < 0) continue;
        if (n == ordinal) {
            if (kind_out) *kind_out = kind;
            return (int)i;
        }
        n++;
    }
    return -1;
}

int nuvio_player_track_count(void) {
    if (!g_fmt) return 0;
    int n = 0;
    for (unsigned i = 0; i < g_fmt->nb_streams; i++) {
        AVStream *st = g_fmt->streams[i];
        if (!st || !st->codecpar) continue;
        enum AVMediaType ty = st->codecpar->codec_type;
        if (ty == AVMEDIA_TYPE_VIDEO || ty == AVMEDIA_TYPE_AUDIO || ty == AVMEDIA_TYPE_SUBTITLE) n++;
    }
    return n;
}

int nuvio_player_get_track(int ordinal, NuvioTrackInfo *out) {
    if (!out) return -1;
    memset(out, 0, sizeof(*out));
    int kind = -1;
    int si = track_stream_at(ordinal, &kind);
    if (si < 0) return -1;
    AVStream *st = g_fmt->streams[si];
    AVCodecParameters *par = st->codecpar;
    out->kind = kind;
    out->stream_index = si;
    snprintf(out->codec, sizeof(out->codec), "%s", avcodec_get_name(par->codec_id));
    track_copy_meta(st->metadata, "language", out->language, sizeof(out->language));
    track_copy_meta(st->metadata, "title", out->title, sizeof(out->title));
    out->channels = (kind == 1) ? par->ch_layout.nb_channels : 0;
    out->sample_rate = (kind == 1) ? par->sample_rate : 0;
    out->width = (kind == 0) ? par->width : 0;
    out->height = (kind == 0) ? par->height : 0;
    out->is_default = (st->disposition & AV_DISPOSITION_DEFAULT) ? 1 : 0;
    out->is_forced = (st->disposition & AV_DISPOSITION_FORCED) ? 1 : 0;
    if (kind == 0) {
        out->is_selected = (si == g_vidx) ? 1 : 0;
        out->decodable = 1;
    } else if (kind == 1) {
        out->is_selected = (g_has_audio && si == g_aidx) ? 1 : 0;
        out->decodable = 1;
    } else {
        out->is_selected = (si == g_sidx) ? 1 : 0;
        SubTrack *t = sub_find_track_by_stream(si);
        out->decodable = (t && t->decodable) ? 1 : 0;
    }
    return 0;
}

static int track_append(char *buf, int cap, int used, const char *fmt, ...) {
    if (!buf || cap <= 0) return 0;
    if (used < 0) used = 0;
    if (used >= cap - 1) return cap - 1;
    va_list ap;
    va_start(ap, fmt);
    int n = vsnprintf(buf + used, (size_t)(cap - used), fmt, ap);
    va_end(ap);
    if (n < 0) return used;
    used += n;
    if (used >= cap) used = cap - 1;
    return used;
}

/* Compact one-line-per-track text listing (UTF-8, NUL-terminated). */
int nuvio_player_track_info(char *buf, int cap) {
    if (!buf || cap <= 0) return -1;
    buf[0] = '\0';
    if (!g_fmt) return -1;
    int count = nuvio_player_track_count();
    int used = track_append(buf, cap, 0, "TRACKS %d\n", count);
    for (int i = 0; i < count; i++) {
        NuvioTrackInfo ti;
        if (nuvio_player_get_track(i, &ti) != 0) continue;
        const char *k = (ti.kind == 0) ? "V" : (ti.kind == 1) ? "A" : "S";
        used = track_append(buf, cap, used, "%s %d %s", k, ti.stream_index, ti.codec);
        if (ti.kind == 0) used = track_append(buf, cap, used, " %dx%d", ti.width, ti.height);
        if (ti.kind == 1) used = track_append(buf, cap, used, " %dch %dHz", ti.channels, ti.sample_rate);
        if (ti.language[0]) used = track_append(buf, cap, used, " lang=%s", ti.language);
        if (ti.title[0]) used = track_append(buf, cap, used, " title=\"%s\"", ti.title);
        if (ti.is_default) used = track_append(buf, cap, used, " default");
        if (ti.is_forced) used = track_append(buf, cap, used, " forced");
        if (ti.is_selected) used = track_append(buf, cap, used, " selected");
        if (ti.decodable) used = track_append(buf, cap, used, " ok");
        used = track_append(buf, cap, used, "\n");
    }
    return used;
}

int nuvio_player_get_active_audio(void) {
    return (g_has_audio && g_aidx >= 0) ? g_aidx : -1;
}

int nuvio_player_get_active_subtitle(void) {
    return g_sidx;
}

int nuvio_player_get_current_streams(int *video_idx, int *audio_idx, int *sub_idx) {
    if (!g_fmt) return -1;
    if (video_idx) *video_idx = g_vidx;
    if (audio_idx) *audio_idx = (g_has_audio && g_aidx >= 0) ? g_aidx : -1;
    if (sub_idx) *sub_idx = g_sidx;
    return 0;
}

/*
 * Switch the active audio track.
 *
 * The new decoder is opened here, but swapped in by the audio thread only
 * after the demux thread executes a normal seek-epoch restart at the current
 * playback position. That reuses the existing A/V sync barriers and discard
 * windows, clears the stale audio queue, and keeps the video/HDR path and
 * HTTP session untouched (video briefly re-syncs from the keyframe exactly as
 * a user seek does). Returns 0 when queued; negative on validation/open error.
 */
int nuvio_player_select_audio(int stream_index) {
    if (!g_fmt || !g_threads_started) return -1;
    if (stream_index < 0 || stream_index >= (int)g_fmt->nb_streams) return -1;
    AVStream *st = g_fmt->streams[stream_index];
    if (!st || !st->codecpar || st->codecpar->codec_type != AVMEDIA_TYPE_AUDIO) return -2;
    if (!g_has_audio) return -3; /* no audio worker was started for this session */
    if (stream_index == g_aidx) return 0;

    AVCodecParameters *apar = st->codecpar;
    const AVCodec *adec = avcodec_find_decoder(apar->codec_id);
    if (!adec) return -4;
    AVCodecContext *nctx = avcodec_alloc_context3(adec);
    if (!nctx) return -5;
    if (avcodec_parameters_to_context(nctx, apar) < 0 ||
        avcodec_open2(nctx, adec, NULL) < 0) {
        avcodec_free_context(&nctx);
        return -6;
    }

    pthread_mutex_lock(&g_audio_swap_mtx);
    if (g_pending_actx) avcodec_free_context(&g_pending_actx);
    g_pending_actx = nctx;
    g_pending_aidx = stream_index;
    g_pending_ready = 0;
    pthread_mutex_unlock(&g_audio_swap_mtx);

    int64_t target = 0;
    pthread_mutex_lock(&g_seek_mtx);
    int64_t base = g_seek_req ? g_seek_target_us
                   : (g_audio_clock_valid ? g_audio_clock_us : g_last_pos_us);
    if (base < 0) base = 0;
    if (g_duration_us > 0 && base > g_duration_us) base = g_duration_us;
    target = base;
    g_seek_target_us = target;
    g_last_pos_us = target;
    g_seek_req = 1;
    pthread_mutex_unlock(&g_seek_mtx);
    pq_wake_reader(&g_vq);
    pq_wake_reader(&g_aq);

    {
        char sb[128];
        snprintf(sb, sizeof(sb), "[engine] select_audio stream=%d (%s) at %lldus",
                 stream_index, avcodec_get_name(apar->codec_id), (long long)target);
        elog(sb);
    }
    return 0;
}

/*
 * Select an embedded subtitle stream (stream_index from nuvio_player_get_track
 * / track_info), or -1 to turn subtitles off. Every supported embedded text
 * track is decoded in the demux thread into its own cue ring, so switching is
 * instant and does not seek or touch A/V timing. Returns 0 on success.
 */
int nuvio_player_select_subtitle(int stream_index) {
    if (!g_fmt) return -1;
    if (stream_index == -1) {
        pthread_mutex_lock(&g_sub_mtx);
        g_sidx = -1;
        pthread_mutex_unlock(&g_sub_mtx);
        return 0;
    }
    if (stream_index < 0 || stream_index >= (int)g_fmt->nb_streams) return -1;
    AVStream *st = g_fmt->streams[stream_index];
    if (!st || !st->codecpar || st->codecpar->codec_type != AVMEDIA_TYPE_SUBTITLE) return -2;
    SubTrack *t = sub_find_track_by_stream(stream_index);
    if (!t || !t->decodable) return -3;
    pthread_mutex_lock(&g_sub_mtx);
    g_sidx = stream_index;
    pthread_mutex_unlock(&g_sub_mtx);
    {
        char sb[96];
        snprintf(sb, sizeof(sb), "[engine] subtitle stream=%d (%s)",
                 stream_index, avcodec_get_name(st->codecpar->codec_id));
        elog(sb);
    }
    return 0;
}

/* Active cue text at playback timestamp time_us (microseconds). Returns 1 and
 * writes NUL-terminated UTF-8 into buf when a cue is active, 0 when none.
 * Cues that overlap go below each other, the oldest first. */
int nuvio_player_get_subtitle_text(int64_t time_us, char *buf, int cap) {
    if (!buf || cap <= 0) return -1;
    buf[0] = '\0';
    if (!g_fmt) return -1;
    int found = 0;
    const char *last = "";
    pthread_mutex_lock(&g_sub_mtx);
    int sidx = g_sidx;
    if (sidx >= 0) {
        SubTrack *t = sub_find_track_by_stream(sidx);
        if (t && t->cues && t->count > 0) {
            for (int i = 0; i < t->count; i++) {
                SubCue *c = &t->cues[(t->write_pos - t->count + i + SUB_MAX_CUES) % SUB_MAX_CUES];
                /* The same line again is only its outline or glow. */
                if (time_us >= c->start_us && time_us < c->end_us && strcmp(c->text, last) != 0) {
                    sub_append_line(buf, (size_t)cap, c->text);
                    last = c->text;
                    found = 1;
                }
            }
        }
    }
    pthread_mutex_unlock(&g_sub_mtx);
    return found;
}

/* Same as nuvio_player_get_subtitle_text() at the current playback clock. */
int nuvio_player_get_subtitle_now(char *buf, int cap) {
    int64_t pos = g_audio_clock_valid ? g_audio_clock_us : g_last_pos_us;
    return nuvio_player_get_subtitle_text(pos - (int64_t)g_sub_delay_ms * 1000, buf, cap);
}

void nuvio_player_get_hud(char *buf, int cap) {
    if (!buf || cap <= 0) return;
    int64_t cur_s = g_last_pos_us / 1000000LL;
    int64_t dur_s = g_duration_us / 1000000LL;
    const char *be = (g_vdec_backend == EVO_VDEC_BACKEND_NATIVE) ? "HW VDEC2" : "SW FF";
    const char *hdr = "";
    if (g_dv_profile > 0) {
        hdr = !evo_agc_runtime_hdr_output_active() ? " [DV->SDR]"
              : evo_agc_runtime_hdr_map_mode() == 2 ? " [DV->HDR10, fitted per scene]" : " [DV->HDR10]";
    } else if (evo_agc_runtime_hdr_output_active()) {
        hdr = " [HDR10]";
    }
    int vq_n = g_queues_inited ? g_vq.count : 0;
    int aq_n = (g_queues_inited && g_has_audio) ? g_aq.count : 0;
    snprintf(buf, (size_t)cap, "%s %dx%d [%s]%s  %02lld:%02lld/%02lld:%02lld  VQ:%d AQ:%d",
             g_vcodec_name, g_stream_w, g_stream_h, be, hdr,
             (long long)(cur_s / 60), (long long)(cur_s % 60),
             (long long)(dur_s / 60), (long long)(dur_s % 60),
             vq_n, aq_n);
}

/* The same order as Stats in src/info.rs. */
typedef struct {
    int64_t net_bytes, file_bytes, ahead_bytes;
    int32_t dropped, buffer_ms, full, kbps, fps_milli, width, height, bits, dv_profile, hdr_file, hdr_out, hardware;
} NuvioStats;

/* The helper downloads the film and has more of it ready than the player: it is asked for both.
 * On a thread of its own, for the picture must not wait for the answer. */
static volatile int64_t g_helper_down = -1, g_helper_ahead = 0;
static int g_helper_busy = 0;

static void *helper_ask(void *arg) {
    int port = (int)(intptr_t)arg;
    char buf[1024];
    int got = 0;
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd >= 0) {
        struct timeval tv = { .tv_sec = 1, .tv_usec = 0 };
        (void)setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
        (void)setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));
        struct sockaddr_in sa;
        memset(&sa, 0, sizeof(sa));
        sa.sin_len = sizeof(sa);
        sa.sin_family = AF_INET;
        sa.sin_port = htons((uint16_t)port);
        sa.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        int n = snprintf(buf, sizeof(buf), "GET /ahead HTTP/1.1\r\nHost: 127.0.0.1:%d\r\nConnection: close\r\n\r\n", port);
        if (connect_soon(fd, &sa) == 0 && send(fd, buf, (size_t)n, 0) == n) {
            ssize_t r;
            while (got < (int)sizeof(buf) - 1 && (r = recv(fd, buf + got, sizeof(buf) - 1 - (size_t)got, 0)) > 0) got += (int)r;
        }
        close(fd);
    }
    buf[got] = 0;
    const char *a = strstr(buf, "\"ahead\":"), *d = strstr(buf, "\"down\":");
    g_helper_ahead = a && d ? strtoll(a + 8, NULL, 10) : 0;
    g_helper_down = a && d ? strtoll(d + 7, NULL, 10) : -1;
    __atomic_store_n(&g_helper_busy, 0, __ATOMIC_RELEASE);
    return NULL;
}

/* `helper`: count what the helper downloads, not what the player takes from it. The answer is the one from
 * the call before. */
void nuvio_player_stats(NuvioStats *o, int helper) {
    memset(o, 0, sizeof(*o));
    o->net_bytes = helper ? g_helper_down : g_net_bytes;
    o->ahead_bytes = helper ? g_helper_ahead : 0;
    if (helper && g_http.port > 0 && !__atomic_exchange_n(&g_helper_busy, 1, __ATOMIC_ACQUIRE)) {
        pthread_t th;
        pthread_attr_t at;
        pthread_attr_init(&at);
        pthread_attr_setstacksize(&at, 128 * 1024);
        pthread_attr_setdetachstate(&at, PTHREAD_CREATE_DETACHED);
        if (pthread_create(&th, &at, helper_ask, (void *)(intptr_t)g_http.port) != 0) __atomic_store_n(&g_helper_busy, 0, __ATOMIC_RELEASE);
        pthread_attr_destroy(&at);
    }
    o->file_bytes = g_http.content_len;
    o->dropped = g_dropped_all;
    int full = 0;
    o->buffer_ms = nuvio_player_buffered_ms(&full);
    o->full = full;
    if (!g_fmt || g_vidx < 0) return;
    if (g_queues_inited && o->buffer_ms > 1000) o->kbps = (int32_t)((int64_t)(g_vq.bytes + (g_has_audio ? g_aq.bytes : 0)) * 8 / o->buffer_ms);
    const AVStream *st = g_fmt->streams[g_vidx];
    AVRational r = st->avg_frame_rate.num > 0 && st->avg_frame_rate.den > 0 ? st->avg_frame_rate : st->r_frame_rate;
    if (r.num > 0 && r.den > 0) o->fps_milli = (int32_t)(((int64_t)r.num * 1000 + r.den / 2) / r.den);
    o->width = g_stream_w;
    o->height = g_stream_h;
    o->bits = st->codecpar->bits_per_raw_sample;
    o->dv_profile = g_dv_profile;
    o->hdr_file = g_stream_color_trc;
    o->hdr_out = evo_agc_runtime_hdr_output_active();
    o->hardware = g_vdec_backend == EVO_VDEC_BACKEND_NATIVE;
}
const char *nuvio_player_codec(void) { return g_vcodec_name; }

/* The picture's own label first, then what the file says. */
static int picture_space(const pp_frame *f) {
    return f->color_space != AVCOL_SPC_UNSPECIFIED ? f->color_space : g_stream_color_space;
}

/* The row of pictures while the bar is moved: boxes for below and above the OSD. As long as it is
 * set, the last picture is shown again for every refresh of the screen, so that the row glides. */
static const uint8_t *g_row = NULL;
static int g_row_back = 0, g_row_n = 0;
void nuvio_player_row(const void *quads, int back, int n) {
    g_row = (const uint8_t *)quads;
    g_row_back = back;
    g_row_n = quads ? n : 0;
}

/* Draws one picture with the OSD on top. */
static int draw_picture(const pp_frame *frm, int trc, const uint32_t *osd_argb, int osd_w, int osd_h,
                        int show_osd, int osd_dirty) {
    int ten_bit = (frm->format == PP_FRAME_NV12_10 || frm->format == PP_FRAME_YUV420P10) ? 1 : 0;
    int semi = (frm->format == PP_FRAME_NV12 || frm->format == PP_FRAME_NV12_10) ? 1 : 0;
    int is_direct = (g_vdec_backend == EVO_VDEC_BACKEND_NATIVE) ? 1 : 0;
    int coded_h = (frm->coded_height > 0) ? (int)frm->coded_height : (int)frm->height;

    evo_agc_runtime_set_player_mode(1);
    evo_agc_runtime_set_pixel_aspect(g_pixel_aspect);
    if (g_row_n > 0) {
        /* The row covers it all, so the slow fill of 33 MB is not needed. */
        evo_agc_runtime_skip_clear();
        evo_agc_runtime_frame_begin();
        nuvio_row_black();
    }
    int brc = evo_agc_blit_yuv(
        frm->planes[0], frm->strides[0],
        semi ? frm->planes[1] : NULL, semi ? frm->strides[1] : 0,
        semi ? NULL : frm->planes[1], semi ? 0 : frm->strides[1],
        semi ? NULL : frm->planes[2], semi ? 0 : frm->strides[2],
        (int)frm->width, coded_h,
        (int)frm->width, (int)frm->height,
        0 /* PP_ASPECT_FIT */, ten_bit, trc, picture_space(frm), is_direct,
        (frm->pts_us != INT64_MIN) ? frm->pts_us : 0,
        frm->dovi);
    if (brc != 0) return brc;
    if (g_row_n > 0) nuvio_row_draw(g_row, g_row_back, 0);
    if (show_osd && osd_argb && osd_w > 0 && osd_h > 0) {
        evo_agc_composite_bgra(g_osd_abgr, osd_w, osd_h, osd_dirty);
        evo_agc_runtime_note_ui_drawn();
    }
    if (g_row_n > 0) {
        nuvio_row_draw(g_row + (size_t)g_row_back * 128u, g_row_n - g_row_back, 1);
        evo_agc_runtime_note_ui_drawn();
    }
    evo_agc_runtime_frame_end();
    evo_agc_runtime_present();
    return 0;
}

/* A picture for the current position is waiting to be shown. */
int nuvio_player_frame_ready(void) {
    return g_frame_ready && !g_seek_req && g_ready_serial == g_seek_serial;
}

/* Everything was read, shown and heard. */
int nuvio_player_ended(void) {
    static int64_t still_at = -1, still_from = 0;
    if (!g_eof_reached || g_seek_req || g_vq.count != 0 || g_frame_ready || g_paused) { still_from = 0; return 0; }
    if (g_video_done == g_seek_serial && (!g_has_audio || g_audio_done == g_seek_serial)) return 1;
    /* Should a sound port or a decoder give up here: 5 s in which nothing moves are the end too. */
    int64_t at = g_audio_clock_us + g_video_clock_us, now = now_us();
    if (still_from == 0 || at != still_at) { still_at = at; still_from = now; }
    return now - still_from > 5000000LL;
}

int64_t nuvio_now_ms(void) { return now_us() / 1000; }

/* Main-thread GPU present tick.
 * Returns: 1 = frame blitted, 2 = last frame redrawn with a new OSD,
 *          0 = waiting/paused, -1 = EOF & queues empty. */
/* Pictures skipped to stay with the sound, since the last call. */
int nuvio_player_take_dropped(void) { int n = g_dropped; g_dropped = 0; return n; }

int nuvio_player_present_tick(const uint32_t *osd_argb, int osd_w, int osd_h, int show_osd, int osd_dirty) {
    if (!g_gfx_ready || !g_threads_started) return -1;

    /* A new OSD may have to wait for the next picture: remember it until drawn. */
    static int osd_pending = 0;
    if (osd_dirty) {
        if (show_osd && osd_argb && osd_w * osd_h <= g_osd_abgr_cap)
            convert_argb_to_abgr(osd_argb, g_osd_abgr, osd_w * osd_h);
        osd_pending = 1;
    }

    int refill = refill_wait();
    /* Few packets left: the source is late, not the player. */
    if (refill || g_paused || g_seek_req || g_presented_serial != g_seek_serial || now_us() < g_bs_hold_until_us ||
        (!g_eof_reached && g_vq.count < 8))
        g_catch_up_until_us = now_us() + CATCH_UP_US;
    pthread_mutex_lock(&g_frame_mtx);
    int have = g_frame_ready && !refill;
    if (!have) {
        pthread_mutex_unlock(&g_frame_mtx);
        if (nuvio_player_ended()) return -1;
        if ((osd_pending || g_row_n > 0) && g_last_valid) {
            /* No new picture (paused, jumping or loading): keep the OSD moving. */
            int trc0 = picture_trc(&g_last_frame);
            if (draw_picture(&g_last_frame, trc0, osd_argb, osd_w, osd_h, show_osd, osd_pending) == 0) { osd_pending = 0; return 2; }
        }
        usleep(2000);
        return 0;
    }
    if (g_ready_serial != g_seek_serial) {
        /* Stale frame from an older seek epoch: drop immediately without presenting */
        g_frame_ready = 0;
        pthread_cond_signal(&g_frame_cv_consumed);
        pthread_mutex_unlock(&g_frame_mtx);
        return 0;
    }

    if (now_us() < g_bs_hold_until_us) {
        g_settle_wall_us = g_last_present_us = now_us();
        g_wall_anchor_pts_us = -1;
        pthread_mutex_unlock(&g_frame_mtx);
        usleep(2000);
        return 0;
    }

    pp_frame frm = g_ready_frame;
    int64_t fpts = frm.pts_us;
    int preview = g_ready_preview;

    /* HDR10 for HDR and Dolby Vision films. The console cannot be asked first: its
     * output status only tells what is shown now, and that is SDR while the menus are up. */
    int trc = picture_trc(&frm);
    int want_hdr = ((trc == 16 || trc == 18 || g_dv_profile == 5) &&
                    g_hdr_allowed && !g_hdr_refused) ? 1 : 0;

    /* Audio-master A/V sync (wall-clock anchored during 350ms settle after open/seek) */
    if (!preview && !g_paused && fpts != INT64_MIN && fpts >= 0) {
        int64_t now = now_us();
        int64_t master_us = -1;
        int using_audio = (g_has_audio && g_audio_clock_valid && g_v_discard_until_us < 0 &&
                           (now - g_settle_wall_us) > 350000LL);
        if (using_audio) {
            master_us = audio_clock_smooth();
        } else {
            if (g_wall_anchor_pts_us < 0) {
                g_wall_anchor_pts_us = fpts;
                g_wall_anchor_time_us = now;
            }
            master_us = g_wall_anchor_pts_us + (now - g_wall_anchor_time_us);
        }

        int64_t diff_us = fpts - master_us;
        if (diff_us < -90000LL && diff_us > -3000000LL && g_drop_streak < 4) {
            /* Video frame > 90ms late: drop it to catch up to audio (cap 4 drops in a row) */
            g_drop_streak++;
            g_dropped++;
            if (now >= g_catch_up_until_us) g_dropped_all++;
            g_frame_ready = 0;
            pthread_cond_signal(&g_frame_cv_consumed);
            pthread_mutex_unlock(&g_frame_mtx);
            return 0;
        }
        if (diff_us > 12000LL && diff_us < 3000000LL) {
            /* Video frame early: keep waiting (never run away at 2x speed!) */
            pthread_mutex_unlock(&g_frame_mtx);
            if (g_row_n > 0 && g_last_valid &&
                draw_picture(&g_last_frame, picture_trc(&g_last_frame), osd_argb, osd_w, osd_h, show_osd, osd_pending) == 0) {
                osd_pending = 0;
                return 2;
            }
            usleep(2000);
            return 0;
        }
        if (diff_us >= 3000000LL || diff_us <= -3000000LL) {
            /* Large PTS discontinuity: re-anchor wall clock */
            g_wall_anchor_pts_us = fpts;
            g_wall_anchor_time_us = now;
            if (using_audio && diff_us >= 3000000LL && diff_us < 10000000LL) {
                pthread_mutex_unlock(&g_frame_mtx);
                usleep(2000);
                return 0;
            }
        }
    }
    g_drop_streak = 0;
    /* A jump may flush the decoder while this picture is being drawn. */
    if (g_vdec_backend != EVO_VDEC_BACKEND_NATIVE) {
        g_last_valid = 0;
        hold_picture(&g_last_av, g_ready_av);
    }

    pthread_mutex_unlock(&g_frame_mtx);

    /* Switch HDR10 output mode strictly between frames (before frame_begin) */
    if (want_hdr != evo_agc_runtime_hdr_output_active()) {
        int hrc = evo_agc_runtime_set_hdr_output(want_hdr);
        if (g_hdr_logged != want_hdr) {
            char hb[128];
            snprintf(hb, sizeof(hb), "[engine] HDR output -> %s (rc=%d trc=%d dv_p=%d)",
                     want_hdr ? "ON (HDR10 PQ)" : "OFF (SDR)", hrc, trc, g_dv_profile);
            elog(hb);
            g_hdr_logged = want_hdr;
        }
        if (want_hdr && hrc != 0) g_hdr_refused = 1;
        if (hrc == 0) g_hdr_check_us = now_us() + 3000000LL;
        if (hrc == 0 && g_has_audio && g_bs_h >= 0) g_bs_hold_until_us = now_us() + BS_HOLD_US;
    }

    if (g_hdr_check_us > 0 && now_us() > g_hdr_check_us) {
        g_hdr_check_us = 0;
        evo_agc_runtime_log_output("3 s after the switch");
    }

    /* Blit decoded frame directly via RDNA2 GPU shader (zero CPU pixel conversion!) */
    int brc = draw_picture(&frm, trc, osd_argb, osd_w, osd_h, show_osd, osd_pending);
    if (brc == 0) osd_pending = 0;
    /* The hardware decoder's pictures stay in place for several frames, and so does
     * the converted copy; the software decoder's are held in g_last_av. */
    g_last_valid = 0;
    if (!preview && brc == 0 && (g_vdec_backend == EVO_VDEC_BACKEND_NATIVE || (g_fb_y && frm.planes[0] == g_fb_y) ||
                                 (g_last_av && g_last_av->buf[0]))) {
        g_last_frame = frm;
        if (frm.dovi) { g_last_dovi = g_ready_dovi; g_last_frame.dovi = &g_last_dovi; }
        g_last_valid = 1;
    }
    if (!preview) g_presented_serial = g_ready_serial;
    g_last_present_us = now_us();

    if (!preview && fpts != INT64_MIN && fpts >= 0) {
        g_video_clock_us = fpts;
        if (!g_has_audio || !g_audio_clock_valid) g_last_pos_us = fpts;
    }

    /* Release borrowed decoder planes back to video thread */
    pthread_mutex_lock(&g_frame_mtx);
    g_frame_ready = 0;
    pthread_cond_signal(&g_frame_cv_consumed);
    pthread_mutex_unlock(&g_frame_mtx);
    return 1;
}
