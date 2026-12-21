// SPDX-License-Identifier: APSL-2.0
/*
 * Per-instance hosted CPU host-call and idle time accounting (ADR 0019).
 */
#include <linux/atomic.h>
#include <linux/kernel.h>
#include <linux/math64.h>
#include <linux/moduleparam.h>
#include <linux/string.h>
#include <asm/tsc.h>
#include "loader.h"

static unsigned int stats_secs = 30;
module_param(stats_secs, uint, 0644);
MODULE_PARM_DESC(stats_secs, "seconds between the per-CPU lines of host calls and idle time in the log (0: never)");

static bool stats_timing;
module_param(stats_timing, bool, 0644);
MODULE_PARM_DESC(stats_timing, "also time each host call in the loader, by kind, and count forwarded vectors (off)");

enum { ST_IDLE, ST_TIMER, ST_TIMER_LATER, ST_IPI, ST_IRQ, ST_YIELD, ST_OTHER, ST_KINDS };
enum { TK_TIMER, TK_IPI, TK_IRQ, TK_IDLE, TK_CONSOLE, TK_GPU, TK_CHAN, TK_BLOCK, TK_OTHER, TK_KINDS };

static const char *const tk_names[TK_KINDS] = {
	"timer", "ipi", "irq", "idle", "console", "gpu_kick", "chan", "block", "other",
};

static unsigned int st_bucket(u64 c)
{
	unsigned int e, b;

	if (c < 8)
		return c;
	e = 63 - __builtin_clzll(c);
	b = 4 * e + (unsigned int)((c >> (e - 2)) & 3);
	return min_t(unsigned int, b, LDR_ST_BUCKETS - 1);
}

static u64 st_floor_ns(unsigned int b, u64 hz)
{
	u64 c = b < 8 ? b : (u64)(4 + (b & 3)) << (b / 4 - 2);

	return div64_u64(c * 1000000000ULL, hz);
}

static void ldr_stats_log_timing(struct ldr *l, u64 dt, u64 hz, u64 ds)
{
	u32 h[LDR_ST_BUCKETS];
	char line[640];
	int len = 0, k, b;
	unsigned int i;
	u64 vec[LDR_ST_VECTORS] = { 0 };

	for (k = 0; k < TK_KINDS; k++) {
		u64 n = 0, sum = 0, cum = 0, p50 = 0, p90 = 0, p99 = 0;
		bool f50 = false, f90 = false, f99 = false;

		memset(h, 0, sizeof(h));
		for (i = 0; i < LDR_ST_TIME_CPUS; i++) {
			for (b = 0; b < LDR_ST_BUCKETS; b++) {
				u32 c = READ_ONCE(l->tk_hist[i][k][b]);

				if (c) {
					h[b] += c;
					WRITE_ONCE(l->tk_hist[i][k][b], 0);
				}
			}
			sum += READ_ONCE(l->tk_sum[i][k]);
			WRITE_ONCE(l->tk_sum[i][k], 0);
		}
		for (b = 0; b < LDR_ST_BUCKETS; b++)
			n += h[b];
		if (!n)
			continue;
		for (b = 0; b < LDR_ST_BUCKETS; b++) {
			cum += h[b];
			if (!f50 && cum * 2 >= n) { p50 = st_floor_ns(b, hz); f50 = true; }
			if (!f90 && cum * 10 >= n * 9) { p90 = st_floor_ns(b, hz); f90 = true; }
			if (!f99 && cum * 100 >= n * 99) { p99 = st_floor_ns(b, hz); f99 = true; }
		}
		len += scnprintf(line + len, sizeof(line) - len, "%s%s %llu calls mean %llu ns p50 %llu p90 %llu p99 %llu",
				 len ? "; " : "", tk_names[k], n, div64_u64(div64_u64(sum, n) * 1000000000ULL, hz),
				 p50, p90, p99);
	}
	if (len)
		bh_logf(l->inst, "xnu: handling, all CPUs, %llu.%llu s: %s", ds / 10, ds % 10, line);
	for (i = 0; i < LDR_ST_TIME_CPUS; i++)
		for (b = 0; b < LDR_ST_VECTORS; b++) {
			vec[b] += READ_ONCE(l->vec_count[i][b]);
			WRITE_ONCE(l->vec_count[i][b], 0);
		}
	len = 0;
	for (b = 0; b < LDR_ST_VECTORS; b++) {
		if (!vec[b])
			continue;
		if (b == LDR_ST_VECTORS - 1)
			len += scnprintf(line + len, sizeof(line) - len, "%sbelow 0xe0 %llu", len ? ", " : "", vec[b]);
		else
			len += scnprintf(line + len, sizeof(line) - len, "%s%#x %llu", len ? ", " : "", 0xe0 + b, vec[b]);
	}
	if (len)
		bh_logf(l->inst, "xnu: forwarded vectors, all CPUs, %llu.%llu s: %s", ds / 10, ds % 10, line);
}

static void ldr_stats_log(struct ldr *l, u64 now)
{
	u64 dt = now - l->stats_last, hz = bh_tsc_hz(), ds = div64_u64(dt * 10, hz);
	unsigned int i;
	int k;

	if (!dt)
		return;
	for (i = 0; i < l->ncpus && i < BERINGIA_MAX_CPUS; i++) {
		struct ldr_cpu_stats d, *s = &l->stats[i];

		for (k = 0; k < ST_KINDS; k++)
			d.calls[k] = READ_ONCE(s->calls[k]) - l->seen[i].calls[k];
		d.idle_tsc = READ_ONCE(s->idle_tsc) - l->seen[i].idle_tsc;
		for (k = 0; k < ST_KINDS; k++)
			l->seen[i].calls[k] += d.calls[k];
		l->seen[i].idle_tsc += d.idle_tsc;
#define PER_S(n) ((unsigned long long)div64_u64((n) * hz, dt))
		bh_logf(l->inst, "xnu: cpu %u: %llu.%llu s, idle %llu.%llu%% (%llu/s), timer %llu/s (later %llu/s), ipi %llu/s, "
			"irq %llu/s, yield %llu/s, other %llu/s", i, ds / 10, ds % 10, div64_u64(d.idle_tsc * 100, dt),
			div64_u64(d.idle_tsc * 1000, dt) % 10, PER_S(d.calls[ST_IDLE]), PER_S(d.calls[ST_TIMER]),
			PER_S(d.calls[ST_TIMER_LATER]), PER_S(d.calls[ST_IPI]), PER_S(d.calls[ST_IRQ]),
			PER_S(d.calls[ST_YIELD]), PER_S(d.calls[ST_OTHER]));
#undef PER_S
	}
	if (READ_ONCE(stats_timing))
		ldr_stats_log_timing(l, dt, hz, ds);
}

void ldr_stats_call(struct ldr *l, int cpu, unsigned long nr, unsigned long a1)
{
	u64 now, next;
	int k;

	if (cpu < 0 || cpu >= BERINGIA_MAX_CPUS)
		return;
	switch (nr) {
	case BERINGIA_CALL_IDLE: k = ST_IDLE; break;
	case BERINGIA_CALL_SET_TIMER: k = ST_TIMER; break;
	case BERINGIA_CALL_IPI: k = ST_IPI; break;
	case BERINGIA_CALL_FORWARD_IRQ: k = ST_IRQ; break;
	case BERINGIA_CALL_YIELD: k = ST_YIELD; break;
	default: k = ST_OTHER; break;
	}
	WRITE_ONCE(l->stats[cpu].calls[k], l->stats[cpu].calls[k] + 1);
	if (k == ST_TIMER && l->shared) {
		u64 armed = READ_ONCE(l->shared->cpu[cpu].timer_deadline);

		if (armed && (!a1 || a1 >= armed))
			WRITE_ONCE(l->stats[cpu].calls[ST_TIMER_LATER], l->stats[cpu].calls[ST_TIMER_LATER] + 1);
	}
	if (k == ST_IRQ && READ_ONCE(stats_timing) && cpu < LDR_ST_TIME_CPUS) {
		unsigned int v = a1 >= 0xe0 && a1 <= 0xff ? a1 - 0xe0 : LDR_ST_VECTORS - 1;

		WRITE_ONCE(l->vec_count[cpu][v], l->vec_count[cpu][v] + 1);
	}
	if (!stats_secs)
		return;
	now = rdtsc();
	next = atomic64_read(&l->stats_next);
	if (now < next)
		return;
	if (atomic64_cmpxchg(&l->stats_next, next, now + (u64)stats_secs * bh_tsc_hz()) != next)
		return;
	if (next) {
		ldr_stats_log(l, now);
	} else {
		unsigned int i;

		for (i = 0; i < BERINGIA_MAX_CPUS; i++) {
			for (k = 0; k < ST_KINDS; k++)
				l->seen[i].calls[k] = READ_ONCE(l->stats[i].calls[k]);
			l->seen[i].idle_tsc = READ_ONCE(l->stats[i].idle_tsc);
		}
	}
	l->stats_last = now;
}

bool ldr_stats_timing(void)
{
	return READ_ONCE(stats_timing);
}

void ldr_stats_time(struct ldr *l, int cpu, unsigned long nr, u64 cycles)
{
	unsigned int k;

	if (cpu < 0 || cpu >= LDR_ST_TIME_CPUS)
		return;
	switch (nr) {
	case BERINGIA_CALL_SET_TIMER: k = TK_TIMER; break;
	case BERINGIA_CALL_IPI: k = TK_IPI; break;
	case BERINGIA_CALL_FORWARD_IRQ: k = TK_IRQ; break;
	case BERINGIA_CALL_IDLE: k = TK_IDLE; break;
	case BERINGIA_CALL_CONSOLE: k = TK_CONSOLE; break;
	case BERINGIA_CALL_GPU_KICK: k = TK_GPU; break;
	case BERINGIA_CALL_CHAN_WRITE: case BERINGIA_CALL_CHAN_READ: k = TK_CHAN; break;
	case BERINGIA_CALL_BLOCK_RW: k = TK_BLOCK; break;
	default: k = TK_OTHER; break;
	}
	WRITE_ONCE(l->tk_hist[cpu][k][st_bucket(cycles)], l->tk_hist[cpu][k][st_bucket(cycles)] + 1);
	WRITE_ONCE(l->tk_sum[cpu][k], l->tk_sum[cpu][k] + cycles);
}

void ldr_stats_idle(struct ldr *l, int cpu, u64 cycles)
{
	if (cpu >= 0 && cpu < BERINGIA_MAX_CPUS)
		WRITE_ONCE(l->stats[cpu].idle_tsc, l->stats[cpu].idle_tsc + cycles);
}
