#include "bs_packer.h"

#include <stdlib.h>
#include <string.h>
#include <libavutil/channel_layout.h>
#include <libavutil/mem.h>
#include <libavutil/opt.h>

#define AC3_FRAME 1536

static int sink_write(void *opaque, const uint8_t *data, int n) {
    BsPacker *p = (BsPacker *)opaque;
    if (p->len + (size_t)n > p->cap) {
        size_t cap = p->cap ? p->cap : 256 * 1024;
        while (cap < p->len + (size_t)n) cap *= 2;
        uint8_t *b = cap > 16u * 1024 * 1024 ? NULL : (uint8_t *)realloc(p->buf, cap);
        if (!b) { p->oom = 1; return AVERROR(ENOMEM); }
        p->buf = b;
        p->cap = cap;
    }
    memcpy(p->buf + p->len, data, (size_t)n);
    p->len += (size_t)n;
    return n;
}

static void mux_close(BsPacker *p) {
    if (!p->mux) return;
    if (p->mux->pb) {
        av_write_trailer(p->mux); /* frees the muxer's own buffers */
        av_freep(&p->mux->pb->buffer);
        avio_context_free(&p->mux->pb);
    }
    avformat_free_context(p->mux);
    p->mux = NULL;
}

static int mux_open(BsPacker *p) {
    int rc = avformat_alloc_output_context2(&p->mux, NULL, "spdif", NULL);
    if (rc < 0 || !p->mux) return -1;
    AVStream *st = avformat_new_stream(p->mux, NULL);
    uint8_t *io = st ? (uint8_t *)av_malloc(65536) : NULL;
    AVIOContext *pb = io ? avio_alloc_context(io, 65536, 1, p, NULL, sink_write, NULL) : NULL;
    if (!pb) {
        av_free(io);
        avformat_free_context(p->mux);
        p->mux = NULL;
        return -2;
    }
    p->mux->pb = pb;
    p->mux->flags |= AVFMT_FLAG_CUSTOM_IO;
    if (avcodec_parameters_copy(st->codecpar, p->par) < 0) rc = -3;
    st->codecpar->codec_tag = 0;
    st->time_base = (AVRational){1, 90000};
    if (rc >= 0) rc = avformat_write_header(p->mux, NULL);
    if (rc < 0) {
        /* No header, so no trailer either. */
        av_freep(&pb->buffer);
        avio_context_free(&p->mux->pb);
        avformat_free_context(p->mux);
        p->mux = NULL;
        return -4;
    }
    return 0;
}

int bsp_open(BsPacker *p, const AVCodecParameters *par) {
    memset(p, 0, sizeof(*p));
    p->par = avcodec_parameters_alloc();
    if (!p->par || avcodec_parameters_copy(p->par, par) < 0 || mux_open(p) != 0) {
        bsp_close(p);
        return -1;
    }
    return 0;
}

static int enc_open(BsPacker *p) {
    const AVCodec *c = avcodec_find_encoder(AV_CODEC_ID_AC3);
    p->enc = c ? avcodec_alloc_context3(c) : NULL;
    if (!p->enc) return -1;
    p->enc->sample_rate = 48000;
    p->enc->sample_fmt = AV_SAMPLE_FMT_FLTP;
    p->enc->bit_rate = 640000;
    p->enc->time_base = (AVRational){1, 48000};
    p->enc->ch_layout = (AVChannelLayout)AV_CHANNEL_LAYOUT_5POINT1;
    if (avcodec_open2(p->enc, c, NULL) < 0) return -2;
    p->efrm = av_frame_alloc();
    p->epkt = av_packet_alloc();
    if (!p->efrm || !p->epkt) return -3;
    p->efrm->nb_samples = AC3_FRAME;
    p->efrm->format = AV_SAMPLE_FMT_FLTP;
    p->efrm->sample_rate = 48000;
    if (av_channel_layout_copy(&p->efrm->ch_layout, &p->enc->ch_layout) < 0 ||
        av_frame_get_buffer(p->efrm, 0) < 0) return -4;
    p->efill = 0;
    return 0;
}

static void enc_close(BsPacker *p) {
    if (p->enc) avcodec_free_context(&p->enc);
    if (p->efrm) av_frame_free(&p->efrm);
    if (p->epkt) av_packet_free(&p->epkt);
    if (p->swr) swr_free(&p->swr);
    p->efill = 0;
}

int bsp_open_encoder(BsPacker *p) {
    memset(p, 0, sizeof(*p));
    p->par = avcodec_parameters_alloc();
    if (p->par) {
        p->par->codec_type = AVMEDIA_TYPE_AUDIO;
        p->par->codec_id = AV_CODEC_ID_AC3;
        p->par->sample_rate = 48000;
        p->par->ch_layout = (AVChannelLayout)AV_CHANNEL_LAYOUT_5POINT1;
    }
    if (!p->par || enc_open(p) != 0 || mux_open(p) != 0) {
        bsp_close(p);
        return -1;
    }
    return 0;
}

int bsp_open_pcm(BsPacker *p) {
    memset(p, 0, sizeof(*p));
    p->pcm = 1;
    return 0;
}

int bsp_reset(BsPacker *p) {
    if (p->pcm) {
        if (p->swr) swr_free(&p->swr);
        p->len = 0;
        p->oom = 0;
        return 0;
    }
    int encoding = p->enc != NULL;
    mux_close(p);
    enc_close(p);
    p->len = 0; /* also what the trailer pushed out */
    p->oom = 0;
    if (encoding && enc_open(p) != 0) return -1;
    return mux_open(p);
}

void bsp_close(BsPacker *p) {
    mux_close(p);
    enc_close(p);
    if (p->par) avcodec_parameters_free(&p->par);
    free(p->buf);
    memset(p, 0, sizeof(*p));
}

int bsp_packet(BsPacker *p, const AVPacket *pkt) {
    if (!p->mux) return -1;
    AVPacket *q = av_packet_clone(pkt);
    if (!q) return -1;
    q->stream_index = 0;
    /* TrueHD packets last 0.83 ms and files count in whole ms: the muxer would
     * drop every packet whose time equals the one before. It needs no times. */
    q->pts = q->dts = ++p->seq;
    q->duration = 0;
    int rc = av_write_frame(p->mux, q);
    av_packet_free(&q);
    avio_flush(p->mux->pb);
    if (p->oom) return -1;
    return rc < 0 ? rc : 0;
}

static int encode_full(BsPacker *p) {
    if (avcodec_send_frame(p->enc, p->efrm) < 0) return -1;
    p->efill = 0;
    int rc = 0;
    while (avcodec_receive_packet(p->enc, p->epkt) == 0) {
        if (bsp_packet(p, p->epkt) != 0) rc = -1;
        av_packet_unref(p->epkt);
    }
    /* The encoder may still hold a reference to the old samples. */
    if (av_frame_make_writable(p->efrm) < 0) return -1;
    return rc;
}

/* In a 7.1 room the surrounds of a 5.1 film belong to the side speakers. Some
 * tracks call them "back", which would leave the sides silent. */
static int pcm_layout(AVChannelLayout *l, const AVFrame *frm) {
    const uint64_t back = AV_CH_BACK_LEFT | AV_CH_BACK_RIGHT, side = AV_CH_SIDE_LEFT | AV_CH_SIDE_RIGHT;
    if (frm->ch_layout.order != AV_CHANNEL_ORDER_NATIVE) {
        av_channel_layout_default(l, frm->ch_layout.nb_channels);
    } else if (av_channel_layout_copy(l, &frm->ch_layout) < 0) {
        return -1;
    }
    if (l->order == AV_CHANNEL_ORDER_NATIVE && (l->u.mask & (back | side)) == back) l->u.mask ^= back | side;
    return 0;
}

struct SwrContext *bsp_swr_open(const AVChannelLayout *to, const AVChannelLayout *from, int fmt, int rate, float top, int *fine) {
    struct SwrContext *s = NULL;
    *fine = top > 1.0f || av_get_bytes_per_sample((enum AVSampleFormat)fmt) > 2;
    if (swr_alloc_set_opts2(&s, to, *fine ? AV_SAMPLE_FMT_FLT : AV_SAMPLE_FMT_S16, 48000,
                            from, (enum AVSampleFormat)fmt, rate, 0, NULL) < 0) return NULL;
    /* How loud mixing down to fewer channels may get. For S16 swr keeps it to full
     * scale by itself, for float it has to be told. */
    if ((*fine && av_opt_set_double(s, "rematrix_maxval", top, 0) < 0) || swr_init(s) < 0) swr_free(&s);
    return s;
}

/* Plain rounding turns the lost bits into distortion that follows the sound; with
 * this noise (triangular, more of it in the high tones) they become a faint even hiss.
 * Not swr's own dither: it adds the noise in place, and channels the film does not
 * have are never cleared, so there it grows louder for as long as the film runs. */
void bsp_dither(BsDither *d, const float *in, int16_t *out, int frames, int channels) {
    for (int i = 0; i < frames; i++) {
        for (int c = 0; c < channels; c++) {
            d->seed = d->seed * 1664525u + 1013904223u;
            float r = (float)(d->seed >> 8) * (1.0f / 16777216.0f);
            float noise = r - d->last[c];
            d->last[c] = r;
            float x = *in++;
            double v = x == 0.0f ? 0.0 : (double)x * 32768.0 + noise; /* silence stays silent */
            *out++ = v >= 32767.0 ? 32767 : v > -32768.0 ? (int16_t)((int)(v + 32768.5) - 32768) : -32768;
        }
    }
}

static int pcm_frame(BsPacker *p, const AVFrame *frm) {
    int ch = frm->ch_layout.nb_channels;
    if (ch <= 0 || frm->sample_rate <= 0) return -1;
    if (!p->swr || p->in_rate != frm->sample_rate || p->in_fmt != frm->format || p->in_ch != ch) {
        if (p->swr) swr_free(&p->swr);
        AVChannelLayout in = {0}, to = AV_CHANNEL_LAYOUT_7POINT1;
        int rc = pcm_layout(&in, frm);
        if (rc >= 0) p->swr = bsp_swr_open(&to, &in, frm->format, frm->sample_rate, 1.0f, &p->fine);
        av_channel_layout_uninit(&in);
        if (!p->swr) return -1;
        p->in_rate = frm->sample_rate;
        p->in_fmt = frm->format;
        p->in_ch = ch;
    }
    const uint8_t **in = (const uint8_t **)frm->extended_data;
    int left = frm->nb_samples;
    for (;;) {
        int16_t tmp[512 * 8];
        float wide[512 * 8];
        uint8_t *to = p->fine ? (uint8_t *)wide : (uint8_t *)tmp;
        int n = swr_convert(p->swr, &to, 512, in, left);
        if (n < 0) return -1;
        left = 0; /* the rest waits inside swr */
        if (p->fine) bsp_dither(&p->dither, wide, tmp, n, 8);
        if (n > 0 && sink_write(p, (const uint8_t *)tmp, n * 16) < 0) return -1;
        if (n < 512) return 0;
    }
}

int bsp_frame(BsPacker *p, const AVFrame *frm) {
    if (p->pcm) return pcm_frame(p, frm);
    int ch = frm->ch_layout.nb_channels;
    if (!p->enc || ch <= 0 || frm->sample_rate <= 0) return -1;
    if (!p->swr || p->in_rate != frm->sample_rate || p->in_fmt != frm->format || p->in_ch != ch) {
        if (p->swr) swr_free(&p->swr);
        if (swr_alloc_set_opts2(&p->swr, &p->enc->ch_layout, AV_SAMPLE_FMT_FLTP, 48000, &frm->ch_layout,
                                (enum AVSampleFormat)frm->format, frm->sample_rate, 0, NULL) < 0 ||
            swr_init(p->swr) < 0) {
            if (p->swr) swr_free(&p->swr);
            return -1;
        }
        p->in_rate = frm->sample_rate;
        p->in_fmt = frm->format;
        p->in_ch = ch;
    }
    const uint8_t **in = (const uint8_t **)frm->extended_data;
    int in_n = frm->nb_samples;
    for (;;) {
        uint8_t *out[6];
        for (int i = 0; i < 6; i++) out[i] = p->efrm->data[i] + (size_t)p->efill * 4;
        int n = swr_convert(p->swr, out, AC3_FRAME - p->efill, in, in_n);
        if (n < 0) return -1;
        in_n = 0; /* the rest waits inside swr */
        p->efill += n;
        if (p->efill < AC3_FRAME) return 0;
        if (encode_full(p) != 0) return -1;
    }
}

void bsp_consume(BsPacker *p, size_t n) {
    if (n >= p->len) { p->len = 0; return; }
    memmove(p->buf, p->buf + n, p->len - n);
    p->len -= n;
}
