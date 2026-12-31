/* nuvio_ui_gpu.c - the menus on the GPU: takes the quads of src/gpu_ui.rs and
 * draws them with EVO's ui_sdf shader (EVO_AGC_PIPE_UI_SDF).
 *
 * The way a list is drawn follows projects/evoplayer/ui_kit/src/hui_agc_batch.cpp
 * of EVO Player: every quad is written six times into the frame's transient
 * ring, and identity indices drive it, because the shader takes the corner from
 * gl_VertexIndex % 6. */
/* SPDX-License-Identifier: GPL-3.0-only */
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "evo_agc_runtime.h"
#include "evo_agc_transient_ring.h"
#include "evo_agc_writer.h"
#include "evo_direct_mem.h"

extern void nuvio_log_line(const char *msg);
#define elog nuvio_log_line

typedef struct {
    float    v[24];   /* rect, top, bottom, border, params, extra */
    float    clip[4]; /* left, top, right, bottom */
    uint32_t tex;
    uint32_t filled;
    uint32_t pad[2];
} ui_quad;
_Static_assert(sizeof(ui_quad) == 128, "same as Quad in gpu_ui.rs");

#define VERTEX_BYTES 96u
#define MAX_VERTICES 65532u /* 16-bit indices, a multiple of 6 */
#define PAGE_SIZE    2048u
#define PAGES        4u
#define FONT_SLOTS   6u     /* what the shader has */
#define IN_FLIGHT    4u     /* frames the GPU may still be reading */
#define MAX_PICTURES 320
#define HEAP_ALIGN   ((size_t)65536)
#define HEAP_BYTES   ((size_t)112 * 1024 * 1024)
#define INDEX_BYTES  ((size_t)131072)
#define WHITE_BYTES  ((size_t)65536)
#define PAGE_BYTES   ((size_t)PAGE_SIZE * PAGE_SIZE)
#define TOTAL_BYTES  (PAGES * PAGE_BYTES + INDEX_BYTES + WHITE_BYTES + HEAP_BYTES)
/* For the row of pictures in the player when the menus are not drawn here: no glyphs. */
#define ROW_HEAP     ((size_t)22 * 1024 * 1024)
#define ROW_BYTES    (INDEX_BYTES + WHITE_BYTES + ROW_HEAP)

typedef struct {
    uint32_t id; /* 0: free */
    uint32_t last;
    size_t   off, len;
    uint32_t desc[EVO_AGC_COMBINED_DESCRIPTOR_DWORDS];
} picture;

static struct {
    uint8_t  *mem;
    size_t    len;
    int64_t   phys;
    uint16_t *indices;
    uint8_t  *heap;
    size_t    heap_len;
    int       small; /* only what the row needs */
    uint32_t  white[EVO_AGC_COMBINED_DESCRIPTOR_DWORDS];
    uint32_t  fonts[PAGES][EVO_AGC_COMBINED_DESCRIPTOR_DWORDS];
    picture   pics[MAX_PICTURES];
    uint32_t  frame;
    int       w, h;
} g_ui;

static int layout_ok(const evo_agc_user_data_layout_t *ud) {
    return ud->vs_count && ud->vs_count <= 16 && ud->ps_count <= 16 &&
           ud->vs_const_table_dword >= 0 && ud->vs_vertex_table_dword >= 0 &&
           ud->ps_texture_table_dword >= 0;
}

static uint64_t gpu(const void *p) { return (uint64_t)(uintptr_t)p; }

void nuvio_ui_shutdown(void) {
    if (g_ui.mem) evo_direct_mem_unmap_gpu(g_ui.mem, g_ui.len, g_ui.phys);
    memset(&g_ui, 0, sizeof(g_ui));
}

static int ui_init(int small) {
    if (g_ui.mem && g_ui.small && !small) nuvio_ui_shutdown();
    if (g_ui.mem) return g_ui.w;
    if (!evo_agc_runtime_is_active()) return 0;
    int w = 0, h = 0;
    evo_agc_runtime_get_size(&w, &h);
    const evo_agc_user_data_layout_t ud = evo_agc_runtime_get_user_data_layout(EVO_AGC_PIPE_UI_SDF);
    if (w < 1920 || w * 1080 != h * 1920 || !layout_ok(&ud)) {
        elog("[ui] GPU menus: shader or screen size not usable");
        return 0;
    }
    g_ui.mem = (uint8_t *)evo_direct_mem_map_gpu(small ? ROW_BYTES : TOTAL_BYTES, &g_ui.len, &g_ui.phys);
    if (!g_ui.mem) {
        elog("[ui] GPU menus: no memory");
        return 0;
    }
    uint8_t *at = g_ui.mem;
    int bad = 0;
    if (!small) memset(at, 0, PAGES * PAGE_BYTES);
    for (uint32_t i = 0; i < PAGES && !small; ++i, at += PAGE_BYTES) {
        bad |= evo_agc_build_tsharp_r8(g_ui.fonts[i], gpu(at), PAGE_SIZE, PAGE_SIZE, PAGE_SIZE);
        evo_agc_build_ssharp(g_ui.fonts[i] + EVO_AGC_TSHARP_DWORDS, 1, 1);
    }
    g_ui.indices = (uint16_t *)at;
    for (uint32_t i = 0; i < MAX_VERTICES; ++i) g_ui.indices[i] = (uint16_t)i;
    at += INDEX_BYTES;
    memset(at, 0xFF, 256);
    bad |= evo_agc_build_tsharp_rgba8(g_ui.white, gpu(at), 1, 1, 256);
    evo_agc_build_ssharp(g_ui.white + EVO_AGC_TSHARP_DWORDS, 1, 1);
    at += WHITE_BYTES;
    g_ui.heap = at;
    g_ui.heap_len = small ? ROW_HEAP : HEAP_BYTES;
    g_ui.small = small;
    for (uint32_t i = 0; i < PAGES && small; ++i) memcpy(g_ui.fonts[i], g_ui.white, sizeof(g_ui.white));
    if (bad) {
        elog("[ui] GPU menus: descriptor refused");
        nuvio_ui_shutdown();
        return 0;
    }
    evo_agc_runtime_cache_flush(g_ui.mem, (size_t)(at - g_ui.mem));
    g_ui.frame = IN_FLIGHT + 1;
    g_ui.w = w;
    g_ui.h = h;
    char buf[96];
    snprintf(buf, sizeof(buf), "[ui] GPU %s: %dx%d, %d MB", small ? "row" : "menus", w, h, (int)(g_ui.len >> 20));
    elog(buf);
    return w;
}

int nuvio_ui_init(void) { return ui_init(0); }

uint8_t *nuvio_ui_page(int page) {
    return g_ui.mem + (size_t)page * PAGE_BYTES;
}

void nuvio_ui_page_flush(int page, int y, int h) {
    if (h > 0) evo_agc_runtime_cache_flush(nuvio_ui_page(page) + (size_t)y * PAGE_SIZE, (size_t)h * PAGE_SIZE);
}

static picture *find(uint32_t id) {
    for (int i = 0; i < MAX_PICTURES; ++i)
        if (g_ui.pics[i].id == id) return &g_ui.pics[i];
    return NULL;
}

/* First gap of the heap that holds len bytes, or its length. */
static size_t find_gap(size_t len) {
    size_t at = 0;
    for (;;) {
        if (len > g_ui.heap_len || at > g_ui.heap_len - len) return g_ui.heap_len;
        size_t next = at;
        for (int i = 0; i < MAX_PICTURES; ++i) {
            const picture *p = &g_ui.pics[i];
            if (p->id && p->off < at + len && at < p->off + p->len && p->off + p->len > next)
                next = p->off + p->len;
        }
        if (next == at) return at;
        at = next;
    }
}

/* Drops the picture that was not needed for the longest time. 0: the GPU may
 * still be reading all of them. */
static int drop_oldest(void) {
    picture *old = NULL;
    for (int i = 0; i < MAX_PICTURES; ++i) {
        picture *p = &g_ui.pics[i];
        if (p->id && p->last + IN_FLIGHT < g_ui.frame && (!old || p->last < old->last)) old = p;
    }
    if (!old) return 0;
    old->id = 0;
    return 1;
}

int nuvio_ui_texture(uint32_t id, const uint32_t *argb, int w, int h, int white) {
    if (!g_ui.mem || !id) return 0;
    picture *p = find(id);
    if (p) {
        p->last = g_ui.frame;
        return 1;
    }
    if (!argb || w <= 0 || h <= 0 || w > 8192 || h > 8192) return 0;
    const size_t pitch = ((size_t)w * 4u + 255u) & ~(size_t)255u;
    const size_t bytes = pitch * (size_t)h;
    const size_t len = (bytes + HEAP_ALIGN - 1) & ~(HEAP_ALIGN - 1);
    size_t off;
    while (!(p = find(0)) || (off = find_gap(len)) == g_ui.heap_len)
        if (!drop_oldest()) return 0;
    uint8_t *dst = g_ui.heap + off;
    for (int y = 0; y < h; ++y) {
        uint32_t *row = (uint32_t *)(dst + (size_t)y * pitch);
        const uint32_t *src = argb + (size_t)y * (size_t)w;
        for (int x = 0; x < w; ++x) {
            const uint32_t c = src[x];
            row[x] = white ? (c | 0x00FFFFFFu)
                           : (c & 0xFF00FF00u) | ((c >> 16) & 0xFFu) | ((c & 0xFFu) << 16);
        }
    }
    evo_agc_runtime_cache_flush(dst, bytes);
    if (evo_agc_build_tsharp_rgba8(p->desc, gpu(dst), (uint32_t)w, (uint32_t)h, (uint32_t)pitch) != 0) return 0;
    evo_agc_build_ssharp(p->desc + EVO_AGC_TSHARP_DWORDS, 1 /* clamp */, 1 /* bilinear */);
    p->id = id;
    p->off = off;
    p->len = len;
    p->last = g_ui.frame;
    return 1;
}

static int ring(size_t bytes, size_t align, evo_agc_transient_slice_t *out) {
    return evo_agc_transient_ring_alloc(evo_agc_runtime_get_transient_ring(), evo_agc_runtime_get_current_slot(),
                                        bytes, align, out) == EVO_AGC_TRANSIENT_OK;
}

static int floor_px(float v) { int i = (int)v; return (float)i > v ? i - 1 : i; }

static int draw_quads(const ui_quad *q, int n) {
    SceAgcCommandBuffer *cb = evo_agc_runtime_get_current_cb();
    if (!cb) return -1;
    evo_agc_runtime_bind_pipeline(EVO_AGC_PIPE_UI_SDF);
    evo_agc_runtime_set_blend(EVO_AGC_BLEND_PREMULTIPLIED);
    const evo_agc_user_data_layout_t ud = evo_agc_runtime_get_user_data_layout(EVO_AGC_PIPE_UI_SDF);
    if (!layout_ok(&ud)) return -1;
    const uint64_t modifier = evo_agc_runtime_get_pipe_draw_modifier(EVO_AGC_PIPE_UI_SDF);
    const float scale = (float)g_ui.w / 1920.0f;

    evo_agc_transient_slice_t consts, consts_desc;
    if (!ring(32, 16, &consts) || !ring(16, 16, &consts_desc)) return -1;
    const float c[8] = { scale, 0.0f, 0.0f, 0.0f, (float)g_ui.w, (float)g_ui.h, 0.0f, 0.0f };
    memcpy(consts.cpu, c, sizeof(c));
    evo_agc_build_constant_vsharp((uint32_t *)consts_desc.cpu, consts.gpu_addr, 32);

    /* Slot 0 is the picture of the run, the others are the glyph pages. */
    uint32_t desc[1 + FONT_SLOTS][EVO_AGC_COMBINED_DESCRIPTOR_DWORDS];
    for (uint32_t i = 0; i < FONT_SLOTS; ++i)
        memcpy(desc[1 + i], i < PAGES ? g_ui.fonts[i] : g_ui.white, sizeof(desc[0]));

    uint32_t bound = 0;
    uint64_t table = 0;
    float clip[4] = { 0.0f, 0.0f, 1920.0f, 1080.0f };
    for (int first = 0; first < n;) {
        /* A run: one clip, at most one picture. */
        uint32_t tex = q[first].tex;
        int end = first + 1;
        while (end < n && (uint32_t)(end - first) < MAX_VERTICES / 6u &&
               memcmp(q[end].clip, q[first].clip, sizeof(clip)) == 0) {
            if (q[end].tex && tex && q[end].tex != tex) break;
            if (q[end].tex) tex = q[end].tex;
            ++end;
        }
        if (memcmp(clip, q[first].clip, sizeof(clip)) != 0) {
            memcpy(clip, q[first].clip, sizeof(clip));
            const int x0 = floor_px(clip[0] * scale), y0 = floor_px(clip[1] * scale);
            const int x1 = -floor_px(-clip[2] * scale), y1 = -floor_px(-clip[3] * scale);
            evo_agc_runtime_set_scissor(x0, y0, x1 > x0 ? x1 - x0 : 0, y1 > y0 ? y1 - y0 : 0);
        }
        if (!table || (tex && tex != bound)) {
            picture *p = tex ? find(tex) : NULL;
            if (p) p->last = g_ui.frame;
            memcpy(desc[0], p ? p->desc : g_ui.white, sizeof(desc[0]));
            evo_agc_transient_slice_t t;
            if (!ring(sizeof(desc), 16, &t)) return -1;
            memcpy(t.cpu, desc, sizeof(desc));
            table = t.gpu_addr;
            bound = tex;
        }
        const uint32_t vertices = (uint32_t)(end - first) * 6u;
        evo_agc_transient_slice_t verts, vsharp;
        if (!ring((size_t)vertices * VERTEX_BYTES, 256, &verts) || !ring(EVO_AGC_VSHARP_DWORDS * 4u, 16, &vsharp)) return -1;
        uint8_t *out = (uint8_t *)verts.cpu;
        for (int i = first; i < end; ++i)
            for (int k = 0; k < 6; ++k, out += VERTEX_BYTES) memcpy(out, q[i].v, VERTEX_BYTES);
        evo_agc_build_vsharp((uint32_t *)vsharp.cpu, verts.gpu_addr, VERTEX_BYTES, vertices);

        uint32_t vs_user[16] = {0}, ps_user[16] = {0};
        vs_user[ud.vs_const_table_dword] = (uint32_t)consts_desc.gpu_addr;
        vs_user[ud.vs_vertex_table_dword] = (uint32_t)vsharp.gpu_addr;
        evo_agc_writer_set_user_data_gs(cb, vs_user, ud.vs_count);
        ps_user[ud.ps_texture_table_dword] = (uint32_t)table;
        evo_agc_writer_set_user_data_ps(cb, ps_user, ud.ps_count);
        evo_agc_writer_draw_index_modifier(cb, vertices, g_ui.indices, modifier);
        evo_agc_runtime_note_draw();
        first = end;
    }
    return 0;
}

void nuvio_ui_skip(void) { g_ui.frame++; }

/* 0 when the frame went to the screen. */
int nuvio_ui_present(const ui_quad *quads, int n) {
    if (!g_ui.mem || !quads || n <= 0) return -1;
    if (evo_agc_runtime_hdr_output_active()) evo_agc_runtime_set_hdr_output(0);
    evo_agc_runtime_set_player_mode(0);
    evo_agc_runtime_frame_begin();
    const int rc = draw_quads(quads, n);
    evo_agc_runtime_frame_end();
    evo_agc_runtime_present();
    g_ui.frame++;
    if (rc) elog("[ui] GPU menus: frame incomplete, going back to the CPU");
    return rc;
}

/* ---- On top of a film: the row of pictures while the bar is moved ---- */

/* 1 when it can be drawn. */
int nuvio_row_init(void) { return ui_init(1) > 0; }

/* The film is over: gives back what only the row needed. The GPU is done, every frame waits for it. */
void nuvio_row_end(void) { if (g_ui.small) nuvio_ui_shutdown(); }

/* Adds boxes to the frame that is open. `last`: nothing more comes for this frame. */
int nuvio_row_draw(const void *quads, int n, int last) {
    int rc = -1;
    if (g_ui.mem && n > 0) {
        evo_agc_runtime_get_size(&g_ui.w, &g_ui.h);
        evo_agc_runtime_set_scissor(0, 0, g_ui.w, g_ui.h);
        rc = draw_quads((const ui_quad *)quads, n);
        evo_agc_runtime_set_scissor(0, 0, g_ui.w, g_ui.h);
    }
    if (last) g_ui.frame++;
    return rc;
}

/* Black behind everything, instead of the CPU filling the whole screen. */
int nuvio_row_black(void) {
    const ui_quad q = { .v = { 0, 0, 1920, 1080, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1 }, .clip = { 0, 0, 1920, 1080 } };
    return nuvio_row_draw(&q, 1, 0);
}
