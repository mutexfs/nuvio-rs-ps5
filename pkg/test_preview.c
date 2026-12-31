/* Tests nuvio_preview.inc on a PC with the system's FFmpeg, see test_preview.sh.
 * test_preview <port> <path> <size> <video stream> <trc> <dv5> <out.ppm> <ms>... */
#include <arpa/inet.h>
#include <errno.h>
#include <netinet/in.h>
#include <poll.h>
#include <pthread.h>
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
#include <libavutil/mem.h>

static void elog(const char *m) { fprintf(stderr, "%s\n", m); }
static int64_t now_us(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000000LL + t.tv_nsec / 1000;
}
#define PV_DIR "/tmp/scrub"
static int64_t film_ms;
static int fine;
#include "nuvio_preview.inc"
static int pv_film_fine(void) { return fine; }
static int64_t pv_film_ms(void) { return film_ms; }

#define STB_IMAGE_IMPLEMENTATION
#include "third_party/stb_image.h"
int nuvio_image_decode(const uint8_t *d, int len, int *w, int *h, uint32_t **out) {
    int n;
    uint8_t *p = stbi_load_from_memory(d, len, w, h, &n, 4);
    if (!p) return -1;
    for (int i = 0; i < *w * *h; i++) { uint8_t r = p[i * 4]; p[i * 4] = p[i * 4 + 2]; p[i * 4 + 2] = r; }
    *out = (uint32_t *)(void *)p;
    return 0;
}
void nuvio_image_free(void *p) { free(p); }

static uint32_t px[480 * 270];

int main(int c, char **v) {
    if (c < 9) return 2;
    av_log_set_level(AV_LOG_FATAL);
    /* Turned off: nothing starts and nothing is asked for. */
    int64_t off = 0;
    nuvio_preview_ahead(-1);
    preview_film("127.0.0.1", atoi(v[1]), v[2], atoll(v[3]), atoi(v[4]), atoi(v[5]), atoi(v[6]));
    nuvio_preview_want(5000);
    if (g_pv.running || nuvio_preview_find(5000, &off) != -1) { printf("not off\n"); return 3; }
    preview_end();
    nuvio_preview_ahead(getenv("OFF") ? -1 : 0);
    if (getenv("AHEAD")) nuvio_preview_ahead(fine = 1);
    if (getenv("AT")) film_ms = atoll(getenv("AT"));
    preview_film("127.0.0.1", atoi(v[1]), v[2], atoll(v[3]), atoi(v[4]), atoi(v[5]), atoi(v[6]));
    int have = 0, w = 0, h = 0, exact = 0;
    for (int i = 8; i < c; i++) {
        if (strcmp(v[i], "stop") == 0) { nuvio_preview_stop(); usleep(300000); continue; }
        if (strncmp(v[i], "subs=", 5) == 0) { /* when the subtitles of this track are shown */
            static int64_t at[4000];
            int k = 0, n;
            nuvio_subtimes_ask();
            while ((n = nuvio_subtimes(atoi(v[i] + 5), at, 4000)) == -1 && k++ < 3000) usleep(5000);
            printf("subs n=%d", n);
            for (int j = 0; j < n && j < 6; j++) printf(" %lld", (long long)at[j]);
            printf("\n");
            continue;
        }
        if (strcmp(v[i], "filled") == 0) { /* until everything is collected */
            for (int k = 0; k < 6000 && g_pv.fill && !g_pv.off; k++) usleep(10000);
            printf("filled pics=%d fill=%d off=%d\n", g_pv.pics, g_pv.fill, g_pv.off);
            continue;
        }
        if (strcmp(v[i], "sweep") == 0) { /* holding Right, 10 s every 110 ms: how often is something there? */
            int seen = 0, n = 0;
            for (int64_t at = 0; at < 55000; at += 5000, n++) {
                for (int k = 0; k < 50; k++) { nuvio_preview_want(at); if (nuvio_preview_take(at, 0, px, &w, &h, &exact) > 0) { seen++; break; } usleep(2000); }
            }
            printf("sweep seen=%d of=%d\n", seen, n);
            nuvio_preview_stop();
            continue;
        }
        if (strcmp(v[i], "race") == 0) { /* wild moving, then a stop in the middle */
            for (int k = 0; k < 400; k++) { nuvio_preview_want((k * 7919) % 55000); if (k % 37 == 0) nuvio_preview_stop(); usleep(2000); }
            continue;
        }
        int64_t ms = atoll(v[i]), t0 = now_us();
        int id = 0;
        while (now_us() - t0 < 15000000LL) {
            nuvio_preview_want(ms);
            if ((id = nuvio_preview_take(ms, have, px, &w, &h, &exact)) < 0 || exact) break;
            usleep(2000);
        }
        unsigned long long s[3] = {0};
        for (int k = 0; k < w * h; k++) for (int q = 0; q < 3; q++) s[q] += px[k] >> (16 - 8 * q) & 255;
        int n = w > 0 && h > 0 ? w * h : 1;
        printf("%lld id=%d %dx%d rgb=%llu,%llu,%llu ms=%lld\n", (long long)ms, id, w, h, s[0] / n, s[1] / n, s[2] / n, (long long)((now_us() - t0) / 1000));
        if (id > 0) have = id;
    }
    FILE *f = fopen(v[7], "wb");
    if (f && w * h > 0) {
        fprintf(f, "P6 %d %d 255\n", w, h);
        for (int k = 0; k < w * h; k++) { fputc(px[k] >> 16 & 255, f); fputc(px[k] >> 8 & 255, f); fputc(px[k] & 255, f); }
    }
    if (f) fclose(f);
    preview_end();
    preview_end();
    return 0;
}
