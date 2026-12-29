/* nntp.h — Minimal NNTP client interface for PS5 Usenet (GPL-3.0-or-later).
 * Transport is abstracted via NntpIo callbacks so the same client works over
 * plain TCP (unit tests) or our verified mbedTLS 3.6 SbConn layer (PS5 port 563). */
#pragma once
#include <stddef.h>
#include <stdint.h>
#include <sys/types.h>
#include "yenc.h"

typedef struct {
    void *ctx;
    int (*send_all)(void *ctx, const void *buf, size_t len);
    ssize_t (*recv_some)(void *ctx, void *buf, size_t len);
} NntpIo;

typedef struct {
    NntpIo io;
    char rx_buf[16384];
    size_t rx_pos;
    size_t rx_len;
    int authenticated;
} NntpClient;

void nntp_init(NntpClient *c, NntpIo io);
int nntp_read_banner(NntpClient *c, int *out_code);
int nntp_auth(NntpClient *c, const char *user, const char *pass, int *out_code);

/* Fetch BODY <msgid>, stream lines through yEnc decoder into out[0..out_cap-1].
 * Returns 0 on success (with CRC verified), or negative error code (-430 = missing article, etc.). */
int nntp_fetch_body_yenc(NntpClient *c, const char *msgid,
                         uint8_t *out, size_t out_cap, size_t *out_len,
                         YencState *out_yenc);

/* The two halves of it. The next piece can be asked for before the last one is read. */
#define NNTP_PROGRESS_STEP (64u * 1024u)
typedef void (*NntpProgress)(void *ctx, size_t have, const YencState *y);
int nntp_ask_body(NntpClient *c, const char *msgid);
int nntp_read_body_yenc(NntpClient *c, uint8_t *out, size_t out_cap, size_t *out_len,
                        YencState *out_yenc, NntpProgress progress, void *ctx);

/* 0 when the server still answers on this connection. */
int nntp_ping(NntpClient *c);

int nntp_quit(NntpClient *c);
