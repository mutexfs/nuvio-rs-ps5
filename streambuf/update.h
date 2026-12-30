/* Updates Nuvio RS: gets the release, checks its signature, unpacks it next to
 * the app and puts it in place once the app is closed. Part of streambuf.c.
 *
 *   POST /update?version=0.14.8&current=0.14.7
 *        Starts. The app keeps this connection open: when it ends, the app is closed.
 *   GET  /update
 *        {"state":"download","percent":40,"version":"0.14.8","error":""}
 *
 *   POST /relaunch
 *        The app is about to close: open it again, after the update when there is one.
 *        The app keeps this connection open too.
 *
 *   POST /output?hdr=0
 *        Tells the console, from the next start on, that the app has no HDR. {"was":true}
 *
 * A release has two files: the zip, and <zip>.sig, which names the version, the
 * size and the SHA-256 of the zip and is signed. Nothing is unpacked before that
 * signature and the hash are right, and an older version is refused. */
#include <dirent.h>

#include "mbedtls/pk.h"
#include "mbedtls/sha256.h"
#ifndef UP_KEY_FILE
#define UP_KEY_FILE "update_key.h"
#endif
#include UP_KEY_FILE

#ifndef UP_BASE
#define UP_BASE   "https://github.com/mutexfs/nuvio-rs-ps5/releases/download/"
#endif
#ifndef UP_DIR
#define UP_DIR    "/data/nuvio-rs/update"
#endif
#ifndef UP_LINK
#define UP_LINK   "/user/app/PPSA98787/mount.lnk"
#endif
#ifndef UP_ROOT
#define UP_ROOT   "/data/"
#endif
#define UP_ID       "PPSA98787"
#define UP_MAX_ZIP  (128u * 1024u * 1024u)
#define UP_MAX_FILE (96u * 1024u * 1024u)
#define UP_FILES    64
#define UP_PIECE    (2 * 1024 * 1024)

static pthread_mutex_t g_up_mu = PTHREAD_MUTEX_INITIALIZER;
static struct {
    int busy, percent, holders;
    int waiters;  /* connections of /relaunch: the app is still open */
    int relaunch; /* 1 asked for, 2 a thread sees to it */
    char state[16], version[24], error[24];
} g_up = { .state = "idle" };

static void up_set(const char *state, int percent, const char *error) {
    pthread_mutex_lock(&g_up_mu);
    snprintf(g_up.state, sizeof(g_up.state), "%s", state);
    snprintf(g_up.error, sizeof(g_up.error), "%s", error);
    g_up.percent = percent;
    pthread_mutex_unlock(&g_up_mu);
}

static int up_app_open(void) {
    pthread_mutex_lock(&g_up_mu);
    int n = g_up.holders;
    pthread_mutex_unlock(&g_up_mu);
    return n > 0;
}

/* "1.2.3" as one number, -1 when it is anything else. */
static long long up_version(const char *s) {
    long long v = 0;
    for (int part = 0; part < 3; part++) {
        int digits = 0;
        long n = 0;
        while (*s >= '0' && *s <= '9' && digits < 5) { n = n * 10 + (*s++ - '0'); digits++; }
        if (!digits || *s != (part < 2 ? '.' : '\0')) return -1;
        s++;
        v = v * 100000 + n;
    }
    return v;
}

/* ---- download ---- */
typedef struct { Sink k; uint8_t *data; size_t len; } UpSink;
static uint8_t *up_at(Sink *k, size_t off, size_t *room) {
    UpSink *u = (UpSink *)k;
    *room = off < u->len ? u->len - off : 0;
    return u->data + off;
}
static void up_progress(Sink *k, size_t have) { (void)k; (void)have; }
static int up_drop(Sink *k, size_t left) { (void)k; (void)left; return 0; }

static uint8_t *up_get(const char *url, size_t max, size_t *len, int show) {
    ParsedUrl *u = (ParsedUrl *)malloc(sizeof(*u));
    MetaInfo *m = (MetaInfo *)malloc(sizeof(*m));
    uint8_t *data = NULL;
    int ok = 0;
    if (u && m && parse_url(url, u) == 0 && probe_upstream(u, m) == 0 && m->total_size > 0 && (uint64_t)m->total_size <= max)
        data = (uint8_t *)malloc((size_t)m->total_size + 1);
    if (data) {
        int64_t at = 0, total = m->total_size;
        ok = 1;
        while (ok && at < total) {
            int64_t end = at + UP_PIECE - 1 < total - 1 ? at + UP_PIECE - 1 : total - 1;
            UpSink s = { { up_at, up_progress, up_drop }, data + at, (size_t)(end - at + 1) };
            int got = 0;
            for (int tries = 0; tries < 6 && !got && !g_stop && (!show || up_app_open()); tries++) {
                if (tries) { struct timespec w = { tries, 0 }; nanosleep(&w, NULL); }
                got = fetch_range(u, at, end, &s.k) == 0;
            }
            ok = got;
            at = end + 1;
            if (ok && show) up_set("download", (int)(at * 100 / total), "");
        }
        data[total] = 0;
        *len = (size_t)total;
    }
    free(u);
    free(m);
    if (!ok) { free(data); data = NULL; }
    return data;
}

/* ---- signature ---- */
static int up_sha_file(const char *path, unsigned char out[32]) {
    int fd = open(path, O_RDONLY);
    if (fd < 0) return -1;
    static const size_t cap = 256 * 1024;
    unsigned char *b = (unsigned char *)malloc(cap);
    mbedtls_sha256_context c;
    mbedtls_sha256_init(&c);
    int bad = !b || mbedtls_sha256_starts(&c, 0) != 0;
    ssize_t n = 0;
    while (!bad && (n = read(fd, b, cap)) > 0) bad = mbedtls_sha256_update(&c, b, (size_t)n) != 0;
    if (bad || n < 0 || mbedtls_sha256_finish(&c, out) != 0) bad = 1;
    mbedtls_sha256_free(&c);
    free(b);
    close(fd);
    return bad ? -1 : 0;
}

static size_t up_unhex(const char *s, unsigned char *out, size_t cap) {
    size_t n = 0;
    while (n < cap && hex_val(s[0]) >= 0 && hex_val(s[1]) >= 0) {
        out[n++] = (unsigned char)(hex_val(s[0]) << 4 | hex_val(s[1]));
        s += 2;
    }
    return *s == '\n' || *s == '\r' || *s == '\0' ? n : 0;
}

/* The text: "nuvio-rs-update 1\nversion V\nsize N\nsha256 H\n", then "sig S\n" over everything before it. */
static int up_check_sig(const char *text, const char *version, size_t *size, unsigned char sha[32]) {
    const char *sig = strstr(text, "\nsig ");
    if (!sig) return -1;
    sig++;
    unsigned char raw[160], hash[32];
    size_t n = up_unhex(sig + 4, raw, sizeof(raw));
    mbedtls_pk_context pk;
    mbedtls_pk_init(&pk);
    int ok = n > 0 && mbedtls_sha256((const unsigned char *)text, (size_t)(sig - text), hash, 0) == 0 &&
             mbedtls_pk_parse_public_key(&pk, g_update_key, sizeof(g_update_key)) == 0 &&
             mbedtls_pk_verify(&pk, MBEDTLS_MD_SHA256, hash, sizeof(hash), raw, n) == 0;
    mbedtls_pk_free(&pk);
    if (!ok) return -1;
    char named[24], hex[80];
    unsigned long long bytes = 0;
    if (sscanf(text, "nuvio-rs-update 1\nversion %23s\nsize %llu\nsha256 %79s\n", named, &bytes, hex) != 3) return -1;
    if (strcmp(named, version) != 0 || bytes == 0 || bytes > UP_MAX_ZIP || up_unhex(hex, sha, 32) != 32) return -1;
    *size = (size_t)bytes;
    return 0;
}

/* ---- unpacking: only what a normal zip needs (stored and deflate) ---- */
typedef struct { const uint8_t *in, *end; uint32_t bits; int have, bad; uint8_t *out; size_t len, cap; } Inf;
typedef struct { uint16_t count[16], sym[288]; } Huff;

static uint32_t inf_bits(Inf *s, int n) {
    while (s->have < n) {
        if (s->in >= s->end) { s->bad = 1; return 0; }
        s->bits |= (uint32_t)*s->in++ << s->have;
        s->have += 8;
    }
    uint32_t v = s->bits & ((1u << n) - 1u);
    s->bits >>= n;
    s->have -= n;
    return v;
}

static int inf_make(Huff *h, const uint8_t *len, int n) {
    uint16_t at[16];
    int left = 1;
    memset(h->count, 0, sizeof(h->count));
    for (int i = 0; i < n; i++) h->count[len[i]]++;
    h->count[0] = 0;
    for (int i = 1; i < 16; i++) { left = left * 2 - h->count[i]; if (left < 0) return -1; }
    at[1] = 0;
    for (int i = 1; i < 15; i++) at[i + 1] = (uint16_t)(at[i] + h->count[i]);
    for (int i = 0; i < n; i++) if (len[i]) h->sym[at[len[i]]++] = (uint16_t)i;
    return 0;
}

static int inf_sym(Inf *s, const Huff *h) {
    int code = 0, first = 0, index = 0;
    for (int len = 1; len < 16; len++) {
        code |= (int)inf_bits(s, 1);
        if (s->bad) return -1;
        int count = h->count[len];
        if (code - count < first) return h->sym[index + (code - first)];
        index += count;
        first = (first + count) << 1;
        code <<= 1;
    }
    return -1;
}

static int inf_codes(Inf *s, const Huff *lit, const Huff *dist) {
    static const uint16_t lb[29] = {3,4,5,6,7,8,9,10,11,13,15,17,19,23,27,31,35,43,51,59,67,83,99,115,131,163,195,227,258};
    static const uint8_t  lx[29] = {0,0,0,0,0,0,0,0,1,1,1,1,2,2,2,2,3,3,3,3,4,4,4,4,5,5,5,5,0};
    static const uint16_t db[30] = {1,2,3,4,5,7,9,13,17,25,33,49,65,97,129,193,257,385,513,769,1025,1537,2049,3073,4097,6145,8193,12289,16385,24577};
    static const uint8_t  dx[30] = {0,0,0,0,1,1,2,2,3,3,4,4,5,5,6,6,7,7,8,8,9,9,10,10,11,11,12,12,13,13};
    for (;;) {
        int c = inf_sym(s, lit);
        if (c < 0) return -1;
        if (c == 256) return 0;
        if (c < 256) {
            if (s->len >= s->cap) return -1;
            s->out[s->len++] = (uint8_t)c;
            continue;
        }
        if (c > 285) return -1;
        size_t n = lb[c - 257] + inf_bits(s, lx[c - 257]);
        int d = inf_sym(s, dist);
        if (d < 0 || d > 29) return -1;
        size_t back = db[d] + inf_bits(s, dx[d]);
        if (s->bad || back > s->len || n > s->cap - s->len) return -1;
        for (; n; n--, s->len++) s->out[s->len] = s->out[s->len - back];
    }
}

static int inf_run(const uint8_t *in, size_t in_len, uint8_t *out, size_t out_len) {
    Inf s = { in, in + in_len, 0, 0, 0, out, 0, out_len };
    Huff lit, dist;
    uint8_t len[320];
    int last;
    do {
        last = (int)inf_bits(&s, 1);
        int type = (int)inf_bits(&s, 2);
        if (s.bad) return -1;
        if (type == 0) {
            s.bits = 0;
            s.have = 0;
            if (s.end - s.in < 4) return -1;
            size_t n = (size_t)(s.in[0] | s.in[1] << 8);
            if ((n ^ 0xFFFFu) != (size_t)(s.in[2] | s.in[3] << 8)) return -1;
            s.in += 4;
            if ((size_t)(s.end - s.in) < n || n > s.cap - s.len) return -1;
            memcpy(s.out + s.len, s.in, n);
            s.in += n;
            s.len += n;
        } else if (type == 1) {
            for (int i = 0; i < 288; i++) len[i] = i < 144 ? 8 : i < 256 ? 9 : i < 280 ? 7 : 8;
            if (inf_make(&lit, len, 288) != 0) return -1;
            memset(len, 5, 30);
            if (inf_make(&dist, len, 30) != 0 || inf_codes(&s, &lit, &dist) != 0) return -1;
        } else if (type == 2) {
            static const uint8_t order[19] = {16,17,18,0,8,7,9,6,10,5,11,4,12,3,13,2,14,1,15};
            int nl = (int)inf_bits(&s, 5) + 257, nd = (int)inf_bits(&s, 5) + 1, nc = (int)inf_bits(&s, 4) + 4;
            if (s.bad || nl > 286 || nd > 30) return -1;
            memset(len, 0, sizeof(len));
            for (int i = 0; i < nc; i++) len[order[i]] = (uint8_t)inf_bits(&s, 3);
            if (s.bad || inf_make(&lit, len, 19) != 0) return -1;
            uint8_t all[320] = {0};
            for (int i = 0; i < nl + nd;) {
                int c = inf_sym(&s, &lit), rep = 0;
                uint8_t v = 0;
                if (c < 0) return -1;
                if (c < 16) { all[i++] = (uint8_t)c; continue; }
                if (c == 16) { if (!i) return -1; v = all[i - 1]; rep = 3 + (int)inf_bits(&s, 2); }
                else if (c == 17) rep = 3 + (int)inf_bits(&s, 3);
                else rep = 11 + (int)inf_bits(&s, 7);
                if (s.bad || i + rep > nl + nd) return -1;
                while (rep--) all[i++] = v;
            }
            if (inf_make(&lit, all, nl) != 0 || inf_make(&dist, all + nl, nd) != 0 || inf_codes(&s, &lit, &dist) != 0) return -1;
        } else {
            return -1;
        }
    } while (!last);
    return s.len == out_len ? 0 : -1;
}

static uint32_t up_crc(const uint8_t *p, size_t n) {
    uint32_t t[256], c = 0xFFFFFFFFu;
    for (uint32_t i = 0; i < 256; i++) {
        uint32_t v = i;
        for (int k = 0; k < 8; k++) v = v & 1 ? 0xEDB88320u ^ (v >> 1) : v >> 1;
        t[i] = v;
    }
    while (n--) c = t[(c ^ *p++) & 255] ^ (c >> 8);
    return ~c;
}

static uint32_t le(const uint8_t *p, int n) {
    uint32_t v = 0;
    while (n--) v = v << 8 | p[n];
    return v;
}

/* A plain relative name: "assets/x.elf". */
static int up_name_ok(const char *s) {
    if (!*s || *s == '/' || *s == '.' || strlen(s) > 120) return 0;
    for (const char *p = s; *p; p++) {
        if (!isalnum((unsigned char)*p) && !strchr("._-/", *p)) return 0;
        if (*p == '/' && (p[1] == '.' || p[1] == '/' || !p[1])) return 0;
    }
    return 1;
}

static int up_write(const char *path, const uint8_t *b, size_t n) {
    int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0777);
    if (fd < 0) return -1;
    size_t at = 0;
    while (at < n) {
        ssize_t w = write(fd, b + at, n - at);
        if (w <= 0) break;
        at += (size_t)w;
    }
    int bad = at != n || fsync(fd) != 0;
    if (close(fd) != 0) bad = 1;
    return bad ? -1 : 0;
}

/* Makes the folders above a file. */
static void up_dirs(const char *path) {
    char p[512];
    snprintf(p, sizeof(p), "%s", path);
    for (char *s = p + 1; *s; s++)
        if (*s == '/') { *s = 0; mkdir(p, 0777); *s = '/'; }
}

/* Empties a folder of the updater, and only that. */
static void up_clear(const char *dir, int depth) {
    if (depth > 4 || strncmp(dir, UP_DIR "/", sizeof(UP_DIR)) != 0) return;
    DIR *d = opendir(dir);
    if (!d) return;
    struct dirent *e;
    while ((e = readdir(d))) {
        if (strcmp(e->d_name, ".") == 0 || strcmp(e->d_name, "..") == 0) continue;
        char p[512];
        struct stat st;
        if (snprintf(p, sizeof(p), "%s/%s", dir, e->d_name) >= (int)sizeof(p) || lstat(p, &st) != 0) continue;
        if (S_ISDIR(st.st_mode)) up_clear(p, depth + 1);
        else unlink(p);
    }
    closedir(d);
    rmdir(dir);
}

typedef struct { int n; char name[UP_FILES][128]; } UpList;

/* Unpacks the app's folder from the zip to UP_DIR/new. */
static int up_unpack(const uint8_t *z, size_t len, UpList *list) {
    list->n = 0;
    if (len < 22) return -1;
    size_t e = len - 22;
    while (e > 0 && len - e < 70000 && le(z + e, 4) != 0x06054b50u) e--;
    if (le(z + e, 4) != 0x06054b50u) return -1;
    size_t count = le(z + e + 10, 2), at = le(z + e + 16, 4);
    for (size_t i = 0; i < count; i++) {
        if (at > len || len - at < 46 || le(z + at, 4) != 0x02014b50u) return -1;
        const uint8_t *c = z + at;
        uint32_t method = le(c + 10, 2), crc = le(c + 16, 4), packed = le(c + 20, 4), size = le(c + 24, 4);
        size_t nl = le(c + 28, 2), xl = le(c + 30, 2), cl = le(c + 32, 2), off = le(c + 42, 4);
        if (len - at - 46 < nl) return -1;
        char name[256];
        snprintf(name, sizeof(name), "%.*s", (int)(nl < 255 ? nl : 255), (const char *)c + 46);
        at += 46 + nl + xl + cl;
        if (strncmp(name, UP_ID "/", sizeof(UP_ID)) != 0 || !nl || name[strlen(name) - 1] == '/') continue;
        const char *rel = name + sizeof(UP_ID);
        if (!up_name_ok(rel) || list->n >= UP_FILES || size > UP_MAX_FILE) return -1;
        if (off > len || len - off < 30 || le(z + off, 4) != 0x04034b50u) return -1;
        size_t body = off + 30 + le(z + off + 26, 2) + le(z + off + 28, 2);
        if (body > len || len - body < packed) return -1;
        uint8_t *out = (uint8_t *)malloc((size_t)size + 1);
        if (!out) return -1;
        int ok = method == 0 ? packed == size : method == 8 && inf_run(z + body, packed, out, size) == 0;
        if (ok && method == 0) memcpy(out, z + body, size);
        char path[512];
        snprintf(path, sizeof(path), UP_DIR "/new/%s", rel);
        up_dirs(path);
        ok = ok && up_crc(out, size) == crc && up_write(path, out, size) == 0;
        free(out);
        if (!ok) { sb_log("update: '%s' could not be unpacked", rel); return -1; }
        snprintf(list->name[list->n++], sizeof(list->name[0]), "%s", rel);
        up_set("unpack", (int)((i + 1) * 100 / count), "");
    }
    static const char *need[] = { "eboot.bin", "sce_module/libc.prx", "sce_sys/param.json", "assets/ps5-streambuf.elf", "assets/ps5-usenet.elf" };
    for (size_t k = 0; k < sizeof(need) / sizeof(need[0]); k++) {
        int found = 0;
        for (int i = 0; i < list->n; i++) found |= strcmp(list->name[i], need[k]) == 0;
        if (!found) { sb_log("update: '%s' is not in the zip", need[k]); return -1; }
    }
    return 0;
}

/* ---- putting it in place ---- */

/* Where the app is on the disk. Only a plain folder on the console's own drive is updated. */
static int up_app_dir(char *out, size_t cap) {
    char b[300] = {0};
    int fd = open(UP_LINK, O_RDONLY);
    if (fd < 0) return -1;
    ssize_t n = read(fd, b, sizeof(b) - 1);
    close(fd);
    while (n > 0 && (b[n - 1] == '\n' || b[n - 1] == '\r' || b[n - 1] == '/' || b[n - 1] == '\0')) b[--n] = 0;
    size_t id = sizeof(UP_ID);
    char eboot[400];
    struct stat st, mine;
    if (n <= (ssize_t)id || strncmp(b, UP_ROOT, sizeof(UP_ROOT) - 1) != 0 || strstr(b, "..") || strcmp(b + n - id, "/" UP_ID) != 0) return -1;
    snprintf(eboot, sizeof(eboot), "%s/eboot.bin", b);
    mkdir(UP_DIR, 0777);
    if (lstat(b, &st) != 0 || !S_ISDIR(st.st_mode) || stat(eboot, &st) != 0 || stat(UP_DIR, &mine) != 0 || st.st_dev != mine.st_dev) return -1;
    snprintf(out, cap, "%s", b);
    return 0;
}

static int up_copy(const char *from, const char *to) {
    struct stat st;
    int fd = open(from, O_RDONLY);
    if (fd < 0) return -1;
    uint8_t *b = fstat(fd, &st) == 0 && st.st_size >= 0 && (uint64_t)st.st_size <= UP_MAX_FILE ? (uint8_t *)malloc((size_t)st.st_size + 1) : NULL;
    size_t at = 0;
    ssize_t n = 0;
    while (b && at < (size_t)st.st_size && (n = read(fd, b + at, (size_t)st.st_size - at)) > 0) at += (size_t)n;
    int bad = !b || at != (size_t)st.st_size;
    close(fd);
    if (!bad) { up_dirs(to); bad = up_write(to, b, at) != 0; }
    free(b);
    return bad ? -1 : 0;
}

/* The console sends HDR for as long as an app is open that says it can do HDR, the
 * menus too. That is one bit of a number in param.json, read when the app starts.
 * want: 1 or 0, or -1 to only look. Returns what it was, or -1. */
#define UP_HDR_BIT 0x20000000ul
static int up_hdr(const char *app, int want) {
    char path[600], fresh[610], *b = NULL, *out = NULL;
    struct stat st;
    int was = -1;
    snprintf(path, sizeof(path), "%s/sce_sys/param.json", app);
    snprintf(fresh, sizeof(fresh), "%s.new", path);
    int fd = open(path, O_RDONLY);
    if (fd < 0) return -1;
    if (fstat(fd, &st) == 0 && st.st_size > 0 && st.st_size < 65536 && (b = (char *)malloc((size_t)st.st_size + 1)) != NULL &&
        read(fd, b, (size_t)st.st_size) == (ssize_t)st.st_size) {
        b[st.st_size] = 0;
        static const char key[] = "\"attribute\"";
        char *p = strstr(b, key), *end = NULL;
        if (p && strlen(b) == (size_t)st.st_size) {
            p += sizeof(key) - 1;
            while (*p == ' ' || *p == '\t') p++;
            if (*p == ':') p++; else p = NULL;
            while (p && (*p == ' ' || *p == '\t')) p++;
        }
        unsigned long v = p && *p >= '0' && *p <= '9' ? strtoul(p, &end, 10) : 0;
        if (end && v <= 0xfffffffful) {
            was = (v & UP_HDR_BIT) != 0;
            if (want >= 0 && want != was) {
                size_t cap = (size_t)st.st_size + 16;
                out = (char *)malloc(cap);
                int n = out ? snprintf(out, cap, "%.*s%lu%s", (int)(p - b), b, v ^ UP_HDR_BIT, end) : -1;
                if (n <= 0 || (size_t)n >= cap || up_write(fresh, (const uint8_t *)out, (size_t)n) != 0 || rename(fresh, path) != 0) {
                    (void)unlink(fresh);
                    was = -1;
                }
            }
        }
    }
    close(fd);
    free(b);
    free(out);
    return was;
}

static void handle_output(int cfd, const char *method, const char *query) {
    char app[300], hdr[4] = {0};
    int was = -1;
    (void)get_query_param(query, "hdr", hdr, sizeof(hdr));
    if (strcmp(method, "POST") == 0 && peer_is_loopback(cfd) && (strcmp(hdr, "0") == 0 || strcmp(hdr, "1") == 0)) {
        pthread_mutex_lock(&g_up_mu); /* not while an update replaces the same file */
        if (!g_up.busy && up_app_dir(app, sizeof(app)) == 0) was = up_hdr(app, hdr[0] - '0');
        pthread_mutex_unlock(&g_up_mu);
        sb_log("output: hdr=%s was=%d", hdr, was);
    }
    if (was < 0) send_json(cfd, 409, "Conflict", "{\"error\":\"not changed\"}");
    else send_json(cfd, 200, "OK", was ? "{\"was\":true}" : "{\"was\":false}");
    close(cfd);
}

/* Every file of the old version is copied first. Each new one then replaces its
 * old one in a single step, the program itself last. */
static int up_swap(const char *app, const UpList *list) {
    unsigned char a[32], b[32];
    char now[600], fresh[512], old[512];
    int change[UP_FILES] = {0}, had[UP_FILES] = {0}, done = 0, bad = 0;
    const int hdr = up_hdr(app, -1);
    up_clear(UP_DIR "/old", 0);
    for (int i = 0; i < list->n && !bad; i++) {
        snprintf(now, sizeof(now), "%s/%s", app, list->name[i]);
        snprintf(fresh, sizeof(fresh), UP_DIR "/new/%s", list->name[i]);
        snprintf(old, sizeof(old), UP_DIR "/old/%s", list->name[i]);
        had[i] = access(now, F_OK) == 0;
        if (up_sha_file(fresh, a) != 0) bad = 1;
        else if (had[i] && up_sha_file(now, b) == 0 && memcmp(a, b, 32) == 0) continue;
        else if (had[i] && up_copy(now, old) != 0) bad = 1;
        change[i] = 1;
    }
    if (bad) return -1;
    int order[UP_FILES], n = 0;
    for (int last = 0; last < 2; last++)
        for (int i = 0; i < list->n; i++)
            if (change[i] && (strcmp(list->name[i], "eboot.bin") == 0) == last) order[n++] = i;
    for (; done < n; done++) {
        const char *f = list->name[order[done]];
        snprintf(now, sizeof(now), "%s/%s", app, f);
        snprintf(fresh, sizeof(fresh), UP_DIR "/new/%s", f);
        up_dirs(now);
        if (rename(fresh, now) != 0) { sb_log("update: '%s' could not be replaced errno=%d", f, errno); break; }
    }
    if (done == n) {
        if (hdr == 0) (void)up_hdr(app, 0); /* "SDR only" stays */
        sb_log("update: %d files replaced", n);
        return 0;
    }
    for (int k = done - 1; k >= 0; k--) { /* back to how it was */
        const char *f = list->name[order[k]];
        snprintf(now, sizeof(now), "%s/%s", app, f);
        snprintf(old, sizeof(old), UP_DIR "/old/%s", f);
        if (had[order[k]] ? up_copy(old, fresh) != 0 || rename(fresh, now) != 0 : unlink(now) != 0) sb_log("update: '%s' could not be put back", f);
    }
    return -1;
}

static const char *up_run(const char *version) {
    char app[300], url[512];
    if (up_app_dir(app, sizeof(app)) != 0) return "place";
    up_clear(UP_DIR "/new", 0);
    snprintf(url, sizeof(url), UP_BASE "v%s/Nuvio-RS-PS5-v%s.zip.sig", version, version);
    size_t len = 0, want = 0;
    unsigned char sha[32], got[32];
    char *text = (char *)up_get(url, 4096, &len, 0);
    if (!text) return "unsigned";
    int signed_ok = strlen(text) == len && up_check_sig(text, version, &want, sha) == 0;
    free(text);
    if (!signed_ok) return "signature";
    url[strlen(url) - 4] = 0;
    uint8_t *zip = up_get(url, UP_MAX_ZIP, &len, 1);
    if (!zip) return "download";
    up_set("check", 100, "");
    UpList *list = (UpList *)calloc(1, sizeof(*list));
    const char *err = NULL;
    if (len != want || mbedtls_sha256(zip, len, got, 0) != 0 || memcmp(got, sha, 32) != 0) err = "signature";
    else if (!list || up_unpack(zip, len, list) != 0) err = "unpack";
    free(zip);
    if (!err) {
        up_set("ready", 100, "");
        sb_log("update: %s is ready, waiting for the app to close", version);
        struct timespec w = { 0, 300000000L };
        while (up_app_open() && !g_stop) nanosleep(&w, NULL);
        if (g_stop) err = "stopped";
        else {
            up_set("install", 100, "");
            struct timespec s = { 1, 500000000L };
            nanosleep(&s, NULL);
            if (up_swap(app, list) != 0) err = "swap";
        }
    }
    free(list);
    up_clear(UP_DIR "/new", 0);
    return err;
}

/* Opens the app. The system's functions are looked up here and not linked, so a console
 * without them only loses this and not the whole helper. */
#ifdef UP_TEST_LAUNCH
static int up_launch(void) {
    FILE *f = fopen(UP_TEST_LAUNCH, "a");
    if (!f) return -1;
    fputs("open\n", f);
    return fclose(f);
}
#else
int sceKernelLoadStartModule(const char *path, size_t args, const void *argp, uint32_t flags, void *opt, int *res);
int sceKernelDlsym(int handle, const char *name, void **out);

typedef struct {
    uint32_t size, user, opt;
    uint64_t crash_report;
    uint32_t check_flag;
} UpLaunch;

static void *up_sym(int lib, const char *name) {
    void *p = NULL;
    if (lib <= 0 || sceKernelDlsym(lib, name, &p) != 0) p = NULL;
    if (!p) sb_log("relaunch: no %s (lib 0x%x)", name, (unsigned)lib);
    return p;
}

static int up_launch(void) {
    int sys = sceKernelLoadStartModule("/system/common/lib/libSceSystemService.sprx", 0, NULL, 0, NULL, NULL);
    int usr = sceKernelLoadStartModule("/system/common/lib/libSceUserService.sprx", 0, NULL, 0, NULL, NULL);
    int (*running)(void), (*title)(int, char *), (*init)(void *), (*user)(uint32_t *), (*launch)(const char *, char **, UpLaunch *);
    *(void **)&running = up_sym(sys, "sceSystemServiceGetAppIdOfRunningBigApp");
    *(void **)&title = up_sym(sys, "sceSystemServiceGetAppTitleId");
    *(void **)&launch = up_sym(sys, "sceSystemServiceLaunchApp");
    *(void **)&init = up_sym(usr, "sceUserServiceInitialize");
    *(void **)&user = up_sym(usr, "sceUserServiceGetForegroundUser");
    if (!running || !title || !launch || !init || !user) return -1;
    /* The app may still be closing. Something else that was opened meanwhile is left alone. */
    for (int i = 0; ; i++) {
        char id[32] = {0};
        int app = running();
        if (app <= 0) break;
        (void)title(app, id);
        if (strcmp(id, UP_ID) != 0 || i >= 20 || g_stop) { sb_log("relaunch: %s is open", id); return -1; }
        struct timespec w = { 0, 500000000L };
        nanosleep(&w, NULL);
    }
    UpLaunch c;
    memset(&c, 0, sizeof(c));
    c.size = sizeof(c);
    (void)init(NULL);
    int rc = user(&c.user);
    if (rc != 0) { sb_log("relaunch: no user 0x%x", (unsigned)rc); return -1; }
    char *argv[] = { NULL };
    rc = launch(UP_ID, argv, &c);
    sb_log("relaunch: 0x%x", (unsigned)rc);
    return rc < 0 ? -1 : 0;
}
#endif

static void *up_relaunch_thread(void *arg) {
    (void)arg;
    for (;;) {
        pthread_mutex_lock(&g_up_mu);
        int open = g_up.waiters + g_up.holders;
        pthread_mutex_unlock(&g_up_mu);
        if (!open || g_stop) break;
        struct timespec w = { 0, 200000000L };
        nanosleep(&w, NULL);
    }
    struct timespec s = { 1, 500000000L };
    if (!g_stop) nanosleep(&s, NULL);
    pthread_mutex_lock(&g_up_mu);
    /* Said once: a version that is still the old one does not go round in circles. */
    if (!g_up.busy) snprintf(g_up.state, sizeof(g_up.state), "idle");
    pthread_mutex_unlock(&g_up_mu);
    if (!g_stop) (void)up_launch();
    pthread_mutex_lock(&g_up_mu);
    g_up.relaunch = 0;
    pthread_mutex_unlock(&g_up_mu);
    return NULL;
}

static void *up_thread(void *arg) {
    (void)arg;
    char v[24];
    pthread_mutex_lock(&g_up_mu);
    snprintf(v, sizeof(v), "%s", g_up.version);
    pthread_mutex_unlock(&g_up_mu);
    const char *err = up_run(v);
    sb_log("update: %s %s", v, err ? err : "installed");
    up_set(err ? "failed" : "done", err ? 0 : 100, err ? err : "");
    pthread_mutex_lock(&g_up_mu);
    g_up.busy = 0;
    /* It failed and the old version was opened again already: that one just goes on. */
    if (err && g_up.waiters > 0 && g_up.relaunch == 1) g_up.relaunch = 0;
    int again = g_up.relaunch == 1;
    if (again) g_up.relaunch = 2;
    pthread_mutex_unlock(&g_up_mu);
    if (again) (void)up_relaunch_thread(NULL);
    return NULL;
}

/* Until the app is gone: its end of the connection closes with it. */
static void up_hold(int cfd) {
    char b[16];
    for (;;) {
        ssize_t n = recv(cfd, b, sizeof(b), 0);
        if (n > 0 || (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR) && !g_stop)) continue;
        break;
    }
}

static void handle_relaunch(int cfd, const char *method) {
    if (strcmp(method, "POST") != 0 || !peer_is_loopback(cfd)) {
        send_json(cfd, 400, "Bad Request", "{\"error\":\"not possible\"}");
        close(cfd);
        return;
    }
    pthread_mutex_lock(&g_up_mu);
    g_up.waiters++;
    int start = !g_up.busy && g_up.relaunch != 2;
    if (g_up.relaunch != 2) g_up.relaunch = start ? 2 : 1;
    pthread_mutex_unlock(&g_up_mu);
    int ok = 1;
    if (start && spawn_detached(up_relaunch_thread, NULL) != 0) {
        ok = 0;
        pthread_mutex_lock(&g_up_mu);
        g_up.relaunch = 0;
        pthread_mutex_unlock(&g_up_mu);
    }
    if (ok) send_json(cfd, 200, "OK", "{\"ok\":true}");
    else send_json(cfd, 500, "Error", "{\"error\":\"not possible\"}");
    if (ok) up_hold(cfd);
    pthread_mutex_lock(&g_up_mu);
    g_up.waiters--;
    pthread_mutex_unlock(&g_up_mu);
    close(cfd);
}

static void handle_update(int cfd, const char *method, const char *query) {
    char body[200], version[24] = {0}, current[24] = {0};
    if (strcmp(method, "GET") == 0) {
        pthread_mutex_lock(&g_up_mu);
        snprintf(body, sizeof(body), "{\"state\":\"%s\",\"percent\":%d,\"version\":\"%s\",\"error\":\"%s\"}", g_up.state, g_up.percent, g_up.version, g_up.error);
        pthread_mutex_unlock(&g_up_mu);
        send_json(cfd, 200, "OK", body);
        close(cfd);
        return;
    }
    (void)get_query_param(query, "version", version, sizeof(version));
    (void)get_query_param(query, "current", current, sizeof(current));
    if (strcmp(method, "POST") != 0 || !peer_is_loopback(cfd) || up_version(current) < 0 || up_version(version) <= up_version(current)) {
        send_json(cfd, 400, "Bad Request", "{\"error\":\"not a newer version\"}");
        close(cfd);
        return;
    }
    pthread_mutex_lock(&g_up_mu);
    int start = !g_up.busy;
    g_up.holders++;
    if (start) {
        g_up.busy = 1;
        g_up.percent = 0;
        g_up.error[0] = 0;
        snprintf(g_up.state, sizeof(g_up.state), "download");
        snprintf(g_up.version, sizeof(g_up.version), "%s", version);
    }
    pthread_mutex_unlock(&g_up_mu);
    if (start && spawn_detached(up_thread, NULL) != 0) {
        up_set("failed", 0, "stopped");
        pthread_mutex_lock(&g_up_mu);
        g_up.busy = 0;
        pthread_mutex_unlock(&g_up_mu);
    }
    send_json(cfd, 200, "OK", "{\"ok\":true}");
    up_hold(cfd);
    pthread_mutex_lock(&g_up_mu);
    g_up.holders--;
    pthread_mutex_unlock(&g_up_mu);
    close(cfd);
}