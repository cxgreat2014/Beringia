#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Stress test: drive the hosted macOS desktop in rounds for 30 minutes while Linux watches it, then stop it and check
# that nothing crashed (run as root). Beringia's version of xnulinux's 30-minute stress run (docs/plan.md, Stability).
#
#   tests/stress/desktop-30min.sh [--attach] [--minutes N] [--keep-running] [URL]
#
# Without --attach it boots a run with scripts/run/chrome-demo.sh URL (default: the offline test page); with --attach
# it drives the run that is going (the one in $BERINGIA_WIN_DIR/run/armed). BERINGIA_SSH_KEY must name the private key
# whose .pub chrome-demo.sh installed: the rounds run over ssh (tests/stress/mac.sh, copied into the account), with the
# keyboard (tools/input/inject.py) only where the UI needs it.
#
# A round, started until the time is up: a new Chrome tab (closed again with Command-W); every application in
# BERINGIA_STRESS_APPS opened and quit, then the next two of BERINGIA_STRESS_MORE in turn; three Finder windows (closed
# with Command-Option-W); a search typed into Spotlight's panel (Command-Space) and mdfind queries; part of the disk
# listed and 2000 of its files read; CPU and memory churn; a load sample (top, vm_stat). A dialog that has taken the
# focus at the start of a round (UserNotificationCenter: a crash or a consent dialog) is recorded and sent Escape.
# Meanwhile, every BERINGIA_STRESS_SAMPLE (10) seconds, from Linux: XNU's state, the hosted CPUs' busy share
# (/proc/stat), Linux's log; every 30 s a new ssh connection; every 60 s the framebuffer against the minute before
# (tests/e2e/fbcheck.py); the watchdog's marker and incidents. At the end: the same WindowServer, Dock, Finder and
# Chrome processes as at the start; a clean halt, both modules unloaded, Linux's log clean, macOS's logs harvested
# (tools/debug/harvest.sh, the system's and each user's crash reports); no crash report written during the run, except
# from a process that BERINGIA_STRESS_ALLOW names (an extended regular expression of process names, default none);
# iconservicesagent, WindowServer, the Dock, Finder and Chrome neither crashed nor throttled by launchd
# (tests/e2e/logcheck.py).
#
# Results in <run dir>/stress/: result.txt (a PASS, FAIL or SKIP line per check, then the timing), steps.tsv (round,
# step, status, seconds, summary), rounds/NNN.log (every step's output), monitor.log, frames/ (screenshots every five
# minutes, failed Spotlight checks). Exit status 0 only if no check failed. A result.txt without its last line
# ("passed N, failed M") did not finish: the VM reset or the test was killed (see the run directory's incident-*.txt
# and console log).
set -uo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root (wsl -u root)"
attach=0 keep=0 minutes=${BERINGIA_STRESS_MINUTES:-30}
while [ $# -gt 0 ]; do
	case $1 in
	--attach) attach=1 ;;
	--keep-running) keep=1 ;;
	--minutes) minutes=${2:-}; shift ;;
	-*) die "unknown option $1" ;;
	*) break ;;
	esac
	shift
done
case $minutes in '' | *[!0-9]*) die "--minutes wants a whole number" ;; esac
url=${1:-file:///Users/Shared/beringia.html}
root=$BERINGIA_ROOT
: "${BERINGIA_WIN_DIR:?set BERINGIA_WIN_DIR: the test reads the run directory}"
: "${BERINGIA_SSH_KEY:?set BERINGIA_SSH_KEY: a private key whose .pub chrome-demo.sh installs (the rounds run over ssh)}"
[ -f "$BERINGIA_SSH_KEY" ] || die "no $BERINGIA_SSH_KEY"
sample=${BERINGIA_STRESS_SAMPLE:-10}
IFS=, read -r -a apps <<< "${BERINGIA_STRESS_APPS-Terminal,TextEdit,Calculator}"
# Not in the list (notes from when this test was written, on the single-volume image; not verified since): Dictionary
# crashed when it was quit, Notes' first-run sheet refuses the quit. Safari was missing from the single-volume image;
# the container image's build installs it (a0e6b6e), which this test has not checked: not verified here.
IFS=, read -r -a more <<< "${BERINGIA_STRESS_MORE-Preview,System Settings,Activity Monitor,Stickies,Chess,Font Book,Calendar,Reminders,Contacts,Console,Grapher,Script Editor,Freeform,Clock,Weather}"
allow=${BERINGIA_STRESS_ALLOW:-}	# empty: no process is allowed
# The disk, a part per round in turn, and a Spotlight query per round in turn.
roots=("/System/Applications /usr" "/System/Library/Frameworks" "/System/Library/PrivateFrameworks"
	"/System/Library/CoreServices /System/Library/Extensions" "/Library /Applications /bin /sbin" "/System/Library")
queries=(Calculator TextEdit Terminal Chess Preview Safari Grapher Weather)
badre='BUG:|Oops:|WARNING:|rcu: INFO|soft lockup|hung_task|general protection'
fb() { python3 -I "$root/tests/e2e/fbcheck.py" "$@"; }
inj() { python3 -I "$root/tools/input/inject.py" "$@"; }
gt() { awk -v a="$1" -v b="$2" 'BEGIN { exit !(a > b) }'; }	# gt A B: A > B (numbers, also fractions)
secs() { awk -v a="$1" -v b="$(date +%s.%N)" 'BEGIN { printf "%.1f", b - a }'; }

if [ "$attach" = 0 ]; then
	# chrome-demo.sh returns after its last screenshot; the test waits for the login itself
	export BERINGIA_CHROME_SHOTS=${BERINGIA_CHROME_SHOTS:-60,120}
	# armed for the boot, the login, the rounds and the stop (the watchdog stops a run whose period has expired)
	export BERINGIA_WATCH_MINUTES=${BERINGIA_WATCH_MINUTES:-$((minutes + 60))}
	"$root/scripts/run/chrome-demo.sh" "$url" || die "scripts/run/chrome-demo.sh failed"
fi
arm=${BERINGIA_WIN_RUN:-$BERINGIA_WIN_DIR/run}/armed
[ -f "$arm" ] || die "no run is armed ($arm): boot one, or run without --attach"
rd=$(sed -n 's/^run_dir_wsl=//p' "$arm")
run_id=$(sed -n 's/^run_id=//p' "$arm")
[ -d "$rd" ] || die "no run directory $rd"
expires=$(sed -n 's/^expires=//p' "$arm")
if [ -n "$expires" ] && [ "$expires" -lt $(($(date +%s) + minutes * 60 + 900)) ]; then
	die "the watchdog's period for run $run_id ends at $(date -d "@$expires" +%T), before this test would end:" \
		"boot with a larger BERINGIA_WATCH_MINUTES, or give a smaller --minutes"
fi
out=$rd/stress
mkdir -p "$out/rounds" "$out/frames"
rm -f "$out"/rounds/*.log "$out"/frames/* "$out/monitor.log" "$out/dmesg-bad.txt"	# an earlier test of this run
: > "$out/result.txt"
printf 'round\tstep\tstatus\tseconds\tsummary\n' > "$out/steps.tsv"
tmp=$(mktemp -d) mon=
trap 'rm -rf "$tmp"; [ -z "$mon" ] || kill "$mon" 2>/dev/null' EXIT

# The test's own processes stay off the hosted CPUs (meta.txt: linux_cpu, ncpus), so that they measure, not load, XNU.
first=$(sed -n 's/^linux_cpu=//p' "$rd/meta.txt") count=$(sed -n 's/^ncpus=//p' "$rd/meta.txt")
first=${first:-1} count=${count:-1}
others=$(awk -v f="$first" -v n="$count" -v all="$(nproc --all)" \
	'BEGIN { for (c = 0; c < all; c++) if (c < f || c >= f + n) printf "%s%d", (k++ ? "," : ""), c }')
[ -z "$others" ] || taskset -pc "$others" $$ > /dev/null 2>&1 || true

fails=0 passes=0
res() {	# res CHECK PASS|FAIL|SKIP DETAIL
	printf '%-4s %-26s %s\n' "$2" "$1" "$3" | tee -a "$out/result.txt"
	case $2 in FAIL) fails=$((fails + 1)) ;; PASS) passes=$((passes + 1)) ;; esac
}
finish() {
	echo "passed $passes, failed $fails ($out/result.txt)" | tee -a "$out/result.txt"
	exit $((fails > 0))
}
boot_id=$(cat /proc/sys/kernel/random/boot_id)
echo "stress run $run_id, $minutes min, $(date -Is), tree $(git -c safe.directory="$root" -C "$root" rev-parse --short HEAD 2>/dev/null), VM boot $boot_id" |
	tee -a "$out/result.txt"

st=$(cat "/sys/module/$BERINGIA_XNU_MOD/parameters/state" 2>/dev/null || echo "not loaded")
if [ "$st" = running ]; then res xnu-running PASS "state $st"; else res xnu-running FAIL "state $st"; finish; fi

# ---- ssh into macOS: the newest DHCP lease given during this run (12 h leases, beringia-net.sh)
started=$(date -d "$(sed -n 's/^date=//p' "$rd/meta.txt")" +%s 2>/dev/null || echo 0)
lease() { awk -v t="$started" '$1 - 43200 >= t - 60 { a = $3 } END { print a }' "$BERINGIA_STATE/dnsmasq.leases" 2>/dev/null; }
ssho=(-i "$BERINGIA_SSH_KEY" -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null
	-o ConnectTimeout=30 -o LogLevel=ERROR -o ServerAliveInterval=15 -o ServerAliveCountMax=4)
addr=
mac() {	# mac SECONDS SUBCOMMAND ARG...: tests/stress/mac.sh in macOS, as the logged-in user
	local t=$1
	shift
	timeout "$t" ssh -n "${ssho[@]}" "beringia@$addr" "sh .beringia-stress/mac.sh $(printf '%q ' "$@")"
}
summary() { sed -n 's/^= //p' | tail -1; }
# Until the login is done sshd may not answer yet (it is socket-activated and makes its host keys on first use).
t0=$(date +%s)
until [ $(($(date +%s) - t0)) -ge "${BERINGIA_STRESS_LOGIN_WAIT:-900}" ]; do
	addr=$(lease)
	[ -n "$addr" ] && timeout 90 ssh -n "${ssho[@]}" "beringia@$addr" true 2>/dev/null && break
	addr=
	sleep 10
done
if [ -z "$addr" ]; then res ssh-into-macos FAIL "no answer in ${BERINGIA_STRESS_LOGIN_WAIT:-900} s"; finish; fi
timeout 60 ssh "${ssho[@]}" "beringia@$addr" 'mkdir -p .beringia-stress && cat > .beringia-stress/mac.sh' \
	< "$root/tests/stress/mac.sh"
res ssh-into-macos PASS "beringia@$addr after $(($(date +%s) - t0)) s"

# ---- the desktop: these processes run at the start and must be the same ones at the end
watch=(WindowServer Dock Finder "Google Chrome")
t0=$(date +%s) pids0=
while [ $(($(date +%s) - t0)) -lt 600 ]; do
	pids0=$(mac 60 pids "${watch[@]}" | summary)
	case $pids0 in *=-* | '') sleep 10 ;; *) break ;; esac
done
case $pids0 in
*=-* | '') res desktop-up FAIL "${pids0:-no answer}"; finish ;;
*) res desktop-up PASS "$pids0" ;;
esac

# ---- the monitor, in the background until the rounds end
cpus_now() {	# "total:busy" jiffies of each hosted CPU (idle and iowait are not busy)
	awk -v f="$first" -v n="$count" '/^cpu[0-9]/ { c = substr($1, 4) + 0; if (c >= f && c < f + n) {
		t = 0; for (i = 2; i <= 9; i++) t += $i; printf "%d:%d ", t, t - $5 - $6 } }' /proc/stat
}
busy_between() {	# A B: each hosted CPU's busy share between two cpus_now readings, then " MEAN"
	awk -v a="$1" -v b="$2" 'BEGIN { n = split(a, x, " "); split(b, y, " ")
		for (i = 1; i <= n; i++) { split(x[i], p, ":"); split(y[i], q, ":"); d = q[1] - p[1]
			v = d > 0 ? 100 * (q[2] - p[2]) / d : 0; s += v; printf "%s%.0f", (i > 1 ? "," : ""), v }
		printf " %.0f\n", n ? s / n : 0 }'
}
screen_sample() {	# DIR T: one minute-apart framebuffer sample into $fbres: first, same, changed:FRACTION or no-grab
	# fbcheck.py's grab writes DIR/now.png alone, lossless (tools/debug/shots.py), so the same pixels make the same bytes;
	# a PNG that differs only in the framebuffer's unused fourth byte is "same" too (fbcheck.py changed compares R, G, B).
	# DIR/prev.png is kept for the next sample, and a copy every five minutes (DIR/tNNNN.png; $lpng is the last one's T).
	local f=$1 t=$2 d
	if ! fb grab "$f/now" > /dev/null 2>&1; then
		fbres=no-grab
		return
	fi
	if [ ! -f "$f/prev.png" ]; then fbres=first
	elif cmp -s "$f/prev.png" "$f/now.png"; then fbres=same
	else
		d=$(fb changed "$f/prev" "$f/now" 0 0 1 1 2>/dev/null) || d=
		if [ -z "$d" ]; then fbres=no-grab	# not comparable (another size): neither a change nor the same screen
		elif gt "$d" 0; then fbres=changed:$d
		else fbres=same; fi
	fi
	if [ $((t - lpng)) -ge 300 ]; then cp -f "$f/now.png" "$f/t$(printf %04d "$t").png"; lpng=$t; fi
	mv -f "$f/now.png" "$f/prev.png"
}
monitor() {	# T0
	local c0 c1 b line t lssh=-100 lfb=-100 lpng=-1000 s0 f=$out/frames bad fbres
	c0=$(cpus_now)
	while :; do
		sleep "$sample"
		t=$(($(date +%s) - $1))
		c1=$(cpus_now)
		b=$(busy_between "$c0" "$c1")
		c0=$c1
		bad=$(dmesg | grep -c -E "$badre")
		line="t=$t state=$(cat "/sys/module/$BERINGIA_XNU_MOD/parameters/state" 2>/dev/null || echo unloaded)"
		# this instance's panic since its run began (beringia_panicked), not another instance's or an earlier run's
		line+=" busy=${b% *} busy-mean=${b##* } linux-bad=$bad panic=$(beringia_panicked && echo 1 || echo 0)"
		[ "$bad" = 0 ] || [ -s "$out/dmesg-bad.txt" ] || dmesg | grep -E "$badre" > "$out/dmesg-bad.txt"
		if [ $((t - lssh)) -ge 30 ]; then
			lssh=$t s0=$(date +%s.%N)
			if timeout 60 ssh -n "${ssho[@]}" "beringia@$addr" true 2>/dev/null; then line+=" ssh=$(secs "$s0")"
			else line+=" ssh=fail"; fi
		fi
		if [ $((t - lfb)) -ge 60 ]; then
			lfb=$t
			screen_sample "$f" "$t"
			line+=" fb=$fbres"
		fi
		if grep -q "^run_id=$run_id\$" "$arm" 2>/dev/null; then line+=" armed=yes"; else line+=" armed=no"; fi
		line+=" incidents=$(find "$rd" -maxdepth 1 -name 'incident-*' | wc -l)"
		echo "$line" >> "$out/monitor.log"
	done
}

# ---- the rounds
r=0 log=/dev/null
step() {	# step NAME COMMAND...: one step of the round, timed, its output into the round's log
	local name=$1 t0 rc st s
	shift
	t0=$(date +%s.%N)
	"$@" > "$tmp/step" 2>&1
	rc=$?
	s=$(secs "$t0")
	{ echo "== round $r $name: exit $rc, $s s"; cat "$tmp/step"; } >> "$log"
	case $rc in 0) st=ok ;; 3) st=not-front ;; 4) st=no-quit ;; 124) st=timeout ;; 255) st=ssh-failed ;; *) st=failed ;; esac
	printf '%s\t%s\t%s\t%s\t%s\n' "$r" "$name" "$st" "$s" "$(summary < "$tmp/step")" >> "$out/steps.tsv"
	printf 'round %-3s %-24s %-10s %6s s  %s\n' "$r" "$name" "$st" "$s" "$(summary < "$tmp/step")"
	return "$rc"
}
front() { mac 30 front | summary; }
dialog_check() {	# a crash or consent dialog (UserNotificationCenter) holds the focus: record it, send Escape
	local f
	f=$(front)
	echo "= front: ${f:-?}"
	[ "$f" = UserNotificationCenter ] || return 0
	fb grab "$out/frames/dialog-$r" > /dev/null 2>&1
	inj key escape
	return 1
}
chrome_tab() {	# URL: a new tab; Command-W closes it again while Chrome is frontmost
	local s rc
	s=$(mac 90 chrome "$1" 30)
	rc=$?
	echo "$s"
	[ "$rc" = 0 ] || return "$rc"
	sleep 3
	[ "$(front)" = "Google Chrome" ] || { echo "= Chrome lost the focus: the tab stays open"; return 1; }
	inj key cmd down; inj key w; inj key cmd up
	echo "= $(summary <<< "$s"), tab closed"
}
finder_windows() {	# three Finder windows, closed together with Command-Option-W while Finder is frontmost
	local s rc
	s=$(mac 90 finder /System/Applications /Applications/Utilities /Users/Shared)
	rc=$?
	echo "$s"
	[ "$rc" = 0 ] || return "$rc"
	sleep 2
	[ "$(front)" = Finder ] || { echo "= Finder lost the focus: the windows stay open"; return 1; }
	inj key cmd down; inj key alt down; inj key w; inj key alt up; inj key cmd up
	echo "= $(summary <<< "$s"), closed"
}
spotlight_ui() {	# QUERY typed into Spotlight's panel: the panel's area (screen-centred, near the top) must change
	local f=$out/frames d
	fb grab "$f/spotlight-before" > /dev/null || return 1
	inj key cmd down; inj key space; inj key cmd up; sleep 2
	inj text "$1"; sleep 4
	fb grab "$f/spotlight-after" > /dev/null || return 1
	inj key escape; sleep 1; inj key escape; sleep 1
	d=$(fb changed "$f/spotlight-before" "$f/spotlight-after" 0.34 0.19 0.32 0.4)
	if gt "$d" 0.2; then echo "= $d of the panel's area changed"; return 0; fi
	cp "$f/spotlight-after.png" "$f/spotlight-fail-$r.png"
	echo "= $d of the panel's area changed: no panel?"
	return 1
}

t0=$(date +%s)
monitor "$t0" &
mon=$!
deadline=$((t0 + minutes * 60))
echo "rounds until $(date -d "@$deadline" +%T)"
while [ "$(date +%s)" -lt "$deadline" ]; do
	r=$((r + 1))
	log=$out/rounds/$(printf %03d "$r").log
	rs=$(date +%s.%N) c0=$(cpus_now)
	step front-check dialog_check
	step chrome-tab chrome_tab "file:///Users/Shared/beringia.html?round=$r"
	for a in "${apps[@]}"; do step "app:$a" mac 120 app "$a" 30; done
	if [ "${#more[@]}" -gt 0 ]; then
		for k in 0 1; do
			a=${more[$(((2 * (r - 1) + k) % ${#more[@]}))]}
			step "app:$a" mac 120 app "$a" 30
		done
	fi
	step finder finder_windows
	q=${queries[$(((r - 1) % ${#queries[@]}))]}
	step spotlight-ui spotlight_ui "$q"
	step mdfind mac 60 mdfind "$q"
	read -r -a w <<< "${roots[$(((r - 1) % ${#roots[@]}))]}"
	step walk mac 300 walk 2000 "${w[@]}"
	step churn mac 180 churn
	step sample mac 60 sample
	b=$(busy_between "$c0" "$(cpus_now)")
	printf '%s\tround\tok\t%s\thosted CPUs busy %s%% (%s)\n' "$r" "$(secs "$rs")" "${b##* }" "${b% *}" >> "$out/steps.tsv"
	echo "round $r done in $(secs "$rs") s, hosted CPUs busy ${b##* }%"
done
kill "$mon" 2>/dev/null
wait "$mon" 2>/dev/null
mon=

# ---- the end of the rounds, XNU still running
pids1=$(mac 60 pids "${watch[@]}" | summary)
if [ "$pids1" = "$pids0" ]; then res services-kept-running PASS "$pids1"
else res services-kept-running FAIL "at the start $pids0; at the end ${pids1:-no answer}"; fi
fb grab "$out/frames/end" > /dev/null 2>&1
rm -f "$out/frames/prev.png"	# the monitor's last sample; the five-minute copies stay
while read -r name status detail; do res "$name" "$status" "$detail"; done < <(python3 -I "$root/tests/stress/summary.py" checks "$out")
res last-front SKIP "$(front) frontmost at the end"

if [ "$keep" = 1 ]; then
	res after-shutdown SKIP "--keep-running"
	python3 -I "$root/tests/stress/summary.py" timing "$out" | tee -a "$out/result.txt"
	finish
fi

# ---- after the shutdown (as tests/e2e/chrome-desktop.sh)
timeout 600 "$root/scripts/run/stop.sh" > "$out/stop.txt" 2>&1
timeout 120 "$root/tools/net/beringia-net.sh" down > /dev/null 2>&1 || true
dmesg > "$out/dmesg-after-stop.txt"
# A run whose XNU panicked did not halt cleanly, whatever stop.sh printed: a panic leaves the loader "halted" too
# (as tests/e2e/chrome-desktop.sh checks it).
if beringia_panicked "$out/dmesg-after-stop.txt"; then
	res clean-halt FAIL "XNU panicked: $(grep -a -F "$BERINGIA_LOG_PREFIX" "$out/dmesg-after-stop.txt" | grep -a -m1 'panic(cpu' | cut -c1-200)"
elif grep -q 'shut down and halted' "$out/stop.txt"; then res clean-halt PASS "$(grep -m1 'halted' "$out/stop.txt")"
else res clean-halt FAIL "$(grep -m1 '^XNU' "$out/stop.txt" || tail -1 "$out/stop.txt")"; fi
if grep -q -E "^($BERINGIA_XNU_MOD|$BERINGIA_HOST_MOD) " /proc/modules; then
	res modules-unloaded FAIL "$(grep -o -E "^(($BERINGIA_XNU_MOD|$BERINGIA_HOST_MOD) )" /proc/modules | tr '\n' ' ')still loaded: the rest skipped"
	finish
fi
res modules-unloaded PASS "beringia_xnu and beringia_host"
n=$(grep -c -E "$badre" "$out/dmesg-after-stop.txt")
if [ "$n" = 0 ]; then res linux-log-clean PASS "dmesg after the shutdown"
else res linux-log-clean FAIL "$n lines in stress/dmesg-after-stop.txt"; fi

img=$(sed -n 's/^disk=//p' "$rd/meta.txt")
timeout 1200 "$root/tools/debug/harvest.sh" "$img" "$rd/macos-logs" > "$out/harvest.txt" 2>&1
ul=$rd/macos-logs/unifiedlog.jsonl.gz
if [ -s "$ul" ]; then
	timeout 600 python3 -I "$root/tests/e2e/logcheck.py" "$ul" \
		iconservicesagent WindowServer com.apple.Dock com.apple.Finder com.google.Chrome > "$out/services.txt" 2>&1
	rc=$?
	seen=$(grep '^watched' "$out/services.txt" | awk '{ printf "%s %s/%s, ", $2, $4, $6 }')
	if [ "$rc" = 0 ]; then res desktop-services-stable PASS "crashes/throttled: ${seen%, }"
	else res desktop-services-stable FAIL "crashes/throttled: ${seen%, }"; fi
	x=$(awk '$1 == "crashes" { printf "%s %s, ", $2, $3 }' "$out/services.txt")
	res launchd-exits SKIP "services that exited on a signal: ${x%, }"
	x=$(awk '$1 == "throttled" { printf "%s %s, ", $2, $3 }' "$out/services.txt")
	res launchd-throttled SKIP "${x%, }"
else
	res desktop-services-stable SKIP "no decoded unified log (BERINGIA_UNIFIEDLOG; see $out/harvest.txt)"
fi
# Crash reports, by process: harvest.sh copies the system's and each user's into one directory; .diag files are not
# crashes. Only reports written during this run: an image can carry reports of its own build or of an earlier boot
# (harvest.sh keeps their times).
since=$(date -d "@$started" '+%Y-%m-%d %H:%M:%S' 2>/dev/null || echo 1970-01-01)
list=$(find "$rd/macos-logs/DiagnosticReports" -maxdepth 1 -name '*.ips' -newermt "$since" -printf '%f\n' 2>/dev/null | sed -E 's/[-_][0-9]{4}-[0-9]{2}-[0-9]{2}-[0-9]{6,}(\.[0-9]+)?\.ips$//' | sort)
not_allowed() { if [ -n "$allow" ]; then grep -v -E "^($allow)\$"; else cat; fi; }
allowed_only() { if [ -n "$allow" ]; then grep -E "^($allow)\$"; else cat > /dev/null; fi; }
unexpected=$(printf '%s\n' "$list" | not_allowed | grep -v '^$' | uniq -c | sed -E 's/^ *([0-9]+) (.*)$/\2 x\1/' |
	paste -sd, - | sed 's/,/, /g')
allowed=$(printf '%s\n' "$list" | allowed_only | grep -v '^$' | uniq -c | sed -E 's/^ *([0-9]+) (.*)$/\2 x\1/' | paste -sd, - |
	sed 's/,/, /g')
if [ -z "$unexpected" ]; then res crash-reports PASS "none outside the allowlist${allowed:+ (allowed: $allowed)}"
else res crash-reports FAIL "$unexpected${allowed:+ (allowed: $allowed)}"; fi

python3 -I "$root/tests/stress/summary.py" timing "$out" | tee -a "$out/result.txt"
finish
