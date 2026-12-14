// SPDX-License-Identifier: GPL-2.0-only
/*
 * beringia-mount: macOS's side of BeringiaFS's mounts (docs/adr/0010-host-filesystem.md). Run by launchd at boot
 * (beringia image patch fs-mount), as root:
 *
 *   beringia-mount [-u USER] DRIVE...
 *
 * mounts each DRIVE that Linux's beringia-fsd serves at /Volumes/DRIVE, for USER (default beringia: every file is
 * that user's), trying again every 2 s while the server is not there yet (ENXIO). Then it waits; at SIGTERM (launchd's
 * shutdown) it unmounts them, forcibly if they stay busy, and removes the mount points it made.
 */
#include <sys/types.h>
#include <sys/mount.h>
#include <sys/stat.h>
#include <errno.h>
#include <pwd.h>
#include <signal.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#define MAX_DRIVES 26

struct bfs_mount_args {                 /* native/macos/kexts/BeringiaFS */
	uint32_t version;
	char drive[32];
	uint32_t uid;
	uint32_t gid;
	uint32_t flags;
};

static volatile sig_atomic_t stopping;

static void logf_(const char *fmt, ...) __attribute__((format(printf, 1, 2)));
static void logf_(const char *fmt, ...)
{
	char stamp[32];
	time_t t = time(NULL);
	struct tm tm;
	va_list ap;

	strftime(stamp, sizeof(stamp), "%Y-%m-%d %H:%M:%S", localtime_r(&t, &tm));
	fprintf(stderr, "%s beringia-mount: ", stamp);
	va_start(ap, fmt);
	vfprintf(stderr, fmt, ap);
	va_end(ap);
	fputc('\n', stderr);
}

static void on_term(int sig)
{
	(void)sig;
	stopping = 1;
}

int main(int argc, char **argv)
{
	const char *user = "beringia";
	char points[MAX_DRIVES][64];
	bool mounted[MAX_DRIVES] = { false }, made[MAX_DRIVES] = { false };
	int ndrives, left, c, lastErr[MAX_DRIVES];
	struct passwd *pw;

	while ((c = getopt(argc, argv, "u:")) != -1) {
		if (c == 'u')
			user = optarg;
		else
			goto usage;
	}
	ndrives = argc - optind;
	if (ndrives < 1 || ndrives > MAX_DRIVES) {
usage:
		fprintf(stderr, "usage: beringia-mount [-u USER] DRIVE...\n");
		return 2;
	}
	setvbuf(stderr, NULL, _IOLBF, 0);
	signal(SIGTERM, on_term);
	signal(SIGINT, on_term);
	if (!(pw = getpwnam(user)))
		pw = getpwuid(0);
	for (int i = 0; i < ndrives; i++) {
		const char *d = argv[optind + i];

		if (!*d || strchr(d, '/') || strlen(d) >= 32) {
			logf_("bad drive name %s", d);
			return 2;
		}
		snprintf(points[i], sizeof(points[i]), "/Volumes/%s", d);
		lastErr[i] = -1;
	}
	logf_("mounting %d drive%s for %s (uid %d)", ndrives, ndrives == 1 ? "" : "s", pw->pw_name, (int)pw->pw_uid);
	left = ndrives;
	while (!stopping && left) {
		for (int i = 0; i < ndrives; i++) {
			struct bfs_mount_args a;

			if (mounted[i])
				continue;
			if (!made[i]) {
				if (mkdir(points[i], 0755) == 0) {
					made[i] = true;
					chown(points[i], pw->pw_uid, pw->pw_gid);
				} else if (errno != EEXIST) {
					logf_("mkdir %s: %s", points[i], strerror(errno));
					continue;
				}
			}
			memset(&a, 0, sizeof(a));
			a.version = 1;
			strlcpy(a.drive, argv[optind + i], sizeof(a.drive));
			a.uid = pw->pw_uid;
			a.gid = pw->pw_gid;
			if (mount("beringiafs", points[i], MNT_NOSUID | MNT_NODEV, &a) == 0) {
				mounted[i] = true;
				left--;
				logf_("%s mounted at %s", a.drive, points[i]);
			} else if (errno != lastErr[i]) {
				lastErr[i] = errno;
				logf_("%s: %s%s", a.drive, strerror(errno),
				      errno == ENXIO ? " (no server yet: trying every 2 s)" : "");
			}
		}
		if (left)
			sleep(2);
	}
	while (!stopping)
		pause();
	for (int i = 0; i < ndrives; i++) {
		if (!mounted[i])
			continue;
		if (unmount(points[i], 0) != 0) {
			logf_("unmount %s: %s; forcing", points[i], strerror(errno));
			if (unmount(points[i], MNT_FORCE) != 0) {
				logf_("unmount -f %s: %s", points[i], strerror(errno));
				continue;
			}
		}
		logf_("unmounted %s", points[i]);
		if (made[i])
			rmdir(points[i]);
	}
	return 0;
}
