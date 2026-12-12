// SPDX-License-Identifier: GPL-2.0-only
/*
 * The startCapture retry state machine capture-probe uses, kept as plain C so it can be tested on Linux.
 *
 * A cold ScreenCaptureKit start can time out once (a 10 s wait failed in phase A of the 2026-12-05 display acceptance run while
 * phase B started fine), so a TIMEOUT is retried; an OK or an ERROR stops at once. The caller owns the attempt's
 * stream and cleans up a timed-out one itself.
 */
#ifndef BERINGIA_TOOLS_MACOS_CAPTURE_START_H
#define BERINGIA_TOOLS_MACOS_CAPTURE_START_H

typedef enum {
	CAPTURE_START_OK = 0,
	CAPTURE_START_TIMEOUT = 1,
	CAPTURE_START_ERROR = 2
} capture_start_result;

/* One startCapture attempt. The caller creates a fresh stream per attempt and returns TIMEOUT when the wait
 * expires, ERROR when ScreenCaptureKit refuses, and OK once the stream is running. */
typedef capture_start_result (*capture_start_attempt_fn)(void *ctx);
/* Called after every attempt (1-based) with its result; may be NULL. */
typedef void (*capture_start_report_fn)(void *ctx, int attempt, capture_start_result result);

/* Run attempt up to attempts times (attempts < 1 means one), stopping at the first result that is not TIMEOUT.
 * Returns the last result; a TIMEOUT after the final attempt is returned as TIMEOUT. */
capture_start_result capture_start_with_retries(capture_start_attempt_fn attempt,
						capture_start_report_fn report,
						void *ctx, int attempts);

#endif /* BERINGIA_TOOLS_MACOS_CAPTURE_START_H */
