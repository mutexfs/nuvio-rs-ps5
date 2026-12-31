/* Image decode (JPEG/PNG via stb_image, WebP via libwebp) + bounded background fetch queue for
 * Nuvio RS. Fetches through local ps5-streambuf (127.0.0.1:8787/proxy), never
 * through OS DNS/getaddrinfo. Shared by PS5 and host-check. */
#define _POSIX_C_SOURCE 200809L
#include <arpa/inet.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>

#define STBI_NO_STDIO
#define STBI_NO_HDR
#define STBI_NO_LINEAR
#define STBI_NO_GIF
#define STBI_NO_PSD
#define STBI_NO_TGA
#define STBI_NO_BMP
#define STBI_NO_PNM
#define STBI_MAX_DIMENSIONS 4096
#define STBI_ASSERT(x) ((void)0)
#define STB_IMAGE_IMPLEMENTATION
#include "third_party/stb_image.h"
#include "third_party/libwebp/src/webp/decode.h"

/* Shrink `src` to fit max_w x max_h (never enlarges). Averages the covered
 * pixels, weighted by alpha so logo edges stay clean. Frees `src` when it
 * returns a new buffer. */
static uint32_t *img_shrink(uint32_t *src, int *w, int *h, int max_w, int max_h) {
    int sw = *w, sh = *h, dw = sw, dh = sh;
    if (max_w <= 0 || max_h <= 0 || (sw <= max_w && sh <= max_h)) return src;
    if ((int64_t)sw * max_h > (int64_t)sh * max_w) {
        dw = max_w;
        dh = (int)((int64_t)sh * max_w / sw);
    } else {
        dh = max_h;
        dw = (int)((int64_t)sw * max_h / sh);
    }
    if (dw < 1) dw = 1;
    if (dh < 1) dh = 1;
    uint32_t *dst = (uint32_t *)malloc((size_t)dw * (size_t)dh * 4u);
    if (!dst) return src;
    for (int y = 0; y < dh; ++y) {
        int y0 = (int)((int64_t)y * sh / dh), y1 = (int)((int64_t)(y + 1) * sh / dh);
        if (y1 <= y0) y1 = y0 + 1;
        for (int x = 0; x < dw; ++x) {
            int x0 = (int)((int64_t)x * sw / dw), x1 = (int)((int64_t)(x + 1) * sw / dw);
            if (x1 <= x0) x1 = x0 + 1;
            uint64_t sa = 0, sr = 0, sg = 0, sb = 0;
            for (int yy = y0; yy < y1; ++yy) {
                const uint32_t *row = src + (size_t)yy * (size_t)sw;
                for (int xx = x0; xx < x1; ++xx) {
                    uint32_t c = row[xx], al = c >> 24;
                    sa += al;
                    sr += (uint64_t)((c >> 16) & 255u) * al;
                    sg += (uint64_t)((c >> 8) & 255u) * al;
                    sb += (uint64_t)(c & 255u) * al;
                }
            }
            uint32_t n = (uint32_t)(y1 - y0) * (uint32_t)(x1 - x0), out = 0;
            if (sa) {
                out = ((uint32_t)((sa + n / 2) / n) << 24) | ((uint32_t)((sr + sa / 2) / sa) << 16) |
                      ((uint32_t)((sg + sa / 2) / sa) << 8) | (uint32_t)((sb + sa / 2) / sa);
            }
            dst[(size_t)y * (size_t)dw + (size_t)x] = out;
        }
    }
    free(src);
    *w = dw;
    *h = dh;
    return dst;
}

int nuvio_image_decode_fit(const uint8_t *data, int len, int max_w, int max_h,
                           int *out_w, int *out_h, uint32_t **out_argb) {
    if (!data || len <= 0 || !out_w || !out_h || !out_argb) return -1;
    *out_w = *out_h = 0;
    *out_argb = NULL;
    int w = 0, h = 0, comp = 0;
    uint32_t *argb = NULL;
    if (len > 12 && memcmp(data, "RIFF", 4) == 0 && memcmp(data + 8, "WEBP", 4) == 0) {
        if (!WebPGetInfo(data, (size_t)len, &w, &h)) return -2;
        if (w <= 0 || h <= 0 || w > 4096 || h > 4096) return -3;
        argb = (uint32_t *)malloc((size_t)w * (size_t)h * 4u);
        if (!argb) return -6;
        /* B,G,R,A bytes are 0xAARRGGBB on little-endian. */
        if (!WebPDecodeBGRAInto(data, (size_t)len, (uint8_t *)argb, (size_t)w * (size_t)h * 4u, w * 4)) {
            free(argb);
            return -4;
        }
    } else {
        if (!stbi_info_from_memory(data, len, &w, &h, &comp)) return -2;
        if (w <= 0 || h <= 0 || w > 4096 || h > 4096) return -3;
        unsigned char *rgba = stbi_load_from_memory(data, len, &w, &h, &comp, 4);
        if (!rgba) return -4;
        /* Same size per pixel, so swap in place. */
        size_t count = (size_t)w * (size_t)h;
        argb = (uint32_t *)(void *)rgba;
        for (size_t i = 0; i < count; ++i) {
            uint32_t r = rgba[i * 4 + 0], g = rgba[i * 4 + 1], b = rgba[i * 4 + 2], a = rgba[i * 4 + 3];
            argb[i] = (a << 24) | (r << 16) | (g << 8) | b;
        }
    }
    argb = img_shrink(argb, &w, &h, max_w, max_h);
    *out_w = w;
    *out_h = h;
    *out_argb = argb;
    return 0;
}

int nuvio_image_decode(const uint8_t *data, int len, int *out_w, int *out_h,
                       uint32_t **out_argb) {
    return nuvio_image_decode_fit(data, len, 0, 0, out_w, out_h, out_argb);
}

void nuvio_image_free(void *p) { free(p); }

/* ------------------------------------------------------------------ */
/* Bounded background fetch queue via local streambuf /proxy.          */

#define IMG_MAX_URL 1024
#define IMG_QUEUE_CAP 96
#define IMG_DONE_CAP 96
#define IMG_WORKERS 12
/* So many are always free for what is on the screen. */
#define IMG_WORKERS_NOW 6
#define IMG_MAX_BYTES (12 * 1024 * 1024)
/* A leading '\x01' in the key asks for the small card version of the URL. */
#define IMG_CARD_MARK '\x01'
/* '\x02' does the same and keeps the file, so it is there at once next time. */
#define IMG_KEEP_MARK '\x02'
/* Older than this: shown at once, then downloaded again for the next time. */
#define IMG_KEEP_FRESH_SEC 86400
#ifndef IMG_KEEP_DIR
#define IMG_KEEP_DIR "/data/nuvio-rs/avatars"
#endif
/* All other pictures. Shown from here at once; a week or two later they are downloaded again.
 * Over the limit, the oldest go when the app starts. */
#ifndef IMG_CACHE_DIR
#define IMG_CACHE_DIR "/data/nuvio-rs/pictures"
#endif
#define IMG_CACHE_FRESH_SEC (7 * 86400)
#define IMG_CACHE_MAX (400LL * 1024 * 1024)
#define IMG_CACHE_LOW (300LL * 1024 * 1024)
#define IMG_CACHE_FILE_MAX (4 * 1024 * 1024)
#define IMG_CARD_MAX 640

typedef struct {
    char url[IMG_MAX_URL];
    int state; /* 0=free, 1=queued, 2=inflight */
    int later; /* not on the screen yet */
    uint64_t seq;
} ImgReq;

typedef struct {
    char url[IMG_MAX_URL];
    int w;
    int h;
    uint32_t *pixels; /* ownership transferred to caller on take */
    int result;       /* 0 ok, negative failure */
    uint64_t seq;
} ImgDone;

static pthread_mutex_t g_mu = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t g_cv = PTHREAD_COND_INITIALIZER;
static ImgReq g_reqs[IMG_QUEUE_CAP];
static ImgDone g_done[IMG_DONE_CAP];
static int g_workers = 0;
static uint64_t g_seq = 0;
/* Downloads: count, sum and longest in ms; pictures from the console; decoding: sum and longest. */
static int32_t g_stats[6];
int64_t nuvio_img_now_ms(void);

void nuvio_img_stats(int32_t *out) {
    pthread_mutex_lock(&g_mu);
    memcpy(out, g_stats, sizeof(g_stats));
    memset(g_stats, 0, sizeof(g_stats));
    pthread_mutex_unlock(&g_mu);
}

static int img_url_encode(const char *src, char *dst, size_t cap) {
    static const char hex[] = "0123456789ABCDEF";
    size_t n = 0;
    if (!src || !dst || cap < 4) return -1;
    for (const unsigned char *p = (const unsigned char *)src; *p; ++p) {
        unsigned char c = *p;
        int safe = (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') ||
                   (c >= '0' && c <= '9') || c == '-' || c == '_' ||
                   c == '.' || c == '~';
        size_t need = safe ? 1 : 3;
        if (n + need + 1 >= cap) return -1;
        if (safe) {
            dst[n++] = (char)c;
        } else {
            dst[n++] = '%';
            dst[n++] = hex[c >> 4];
            dst[n++] = hex[c & 15];
        }
    }
    dst[n] = 0;
    return 0;
}

static int img_fetch_http(const char *url, uint8_t **out_buf, size_t *out_len) {
    if (!url || !*url || !out_buf || !out_len) return -1;
    *out_buf = NULL;
    *out_len = 0;
    char enc[IMG_MAX_URL * 3];
    if (img_url_encode(url, enc, sizeof(enc)) != 0) return -2;
    char req[IMG_MAX_URL * 3 + 256];
    int rn = snprintf(req, sizeof(req),
                      "GET /fetch?url=%s HTTP/1.1\r\n"
                      "Host: 127.0.0.1\r\n"
                      "Connection: close\r\n\r\n",
                      enc);
    if (rn <= 0 || (size_t)rn >= sizeof(req)) return -3;

    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0) return -4;
    struct timeval tv;
    tv.tv_sec = 10;
    tv.tv_usec = 0;
    setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
    setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));
    struct sockaddr_in sa;
    memset(&sa, 0, sizeof(sa));
#ifndef __linux__
    sa.sin_len = sizeof(sa);
#endif
    sa.sin_family = AF_INET;
    sa.sin_port = htons(8787);
    sa.sin_addr.s_addr = htonl(0x7F000001u);
    if (connect(fd, (struct sockaddr *)&sa, sizeof(sa)) != 0) {
        close(fd);
        return -5;
    }
    size_t sent = 0;
    while (sent < (size_t)rn) {
        ssize_t n = send(fd, req + sent, (size_t)rn - sent, 0);
        if (n <= 0) { close(fd); return -6; }
        sent += (size_t)n;
    }
    size_t cap = 65536;
    size_t len = 0;
    uint8_t *buf = (uint8_t *)malloc(cap);
    if (!buf) { close(fd); return -7; }
    for (;;) {
        if (len == cap) {
            if (cap >= IMG_MAX_BYTES + 65536) break;
            size_t ncap = cap * 2;
            if (ncap > IMG_MAX_BYTES + 65536) ncap = IMG_MAX_BYTES + 65536;
            uint8_t *nb = (uint8_t *)realloc(buf, ncap);
            if (!nb) { free(buf); close(fd); return -8; }
            buf = nb;
            cap = ncap;
        }
        ssize_t n = recv(fd, buf + len, cap - len, 0);
        if (n <= 0) break;
        len += (size_t)n;
        if (len > IMG_MAX_BYTES + 65536) break;
    }
    close(fd);
    if (len < 16) { free(buf); return -9; }
    if (memcmp(buf, "HTTP/1.1 200", 12) != 0 && memcmp(buf, "HTTP/1.1 206", 12) != 0) {
        /* -14: the site does not have it. -10: it is busy or something went wrong, so try again. */
        int rc = memcmp(buf, "HTTP/1.1 404", 12) == 0 || memcmp(buf, "HTTP/1.1 410", 12) == 0 ? -14 : -10;
        free(buf);
        return rc;
    }
    uint8_t *hdr_end = NULL;
    for (size_t i = 0; i + 3 < len; ++i) {
        if (buf[i] == '\r' && buf[i + 1] == '\n' && buf[i + 2] == '\r' && buf[i + 3] == '\n') {
            hdr_end = buf + i + 4;
            break;
        }
    }
    if (!hdr_end) { free(buf); return -11; }
    size_t hlen = (size_t)(hdr_end - buf);
    size_t blen = len - hlen;
    if (blen == 0 || blen > IMG_MAX_BYTES) { free(buf); return -12; }
    uint8_t *body = (uint8_t *)malloc(blen);
    if (!body) { free(buf); return -13; }
    memcpy(body, hdr_end, blen);
    free(buf);
    *out_buf = body;
    *out_len = blen;
    return 0;
}

/* Kept pictures are named after a hash, never after the link. */
static uint64_t img_hash(const char *url) {
    uint64_t h = 1469598103934665603ULL;
    for (const unsigned char *p = (const unsigned char *)url; *p; ++p) h = (h ^ *p) * 1099511628211ULL;
    return h;
}

static void img_keep_path(const char *dir, const char *url, char *out, size_t cap, const char *end) {
    uint64_t h = img_hash(url);
    snprintf(out, cap, "%s/%016llx%s", dir, (unsigned long long)h, end);
}

static int img_keep_load(const char *dir, const char *url, uint8_t **out, size_t *out_len, int *old) {
    char path[128];
    struct stat st;
    img_keep_path(dir, url, path, sizeof(path), ".img");
    int fd = open(path, O_RDONLY);
    if (fd < 0) return -1;
    if (fstat(fd, &st) != 0 || st.st_size <= 0 || st.st_size > IMG_MAX_BYTES) {
        close(fd);
        return -1;
    }
    time_t age = time(NULL) - st.st_mtime;
    /* Not all of them on the same day. */
    time_t fresh = strcmp(dir, IMG_KEEP_DIR) == 0 ? IMG_KEEP_FRESH_SEC : IMG_CACHE_FRESH_SEC + (time_t)(img_hash(url) % 7) * 86400;
    *old = age < 0 || age > fresh;
    size_t len = (size_t)st.st_size, at = 0;
    uint8_t *buf = (uint8_t *)malloc(len);
    while (buf && at < len) {
        ssize_t n = read(fd, buf + at, len - at);
        if (n <= 0) break;
        at += (size_t)n;
    }
    close(fd);
    if (!buf || at != len) { free(buf); return -1; }
    *out = buf;
    *out_len = len;
    return 0;
}

static void img_keep_save(const char *dir, const char *url, const uint8_t *data, size_t len) {
    char path[128], tmp[128];
    img_keep_path(dir, url, path, sizeof(path), ".img");
    img_keep_path(dir, url, tmp, sizeof(tmp), ".new");
    (void)mkdir(dir, 0777);
    (void)chmod(dir, 0777); /* so it can be deleted over FTP */
    int fd = open(tmp, O_WRONLY | O_CREAT | O_TRUNC, 0666);
    if (fd < 0) return;
    size_t at = 0;
    while (at < len) {
        ssize_t n = write(fd, data + at, len - at);
        if (n <= 0) break;
        at += (size_t)n;
    }
    close(fd);
    if (at != len || rename(tmp, path) != 0) (void)unlink(tmp);
}

/* What is on the screen goes before what may come, and new before old. */
static int img_before(const ImgReq *a, const ImgReq *b) {
    return a->later != b->later ? !a->later : a->seq > b->seq;
}

typedef struct { time_t at; long long size; char name[32]; } ImgFile;

static int img_older(const void *a, const void *b) {
    time_t x = ((const ImgFile *)a)->at, y = ((const ImgFile *)b)->at;
    return x < y ? -1 : x > y;
}

/* Deletes the oldest pictures when there are too many, and what a power cut left behind. */
void nuvio_img_cache_trim(const char *dir, long long max, long long low) {
    DIR *d = opendir(dir);
    if (!d) return;
    size_t n = 0, cap = 0;
    long long total = 0;
    ImgFile *list = NULL;
    char path[192];
    struct dirent *e;
    while ((e = readdir(d)) != NULL) {
        size_t len = strlen(e->d_name);
        if (len != 20) continue; /* 16 digits and .img or .new: ours */
        snprintf(path, sizeof(path), "%s/%s", dir, e->d_name);
        if (strcmp(e->d_name + 16, ".new") == 0) { (void)unlink(path); continue; }
        struct stat st;
        if (strcmp(e->d_name + 16, ".img") != 0 || stat(path, &st) != 0) continue;
        if (n == cap) {
            size_t more = cap ? cap * 2 : 1024;
            ImgFile *nl = (ImgFile *)realloc(list, more * sizeof(*list));
            if (!nl) break;
            list = nl;
            cap = more;
        }
        list[n].at = st.st_mtime;
        list[n].size = (long long)st.st_size;
        snprintf(list[n].name, sizeof(list[n].name), "%s", e->d_name);
        total += list[n++].size;
    }
    closedir(d);
    if (total > max) {
        qsort(list, n, sizeof(*list), img_older);
        for (size_t i = 0; i < n && total > low; ++i) {
            snprintf(path, sizeof(path), "%s/%s", dir, list[i].name);
            if (unlink(path) == 0) total -= list[i].size;
        }
    }
    free(list);
}

static void *img_trim_main(void *arg) {
    (void)arg;
    nuvio_img_cache_trim(IMG_CACHE_DIR, IMG_CACHE_MAX, IMG_CACHE_LOW);
    return NULL;
}

static void *img_worker_main(void *arg) {
    (void)arg;
    for (;;) {
        char url[IMG_MAX_URL];
        int pick = -1;
        pthread_mutex_lock(&g_mu);
        for (;;) {
            int ahead = 0;
            for (int i = 0; i < IMG_QUEUE_CAP; ++i) ahead += g_reqs[i].state == 2 && g_reqs[i].later;
            /* Newest first: what is on screen now matters more than what scrolled away. */
            for (int i = 0; i < IMG_QUEUE_CAP; ++i)
                if (g_reqs[i].state == 1 && (!g_reqs[i].later || ahead < IMG_WORKERS - IMG_WORKERS_NOW) && (pick < 0 || img_before(&g_reqs[i], &g_reqs[pick]))) pick = i;
            if (pick >= 0) break;
            pthread_cond_wait(&g_cv, &g_mu);
        }
        g_reqs[pick].state = 2;
        memcpy(url, g_reqs[pick].url, sizeof(url));
        pthread_mutex_unlock(&g_mu);

        const char *dir = url[0] == IMG_KEEP_MARK ? IMG_KEEP_DIR : IMG_CACHE_DIR;
        int save = 0;
        int keep = url[0] == IMG_KEEP_MARK, card = keep || url[0] == IMG_CARD_MARK, kept = 0, old = 0;
        uint8_t *raw = NULL;
        size_t raw_len = 0;
        int w = 0, h = 0, rc;
        uint32_t *pixels = NULL;
        int max_w = card ? IMG_CARD_MAX : 1920, max_h = card ? IMG_CARD_MAX : 1080;
        if (img_keep_load(dir, url + card, &raw, &raw_len, &old) == 0) {
            kept = nuvio_image_decode_fit(raw, (int)raw_len, max_w, max_h, &w, &h, &pixels) == 0;
            free(raw);
            raw = NULL;
        }
        int64_t t0 = nuvio_img_now_ms();
        rc = kept ? 0 : img_fetch_http(url + card, &raw, &raw_len);
        int64_t t1 = nuvio_img_now_ms();
        if (rc == 0 && !kept) {
            rc = nuvio_image_decode_fit(raw, (int)raw_len, max_w, max_h, &w, &h, &pixels);
            if (rc != 0) rc -= 100; /* tells decode errors from download errors */
            else if (keep || raw_len <= IMG_CACHE_FILE_MAX) save = 1;
        }
        int64_t t2 = nuvio_img_now_ms();
        pthread_mutex_lock(&g_mu);
        if (kept) {
            g_stats[3]++;
        } else {
            g_stats[0]++;
            g_stats[1] += (int32_t)(t1 - t0);
            if (t1 - t0 > g_stats[2]) g_stats[2] = (int32_t)(t1 - t0);
            g_stats[4] += (int32_t)(t2 - t1);
            if (t2 - t1 > g_stats[5]) g_stats[5] = (int32_t)(t2 - t1);
        }
        int slot = 0;
        for (int i = 0; i < IMG_DONE_CAP; ++i) {
            if (g_done[i].url[0] == 0) { slot = i; break; }
            if (g_done[i].seq < g_done[slot].seq) slot = i;
        }
        if (g_done[slot].url[0] && g_done[slot].pixels) free(g_done[slot].pixels);
        memcpy(g_done[slot].url, url, sizeof(url));
        g_done[slot].w = w;
        g_done[slot].h = h;
        g_done[slot].pixels = pixels;
        g_done[slot].result = rc;
        g_done[slot].seq = ++g_seq;
        g_reqs[pick].state = 0;
        g_reqs[pick].url[0] = 0;
        /* A place for one that has to wait may be free now. */
        pthread_cond_signal(&g_cv);
        pthread_mutex_unlock(&g_mu);

        /* On the screen first, on the drive after. */
        if (save) img_keep_save(dir, url + card, raw, raw_len);
        if (!kept) free(raw);

        /* The kept file is only replaced by a picture that can be read. */
        if (kept && old) {
            raw = NULL;
            pixels = NULL;
            if (img_fetch_http(url + card, &raw, &raw_len) == 0) {
                if (nuvio_image_decode_fit(raw, (int)raw_len, IMG_CARD_MAX, IMG_CARD_MAX, &w, &h, &pixels) == 0) {
                    img_keep_save(dir, url + card, raw, raw_len);
                    free(pixels);
                }
                free(raw);
            }
        }
    }
    return NULL;
}

static int img_enqueue(const char *url, int later) {
    if (!url || !*url || strlen(url) >= IMG_MAX_URL - 4) return 0;
    const char *u = url + (url[0] == IMG_CARD_MARK || url[0] == IMG_KEEP_MARK);
    if (strncmp(u, "http://", 7) != 0 && strncmp(u, "https://", 8) != 0) return 0;
    pthread_mutex_lock(&g_mu);
    if (g_workers < IMG_WORKERS) {
        pthread_attr_t attr;
        pthread_attr_init(&attr);
        pthread_attr_setstacksize(&attr, 512 * 1024);
        pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED);
        pthread_t trim;
        if (g_workers == 0) (void)pthread_create(&trim, &attr, img_trim_main, NULL);
        while (g_workers < IMG_WORKERS) {
            pthread_t t;
            if (pthread_create(&t, &attr, img_worker_main, NULL) != 0) break;
            g_workers++;
        }
        pthread_attr_destroy(&attr);
        if (g_workers == 0) {
            pthread_mutex_unlock(&g_mu);
            return 0;
        }
    }
    int slot = -1, oldest = -1;
    for (int i = 0; i < IMG_QUEUE_CAP; ++i) {
        if (g_reqs[i].state == 0) {
            if (slot < 0) slot = i;
        } else if (strcmp(g_reqs[i].url, url) == 0) {
            if (!later) {
                g_reqs[i].seq = ++g_seq;
                g_reqs[i].later = 0;
                pthread_cond_signal(&g_cv);
            }
            pthread_mutex_unlock(&g_mu);
            return 1;
        } else if (g_reqs[i].state == 1 && (oldest < 0 || img_before(&g_reqs[oldest], &g_reqs[i]))) {
            oldest = i;
        }
    }
    for (int i = 0; i < IMG_DONE_CAP; ++i) {
        if (g_done[i].url[0] && strcmp(g_done[i].url, url) == 0) {
            pthread_mutex_unlock(&g_mu);
            return 1;
        }
    }
    /* Full: forget the oldest waiting request; it is asked for again if it comes back on screen. */
    if (slot < 0 && oldest >= 0 && (!later || g_reqs[oldest].later)) slot = oldest;
    if (slot < 0) {
        pthread_mutex_unlock(&g_mu);
        return 2; /* try again later */
    }
    snprintf(g_reqs[slot].url, sizeof(g_reqs[slot].url), "%s", url);
    g_reqs[slot].state = 1;
    g_reqs[slot].seq = ++g_seq;
    g_reqs[slot].later = later;
    pthread_cond_signal(&g_cv);
    pthread_mutex_unlock(&g_mu);
    return 1;
}

int nuvio_img_enqueue(const char *url) { return img_enqueue(url, 0); }

/* For pictures that will probably be on the screen soon: only with workers to spare. */
int nuvio_img_enqueue_later(const char *url) { return img_enqueue(url, 1); }

/* Take ownership of a finished image. Returns 1 when taken (result==0 means
 * pixels valid; result<0 means fetch/decode failed), 0 if not ready yet,
 * -1 when the request is gone (dropped from a full queue). */
int nuvio_img_take(const char *url, int *out_w, int *out_h,
                   uint32_t **out_pixels, int *out_result) {
    if (!url || !out_w || !out_h || !out_pixels) return 0;
    *out_w = *out_h = 0;
    *out_pixels = NULL;
    if (out_result) *out_result = -999;
    int ret = -1;
    pthread_mutex_lock(&g_mu);
    for (int i = 0; i < IMG_DONE_CAP; ++i) {
        if (g_done[i].url[0] && strcmp(g_done[i].url, url) == 0) {
            *out_w = g_done[i].w;
            *out_h = g_done[i].h;
            *out_pixels = g_done[i].pixels;
            if (out_result) *out_result = g_done[i].result;
            g_done[i].pixels = NULL;
            g_done[i].url[0] = 0;
            ret = 1;
            break;
        }
    }
    for (int i = 0; i < IMG_QUEUE_CAP && ret < 0; ++i)
        if (g_reqs[i].state != 0 && strcmp(g_reqs[i].url, url) == 0) ret = 0;
    pthread_mutex_unlock(&g_mu);
    return ret;
}

/* Clock for the retries in image.rs. */
int64_t nuvio_img_now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

int nuvio_img_is_known(const char *url) {
    if (!url) return 0;
    pthread_mutex_lock(&g_mu);
    int known = 0;
    for (int i = 0; i < IMG_QUEUE_CAP && !known; ++i)
        if (g_reqs[i].state != 0 && strcmp(g_reqs[i].url, url) == 0) known = 1;
    for (int i = 0; i < IMG_DONE_CAP && !known; ++i)
        if (g_done[i].url[0] && strcmp(g_done[i].url, url) == 0) known = 1;
    pthread_mutex_unlock(&g_mu);
    return known;
}
