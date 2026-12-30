/* Small pictures of the place on the bar, while it is moved.
 *
 * Kept apart from the player on purpose: an own connection, an own reader of the file and an
 * own decoder on the CPU. The film goes on in the console's video decoder and never waits for
 * this. When anything here fails there is just no picture.
 *
 * The connection asks with "peek=1": the helpers then leave the film's own downloads alone. */

#include <libavutil/pixdesc.h>
#include <math.h>

#define PV_W       480               /* widest picture */
#define PV_H       270
#define PV_KEEP    40                /* pictures kept, about 20 MB */
#define PV_BLK     (256 * 1024)
#define PV_BLKS    32                /* 8 MB */
#define PV_ASK     8                 /* blocks in one request */
#define PV_BUDGET  (64LL << 20)      /* bytes for one picture; a file without a list of places would be read whole */
#define PV_PATIENT 1500000LL         /* a slow picture is given up for a newer place after this */

typedef struct {
    int64_t   from, to;              /* right for these places, ms */
    int       w, h, id;
    uint64_t  use;
    uint32_t *px;
} PvPic;

static struct {
    pthread_mutex_t mtx;
    pthread_cond_t  cv;
    pthread_t       th;
    int             running, idle;
    volatile int    quit, cancel, off;
    volatile int64_t target;         /* ms, -1 = nothing wanted */
    /* The film, set before the thread starts. */
    char            host[128], path[8300];
    int             port, vidx, trc, dv5;
    int64_t         size;
    PvPic           pic[PV_KEEP];
    uint64_t        clock;
    int             next_id;
    /* Only the thread below here. */
    AVFormatContext *fmt;
    AVIOContext     *io;
    AVCodecContext  *dec;
    int64_t         pos, budget, job_us, job_target, got;
    int             ready, fails, said, broke;
    uint64_t        blk_clock;
    int             fd;
    int64_t         net_blk, net_end;
    struct { int64_t idx; int len; uint64_t use; uint8_t *data; } blk[PV_BLKS];
} g_pv = { .mtx = PTHREAD_MUTEX_INITIALIZER, .cv = PTHREAD_COND_INITIALIZER, .target = -1, .fd = -1 };

static int pv_stop(void) {
    if (g_pv.quit || g_pv.cancel) return 1;
    return g_pv.ready && g_pv.target != g_pv.job_target && now_us() - g_pv.job_us > PV_PATIENT;
}

static void pv_hangup(void) {
    if (g_pv.fd >= 0) close(g_pv.fd);
    g_pv.fd = -1;
}

/* Bytes, or 0 when it ended, failed or nobody wants it any more. */
static int pv_recv(uint8_t *buf, int n) {
    int64_t t0 = now_us();
    while (!pv_stop() && now_us() - t0 < 20000000LL) {
        struct pollfd p = { .fd = g_pv.fd, .events = POLLIN };
        int r = poll(&p, 1, 50);
        if (r < 0 && errno != EINTR) return 0;
        if (r <= 0) continue;
        ssize_t k = recv(g_pv.fd, buf, (size_t)n, 0);
        if (k < 0 && (errno == EINTR || errno == EAGAIN)) continue;
        return k > 0 ? (int)k : 0;
    }
    return 0;
}

static int pv_ask(int64_t blk) {
    pv_hangup();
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
    g_pv.fd = fd;
    int64_t end = blk + PV_ASK, last = end * PV_BLK - 1;
    if (last >= g_pv.size) last = g_pv.size - 1;
    char req[8704];
    int n = snprintf(req, sizeof(req), "GET %s HTTP/1.1\r\nHost: %s:%d\r\nRange: bytes=%lld-%lld\r\nConnection: close\r\n\r\n",
                     g_pv.path, g_pv.host, g_pv.port, (long long)(blk * PV_BLK), (long long)last);
    for (int at = 0; at < n;) {
        ssize_t k = send(fd, req + at, (size_t)(n - at), 0);
        if (k <= 0) { pv_hangup(); return -1; }
        at += (int)k;
    }
    char head[4096];
    int len = 0;
    while (len < (int)sizeof(head) - 1) {
        if (pv_recv((uint8_t *)head + len, 1) != 1) { pv_hangup(); return -1; }
        head[++len] = 0;
        if (len >= 4 && memcmp(head + len - 4, "\r\n\r\n", 4) == 0) break;
    }
    int status = 0;
    if (sscanf(head, "HTTP/%*s %d", &status) != 1 || status != 206) { pv_hangup(); return -1; }
    g_pv.net_blk = blk;
    g_pv.net_end = end;
    return 0;
}

/* Index of the block in g_pv.blk, or -1. */
static int pv_block(int64_t idx) {
    for (int i = 0; i < PV_BLKS; i++)
        if (g_pv.blk[i].data && g_pv.blk[i].idx == idx) { g_pv.blk[i].use = ++g_pv.blk_clock; return i; }
    if (g_pv.fd < 0 || idx < g_pv.net_blk || idx >= g_pv.net_end) {
        if (pv_ask(idx) != 0) return -1;
    }
    while (g_pv.net_blk <= idx) {
        int b = 0;
        for (int i = 1; i < PV_BLKS; i++) if (g_pv.blk[i].use < g_pv.blk[b].use) b = i;
        if (!g_pv.blk[b].data && !(g_pv.blk[b].data = (uint8_t *)malloc(PV_BLK))) return -1;
        int64_t left = g_pv.size - g_pv.net_blk * PV_BLK;
        int want = left > PV_BLK ? PV_BLK : (int)left, got = 0;
        g_pv.blk[b].idx = -1;
        g_pv.blk[b].use = 0;
        if (g_pv.budget < want) { g_pv.broke = 1; pv_hangup(); return -1; }
        while (got < want) {
            int k = pv_recv(g_pv.blk[b].data + got, want - got);
            if (k <= 0) { pv_hangup(); return -1; }
            got += k;
        }
        g_pv.budget -= want;
        g_pv.got += want;
        g_pv.blk[b].idx = g_pv.net_blk;
        g_pv.blk[b].len = want;
        g_pv.blk[b].use = ++g_pv.blk_clock;
        if (g_pv.net_blk++ == idx) return b;
    }
    return -1;
}

static int pv_read_cb(void *o, uint8_t *buf, int n) {
    (void)o;
    if (g_pv.pos >= g_pv.size) return AVERROR_EOF;
    int b = pv_stop() ? -1 : pv_block(g_pv.pos / PV_BLK);
    if (b < 0) return AVERROR(EIO);
    int off = (int)(g_pv.pos % PV_BLK), have = g_pv.blk[b].len - off;
    if (have <= 0) return AVERROR_EOF;
    if (n > have) n = have;
    memcpy(buf, g_pv.blk[b].data + off, (size_t)n);
    g_pv.pos += n;
    return n;
}

static int64_t pv_seek_cb(void *o, int64_t at, int whence) {
    (void)o;
    if (whence & AVSEEK_SIZE) return g_pv.size;
    whence &= 0xFFFF;
    if (whence == SEEK_CUR) at += g_pv.pos;
    else if (whence == SEEK_END) at += g_pv.size;
    if (at < 0 || at > g_pv.size) return -1;
    return g_pv.pos = at;
}

static int pv_interrupt(void *o) { (void)o; return pv_stop(); }

static void pv_close_file(void) {
    if (g_pv.dec) avcodec_free_context(&g_pv.dec);
    if (g_pv.fmt) avformat_close_input(&g_pv.fmt);
    if (g_pv.io) { av_freep(&g_pv.io->buffer); avio_context_free(&g_pv.io); }
    pv_hangup();
    g_pv.ready = 0;
}

static int pv_open_file(void) {
    const int cap = 64 * 1024;
    uint8_t *buf = (uint8_t *)av_malloc((size_t)cap);
    if (!buf) return -1;
    g_pv.pos = 0;
    g_pv.io = avio_alloc_context(buf, cap, 0, NULL, pv_read_cb, NULL, pv_seek_cb);
    if (!g_pv.io) { av_free(buf); return -1; }
    g_pv.fmt = avformat_alloc_context();
    if (!g_pv.fmt) return -1;
    g_pv.fmt->pb = g_pv.io;
    g_pv.fmt->flags |= AVFMT_FLAG_CUSTOM_IO;
    g_pv.fmt->interrupt_callback.callback = pv_interrupt;
    if (avformat_open_input(&g_pv.fmt, NULL, NULL, NULL) < 0) return -1; /* it freed fmt */
    if (g_pv.vidx < 0 || g_pv.vidx >= (int)g_pv.fmt->nb_streams ||
        g_pv.fmt->streams[g_pv.vidx]->codecpar->codec_type != AVMEDIA_TYPE_VIDEO) return -1;
    for (int i = 0; i < (int)g_pv.fmt->nb_streams; i++)
        if (i != g_pv.vidx) g_pv.fmt->streams[i]->discard = AVDISCARD_ALL;
    return 0;
}

static int pv_open_decoder(void) {
    AVCodecParameters *par = g_pv.fmt->streams[g_pv.vidx]->codecpar;
    const AVCodec *c = avcodec_find_decoder(par->codec_id);
    if (!c || !(g_pv.dec = avcodec_alloc_context3(c))) return -1;
    if (avcodec_parameters_to_context(g_pv.dec, par) < 0) return -1;
    g_pv.dec->thread_count = 4;
    g_pv.dec->thread_type = FF_THREAD_SLICE; /* one picture at a time: frame threads would only wait */
    g_pv.dec->skip_loop_filter = AVDISCARD_ALL;
    g_pv.dec->flags |= AV_CODEC_FLAG_OUTPUT_CORRUPT;
    g_pv.dec->flags2 |= AV_CODEC_FLAG2_FAST;
    return avcodec_open2(g_pv.dec, c, NULL);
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
static uint32_t *pv_shrink(const AVFrame *f, AVRational sar, int *ow, int *oh) {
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
    static float light[1025]; /* only this thread */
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
/* The picture for this place, or NULL. `mtx` held. */
static PvPic *pv_find(int64_t ms) {
    for (int i = 0; i < PV_KEEP; i++)
        if (g_pv.pic[i].px && ms >= g_pv.pic[i].from && ms < g_pv.pic[i].to) return &g_pv.pic[i];
    return NULL;
}

static AVFrame *pv_decode(AVPacket *pkt) {
    AVFrame *f = av_frame_alloc();
    if (!f) return NULL;
    int ok = 0;
    if (avcodec_send_packet(g_pv.dec, pkt) >= 0) {
        ok = avcodec_receive_frame(g_pv.dec, f) >= 0;
        if (!ok && avcodec_send_packet(g_pv.dec, NULL) >= 0) ok = avcodec_receive_frame(g_pv.dec, f) >= 0;
    }
    avcodec_flush_buffers(g_pv.dec);
    if (!ok) av_frame_free(&f);
    return f;
}

/* 0 done, -1 failed, 1 not wanted any more, -2 this file will never work. */
static int pv_make(int64_t ms) {
    int64_t t0 = now_us(), got0 = g_pv.got;
    g_pv.budget = PV_BUDGET;
    g_pv.broke = 0;
    g_pv.job_us = t0;
    g_pv.job_target = ms;
    if (!g_pv.fmt && pv_open_file() != 0) {
        int stop = pv_stop();
        pv_close_file();
        return stop ? 1 : -1;
    }
    if (!g_pv.dec && pv_open_decoder() < 0) return -2;
    int64_t t_open = now_us();

    AVStream *st = g_pv.fmt->streams[g_pv.vidx];
    AVRational ms_tb = {1, 1000};
    int64_t ts = av_rescale_q(ms, ms_tb, st->time_base);
    g_pv.io->eof_reached = 0; /* a read that was given up counts as the end otherwise */
    g_pv.io->error = 0;
    int rc = av_seek_frame(g_pv.fmt, g_pv.vidx, ts, AVSEEK_FLAG_BACKWARD);
    if (pv_stop()) return 1;
    /* Without a list of places every jump would read the file up to there. */
    if (avformat_index_get_entries_count(st) < 3) return rc < 0 && g_pv.io->error ? -1 : -2;
    if (rc < 0) return -1;
    g_pv.ready = 1;

    AVPacket *pkt = av_packet_alloc();
    if (!pkt) return -1;
    rc = -1;
    for (int i = 0; i < 2000 && !pv_stop() && av_read_frame(g_pv.fmt, pkt) >= 0; i++) {
        if (pkt->stream_index == g_pv.vidx && (pkt->flags & AV_PKT_FLAG_KEY)) { rc = 0; break; }
        av_packet_unref(pkt);
    }
    if (rc != 0) { av_packet_free(&pkt); return pv_stop() ? 1 : -1; }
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

    AVFrame *f = pv_decode(pkt);
    av_packet_free(&pkt);
    if (!f) return -1;
    int64_t t_dec = now_us();
    int w = 0, h = 0, fw = f->width, fh = f->height;
    AVRational sar = f->sample_aspect_ratio.num > 0 ? f->sample_aspect_ratio : st->sample_aspect_ratio;
    uint32_t *px = pv_shrink(f, sar, &w, &h);
    av_frame_free(&f);
    if (!px) return -2;

    pthread_mutex_lock(&g_pv.mtx);
    PvPic *p = &g_pv.pic[0];
    for (int i = 1; i < PV_KEEP; i++) if (g_pv.pic[i].use < p->use) p = &g_pv.pic[i];
    free(p->px);
    *p = (PvPic){ .from = from, .to = to, .w = w, .h = h, .id = ++g_pv.next_id, .use = ++g_pv.clock, .px = px };
    pthread_mutex_unlock(&g_pv.mtx);
    if (g_pv.said++ < 12) {
        char b[200];
        snprintf(b, sizeof(b), "[preview] %lld s: open %lld, data %lld (%lld KB), decode %lld (%dx%d), shrink %lld ms",
                 (long long)(ms / 1000), (long long)((t_open - t0) / 1000), (long long)((t_data - t_open) / 1000),
                 (long long)((g_pv.got - got0) >> 10), (long long)((t_dec - t_data) / 1000), fw, fh, (long long)((now_us() - t_dec) / 1000));
        elog(b);
    }
    return 0;
}

static void *pv_thread(void *arg) {
    (void)arg;
    pthread_mutex_lock(&g_pv.mtx);
    while (!g_pv.quit) {
        int64_t ms = g_pv.target;
        if (ms < 0 || g_pv.off || pv_find(ms)) {
            if (ms < 0 && g_pv.dec) { /* moving is over: a 4K decoder holds a lot of memory */
                pthread_mutex_unlock(&g_pv.mtx);
                avcodec_free_context(&g_pv.dec);
                pv_hangup();
                pthread_mutex_lock(&g_pv.mtx);
                continue;
            }
            pthread_cond_wait(&g_pv.cv, &g_pv.mtx);
            continue;
        }
        g_pv.cancel = 0;
        pthread_mutex_unlock(&g_pv.mtx);
        int rc = pv_make(ms);
        if (rc != 0) pv_hangup();
        if (rc == -1 && g_pv.broke) rc = -2;
        if (rc == 0) g_pv.fails = 0;
        else if (rc == -2 || (rc == -1 && ++g_pv.fails >= 3)) {
            g_pv.off = 1;
            elog(rc == -2 ? "[preview] not possible with this file" : "[preview] given up after three failures");
        } else if (rc == -1) usleep(200000);
        pthread_mutex_lock(&g_pv.mtx);
    }
    pthread_mutex_unlock(&g_pv.mtx);
    pv_close_file();
    return NULL;
}

/* ---- For the player ---- */
/* A new film. `trc` and `dv5` say which colours it has. */
static void preview_film(const char *host, int port, const char *path, int64_t size, int vidx, int trc, int dv5) {
    snprintf(g_pv.host, sizeof(g_pv.host), "%s", host);
    snprintf(g_pv.path, sizeof(g_pv.path), "%s%speek=1", path, strchr(path, '?') ? "&" : "?");
    g_pv.port = port;
    g_pv.size = size;
    g_pv.vidx = vidx;
    g_pv.trc = trc;
    g_pv.dv5 = dv5;
    g_pv.off = size <= 0 || vidx < 0;
    g_pv.fails = g_pv.said = 0;
}

static void preview_end(void) {
    if (g_pv.running) {
        pthread_mutex_lock(&g_pv.mtx);
        g_pv.quit = 1;
        pthread_cond_signal(&g_pv.cv);
        pthread_mutex_unlock(&g_pv.mtx);
        pthread_join(g_pv.th, NULL);
        g_pv.running = 0;
    }
    g_pv.quit = g_pv.cancel = 0;
    g_pv.off = 1;
    g_pv.target = -1;
    for (int i = 0; i < PV_KEEP; i++) { free(g_pv.pic[i].px); memset(&g_pv.pic[i], 0, sizeof(g_pv.pic[i])); }
    for (int i = 0; i < PV_BLKS; i++) { free(g_pv.blk[i].data); memset(&g_pv.blk[i], 0, sizeof(g_pv.blk[i])); }
}

/* The bar is at this place now. Cheap: may be called for every picture of the film. */
void nuvio_preview_want(int64_t ms) {
    if (g_pv.off || ms < 0) return;
    if (!g_pv.running) {
        pthread_attr_t a;
        pthread_attr_init(&a);
        pthread_attr_setstacksize(&a, 2 * 1024 * 1024);
        g_pv.running = pthread_create(&g_pv.th, &a, pv_thread, NULL) == 0;
        pthread_attr_destroy(&a);
        if (!g_pv.running) { g_pv.off = 1; return; }
    }
    pthread_mutex_lock(&g_pv.mtx);
    if (g_pv.target != ms) {
        g_pv.target = ms;
        pthread_cond_signal(&g_pv.cv);
    }
    pthread_mutex_unlock(&g_pv.mtx);
}

/* The bar is not moved any more: the line belongs to the film again. */
void nuvio_preview_stop(void) {
    pthread_mutex_lock(&g_pv.mtx);
    g_pv.target = -1;
    g_pv.cancel = 1;
    pthread_cond_signal(&g_pv.cv);
    pthread_mutex_unlock(&g_pv.mtx);
}

/* The number of the picture for this place, 0 when it is not there yet, -1 when there are none
 * for this film. Copied into `px` (room for 480x270) unless it is number `have`. */
int nuvio_preview_take(int64_t ms, int have, uint32_t *px, int *w, int *h) {
    if (g_pv.off) return -1;
    int id = 0;
    pthread_mutex_lock(&g_pv.mtx);
    PvPic *p = pv_find(ms);
    if (p) {
        id = p->id;
        p->use = ++g_pv.clock;
        if (id != have) {
            memcpy(px, p->px, (size_t)p->w * (size_t)p->h * 4);
            *w = p->w;
            *h = p->h;
        }
    }
    pthread_mutex_unlock(&g_pv.mtx);
    return id;
}
