#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# End-to-end test: the hosted macOS desktop and Google Chrome, from the boot to the shutdown (run as root).
#
#   tests/e2e/chrome-desktop.sh [--attach] [--keep-running] [URL]
#
# Without --attach it boots a run with beringia demo chrome URL (default https://www.baidu.com, a site this host
# reaches without a proxy; for others give Chrome a proxy in BERINGIA_CHROME_FLAGS). With --attach it tests the run
# that is going already (the one in $BERINGIA_WIN_DIR/run/armed). With --keep-running it skips the shutdown and the
# checks that need it.
#
# While the run goes: XNU running; no VMBus channel on a hosted CPU; a DHCP lease for macOS; ssh into macOS with $BERINGIA_SSH_KEY
# (a private key whose .pub beringia demo chrome installed; skipped without it); a command through the console channel
# (tools/beringia; skipped without it); the desktop and the Dock's icons in the
# framebuffer; Chrome loading URL again, taking typed text, opening its File menu and its Share submenu (Chrome builds
# that submenu with icons from iconservicesagent: a crashing iconservicesagent once hung it for ten minutes); a long
# page scrolling down with the wheel and back up. Over ssh as well: the test account's password refused (keys only);
# the Windows folders (tools/net/beringia-share.sh) read and written both ways; Safari loading a page served on the
# link (beringiaN); Notes, Calculator, TextEdit and System Settings opening their windows.
# After the shutdown: a clean halt (shut down on request, no XNU panic in the run) and both modules unloaded; no BUG, Oops, WARNING or stall in Linux's log; no crash and no launchd throttling
# of iconservicesagent, WindowServer, the Dock or Finder in the unified log (tools/debug/harvest.sh); no process
# spinning on the missing Bluetooth service; URL in Chrome's own log; the crash reports listed; no process with three
# or more of them.
#
# With BERINGIA_INSTANCE=N it boots or attaches to instance N's run (docs/adr/0009-two-instances.md), and checks that
# instance's display, input, network and modules; another instance can run its own test at the same time.
#
# Results: <run dir>/e2e/result.txt, one PASS, FAIL or SKIP line per check, and the frames compared. Exit status 0
# only if no check failed. The input checks assume beringia demo chrome's Chrome window, Chrome's menu layout and, for the
# typing check, Chrome's address bar suggestions. Positions are in pixels from the top left, as macOS lays out its menu
# bar and beringia demo chrome's window at any screen size (tested at 1280x800 and 1920x1080).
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
	"$BERINGIA_CLI" demo chrome "$url" || die "beringia demo chrome failed"
fi
arm=$BERINGIA_WIN_RUN/armed
[ -f "$arm" ] || die "no run is armed ($arm): boot one, or run without --attach"
rd=$(sed -n 's/^run_dir_wsl=//p' "$arm")
run_id=$(sed -n 's/^run_id=//p' "$arm")
[ -d "$rd" ] || die "no run directory $rd"
out=$rd/e2e
mkdir -p "$out"
: > "$out/result.txt"
rm -f "$out"/*.png	# frames of an earlier test of this run: never compare those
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

# ssh: Remote Login (tools/disk/remote-login.py) with the key beringia demo chrome installed for the account. The first
# connection also makes sshd's host keys (sshd-keygen-wrapper), hence the generous timeout.
if [ -z "${BERINGIA_SSH_KEY:-}" ]; then
	res ssh-into-macos SKIP "no BERINGIA_SSH_KEY (a private key whose .pub beringia demo chrome installs)"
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
# (beringia demo chrome installs it when tools/beringia/build.sh has built it); --wait covers a daemon that launchd starts late.
# As the tree's owner, as every client of a run: one multiplexer per user holds the device, and root's own would find
# it busy while the owner's (the control panel's) holds it (run 20261214-155412).
owner=$(stat -c %U "$root")
bch() { timeout 90 runuser -u "$owner" -- "$BERINGIA_CLI" --chan "$BERINGIA_CHAN_DEV" --wait 60 "$@"; }
if [ ! -c "$BERINGIA_CHAN_DEV" ]; then
	res beringia-exec SKIP "no $BERINGIA_CHAN_DEV (a host module without the console channel)"
elif ! grep -q 'chan-daemon' "$rd/meta.txt"; then    # beringia image patch chan-daemon (chan-daemon.py before 164e45f)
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

# Commands in macOS over ssh, for the checks below (they need BERINGIA_SSH_KEY and an address).
mac() {
	timeout "${MAC_TIMEOUT:-120}" ssh -i "$BERINGIA_SSH_KEY" -o BatchMode=yes -o StrictHostKeyChecking=no \
		-o UserKnownHostsFile=/dev/null -o ConnectTimeout=60 -o LogLevel=ERROR "beringia@$lease" "$@"
}
can_ssh() { [ -n "${BERINGIA_SSH_KEY:-}" ] && [ -n "$lease" ]; }

# With a key, sshd takes keys only (remote-login.py's drop-in): the test account's well-known password is refused.
# The password is really offered (ssh's askpass), so a server that still took passwords would log in.
if ! can_ssh; then
	res ssh-password-refused SKIP "needs BERINGIA_SSH_KEY and an address"
elif [ "${BERINGIA_SSH_PASSWORDS:-0}" != 0 ]; then
	res ssh-password-refused SKIP "BERINGIA_SSH_PASSWORDS: password logins allowed on purpose"
else
	askpass=$(mktemp)
	printf '#!/bin/sh\necho beringia\n' > "$askpass"
	chmod 700 "$askpass"
	SSH_ASKPASS=$askpass SSH_ASKPASS_REQUIRE=force timeout 90 setsid ssh -o PubkeyAuthentication=no \
		-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=60 -o NumberOfPasswordPrompts=1 \
		"beringia@$lease" 'echo logged-in' < /dev/null > "$out/ssh-password.txt" 2>&1
	rm -f "$askpass"
	if grep -q 'logged-in' "$out/ssh-password.txt"; then res ssh-password-refused FAIL "the password logged in"
	elif grep -q 'Permission denied (publickey)' "$out/ssh-password.txt"; then
		res ssh-password-refused PASS "$(grep -m1 'Permission denied' "$out/ssh-password.txt")"
	else res ssh-password-refused FAIL "$(tail -1 "$out/ssh-password.txt")"; fi
fi

# Windows folders (tools/net/beringia-share.sh, tools/disk/windows-share.py): a file made in the first shared folder on
# the Linux side is read in macOS at /Volumes/NAME, a file written there in macOS appears in the folder, and 64 MB go
# each way through the share (dd's rates in the detail; the 64 MB read is checked by its MD5 on both sides).
shares=$BERINGIA_STATE/share/shares.tsv
if [ ! -s "$shares" ]; then
	res windows-share SKIP "no shares (BERINGIA_SHARES=none, no smbd, or beringia-share.sh prepare did not run)"
elif ! can_ssh; then
	res windows-share SKIP "needs BERINGIA_SSH_KEY and an address"
else
	IFS=$'\t' read -r sname spath _ < "$shares"
	tag=beringia-e2e-$run_id-$$
	echo "from Linux $tag" > "$spath/$tag-linux.txt"
	dd if=/dev/urandom of="$spath/$tag-read.bin" bs=1M count=64 status=none
	# share-mount.sh mounts once the server answers; give it a minute if it has not yet
	MAC_TIMEOUT=600 mac "for i in \$(seq 60); do mount | grep -q ' on /Volumes/$sname (smbfs' && break; sleep 1; done
		mount | grep ' on /Volumes/$sname (smbfs'; cat /Volumes/$sname/$tag-linux.txt
		echo 'from macOS $tag' > /Volumes/$sname/$tag-mac.txt
		dd if=/Volumes/$sname/$tag-read.bin of=/dev/null bs=1m 2>&1 | tail -1; md5 -q /Volumes/$sname/$tag-read.bin
		dd if=/dev/zero of=/Volumes/$sname/$tag-write.bin bs=1m count=64 2>&1 | tail -1" > "$out/share.txt" 2>&1
	sum=$(md5sum < "$spath/$tag-read.bin" | cut -d' ' -f1)
	wrote=$(stat -c %s "$spath/$tag-write.bin" 2>/dev/null || echo 0)
	# dd's "N bytes transferred in S secs (R bytes/sec)": MB/s
	rates=$(awk '/bytes transferred/ { gsub(/\(/, "", $7); printf "%s%.1f MB/s", (n++ ? " write " : "read "), $7 / 1e6 }' "$out/share.txt")
	if grep -q "from Linux $tag" "$out/share.txt" && grep -q "from macOS $tag" "$spath/$tag-mac.txt" 2>/dev/null &&
		grep -q "^$sum\$" "$out/share.txt" && [ "$wrote" = 67108864 ]; then
		res windows-share PASS "/Volumes/$sname = $spath both ways; $rates"
	else
		res windows-share FAIL "/Volumes/$sname: $(tail -1 "$out/share.txt") (e2e/share.txt)"
	fi
	rm -f "$spath/$tag"-*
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
# page is back at its top: the classic direction gui-user.py sets. A page that does not move, or moves the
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

# Safari, which the image carries (tools/disk/build-container.sh: the App cryptex on the Preboot volume, Safari.app on
# the System volume, the OS cryptex's frameworks with their links), loads a page served from Linux on the instance's
# link, so the host's internet path does not matter: its script reports Safari's user agent back to the server
# (WebKit's networking and web content processes work and run JavaScript), and the page's red fills the middle of the
# screen (Safari draws it). An image without Safari fails.
if ! can_ssh; then
	res safari-loads-page SKIP "needs BERINGIA_SSH_KEY and an address"
elif ! mac test -d /Applications/Safari.app/Contents; then
	res safari-loads-page FAIL "no /Applications/Safari.app in the image (tools/disk/build-container.sh puts it there)"
else
	web=$(mktemp -d)
	lip=$(ip -4 -o addr show dev "$BERINGIA_NETDEV" | awk '{ split($4, a, "/"); print a[1]; exit }')
	printf '%s\n' '<!doctype html><title>Beringia e2e</title><body style="margin:0;background:#c8102e">' \
		'<h1 style="color:#fff;font:72px sans-serif;margin:2em">Safari on Beringia</h1>' \
		"<script>fetch('/js-ran?ua=' + encodeURIComponent(navigator.userAgent))</script>" > "$web/e2e.html"
	(cd "$web" && exec timeout 120 python3 -I -m http.server 8642 --bind "$lip" > "$web/http.log" 2>&1) &
	srv=$!
	fb grab "$out/before-safari" > /dev/null
	sleep 1
	mac "open -a Safari http://$lip:8642/e2e.html" > "$out/safari.txt" 2>&1
	sleep 40
	fb grab "$out/safari" > /dev/null
	mac 'ps -axo comm | grep -E "Safari$|WebKit.WebContent$|WebKit.Networking$"' >> "$out/safari.txt" 2>&1
	cp "$web/http.log" "$out/safari-http.log" 2>/dev/null
	d=$(fb changed "$out/before-safari" "$out/safari" 0.35 0.35 0.3 0.3)
	ua=$(sed -n 's/.*GET \/js-ran?ua=\([^ ]*\) .*/\1/p' "$web/http.log" | head -1 | python3 -I -c 'import sys, urllib.parse; print(urllib.parse.unquote(sys.stdin.read().strip()))')
	if [[ $ua == *Safari/* ]] && gt "$d" 0.5; then res safari-loads-page PASS "$d of the middle changed; its script ran: ${ua##* }"
	else res safari-loads-page FAIL "$d of the middle changed; script: ${ua:-no report} (e2e/safari*.txt, safari-http.log)"; fi
	kill "$srv" 2>/dev/null
	rm -rf "$web"
fi

# Four of macOS's own applications, opened over ssh: each has a process and an on-screen window in WindowServer's list
# (tools/macos/cgprobe, which beringia demo chrome installs, run as root through sudo with the test account's password).
if ! can_ssh; then
	res apps-open SKIP "needs BERINGIA_SSH_KEY and an address"
else
	apps=("Notes" "Calculator" "TextEdit" "System Settings")
	for a in "${apps[@]}"; do
		mac "open -a '$a'" >> "$out/apps.txt" 2>&1
		sleep 25
	done
	fb grab "$out/apps" > /dev/null
	mac "echo beringia | sudo -S -p '' /usr/local/libexec/beringia/cgprobe --rounds 1; ps -axo comm" > "$out/apps-windows.txt" 2>&1
	ok= bad=
	for a in "${apps[@]}"; do
		if grep -q "owner '$a' .* layer 0 " "$out/apps-windows.txt" && grep -q "/$a.app/Contents/MacOS/$a\$" "$out/apps-windows.txt"
		then ok+="$a, "; else bad+="$a, "; fi
	done
	if [ -z "$bad" ]; then res apps-open PASS "windows: ${ok%, }"
	else res apps-open FAIL "no window or process: ${bad%, } (e2e/apps-windows.txt)"; fi
fi

# BeringiaFS (docs/adr/0010-host-filesystem.md; crates/fsd): with BERINGIA_FS_DRIVES set, beringia demo chrome started
# beringia-fsd and macOS mounted its first drive at /Volumes/NAME (beringia-mount). A 4 MiB file each way, the same
# SHA-256 on both sides; a rename and a delete in macOS that Linux sees. Unset: SKIP (e2e's other checks use Samba).
if [ -z "${BERINGIA_FS_DRIVES:-}" ]; then
	res beringia-fs SKIP "BERINGIA_FS_DRIVES unset: no Windows folder served"
else
	fs_e=${BERINGIA_FS_DRIVES%%;*}; fs_name=${fs_e%%=*}; fs_dir=${fs_e#*=}; fs_dir=${fs_dir%:ro}
	case $fs_dir in [A-Za-z]:[/\\]*) fs_dir=$(wslpath -u "$fs_dir") ;; esac
	fs_v=/Volumes/$fs_name
	bch exec -n ls -la "$fs_v" > "$out/beringia-fs-ls.txt" 2>&1
	t0=$(date +%s.%N)
	mac_sum=$(bch exec -u beringia -n -- sh -c "head -c 4194304 /dev/urandom > '$fs_v/e2e-from-mac.bin' && shasum -a 256 '$fs_v/e2e-from-mac.bin'" 2>> "$out/beringia-fs.log" | awk '{ print $1 }')
	t1=$(date +%s.%N)
	lin_of_mac=$(sha256sum "$fs_dir/e2e-from-mac.bin" 2> /dev/null | awk '{ print $1 }')
	head -c 4194304 /dev/urandom > "$fs_dir/e2e-from-linux.bin"
	lin_sum=$(sha256sum "$fs_dir/e2e-from-linux.bin" | awk '{ print $1 }')
	t2=$(date +%s.%N)
	mac_of_lin=$(bch exec -u beringia -n -- shasum -a 256 "$fs_v/e2e-from-linux.bin" 2>> "$out/beringia-fs.log" | awk '{ print $1 }')
	t3=$(date +%s.%N)
	bch exec -u beringia -n -- sh -c "mv '$fs_v/e2e-from-mac.bin' '$fs_v/e2e-renamed.bin' && rm '$fs_v/e2e-from-linux.bin'" >> "$out/beringia-fs.log" 2>&1
	sleep 1
	moved=no; [ -f "$fs_dir/e2e-renamed.bin" ] && [ ! -e "$fs_dir/e2e-from-mac.bin" ] && moved=yes
	gone=no; [ ! -e "$fs_dir/e2e-from-linux.bin" ] && gone=yes
	rm -f "$fs_dir/e2e-renamed.bin" "$fs_dir/e2e-from-mac.bin" "$fs_dir/e2e-from-linux.bin"
	mbs() { awk -v a="$1" -v b="$2" 'BEGIN { printf "%.1f", 4.194304 / (b - a) }'; }
	if [ -n "$mac_sum" ] && [ "$mac_sum" = "$lin_of_mac" ] && [ "$lin_sum" = "$mac_of_lin" ] && [ $moved = yes ] && [ $gone = yes ]; then
		res beringia-fs PASS "$fs_v: 4 MiB each way, SHA-256 equal (macOS write $(mbs "$t0" "$t1") MB/s, read $(mbs "$t2" "$t3") MB/s with the exec's start); rename and delete seen on Linux"
	else
		res beringia-fs FAIL "macOS->Linux ${mac_sum:-none}/${lin_of_mac:-none}, Linux->macOS $lin_sum/${mac_of_lin:-none}, renamed $moved, deleted $gone (e2e/beringia-fs*.{txt,log})"
	fi
fi

# Sound (docs/superpowers/plans/2026-12-12-sound.md): a 3 s 1 000 Hz tone that afplay plays in macOS comes out of
# /dev/beringia-audio, and "Beringia Audio" is macOS's default output device. The tone is caught here with
# beringia-audiod --null --tee ($BERINGIA_AUDIOD, crates/audiod; no PulseAudio needed). When another reader holds the device (a desktop run's
# player, with --attach), only the device's byte count is compared.
if [ ! -c "$BERINGIA_AUDIO_DEV" ]; then
	res sound-plays SKIP "no $BERINGIA_AUDIO_DEV (a host module without sound)"
elif ! grep -q 'BeringiaAudio\.driver' "$rd/meta.txt"; then
	res sound-plays SKIP "no BeringiaAudio.driver in the image (tools/audio/hal/build.sh)"
elif [ ! -c "$BERINGIA_CHAN_DEV" ]; then
	res sound-plays SKIP "no $BERINGIA_CHAN_DEV: no way to play in macOS"
else
	stats=/sys/class/misc/$(basename "$BERINGIA_AUDIO_DEV")/stats
	taken() { awk '$1 == "bytes" || $1 == "dropped" { n += $2 } END { print n + 0 }' "$stats"; }
	python3 -I -c 'import math, struct, sys, wave
w = wave.open(sys.argv[1], "wb"); w.setnchannels(2); w.setsampwidth(2); w.setframerate(48000)
w.writeframes(b"".join(struct.pack("<hh", s, s) for s in (int(16000 * math.sin(2 * math.pi * 1000 * i / 48000)) for i in range(3 * 48000))))' "$out/tone.wav"
	bch exec -u beringia -- sh -c 'cat > /tmp/beringia-tone.wav' < "$out/tone.wav" > /dev/null 2>&1
	bch exec -n system_profiler SPAudioDataType > "$out/audio-devices.txt" 2>&1
	default=$(awk '/^ +Beringia Audio:$/ { b = 1; next } b && /^ +[^ ].*:$/ && !/Default/ && !/:  / { } b && /Default Output Device: Yes/ { print "yes"; exit } b && /^ {8}[^ ]/ { b = 0 }' "$out/audio-devices.txt")
	tee_pid=
	if [ -x "$BERINGIA_AUDIOD" ]; then
		"$BERINGIA_AUDIOD" --device "$BERINGIA_AUDIO_DEV" --null --tee "$out/sound.raw" 2> "$out/audiod.log" &
		tee_pid=$!
		sleep 1
		kill -0 "$tee_pid" 2> /dev/null || tee_pid=
	fi
	t0=$(taken)
	bch exec -u beringia -n -- afplay /tmp/beringia-tone.wav > "$out/afplay.txt" 2>&1
	sleep 2
	t1=$(taken)
	if [ -n "$tee_pid" ]; then
		kill "$tee_pid" 2> /dev/null; wait "$tee_pid" 2> /dev/null
		got=$(python3 -I -c 'import array, sys
a = array.array("f"); a.frombytes(open(sys.argv[1], "rb").read()[: (len(open(sys.argv[1], "rb").read()) // 8) * 8])
left = a[0::2]; loud = [i for i, x in enumerate(left) if abs(x) > 0.05]
if not loud: print("0 0"); sys.exit()
seg = left[loud[0]:loud[-1] + 1]; up = sum(1 for i in range(1, len(seg)) if seg[i - 1] < 0 <= seg[i])
print("%.2f %.0f" % (len(seg) / 48000, up / (len(seg) / 48000)))' "$out/sound.raw")
		read -r secs hz <<< "$got"
		if [ "$default" = yes ] && gt "$secs" 2.5 && gt "$hz" 980 && gt 1020 "$hz"; then
			res sound-plays PASS "$secs s at $hz Hz from /dev/beringia-audio; Beringia Audio is the default output"
		else
			res sound-plays FAIL "caught $secs s at $hz Hz; default output: ${default:-no} (e2e/sound.raw, audio-devices.txt, afplay.txt)"
		fi
	elif [ "$default" = yes ] && [ $((t1 - t0)) -ge 960000 ]; then
		res sound-plays PASS "$((t1 - t0)) bytes through the device (another reader holds it); Beringia Audio is the default output"
	else
		res sound-plays FAIL "$((t1 - t0)) bytes through the device; default output: ${default:-no} (e2e/audio-devices.txt, afplay.txt)"
	fi
fi

# The Apps window (Spotlight's) takes wheel notches. On macOS 26 AppKit asks for a CA_CLIENT work interval when a live
# scroll begins and aborts the process when the kernel refuses it; the shipping kernel asks no privilege for that type,
# and the hosted XNU does as it does (patches/xnu/hosted/0071-ca-client-and-unrestricted-work-intervals-need-n.patch).
if ! can_ssh; then
	res launchpad-scrolls SKIP "needs BERINGIA_SSH_KEY and an address"
else
	spot() { mac 'pgrep -x Spotlight' 2> /dev/null | head -1; }
	ips() { mac 'ls ~/Library/Logs/DiagnosticReports 2> /dev/null | grep -c "^Spotlight"' 2> /dev/null; }
	mac 'open -a Apps' >> "$out/launchpad.txt" 2>&1
	sleep 8
	p0=$(spot) n0=$(ips)
	inj move 0.5 0.5; sleep 1; inj scroll down 2; sleep 3; inj scroll up 2; sleep 8
	p1=$(spot) n1=$(ips)
	echo "Spotlight $p0 -> $p1; reports $n0 -> $n1" >> "$out/launchpad.txt"
	if [ -n "$p0" ] && [ "$p0" = "$p1" ] && [ "$n0" = "$n1" ]; then
		res launchpad-scrolls PASS "Spotlight $p0 alive after four wheel notches in the Apps window"
	else
		res launchpad-scrolls FAIL "Spotlight ${p0:-none} -> ${p1:-gone}; its crash reports $n0 -> $n1 (e2e/launchpad.txt)"
	fi
fi

# A stackshot (spindump) while macOS reads its disk. The CPUs of a stackshot wait for each other with interrupts off;
# a CPU in a disk host call waits for a Linux interrupt that the Linux CPUs under the waiting ones cannot take. Before
# patches/xnu/hosted/0072-a-stackshot-s-waiting-cpus-yield-to-the-host.patch the waiting CPUs never yielded: every
# hosted CPU spun, and the Linux watchdog panicked WSL (RCU stall; 2026-12-12 20:21 and 20:25).
if ! can_ssh; then
	res stackshot-survives SKIP "needs BERINGIA_SSH_KEY and an address"
else
	MAC_TIMEOUT=300 mac "echo beringia | sudo -S -p '' /bin/sh -c 'dd if=/dev/rdisk0 of=/dev/null bs=1m count=4000 2> /dev/null & d=\$!
		/usr/sbin/spindump -notarget 3 10 -file /tmp/e2e-stackshot1.txt > /dev/null 2>&1; r1=\$?
		/usr/sbin/spindump -notarget 3 10 -file /tmp/e2e-stackshot2.txt > /dev/null 2>&1; r2=\$?
		kill \$d 2> /dev/null; echo rc \$r1 \$r2 bytes \$(cat /tmp/e2e-stackshot1.txt /tmp/e2e-stackshot2.txt | wc -c)'" > "$out/stackshot.txt" 2>&1
	alive=$(mac 'echo alive' 2> /dev/null)
	if grep -q '^rc 0 0 bytes [1-9]' "$out/stackshot.txt" && [ "$alive" = alive ]; then
		res stackshot-survives PASS "two spindumps during raw disk reads; $(grep -m1 '^rc' "$out/stackshot.txt")"
	else
		res stackshot-survives FAIL "$(tail -1 "$out/stackshot.txt" | cut -c1-120); macOS answers: ${alive:-no} (e2e/stackshot.txt)"
	fi
fi

if [ "$keep" = 1 ]; then
	res after-shutdown SKIP "--keep-running"
	echo "passed $passes, failed $fails ($out/result.txt)" | tee -a "$out/result.txt"
	exit $((fails > 0))
fi

# ---- after the shutdown
timeout 600 "$BERINGIA_CLI" stop --run > "$out/stop.txt" 2>&1	# a hosted CPU that does not come back blocks rmmod
timeout 120 "$root/tools/net/beringia-net.sh" down > /dev/null 2>&1 || true
# The whole run's log (beringia boot cleared it at the start unless another instance ran: then it has that run's lines too,
# and Linux's warnings are the machine's either way), taken after the halt and the unload (beringia stop --run's rmmod).
dmesg > "$out/dmesg-after-stop.txt"
# A run whose XNU panicked did not halt cleanly, whatever beringia stop --run printed: a panic leaves the loader "halted" too, and
# beringia stop --run once reported such a run halted by launchd's path (run 20261207-124923, a panic at boot).
if beringia_panicked "$out/dmesg-after-stop.txt"; then
	res clean-halt FAIL "XNU panicked: $(grep -a -F "$BERINGIA_LOG_PREFIX" "$out/dmesg-after-stop.txt" | grep -a -m1 'panic(cpu' | cut -c1-200)"
elif grep -q 'shut down and halted' "$out/stop.txt"; then res clean-halt PASS "$(grep -m1 'halted' "$out/stop.txt")"
else res clean-halt FAIL "$(grep -m1 '^XNU' "$out/stop.txt" || tail -1 "$out/stop.txt")"; fi
if beringia_active; then
	# XNU may still be writing its disk image, and a CPU left behind can make umount and network changes hang.
	res modules-unloaded FAIL "$(beringia_loaded | awk -v i="$bi" '$1 == i { printf "%s ", $2 }')still loaded: the rest skipped"
	echo "passed $passes, failed $fails ($out/result.txt)" | tee -a "$out/result.txt"
	exit 1
fi
res modules-unloaded PASS "$BERINGIA_XNU_MOD and $BERINGIA_HOST_MOD"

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
	# The run boots the warm golden image: its login must not be a first login (UserAccountUpdater for a new user, Dock
	# half a minute after the session: docs/research/2026-12-08-first-login-black-screen.md), and its log is its own.
	timeout 600 python3 -I "$root/tools/debug/login_check.py" "$ul" > "$out/login.txt" 2>&1
	rc=$?
	w=$(awk '{ $1 = $1 } 1' "$out/login.txt" | paste -sd';' | sed 's/;/; /g')
	if [ "$rc" = 0 ]; then res not-a-first-login PASS "$w"
	elif [ "$rc" = 1 ]; then res not-a-first-login FAIL "$w"
	else res not-a-first-login SKIP "$w"; fi
else
	res desktop-services-stable SKIP "no decoded unified log (BERINGIA_UNIFIEDLOG; see $out/harvest.txt)"
	res no-bluetooth-spin SKIP "no decoded unified log"
	res not-a-first-login SKIP "no decoded unified log"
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
# a snapshot or a copy; a container with its Data volume over the firmlinks (tools/disk/container-mount.sh)
"$BERINGIA_ROOT/tools/disk/container-mount.sh" -o "$o" "$img" "$m" || exit 1
for f in "$m"/private/var/tmp/open-app.* "$m"/private/var/tmp/org.beringia.*.log; do [ -f "$f" ] && cp "$f" "$out/"; done
"$BERINGIA_ROOT/tools/disk/container-mount.sh" -u "$m"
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

# No crash loop: no process left three or more crash reports, mds among them. On the single-volume image, which had no
# Data volume, mds crash-looped whenever a volume was mounted after the boot; on the 2026-12-03 container it did not,
# with a share mounted (run 20261203-180149: 0 mds crash reports). The current golden with a share: unverified
# until the root-fix plan's Task 7.
if [ -d "$rd/macos-logs/DiagnosticReports" ]; then
	counts=$(find "$rd/macos-logs/DiagnosticReports" -maxdepth 1 -name '*.ips' -printf '%f\n' |
		sed -E 's/-[0-9]{4}-[0-9]{2}-[0-9]{2}-[0-9]{6}(\.[0-9]+)?\.ips$//' | sort | uniq -c | awk '$1 >= 3 { print $2, $1 }')
	loops=$(awk 'NF { printf "%s x%s, ", $1, $2 }' <<< "$counts")
	if [ -z "$loops" ]; then res no-crash-loops PASS "no process with 3 or more crash reports"
	else res no-crash-loops FAIL "${loops%, }"; fi
else
	res no-crash-loops SKIP "no DiagnosticReports harvested (see e2e/harvest.txt)"
fi

echo "passed $passes, failed $fails ($out/result.txt)" | tee -a "$out/result.txt"
exit $((fails > 0))
