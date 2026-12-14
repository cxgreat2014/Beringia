// SPDX-License-Identifier: GPL-2.0-only
/*
 * beringia-chand: the macOS end of the console channel (tools/beringia/README.md). It holds /dev/beringia-chan, which
 * native/macos/kexts/BeringiaChannel makes, and runs what Linux's `beringia` asks for: a login shell on a pty (`beringia console`)
 * or a command with its stdin, stdout, stderr and exit status (`beringia exec`). Sessions are multiplexed over the
 * channel's one byte stream in frames (native/include/beringia/chan.h), each with its own flow-control window, so a session whose reader is
 * slow never stalls the others.
 *
 *   beringia-chand [-v] [-u USER] [-l SOCKET | DEVICE]
 *
 * DEVICE defaults to /dev/beringia-chan; -u names the user of a session that names none (default beringia, else the
 * daemon's own). launchd starts it as root (beringia image patch chan-daemon). It also builds on Linux, where -l SOCKET serves
 * the protocol on a Unix socket, one connection at a time, for tests/chan/loopback.sh.
 *
 * Resets. The channel's two ends restart independently (the Linux client, this daemon). The device reports a restart
 * of the other end as one ECONNRESET from read or write, at the exact point in the stream where the new stream starts
 * (BeringiaChannel, native/linux/host/chan.c); a new connection does the same with -l. Either way every session is abandoned and the
 * daemon greets the new stream with HELLO.
 *
 * One thread and select(): poll() on macOS goes through kqueue, which a kext's character device need not support.
 */
#include <sys/types.h>
#include <sys/ioctl.h>
#include <sys/select.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <sys/un.h>
#include <sys/utsname.h>
#include <sys/wait.h>
#include <errno.h>
#include <fcntl.h>
#include <grp.h>
#include <limits.h>
#include <pwd.h>
#include <signal.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <termios.h>
#include <time.h>
#include <unistd.h>
#ifdef __APPLE__
#include <util.h>
#else
#include <pty.h>
#endif
#include "beringia/chan.h"

#define CHUNK           32768           /* the most one DATA frame carries */
#define TXQ_HIGH        (512 * 1024)    /* stop reading sessions' output while this much waits for the channel */
#define MAX_SESSIONS    64
#define MAX_FIELDS      4096            /* argv and environment entries in one OPEN */
#define LINGER_MS       1000            /* after the exit: output still open but idle this long ends the session */
#define KILL_MS         2000            /* an abandoned session's processes get SIGKILL after SIGHUP and this long */
#define REOPEN_MS       2000            /* the device is missing or busy: try again after this long */

extern char **environ;

static bool verbose;
static const char *default_user = "beringia";

static void logf_(const char *fmt, ...) __attribute__((format(printf, 1, 2)));
static void logf_(const char *fmt, ...)
{
	char stamp[32];
	time_t t = time(NULL);
	struct tm tm;
	va_list ap;

	strftime(stamp, sizeof(stamp), "%Y-%m-%d %H:%M:%S", localtime_r(&t, &tm));
	fprintf(stderr, "%s beringia-chand: ", stamp);
	va_start(ap, fmt);
	vfprintf(stderr, fmt, ap);
	va_end(ap);
	fputc('\n', stderr);
}

static void *xrealloc(void *p, size_t n)
{
	p = realloc(p, n);
	if (!p) {
		logf_("out of memory");
		abort();
	}
	return p;
}

static uint64_t now_ms(void)
{
	struct timespec ts;

	clock_gettime(CLOCK_MONOTONIC, &ts);
	return (uint64_t)ts.tv_sec * 1000 + (uint64_t)ts.tv_nsec / 1000000;
}

static void put16(uint8_t *p, uint32_t v) { p[0] = (uint8_t)v; p[1] = (uint8_t)(v >> 8); }
static void put32(uint8_t *p, uint32_t v) { put16(p, v); put16(p + 2, v >> 16); }
static uint32_t get16(const uint8_t *p) { return (uint32_t)p[0] | (uint32_t)p[1] << 8; }
static uint32_t get32(const uint8_t *p) { return get16(p) | get16(p + 2) << 16; }

static void set_flags(int fd, bool nonblock)
{
	fcntl(fd, F_SETFD, FD_CLOEXEC);
	if (nonblock)
		fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK);
}

/* ---- byte buffers: bytes p[off .. off + len) ---- */

struct buf {
	uint8_t *p;
	size_t off, len, cap;
};

static void buf_put(struct buf *b, const void *d, size_t n)
{
	if (b->off + b->len + n > b->cap) {
		if (b->off) {
			memmove(b->p, b->p + b->off, b->len);
			b->off = 0;
		}
		if (b->len + n > b->cap) {
			size_t cap = b->cap ? b->cap : 4096;

			while (cap < b->len + n)
				cap *= 2;
			b->p = xrealloc(b->p, cap);
			b->cap = cap;
		}
	}
	memcpy(b->p + b->off + b->len, d, n);
	b->len += n;
}

static void buf_drop(struct buf *b, size_t n)
{
	b->off += n;
	b->len -= n;
	if (!b->len)
		b->off = 0;
}

static void buf_clear(struct buf *b) { b->off = b->len = 0; }

static void buf_free(struct buf *b)
{
	free(b->p);
	memset(b, 0, sizeof(*b));
}

/* ---- the channel ---- */

static const char *chan_path = "/dev/beringia-chan";
static const char *listen_path;         /* -l: a Unix socket instead of the device */
static int listen_fd = -1;
static int chan = -1;                   /* the device, or the -l connection */
static uint64_t chan_retry_at;          /* when to try opening the device again */
static struct buf rxq, txq;             /* from and to the channel */

static void send_frame(unsigned type, unsigned flags, uint32_t sid, const void *payload, size_t len)
{
	uint8_t h[BCH_HDR];

	put16(h, BCH_MAGIC);
	h[2] = (uint8_t)type;
	h[3] = (uint8_t)flags;
	put32(h + 4, sid);
	put32(h + 8, (uint32_t)len);
	buf_put(&txq, h, sizeof(h));
	if (len)
		buf_put(&txq, payload, len);
}

static void send_hello(bool want_reply)
{
	uint8_t p[8 + 200];
	struct utsname u;
	int n;

	put32(p, BCH_VERSION);
	put32(p + 4, want_reply ? BCH_HELLO_REPLY : 0);
	if (uname(&u) != 0)
		memset(&u, 0, sizeof(u));
	n = snprintf((char *)p + 8, sizeof(p) - 8, "beringia-chand %d; %s %s; %s", BCH_VERSION, u.sysname, u.release,
		     u.nodename);
	if (n < 0)
		n = 0;
	if (n > (int)sizeof(p) - 9)
		n = (int)sizeof(p) - 9;
	send_frame(BCH_HELLO, 0, 0, p, 8 + (size_t)n);
}

static void send_window(uint32_t sid, uint32_t n)
{
	uint8_t p[4];

	put32(p, n);
	send_frame(BCH_WINDOW, 0, sid, p, sizeof(p));
}

static void send_exit(uint32_t sid, unsigned how, int code, const char *text)
{
	uint8_t p[8 + 256];
	size_t n = text ? strnlen(text, 256) : 0;

	memset(p, 0, 8);
	p[0] = (uint8_t)how;
	put32(p + 4, (uint32_t)code);
	memcpy(p + 8, text ? text : "", n);
	send_frame(BCH_EXIT, 0, sid, p, 8 + n);
}

/* ---- signals by name: the two ends' numbers differ (SIGUSR1 is 10 on Linux, 30 on macOS) ---- */

static const struct { const char *name; int sig; } signals[] = {
	{ "HUP", SIGHUP }, { "INT", SIGINT }, { "QUIT", SIGQUIT }, { "KILL", SIGKILL }, { "TERM", SIGTERM },
	{ "USR1", SIGUSR1 }, { "USR2", SIGUSR2 }, { "ALRM", SIGALRM }, { "PIPE", SIGPIPE }, { "CONT", SIGCONT },
	{ "STOP", SIGSTOP }, { "TSTP", SIGTSTP }, { "WINCH", SIGWINCH }, { "ABRT", SIGABRT }, { "SEGV", SIGSEGV },
	{ "BUS", SIGBUS }, { "ILL", SIGILL }, { "FPE", SIGFPE }, { "TRAP", SIGTRAP }, { "SYS", SIGSYS },
	{ "XCPU", SIGXCPU }, { "XFSZ", SIGXFSZ }, { "TTIN", SIGTTIN }, { "TTOU", SIGTTOU }, { "URG", SIGURG },
	{ "PROF", SIGPROF }, { "VTALRM", SIGVTALRM }, { "IO", SIGIO },
};

static int sig_number(const char *name)
{
	for (size_t i = 0; i < sizeof(signals) / sizeof(signals[0]); i++)
		if (strcmp(signals[i].name, name) == 0)
			return signals[i].sig;
	return 0;
}

static const char *sig_name(int sig, char *tmp, size_t len)
{
	for (size_t i = 0; i < sizeof(signals) / sizeof(signals[0]); i++)
		if (signals[i].sig == sig)
			return signals[i].name;
	snprintf(tmp, len, "SIG%d", sig);
	return tmp;
}

/* ---- sessions ---- */

struct session {
	struct session *next;
	uint32_t id;
	pid_t pid;              /* the session's first process, leader of its process group and session */
	bool reaped;            /* waitpid took it: status is valid */
	int status;
	bool abandoned;         /* the client is gone: no more frames; waiting to reap it */
	bool killed;
	int pty;                /* the pty's master, or -1 */
	int wfd;                /* stdin: a pipe's write end or the pty; -1 when closed */
	int rfd[2];             /* stdout, stderr: pipes' read ends, or the pty and -1 */
	struct buf inq;         /* stdin the child has not read yet (bounded by in_window) */
	bool in_eof;            /* the client's stdin ended: close wfd (pty: send VEOF) once inq is empty */
	uint32_t in_window;     /* the stdin window we advertised */
	uint32_t in_credit;     /* stdin bytes the child took since our last WINDOW */
	uint64_t out_window;    /* output bytes the client lets us send */
	uint64_t reaped_at, last_out, hup_at;
};

static struct session *sessions;
static unsigned nsessions;

static struct session *sess_find(uint32_t id)
{
	for (struct session *s = sessions; s; s = s->next)
		if (s->id == id)
			return s;
	return NULL;
}

static void sess_close_fds(struct session *s)
{
	if (s->pty >= 0) {
		close(s->pty);
	} else {
		if (s->wfd >= 0)
			close(s->wfd);
		for (int i = 0; i < 2; i++)
			if (s->rfd[i] >= 0)
				close(s->rfd[i]);
	}
	s->pty = s->wfd = s->rfd[0] = s->rfd[1] = -1;
}

static void sess_free(struct session *s)
{
	struct session **pp;

	for (pp = &sessions; *pp && *pp != s; pp = &(*pp)->next)
		;
	if (*pp)
		*pp = s->next;
	sess_close_fds(s);
	buf_free(&s->inq);
	nsessions--;
	free(s);
}

/* The client is gone or gave up: hang up the session's processes, and kill them if they do not go. */
static void sess_abandon(struct session *s)
{
	if (s->abandoned)
		return;
	s->abandoned = true;
	sess_close_fds(s);
	if (s->reaped) {
		sess_free(s);
		return;
	}
	if (verbose)
		logf_("session %u (pid %d) abandoned", s->id, (int)s->pid);
	kill(-s->pid, SIGHUP);
	kill(-s->pid, SIGCONT);         /* a stopped process takes its SIGHUP only when it runs */
	s->hup_at = now_ms();
}

static void abandon_all(void)
{
	for (struct session *s = sessions, *next; s; s = next) {
		next = s->next;         /* sess_abandon frees a session that was reaped already */
		sess_abandon(s);
	}
}

/* ---- starting a session ---- */

struct open_req {
	char **argv;
	size_t argc;
	char **env;
	size_t envc;
	char *user, *cwd, *term;
	bool pty;
	unsigned rows, cols;
	uint32_t window;
};

static void open_req_free(struct open_req *r)
{
	for (size_t i = 0; i < r->argc; i++)
		free(r->argv[i]);
	for (size_t i = 0; i < r->envc; i++)
		free(r->env[i]);
	free(r->argv);
	free(r->env);
	free(r->user);
	free(r->cwd);
	free(r->term);
}

static char *dup_field(const uint8_t *p, size_t n)
{
	char *s = xrealloc(NULL, n + 1);

	memcpy(s, p, n);
	s[n] = 0;
	return s;
}

/* Parses OPEN's fields; a field with a NUL inside (argv, environment, names) is refused. */
static const char *open_req_parse(struct open_req *r, const uint8_t *p, size_t len)
{
	memset(r, 0, sizeof(*r));
	r->window = BCH_WINDOW_DEFAULT;
	while (len) {
		unsigned tag;
		size_t n;

		if (len < 5)
			return "truncated field";
		tag = p[0];
		n = get32(p + 1);
		p += 5;
		len -= 5;
		if (n > len)
			return "truncated field";
		if (tag != BCH_T_PTY && tag != BCH_T_WINDOW && memchr(p, 0, n))
			return "NUL inside a field";
		switch (tag) {
		case BCH_T_ARG:
			if (r->argc >= MAX_FIELDS)
				return "too many arguments";
			r->argv = xrealloc(r->argv, (r->argc + 2) * sizeof(char *));
			r->argv[r->argc++] = dup_field(p, n);
			r->argv[r->argc] = NULL;
			break;
		case BCH_T_ENV:
			if (r->envc >= MAX_FIELDS)
				return "too many environment entries";
			if (!memchr(p, '=', n))
				return "environment entry without '='";
			r->env = xrealloc(r->env, (r->envc + 1) * sizeof(char *));
			r->env[r->envc++] = dup_field(p, n);
			break;
		case BCH_T_USER:
			free(r->user);
			r->user = dup_field(p, n);
			break;
		case BCH_T_CWD:
			free(r->cwd);
			r->cwd = dup_field(p, n);
			break;
		case BCH_T_PTY:
			if (n < 4 || memchr(p + 4, 0, n - 4))
				return "bad pty field";
			r->pty = true;
			r->rows = get16(p);
			r->cols = get16(p + 2);
			free(r->term);
			r->term = dup_field(p + 4, n - 4);
			break;
		case BCH_T_WINDOW:
			if (n != 4)
				return "bad window field";
			r->window = get32(p);
			break;
		default:
			break;          /* a newer client's field: ignored */
		}
		p += n;
		len -= n;
	}
	return NULL;
}

/* The environment a session starts with: the user's basics, then the client's NAME=VALUE entries over them. */
static char **build_env(const struct open_req *r, const struct passwd *pw)
{
	size_t cap = 16 + r->envc, n = 0;
	char **env = xrealloc(NULL, cap * sizeof(char *));
	char tmp[PATH_MAX + 16];

#define ADD(...) do { snprintf(tmp, sizeof(tmp), __VA_ARGS__); env[n++] = strdup(tmp); } while (0)
	ADD("HOME=%s", pw->pw_dir);
	ADD("USER=%s", pw->pw_name);
	ADD("LOGNAME=%s", pw->pw_name);
	ADD("SHELL=%s", pw->pw_shell && *pw->pw_shell ? pw->pw_shell : "/bin/sh");
#ifdef __APPLE__
	ADD("PATH=/usr/local/bin:/System/Cryptexes/App/usr/bin:/usr/bin:/bin:/usr/sbin:/sbin");
	{
		/* the user's own temporary directory (/var/folders/...), as a login gets it; valid after setuid */
		char dir[PATH_MAX];

		if (confstr(_CS_DARWIN_USER_TEMP_DIR, dir, sizeof(dir)) > 0)
			ADD("TMPDIR=%s", dir);
	}
#else
	ADD("PATH=/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin");
#endif
	ADD("LANG=en_US.UTF-8");
	if (r->pty)
		ADD("TERM=%s", r->term && *r->term ? r->term : "xterm-256color");
#undef ADD
	for (size_t i = 0; i < r->envc; i++) {
		size_t klen = (size_t)(strchr(r->env[i], '=') - r->env[i]) + 1, j;

		for (j = 0; j < n; j++)
			if (strncmp(env[j], r->env[i], klen) == 0)
				break;
		if (j < n)
			free(env[j]);
		else
			n++;
		env[j] = strdup(r->env[i]);
	}
	env[n] = NULL;
	return env;
}

/* In the child: report why it did not reach exec, and end. */
static void __attribute__((noreturn)) child_fail(int errfd, int code, const char *what, const char *arg)
{
	char msg[512];
	int n = snprintf(msg, sizeof(msg), "%c%s%s%s: %s", code, what, arg ? " " : "", arg ? arg : "", strerror(errno));

	if (n > 0 && write(errfd, msg, (size_t)(n < (int)sizeof(msg) ? n : (int)sizeof(msg) - 1)) < 0)
		_exit(127);
	_exit(code);
}

/* In the child, after fork: become the user, set up the environment and the directory, exec. */
static void __attribute__((noreturn)) child_exec(const struct open_req *r, const struct passwd *pw, int errfd)
{
	sigset_t none;
	char **env, *argv0 = NULL;
	const char *shell, *dir;

	signal(SIGPIPE, SIG_DFL);       /* ignored in the daemon, and an ignored signal stays ignored across exec */
	signal(SIGCHLD, SIG_DFL);
	signal(SIGTERM, SIG_DFL);
	signal(SIGHUP, SIG_DFL);
	sigemptyset(&none);
	sigprocmask(SIG_SETMASK, &none, NULL);
	if (geteuid() == 0) {
		if (initgroups(pw->pw_name, (int)pw->pw_gid) != 0)
			child_fail(errfd, 126, "initgroups", pw->pw_name);
		if (setgid(pw->pw_gid) != 0 || setuid(pw->pw_uid) != 0)
			child_fail(errfd, 126, "cannot become", pw->pw_name);
	}
	env = build_env(r, pw);
	dir = r->cwd && *r->cwd ? r->cwd : pw->pw_dir;
	if (chdir(dir) != 0) {
		if (r->cwd && *r->cwd)
			child_fail(errfd, 126, "cannot change to", dir);
		if (chdir("/") != 0)    /* no home: the shell starts in / as login(1) does */
			child_fail(errfd, 126, "cannot change to", "/");
	}
	environ = env;                  /* execvp searches this environment's PATH */
	if (r->argc) {
		execvp(r->argv[0], r->argv);
		child_fail(errfd, errno == ENOENT ? 127 : 126, "cannot run", r->argv[0]);
	}
	shell = pw->pw_shell && *pw->pw_shell ? pw->pw_shell : "/bin/sh";
	argv0 = xrealloc(NULL, strlen(shell) + 2);
	argv0[0] = '-';                 /* a login shell, as login(1) starts it */
	strcpy(argv0 + 1, strrchr(shell, '/') ? strrchr(shell, '/') + 1 : shell);
	execl(shell, argv0, (char *)NULL);
	child_fail(errfd, 126, "cannot run", shell);
}

static void sess_open(uint32_t sid, const uint8_t *p, size_t len)
{
	struct open_req r;
	const char *err;
	struct passwd *pw;
	struct session *s;
	int in[2] = { -1, -1 }, out[2] = { -1, -1 }, errp[2] = { -1, -1 }, ep[2] = { -1, -1 }, master = -1;
	pid_t pid;
	char msg[512];
	ssize_t n;
	uint8_t opened[8];

	if (sid == 0 || sess_find(sid)) {
		logf_("OPEN for session %u, which %s", sid, sid ? "is open already" : "is reserved");
		return;
	}
	if (nsessions >= MAX_SESSIONS) {
		send_exit(sid, BCH_FAILED, 1, "too many sessions");
		return;
	}
	if ((err = open_req_parse(&r, p, len))) {
		send_exit(sid, BCH_FAILED, 1, err);
		open_req_free(&r);
		return;
	}
	if (r.user && *r.user) {
		pw = getpwnam(r.user);
	} else {
		pw = getpwnam(default_user);
		if (!pw)
			pw = getpwuid(geteuid());
	}
	if (!pw) {
		snprintf(msg, sizeof(msg), "no user %s", r.user && *r.user ? r.user : default_user);
		send_exit(sid, BCH_FAILED, 1, msg);
		open_req_free(&r);
		return;
	}
	if (geteuid() != 0 && pw->pw_uid != geteuid()) {
		snprintf(msg, sizeof(msg), "cannot run as %s: the daemon does not run as root", pw->pw_name);
		send_exit(sid, BCH_FAILED, 1, msg);
		open_req_free(&r);
		return;
	}

	if (pipe(ep) != 0)
		goto fail;
	set_flags(ep[0], false);
	set_flags(ep[1], false);
	if (r.pty) {
		struct winsize ws = { .ws_row = (unsigned short)(r.rows ? r.rows : 24),
				      .ws_col = (unsigned short)(r.cols ? r.cols : 80) };

		pid = forkpty(&master, NULL, NULL, &ws);
	} else {
		if (pipe(in) != 0 || pipe(out) != 0 || pipe(errp) != 0)
			goto fail;
		pid = fork();
	}
	if (pid < 0)
		goto fail;
	if (pid == 0) {
		close(ep[0]);
		if (!r.pty) {
			setsid();       /* its own process group: a signal or the hangup reaches what it starts */
			if (dup2(in[0], 0) < 0 || dup2(out[1], 1) < 0 || dup2(errp[1], 2) < 0)
				child_fail(ep[1], 126, "dup2", NULL);
			close(in[0]), close(in[1]), close(out[0]), close(out[1]), close(errp[0]), close(errp[1]);
		}
		child_exec(&r, pw, ep[1]);
	}
	close(ep[1]);
	ep[1] = -1;
	/* The child closes ep[1] by exec (close-on-exec) or writes why it failed first. */
	do
		n = read(ep[0], msg, sizeof(msg) - 1);
	while (n < 0 && errno == EINTR);
	close(ep[0]);
	ep[0] = -1;
	if (n > 0) {
		int st;

		msg[n] = 0;
		while (waitpid(pid, &st, 0) < 0 && errno == EINTR)
			;
		if (master >= 0)
			close(master);
		for (int i = 0; i < 2; i++) {
			if (in[i] >= 0) close(in[i]);
			if (out[i] >= 0) close(out[i]);
			if (errp[i] >= 0) close(errp[i]);
		}
		send_exit(sid, BCH_FAILED, (unsigned char)msg[0], msg + 1);
		if (verbose)
			logf_("session %u: %s", sid, msg + 1);
		open_req_free(&r);
		return;
	}

	s = xrealloc(NULL, sizeof(*s));
	memset(s, 0, sizeof(*s));
	s->id = sid;
	s->pid = pid;
	s->in_window = BCH_WINDOW_DEFAULT;
	s->out_window = r.window;
	s->last_out = now_ms();
	if (r.pty) {
		set_flags(master, true);
		s->pty = s->wfd = s->rfd[0] = master;
		s->rfd[1] = -1;
	} else {
		close(in[0]);
		close(out[1]);
		close(errp[1]);
		set_flags(in[1], true);
		set_flags(out[0], true);
		set_flags(errp[0], true);
		s->pty = -1;
		s->wfd = in[1];
		s->rfd[0] = out[0];
		s->rfd[1] = errp[0];
	}
	s->next = sessions;
	sessions = s;
	nsessions++;
	put32(opened, (uint32_t)pid);
	put32(opened + 4, s->in_window);
	send_frame(BCH_OPENED, 0, sid, opened, sizeof(opened));
	logf_("session %u: pid %d as %s%s: %s", sid, (int)pid, pw->pw_name, r.pty ? " on a pty" : "",
	      r.argc ? r.argv[0] : "login shell");
	open_req_free(&r);
	return;

fail:
	snprintf(msg, sizeof(msg), "cannot start: %s", strerror(errno));
	for (int i = 0; i < 2; i++) {
		if (in[i] >= 0) close(in[i]);
		if (out[i] >= 0) close(out[i]);
		if (errp[i] >= 0) close(errp[i]);
		if (ep[i] >= 0) close(ep[i]);
	}
	send_exit(sid, BCH_FAILED, 1, msg);
	open_req_free(&r);
}

/* ---- what the client sends ---- */

/* The child's stdin is done: close it, or on a pty send the end-of-file character (the pty stays the output). */
static void sess_stdin_end(struct session *s)
{
	if (s->wfd < 0)
		return;
	if (s->pty >= 0) {
		struct termios t;
		char eof = 4;

		if (tcgetattr(s->pty, &t) == 0 && t.c_cc[VEOF] != _POSIX_VDISABLE)
			eof = (char)t.c_cc[VEOF];
		if (write(s->pty, &eof, 1) < 0 && verbose)
			logf_("session %u: VEOF: %s", s->id, strerror(errno));
		s->wfd = -1;
	} else {
		close(s->wfd);
		s->wfd = -1;
	}
}

static void sess_write_stdin(struct session *s)
{
	while (s->wfd >= 0 && s->inq.len) {
		ssize_t n = write(s->wfd, s->inq.p + s->inq.off, s->inq.len);

		if (n < 0) {
			if (errno == EINTR)
				continue;
			if (errno == EAGAIN)
				return;
			/* the child closed its stdin (EPIPE): what is left is dropped, and the client gets the credit back */
			s->in_credit += (uint32_t)s->inq.len;
			buf_clear(&s->inq);
			if (s->pty < 0)
				close(s->wfd);
			s->wfd = -1;
			break;
		}
		buf_drop(&s->inq, (size_t)n);
		s->in_credit += (uint32_t)n;
	}
	if (s->in_credit >= s->in_window / 2 || (s->wfd < 0 && s->in_credit)) {
		send_window(s->id, s->in_credit);
		s->in_credit = 0;
	}
	if (s->in_eof && !s->inq.len)
		sess_stdin_end(s);
}

static void handle_frame(unsigned type, unsigned flags, uint32_t sid, const uint8_t *p, size_t len)
{
	struct session *s;

	if (type == BCH_HELLO) {
		uint32_t hflags = len >= 8 ? get32(p + 4) : 0;

		if (len > 8)
			logf_("peer: %.*s", (int)(len - 8 > 200 ? 200 : len - 8), (const char *)p + 8);
		if (hflags & BCH_HELLO_REPLY) {
			/* the other end started a new stream: whatever it had open is gone */
			abandon_all();
			send_hello(false);
		}
		return;
	}
	if (type == BCH_OPEN) {
		sess_open(sid, p, len);
		return;
	}
	s = sess_find(sid);
	if (!s || s->abandoned)
		return;                 /* frames of a session that ended meanwhile */
	switch (type) {
	case BCH_DATA:
		if (s->wfd < 0 || s->in_eof) {
			s->in_credit += (uint32_t)len;  /* nobody reads it: give the window back */
			sess_write_stdin(s);
			break;
		}
		buf_put(&s->inq, p, len);
		sess_write_stdin(s);
		break;
	case BCH_EOF:
		if (flags == BCH_STDIN && !s->in_eof) {
			s->in_eof = true;
			sess_write_stdin(s);
		}
		break;
	case BCH_WINDOW:
		if (len >= 4)
			s->out_window += get32(p);
		break;
	case BCH_SIGNAL: {
		char name[16];
		int sig;

		if (len == 0 || len >= sizeof(name))
			break;
		memcpy(name, p, len);
		name[len] = 0;
		if (!(sig = sig_number(name)))
			break;
		if (!s->reaped) {
			pid_t pg = s->pid;

			if (s->pty >= 0) {
				pid_t fg = tcgetpgrp(s->pty);   /* the job in the foreground of the session's terminal */

				if (fg > 0)
					pg = fg;
			}
			kill(-pg, sig);
		}
		break;
	}
	case BCH_RESIZE:
		if (len >= 4 && s->pty >= 0) {
			struct winsize ws = { .ws_row = (unsigned short)get16(p), .ws_col = (unsigned short)get16(p + 2) };

			ioctl(s->pty, TIOCSWINSZ, &ws);
		}
		break;
	case BCH_CLOSE:
		sess_abandon(s);
		break;
	default:
		break;
	}
}

/* ---- the sessions' output and ends ---- */

static void sess_read_output(struct session *s, int i, uint64_t now)
{
	uint8_t data[CHUNK];
	size_t want = s->out_window < CHUNK ? (size_t)s->out_window : CHUNK;
	ssize_t n;

	if (!want)
		return;
	n = read(s->rfd[i], data, want);
	if (n > 0) {
		send_frame(BCH_DATA, s->pty >= 0 ? BCH_STDOUT : (unsigned)(i + 1), s->id, data, (size_t)n);
		s->out_window -= (uint64_t)n;
		s->last_out = now;
		return;
	}
	if (n < 0 && (errno == EAGAIN || errno == EINTR))
		return;
	/* end of file; on a pty, EIO once no process has the terminal open any more */
	send_frame(BCH_EOF, s->pty >= 0 ? BCH_STDOUT : (unsigned)(i + 1), s->id, NULL, 0);
	if (s->pty >= 0) {
		s->rfd[0] = -1;
		s->wfd = -1;            /* the master stays open (closed with the session) */
	} else {
		close(s->rfd[i]);
		s->rfd[i] = -1;
	}
}

/* Ends a session whose process was reaped once its output is done; kills an abandoned one that does not go. */
static void sess_check(struct session *s, uint64_t now)
{
	bool open_out = s->rfd[0] >= 0 || s->rfd[1] >= 0;
	bool blocked = s->out_window == 0 || txq.len >= TXQ_HIGH;
	char tmp[16];

	if (s->abandoned) {
		if (s->reaped)
			sess_free(s);
		else if (!s->killed && now - s->hup_at >= KILL_MS) {
			kill(-s->pid, SIGKILL);
			s->killed = true;
		}
		return;
	}
	if (!s->reaped)
		return;
	if (blocked)
		s->last_out = now;      /* output held back by flow control is not idle */
	/* Something it started may keep its output open (`sleep 100 &`): end the session once that is idle */
	if (open_out && (now - s->last_out < LINGER_MS || now - s->reaped_at < LINGER_MS))
		return;
	if (WIFSIGNALED(s->status))
		send_exit(s->id, BCH_SIGNALED, WTERMSIG(s->status), sig_name(WTERMSIG(s->status), tmp, sizeof(tmp)));
	else
		send_exit(s->id, BCH_EXITED, WEXITSTATUS(s->status), NULL);
	if (verbose)
		logf_("session %u: pid %d ended (status %#x)", s->id, (int)s->pid, s->status);
	sess_free(s);
}

static int sigpipe_fd[2] = { -1, -1 };
static volatile sig_atomic_t stop_requested;

static void on_signal(int sig)
{
	int saved = errno;
	char c = (char)sig;

	if (sig == SIGTERM || sig == SIGINT)
		stop_requested = 1;
	if (write(sigpipe_fd[1], &c, 1) < 0) {
		/* the pipe is full: a wakeup is pending anyway */
	}
	errno = saved;
}

static void reap(void)
{
	int st;
	pid_t pid;

	while ((pid = waitpid(-1, &st, WNOHANG)) > 0) {
		for (struct session *s = sessions; s; s = s->next) {
			if (s->pid == pid && !s->reaped) {
				s->reaped = true;
				s->status = st;
				s->reaped_at = now_ms();
				break;
			}
		}
	}
}

/* ---- opening the channel, resets ---- */

static void chan_reset(const char *why)
{
	logf_("reset (%s): %u session%s abandoned", why, nsessions, nsessions == 1 ? "" : "s");
	abandon_all();
	buf_clear(&rxq);
	buf_clear(&txq);
}

static void chan_close(const char *why)
{
	if (chan >= 0)
		close(chan);
	chan = -1;
	chan_reset(why);
	chan_retry_at = now_ms() + (listen_path ? 0 : REOPEN_MS);
}

static void chan_open(void)
{
	static int last_errno = -1;

	if (listen_path) {
		int fd = accept(listen_fd, NULL, NULL);

		if (fd < 0)
			return;
		set_flags(fd, true);
		chan = fd;
		logf_("connection on %s", listen_path);
	} else {
		int fd = open(chan_path, O_RDWR | O_NONBLOCK | O_CLOEXEC);

		if (fd < 0) {
			if (errno != last_errno)
				logf_("cannot open %s: %s; trying every %d s", chan_path, strerror(errno), REOPEN_MS / 1000);
			last_errno = errno;
			chan_retry_at = now_ms() + REOPEN_MS;
			return;
		}
		last_errno = -1;
		chan = fd;
		logf_("opened %s", chan_path);
	}
	buf_clear(&rxq);
	buf_clear(&txq);
	send_hello(true);
}

static void chan_read(void)
{
	uint8_t data[65536];
	ssize_t n = read(chan, data, sizeof(data));

	if (n < 0) {
		if (errno == EAGAIN || errno == EINTR)
			return;
		if (errno == ECONNRESET && !listen_path) {
			chan_reset("the Linux end restarted");
			send_hello(true);
			return;
		}
		chan_close(strerror(errno));
		return;
	}
	if (n == 0) {
		chan_close(listen_path ? "the connection closed" : "end of file");
		return;
	}
	buf_put(&rxq, data, (size_t)n);
	while (rxq.len >= BCH_HDR && chan >= 0) {
		const uint8_t *h = rxq.p + rxq.off;
		size_t plen = get32(h + 8);

		if (get16(h) != BCH_MAGIC || plen > BCH_MAX_PAYLOAD) {
			/* lost framing: reopening resets both ends of the stream (the device reports it to Linux) */
			chan_close("bad frame");
			return;
		}
		if (rxq.len < BCH_HDR + plen)
			break;
		handle_frame(h[2], h[3], get32(h + 4), h + BCH_HDR, plen);
		buf_drop(&rxq, BCH_HDR + plen);
	}
}

static void chan_write(void)
{
	ssize_t n = write(chan, txq.p + txq.off, txq.len);

	if (n > 0) {
		buf_drop(&txq, (size_t)n);
		return;
	}
	if (n < 0 && (errno == EAGAIN || errno == EINTR))
		return;
	if (n < 0 && errno == ECONNRESET && !listen_path) {
		chan_reset("the Linux end restarted");
		send_hello(true);
		return;
	}
	chan_close(n < 0 ? strerror(errno) : "short write");
}

static int listen_on(const char *path)
{
	struct sockaddr_un sa = { .sun_family = AF_UNIX };
	int fd;

	if (strlen(path) >= sizeof(sa.sun_path)) {
		logf_("socket path too long: %s", path);
		exit(2);
	}
	strcpy(sa.sun_path, path);
	unlink(path);
	fd = socket(AF_UNIX, SOCK_STREAM, 0);
	if (fd < 0 || bind(fd, (struct sockaddr *)&sa, sizeof(sa)) != 0 || listen(fd, 4) != 0) {
		logf_("cannot listen on %s: %s", path, strerror(errno));
		exit(2);
	}
	set_flags(fd, true);
	return fd;
}

static void usage(void)
{
	fprintf(stderr, "usage: beringia-chand [-v] [-u USER] [-l SOCKET | DEVICE]\n");
	exit(2);
}

int main(int argc, char **argv)
{
	struct sigaction sa;
	int c;

	while ((c = getopt(argc, argv, "vu:l:")) != -1) {
		switch (c) {
		case 'v': verbose = true; break;
		case 'u': default_user = optarg; break;
		case 'l': listen_path = optarg; break;
		default: usage();
		}
	}
	if (optind < argc)
		chan_path = argv[optind++];
	if (optind < argc)
		usage();
	setvbuf(stderr, NULL, _IOLBF, 0);

	if (pipe(sigpipe_fd) != 0) {
		logf_("pipe: %s", strerror(errno));
		return 1;
	}
	set_flags(sigpipe_fd[0], true);
	set_flags(sigpipe_fd[1], true);
	memset(&sa, 0, sizeof(sa));
	sa.sa_handler = on_signal;
	sa.sa_flags = SA_RESTART;
	sigemptyset(&sa.sa_mask);
	sigaction(SIGCHLD, &sa, NULL);
	sigaction(SIGTERM, &sa, NULL);
	sigaction(SIGINT, &sa, NULL);
	signal(SIGPIPE, SIG_IGN);
	signal(SIGHUP, SIG_IGN);
	if (listen_path)
		listen_fd = listen_on(listen_path);
	logf_("started (pid %d, uid %d), default user %s, on %s%s", (int)getpid(), (int)geteuid(), default_user,
	      listen_path ? "socket " : "", listen_path ? listen_path : chan_path);

	while (!stop_requested) {
		fd_set rd, wr;
		int maxfd = sigpipe_fd[0];
		uint64_t now = now_ms();
		struct timeval tv, *tvp = NULL;
		bool timed = false;

		FD_ZERO(&rd);
		FD_ZERO(&wr);
		FD_SET(sigpipe_fd[0], &rd);
#define WATCH(fd, set) do { FD_SET(fd, set); if ((fd) > maxfd) maxfd = (fd); } while (0)
		if (chan >= 0) {
			WATCH(chan, &rd);
			if (txq.len)
				WATCH(chan, &wr);
		} else if (listen_path) {
			WATCH(listen_fd, &rd);
		} else {
			if (now >= chan_retry_at)
				chan_open();
			timed = chan < 0;
			if (chan >= 0) {
				WATCH(chan, &rd);
				WATCH(chan, &wr);       /* the HELLO */
			}
		}
		for (struct session *s = sessions; s; s = s->next) {
			if (!s->abandoned && s->out_window && txq.len < TXQ_HIGH)
				for (int i = 0; i < 2; i++)
					if (s->rfd[i] >= 0)
						WATCH(s->rfd[i], &rd);
			if (s->wfd >= 0 && s->inq.len)
				WATCH(s->wfd, &wr);
			if (s->reaped || s->abandoned)
				timed = true;   /* lingering output, or a SIGKILL to come */
		}
#undef WATCH
		if (timed) {
			tv.tv_sec = 0;
			tv.tv_usec = 100000;
			tvp = &tv;
		}
		if (select(maxfd + 1, &rd, &wr, NULL, tvp) < 0) {
			if (errno == EINTR)
				continue;
			logf_("select: %s", strerror(errno));
			return 1;
		}
		now = now_ms();
		if (FD_ISSET(sigpipe_fd[0], &rd)) {
			char drain[64];

			while (read(sigpipe_fd[0], drain, sizeof(drain)) > 0)
				;
			reap();
		}
		if (listen_path && chan < 0 && FD_ISSET(listen_fd, &rd))
			chan_open();
		else if (chan >= 0 && FD_ISSET(chan, &rd))
			chan_read();
		/* frames may have changed every session (and freed some): look again below rather than trust the sets */
		for (struct session *s = sessions, *next; s; s = next) {
			next = s->next;
			for (int i = 0; i < 2; i++)
				if (s->rfd[i] >= 0 && !s->abandoned && FD_ISSET(s->rfd[i], &rd) && txq.len < TXQ_HIGH)
					sess_read_output(s, i, now);
			if (s->wfd >= 0 && s->inq.len && FD_ISSET(s->wfd, &wr))
				sess_write_stdin(s);
			sess_check(s, now);
		}
		if (chan >= 0 && txq.len)
			chan_write();       /* nonblocking: as much as the channel takes now */
	}
	logf_("stopping: %u session%s abandoned", nsessions, nsessions == 1 ? "" : "s");
	for (struct session *s = sessions; s; s = s->next)
		if (!s->reaped)
			kill(-s->pid, SIGHUP);
	return 0;
}
