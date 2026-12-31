/* Small pictures of the place on the bar, while it is moved.
 *
 * Kept apart from the player on purpose: an own connection, an own reader of the file and an
 * own decoder on the CPU. The film goes on in the console's video decoder and never waits for
 * this. When anything here fails there is just no picture.
 *
 * The connection asks with "peek=1": the helpers then leave the film's own downloads alone, and
 * together they never use more connections than the user has set. With "peek=2" the helper only
 * answers while the film downloads nothing at all.
 *
 * With nuvio_preview_ahead() pictures are also collected while the film plays, one at a time and
 * only while its buffer is full. They are kept for the last ten films. */

#include <libavutil/pixdesc.h>
#include <math.h>

#include <dirent.h>
#include <sys/stat.h>
#include <utime.h>
#define STB_IMAGE_WRITE_IMPLEMENTATION
#define STB_IMAGE_WRITE_STATIC
#define STBI_WRITE_NO_STDIO
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wunused-function"
#include "third_party/stb_image_write.h"
#pragma GCC diagnostic pop

int  nuvio_image_decode(const uint8_t *data, int len, int *out_w, int *out_h, uint32_t **out_argb);
void nuvio_image_free(void *p);

#define PV_W       480               /* widest picture */
#define PV_H       270
#define PV_KEEP    2000              /* pictures of one film, as JPEG */
#define PV_BYTES   (48 << 20)        /* and the room for them */
#define PV_BLK     (256 * 1024)
#define PV_BLKS    12                /* 3 MB for every worker */
#define PV_ASK     3                 /* blocks in one request */
#define PV_BUDGET  (64LL << 20)      /* bytes for one picture; a file without a list of places would be read whole */
#define PV_PATIENT 1500000LL         /* a slow picture is given up for a newer place after this */
#define PV_WORKERS 3
#define PV_NEAR    45000             /* ms: a picture this far away is shown until the right one is there */
#define PV_CLOSE   5000              /* ms: near enough while the bar is moving */
#define PV_FILMS   10                /* films whose pictures are kept on the console */
#ifndef PV_DIR
#define PV_DIR     "/data/nuvio-rs/scrub"
#endif

typedef struct {
    int64_t  from, to;               /* right for these places, ms */
    int      id, len;
    uint64_t use;
    uint8_t *jpg;
} PvPic;

/* PV_EXACT: the place the bar is at. PV_AHEAD: where it goes next. PV_FILL: collected while the
 * film plays. PV_WARM: only opens the file. PV_TIMES: when the subtitles inside it are shown. */
enum { PV_NONE, PV_EXACT, PV_AHEAD, PV_FILL, PV_WARM, PV_TIMES };

#define PV_SUBS 64                   /* subtitle tracks of one film */

/* Everything one thread needs for itself. */
typedef struct {
    pthread_t        th;
    int              n, started, job;
    AVFormatContext *fmt;
    AVIOContext     *io;
    AVCodecContext  *dec;
    int64_t          pos, budget, job_us, job_target, got, next_us;
    int              ready, broke, later, failed; /* later: the film needs the line; failed: no answer */
    uint64_t         blk_clock;
    int              fd;
    int64_t          net_blk, net_end;
    struct { int64_t idx; int len; uint64_t use; uint8_t *data; } blk[PV_BLKS];
    float            light[1025];
} PvW;

static struct {
    pthread_mutex_t mtx;
    pthread_cond_t  cv;
    int             running, workers;
    volatile int    quit, off, open;
    volatile int64_t target;         /* ms, -1 = nothing wanted */
    int64_t         moved_us, step;  /* when the bar moved last, and by how much */
    /* The film, set before the threads start. */
    char            host[128], path[8300];
    int             port, vidx, trc, dv5;
    int64_t         size, dur;
    /* Collecting ahead of time. */
    int             ahead;           /* the setting */
    volatile int    fill;
    int             pass, fill_fails, fill_n;
    int64_t         fill_i, fill_got, fill_from;
    int64_t         hole[32];        /* places that did not work */
    int             holes;
    PvPic           pic[PV_KEEP];
    int             pics;
    int64_t         bytes;
    uint64_t        clock;
    int             next_id, fails, said;
    FILE           *store;
    PvW             w[PV_WORKERS];
    /* For auto sync: 0 nobody asked, 1 on its way, 2 here, -1 not possible with this file. */
    volatile int    times;
    int             can, tries, subs;
    struct { int stream, n; int64_t *ms; } sub[PV_SUBS];
} g_pv = { .mtx = PTHREAD_MUTEX_INITIALIZER, .cv = PTHREAD_COND_INITIALIZER, .target = -1 };

/* Told by the player: the film has all it needs for now, and where it is (ms). */
static int     pv_film_fine(void);
static int64_t pv_film_ms(void);

static int64_t pv_gap(int64_t a, int64_t b) { return a > b ? a - b : b - a; }

static int pv_stop(PvW *w) {
    if (g_pv.quit) return 1;
    int64_t target = g_pv.target;
    switch (w->job) {
    case PV_FILL: return target >= 0;
    case PV_WARM:
    case PV_TIMES: return 0;
    case PV_AHEAD: return target < 0 || (w->ready && pv_gap(target, w->job_target) > 600000 && now_us() - w->job_us > 500000);
    default: return target < 0 || (w->ready && target != w->job_target && now_us() - w->job_us > PV_PATIENT);
    }
}

static void pv_hangup(PvW *w) {
    if (w->fd >= 0) close(w->fd);
    w->fd = -1;
}

/* Bytes, or 0 when it ended, failed or nobody wants it any more. */
static int pv_recv(PvW *w, uint8_t *buf, int n) {
    int64_t t0 = now_us();
    while (!pv_stop(w) && now_us() - t0 < 20000000LL) {
        struct pollfd p = { .fd = w->fd, .events = POLLIN };
        int r = poll(&p, 1, 50);
        if (r < 0 && errno != EINTR) return 0;
        if (r <= 0) continue;
        ssize_t k = recv(w->fd, buf, (size_t)n, 0);
        if (k < 0 && (errno == EINTR || errno == EAGAIN)) continue;
        return k > 0 ? (int)k : 0;
    }
    return 0;
}

static int pv_ask(PvW *w, int64_t blk) {
    pv_hangup(w);
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0) return -1;
    struct timeval tv = { .tv_sec = 2, .tv_usec = 0 };
    (void)setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));
    struct sockaddr_in sa;
    memset(&sa, 0, sizeof(sa));
#ifndef __linux__
    sa.sin_len = sizeof(sa);
#endif
    sa.sin_family = AF_INET;
    sa.sin_port = htons((uint16_t)g_pv.port);
    /* Always a helper on this console, so connecting is a matter of microseconds. */
    if (inet_pton(AF_INET, g_pv.host, &sa.sin_addr) != 1 || connect(fd, (struct sockaddr *)&sa, sizeof(sa)) != 0) {
        close(fd);
        return -1;
    }
    w->fd = fd;
    int64_t end = blk + PV_ASK, last = end * PV_BLK - 1;
    if (last >= g_pv.size) last = g_pv.size - 1;
    char req[8704];
    int n = snprintf(req, sizeof(req), "GET %s%s HTTP/1.1\r\nHost: %s:%d\r\nRange: bytes=%lld-%lld\r\nConnection: close\r\n\r\n",
                     g_pv.path, w->job == PV_FILL && g_pv.port != 8788 ? "2" : "1", g_pv.host, g_pv.port, (long long)(blk * PV_BLK), (long long)last);
    for (int at = 0; at < n;) {
        ssize_t k = send(fd, req + at, (size_t)(n - at), 0);
        if (k <= 0) { pv_hangup(w); return -1; }
        at += (int)k;
    }
    char head[4096];
    int len = 0;
    while (len < (int)sizeof(head) - 1) {
        if (pv_recv(w, (uint8_t *)head + len, 1) != 1) { pv_hangup(w); return -1; }
        head[++len] = 0;
        if (len >= 4 && memcmp(head + len - 4, "\r\n\r\n", 4) == 0) break;
    }
    int status = 0;
    int known = sscanf(head, "HTTP/%*s %d", &status) == 1;
    if (known && status == 503) w->later = 1; /* the film needs the line */
    if (!known || status != 206) { pv_hangup(w); return -1; }
    w->net_blk = blk;
    w->net_end = end;
    return 0;
}

/* Index of the block in w->blk, or -1. */
static int pv_block(PvW *w, int64_t idx) {
    for (int i = 0; i < PV_BLKS; i++)
        if (w->blk[i].data && w->blk[i].idx == idx) { w->blk[i].use = ++w->blk_clock; return i; }
    if (w->fd < 0 || idx < w->net_blk || idx >= w->net_end) {
        if (pv_ask(w, idx) != 0) return -1;
    }
    while (w->net_blk <= idx) {
        int b = 0;
        for (int i = 1; i < PV_BLKS; i++) if (w->blk[i].use < w->blk[b].use) b = i;
        if (!w->blk[b].data && !(w->blk[b].data = (uint8_t *)malloc(PV_BLK))) return -1;
        int64_t left = g_pv.size - w->net_blk * PV_BLK;
        int want = left > PV_BLK ? PV_BLK : (int)left, got = 0;
        w->blk[b].idx = -1;
        w->blk[b].use = 0;
        if (w->budget < want) { w->broke = 1; pv_hangup(w); return -1; }
        while (got < want) {
            int k = pv_recv(w, w->blk[b].data + got, want - got);
            if (k <= 0) { pv_hangup(w); return -1; }
            got += k;
        }
        w->budget -= want;
        w->got += want;
        w->blk[b].idx = w->net_blk;
        w->blk[b].len = want;
        w->blk[b].use = ++w->blk_clock;
        if (w->net_blk++ == idx) return b;
    }
    return -1;
}

static int pv_read_cb(void *o, uint8_t *buf, int n) {
    PvW *w = (PvW *)o;
    if (w->pos >= g_pv.size) return AVERROR_EOF;
    int b = pv_stop(w) ? -1 : pv_block(w, w->pos / PV_BLK);
    if (b < 0) { w->failed = 1; return AVERROR(EIO); }
    int off = (int)(w->pos % PV_BLK), have = w->blk[b].len - off;
    if (have <= 0) return AVERROR_EOF;
    if (n > have) n = have;
    memcpy(buf, w->blk[b].data + off, (size_t)n);
    w->pos += n;
    return n;
}

static int64_t pv_seek_cb(void *o, int64_t at, int whence) {
    PvW *w = (PvW *)o;
    if (whence & AVSEEK_SIZE) return g_pv.size;
    whence &= 0xFFFF;
    if (whence == SEEK_CUR) at += w->pos;
    else if (whence == SEEK_END) at += g_pv.size;
    if (at < 0 || at > g_pv.size) return -1;
    return w->pos = at;
}

static int pv_interrupt(void *o) { return pv_stop((PvW *)o); }

static void pv_close_file(PvW *w) {
    if (w->dec) avcodec_free_context(&w->dec);
    if (w->fmt) avformat_close_input(&w->fmt);
    if (w->io) { av_freep(&w->io->buffer); avio_context_free(&w->io); }
    pv_hangup(w);
    w->ready = 0;
}

static int pv_open_file(PvW *w) {
    const int cap = 64 * 1024;
    uint8_t *buf = (uint8_t *)av_malloc((size_t)cap);
    if (!buf) return -1;
    w->pos = 0;
    w->io = avio_alloc_context(buf, cap, 0, w, pv_read_cb, NULL, pv_seek_cb);
    if (!w->io) { av_free(buf); return -1; }
    w->fmt = avformat_alloc_context();
    if (!w->fmt) return -1;
    w->fmt->pb = w->io;
    w->fmt->flags |= AVFMT_FLAG_CUSTOM_IO;
    w->fmt->interrupt_callback.callback = pv_interrupt;
    w->fmt->interrupt_callback.opaque = w;
    if (avformat_open_input(&w->fmt, NULL, NULL, NULL) < 0) return -1; /* it freed fmt */
    if (g_pv.vidx < 0 || g_pv.vidx >= (int)w->fmt->nb_streams ||
        w->fmt->streams[g_pv.vidx]->codecpar->codec_type != AVMEDIA_TYPE_VIDEO) return -1;
    for (int i = 0; i < (int)w->fmt->nb_streams; i++)
        if (i != g_pv.vidx) w->fmt->streams[i]->discard = AVDISCARD_ALL;
    return 0;
}

static int pv_open_decoder(PvW *w) {
    AVCodecParameters *par = w->fmt->streams[g_pv.vidx]->codecpar;
    const AVCodec *c = avcodec_find_decoder(par->codec_id);
    if (!c || !(w->dec = avcodec_alloc_context3(c))) return -1;
    if (avcodec_parameters_to_context(w->dec, par) < 0) return -1;
    w->dec->thread_count = 4;
    w->dec->thread_type = FF_THREAD_SLICE; /* one picture at a time: frame threads would only wait */
    w->dec->skip_loop_filter = AVDISCARD_ALL;
    w->dec->flags |= AV_CODEC_FLAG_OUTPUT_CORRUPT;
    w->dec->flags2 |= AV_CODEC_FLAG2_FAST;
    return avcodec_open2(w->dec, c, NULL);
}

/* ---- Colours ---- */
static float pv_pq(float e) { /* to nits */
    if (e <= 0.0f) return 0.0f;
    float p = powf(e > 1.0f ? 1.0f : e, 1.0f / 78.84375f);
    float a = p - 0.8359375f;
    return a <= 0.0f ? 0.0f : 10000.0f * powf(a / (18.8515625f - 18.6875f * p), 1.0f / 0.1593017578125f);
}

static float pv_hlg(float e) { /* to nits on a screen of 1000 */
    if (e < 0.0f) e = 0.0f;
    float s = e <= 0.5f ? e * e / 3.0f : (expf((e - 0.55991073f) / 0.17883277f) + 0.28466892f) / 12.0f;
    return 1000.0f * powf(s, 1.2f);
}

/* One sample, 0 to 1 of its bits. */
static inline float pv_at(const AVFrame *f, const AVComponentDescriptor *c, int x, int y) {
    const uint8_t *p = f->data[c->plane] + (ptrdiff_t)y * f->linesize[c->plane] + (ptrdiff_t)x * c->step + c->offset;
    unsigned v = c->depth > 8 ? (unsigned)(p[0] | p[1] << 8) : p[0];
    return (float)((v >> c->shift) & ((1u << c->depth) - 1u));
}

/* Average of a few points spread over the box. */
static float pv_box(const AVFrame *f, const AVComponentDescriptor *c, int pw, int ph,
                    float x0, float y0, float x1, float y1, int pts) {
    float s = 0.0f;
    for (int j = 0; j < pts; j++) {
        int y = (int)(y0 + (y1 - y0) * ((float)j + 0.5f) / (float)pts);
        if (y >= ph) y = ph - 1;
        for (int i = 0; i < pts; i++) {
            int x = (int)(x0 + (x1 - x0) * ((float)i + 0.5f) / (float)pts);
            if (x >= pw) x = pw - 1;
            s += pv_at(f, c, x, y);
        }
    }
    return s / (float)(pts * pts);
}

/* The decoded picture, small and in ordinary colours. */
static uint32_t *pv_shrink(PvW *w_, const AVFrame *f, AVRational sar, int *ow, int *oh) {
    const AVPixFmtDescriptor *d = av_pix_fmt_desc_get((enum AVPixelFormat)f->format);
    if (!d || d->nb_components < 1 || (d->flags & (AV_PIX_FMT_FLAG_RGB | AV_PIX_FMT_FLAG_HWACCEL | AV_PIX_FMT_FLAG_BE | AV_PIX_FMT_FLAG_BITSTREAM | AV_PIX_FMT_FLAG_PAL))) return NULL;
    if (f->width < 16 || f->height < 16) return NULL;
    float shape = (float)f->width / (float)f->height;
    if (sar.num > 0 && sar.den > 0) shape *= (float)sar.num / (float)sar.den;
    if (!(shape > 0.2f && shape < 5.0f)) shape = 16.0f / 9.0f;
    int w = PV_W, h = (int)((float)PV_W / shape + 0.5f);
    if (h > PV_H) { h = PV_H; w = (int)((float)PV_H * shape + 0.5f); }
    uint32_t *out = (uint32_t *)malloc((size_t)w * (size_t)h * 4);
    if (!out) return NULL;

    int trc = f->color_trc == AVCOL_TRC_SMPTE2084 || f->color_trc == AVCOL_TRC_ARIB_STD_B67 ? (int)f->color_trc : g_pv.trc;
    if (g_pv.dv5) trc = AVCOL_TRC_SMPTE2084;
    int hdr = trc == AVCOL_TRC_SMPTE2084 || trc == AVCOL_TRC_ARIB_STD_B67;
    int full = g_pv.dv5 || f->color_range == AVCOL_RANGE_JPEG;
    int wide = hdr || f->colorspace == AVCOL_SPC_BT2020_NCL || f->colorspace == AVCOL_SPC_BT2020_CL;
    int old = !wide && (f->colorspace == AVCOL_SPC_SMPTE170M || f->colorspace == AVCOL_SPC_BT470BG ||
                        (f->colorspace == AVCOL_SPC_UNSPECIFIED && f->height < 720));
    float kr = wide ? 0.2627f : old ? 0.299f : 0.2126f, kb = wide ? 0.0593f : old ? 0.114f : 0.0722f, kg = 1.0f - kr - kb;
    float unit = (float)(1 << (d->comp[0].depth - 8)), top = (float)((1 << d->comp[0].depth) - 1);
    int grey = d->nb_components < 3;
    int cw = grey ? 0 : AV_CEIL_RSHIFT(f->width, d->log2_chroma_w), ch = grey ? 0 : AV_CEIL_RSHIFT(f->height, d->log2_chroma_h);
    float *light = w_->light;
    for (int i = 0; hdr && i <= 1024; i++)
        light[i] = trc == AVCOL_TRC_SMPTE2084 ? pv_pq((float)i / 1024.0f) : pv_hlg((float)i / 1024.0f);

    for (int y = 0; y < h; y++) {
        float v0 = (float)y / (float)h, v1 = (float)(y + 1) / (float)h;
        for (int x = 0; x < w; x++) {
            float u0 = (float)x / (float)w, u1 = (float)(x + 1) / (float)w;
            float Y = pv_box(f, &d->comp[0], f->width, f->height, u0 * (float)f->width, v0 * (float)f->height, u1 * (float)f->width, v1 * (float)f->height, 4);
            float U = 0.0f, V = 0.0f;
            if (!grey) {
                U = pv_box(f, &d->comp[1], cw, ch, u0 * (float)cw, v0 * (float)ch, u1 * (float)cw, v1 * (float)ch, 2) - 128.0f * unit;
                V = pv_box(f, &d->comp[2], cw, ch, u0 * (float)cw, v0 * (float)ch, u1 * (float)cw, v1 * (float)ch, 2) - 128.0f * unit;
            }
            if (full) { Y /= top; U /= top; V /= top; }
            else { Y = (Y - 16.0f * unit) / (219.0f * unit); U /= 224.0f * unit; V /= 224.0f * unit; }
            float c[3];
            if (g_pv.dv5) { /* Dolby's own colours, without the fine tuning that comes with every picture */
                c[0] = Y + 0.0976f * U + 0.2052f * V;
                c[1] = Y - 0.1139f * U + 0.1332f * V;
                c[2] = Y + 0.0326f * U - 0.6769f * V;
            } else {
                c[0] = Y + 2.0f * (1.0f - kr) * V;
                c[2] = Y + 2.0f * (1.0f - kb) * U;
                c[1] = (Y - kr * c[0] - kb * c[2]) / kg;
            }
            if (hdr) {
                for (int i = 0; i < 3; i++) {
                    float e = c[i] < 0.0f ? 0.0f : c[i] > 1.0f ? 1.0f : c[i];
                    c[i] = light[(int)(e * 1024.0f + 0.5f)];
                }
                if (g_pv.dv5) {
                    float l = c[0], m = c[1], s = c[2];
                    c[0] =  3.06441879f * l - 2.16597676f * m + 0.10155818f * s;
                    c[1] = -0.65612108f * l + 1.78554118f * m - 0.12943749f * s;
                    c[2] =  0.01736321f * l - 0.04725154f * m + 1.03004253f * s;
                }
                /* 200 nits is about the white of ordinary video; brighter parts roll off up to 1000. */
                float r = c[0] / 200.0f, g = c[1] / 200.0f, b = c[2] / 200.0f;
                float R =  1.6605f * r - 0.5876f * g - 0.0728f * b;
                float G = -0.1246f * r + 1.1329f * g - 0.0083f * b;
                float B = -0.0182f * r - 0.1006f * g + 1.1187f * b;
                float m = R > G ? R : G;
                if (B > m) m = B;
                float k = m > 0.0f ? (1.0f + m / 25.0f) / (1.0f + m) * 1.25f : 1.0f;
                c[0] = R * k; c[1] = G * k; c[2] = B * k;
                for (int i = 0; i < 3; i++) c[i] = c[i] <= 0.0f ? 0.0f : c[i] >= 1.0f ? 1.0f : powf(c[i], 1.0f / 2.2f);
            }
            uint32_t p = 0xFF;
            for (int i = 0; i < 3; i++) {
                float e = c[i] * 255.0f + 0.5f;
                p = p << 8 | (uint32_t)(e <= 0.0f ? 0.0f : e >= 255.0f ? 255.0f : e);
            }
            out[y * w + x] = p;
        }
    }
    *ow = w;
    *oh = h;
    return out;
}

/* ---- One picture ---- */
/* The best picture for this place among those that are right for it. `mtx` held. */
static PvPic *pv_find(int64_t ms) {
    PvPic *best = NULL;
    for (int i = 0; i < g_pv.pics; i++) {
        PvPic *p = &g_pv.pic[i];
        if (ms >= p->from && ms < p->to && (!best || p->from > best->from)) best = p;
    }
    return best;
}

/* The nearest one, if there is any so close. `mtx` held. */
static PvPic *pv_near(int64_t ms, int64_t most) {
    PvPic *best = NULL;
    for (int i = 0; i < g_pv.pics; i++) {
        int64_t d = pv_gap(ms, g_pv.pic[i].from);
        if (d <= most) { most = d; best = &g_pv.pic[i]; }
    }
    return best;
}

static void pv_drop(int i) {
    g_pv.bytes -= g_pv.pic[i].len;
    free(g_pv.pic[i].jpg);
    g_pv.pic[i] = g_pv.pic[--g_pv.pics];
}

/* Takes `jpg`. `mtx` held. */
static void pv_keep(int64_t from, int64_t to, uint8_t *jpg, int len) {
    while (g_pv.pics > 0 && (g_pv.pics >= PV_KEEP || g_pv.bytes + len > PV_BYTES)) {
        int old = 0;
        for (int i = 1; i < g_pv.pics; i++) if (g_pv.pic[i].use < g_pv.pic[old].use) old = i;
        pv_drop(old);
    }
    g_pv.pic[g_pv.pics++] = (PvPic){ .from = from, .to = to, .id = ++g_pv.next_id, .len = len, .use = ++g_pv.clock, .jpg = jpg };
    g_pv.bytes += len;
}

typedef struct { uint8_t *p; int len, cap; } PvBuf;

static void pv_put(void *o, void *data, int n) {
    PvBuf *b = (PvBuf *)o;
    if (b->len < 0 || n <= 0) return;
    if (b->len + n > b->cap) {
        int cap = (b->len + n) * 2 + 16384;
        uint8_t *p = (uint8_t *)realloc(b->p, (size_t)cap);
        if (!p) { free(b->p); b->p = NULL; b->len = -1; return; }
        b->p = p;
        b->cap = cap;
    }
    memcpy(b->p + b->len, data, (size_t)n);
    b->len += n;
}

/* Turns the pixels into a JPEG; they are used up. */
static int pv_pack(uint32_t *px, int w, int h, PvBuf *out) {
    uint8_t *b = (uint8_t *)px;
    for (int i = 0; i < w * h; i++) {
        uint32_t v = px[i];
        b[i * 3] = (uint8_t)(v >> 16);
        b[i * 3 + 1] = (uint8_t)(v >> 8);
        b[i * 3 + 2] = (uint8_t)v;
    }
    memset(out, 0, sizeof(*out));
    int ok = stbi_write_jpg_to_func(pv_put, out, w, h, 3, b, 82);
    if (ok && out->len > 0) return 0;
    free(out->p);
    return -1;
}

/* ---- Kept for the next time ---- */
typedef struct { int64_t from, to; int32_t len; uint32_t sum; } PvRec;

static uint32_t pv_sum(const uint8_t *p, int n) {
    uint32_t h = 2166136261u;
    for (int i = 0; i < n; i++) h = (h ^ p[i]) * 16777619u;
    return h;
}

/* Reads what is there for this film, and removes the films not seen for the longest time. */
static void pv_store_open(void) {
    char name[256], old[320] = "";
    mkdir(PV_DIR, 0777);
    /* The size of the file to the byte is as good as a name, and links change all the time. */
    snprintf(name, sizeof(name), "%s/%llx-%d-%d.pv1", PV_DIR, (unsigned long long)g_pv.size, g_pv.vidx, g_pv.trc);
    utime(name, NULL); /* the newest now, so it is not the one to go */
    for (int round = 0; round < 40; round++) {
        DIR *d = opendir(PV_DIR);
        struct dirent *e;
        struct stat st;
        int n = 0;
        time_t first = 0;
        while (d && (e = readdir(d)) != NULL) {
            char p[320];
            size_t l = strlen(e->d_name);
            if (l < 4 || l > 60 || strcmp(e->d_name + l - 4, ".pv1") != 0) continue;
            snprintf(p, sizeof(p), "%s/%s", PV_DIR, e->d_name);
            if (stat(p, &st) != 0) continue;
            if (n++ == 0 || st.st_mtime < first) { first = st.st_mtime; snprintf(old, sizeof(old), "%s", p); }
        }
        if (d) closedir(d);
        if (n < PV_FILMS || unlink(old) != 0) break;
    }
    FILE *f = fopen(name, "r+b");
    long good = 0;
    if (f) {
        PvRec r;
        while (!g_pv.quit && fread(&r, sizeof(r), 1, f) == 1 && r.len > 0 && r.len < 400000) {
            uint8_t *p = (uint8_t *)malloc((size_t)r.len);
            if (!p) break;
            if (fread(p, (size_t)r.len, 1, f) != 1 || pv_sum(p, r.len) != r.sum) { free(p); break; }
            good = ftell(f);
            pthread_mutex_lock(&g_pv.mtx);
            pv_keep(r.from, r.to, p, r.len);
            pthread_mutex_unlock(&g_pv.mtx);
        }
        fseek(f, good, SEEK_SET); /* a half written one is written over */
    } else {
        f = fopen(name, "wb");
    }
    g_pv.store = f;
    char b[120];
    snprintf(b, sizeof(b), "[preview] %d pictures from the last time", g_pv.pics);
    if (g_pv.pics > 0) elog(b);
}

/* Only worker 0 writes here, so nobody else has to wait for the disk. */
static void pv_store_add(int64_t from, int64_t to, const uint8_t *jpg, int len) {
    PvRec r = { from, to, len, pv_sum(jpg, len) };
    if (!g_pv.store || ftell(g_pv.store) > PV_BYTES) return;
    if (fwrite(&r, sizeof(r), 1, g_pv.store) != 1 || fwrite(jpg, (size_t)len, 1, g_pv.store) != 1 || fflush(g_pv.store) != 0) {
        fclose(g_pv.store);
        g_pv.store = NULL;
    }
}

static AVFrame *pv_decode(PvW *w, AVPacket *pkt) {
    AVFrame *f = av_frame_alloc();
    if (!f) return NULL;
    int ok = 0;
    if (avcodec_send_packet(w->dec, pkt) >= 0) {
        ok = avcodec_receive_frame(w->dec, f) >= 0;
        if (!ok && avcodec_send_packet(w->dec, NULL) >= 0) ok = avcodec_receive_frame(w->dec, f) >= 0;
    }
    avcodec_flush_buffers(w->dec);
    if (!ok) av_frame_free(&f);
    return f;
}

static void pv_times_free(void) {
    for (int i = 0; i < g_pv.subs; i++) free(g_pv.sub[i].ms);
    g_pv.subs = 0;
}

/* The index of the file says when each subtitle comes, pictures and texts alike. Nothing else is read. */
static void pv_times(PvW *w) {
    AVRational ms_tb = {1, 1000};
    int all = 0;
    pthread_mutex_lock(&g_pv.mtx);
    pv_times_free();
    for (unsigned i = 0; i < w->fmt->nb_streams && g_pv.subs < PV_SUBS; i++) {
        AVStream *st = w->fmt->streams[i];
        if (st->codecpar->codec_type != AVMEDIA_TYPE_SUBTITLE) continue;
        int n = avformat_index_get_entries_count(st), k = 0;
        if (n > 40000) n = 40000;
        int64_t *ms = n > 0 ? (int64_t *)malloc((size_t)n * sizeof(int64_t)) : NULL;
        if (!ms) continue;
        for (int j = 0; j < n; j++) {
            const AVIndexEntry *e = avformat_index_get_entry(st, j);
            if (e && e->timestamp != AV_NOPTS_VALUE) ms[k++] = av_rescale_q(e->timestamp, st->time_base, ms_tb);
        }
        g_pv.sub[g_pv.subs].stream = (int)i;
        g_pv.sub[g_pv.subs].n = k;
        g_pv.sub[g_pv.subs++].ms = ms;
        all += k;
    }
    pthread_mutex_unlock(&g_pv.mtx);
    char b[96];
    snprintf(b, sizeof(b), "[preview] times of %d subtitle tracks: %d", g_pv.subs, all);
    elog(b);
}

/* 0 done, -1 failed, 1 not wanted any more, -2 this file will never work. */
static int pv_make(PvW *w, int64_t ms) {
    int64_t t0 = now_us(), got0 = w->got;
    w->later = w->failed = 0;
    w->budget = PV_BUDGET;
    w->broke = 0;
    w->job_us = t0;
    w->job_target = ms;
    if (!w->fmt && pv_open_file(w) != 0) {
        int stop = pv_stop(w);
        pv_close_file(w);
        return stop ? 1 : -1;
    }
    if (w->fmt->duration > 0) g_pv.dur = w->fmt->duration / 1000;
    if (w->job == PV_TIMES && w->ready) { pv_times(w); return 0; }
    if (w->job != PV_WARM && w->job != PV_TIMES && !w->dec && pv_open_decoder(w) < 0) return -2;
    int64_t t_open = now_us();

    AVStream *st = w->fmt->streams[g_pv.vidx];
    AVRational ms_tb = {1, 1000};
    int64_t ts = av_rescale_q(ms, ms_tb, st->time_base);
    w->io->eof_reached = 0; /* a read that was given up counts as the end otherwise */
    w->io->error = 0;
    int rc = av_seek_frame(w->fmt, g_pv.vidx, ts, AVSEEK_FLAG_BACKWARD);
    if (pv_stop(w)) return 1;
    /* Without a list of places every jump would read the file up to there. When it is only the
     * line that failed, the file is opened again: FFmpeg asks for the list just once. */
    if (avformat_index_get_entries_count(st) < 3) {
        int line = w->later || w->failed || w->io->error;
        if (!line || w->broke) return -2;
        pv_close_file(w);
        return -1;
    }
    if (rc < 0) return -1;
    w->ready = 1;
    g_pv.open = 1;
    if (w->job == PV_TIMES) pv_times(w);
    if (w->job == PV_WARM || w->job == PV_TIMES) return 0;

    AVPacket *pkt = av_packet_alloc();
    if (!pkt) return -1;
    rc = -1;
    for (int i = 0; i < 2000 && !pv_stop(w) && av_read_frame(w->fmt, pkt) >= 0; i++) {
        if (pkt->stream_index == g_pv.vidx && (pkt->flags & AV_PKT_FLAG_KEY)) { rc = 0; break; }
        av_packet_unref(pkt);
    }
    if (rc != 0) { av_packet_free(&pkt); return pv_stop(w) ? 1 : -1; }
    int64_t t_data = now_us();

    int64_t at = pkt->pts != AV_NOPTS_VALUE ? pkt->pts : pkt->dts != AV_NOPTS_VALUE ? pkt->dts : ts;
    int64_t from = av_rescale_q(at, st->time_base, ms_tb), to = ms + 1;
    int n = avformat_index_get_entries_count(st), k = av_index_search_timestamp(st, ts, AVSEEK_FLAG_BACKWARD);
    while (k >= 0 && ++k < n) {
        const AVIndexEntry *e = avformat_index_get_entry(st, k);
        if (!e || !(e->flags & AVINDEX_KEYFRAME)) continue;
        int64_t next = av_rescale_q(e->timestamp, st->time_base, ms_tb);
        if (next > to) to = next;
        break;
    }
    if (from > ms) from = ms;

    AVFrame *f = pv_decode(w, pkt);
    av_packet_free(&pkt);
    if (!f) return -1;
    int64_t t_dec = now_us();
    int pw = 0, ph = 0, fw = f->width, fh = f->height;
    AVRational sar = f->sample_aspect_ratio.num > 0 ? f->sample_aspect_ratio : st->sample_aspect_ratio;
    uint32_t *px = pv_shrink(w, f, sar, &pw, &ph);
    av_frame_free(&f);
    if (!px) return -2;

    PvBuf jpg;
    int bad = pv_pack(px, pw, ph, &jpg);
    free(px);
    if (bad) return -1;
    if (w->n == 0) pv_store_add(from, to, jpg.p, jpg.len);
    uint8_t *tight = (uint8_t *)realloc(jpg.p, (size_t)jpg.len);
    pthread_mutex_lock(&g_pv.mtx);
    pv_keep(from, to, tight ? tight : jpg.p, jpg.len);
    pthread_mutex_unlock(&g_pv.mtx);
    if (w->job != PV_FILL && g_pv.said++ < 24) {
        char b[200];
        snprintf(b, sizeof(b), "[preview] %s%lld s: open %lld, data %lld (%lld KB), decode %lld (%dx%d), shrink %lld ms",
                 w->job == PV_AHEAD ? "ahead " : "", (long long)(ms / 1000), (long long)((t_open - t0) / 1000), (long long)((t_data - t_open) / 1000),
                 (long long)((w->got - got0) >> 10), (long long)((t_dec - t_data) / 1000), fw, fh, (long long)((now_us() - t_dec) / 1000));
        elog(b);
    }
    return 0;
}

/* ---- Who does what ---- */
/* Nobody needs to look there: it is known, being made or did not work. `mtx` held. */
static int pv_have(const PvW *me, int64_t ms, int64_t close) {
    if (pv_near(ms, close) || pv_find(ms)) return 1;
    for (int i = 0; i < 32; i++) if (g_pv.holes > i && pv_gap(g_pv.hole[i], ms) <= close) return 1;
    for (int i = 0; i < PV_WORKERS; i++) {
        const PvW *o = &g_pv.w[i];
        if (o != me && (o->job == PV_EXACT || o->job == PV_AHEAD) && pv_gap(o->job_target, ms) <= close) return 1;
    }
    return 0;
}

/* The next place to collect: the whole film roughly first, starting where it is now, then finer. */
static int64_t pv_fill_next(PvW *w) {
    static const int64_t steps[] = {60000, 30000, 10000};
    /* Usenet comes in big pieces, so every 10 s would load a good part of the film twice. */
    int passes = g_pv.port == 8788 ? 2 : 3;
    while (g_pv.pass < passes) {
        int64_t step = steps[g_pv.pass], n = g_pv.dur / step;
        if (g_pv.fill_from < 0) g_pv.fill_from = pv_film_ms();
        while (g_pv.fill_i < n) {
            int64_t ms = (g_pv.fill_from / step + g_pv.fill_i++) % n * step;
            if (!pv_have(w, ms, step * 2 / 5)) return ms;
        }
        g_pv.pass++;
        g_pv.fill_i = 0;
        g_pv.fill_from = -1;
        char b[160];
        snprintf(b, sizeof(b), "[preview] ahead: every %lld s done, %d pictures, %lld KB, %lld MB loaded",
                 (long long)(step / 1000), g_pv.pics, (long long)(g_pv.bytes >> 10), (long long)(g_pv.fill_got >> 20));
        elog(b);
    }
    g_pv.fill = 0;
    return -1;
}

/* `mtx` held. */
static int pv_next(PvW *w, int64_t *ms) {
    int64_t target = g_pv.target, now = now_us();
    if (w->n == 0 && g_pv.times == 1 && now >= w->next_us) return PV_TIMES;
    if (g_pv.off || (w->n > 0 && !g_pv.open)) return PV_NONE;
    if (target < 0) {
        if (!g_pv.fill || now < w->next_us || !pv_film_fine()) return PV_NONE;
        if (w->n > 0) return w->ready ? PV_NONE : PV_WARM;
        if (!w->ready) return PV_WARM;
        if (g_pv.dur <= 0) return PV_NONE;
        *ms = pv_fill_next(w);
        return *ms < 0 ? PV_NONE : PV_FILL;
    }
    int moving = now - g_pv.moved_us < 250000;
    if (w->n == 0 && !pv_find(target) && !(moving && pv_near(target, PV_CLOSE))) {
        *ms = target;
        return PV_EXACT;
    }
    if (!g_pv.open || g_pv.step == 0) return PV_NONE;
    /* While moving, the places next to the bar would come too late. */
    static const int fast[] = {3, 4, 6, 8, 10, 12, 14, 2}, still[] = {1, -1, 2, -2, 3, -3, 4, 5};
    for (int i = 0; i < 8; i++) {
        int64_t at = target + g_pv.step * (moving ? fast[i] : still[i]);
        if (at < 0 || (g_pv.dur > 0 && at > g_pv.dur - 3000) || pv_have(w, at, PV_CLOSE - 500)) continue;
        *ms = at;
        return PV_AHEAD;
    }
    return PV_NONE;
}

static void *pv_thread(void *arg) {
    PvW *w = (PvW *)arg;
    if (w->n == 0) pv_store_open();
    pthread_mutex_lock(&g_pv.mtx);
    while (!g_pv.quit) {
        int64_t ms = 0;
        int job = pv_next(w, &ms);
        if (job == PV_NONE) {
            int resting = g_pv.target < 0 && (w->n > 0 || !g_pv.fill);
            if (resting && (w->dec || w->fd >= 0)) { /* a 4K decoder holds a lot of memory */
                pthread_mutex_unlock(&g_pv.mtx);
                avcodec_free_context(&w->dec);
                pv_hangup(w);
                pthread_mutex_lock(&g_pv.mtx);
                continue;
            }
            struct timespec until;
            clock_gettime(CLOCK_REALTIME, &until);
            until.tv_nsec += g_pv.target >= 0 ? 40000000L : 200000000L;
            if (until.tv_nsec >= 1000000000L) { until.tv_nsec -= 1000000000L; until.tv_sec++; }
            pthread_cond_timedwait(&g_pv.cv, &g_pv.mtx, &until);
            continue;
        }
        w->job = job;
        w->job_target = ms;
        pthread_mutex_unlock(&g_pv.mtx);
        int64_t t0 = now_us(), got0 = w->got;
        int rc = pv_make(w, ms);
        int64_t now = now_us();
        if (rc != 0) pv_hangup(w);
        if (rc == -1 && w->broke) rc = -2;
        pthread_mutex_lock(&g_pv.mtx);
        if (rc == -1 && !w->later && (job == PV_FILL || job == PV_AHEAD)) g_pv.hole[g_pv.holes++ % 32] = ms;
        if (job == PV_TIMES) {
            w->next_us = now + (rc == 0 ? 0 : 1500000);
            if (rc == 0) g_pv.times = 2;
            else if (rc == -2 || ++g_pv.tries >= (w->later ? 20 : 3)) g_pv.times = -1;
        } else if (job == PV_FILL || job == PV_WARM) {
            g_pv.fill_got += w->got - got0;
            /* Never more than half of the time, and never in the way of the film. */
            int64_t rest = now - t0;
            w->next_us = now + (w->later ? 2000000 : rest < 250000 ? 250000 : rest);
            if (rc == 0) g_pv.fill_fails = 0;
            else if (rc == -2) { g_pv.off = 1; elog("[preview] not possible with this file"); }
            else if (rc == -1 && !w->later && ++g_pv.fill_fails >= 2) {
                g_pv.fill = 0; /* a server that says no is not asked again */
                elog("[preview] ahead: stopped after two failures");
            }
            if (rc == 1 && job == PV_FILL && g_pv.fill_i > 0) g_pv.fill_i--;
            if (w->later && job == PV_FILL && g_pv.fill_i > 0) g_pv.fill_i--;
        } else if (rc == 0) {
            g_pv.fails = 0;
        } else if (rc == -2 || (rc == -1 && !w->later && ++g_pv.fails >= 3)) {
            g_pv.off = 1;
            elog(rc == -2 ? "[preview] not possible with this file" : "[preview] given up after three failures");
        } else if (rc == -1) {
            pthread_mutex_unlock(&g_pv.mtx);
            usleep(200000);
            pthread_mutex_lock(&g_pv.mtx);
        }
        w->job = PV_NONE;
    }
    pthread_mutex_unlock(&g_pv.mtx);
    pv_close_file(w);
    return NULL;
}

/* ---- For the player ---- */
static void pv_start(void) {
    if (g_pv.running) return;
    pthread_attr_t a;
    pthread_attr_init(&a);
    pthread_attr_setstacksize(&a, 2 * 1024 * 1024);
    for (int i = 0; i < g_pv.workers; i++) {
        g_pv.w[i].n = i;
        g_pv.w[i].fd = -1;
        g_pv.w[i].started = pthread_create(&g_pv.w[i].th, &a, pv_thread, &g_pv.w[i]) == 0;
    }
    pthread_attr_destroy(&a);
    g_pv.running = 1;
    if (!g_pv.w[0].started) { g_pv.off = 1; g_pv.times = -1; }
}

/* 1: pictures are collected while a film plays. 0: only while the bar moves. -1: none at all.
 * Counts from the next film on. */
void nuvio_preview_ahead(int how) { g_pv.ahead = how; }

/* A new film. `trc` and `dv5` say which colours it has. */
static void preview_film(const char *host, int port, const char *path, int64_t size, int vidx, int trc, int dv5) {
    snprintf(g_pv.host, sizeof(g_pv.host), "%s", host);
    snprintf(g_pv.path, sizeof(g_pv.path), "%s%speek=", path, strchr(path, '?') ? "&" : "?");
    g_pv.port = port;
    g_pv.size = size;
    g_pv.vidx = vidx;
    g_pv.trc = trc;
    g_pv.dv5 = dv5;
    g_pv.can = size > 0 && vidx >= 0;
    g_pv.times = g_pv.tries = 0;
    g_pv.off = !g_pv.can || g_pv.ahead < 0;
    g_pv.fails = g_pv.said = g_pv.open = 0;
    /* Someone else's server gets one request at a time. The Usenet helper has its own limit,
     * the connections the user set, and the film's pieces go first there. */
    g_pv.workers = strncmp(path, "/proxy", 6) == 0 ? 1 : PV_WORKERS;
    g_pv.dur = 0;
    g_pv.step = 0;
    g_pv.fill = g_pv.ahead > 0;
    g_pv.pass = g_pv.fill_fails = g_pv.holes = 0;
    g_pv.fill_i = g_pv.fill_got = 0;
    g_pv.fill_from = -1;
    if (g_pv.fill && !g_pv.off) pv_start();
}

static void preview_end(void) {
    if (g_pv.running) {
        pthread_mutex_lock(&g_pv.mtx);
        g_pv.quit = 1;
        pthread_cond_broadcast(&g_pv.cv);
        pthread_mutex_unlock(&g_pv.mtx);
        for (int i = 0; i < PV_WORKERS; i++) if (g_pv.w[i].started) pthread_join(g_pv.w[i].th, NULL);
        g_pv.running = 0;
    }
    if (g_pv.store) fclose(g_pv.store);
    g_pv.store = NULL;
    g_pv.quit = 0;
    g_pv.off = 1;
    g_pv.target = -1;
    g_pv.can = g_pv.times = 0;
    pv_times_free();
    while (g_pv.pics > 0) pv_drop(0);
    for (int i = 0; i < PV_WORKERS; i++) {
        for (int k = 0; k < PV_BLKS; k++) free(g_pv.w[i].blk[k].data);
        memset(&g_pv.w[i], 0, sizeof(g_pv.w[i]));
        g_pv.w[i].fd = -1;
    }
}

/* Look up when the subtitles inside the film are shown. Works with the pictures turned off too. */
void nuvio_subtimes_ask(void) {
    if (!g_pv.can) { g_pv.times = -1; return; }
    pthread_mutex_lock(&g_pv.mtx);
    if (g_pv.times <= 0) { g_pv.times = 1; g_pv.tries = 0; }
    pthread_cond_broadcast(&g_pv.cv);
    pthread_mutex_unlock(&g_pv.mtx);
    pv_start();
}

/* How many times there are for this track, and up to `cap` of them in ms. -1: not here yet, -2: there are none. */
int nuvio_subtimes(int stream, int64_t *ms, int cap) {
    if (g_pv.times == 0 || g_pv.times == 1) return -1;
    if (g_pv.times < 0) return -2;
    int n = 0;
    pthread_mutex_lock(&g_pv.mtx);
    for (int i = 0; i < g_pv.subs; i++) {
        if (g_pv.sub[i].stream != stream) continue;
        n = g_pv.sub[i].n;
        if (ms && cap > 0) memcpy(ms, g_pv.sub[i].ms, (size_t)(n < cap ? n : cap) * sizeof(int64_t));
    }
    pthread_mutex_unlock(&g_pv.mtx);
    return n;
}

/* The bar is at this place now. Cheap: may be called for every picture of the film. */
void nuvio_preview_want(int64_t ms) {
    if (g_pv.off || ms < 0) return;
    pv_start();
    pthread_mutex_lock(&g_pv.mtx);
    if (g_pv.target != ms) {
        if (g_pv.target >= 0) g_pv.step = ms - g_pv.target;
        g_pv.moved_us = now_us();
        g_pv.target = ms;
        pthread_cond_broadcast(&g_pv.cv);
    }
    pthread_mutex_unlock(&g_pv.mtx);
}

/* The same for the row of pictures: `step` is from one to the next, the way it moves. */
void nuvio_preview_row(int64_t ms, int64_t step) {
    if (g_pv.off || ms < 0) return;
    nuvio_preview_want(ms);
    g_pv.step = step;
}

/* The number of the best picture for this place, 0 when none is near, -1 when there are none for
 * this film. `off`: how far away it was taken, 0 for the right one. */
int nuvio_preview_find(int64_t ms, int64_t *off) {
    *off = 0;
    if (g_pv.off) return -1;
    pthread_mutex_lock(&g_pv.mtx);
    PvPic *p = pv_find(ms);
    if (!p && (p = pv_near(ms, PV_NEAR))) *off = pv_gap(ms, p->from);
    int id = p ? p->id : 0;
    if (p) p->use = ++g_pv.clock;
    pthread_mutex_unlock(&g_pv.mtx);
    return id;
}

/* The bar is not moved any more: the line belongs to the film again. */
void nuvio_preview_stop(void) {
    pthread_mutex_lock(&g_pv.mtx);
    g_pv.target = -1;
    g_pv.step = 0;
    pthread_cond_broadcast(&g_pv.cv);
    pthread_mutex_unlock(&g_pv.mtx);
}

/* The number of the picture for this place, 0 when it is not there yet, -1 when there are none
 * for this film. `exact` is 0 for one from nearby, shown until the right one is there. Copied into
 * `px` (room for 480x270) unless it is number `have`. */
int nuvio_preview_take(int64_t ms, int have, uint32_t *px, int *w, int *h, int *exact) {
    *exact = 0;
    if (g_pv.off) return -1;
    int id = 0;
    pthread_mutex_lock(&g_pv.mtx);
    PvPic *p = pv_find(ms);
    *exact = p != NULL;
    if (!p) p = pv_near(ms, PV_NEAR);
    if (p) {
        id = p->id;
        p->use = ++g_pv.clock;
        if (id != have) {
            uint32_t *got = NULL;
            int pw = 0, ph = 0;
            if (nuvio_image_decode(p->jpg, p->len, &pw, &ph, &got) == 0 && got && pw <= PV_W && ph <= PV_H) {
                memcpy(px, got, (size_t)pw * (size_t)ph * 4);
                *w = pw;
                *h = ph;
            } else {
                pv_drop((int)(p - g_pv.pic));
                id = 0;
            }
            if (got) nuvio_image_free(got);
        }
    }
    pthread_mutex_unlock(&g_pv.mtx);
    return id;
}
