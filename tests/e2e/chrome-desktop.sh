#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# End-to-end test: the hosted macOS desktop and Google Chrome, from the boot to the shutdown (run as root).
#
#   tests/e2e/chrome-desktop.sh [--attach] [--keep-running] [URL]
#
# Without --attach it boots a run with scripts/run/chrome-demo.sh URL (default https://www.baidu.com, a site this host
# reaches without a proxy; for others give Chrome a proxy in BERINGIA_CHROME_FLAGS). With --attach it tests the run
# that is going already (the one in $BERINGIA_WIN_DIR/run/armed). With --keep-running it skips the shutdown and the
# checks that need it.
#
# While the run goes: XNU running; no VMBus channel on a hosted CPU; a DHCP lease for macOS; ssh into macOS with $BERINGIA_SSH_KEY
# (a private key whose .pub chrome-demo.sh installed; skipped without it); a command through the console channel
# (tools/beringia; skipped without it); the desktop and the Dock's icons in the
# framebuffer; Chrome loading URL again, taking typed text, opening its File menu and its Share submenu (Chrome builds
# that submenu with icons from iconservicesagent: a crashing iconservicesagent once hung it for ten minutes); a long
# page scrolling down with the wheel and back up.
# After the shutdown: a clean halt and both modules unloaded; no BUG, Oops, WARNING or stall in Linux's log; no crash and no launchd throttling
# of iconservicesagent, WindowServer, the Dock or Finder in the unified log (tools/debug/harvest.sh); no process
# spinning on the missing Bluetooth service; URL in Chrome's own log; the crash reports listed.
#
# With BERINGIA_INSTANCE=N it boots or attaches to instance N's run (docs/adr/0009-two-instances.md), and checks that
# instance's display, input, network and modules; another instance can run its own test at the same time.
#
# Results: <run dir>/e2e/result.txt, one PASS, FAIL or SKIP line per check, and the frames compared. Exit status 0
# only if no check failed. The input checks assume chrome-demo.sh's Chrome window, Chrome's menu layout and, for the
# typing check, Chrome's address bar suggestions. Positions are in pixels from the top left, as macOS lays out its menu
# bar and chrome-demo.sh's window at any screen size (tested at 1280x800 and 1920x1080).
set -uo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root (wsl -u root)"
attach=0 keep=0
while [ $# -gt 0 ]; do
	case $1 in
	--attach) attach=1 ;;
	--keep-running) keep=1 ;;
	-*) die "unknown option $1" ;;
	*) break ;;
	esac
	shift
done
url=${1:-https://www.baidu.com}
root=$BERINGIA_ROOT
: "${BERINGIA_WIN_DIR:?set BERINGIA_WIN_DIR: the test reads the run directory}"
fb() { python3 -I "$root/tests/e2e/fbcheck.py" "$@"; }
inj() { python3 -I "$root/tools/input/inject.py" "$@"; }
gt() { awk -v a="$1" -v b="$2" 'BEGIN { exit !(a > b) }'; }	# gt A B: A > B (numbers, also fractions)
# Pixels to fractions of the screen, for inject.py and fbcheck.py: at X Y, box X Y W H.
geom() { read -r W H _ _ < "$BERINGIA_FB_GEOMETRY"; }
at() { awk -v x="$1" -v y="$2" -v w="$W" -v h="$H" 'BEGIN { printf "%.5f %.5f", x / w, y / h }'; }
box() { awk -v x="$1" -v y="$2" -v bw="$3" -v bh="$4" -v w="$W" -v h="$H" \
	'BEGIN { printf "%.5f %.5f %.5f %.5f", x / w, y / h, bw / w, bh / h }'; }

if [ "$attach" = 0 ]; then
	"$root/scripts/run/chrome-demo.sh" "$url" || die "scripts/run/chrome-demo.sh failed"
fi
arm=$BERINGIA_WIN_RUN/armed
[ -f "$arm" ] || die "no run is armed ($arm): boot one, or run without --attach"
rd=$(sed -n 's/^run_dir_wsl=//p' "$arm")
run_id=$(sed -n 's/^run_id=//p' "$arm")
[ -d "$rd" ] || die "no run directory $rd"
out=$rd/e2e
mkdir -p "$out"
: > "$out/result.txt"
rm -f "$out"/*.raw "$out"/*.geom "$out"/*.png	# frames of an earlier test of this run: never compare those
started=$(date -d "$(sed -n 's/^date=//p' "$rd/meta.txt")" +%s 2>/dev/null || echo 0)
fails=0 passes=0
res() {	# res CHECK PASS|FAIL|SKIP DETAIL
	printf '%-4s %-26s %s\n' "$2" "$1" "$3" | tee -a "$out/result.txt"
	case $2 in FAIL) fails=$((fails + 1)) ;; PASS) passes=$((passes + 1)) ;; esac
}
echo "e2e run $run_id, $url, $(date -Is), tree $(git -c safe.directory="$root" -C "$root" rev-parse --short HEAD 2>/dev/null)" | tee -a "$out/result.txt"

# ---- while the run goes
st=$(cat "/sys/module/$BERINGIA_XNU_MOD/parameters/state" 2>/dev/null || echo "not loaded")
if [ "$st" = running ]; then res xnu-running PASS "state $st"; else res xnu-running FAIL "state $st"; fi

first=$(sed -n 's/^linux_cpu=//p' "$rd/meta.txt") count=$(sed -n 's/^ncpus=//p' "$rd/meta.txt")
on=0
for f in /sys/bus/vmbus/devices/*/channels/*/cpu; do
	[ -r "$f" ] || continue
	c=$(cat "$f")
	if [ "$c" -ge "${first:-1}" ] && [ "$c" -lt $((${first:-1} + ${count:-1})) ]; then on=$((on + 1)); fi
done
moved=$(sed -n 's/^vmbus_moved=//p' "$rd/meta.txt")
if [ "$on" = 0 ]; then res vmbus-off-hosted-cpus PASS "moved: ${moved:-none recorded}"
else res vmbus-off-hosted-cpus FAIL "$on channels on CPUs $first-$((first + count - 1))"; fi

# dnsmasq keeps unexpired leases across restarts: only one given during this run counts (12 h leases, beringia-net.sh).
lease=$(awk -v t="$started" '$1 - 43200 >= t - 60 { print $3; exit }' "$BERINGIA_STATE/dnsmasq.leases" 2>/dev/null)
if [ -n "$lease" ]; then res macos-dhcp-lease PASS "$lease"
else res macos-dhcp-lease FAIL "no lease given during this run in $BERINGIA_STATE/dnsmasq.leases"; fi

# ssh: Remote Login (tools/disk/remote-login.py) with the key chrome-demo.sh installed for the account. The first
# connection also makes sshd's host keys (sshd-keygen-wrapper), hence the generous timeout.
if [ -z "${BERINGIA_SSH_KEY:-}" ]; then
	res ssh-into-macos SKIP "no BERINGIA_SSH_KEY (a private key whose .pub chrome-demo.sh installs)"
elif [ -z "$lease" ]; then
	res ssh-into-macos FAIL "no address for macOS"
else
	timeout 120 ssh -i "$BERINGIA_SSH_KEY" -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
		-o ConnectTimeout=60 -o LogLevel=ERROR "beringia@$lease" 'uname -a; sw_vers' > "$out/ssh.txt" 2>&1
	if grep -q '^Darwin ' "$out/ssh.txt" && grep -q 'ProductVersion' "$out/ssh.txt"; then
		res ssh-into-macos PASS "$(awk '/^Darwin/ { k = $3 } /ProductVersion/ { v = $2 } /BuildVersion/ { b = $2 } END { printf "Darwin %s, macOS %s (%s)", k, v, b }' "$out/ssh.txt")"
	else
		res ssh-into-macos FAIL "$(tail -1 "$out/ssh.txt")"
	fi
fi

# The console channel (tools/beringia): a command in macOS through the host, without the network, with its stdout,
# its stdin and its exit status. Skipped without the host's /dev/beringia-chan or without beringia-chand in the image
# (chrome-demo.sh installs it when tools/beringia/build.sh has built it); --wait covers a daemon that launchd starts late.
bch() { timeout 90 python3 -I "$root/tools/beringia/beringia" --chan "$BERINGIA_CHAN_DEV" --wait 60 "$@"; }
if [ ! -c "$BERINGIA_CHAN_DEV" ]; then
	res beringia-exec SKIP "no $BERINGIA_CHAN_DEV (a host module without the console channel)"
elif ! grep -q 'chan-daemon\.py' "$rd/meta.txt"; then
	res beringia-exec SKIP "no beringia-chand in the image (tools/beringia/build.sh)"
else
	bch exec -n uname -a > "$out/beringia-exec.txt" 2>&1
	a=$?
	s=$(printf 'beringia e2e\n' | bch exec tr a-z A-Z 2>&1)
	b=$?
	bch exec -n sh -c 'exit 3' > /dev/null 2>&1
	c=$?
	if [ "$a" = 0 ] && grep -q '^Darwin ' "$out/beringia-exec.txt" && [ "$b" = 0 ] && [ "$s" = "BERINGIA E2E" ] &&
		[ "$c" = 3 ]; then
		res beringia-exec PASS "$(awk '/^Darwin/ { print $1, $3; exit }' "$out/beringia-exec.txt"); stdin and exit status 3 through the channel"
	else
		res beringia-exec FAIL "uname rc $a ($(tail -1 "$out/beringia-exec.txt")); stdin rc $b '$s'; 'exit 3' gave $c"
	fi
fi

# Chrome loads URL again (Command-L, the URL, Return): the page and the window are in a known state from here on.
geom
inj key cmd down; inj key l; inj key cmd up; sleep 1
inj text "$url"; inj key return; sleep 10
fb grab "$out/desktop" > /dev/null
n=$(fb colours "$out/desktop")
if gt "$n" 1500; then res desktop-drawn PASS "$n colours"; else res desktop-drawn FAIL "$n colours"; fi
n=$(fb colours "$out/desktop" 0.03 0.905 0.94 0.085)
if gt "$n" 250; then res dock-icons PASS "$n colours in the Dock's strip"; else res dock-icons FAIL "$n colours in the Dock's strip"; fi

# Typing: text in the address bar opens its suggestions under it (Command-L, the text, no Return; Escape twice).
inj key cmd down; inj key l; inj key cmd up; sleep 1
fb grab "$out/before-typing" > /dev/null
inj text "beringia e2e"; sleep 4
fb grab "$out/after-typing" > /dev/null
inj key escape; inj key escape; sleep 1
# shellcheck disable=SC2046	# box prints four words
d=$(fb changed "$out/before-typing" "$out/after-typing" $(box 22 130 1200 300))
if gt "$d" 0.01; then res chrome-takes-typing PASS "$d of the area under the address bar changed"
else res chrome-takes-typing FAIL "$d of the area under the address bar changed"; fi

fb grab "$out/before-menu" > /dev/null
# shellcheck disable=SC2046
inj move $(at 135 14); inj click; sleep 3
fb grab "$out/file-menu" > /dev/null
# shellcheck disable=SC2046
d=$(fb changed "$out/before-menu" "$out/file-menu" $(box 110 30 235 310))
if gt "$d" 0.2; then res chrome-file-menu PASS "$d of the menu's area changed"; else res chrome-file-menu FAIL "$d of the menu's area changed"; fi
# shellcheck disable=SC2046
inj move $(at 150 286); sleep 6
fb grab "$out/share-menu" > /dev/null
# shellcheck disable=SC2046
d=$(fb changed "$out/file-menu" "$out/share-menu" $(box 340 268 172 178))
if gt "$d" 0.2; then res chrome-share-submenu PASS "$d of the submenu's area changed"
else res chrome-share-submenu FAIL "$d of the submenu's area changed: is Chrome hung?"; fi
inj key escape; inj key escape; sleep 1

# The wheel: a page of numbered, coloured rows, typed as a data: URL (no '#' or '%': the omnibox would take them as a
# fragment or an escape; no space inside the unquoted style values), turned 5 notches towards the user and 8 back. The rows move up under the pointer, then the
# page is back at its top: the classic direction hosted-settings.py sets. A page that does not move, or moves the
# other way (it cannot scroll above its top), fails.
page="data:text/html,<body style=margin:0><script>for(i=0;i<400;i++)document.write('<div style=height:64px;font-size:48px;background:rgb('+((i*53)&255)+','+((i*97)&255)+',160)>'+i+'</div>')</script>"
inj key cmd down; inj key l; inj key cmd up; sleep 1
inj text "$page"; inj key return; sleep 6
# shellcheck disable=SC2046
inj move $(at 600 450); sleep 1
fb grab "$out/scroll-top" > /dev/null
inj scroll down 5; sleep 3
fb grab "$out/scroll-down" > /dev/null
# back up with more notches than went down: the page cannot scroll above its top, so this lands on it exactly even
# when Chrome's smooth scrolling ends a turn a few pixels short (run 20261201-121334 stopped half a row down)
inj scroll up 8; sleep 4
fb grab "$out/scroll-back" > /dev/null
# shellcheck disable=SC2046
d=$(fb changed "$out/scroll-top" "$out/scroll-down" $(box 40 200 900 400))
# shellcheck disable=SC2046
b=$(fb changed "$out/scroll-top" "$out/scroll-back" $(box 40 200 900 400))
if gt "$d" 0.3 && gt 0.05 "$b"; then res chrome-scrolls PASS "$d of the page changed scrolling down, $b differs back at the top"
else res chrome-scrolls FAIL "$d of the page changed scrolling down, $b differs back at the top"; fi

if [ "$keep" = 1 ]; then
	res after-shutdown SKIP "--keep-running"
	echo "passed $passes, failed $fails ($out/result.txt)" | tee -a "$out/result.txt"
	exit $((fails > 0))
fi

# ---- after the shutdown
timeout 600 "$root/scripts/run/stop.sh" > "$out/stop.txt" 2>&1	# a hosted CPU that does not come back blocks rmmod
timeout 120 "$root/tools/net/beringia-net.sh" down > /dev/null 2>&1 || true
if grep -q 'shut down and halted' "$out/stop.txt"; then res clean-halt PASS "$(grep -m1 'halted' "$out/stop.txt")"
else res clean-halt FAIL "$(tail -1 "$out/stop.txt")"; fi
if beringia_active; then
	# XNU may still be writing its disk image, and a CPU left behind can make umount and network changes hang.
	res modules-unloaded FAIL "$(beringia_loaded | awk -v i="$bi" '$1 == i { printf "%s ", $2 }')still loaded: the rest skipped"
	echo "passed $passes, failed $fails ($out/result.txt)" | tee -a "$out/result.txt"
	exit 1
fi
res modules-unloaded PASS "$BERINGIA_XNU_MOD and $BERINGIA_HOST_MOD"

# The whole run's log (boot.sh cleared it at the start unless another instance ran: then it has that run's lines too,
# and Linux's warnings are the machine's either way), taken after the halt and the unload.
dmesg > "$out/dmesg-after-stop.txt"
n=$(grep -c -E 'BUG:|Oops:|WARNING:|rcu: INFO|soft lockup|hung_task|general protection' "$out/dmesg-after-stop.txt")
if [ "$n" = 0 ]; then res linux-log-clean PASS "dmesg after the shutdown"
else res linux-log-clean FAIL "$n lines in e2e/dmesg-after-stop.txt"; fi

img=$(sed -n 's/^disk=//p' "$rd/meta.txt")
timeout 1200 "$root/tools/debug/harvest.sh" "$img" "$rd/macos-logs" > "$out/harvest.txt" 2>&1
ul=$rd/macos-logs/unifiedlog.jsonl.gz
bt=com.apple.server.bluetooth.general.xpc
if [ -s "$ul" ]; then
	timeout 600 python3 -I "$root/tests/e2e/logcheck.py" --lookups "$bt" "$ul" \
		iconservicesagent WindowServer com.apple.Dock com.apple.Finder > "$out/services.txt" 2>&1
	rc=$?
	w=$(grep '^watched' "$out/services.txt" | awk '{ printf "%s %s/%s, ", $2, $4, $6 }')
	if [ "$rc" = 0 ]; then res desktop-services-stable PASS "crashes/throttled: ${w%, }"
	else res desktop-services-stable FAIL "crashes/throttled: ${w%, }"; fi
	# ContextStoreAgent and tipsd made about 1.3 million failed lookups each of the missing Bluetooth service in a run
	# (20261201-054038) before hosted-settings.py disabled them; WindowServer's own few at login are fine.
	n=$(awk '$1 == "lookups-total" { print $3 }' "$out/services.txt")
	top=$(awk '$1 == "lookups" { printf "%s %s, ", $2, $3 }' "$out/services.txt")
	# 0 proves nothing: WindowServer's own lookups at login (about 200-400) show that the count works
	if [ "${n:-0}" = 0 ]; then res no-bluetooth-spin SKIP "no failed lookup of $bt counted (has launchd's message changed?)"
	elif [ "$n" -lt 1000 ]; then res no-bluetooth-spin PASS "$n failed lookups of $bt${top:+ (${top%, })}"
	else res no-bluetooth-spin FAIL "$n failed lookups of $bt${top:+ (${top%, })}"; fi
else
	res desktop-services-stable SKIP "no decoded unified log (BERINGIA_UNIFIEDLOG; see $out/harvest.txt)"
	res no-bluetooth-spin SKIP "no decoded unified log"
fi
reports=$(find "$rd/macos-logs/DiagnosticReports" -maxdepth 1 -name '*.ips' -printf '%f\n' 2>/dev/null |
	sed -E 's/-[0-9]{4}-[0-9]{2}-[0-9]{2}-[0-9]{6}(\.[0-9]+)?\.ips$//' | sort | uniq -c | awk '{ printf "%s x%s, ", $2, $1 }')
res crash-reports SKIP "${reports:-none}"

# Chrome's own log is in the image's /var/tmp: mount the image read-only in a private namespace.
if [ -f "$img" ] || [ -b "$img" ]; then
	timeout 300 unshare -m --propagation private bash -s "$img" "$out" <<'IN' > "$out/chrome-log.txt" 2>&1
set -u
img=$1 out=$2 m=$(mktemp -d) o=ro
grep -q '^apfs ' /proc/modules || { if [ -n "${BERINGIA_APFS_KO:-}" ]; then insmod "$BERINGIA_APFS_KO"; else modprobe apfs; fi; } ||
	grep -q '^apfs ' /proc/modules	# another instance's test may have loaded it at the same moment
[ -b "$img" ] || o=ro,loop	# a snapshot (scripts/run/disk-copy.sh) is a block device; a copy is a file
mount -t apfs -o "$o" "$img" "$m" || exit 1
for f in "$m"/private/var/tmp/open-app.* "$m"/private/var/tmp/org.beringia.*.log; do [ -f "$f" ] && cp "$f" "$out/"; done
umount "$m"
IN
	host=$(printf '%s\n' "$url" | sed -E 's#^[a-z]+://([^/]+).*#\1#')
	if grep -q "NotifyBeforeURLRequest: https\?://$host" "$out"/open-app.Google_Chrome.err 2>/dev/null; then
		res chrome-requested-url PASS "$host in Chrome's log"
	else
		res chrome-requested-url FAIL "no request for $host in Chrome's log ($out/chrome-log.txt)"
	fi
else
	res chrome-requested-url SKIP "no disk image recorded in meta.txt"
fi

echo "passed $passes, failed $fails ($out/result.txt)" | tee -a "$out/result.txt"
exit $((fails > 0))
