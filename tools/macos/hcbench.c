// SPDX-License-Identifier: GPL-2.0-only
/*
 * hcbench: the kernel paths a hosted CPU pays for, timed from user space; the same source builds for macOS
 * (tools/macos/build.sh) and Linux (tools/perf/hcbench.sh), so the two can be compared on one machine.
 *
 *   hcbench [-q] [NAME...]     default: all; -q: shorter (fewer rounds)
 *
 * One line per test: "NAME VALUE UNIT (ROUNDS rounds)", VALUE the mean over ROUNDS after one warm-up round.
 *   getppid      a trivial system call
 *   pipe         a byte back and forth between two processes over two pipes (a round trip: two wakeups)
 *   fork         fork, the child exits at once, the parent waits for it
 *   spawn        posix_spawn of true(1), then wait
 *   mmap         mmap and munmap of 64 KiB of anonymous memory, untouched
 *   fault        the first write to each page of a fresh 64 MiB anonymous mapping (a page fault each)
 *   threads      a round trip between two threads through a mutex and two condition variables (two wakeups,
 *                usually on two CPUs: on macOS each thread asks for its own affinity set)
 */
#define _GNU_SOURCE
#include <errno.h>
#include <pthread.h>
#include <spawn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#ifdef __APPLE__
#include <mach/mach.h>
#include <mach/thread_policy.h>
#define TRUE_PATH "/usr/bin/true"
#else
#define TRUE_PATH "/bin/true"
#endif

extern char **environ;
static int quick;

static double now_ns(void)
{
	struct timespec ts;

	clock_gettime(CLOCK_MONOTONIC, &ts);
	return ts.tv_sec * 1e9 + ts.tv_nsec;
}

static void die(const char *what)
{
	perror(what);
	exit(1);
}

static void report(const char *name, double ns, long rounds)
{
	if (ns >= 100000)
		printf("%-8s %10.1f us (%ld rounds)\n", name, ns / 1000, rounds);
	else
		printf("%-8s %10.1f ns (%ld rounds)\n", name, ns, rounds);
	fflush(stdout);
}

static double t_getppid(long n)
{
	double t0 = now_ns();
	long i;

	for (i = 0; i < n; i++)
		(void)getppid();
	return (now_ns() - t0) / n;
}

static double t_pipe(long n)
{
	int a[2], b[2];
	char c = 0;
	pid_t pid;
	double t0, t;
	long i;

	if (pipe(a) || pipe(b))
		die("pipe");
	pid = fork();
	if (pid < 0)
		die("fork");
	if (pid == 0) {
		/* the ends this side does not use, or the read below would never see the parent close its end */
		close(a[1]);
		close(b[0]);
		for (;;) {
			if (read(a[0], &c, 1) != 1)
				_exit(0);
			if (write(b[1], &c, 1) != 1)
				_exit(1);
		}
	}
	close(a[0]);
	close(b[1]);
	t0 = now_ns();
	for (i = 0; i < n; i++)
		if (write(a[1], &c, 1) != 1 || read(b[0], &c, 1) != 1)
			die("pipe round trip");
	t = (now_ns() - t0) / n;
	close(a[1]);
	waitpid(pid, NULL, 0);
	close(b[0]);
	return t;
}

static double t_fork(long n)
{
	double t0 = now_ns();
	long i;

	for (i = 0; i < n; i++) {
		pid_t pid = fork();

		if (pid < 0)
			die("fork");
		if (pid == 0)
			_exit(0);
		if (waitpid(pid, NULL, 0) != pid)
			die("waitpid");
	}
	return (now_ns() - t0) / n;
}

static double t_spawn(long n)
{
	char *argv[] = { (char *)"true", NULL };
	double t0 = now_ns();
	long i;

	for (i = 0; i < n; i++) {
		pid_t pid;
		int err = posix_spawn(&pid, TRUE_PATH, NULL, NULL, argv, environ);

		if (err) {
			errno = err;
			die("posix_spawn");
		}
		if (waitpid(pid, NULL, 0) != pid)
			die("waitpid");
	}
	return (now_ns() - t0) / n;
}

static double t_mmap(long n)
{
	double t0 = now_ns();
	long i;

	for (i = 0; i < n; i++) {
		void *p = mmap(NULL, 64 << 10, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);

		if (p == MAP_FAILED)
			die("mmap");
		munmap(p, 64 << 10);
	}
	return (now_ns() - t0) / n;
}

/* n rounds of 64 MiB: the mean time of one page's first write */
static double t_fault(long n)
{
	size_t len = 64 << 20, pg = (size_t)sysconf(_SC_PAGESIZE), off;
	double total = 0;
	long i;

	for (i = 0; i < n; i++) {
		volatile char *p = mmap(NULL, len, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
		double t0;

		if (p == MAP_FAILED)
			die("mmap");
		t0 = now_ns();
		for (off = 0; off < len; off += pg)
			p[off] = 1;
		total += now_ns() - t0;
		munmap((void *)p, len);
	}
	return total / (n * (double)(len / pg));
}

static pthread_mutex_t mu = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t to_b = PTHREAD_COND_INITIALIZER, to_a = PTHREAD_COND_INITIALIZER;
static long turn, rounds_left;

static void own_cpu(int tag)
{
#ifdef __APPLE__
	thread_affinity_policy_data_t p = { tag };

	thread_policy_set(mach_thread_self(), THREAD_AFFINITY_POLICY, (thread_policy_t)&p, THREAD_AFFINITY_POLICY_COUNT);
#else
	(void)tag;
#endif
}

static void *thread_b(void *arg)
{
	(void)arg;
	own_cpu(2);
	pthread_mutex_lock(&mu);
	while (rounds_left > 0) {
		while (turn != 1 && rounds_left > 0)
			pthread_cond_wait(&to_b, &mu);
		if (rounds_left <= 0)
			break;
		turn = 0;
		pthread_cond_signal(&to_a);
	}
	pthread_mutex_unlock(&mu);
	return NULL;
}

static double t_threads(long n)
{
	pthread_t b;
	double t0, t;
	long i;

	own_cpu(1);
	turn = 0;
	rounds_left = n;
	if (pthread_create(&b, NULL, thread_b, NULL))
		die("pthread_create");
	t0 = now_ns();
	pthread_mutex_lock(&mu);
	for (i = 0; i < n; i++) {
		turn = 1;
		pthread_cond_signal(&to_b);
		while (turn != 0)
			pthread_cond_wait(&to_a, &mu);
	}
	rounds_left = 0;
	pthread_cond_signal(&to_b);
	pthread_mutex_unlock(&mu);
	t = (now_ns() - t0) / n;
	pthread_join(b, NULL);
	return t;
}

static const struct {
	const char *name;
	double (*fn)(long);
	long rounds, quick_rounds;
} tests[] = {
	{ "getppid", t_getppid, 1000000, 100000 },
	{ "pipe", t_pipe, 20000, 2000 },
	{ "fork", t_fork, 300, 50 },
	{ "spawn", t_spawn, 200, 30 },
	{ "mmap", t_mmap, 20000, 2000 },
	{ "fault", t_fault, 8, 2 },
	{ "threads", t_threads, 20000, 2000 },
};

int main(int argc, char **argv)
{
	size_t t;
	int i, any = 0;

	if (argc > 1 && !strcmp(argv[1], "-q")) {
		quick = 1;
		argc--;
		argv++;
	}
	for (t = 0; t < sizeof(tests) / sizeof(tests[0]); t++) {
		long n = quick ? tests[t].quick_rounds : tests[t].rounds;
		int want = argc == 1;

		for (i = 1; i < argc; i++)
			want |= !strcmp(argv[i], tests[t].name);
		if (!want)
			continue;
		any = 1;
		tests[t].fn(n / 10 > 0 ? n / 10 : 1);	/* warm-up */
		report(tests[t].name, tests[t].fn(n), n);
	}
	if (!any) {
		fprintf(stderr, "hcbench: no test named so (getppid pipe fork spawn mmap fault threads)\n");
		return 2;
	}
	return 0;
}
