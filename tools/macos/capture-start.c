// SPDX-License-Identifier: GPL-2.0-only
/*
 * capture_start_with_retries: retry only a TIMEOUT, so a transient cold start is given another attempt while a
 * refusal (ERROR) and a success (OK) both stop at once. Linux-testable: no ScreenCaptureKit here.
 */
#include "capture-start.h"

capture_start_result capture_start_with_retries(capture_start_attempt_fn attempt,
						capture_start_report_fn report,
						void *ctx, int attempts)
{
	capture_start_result result = CAPTURE_START_ERROR;
	int i;

	if (attempts < 1)
		attempts = 1;
	for (i = 1; i <= attempts; i++) {
		result = attempt(ctx);
		if (report)
			report(ctx, i, result);
		if (result != CAPTURE_START_TIMEOUT)
			return result;
	}
	return result;
}
