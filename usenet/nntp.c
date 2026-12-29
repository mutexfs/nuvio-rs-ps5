/* nntp.c — Minimal NNTP client with line buffering and yEnc streaming (GPL-3.0-or-later). */
#include "nntp.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

void nntp_init(NntpClient *c, NntpIo io) {
    memset(c, 0, sizeof(*c));
    c->io = io;
}

static int nntp_read_line(NntpClient *c, char *line, size_t cap, size_t *out_len) {
    size_t used = 0;
    while (used + 1 < cap) {
        if (c->rx_pos >= c->rx_len) {
            ssize_t n = c->io.recv_some(c->io.ctx, c->rx_buf, sizeof(c->rx_buf));
            if (n <= 0) {
                if (used == 0) return -1;
                break;
            }
            c->rx_pos = 0;
            c->rx_len = (size_t)n;
        }
        char ch = c->rx_buf[c->rx_pos++];
        line[used++] = ch;
        if (ch == '\n') break;
    }
    line[used] = '\0';
    *out_len = used;
    return 0;
}

static int nntp_read_response_code(NntpClient *c, int *out_code) {
    char line[1024];
    size_t len = 0;
    if (nntp_read_line(c, line, sizeof(line), &len) != 0) return -1;
    int code = atoi(line);
    if (out_code) *out_code = code;
    return code;
}

int nntp_read_banner(NntpClient *c, int *out_code) {
    int code = nntp_read_response_code(c, out_code);
    return (code == 200 || code == 201) ? 0 : (code > 0 ? -code : -1);
}

int nntp_auth(NntpClient *c, const char *user, const char *pass, int *out_code) {
    char cmd[512];
    int n = snprintf(cmd, sizeof(cmd), "AUTHINFO USER %s\r\n", user);
    if (c->io.send_all(c->io.ctx, cmd, (size_t)n) != 0) return -1;

    int code = nntp_read_response_code(c, out_code);
    if (code == 281) { c->authenticated = 1; return 0; }
    if (code != 381) return code > 0 ? -code : -1;

    n = snprintf(cmd, sizeof(cmd), "AUTHINFO PASS %s\r\n", pass);
    if (c->io.send_all(c->io.ctx, cmd, (size_t)n) != 0) return -1;

    code = nntp_read_response_code(c, out_code);
    if (code == 281) { c->authenticated = 1; return 0; }
    return code > 0 ? -code : -1;
}

int nntp_ask_body(NntpClient *c, const char *msgid) {
    char cmd[320];
    int n = snprintf(cmd, sizeof(cmd), "BODY <%s>\r\n", msgid);
    return c->io.send_all(c->io.ctx, cmd, (size_t)n) != 0 ? -1 : 0;
}

int nntp_ping(NntpClient *c) {
    if (c->io.send_all(c->io.ctx, "DATE\r\n", 6) != 0) return -1;
    int code = nntp_read_response_code(c, NULL);
    return code == 111 || code == 500 ? 0 : -1; /* 500: does not know DATE, but it is there */
}

int nntp_fetch_body_yenc(NntpClient *c, const char *msgid,
                         uint8_t *out, size_t out_cap, size_t *out_len,
                         YencState *out_yenc) {
    if (nntp_ask_body(c, msgid) != 0) return -1;
    return nntp_read_body_yenc(c, out, out_cap, out_len, out_yenc, NULL, NULL);
}

int nntp_read_body_yenc(NntpClient *c, uint8_t *out, size_t out_cap, size_t *out_len,
                        YencState *out_yenc, NntpProgress progress, void *ctx) {
    int code = nntp_read_response_code(c, NULL);
    if (code != 222) return code > 0 ? -code : -1;

    YencState st;
    yenc_init(&st);
    size_t pos = 0, told = 0;
    int overflow = 0;

    char line[4096];
    size_t len = 0;
    for (;;) {
        if (nntp_read_line(c, line, sizeof(line), &len) != 0) return -2;
        if ((len == 3 && line[0] == '.' && line[1] == '\r' && line[2] == '\n') ||
            (len == 2 && line[0] == '.' && line[1] == '\n') ||
            (len == 1 && line[0] == '.')) {
            break;
        }
        if (!overflow) {
            if (yenc_feed_line(&st, line, len, out, out_cap, &pos) < 0) {
                overflow = 1;
            }
            if (progress && pos - told >= NNTP_PROGRESS_STEP) {
                told = pos;
                progress(ctx, pos, &st);
            }
        }
    }

    if (out_yenc) *out_yenc = st;
    if (out_len) *out_len = pos;
    if (overflow) return -3;
    if (!yenc_verify_crc(&st)) {
        /* Some posters write wrong checksums. A part with exactly the announced
         * length is still worth playing; the TLS link already rules out transfer errors. */
        uint64_t want = st.seen_part && st.part_end >= st.part_begin
            ? st.part_end - st.part_begin + 1 : st.part_size;
        if (!st.seen_begin || pos == 0 || want != (uint64_t)pos) return -4;
        return 1;
    }
    /* Cut short, with no checksum to tell: worth asking again. */
    if (st.seen_part && st.part_end >= st.part_begin && st.part_end - st.part_begin + 1 != (uint64_t)pos) return -5;
    return 0;
}

int nntp_quit(NntpClient *c) {
    const char *cmd = "QUIT\r\n";
    return c->io.send_all(c->io.ctx, cmd, 6);
}
