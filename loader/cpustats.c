// SPDX-License-Identifier: APSL-2.0
/*
 * Where each hosted CPU's time goes, as Linux sees it: its host calls by kind and the time it gives back to Linux in
 * BERINGIA_CALL_IDLE (asleep in bh_idle, or Linux running something else there). A hosted CPU's thread counts as busy
 * in Linux's /proc/stat for all the rest, whether XNU works or spins, so these lines tell an idle XNU that sleeps from
 * one that keeps its CPU.
 *
 * Every stats_secs seconds (default 30; 0: never) the first hosted CPU to make a host call after the interval logs one
 * line per CPU, with what happened since the line before:
 *
 *   xnu: cpu 2: 30.0 s, idle 92.4% (412/s), timer 1150/s, ipi 38/s, irq 152/s, yield 0/s, other 9/s
 *
 * "idle" is the share of the interval spent inside BERINGIA_CALL_IDLE (and how many such calls a second; with
 * beringia_host.ko idle_poll_us it includes the polling, which Linux counts as busy); "irq" counts
 * the Linux interrupts that arrived while the CPU was in XNU and were forwarded; "timer" the TSC-deadline programming
 * (BERINGIA_CALL_SET_TIMER; "later": at or after the deadline still armed, which XNU's lazy timer, hosted patch
 * 0064, does not send), "ipi" the kicks it sent other hosted CPUs. Each costs a world switch out and back.
 *
 * Every counter is written only by its own CPU's thread (a hosted CPU runs on one thread), and read without a lock by
 * whichever CPU logs: a line can be off by one call. Times are TSC cycles (the loader may not use Linux's GPL-only
 * clocks), turned into seconds with the host's TSC rate when logged.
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

/*
 * stats_timing=1 (off by default) also times every host call here, in Linux, from the loader's entry to its return
 * (ldr_hostcall), per kind, in quarter-octave histograms as XNU's beringia_hcstats does for the whole round trip, and
 * counts the Linux interrupt vectors that were forwarded. Every stats_secs a line for all CPUs together, per kind:
 *
 *   xnu: handling, all CPUs, 30.0 s: timer 101234 calls mean 640 ns p50 600 p90 860 p99 2300; ipi ...
 *   xnu: forwarded vectors, all CPUs, 30.0 s: 0xed 20000, 0xfb 61000, below 0xe0 3000
 *
 * (bucket floors, nanoseconds). XNU's round trip minus this is the world switch out and back.
 */
static bool stats_timing;
module_param(stats_timing, bool, 0644);
MODULE_PARM_DESC(stats_timing, "also time each host call in the loader, by kind, and count forwarded vectors (off)");

enum { ST_IDLE, ST_TIMER, ST_TIMER_LATER, ST_IPI, ST_IRQ, ST_YIELD, ST_OTHER, ST_KINDS };

struct ldr_cpu_stats {
	u64 calls[ST_KINDS];
	u64 idle_tsc;
};

static struct ldr_cpu_stats stats[BERINGIA_MAX_CPUS], seen[BERINGIA_MAX_CPUS];

#define ST_TIME_CPUS	16
#define ST_BUCKETS	100	/* quarter octaves up to 2^25 cycles; longer calls share the last */
#define ST_VECTORS	33	/* 0xe0-0xff, then everything else */
enum { TK_TIMER, TK_IPI, TK_IRQ, TK_IDLE, TK_CONSOLE, TK_GPU, TK_CHAN, TK_BLOCK, TK_OTHER, TK_KINDS };
static const char *const tk_names[TK_KINDS] = {
	"timer", "ipi", "irq", "idle", "console", "gpu_kick", "chan", "block", "other",
};
static u32 tk_hist[ST_TIME_CPUS][TK_KINDS][ST_BUCKETS];
static u64 tk_sum[ST_TIME_CPUS][TK_KINDS];
static u32 vec_count[ST_TIME_CPUS][ST_VECTORS];
static atomic64_t stats_next;		/* TSC of the next line; 0 until the first host call */
static u64 stats_last;			/* TSC of the lines before; written only by the CPU that won stats_next */

static unsigned int st_bucket(u64 c)
{
	unsigned int e, b;

	if (c < 8)
		return c;
	e = 63 - __builtin_clzll(c);
	b = 4 * e + (unsigned int)((c >> (e - 2)) & 3);
	return min_t(unsigned int, b, ST_BUCKETS - 1);
}

static u64 st_floor_ns(unsigned int b, u64 hz)
{
	u64 c = b < 8 ? b : (u64)(4 + (b & 3)) << (b / 4 - 2);

	return div64_u64(c * 1000000000ULL, hz);
}

/* The handling times and vectors of all CPUs since the last line, then cleared (racily: a call can move a line). */
static void ldr_stats_log_timing(u64 dt, u64 hz, u64 ds)
{
	static u32 h[ST_BUCKETS];
	char line[640];
	int len = 0, k, b;
	unsigned int i;
	u64 vec[ST_VECTORS] = { 0 };

	for (k = 0; k < TK_KINDS; k++) {
		u64 n = 0, sum = 0, cum = 0, p50 = 0, p90 = 0, p99 = 0;
		bool f50 = false, f90 = false, f99 = false;

		memset(h, 0, sizeof(h));
		for (i = 0; i < ST_TIME_CPUS; i++) {
			for (b = 0; b < ST_BUCKETS; b++) {
				u32 c = READ_ONCE(tk_hist[i][k][b]);

				if (c) {
					h[b] += c;
					WRITE_ONCE(tk_hist[i][k][b], 0);
				}
			}
			sum += READ_ONCE(tk_sum[i][k]);
			WRITE_ONCE(tk_sum[i][k], 0);
		}
		for (b = 0; b < ST_BUCKETS; b++)
			n += h[b];
		if (!n)
			continue;
		for (b = 0; b < ST_BUCKETS; b++) {
			cum += h[b];
			if (!f50 && cum * 2 >= n) { p50 = st_floor_ns(b, hz); f50 = true; }
			if (!f90 && cum * 10 >= n * 9) { p90 = st_floor_ns(b, hz); f90 = true; }
			if (!f99 && cum * 100 >= n * 99) { p99 = st_floor_ns(b, hz); f99 = true; }
		}
		len += scnprintf(line + len, sizeof(line) - len, "%s%s %llu calls mean %llu ns p50 %llu p90 %llu p99 %llu",
				 len ? "; " : "", tk_names[k], n, div64_u64(div64_u64(sum, n) * 1000000000ULL, hz), p50, p90,
				 p99);
	}
	if (len)
		bh_logf("xnu: handling, all CPUs, %llu.%llu s: %s", ds / 10, ds % 10, line);
	for (i = 0; i < ST_TIME_CPUS; i++)
		for (b = 0; b < ST_VECTORS; b++) {
			vec[b] += READ_ONCE(vec_count[i][b]);
			WRITE_ONCE(vec_count[i][b], 0);
		}
	len = 0;
	for (b = 0; b < ST_VECTORS; b++) {
		if (!vec[b])
			continue;
		if (b == ST_VECTORS - 1)
			len += scnprintf(line + len, sizeof(line) - len, "%sbelow 0xe0 %llu", len ? ", " : "", vec[b]);
		else
			len += scnprintf(line + len, sizeof(line) - len, "%s%#x %llu", len ? ", " : "", 0xe0 + b, vec[b]);
	}
	if (len)
		bh_logf("xnu: forwarded vectors, all CPUs, %llu.%llu s: %s", ds / 10, ds % 10, line);
}

static void ldr_stats_log(u64 now)
{
	u64 dt = now - stats_last, hz = bh_tsc_hz(), ds = div64_u64(dt * 10, hz);
	unsigned int i;
	int k;

	for (i = 0; i < ldr.ncpus && i < BERINGIA_MAX_CPUS; i++) {
		struct ldr_cpu_stats d, *s = &stats[i];

		for (k = 0; k < ST_KINDS; k++)
			d.calls[k] = READ_ONCE(s->calls[k]) - seen[i].calls[k];
		d.idle_tsc = READ_ONCE(s->idle_tsc) - seen[i].idle_tsc;
		for (k = 0; k < ST_KINDS; k++)
			seen[i].calls[k] += d.calls[k];
		seen[i].idle_tsc += d.idle_tsc;
#define PER_S(n) ((unsigned long long)div64_u64((n) * hz, dt))
		bh_logf("xnu: cpu %u: %llu.%llu s, idle %llu.%llu%% (%llu/s), timer %llu/s (later %llu/s), ipi %llu/s, "
			"irq %llu/s, yield %llu/s, other %llu/s", i, ds / 10, ds % 10, div64_u64(d.idle_tsc * 100, dt),
			div64_u64(d.idle_tsc * 1000, dt) % 10, PER_S(d.calls[ST_IDLE]), PER_S(d.calls[ST_TIMER]),
			PER_S(d.calls[ST_TIMER_LATER]), PER_S(d.calls[ST_IPI]), PER_S(d.calls[ST_IRQ]),
			PER_S(d.calls[ST_YIELD]), PER_S(d.calls[ST_OTHER]));
#undef PER_S
	}
	if (stats_timing)
		ldr_stats_log_timing(dt, hz, ds);
}

/* A host call nr from hosted CPU cpu (with interrupts off), before it is handled: count it, and log the lines when
 * they are due. a1 is the call's first argument (for SET_TIMER, the deadline, against the one set before). */
void ldr_stats_call(int cpu, unsigned long nr, unsigned long a1)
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
	WRITE_ONCE(stats[cpu].calls[k], stats[cpu].calls[k] + 1);
	if (k == ST_TIMER && ldr.shared) {
		u64 armed = READ_ONCE(ldr.shared->cpu[cpu].timer_deadline);

		if (armed && (!a1 || a1 >= armed))
			WRITE_ONCE(stats[cpu].calls[ST_TIMER_LATER], stats[cpu].calls[ST_TIMER_LATER] + 1);
	}
	if (k == ST_IRQ && stats_timing && cpu < ST_TIME_CPUS) {
		unsigned int v = a1 >= 0xe0 && a1 <= 0xff ? a1 - 0xe0 : ST_VECTORS - 1;

		WRITE_ONCE(vec_count[cpu][v], vec_count[cpu][v] + 1);
	}
	if (!stats_secs)
		return;
	now = rdtsc();
	next = atomic64_read(&stats_next);
	if (now < next)
		return;
	if (atomic64_cmpxchg(&stats_next, next, now + (u64)stats_secs * bh_tsc_hz()) != next)
		return;		/* another CPU logs this interval */
	if (next) {
		ldr_stats_log(now);
	} else {
		unsigned int i;

		/* the first call: the first interval starts here, whatever was counted before */
		for (i = 0; i < BERINGIA_MAX_CPUS; i++) {
			for (k = 0; k < ST_KINDS; k++)
				seen[i].calls[k] = READ_ONCE(stats[i].calls[k]);
			seen[i].idle_tsc = READ_ONCE(stats[i].idle_tsc);
		}
	}
	stats_last = now;
}

bool ldr_stats_timing(void)
{
	return READ_ONCE(stats_timing);
}

/* With stats_timing: the TSC cycles one host call of hosted CPU cpu took in the loader. */
void ldr_stats_time(int cpu, unsigned long nr, u64 cycles)
{
	unsigned int k;

	if (cpu < 0 || cpu >= ST_TIME_CPUS)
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
	WRITE_ONCE(tk_hist[cpu][k][st_bucket(cycles)], tk_hist[cpu][k][st_bucket(cycles)] + 1);
	WRITE_ONCE(tk_sum[cpu][k], tk_sum[cpu][k] + cycles);
}

/* TSC cycles hosted CPU cpu spent in Linux for one BERINGIA_CALL_IDLE. */
void ldr_stats_idle(int cpu, u64 cycles)
{
	if (cpu >= 0 && cpu < BERINGIA_MAX_CPUS)
		WRITE_ONCE(stats[cpu].idle_tsc, stats[cpu].idle_tsc + cycles);
}
