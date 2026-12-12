#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# End-to-end test of two hosted macOS instances at once (docs/adr/0009-two-instances.md). Run as root:
#
#   tests/e2e/two-instances.sh [URL]
#
# Boots instance 0 and instance 1 at the same time with scripts/run/chrome-demo.sh URL (default https://www.baidu.com),
# then checks, while both run, what each has of its own: its modules, devices and network device, its memory (the
# claims in /proc/iomem against its share), its hosted CPUs on its own Linux CPUs, no VMBus channel on either's CPUs,
# its DHCP lease on its own network, ssh into it with the memory and CPUs macOS sees there (BERINGIA_SSH_KEY, as for
# chrome-desktop.sh), and a drawn desktop in its framebuffer. Then tests/e2e/chrome-desktop.sh --attach runs on both
# at once: each drives its own Chrome through its own input device and stops its own run. At the end: both halted
# cleanly, no Beringia module, network device, dnsmasq or NAT table is left, and the host settings are back.
#
# Results: <run dir>/two/result.txt of each run (the same file), one PASS, FAIL or SKIP line per check, and each
# run's own e2e/result.txt. Exit status 0 only if no check failed. BERINGIA_CHROME_SHOTS defaults to 120,300,600 here:
# in 3.5 GiB each, logging in takes longer than with all the memory (the Dock was not drawn yet six minutes after both
# booted, runs 20261201-225436 and -i1), and chrome-desktop.sh's checks start after the last screenshot.
set -uo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root (wsl -u root)"
url=${1:-https://www.baidu.com}
root=$BERINGIA_ROOT
: "${BERINGIA_WIN_DIR:?set BERINGIA_WIN_DIR: the test reads the run directories}"
[ -z "$(beringia_loaded)" ] || die "a run is active ($(beringia_loaded | awk '{ printf "%s ", $2 }')): end it first"
export BERINGIA_CHROME_SHOTS=${BERINGIA_CHROME_SHOTS:-120,300,600}
mkdir -p "$BERINGIA_WORK/tmp"
work=$(mktemp -d "$BERINGIA_WORK/tmp/two.XXXXXX")
fails=0 passes=0
out=$work/result.txt
res() {	# res CHECK PASS|FAIL|SKIP DETAIL
	printf '%-4s %-24s %s\n' "$2" "$1" "$3" | tee -a "$out"
	case $2 in FAIL) fails=$((fails + 1)) ;; PASS) passes=$((passes + 1)) ;; esac
}
# instance N's settings, as scripts/lib/env.sh derives them
inst() { (export BERINGIA_INSTANCE=$1; . "$root/scripts/lib/env.sh"; eval "echo \"\$$2\""); }
echo "two instances, $url, $(date -Is)" | tee -a "$out"
iomem0=$(grep -c beringia /proc/iomem)
fwd0=$(sysctl -n net.ipv4.ip_forward)

# ---- both at once
for i in 0 1; do
	BERINGIA_INSTANCE=$i "$root/scripts/run/chrome-demo.sh" "$url" > "$work/demo$i.log" 2>&1 &
	pid[i]=$!
done
for i in 0 1; do
	if wait "${pid[i]}"; then res "boot-$i" PASS "chrome-demo.sh (instance $i)"
	else res "boot-$i" FAIL "chrome-demo.sh exited $? ($(tail -1 "$work/demo$i.log"))"; fi
done
for i in 0 1; do
	arm=$(inst "$i" BERINGIA_WIN_RUN)/armed
	rd[i]=$(sed -n 's/^run_dir_wsl=//p' "$arm" 2>/dev/null)
	run[i]=$(sed -n 's/^run_id=//p' "$arm" 2>/dev/null)
done
echo "runs ${run[0]:-?} and ${run[1]:-?}" | tee -a "$out"
if [ -z "${rd[0]}" ] || [ -z "${rd[1]}" ]; then
	# no point in checking a run that is not there; end the other one
	for i in 0 1; do [ -z "${rd[i]}" ] || BERINGIA_INSTANCE=$i "$root/scripts/run/stop.sh" > "$work/stop$i.log" 2>&1; done
	for i in 0 1; do BERINGIA_INSTANCE=$i "$root/tools/net/beringia-net.sh" down > /dev/null 2>&1; done
	res both-running FAIL "a run did not come up (demo0.log, demo1.log); the other was stopped"
	echo "passed $passes, failed $fails" | tee -a "$out"
	for i in 0 1; do [ -z "${rd[i]}" ] || { mkdir -p "${rd[i]}/two"; cp "$work"/* "${rd[i]}/two/" 2>/dev/null; }; done
	exit 1
fi
res linux-memory SKIP "$(free -m | awk '/^Mem:/ { printf "Linux with both running: %d MiB, %d MiB available", $2, $7 }')"

for i in 0 1; do
	xnu=$(inst "$i" BERINGIA_XNU_MOD) host=$(inst "$i" BERINGIA_HOST_MOD)
	st=$(cat "/sys/module/$xnu/parameters/state" 2>/dev/null || echo "not loaded")
	if [ "$st" = running ] && grep -q "^$host " /proc/modules; then res "running-$i" PASS "$host and $xnu, $st"
	else res "running-$i" FAIL "$xnu: $st"; fi

	fbdev=$(inst "$i" BERINGIA_FB_DEV) netdev=$(inst "$i" BERINGIA_NETDEV) indev=/dev/beringia-input${i#0}
	if [ -c "$fbdev" ] && [ -c "$indev" ] && ip link show "$netdev" > /dev/null 2>&1; then
		res "devices-$i" PASS "$fbdev $indev $netdev"
	else res "devices-$i" FAIL "$fbdev $indev $netdev: $(ls "$fbdev" "$indev" 2>&1 | tr '\n' ' ')"; fi

	# the claims in /proc/iomem, named after the instance (beringia, beringia1), are exactly the share scripts/lib/env.sh
	# gives it
	want=$(beringia_ranges "$(inst "$i" BERINGIA_RUN_CARVE)" | while read -r a b; do printf '%x-%x\n' "$a" $((b - 1)); done | sort)
	have[i]=$(awk -v m="${native/linux/host/_host/}" '$NF == m { print $1 }' /proc/iomem | sort)
	if [ -n "$want" ] && [ "$want" = "${have[i]}" ]; then res "memory-$i" PASS "$(echo "${have[i]}" | tr '\n' ' ')as ${native/linux/host/_host/}"
	else res "memory-$i" FAIL "want $(echo "$want" | tr '\n' ' '); /proc/iomem: $(echo "${have[i]}" | tr '\n' ' ')"; fi

	# every hosted CPU's thread on its own Linux CPU of the instance's range: the host logs where each thread really
	# runs (the threads themselves are not visible from inside a WSL distribution's PID namespace). The line is
	# "cpu K: thread on Linux CPU L", with whatever native/linux/host/cpu.c adds after L (since 249c19d " (N us after the wake)";
	# an end-of-line match found none of them, runs 20261207-210240 and -i1)
	first[i]=$(inst "$i" BERINGIA_RUN_LINUX_CPU) count[i]=$(cat "/sys/module/$xnu/parameters/ncpus" 2>/dev/null || echo 0)
	place[i]=$(sed -n 's/^cpu \([0-9][0-9]*\): thread on Linux CPU \([0-9][0-9]*\).*/\1 \2/p' "${rd[i]:-/nonexistent}/trace.txt" 2>/dev/null)
	bad='' n=0
	while read -r k l; do
		[ -n "$k" ] || continue
		n=$((n + 1))
		[ "$l" = $((first[i] + k)) ] || bad+=" cpu $k on $l"
	done <<< "${place[i]}"
	if [ "${count[i]}" -gt 0 ] && [ "$n" = "${count[i]}" ] && [ -z "$bad" ]; then
		res "cpus-$i" PASS "$n CPU threads on Linux CPUs ${first[i]}-$((first[i] + count[i] - 1))"
	else res "cpus-$i" FAIL "$n of ${count[i]} CPU threads seen,${bad:- all on their own Linux CPU}"; fi
done

# the two instances' memory claims and CPU ranges do not overlap, and no CPU thread runs on the other's CPUs
bad=''
while read -r a0 b0; do
	while read -r a1 b1; do
		[ -n "$a0" ] && [ -n "$a1" ] || continue
		[ $((0x$a0)) -gt $((0x$b1)) ] || [ $((0x$a1)) -gt $((0x$b0)) ] || bad+=" $a0-$b0/$a1-$b1"
	done < <(tr '-' ' ' <<< "${have[1]}")
done < <(tr '-' ' ' <<< "${have[0]}")
if [ -z "$bad" ] && [ -n "${have[0]}" ] && [ -n "${have[1]}" ]; then res memory-disjoint PASS "no claim of one inside the other's"
else res memory-disjoint FAIL "overlapping:${bad:- (a claim is missing)}"; fi
bad=''
[ $((first[0] + count[0])) -le "${first[1]}" ] || [ $((first[1] + count[1])) -le "${first[0]}" ] ||
	bad=" ranges ${first[0]}+${count[0]} and ${first[1]}+${count[1]}"
for i in 0 1; do
	o=$((1 - i))
	while read -r k l; do
		[ -n "$k" ] || continue
		[ "$l" -lt "${first[o]}" ] || [ "$l" -ge $((first[o] + count[o])) ] || bad+=" instance $i's cpu $k on $l"
	done <<< "${place[i]}"
done
if [ -z "$bad" ] && [ "${count[0]}" -gt 0 ] && [ "${count[1]}" -gt 0 ]; then
	res cpus-disjoint PASS "Linux CPUs ${first[0]}-$((first[0] + count[0] - 1)) and ${first[1]}-$((first[1] + count[1] - 1))"
else res cpus-disjoint FAIL "${bad:- no CPUs counted}"; fi

on=0 ranges=
for i in 0 1; do
	f=$(cat "/sys/module/$(inst "$i" BERINGIA_XNU_MOD)/parameters/linux_cpu" 2>/dev/null || echo 1)
	n=$(cat "/sys/module/$(inst "$i" BERINGIA_XNU_MOD)/parameters/ncpus" 2>/dev/null || echo 0)
	ranges+=" $f-$((f + n - 1))"
	for c in /sys/bus/vmbus/devices/*/channels/*/cpu; do
		[ -r "$c" ] || continue
		c=$(cat "$c")
		if [ "$c" -ge "$f" ] && [ "$c" -lt $((f + n)) ]; then on=$((on + 1)); fi
	done
done
if [ "$on" = 0 ]; then res vmbus-off-both PASS "no channel on CPUs$ranges"
else res vmbus-off-both FAIL "$on channels on CPUs$ranges"; fi

for i in 0 1; do
	# a lease given during this run (dnsmasq keeps unexpired ones across restarts: 12 h leases), in its own network
	d=$(sed -n 's/^date=//p' "${rd[i]}/meta.txt" 2>/dev/null)
	started=$(date -d "$d" +%s 2>/dev/null || true)
	leases=$(inst "$i" BERINGIA_STATE)/dnsmasq.leases
	lease=
	[ -z "$started" ] || lease=$(awk -v t="$started" '$1 - 43200 >= t - 60 { print $3; exit }' "$leases" 2>/dev/null)
	case $lease in
	"192.168.$((77 + i))."*) res "lease-$i" PASS "$lease in $leases" ;;
	*) why="no lease given during this run"; [ -n "$started" ] || why="no date= in ${rd[i]}/meta.txt"
		res "lease-$i" FAIL "${lease:-$why} in $leases" ;;
	esac
	BERINGIA_INSTANCE=$i python3 -I "$root/tests/e2e/fbcheck.py" grab "$work/fb$i" > /dev/null 2>&1
	n=$(python3 -I "$root/tests/e2e/fbcheck.py" colours "$work/fb$i" 2>/dev/null || echo 0)
	if [ "$n" -gt 1500 ]; then res "desktop-$i" PASS "$n colours in $(inst "$i" BERINGIA_FB_DEV)"
	else res "desktop-$i" FAIL "$n colours in $(inst "$i" BERINGIA_FB_DEV)"; fi
	if [ -z "${BERINGIA_SSH_KEY:-}" ]; then res "ssh-$i" SKIP "no BERINGIA_SSH_KEY"; continue; fi
	if [ -z "$lease" ]; then res "ssh-$i" FAIL "no address"; continue; fi
	timeout 120 ssh -i "$BERINGIA_SSH_KEY" -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
		-o ConnectTimeout=60 -o LogLevel=ERROR "beringia@$lease" \
		'uname -sr; sw_vers -productVersion; sysctl -n hw.memsize hw.ncpu; top -l 1 -n 0 | grep -E "^PhysMem|^Load"; sysctl vm.swapusage; memory_pressure | tail -1' \
		> "$work/ssh$i.txt" 2>&1
	if grep -q '^Darwin ' "$work/ssh$i.txt"; then
		mem=$(awk 'NR == 3 { printf "%.2f GiB", $1 / 1073741824 }' "$work/ssh$i.txt")
		res "ssh-$i" PASS "$(head -1 "$work/ssh$i.txt"), hw.memsize $mem, $(sed -n 4p "$work/ssh$i.txt") CPUs"
		sed -n '5,$p' "$work/ssh$i.txt" | sed "s/^/       instance $i: /" | tee -a "$out"
	else
		res "ssh-$i" FAIL "$(tail -1 "$work/ssh$i.txt")"
	fi
done

# ---- each run's own end-to-end test, both at once; each ends its own run
for i in 0 1; do
	BERINGIA_INSTANCE=$i "$root/tests/e2e/chrome-desktop.sh" --attach "$url" > "$work/e2e$i.log" 2>&1 &
	pid[i]=$!
done
for i in 0 1; do
	wait "${pid[i]}"
	rc=$?
	sum=$(tail -1 "$work/e2e$i.log")
	failed=$(awk '$1 == "FAIL" { printf "%s ", $2 }' "${rd[i]:-/nonexistent}/e2e/result.txt" 2>/dev/null)
	if [ "$rc" = 0 ]; then res "e2e-$i" PASS "$sum"; else res "e2e-$i" FAIL "$sum; failed: ${failed:-?}"; fi
done

# ---- after both
left=$(beringia_loaded | awk '{ printf "%s ", $2 }')
if [ -z "$left" ]; then res modules-unloaded PASS "no Beringia module"; else res modules-unloaded FAIL "$left"; fi
for i in 0 1; do BERINGIA_INSTANCE=$i "$root/tools/net/beringia-net.sh" down > /dev/null 2>&1; done
rest=
ip link show beringia0 > /dev/null 2>&1 && rest+="beringia0 "
ip link show beringia1 > /dev/null 2>&1 && rest+="beringia1 "
# (captured first: `cmd | grep -q` can fail with SIGPIPE under pipefail and hide what is left)
p=$(pgrep -x dnsmasq -a || true)
grep -q 'beringia' <<< "$p" && rest+="dnsmasq "
t=$(nft list tables ip 2>/dev/null || true)
grep -q -E 'table ip beringia[0-9]*$' <<< "$t" && rest+="nft "
[ "$(grep -c beringia /proc/iomem)" = "$iomem0" ] || rest+="iomem "
[ "$(sysctl -n net.ipv4.ip_forward)" = "$fwd0" ] || rest+="ip_forward "
[ ! -f "$BERINGIA_MACHINE_STATE/host-settings" ] || rest+="host-settings "
if [ -z "$rest" ]; then res nothing-left PASS "no network device, dnsmasq, NAT table or claim; forwarding and settings back"
else res nothing-left FAIL "$rest"; fi

echo "passed $passes, failed $fails" | tee -a "$out"
for i in 0 1; do
	[ -n "${rd[i]:-}" ] && [ -d "${rd[i]}" ] || continue
	mkdir -p "${rd[i]}/two"
	cp "$work"/* "${rd[i]}/two/" 2>/dev/null
done
echo "results: ${rd[0]:-?}/two/result.txt"
rm -rf "$work"
exit $((fails > 0))
