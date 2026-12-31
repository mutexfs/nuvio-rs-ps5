/* Crisp TrueType text renderer for Nuvio RS (stb_truetype + embedded Inter).
 * Pure C, no PS5 dependencies; linked by both the PS5 app and host-check. */
#include <stdint.h>
#include <stddef.h>
#include <stdlib.h>
#include <string.h>

static float nuvio_stb_sqrt(float x) { return x > 0.0f ? __builtin_sqrtf(x) : 0.0f; }
static float nuvio_stb_fabs(float x) { return __builtin_fabsf(x); }
static float nuvio_stb_fmod(float x, float y) {
    if (y == 0.0f) return 0.0f;
    float q = x / y;
    long long qi = (long long)q;
    return x - (float)qi * y;
}
static float nuvio_stb_pow(float x, float y) {
    if (x <= 0.0f) return 0.0f;
    if (y == 1.0f) return x;
    if (y == 0.0f) return 1.0f;
    if (y > 0.3333333f && y < 0.3333334f) {
        float r = x > 1.0f ? x : 1.0f;
        for (int i = 0; i < 16; ++i) r = (2.0f * r + x / (r * r)) / 3.0f;
        return r;
    }
    if (y == 2.0f) return x * x;
    return x;
}
static float nuvio_stb_cos(float x) {
    const float pi2 = 6.28318530718f;
    while (x > 3.14159265f) x -= pi2;
    while (x < -3.14159265f) x += pi2;
    float x2 = x * x;
    return 1.0f - x2 / 2.0f + (x2 * x2) / 24.0f - (x2 * x2 * x2) / 720.0f
           + (x2 * x2 * x2 * x2) / 40320.0f;
}
static float nuvio_stb_acos(float x) {
    if (x <= -1.0f) return 3.14159265f;
    if (x >= 1.0f) return 0.0f;
    int neg = x < 0.0f;
    if (neg) x = -x;
    float r = __builtin_sqrtf(1.0f - x);
    float v = r * (1.5707963f - 0.214599f * x);
    return neg ? 3.14159265f - v : v;
}

#define STBTT_sqrt nuvio_stb_sqrt
#define STBTT_pow  nuvio_stb_pow
#define STBTT_fmod nuvio_stb_fmod
#define STBTT_cos  nuvio_stb_cos
#define STBTT_acos nuvio_stb_acos
#define STBTT_fabs nuvio_stb_fabs
#define STBTT_assert(x) ((void)0)
#define STBTT_STATIC
#define STB_TRUETYPE_IMPLEMENTATION
#include "third_party/stb_truetype.h"

#include "assets/inter_regular_ttf.h"
#include "assets/inter_medium_ttf.h"
#include "assets/inter_semibold_ttf.h"
#include "assets/inter_bold_ttf.h"

/* Static instances of Nuvio's Inter variable font (wght 400/500/600/700).
 * stb_truetype has no variable-font axis support, so the Android TV variable
 * weights are pre-instantiated to preserve the exact Compose weight hierarchy. */
static const unsigned char *g_font_data[4] = {
    g_nuvio_inter_regular_ttf,
    g_nuvio_inter_medium_ttf,
    g_nuvio_inter_semibold_ttf,
    g_nuvio_inter_bold_ttf,
};
static stbtt_fontinfo g_fonts[4];
static int g_ascent[4];
static int g_descent[4];
static int g_line_gap[4];
static int g_font_ready;

static void nuvio_arabic_init(void);

static int nuvio_font_index(int weight) {
    if (weight <= 400) return 0;
    if (weight <= 500) return 1;
    if (weight <= 600) return 2;
    return 3;
}

void nuvio_font_init(void) {
    if (g_font_ready) return;
    int ok = 1;
    for (int i = 0; i < 4; ++i) {
        int offset = stbtt_GetFontOffsetForIndex(g_font_data[i], 0);
        if (offset < 0 || !stbtt_InitFont(&g_fonts[i], g_font_data[i], offset)) {
            ok = 0;
            break;
        }
        stbtt_GetFontVMetrics(&g_fonts[i], &g_ascent[i], &g_descent[i], &g_line_gap[i]);
    }
    g_font_ready = ok;
    nuvio_arabic_init();
}

static float nuvio_font_scale_w(float px, int weight) {
    nuvio_font_init();
    if (!g_font_ready || px <= 0.0f) return 0.0f;
    /* Android/Compose font sizes are em sizes. ScaleForPixelHeight would map px to
     * ascent - descent instead, which draws Inter about 17% too small. */
    return stbtt_ScaleForMappingEmToPixels(&g_fonts[nuvio_font_index(weight)], px);
}

/* Letter spacing of the Nuvio type tokens (Type.kt) at 1sp = 2px. */
static float nuvio_font_tracking(float px, int weight) {
    int regular = weight <= 400;
    if (px == 96.0f) return -1.0f;
    if (px == 32.0f) return regular ? 1.0f : 0.3f;
    if (px == 28.0f) return regular ? 0.5f : 0.2f;
    if (px == 24.0f) return regular ? 0.8f : 1.0f;
    if (px == 20.0f) return 1.0f;
    return 0.0f;
}

int nuvio_font_line_height_px(float px) {
    float scale = nuvio_font_scale_w(px, 400);
    if (scale == 0.0f) return (int)(px + 2.0f);
    float lh = (float)(g_ascent[0] - g_descent[0] + g_line_gap[0]) * scale;
    int out = (int)(lh + 0.5f);
    return out > 0 ? out : (int)px;
}

static int nuvio_utf8_next(const unsigned char **pp) {
    const unsigned char *p = *pp;
    if (!p || !*p) return 0;
    unsigned char c = *p++;
    int cp;
    if (c < 0x80) {
        cp = c;
    } else if ((c & 0xE0) == 0xC0 && (p[0] & 0xC0) == 0x80) {
        cp = ((c & 0x1F) << 6) | (p[0] & 0x3F);
        p += 1;
    } else if ((c & 0xF0) == 0xE0 && (p[0] & 0xC0) == 0x80 && (p[1] & 0xC0) == 0x80) {
        cp = ((c & 0x0F) << 12) | ((p[0] & 0x3F) << 6) | (p[1] & 0x3F);
        p += 2;
    } else if ((c & 0xF8) == 0xF0 && (p[0] & 0xC0) == 0x80 &&
               (p[1] & 0xC0) == 0x80 && (p[2] & 0xC0) == 0x80) {
        cp = ((c & 0x07) << 18) | ((p[0] & 0x3F) << 12) |
             ((p[1] & 0x3F) << 6) | (p[2] & 0x3F);
        p += 3;
    } else {
        cp = '?';
    }
    *pp = p;
    return cp;
}

/* Emoji and their joiners: the font has only an empty box for them. */
static int nuvio_no_shape(int cp) {
    return cp >= 0x1F000 || (cp >= 0xFE00 && cp <= 0xFE0F) || cp == 0x200D || cp == 0x20E3;
}

#include "nuvio_arabic.h"
#include "assets/arabic_regular_ttf.h"
#include "assets/arabic_semibold_ttf.h"
#include "assets/notes_ttf.h"

/* Letters Inter does not have come from Noto Sans Arabic: up to medium, and from semibold. */
static stbtt_fontinfo g_arabic[2];
static int g_arabic_ready;
/* Music signs, common in subtitles, from Noto Sans Symbols. */
static stbtt_fontinfo g_notes;
static int g_notes_ready;

/* The user's own font for subtitles. Letters it does not have come from the others. */
static stbtt_fontinfo g_own;
static int g_own_ready, g_own_on;
static int g_own_number = 7; /* 7 to 15, another one for every font */

static void nuvio_arabic_init(void) {
    const unsigned char *data[2] = { g_nuvio_arabic_regular_ttf, g_nuvio_arabic_semibold_ttf };
    int ok = 1;
    for (int i = 0; i < 2; ++i)
        if (!stbtt_InitFont(&g_arabic[i], data[i], stbtt_GetFontOffsetForIndex(data[i], 0))) ok = 0;
    g_arabic_ready = ok;
    g_notes_ready = stbtt_InitFont(&g_notes, g_nuvio_notes_ttf, stbtt_GetFontOffsetForIndex(g_nuvio_notes_ttf, 0)) != 0;
}

/* The font that has this letter. Glyph 0 (a box) when none has. */
static stbtt_fontinfo *nuvio_font_for(int cp, int weight, int *glyph) {
    stbtt_fontinfo *font = &g_fonts[nuvio_font_index(weight)];
    if (g_own_on && g_own_ready) {
        *glyph = stbtt_FindGlyphIndex(&g_own, cp);
        if (*glyph) return &g_own;
    }
    *glyph = stbtt_FindGlyphIndex(font, cp);
    if (*glyph == 0 && cp >= 0x2669 && cp <= 0x266F && g_notes_ready) {
        *glyph = stbtt_FindGlyphIndex(&g_notes, cp);
        return &g_notes;
    }
    if (*glyph == 0 && cp >= 0x600 && g_arabic_ready) {
        stbtt_fontinfo *ar = &g_arabic[weight > 500];
        int g = stbtt_FindGlyphIndex(ar, cp);
        if (g) { *glyph = g; return ar; }
    }
    return font;
}

/* 1 when a letter can be drawn. */
int nuvio_font_has(int cp, int weight);

static int nuvio_is_rtl(int cp) {
    if ((cp >= 0x660 && cp <= 0x669) || (cp >= 0x6F0 && cp <= 0x6F9) || (cp >= 0x66A && cp <= 0x66C)) return 0;
    return (cp >= 0x590 && cp <= 0x8FF) || (cp >= 0xFB1D && cp <= 0xFDFF) || (cp >= 0xFE70 && cp <= 0xFEFC);
}

/* stb_truetype believes whatever a font file says, so the outside is checked here:
 * all tables have to lie inside the file, and the needed ones have to be there. */
static int nuvio_font_sound(const unsigned char *d, size_t len) {
    if (len < 12) return 0;
    if (memcmp(d, "\0\1\0\0", 4) && memcmp(d, "true", 4) && memcmp(d, "OTTO", 4)) return 0;
    size_t n = (size_t)d[4] << 8 | d[5];
    if (n == 0 || 12 + n * 16 > len) return 0;
    int found = 0;
    for (size_t i = 0; i < n; ++i) {
        const unsigned char *t = d + 12 + i * 16;
        size_t off = (size_t)t[8] << 24 | t[9] << 16 | t[10] << 8 | t[11];
        size_t size = (size_t)t[12] << 24 | t[13] << 16 | t[14] << 8 | t[15];
        if (off > len || size > len - off) return 0;
        static const char *const need[] = {"cmap", "head", "hhea", "hmtx", "maxp"};
        for (int k = 0; k < 5; ++k)
            if (!memcmp(t, need[k], 4)) found |= 1 << k;
        if (!memcmp(t, "glyf", 4) || !memcmp(t, "CFF ", 4)) found |= 32;
    }
    return found == 63;
}

/* The data has to stay where it is. NULL: back to the built-in fonts. 1 when it can be used. */
int nuvio_font_set_own(const unsigned char *data, size_t len) {
    nuvio_font_init();
    g_own_ready = 0;
    if (!data || !g_font_ready || !nuvio_font_sound(data, len)) return 0;
    if (!stbtt_InitFont(&g_own, data, 0)) return 0;
    /* Every letter that subtitles may need, once: if one of them is broken it shows now. */
    static const int range[][2] = {{0x21, 0x24F}, {0x370, 0x6FF}, {0xFB50, 0xFEFC}};
    int letters = 0;
    float scale = stbtt_ScaleForMappingEmToPixels(&g_own, 48.0f);
    for (int r = 0; r < 3; ++r)
        for (int cp = range[r][0]; cp <= range[r][1]; ++cp) {
            int g = stbtt_FindGlyphIndex(&g_own, cp), w, h, x, y;
            if (!g) continue;
            unsigned char *bmp = stbtt_GetGlyphBitmap(&g_own, scale, scale, g, &w, &h, &x, &y);
            if (bmp) { letters++; stbtt_FreeBitmap(bmp, NULL); }
        }
    if (letters < 20) return 0;
    g_own_number = g_own_number >= 15 ? 7 : g_own_number + 1;
    g_own_ready = 1;
    return 1;
}

void nuvio_font_use_own(int on) { g_own_on = on; }

int nuvio_font_has(int cp, int weight) {
    int glyph = 0;
    nuvio_font_init();
    if (!g_font_ready) return 0;
    if (nuvio_is_rtl(cp)) return 1; /* gets its shape later */
    nuvio_font_for(cp, weight, &glyph);
    return glyph != 0;
}

/* Vowel signs: they need placing above the letter before, which stb_truetype cannot do. Left out, as in most subtitles. */
static int nuvio_is_mark(int cp) {
    return (cp >= 0x610 && cp <= 0x61A) || (cp >= 0x64B && cp <= 0x65F) || cp == 0x670 ||
           (cp >= 0x6D6 && cp <= 0x6DC) || (cp >= 0x6DF && cp <= 0x6E4) || cp == 0x6E7 || cp == 0x6E8 ||
           (cp >= 0x6EA && cp <= 0x6ED) || (cp >= 0x591 && cp <= 0x5BD) || cp == 0x5BF || cp == 0x5C1 || cp == 0x5C2;
}

static int nuvio_is_control(int cp) {
    return (cp >= 0x200B && cp <= 0x200F) || (cp >= 0x202A && cp <= 0x202E) || (cp >= 0x2066 && cp <= 0x2069) || cp == 0xFEFF;
}

static const ArLetter *nuvio_ar_letter(int cp) {
    int lo = 0, hi = (int)(sizeof(AR_LETTERS) / sizeof(AR_LETTERS[0])) - 1;
    while (lo <= hi) {
        int mid = (lo + hi) / 2;
        if (AR_LETTERS[mid].cp == cp) return &AR_LETTERS[mid];
        if (AR_LETTERS[mid].cp < cp) lo = mid + 1; else hi = mid - 1;
    }
    return NULL;
}

/* Can be joined to the letter after it (left) / before it (right). */
static int nuvio_joins_next(int cp) {
    const ArLetter *a = nuvio_ar_letter(cp);
    return cp == 0x640 || cp == 0x200D || (a && a->form[2]);
}
static int nuvio_joins_prev(int cp) {
    const ArLetter *a = nuvio_ar_letter(cp);
    return cp == 0x640 || cp == 0x200D || (a && a->form[1]);
}

static int nuvio_mirror(int cp) {
    static const char *pairs = "()[]{}<>";
    if (cp == 0xAB) return 0xBB;
    if (cp == 0xBB) return 0xAB;
    for (int i = 0; pairs[i]; ++i)
        if (pairs[i] == cp) return pairs[i ^ 1];
    return cp;
}

/* Arabic letters of one line in the shape and the order they are drawn, from left to
 * right. NULL when nothing runs from right to left, which is nearly always. */
static int *nuvio_visual(const unsigned char *s, size_t len, int *count) {
    size_t n = 0;
    int maybe = 0;
    for (; n < len && s[n] && s[n] != '\n' && s[n] != '\r'; ++n)
        if ((s[n] >= 0xD6 && s[n] <= 0xDF) || s[n] == 0xE0 || s[n] == 0xEF) maybe = 1;
    if (!maybe) return NULL;
    int *in = malloc((n + 1) * sizeof(int)), *out = malloc((n + 1) * sizeof(int));
    unsigned char *lv = malloc(n + 1);
    int k = 0, rtl = 0;
    const unsigned char *p = s, *end = s + n;
    if (in && out && lv) {
        while (p < end && *p) {
            int cp = nuvio_utf8_next(&p);
            if (nuvio_is_mark(cp)) continue;
            rtl |= nuvio_is_rtl(cp);
            in[k++] = cp;
        }
    }
    if (!rtl) { free(in); free(out); free(lv); return NULL; }

    /* Shapes. The first letter of a joined Lam-Alef stands for both. */
    int m = 0;
    for (int i = 0; i < k; ++i) {
        int cp = in[i];
        const ArLetter *a = nuvio_ar_letter(cp);
        if (a) {
            int prev = i > 0 && a->form[1] && nuvio_joins_next(in[i - 1]);
            int next = i + 1 < k && a->form[2] && nuvio_joins_prev(in[i + 1]);
            int shape = next ? (prev ? 3 : 2) : (prev ? 1 : 0);
            cp = a->form[shape] ? a->form[shape] : cp;
            if (in[i] == 0x644 && next)
                for (size_t j = 0; j < sizeof(AR_LAM_ALEF) / sizeof(AR_LAM_ALEF[0]); ++j)
                    if (AR_LAM_ALEF[j].alef == in[i + 1]) { cp = AR_LAM_ALEF[j].form[prev]; ++i; break; }
        }
        if (!nuvio_is_control(cp)) out[m++] = cp;
    }

    /* Order, a short form of the Unicode rules. 0: left to right, 1: right to left,
     * 2: a number or foreign word inside that, 9: takes the side of its neighbours. */
    int base = -1;
    for (int i = 0; i < m; ++i) {
        int c = out[i];
        int digit = (c >= '0' && c <= '9') || (c >= 0x660 && c <= 0x669) || (c >= 0x6F0 && c <= 0x6F9);
        int letter = (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || (c >= 0xC0 && c < 0x590 && c != 0xD7 && c != 0xF7) || (c >= 0x900 && c < 0x2000) || (c >= 0x3040 && c < 0xFB00);
        lv[i] = nuvio_is_rtl(c) ? 1 : digit ? 2 : letter ? 0 : 9;
        if (base < 0 && lv[i] < 2) base = lv[i];
    }
    for (int i = 1; i + 1 < m; ++i)
        if (lv[i] == 9 && lv[i - 1] == 2 && lv[i + 1] == 2 && (out[i] == '.' || out[i] == ',' || out[i] == ':' || out[i] == '/' || out[i] == '-')) lv[i] = 2;
    int strong = base;
    for (int i = 0; i < m; ++i) {
        if (lv[i] < 2) strong = lv[i];
        else if (lv[i] == 2 && strong == 0) lv[i] = 0;
    }
    for (int i = 0; i < m;) {
        if (lv[i] != 9) { ++i; continue; }
        int j = i;
        while (j < m && lv[j] == 9) ++j;
        int before = i > 0 ? lv[i - 1] != 0 : base, after = j < m ? lv[j] != 0 : base;
        for (int side = before == after ? before : base; i < j; ++i) lv[i] = (unsigned char)side;
    }
    for (int i = 0; i < m; ++i) {
        if (base == 1 && lv[i] == 0) lv[i] = 2;
        if (lv[i] == 1) out[i] = nuvio_mirror(out[i]);
    }
    for (int level = 2; level > 0; --level)
        for (int i = 0; i < m;) {
            if (lv[i] < level) { ++i; continue; }
            int j = i;
            while (j < m && lv[j] >= level) ++j;
            for (int a = i, b = j - 1; a < b; ++a, --b) {
                int t = out[a]; out[a] = out[b]; out[b] = t;
                unsigned char l = lv[a]; lv[a] = lv[b]; lv[b] = l;
            }
            i = j;
        }
    free(in);
    free(lv);
    *count = m;
    return out;
}

/* The letters of one line in the order they are drawn. */
typedef struct {
    const unsigned char *p, *end;
    int *visual;
    int count, at;
} Letters;

static Letters nuvio_letters(const unsigned char *s, size_t len) {
    Letters l = { s, s + len, NULL, 0, 0 };
    l.visual = nuvio_visual(s, len, &l.count);
    return l;
}

/* 0 at the end of the line, which also frees what it needed. */
static int nuvio_next_letter(Letters *l) {
    if (l->visual) {
        if (l->at < l->count) return l->visual[l->at++];
        free(l->visual);
        l->visual = NULL;
        l->p = l->end;
        return 0;
    }
    if (l->p >= l->end || !*l->p || *l->p == '\n' || *l->p == '\r') return 0;
    int cp = nuvio_utf8_next(&l->p);
    return l->p > l->end ? 0 : cp;
}

static float nuvio_measure_range(const unsigned char *s, size_t len, float px, int weight) {
    if (nuvio_font_scale_w(px, weight) == 0.0f || !s || len == 0) return 0.0f;
    float x = 0.0f;
    int prev_glyph = 0, cp;
    stbtt_fontinfo *prev_font = NULL;
    Letters l = nuvio_letters(s, len);
    while ((cp = nuvio_next_letter(&l)) != 0) {
        if (nuvio_no_shape(cp)) continue;
        int glyph, adv = 0, lsb = 0;
        stbtt_fontinfo *font = nuvio_font_for(cp, weight, &glyph);
        float scale = stbtt_ScaleForMappingEmToPixels(font, px);
        stbtt_GetGlyphHMetrics(font, glyph, &adv, &lsb);
        if (prev_glyph && glyph && font == prev_font)
            x += (float)stbtt_GetGlyphKernAdvance(font, prev_glyph, glyph) * scale;
        x += (float)adv * scale + (nuvio_is_rtl(cp) ? 0.0f : nuvio_font_tracking(px, weight));
        prev_glyph = glyph;
        prev_font = font;
    }
    return x;
}

static float nuvio_measure_run(const unsigned char *s, float px, int weight) {
    if (!s) return 0.0f;
    size_t len = 0;
    while (s[len] && s[len] != '\n' && s[len] != '\r') ++len;
    return nuvio_measure_range(s, len, px, weight);
}

static int nuvio_measure_utf8(const unsigned char *s, float px, int weight) {
    if (!s) return 0;
    float maxw = 0.0f;
    const unsigned char *p = s;
    while (*p) {
        const unsigned char *line = p;
        while (*p && *p != '\n' && *p != '\r') ++p;
        float w = nuvio_measure_run(line, px, weight);
        if (w > maxw) maxw = w;
        while (*p == '\n' || *p == '\r') ++p;
    }
    return (int)(maxw + 0.5f);
}

int nuvio_font_width_px(const unsigned char *s, float px, int weight) {
    nuvio_font_init();
    if (!g_font_ready) return s ? (int)(strlen((const char *)s) * px * 0.55f) : 0;
    return nuvio_measure_utf8(s, px, weight);
}

int nuvio_font_width_px_w(const unsigned char *s, float px, int weight) {
    return nuvio_font_width_px(s, px, weight);
}

/* Straight-alpha compositing; works for opaque UI surfaces and transparent OSD/subtitle layers. */
static void nuvio_blend(uint32_t *dst, uint32_t color, uint32_t cov) {
    if (cov == 0) return;
    uint32_t fa = ((color >> 24) & 0xFFu) * cov / 255u;
    if (fa == 0) return;
    uint32_t da = (*dst >> 24) & 0xFFu;
    if (da == 0) {
        *dst = (fa << 24) | (color & 0x00FFFFFFu);
        return;
    }
    uint32_t sr = (color >> 16) & 0xFFu;
    uint32_t sg = (color >> 8) & 0xFFu;
    uint32_t sb = color & 0xFFu;
    uint32_t dr = (*dst >> 16) & 0xFFu;
    uint32_t dg = (*dst >> 8) & 0xFFu;
    uint32_t db = *dst & 0xFFu;
    uint32_t inv = 255u - fa;
    uint32_t out_a = fa + (da * inv + 127u) / 255u;
    if (out_a == 0) out_a = 1;
    uint32_t wd = da * inv; /* weight for destination (0..65025) */
    uint32_t r = (sr * fa * 255u + dr * wd) / (out_a * 255u);
    uint32_t g = (sg * fa * 255u + dg * wd) / (out_a * 255u);
    uint32_t b = (sb * fa * 255u + db * wd) / (out_a * 255u);
    if (r > 255u) r = 255u;
    if (g > 255u) g = 255u;
    if (b > 255u) b = 255u;
    *dst = (out_a << 24) | (r << 16) | (g << 8) | b;
}

/* While set, glyphs go here instead of into the picture (src/gpu_ui.rs).
 * joined: the letter has to meet the next one, so it keeps its place between two pixels. */
typedef void (*nuvio_glyph_sink)(int font, int glyph, int joined, float pen, float baseline, float px, uint32_t color);
static nuvio_glyph_sink g_glyph_sink;

void nuvio_font_set_sink(nuvio_glyph_sink sink) { g_glyph_sink = sink; }

/* The fonts by number: 0-3 Inter, 4-5 Arabic, 6 music signs, from 7 the user's own. */
static int nuvio_font_number(const stbtt_fontinfo *font) {
    if (font == &g_notes) return 6;
    if (font == &g_own) return g_own_number;
    return font == &g_arabic[0] ? 4 : font == &g_arabic[1] ? 5 : (int)(font - g_fonts);
}

/* Coverage of one glyph at any size, moved right by shift (0 to 1 pixel); free with nuvio_font_glyph_free. */
unsigned char *nuvio_font_glyph(int font, int glyph, float px, float shift, int *w, int *h, int *xoff, int *yoff) {
    if (font < 0 || font > 15 || !g_font_ready || (font > 6 && !g_own_ready)) return NULL;
    const stbtt_fontinfo *f = font > 6 ? &g_own : font == 6 ? &g_notes : font > 3 ? &g_arabic[font - 4] : &g_fonts[font];
    float scale = stbtt_ScaleForMappingEmToPixels(f, px);
    return stbtt_GetGlyphBitmapSubpixel(f, scale, scale, shift, 0.0f, glyph, w, h, xoff, yoff);
}

void nuvio_font_glyph_free(unsigned char *p) { stbtt_FreeBitmap(p, NULL); }

/* Draw one line of text at (x, baseline_y). Returns advance width. */
static float nuvio_draw_run(uint32_t *fb, int fb_w, int fb_h, float x,
                            float baseline_y, const unsigned char *s,
                            size_t len, float px, uint32_t color, int weight) {
    if (nuvio_font_scale_w(px, weight) == 0.0f || !fb || fb_w <= 0 || fb_h <= 0) return 0.0f;
    float pen = x;
    int prev_glyph = 0, cp;
    stbtt_fontinfo *prev_font = NULL;
    Letters l = nuvio_letters(s, len);
    while ((cp = nuvio_next_letter(&l)) != 0) {
        if (nuvio_no_shape(cp)) continue;
        int glyph, adv = 0, lsb = 0;
        stbtt_fontinfo *font = nuvio_font_for(cp, weight, &glyph);
        float scale = stbtt_ScaleForMappingEmToPixels(font, px);
        stbtt_GetGlyphHMetrics(font, glyph, &adv, &lsb);
        if (prev_glyph && glyph && font == prev_font)
            pen += (float)stbtt_GetGlyphKernAdvance(font, prev_glyph, glyph) * scale;
        int bw = 0, bh = 0, xoff = 0, yoff = 0;
        /* Joined letters have to meet, so they are not moved to whole pixels. */
        int joined = nuvio_is_rtl(cp) && pen >= 0.0f;
        int at = joined ? (int)pen : (int)(pen + 0.5f);
        unsigned char *bmp = NULL;
        if (g_glyph_sink) g_glyph_sink(nuvio_font_number(font), glyph, joined, pen, baseline_y, px, color);
        else bmp = stbtt_GetGlyphBitmapSubpixel(font, scale, scale, joined ? pen - (float)at : 0.0f, 0.0f,
                                                glyph, &bw, &bh, &xoff, &yoff);
        if (bmp && bw > 0 && bh > 0) {
            int base_x = at + xoff;
            int base_y = (int)(baseline_y + 0.5f) + yoff;
            for (int row = 0; row < bh; ++row) {
                int yy = base_y + row;
                if (yy < 0 || yy >= fb_h) continue;
                uint32_t *line = fb + (size_t)yy * (size_t)fb_w;
                for (int col = 0; col < bw; ++col) {
                    int xx = base_x + col;
                    if (xx < 0 || xx >= fb_w) continue;
                    uint32_t cov = bmp[row * bw + col];
                    if (cov) nuvio_blend(&line[xx], color, cov);
                }
            }
        }
        if (bmp) stbtt_FreeBitmap(bmp, NULL);
        pen += (float)adv * scale + (nuvio_is_rtl(cp) ? 0.0f : nuvio_font_tracking(px, weight));
        prev_glyph = glyph;
        prev_font = font;
    }
    return pen - x;
}

/* Draw with optional wrapping, alignment, weight and drop shadow.
 * y is the top of the first line. align: 0=left, 1=center, 2=right.
 * max_width <= 0 disables wrapping and aligns relative to the measured block. */
int nuvio_font_draw_ex(uint32_t *fb, int fb_w, int fb_h, int x, int y,
                       const unsigned char *utf8, float px, uint32_t color,
                       int weight, int max_width, int align,
                       int shadow_px, uint32_t shadow_color) {
    nuvio_font_init();
    if (!fb || fb_w <= 0 || fb_h <= 0 || !utf8 || !*utf8 || px <= 0.0f) return 0;
    int fidx = nuvio_font_index(weight);
    float scale = nuvio_font_scale_w(px, weight);
    if (scale == 0.0f) return 0;
    float baseline_off = (float)g_ascent[fidx] * scale;
    int line_h = nuvio_font_line_height_px(px);
    if (line_h <= 0) line_h = (int)px + 2;
    int total = 0;
    float block_w = (float)nuvio_measure_utf8(utf8, px, weight);

    for (int pass = 0; pass < (shadow_px > 0 ? 2 : 1); ++pass) {
        int is_shadow = (shadow_px > 0 && pass == 0);
        uint32_t col = is_shadow ? shadow_color : color;
        int sx = x + (is_shadow ? shadow_px : 0);
        int sy = y + (is_shadow ? shadow_px : 0);
        const unsigned char *p = utf8;
        int line_index = 0;
        while (*p || line_index == 0) {
            int line_wrap = max_width > 0;
            const unsigned char *line_start = p;
            const unsigned char *line_end = p;
            size_t line_len = 0;
            if (!line_wrap) {
                while (*line_end && *line_end != '\n' && *line_end != '\r') ++line_end;
                line_len = (size_t)(line_end - line_start);
                p = line_end;
                while (*p == '\n' || *p == '\r') ++p;
                int lw = nuvio_measure_utf8(line_start, px, weight);
                (void)lw;
                float measured = nuvio_measure_run(line_start, px, weight);
                float lx = (float)sx;
                if (align == 1) lx = (float)sx + (block_w - measured) * 0.5f;
                else if (align == 2) lx = (float)sx + (block_w - measured);
                if (is_shadow) {
                    /* shadow pass must use the same alignment as the main pass */
                    float mx = (float)x + (block_w - measured) * 0.5f;
                    float rx = (float)x + (block_w - measured);
                    if (align == 1) lx = mx + shadow_px;
                    else if (align == 2) lx = rx + shadow_px;
                }
                nuvio_draw_run(fb, fb_w, fb_h, lx,
                               (float)sy + (float)line_index * line_h + baseline_off,
                               line_start, line_len, px, col, weight);
            } else {
                /* word-wrap within max_width */
                float cur_w = 0.0f;
                float lx = (float)sx;
                int line_no = line_index;
                float baseline = (float)sy + (float)line_no * line_h + baseline_off;
                if (!*p) break;
                /* skip leading spaces on a fresh wrapped line */
                while (*p == ' ' || *p == '\t') ++p;
                const unsigned char *seg = p;
                while (*p && *p != '\n' && *p != '\r') {
                    const unsigned char *word = p;
                    while (*p && *p != ' ' && *p != '\t' && *p != '\n' && *p != '\r') ++p;
                    size_t wlen = (size_t)(p - word);
                    const unsigned char *space = p;
                    while (*p == ' ' || *p == '\t') ++p;
                    size_t slen = (size_t)(p - space);
                    float ww = nuvio_measure_range(word, wlen, px, weight);
                    float sw = slen ? nuvio_measure_range(space, slen, px, weight) : 0.0f;
                    if (cur_w > 0.0f && cur_w + ww > (float)max_width + 0.5f) {
                        float lw = cur_w;
                        float ax = (float)sx;
                        if (align == 1) ax = (float)sx + ((float)max_width - lw) * 0.5f;
                        else if (align == 2) ax = (float)sx + ((float)max_width - lw);
                        if (is_shadow) ax += shadow_px;
                        nuvio_draw_run(fb, fb_w, fb_h, ax, baseline, seg,
                                       (size_t)(word - seg), px, col, weight);
                        line_no++;
                        baseline = (float)sy + (float)line_no * line_h + baseline_off;
                        cur_w = 0.0f;
                        seg = word;
                    } else if (cur_w == 0.0f) {
                        seg = word;
                    }
                    if (ww > (float)max_width && cur_w == 0.0f) {
                        /* break an overlong single word by characters */
                        float sub = 0.0f;
                        const unsigned char *c0 = word;
                        const unsigned char *cp_it = word;
                        while (cp_it < space) {
                            const unsigned char *q = cp_it;
                            int ch = nuvio_utf8_next(&q);
                            (void)ch;
                            float cw1 = nuvio_measure_range(cp_it, (size_t)(q - cp_it), px, weight);
                            if (sub > 0.0f && sub + cw1 > (float)max_width) {
                                float ax = (float)sx;
                                if (align == 1) ax = (float)sx + ((float)max_width - sub) * 0.5f;
                                else if (align == 2) ax = (float)sx + ((float)max_width - sub);
                                if (is_shadow) ax += shadow_px;
                                nuvio_draw_run(fb, fb_w, fb_h, ax, baseline, c0,
                                               (size_t)(cp_it - c0), px, col, weight);
                                line_no++;
                                baseline = (float)sy + (float)line_no * line_h + baseline_off;
                                c0 = cp_it;
                                sub = 0.0f;
                            }
                            sub += cw1;
                            cp_it = q;
                        }
                        if (cp_it > c0) {
                            float ax = (float)sx;
                            if (align == 1) ax = (float)sx + ((float)max_width - sub) * 0.5f;
                            else if (align == 2) ax = (float)sx + ((float)max_width - sub);
                            if (is_shadow) ax += shadow_px;
                            nuvio_draw_run(fb, fb_w, fb_h, ax, baseline, c0,
                                           (size_t)(cp_it - c0), px, col, weight);
                        }
                        cur_w = sub;
                        seg = space;
                    } else {
                        if (cur_w == 0.0f) seg = word;
                        cur_w += ww + sw;
                    }
                }
                /* draw remaining segment on this line */
                if (seg < p) {
                    const unsigned char *end_seg = p;
                    while (end_seg > seg && (end_seg[-1] == ' ' || end_seg[-1] == '\t')) --end_seg;
                    if (end_seg > seg) {
                        float lw = nuvio_measure_range(seg, (size_t)(end_seg - seg), px, weight);
                        float ax = (float)sx;
                        if (align == 1) ax = (float)sx + ((float)max_width - lw) * 0.5f;
                        else if (align == 2) ax = (float)sx + ((float)max_width - lw);
                        if (is_shadow) ax += shadow_px;
                        nuvio_draw_run(fb, fb_w, fb_h, ax, baseline, seg,
                                       (size_t)(end_seg - seg), px, col, weight);
                    }
                }
                line_index = line_no + 1;
                while (*p == '\n' || *p == '\r') ++p;
                if (!*p) break;
            }
            line_index++;
            if (!*p || (!line_wrap && !*p)) break;
        }
        total = line_index * line_h;
    }
    return total > 0 ? total : line_h;
}

/* Convenience: top-left draw, single line or explicit newlines. */
void nuvio_font_draw(uint32_t *fb, int fb_w, int fb_h, int x, int y,
                     const unsigned char *utf8, float px, uint32_t color,
                     int weight, int shadow_px, uint32_t shadow_color) {
    (void)nuvio_font_draw_ex(fb, fb_w, fb_h, x, y, utf8, px, color, weight,
                             0, 0, shadow_px, shadow_color);
}
