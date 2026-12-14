#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# `beringia console-check` on made-up run directories: a run's console copies must hold only its own bytes.
#   bash tests/run/console-check.sh [BERINGIA-PROGRAM]
# Exit status 1 if a check fails.
set -u
root=$(cd "$(dirname "$0")/../.." && pwd)
cli=${1:-}
if [ -z "$cli" ]; then
	for c in "$root/target/beringia" "$root/target/release/beringia" "$root/target/debug/beringia"; do
		if [ -x "$c" ]; then cli=$c; break; fi
	done
fi
[ -n "$cli" ] || { echo "no beringia program in $root/target"; exit 1; }
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
checks=0 fails=0
ok() { checks=$((checks + 1)); echo "ok   $1"; }
bad() { checks=$((checks + 1)); fails=$((fails + 1)); echo "FAIL $1"; }
expect() {	# NAME WANT_RC WANT_REGEX DIR ID [PREFIX]
	local name=$1 want_rc=$2 want=$3 out rc
	shift 3
	out=$("$cli" console-check "$@" 2>&1); rc=$?
	if [ "$rc" = "$want_rc" ] && [[ $out =~ $want ]]; then ok "$name"; else bad "$name (rc=$rc: $out)"; fi
}
lines() {	# N TAG: N lines of filler
	local i
	for ((i = 0; i < $1; i++)); do printf '[%6d.000000] %s filler line %d\r\n' "$i" "$2" "$i"; done
}
run() { mkdir -p "$tmp/$1"; echo "$tmp/$1"; }

# 1. The run's own part: its marker first, another instance's run in it, small files.
d=$(run own)
{ printf '[ 10.0] beringia: run 20261207-120000 begins\r\n'; lines 50 own
  printf '[ 20.0] beringia1: run 20261207-120100-i1 begins\r\n'; lines 50 own; } > "$d/console.log"
lines 20 own > "$d/console-20261207-120500.log"
expect 'own part: ok' 0 '^console_check=ok$' "$d" 20261207-120000 'beringia:'

# 2. A whole-log copy: two earlier runs of the same instance before this run's marker.
d=$(run whole)
{ lines 30 old; printf '[ 1.0] beringia: run 20261126-100000 begins\r\n'; lines 30 old
  printf '[ 2.0] beringia: run 20261201-100000 begins\r\n'; lines 30 old
  printf '[ 3.0] beringia: run 20261207-130000 begins\r\n'; lines 30 own; } > "$d/console.log"
expect 'whole-log copy: FAIL, two other runs, the first named' 1 \
	'^console_check=FAIL console\.log has the begin marker of 2 other run\(s\) of this instance before this run.s \(the first: 20261126-100000\)$' \
	"$d" 20261207-130000 'beringia:'

# 3. No marker of its own, another run's marker: FAIL.
d=$(run nomark)
{ lines 10 x; printf '[ 1.0] beringia: run 20261205-100000 begins\r\n'; lines 10 x; } > "$d/console.log"
expect 'no own marker, another run'"'"'s: FAIL' 1 'console_check=FAIL .*20261205-100000' "$d" 20261207-140000 'beringia:'

# 4. A copy over the cap: FAIL, named; console-run.log over the cap is experiment.sh's own cut and not counted.
d=$(run cap)
printf '[ 1.0] beringia: run 20261207-150000 begins\r\n' > "$d/console.log"
head -c $((1024 * 1024 + 70000)) /dev/zero | tr '\0' 'x' > "$d/console-20261207-150500.log"
head -c $((3 * 1024 * 1024)) /dev/zero | tr '\0' 'y' > "$d/console-run.log"
BERINGIA_CONSOLE_CAP_MB=1 expect 'over the cap: FAIL, named' 1 \
	'^console_check=FAIL console-20261207-150500\.log is 1118576 bytes, over the cap of 1 MB$' "$d" 20261207-150000 'beringia:'
rm "$d/console-20261207-150500.log"
head -c $((1024 * 1024 + 300)) /dev/zero | tr '\0' 'x' > "$d/console-tail.log"
BERINGIA_CONSOLE_CAP_MB=1 expect 'at the cap with note lines, console-run.log over it: ok' 0 '^console_check=ok$' \
	"$d" 20261207-150000 'beringia:'

# 5. Instance 1: instance 0's runs before its marker are not its history; an earlier instance 1 run is.
d=$(run inst1)
{ printf '[ 1.0] beringia: run 20261207-160000 begins\r\n'; lines 5 a
  printf '[ 2.0] beringia1: run 20261207-160100-i1 begins\r\n'; lines 5 b; } > "$d/console.log"
expect 'instance 1, instance 0 before it: ok' 0 '^console_check=ok$' "$d" 20261207-160100-i1 'beringia1:'
{ printf '[ 0.5] beringia1: run 20261207-150000-i1 begins\r\n'; cat "$d/console.log"; } > "$d/c" && mv "$d/c" "$d/console.log"
expect 'instance 1, an earlier instance 1 run: FAIL' 1 'console_check=FAIL .*20261207-150000-i1' "$d" 20261207-160100-i1 'beringia1:'

# 6. No console copy at all (no watchdog): ok.
d=$(run none)
expect 'no console copies: ok' 0 '^console_check=ok$' "$d" 20261207-170000 'beringia:'

# 7. Both kinds at once: both reasons, one line.
d=$(run both)
{ printf '[ 1.0] beringia: run 20261126-100000 begins\r\n'; printf '[ 2.0] beringia: run 20261207-180000 begins\r\n'; } > "$d/console.log"
head -c $((2 * 1024 * 1024)) /dev/zero > "$d/console-20261207-180500.log"
BERINGIA_CONSOLE_CAP_MB=1 expect 'both: one FAIL line with both reasons' 1 \
	'^console_check=FAIL console-20261207-180500\.log is [0-9]+ bytes, over the cap of 1 MB; console\.log has the begin marker of 1 other' \
	"$d" 20261207-180000 'beringia:'

# 8. beringia experiment writes the line into meta.txt.
if grep -q 'console_check' "$root/crates/cli/src/run/experiment.rs" &&
	grep -q 'meta.txt' "$root/crates/cli/src/run/experiment.rs"; then
	ok 'beringia experiment runs it into meta.txt'
else
	bad 'beringia experiment runs it into meta.txt'
fi

echo "$checks checks, $fails failed"
[ "$fails" = 0 ]
