/* HDMI bitstream output: the receiver decodes instead of the console.
 * Included by nuvio_engine.c. Call order and port sizes as documented in
 * github.com/sainsaji/PS5-Audio-Passthrough-Research (hardware tested, 12.70).
 * sceAudioOutSysGetHdmiMonitorInfo is missing on 14.23: never link it. */

extern int32_t sceAudioOutExOpen(int32_t user, int32_t mode);
extern int32_t sceAudioOutExClose(int32_t handle);
extern int32_t sceAudioOutExConfigureOutput(int32_t zero, uint32_t flags, int32_t mode, int32_t target, uint64_t opt);
extern int32_t sceAudioOutSysOpen(int32_t user, int32_t mode);
extern int32_t sceAudioOutSysClose(int32_t handle);
extern int32_t sceAudioOutSysConfigureOutput(int32_t type, uint32_t flags, int32_t mode, int32_t target, uint64_t opt);

/* The setting: what the soundbar or receiver can take. */
#define OUT_STEREO 0
#define OUT_AC3    1   /* everything as Dolby Digital 5.1 */
#define OUT_DTS    2   /* Dolby Digital and DTS as they are, the rest converted */
#define OUT_FULL   3   /* Dolby as it is, everything else unpacked to 7.1 */
#define OUT_PCM    4   /* everything unpacked to 7.1 */

typedef struct {
    int mode;       /* console output mode, -1 = normal stereo */
    int sys;        /* opened with the Sys functions (TrueHD) */
    int encode;     /* converted to Dolby Digital first */
    int pcm;        /* unpacked, no bursts */
    int grain;      /* bytes per sceAudioOutOutput */
    int rate;       /* port frames per second */
    int frame;      /* bytes per port frame */
    const char *name;
} BsRoute;

static const BsRoute BS_NONE   = { -1, 0, 0, 0, 0, 0, 0, "stereo" };
static const BsRoute BS_AC3    = { 0, 0, 0, 0, 256 * 4, 48000, 4, "Dolby Digital" };
static const BsRoute BS_AC3ENC = { 0, 0, 1, 0, 256 * 4, 48000, 4, "Dolby Digital 5.1 (converted)" };
static const BsRoute BS_DTS    = { 2, 0, 0, 0, 256 * 4, 48000, 4, "DTS" };
static const BsRoute BS_EAC3   = { 3, 0, 0, 0, 1024 * 4, 192000, 4, "Dolby Digital Plus" };
static const BsRoute BS_TRUEHD = { 5, 1, 0, 0, 1024 * 16, 192000, 16, "Dolby TrueHD" };
/* DTS-HD MA does not fit through any DTS mode of the console, unpacked it does.
 * Port format 2 is 8 x S16; output mode 7 is LPCM 7.1. */
static const BsRoute BS_PCM8   = { 7, 0, 0, 1, 256 * 16, 48000, 16, "7.1 PCM" };

static int              g_out_setting = OUT_STEREO;
static volatile int     g_bs_delay_ms = 0;
static int              g_bs_failed = 0;     /* 1: convert to Dolby Digital, 2: stereo */
static int              g_bs_h = -1;
static BsRoute          g_bs_route = { -1, 0, 0, 0, 0, 0, 0, "stereo" };
static int64_t          g_bs_reset_at = 0;
static uint8_t          g_bs_null[1024 * 16];
/* The TV restarts the HDMI link when HDR turns on. A receiver that was already
 * playing Dolby or DTS can stay silent after that, so film and sound wait
 * until this time while the receiver gets empty bursts to lock on again. */
#define BS_HOLD_US 2500000LL
static volatile int64_t g_bs_hold_until_us = 0;

static volatile int     g_out_gen = 0;       /* the running player follows a new setting */

/* 0..3. A running video changes over at once. */
void nuvio_player_set_audio_output(int setting, int delay_ms) {
    int s = (setting >= OUT_STEREO && setting <= OUT_PCM) ? setting : OUT_STEREO;
    g_bs_delay_ms = delay_ms < 0 ? 0 : delay_ms > 500 ? 500 : delay_ms;
    if (s != g_out_setting) {
        g_out_setting = s;
        g_bs_failed = 0;
        g_out_gen++;
    }
}

const char *nuvio_player_audio_output(void) {
    return g_has_audio && g_bs_h >= 0 ? g_bs_route.name : "";
}

/* An untouched format that does not work is converted; only when that fails too is it stereo. */
static void bs_fail(const BsRoute *r) {
    g_bs_failed = r->encode ? 2 : 1;
    elog(g_bs_failed == 1 ? "[engine] bitstream: converting to Dolby Digital instead" : "[engine] bitstream: stereo instead");
}

static BsRoute bs_pick(int aidx) {
    if (g_out_setting == OUT_STEREO || g_bs_failed > 1 || !g_fmt || aidx < 0) return BS_NONE;
    const AVCodecParameters *par = g_fmt->streams[aidx]->codecpar;
    int rate = par->sample_rate;
    if (g_bs_failed) return par->ch_layout.nb_channels > 2 ? BS_AC3ENC : BS_NONE;
    if (g_out_setting == OUT_PCM) return par->ch_layout.nb_channels > 2 ? BS_PCM8 : BS_NONE;
    if (par->codec_id == AV_CODEC_ID_AC3 && rate == 48000) return BS_AC3;
    if (g_out_setting == OUT_DTS && par->codec_id == AV_CODEC_ID_DTS &&
        (rate == 48000 || rate == 96000 || rate == 192000)) return BS_DTS;
    if (g_out_setting == OUT_FULL) {
        if (par->codec_id == AV_CODEC_ID_EAC3 && rate == 48000) return BS_EAC3;
        if (par->codec_id == AV_CODEC_ID_TRUEHD && (rate == 48000 || rate == 96000 || rate == 192000)) return BS_TRUEHD;
        if (par->ch_layout.nb_channels > 2) return BS_PCM8;
    }
    if (par->ch_layout.nb_channels > 2) return BS_AC3ENC;
    return BS_NONE;
}

static int bs_same_port(const BsRoute *a, const BsRoute *b) {
    return a->mode == b->mode && a->sys == b->sys;
}

/* Keeps the receiver locked without playing anything. */
static void bs_send_null(int ms) {
    int n = (int)((int64_t)ms * g_bs_route.rate / 1000 / (g_bs_route.grain / g_bs_route.frame));
    for (int i = 0; i < (n > 0 ? n : 1) && g_bs_h >= 0; i++) {
        if (sceAudioOutOutput(g_bs_h, g_bs_null) < 0) { usleep(5000); }
    }
}

static void bs_port_close(void) {
    if (g_bs_h < 0) return;
    bs_send_null(100);
    sceAudioOutOutput(g_bs_h, NULL);
    int crc = g_bs_route.pcm ? sceAudioOutClose(g_bs_h) : g_bs_route.sys ? sceAudioOutSysClose(g_bs_h) : sceAudioOutExClose(g_bs_h);
    g_bs_h = -1;
    usleep(200000);
    /* Without this the console would stay silent. */
    int rrc = sceAudioOutExConfigureOutput(0, 0, 0xFF, 0xFF, 0);
    g_bs_reset_at = now_us();
    char b[128];
    snprintf(b, sizeof(b), "[engine] bitstream off: close=0x%x reset=0x%x", (unsigned)crc, (unsigned)rrc);
    elog(b);
}

/* Opens the port first and switches HDMI after that: the other way round is silent. */
static int bs_port_open(const BsRoute *r) {
    char b[160];
    if (!g_audio_inited) { (void)sceAudioOutInit(); g_audio_inited = 1; }
    memset(g_bs_null, 0, sizeof(g_bs_null));
    if (!r->pcm) { g_bs_null[0] = 0x72; g_bs_null[1] = 0xF8; g_bs_null[2] = 0x1F; g_bs_null[3] = 0x4E; }
    /* Receivers get stuck when the format changes too fast. */
    int64_t since = now_us() - g_bs_reset_at;
    if (g_bs_reset_at > 0 && since < 1000000LL) usleep((unsigned)(1000000LL - since));
    int h = r->pcm ? sceAudioOutOpen(0xFF, 0, 0, (uint32_t)(r->grain / r->frame), (uint32_t)r->rate, 2) : r->sys ? sceAudioOutSysOpen(0xFF, r->mode) : sceAudioOutExOpen(0xFF, r->mode);
    if (h < 0) {
        snprintf(b, sizeof(b), "[engine] bitstream %s: open failed 0x%x", r->name, (unsigned)h);
        elog(b);
        return -1;
    }
    int rc = r->sys ? sceAudioOutSysConfigureOutput(1, 0, r->mode, 1, 0)
                    : sceAudioOutExConfigureOutput(0, 0, r->mode, 1, 0);
    snprintf(b, sizeof(b), "[engine] bitstream %s: port=0x%x switch=0x%x", r->name, (unsigned)h, (unsigned)rc);
    elog(b);
    /* Refused for PCM: the port still plays, as the console's own sound settings allow. */
    if (rc < 0 && !r->pcm) {
        if (r->sys) sceAudioOutSysClose(h); else sceAudioOutExClose(h);
        sceAudioOutExConfigureOutput(0, 0, 0xFF, 0xFF, 0);
        g_bs_reset_at = now_us();
        return -2;
    }
    g_bs_h = h;
    g_bs_route = *r;
    bs_send_null(400);
    return 0;
}

static void pcm_port_open(void) {
    if (g_audio_h >= 0) return;
    if (!g_audio_inited) { (void)sceAudioOutInit(); g_audio_inited = 1; }
    /* param=1 => SCE_AUDIO_OUT_PARAM_FORMAT_S16_STEREO */
    g_audio_h = sceAudioOutOpen(g_user_id, 0, 0, AUDIO_BLK_SAMPLES, 48000, 1);
    if (g_audio_h < 0) g_audio_h = sceAudioOutOpen(0xFF, 0, 0, AUDIO_BLK_SAMPLES, 48000, 1);
}

/* Same hand-over as in audio_thread_fn. */
static int bs_adopt_track(void) {
    int adopt = 0;
    pthread_mutex_lock(&g_audio_swap_mtx);
    if (g_pending_actx && g_pending_ready) {
        if (g_actx) avcodec_free_context(&g_actx);
        g_actx = g_pending_actx;
        g_pending_actx = NULL;
        g_pending_aidx = -1;
        g_pending_ready = 0;
        adopt = 1;
    }
    pthread_mutex_unlock(&g_audio_swap_mtx);
    if (adopt) {
        g_bs_failed = 0; /* another track may be fine */
        elog("[engine] audio track switched");
    }
    return adopt;
}

/* Sets the clock in silence, the receiver's delay taken off. */
static void bs_clock(int64_t sent_us) {
    int64_t t = sent_us - (int64_t)g_bs_delay_ms * 1000;
    g_audio_clock_us = t > 0 ? t : 0;
    g_last_pos_us = g_audio_clock_us;
}

/* After a jump TrueHD can only be decoded from a packet with a sync word on, about ten a second.
 * Anything before that is noise or errors. `left`: how many packets may still be passed over. */
#define TRUEHD_WAIT 1000
static int truehd_too_early(const AVPacket *pkt, int *left) {
    if (*left <= 0) return 0;
    if (g_actx && g_actx->codec_id == AV_CODEC_ID_TRUEHD &&
        !(pkt->size >= 8 && pkt->data[4] == 0xF8 && pkt->data[5] == 0x72 && pkt->data[6] == 0x6F && pkt->data[7] == 0xBA)) {
        --*left;
        return 1;
    }
    *left = 0;
    return 0;
}

/* Plays until the session ends, the track changes or the format fails. */
static void bs_play(void) {
    const BsRoute r = g_bs_route;
    AVStream *ast = g_fmt->streams[g_aidx];
    AVRational us_tb = {1, 1000000};
    AVPacket *pkt = av_packet_alloc();
    AVFrame *frm = av_frame_alloc();
    BsPacker pk;
    int ok = pkt && frm && (r.pcm ? bsp_open_pcm(&pk) : r.encode ? bsp_open_encoder(&pk) : bsp_open(&pk, ast->codecpar)) == 0;
    if (!ok) {
        elog("[engine] bitstream packer failed");
        bs_fail(&r);
        av_packet_free(&pkt);
        av_frame_free(&frm);
        return;
    }
    const int64_t bytes_per_s = (int64_t)r.rate * r.frame;
    int64_t base_us = -1, played = 0;   /* file time of the first burst, bytes sent since */
    int my_serial = 0, was_paused = 0, bad = 0, sent_any = 0, early = TRUEHD_WAIT;
    int64_t total = 0, wall_from = 0, wall_to = 0;
    const int out_gen = g_out_gen;

    while (!g_session_abort && out_gen == g_out_gen) {
        int cur = g_seek_serial;
        if (my_serial != cur) {
            if (g_actx) avcodec_flush_buffers(g_actx);
            if (bsp_reset(&pk) != 0) { bs_fail(&r); break; }
            base_us = -1;
            played = 0;
            bad = 0;
            early = TRUEHD_WAIT;
            my_serial = cur;
        }
        if (bs_adopt_track()) break;

        if (g_paused || g_refill || now_us() < g_bs_hold_until_us) {
            if (!was_paused) {
                /* Never stop halfway a burst. The next packet sets the time again. */
                pk.len = 0;
                base_us = -1;
                was_paused = 1;
            }
            bs_send_null(10);
            continue;
        }
        if (was_paused && g_bs_hold_until_us > 0) {
            g_bs_hold_until_us = 0;
            elog("[engine] bitstream: sound starts again after the HDR switch");
        }
        was_paused = 0;

        if (pk.len >= (size_t)r.grain) {
            if (g_v_discard_until_us >= 0 && (now_us() - g_seek_wall_us) < 2000000LL) {
                bs_send_null(5);
                continue;
            }
            if (sceAudioOutOutput(g_bs_h, pk.buf) < 0) {
                usleep(5000);
                if (++bad > 400) { elog("[engine] bitstream port stopped"); bs_fail(&r); break; }
            } else bad = 0;
            if (my_serial != g_seek_serial) continue;
            bsp_consume(&pk, (size_t)r.grain);
            played += r.grain;
            total += r.grain;
            wall_to = now_us();
            if (!wall_from) wall_from = wall_to;
            if (base_us >= 0) {
                int64_t t = base_us + played * 1000000LL / bytes_per_s - (int64_t)g_bs_delay_ms * 1000;
                g_audio_step_us = 0; /* 5 ms at a time: smooth enough */
                g_audio_clock_us = t > 0 ? t : 0;
                g_last_pos_us = g_audio_clock_us;
                g_audio_clock_valid = 1;
            }
            continue;
        }

        if (g_aq.count == 0 && !g_aq.eof) {
            bs_send_null(5); /* one grain */
            /* No sound here, and the reader waits for the picture, which waits for this clock. */
            if (vq_full() && base_us >= 0 && my_serial == g_seek_serial) {
                played += r.grain;
                bs_clock(base_us + played * 1000000LL / bytes_per_s);
            }
            continue;
        }
        int pr = pq_pop(&g_aq, pkt, my_serial);
        if (pr < 0) break;
        if (pr == 2) { my_serial = 0; continue; }
        if (pr == 0) {
            if (pk.len > 0 && bsp_reset(&pk) != 0) { bs_fail(&r); break; }
            /* The picture may be longer than the sound and follows this clock. */
            g_audio_done = my_serial;
            bs_send_null(5); /* one grain */
            if (my_serial != g_seek_serial) continue;
            if (base_us < 0 && g_audio_clock_valid) { base_us = g_audio_clock_us + (int64_t)g_bs_delay_ms * 1000; played = 0; }
            if (base_us >= 0) {
                played += r.grain;
                bs_clock(base_us + played * 1000000LL / bytes_per_s);
            }
            continue;
        }

        int64_t pts = pkt->pts != AV_NOPTS_VALUE ? av_rescale_q(pkt->pts, ast->time_base, us_tb) : -1;
        if (g_a_discard_until_us >= 0 && pts >= 0) {
            if (pts < g_a_discard_until_us - 40000) { av_packet_unref(pkt); continue; }
            g_a_discard_until_us = -1;
        }
        if (truehd_too_early(pkt, &early)) { av_packet_unref(pkt); continue; }
        size_t before = pk.len;
        int rc = 0;
        if (r.encode || r.pcm) {
            if (!g_actx || avcodec_send_packet(g_actx, pkt) != 0) rc = -1;
            while (avcodec_receive_frame(g_actx, frm) == 0) {
                if (bsp_frame(&pk, frm) != 0) rc = -1;
                av_frame_unref(frm);
            }
        } else {
            rc = bsp_packet(&pk, pkt);
        }
        av_packet_unref(pkt);
        if (rc != 0) {
            /* A packet of TrueHD is less than a millisecond. */
            if (++bad > (ast->codecpar->codec_id == AV_CODEC_ID_TRUEHD ? 1000 : 40)) { elog("[engine] bitstream: format not usable"); bs_fail(&r); break; }
            continue;
        }
        bad = 0;
        if (!sent_any && pk.len > 0) {
            char rb[128];
            snprintf(rb, sizeof(rb), "[engine] bitstream running: %s %d Hz", g_actx ? avcodec_get_name(g_actx->codec_id) : "?", ast->codecpar->sample_rate);
            if (r.pcm && g_actx) {
                size_t at = strlen(rb);
                rb[at++] = ' ';
                av_channel_layout_describe(&g_actx->ch_layout, rb + at, sizeof(rb) - at);
            }
            elog(rb);
            sent_any = 1;
        }
        if (pts >= 0) {
            int64_t queued = (int64_t)before * 1000000LL / bytes_per_s;
            if (base_us < 0) {
                base_us = pts - queued;
                played = 0;
            } else {
                int64_t drift = pts - (base_us + played * 1000000LL / bytes_per_s + queued);
                if (drift > 150000LL || drift < -150000LL) base_us += drift;
            }
        }
    }
    char eb[160];
    snprintf(eb, sizeof(eb), "[engine] bitstream %s: sent %lld ms of sound in %lld ms", r.name,
             (long long)(total * 1000 / bytes_per_s), (long long)((wall_to - wall_from) / 1000));
    elog(eb);
    bsp_close(&pk);
    av_packet_free(&pkt);
    av_frame_free(&frm);
}

static void *audio_thread_fn(void *arg);

/* Picks the way out for the current track, again after every track change. */
static void *audio_main_fn(void *arg) {
    while (!g_session_abort) {
        BsRoute r = bs_pick(g_aidx);
        if (g_bs_h >= 0 && (r.mode < 0 || !bs_same_port(&r, &g_bs_route))) bs_port_close();
        if (r.mode < 0) {
            pcm_port_open();
            audio_thread_fn(arg);
            continue;
        }
        if (g_audio_h >= 0) { sceAudioOutClose(g_audio_h); g_audio_h = -1; }
        if (g_bs_h < 0 && bs_port_open(&r) != 0) { bs_fail(&r); continue; }
        g_bs_route = r;
        bs_play();
    }
    bs_port_close();
    return NULL;
}
