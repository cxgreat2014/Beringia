#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Size limits for the WSL distribution's own logs, and each kernel message kept once, in the journal.
#
#   sudo scripts/host/wsl-logs.sh            install: write the files that differ (idempotent); restart what reads them
#   scripts/host/wsl-logs.sh --check         report what differs from that; change nothing (exit status 1 if anything)
#   scripts/host/wsl-logs.sh --root DIR ...  the same on the tree DIR in place of / (tests): no service is touched
#
# Why (docs/setup/wsl2.md, "The distribution's logs"): Beringia's modules print a lot into the kernel log, and Ubuntu
# keeps each kernel line three times, in the journal and in rsyslog's /var/log/syslog and /var/log/kern.log, the last two
# with no size limit (logrotate turns them weekly; one week held 3.9 GB in each). The files:
#
#   /etc/systemd/journald.conf.d/beringia.conf          the journal's limits: the kernel's messages are kept here only
#   /etc/rsyslog.d/10-beringia-kmsg.conf                rsyslog drops what its imklog reads from the kernel
#   /etc/logrotate.d/rsyslog                            gets "maxsize 50M" (the original goes to /var/backups/beringia-wsl-logs/)
#   /etc/systemd/system/logrotate.timer.d/beringia.conf logrotate every hour instead of every day, so maxsize holds
set -euo pipefail

journal_max_use=6G      # about 3 days of the busiest week measured (docs/setup/wsl2.md)
journal_max_file=128M
journal_max_files=500   # journald's default, 100 files, binds first: its files close at about 40 MB
journal_runtime_max=64M # /run/log/journal, only until the journal moves to /var/log at boot
rotate_maxsize=50M      # rsyslog's files without kernel lines: 12 MB in the busiest week measured

die() { echo "wsl-logs.sh: $*" >&2; exit 1; }

root=/ check=0
while [ $# -gt 0 ]; do
	case $1 in
	--check) check=1 ;;
	--root) [ $# -ge 2 ] || die "--root needs a directory"; root=$2; shift ;;
	-h | --help) sed -n '3,7p' "$0"; exit 0 ;;
	*) die "unknown argument: $1" ;;
	esac
	shift
done
[ -d "$root" ] || die "no directory $root"
root=${root%/}    # "" for /
live=0
[ -n "$root" ] || live=1
[ "$check" = 1 ] || [ "$live" = 0 ] || [ "$(id -u)" = 0 ] || die "run as root (or --check)"

journald_conf="$root/etc/systemd/journald.conf.d/beringia.conf"
rsyslog_conf="$root/etc/rsyslog.d/10-beringia-kmsg.conf"
logrotate_conf="$root/etc/logrotate.d/rsyslog"
timer_conf="$root/etc/systemd/system/logrotate.timer.d/beringia.conf"
backup_dir="$root/var/backups/beringia-wsl-logs"

journald_want() {
	cat <<EOF
# Written by Beringia's scripts/host/wsl-logs.sh (docs/setup/wsl2.md, "The distribution's logs").
# The journal is the one place the distribution keeps the kernel's messages: rsyslog drops its copy
# (/etc/rsyslog.d/10-beringia-kmsg.conf). A kernel line takes about 470 bytes here; measured on 2026-12-07,
# 4.2 million kernel lines a day in the busiest week (2.0 GB of journal a day), 7.9 million on its worst day (3.7 GB).
[Journal]
SystemMaxUse=$journal_max_use
SystemMaxFileSize=$journal_max_file
SystemMaxFiles=$journal_max_files
RuntimeMaxUse=$journal_runtime_max
EOF
}

rsyslog_want() {
	cat <<'EOF'
# Written by Beringia's scripts/host/wsl-logs.sh (docs/setup/wsl2.md, "The distribution's logs").
# The kernel's messages are kept in the journal only (journalctl -k; journalctl _TRANSPORT=kernel across boots).
# /etc/rsyslog.conf loads imklog, which still reads them; drop them here, before 50-default.conf would write each one
# to /var/log/syslog and again to /var/log/kern.log.
if $inputname == "imklog" then stop
EOF
}

timer_want() {
	cat <<'EOF'
# Written by Beringia's scripts/host/wsl-logs.sh (docs/setup/wsl2.md, "The distribution's logs").
# Every hour, so that maxsize in /etc/logrotate.d/rsyslog holds within an hour's writes. Logs rotated daily or
# weekly still rotate daily or weekly: logrotate keeps the time of each rotation in its state file.
[Timer]
OnCalendar=
OnCalendar=hourly
AccuracySec=5min
EOF
}

logrotate_want() {	# FILE: its text with one "maxsize" line, after the stanza's period (or after its "{")
	awk -v want="$rotate_maxsize" '
		function indent() { match($0, /^[ \t]*/); return substr($0, 1, RLENGTH) }
		NR == FNR { if ($1 == "maxsize") has_max = 1; if (NF == 1 && $1 ~ /^(hourly|daily|weekly|monthly|yearly)$/) has_period = 1; next }
		$1 == "maxsize" { if (!done) print indent() "maxsize " want; done = 1; next }
		{ print }
		!done && !has_max && (has_period ? (NF == 1 && $1 ~ /^(hourly|daily|weekly|monthly|yearly)$/) : /\{[ \t]*$/) {
			print (has_period ? indent() : "\t") "maxsize " want; done = 1
		}
	' "$1" "$1"
}

changed=() differs=0
# put FILE WANT-TEXT: compare, then (not --check) write it in one step
put() {
	local f=$1 want=$2 tmp
	if [ -f "$f" ] && [ "$(cat "$f")" = "$want" ]; then
		echo "ok       ${f#"$root"}"
		return
	fi
	differs=1
	if [ "$check" = 1 ]; then
		echo "differs  ${f#"$root"}"
		if [ -f "$f" ]; then diff -u "$f" <(printf '%s\n' "$want") | sed 's/^/         /' || true; fi
		return
	fi
	mkdir -p "$(dirname "$f")"
	tmp=$(mktemp "$root/etc/.wsl-logs.XXXXXX")
	printf '%s\n' "$want" > "$tmp"
	chmod 644 "$tmp"
	mv -f "$tmp" "$f"
	changed+=("${f#"$root"}")
	echo "wrote    ${f#"$root"}"
}

put "$journald_conf" "$(journald_want)"
put "$rsyslog_conf" "$(rsyslog_want)"
put "$timer_conf" "$(timer_want)"
if [ -f "$logrotate_conf" ]; then
	want=$(logrotate_want "$logrotate_conf")
	if [ "$check" = 0 ] && [ "$(cat "$logrotate_conf")" != "$want" ] && [ ! -e "$backup_dir/logrotate.d-rsyslog" ]; then
		mkdir -p "$backup_dir"
		cp -p "$logrotate_conf" "$backup_dir/logrotate.d-rsyslog"
		echo "saved    ${logrotate_conf#"$root"} as ${backup_dir#"$root"}/logrotate.d-rsyslog"
	fi
	put "$logrotate_conf" "$want"
else
	echo "missing  ${logrotate_conf#"$root"} (no rsyslog package?): nothing to limit there"
fi

if [ "$check" = 1 ]; then
	[ "$live" = 0 ] || {
		echo "journal: $(journalctl --disk-usage 2> /dev/null || echo unknown)"
		for f in /var/log/syslog /var/log/kern.log; do [ ! -f "$f" ] || echo "$f: $(stat -c %s "$f") bytes"; done
	}
	exit "$differs"
fi
[ "$live" = 1 ] && [ ${#changed[@]} -gt 0 ] || exit 0

for f in "${changed[@]}"; do
	case $f in
	/etc/rsyslog.d/*)
		rsyslogd -N1 > /dev/null 2>&1 || { rm -f "$rsyslog_conf"; die "rsyslogd -N1 rejects $f; removed it"; }
		systemctl restart rsyslog ;;
	/etc/systemd/journald.conf.d/*) systemctl restart systemd-journald ;;
	/etc/systemd/system/*) systemctl daemon-reload; systemctl restart logrotate.timer ;;
	/etc/logrotate.d/*) logrotate -d /etc/logrotate.conf > /dev/null 2>&1 || die "logrotate -d /etc/logrotate.conf fails" ;;
	esac
done
echo "journal: $(journalctl --disk-usage)"
