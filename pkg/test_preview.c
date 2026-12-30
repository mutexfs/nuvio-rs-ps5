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
#include "nuvio_preview.inc"

static uint32_t px[480 * 270];

int main(int c, char **v) {
    if (c < 9) return 2;
    av_log_set_level(AV_LOG_FATAL);
    preview_film("127.0.0.1", atoi(v[1]), v[2], atoll(v[3]), atoi(v[4]), atoi(v[5]), atoi(v[6]));
    int have = 0, w = 0, h = 0;
    for (int i = 8; i < c; i++) {
        if (strcmp(v[i], "stop") == 0) { nuvio_preview_stop(); usleep(300000); continue; }
        if (strcmp(v[i], "race") == 0) { /* wild moving, then a stop in the middle */
            for (int k = 0; k < 400; k++) { nuvio_preview_want((k * 7919) % 55000); if (k % 37 == 0) nuvio_preview_stop(); usleep(2000); }
            continue;
        }
        int64_t ms = atoll(v[i]), t0 = now_us();
        int id = 0;
        while (now_us() - t0 < 15000000LL) {
            nuvio_preview_want(ms);
            if ((id = nuvio_preview_take(ms, have, px, &w, &h)) != 0) break;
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
