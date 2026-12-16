// SPDX-License-Identifier: GPL-2.0-only
/*
 * The capture-start retry state machine (capture-start.h) without macOS: a scripted attempt sequence checks that
 * a TIMEOUT is retried, that an OK or an ERROR stops at once, and that attempts < 1 still attempts once.
 *
 *   capture_start_test      prints "ok N name" per passing case, "not ok N name: ..." otherwise; exit 0 only when
 *                           every case passed.
 */
#include <stdio.h>
#include "capture-start.h"

#define MAX_STEPS 8

/*
 * The helper hands the same ctx to the attempt and the report callback, as capture-probe's ProbeStart is. One
 * harness struct therefore holds both the scripted results and the recorded report sequence.
 */
struct harness {
	capture_start_result step[MAX_STEPS];
	int steps;
	int calls;
	int report_attempt[MAX_STEPS];
	capture_start_result report_result[MAX_STEPS];
	int report_count;
};

static capture_start_result scripted_attempt(void *ctx)
{
	struct harness *h = ctx;
	/* Beyond the script: ERROR, so an over-retry is visible instead of silently looping. */
	capture_start_result r = h->calls < h->steps ? h->step[h->calls] : CAPTURE_START_ERROR;

	h->calls++;
	return r;
}

static void record_report(void *ctx, int attempt, capture_start_result result)
{
	struct harness *h = ctx;

	if (h->report_count < MAX_STEPS) {
		h->report_attempt[h->report_count] = attempt;
		h->report_result[h->report_count] = result;
	}
	h->report_count++;
}

static const char *result_name(capture_start_result r)
{
	switch (r) {
	case CAPTURE_START_OK:
		return "ok";
	case CAPTURE_START_TIMEOUT:
		return "timeout";
	case CAPTURE_START_ERROR:
		return "error";
	}
	return "?";
}

/*
 * One case: run the helper with attempts over the scripted steps and check the result, the attempt call count and
 * the report sequence. Returns 0 when every check held, 1 otherwise (expected and actual printed).
 */
static int run_case(int no, const char *name, int attempts, const capture_start_result *steps, int nsteps,
		    capture_start_result want_result, int want_calls,
		    const int *want_attempts, const capture_start_result *want_results, int want_reports)
{
	struct harness h = {0};
	capture_start_result got;
	int bad = 0;
	int i;

	for (i = 0; i < nsteps && i < MAX_STEPS; i++)
		h.step[i] = steps[i];
	h.steps = nsteps;

	got = capture_start_with_retries(scripted_attempt, record_report, &h, attempts);
	if (got != want_result) {
		printf("not ok %d %s: result expected %s, got %s\n",
		       no, name, result_name(want_result), result_name(got));
		bad = 1;
	}
	if (h.calls != want_calls) {
		printf("not ok %d %s: calls expected %d, got %d\n", no, name, want_calls, h.calls);
		bad = 1;
	}
	if (h.report_count != want_reports) {
		printf("not ok %d %s: reports expected %d, got %d\n", no, name, want_reports, h.report_count);
		bad = 1;
	}
	for (i = 0; i < want_reports && i < h.report_count && i < MAX_STEPS; i++) {
		if (h.report_attempt[i] != want_attempts[i] || h.report_result[i] != want_results[i]) {
			printf("not ok %d %s: report %d expected %d %s, got %d %s\n",
			       no, name, i, want_attempts[i], result_name(want_results[i]),
			       h.report_attempt[i], result_name(h.report_result[i]));
			bad = 1;
		}
	}
	if (!bad)
		printf("ok %d %s\n", no, name);
	return bad;
}

/* attempts=3, TIMEOUT then OK: returns OK after 2 calls, reports "1 timeout", "2 ok". */
static int case_timeout_then_ok(void)
{
	const capture_start_result steps[] = { CAPTURE_START_TIMEOUT, CAPTURE_START_OK };
	const int want_attempts[] = { 1, 2 };
	const capture_start_result want_results[] = { CAPTURE_START_TIMEOUT, CAPTURE_START_OK };

	return run_case(1, "timeout_then_ok", 3, steps, 2, CAPTURE_START_OK, 2,
			want_attempts, want_results, 2);
}

/* attempts=2, TIMEOUT twice: returns TIMEOUT after 2 calls. */
static int case_timeout_twice(void)
{
	const capture_start_result steps[] = { CAPTURE_START_TIMEOUT, CAPTURE_START_TIMEOUT };
	const int want_attempts[] = { 1, 2 };
	const capture_start_result want_results[] = { CAPTURE_START_TIMEOUT, CAPTURE_START_TIMEOUT };

	return run_case(2, "timeout_twice", 2, steps, 2, CAPTURE_START_TIMEOUT, 2,
			want_attempts, want_results, 2);
}

/* attempts=3, ERROR: returns ERROR after 1 call, because an ERROR is not retried. */
static int case_error_stops(void)
{
	const capture_start_result steps[] = { CAPTURE_START_ERROR };
	const int want_attempts[] = { 1 };
	const capture_start_result want_results[] = { CAPTURE_START_ERROR };

	return run_case(3, "error_stops", 3, steps, 1, CAPTURE_START_ERROR, 1,
			want_attempts, want_results, 1);
}

/* attempts=0 means one attempt. */
static int case_zero_attempts(void)
{
	const capture_start_result steps[] = { CAPTURE_START_OK };
	const int want_attempts[] = { 1 };
	const capture_start_result want_results[] = { CAPTURE_START_OK };

	return run_case(4, "zero_attempts", 0, steps, 1, CAPTURE_START_OK, 1,
			want_attempts, want_results, 1);
}

int main(void)
{
	int fails = 0;

	fails |= case_timeout_then_ok();
	fails |= case_timeout_twice();
	fails |= case_error_stops();
	fails |= case_zero_attempts();
	return fails ? 1 : 0;
}
