/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * The console channel's framed protocol (tools/beringia/README.md, "The protocol"): beringia-chand
 * (tools/beringia/chand.c) includes it, and the CLI's crates/cli/src/chan has its numbers from crates/abi, which
 * cargo xtask bindings generates from it.
 *
 * A frame is a 12-byte header and up to BCH_MAX_PAYLOAD bytes, all little-endian:
 *   u16 magic (BCH_MAGIC), u8 type, u8 flags, u32 session, u32 payload length.
 */
#ifndef BERINGIA_CHAN_PROTO_H
#define BERINGIA_CHAN_PROTO_H

#define BCH_MAGIC           0x4342u         /* "BC" */
#define BCH_VERSION         1
#define BCH_HDR             12
#define BCH_MAX_PAYLOAD     65536

enum bch_type {
	BCH_HELLO = 1,      /* session 0: u32 version, u32 flags (BCH_HELLO_REPLY), text */
	BCH_OPEN = 2,       /* client: start a session; fields (BCH_T_*) */
	BCH_OPENED = 3,     /* daemon: u32 pid, u32 the daemon's stdin window */
	BCH_DATA = 4,       /* flags = stream (BCH_STDIN, _STDOUT, _STDERR); bytes, counted against the window */
	BCH_EOF = 5,        /* flags = stream: no more bytes on it */
	BCH_WINDOW = 6,     /* u32: the receiver may be sent that many more DATA bytes */
	BCH_SIGNAL = 7,     /* client: signal name ("INT", "TERM", ...) for the session's processes */
	BCH_RESIZE = 8,     /* client: u16 rows, u16 cols of the session's pty */
	BCH_EXIT = 9,       /* daemon: u8 how (BCH_EXITED, _SIGNALED, _FAILED), 3 pad, i32 code, text; ends the session */
	BCH_CLOSE = 10,     /* client: abandon the session (its processes get SIGHUP, then SIGKILL); nothing follows */
};

#define BCH_HELLO_REPLY     1u              /* the sender (re)started its end of the stream: answer with a HELLO */

enum bch_stream { BCH_STDIN = 0, BCH_STDOUT = 1, BCH_STDERR = 2 };

/* OPEN's fields, back to back: u8 tag, u32 length, the bytes. */
enum bch_tag {
	BCH_T_ARG = 1,      /* repeated: argv, in order; none: the user's login shell */
	BCH_T_ENV = 2,      /* repeated: NAME=VALUE over the daemon's base environment */
	BCH_T_USER = 3,     /* user name; absent or empty: the daemon's default user */
	BCH_T_CWD = 4,      /* working directory; absent: the user's home */
	BCH_T_PTY = 5,      /* u16 rows, u16 cols, then TERM: run on a pty (stdout carries everything) */
	BCH_T_WINDOW = 6,   /* u32: the client's window for the session's output (default BCH_WINDOW_DEFAULT) */
};

enum bch_how { BCH_EXITED = 0, BCH_SIGNALED = 1, BCH_FAILED = 2 };

#define BCH_WINDOW_DEFAULT  (256u * 1024)

#endif /* BERINGIA_CHAN_PROTO_H */
