#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Captures the host's internal-adapter-info reply (the VAIL capability bit) by recreating the dxg adapter with an
# ordered dxgkrnl rebind while tools/debug/vail-probe.bt is attached (docs/research/2026-12-06-b4-capability-probe.md):
#
#   tools/debug/vail-capture.sh [--dry-run] [--out DIR]        # as root
#
# Pre-checks, else "vail-capture: refused: <why>" and exit 3 with nothing written: root; no other vail-capture;
# bpftrace, python3, vulkaninfo and dmesg present; dzn (VK_DRIVER_FILES=$BERINGIA_WORK/gpu/dzn/dzn_icd.json, as in
# gpu/dxg/scripts/build-dzn.sh) enumerates a device now; the run queue's running/ is empty; no beringia-gpud; no
# beringia module loaded; no process has /dev/dxg open (/proc of this distro: other WSL distros are not visible).
# The devices are read at run time: the one PCI function bound to dxgkrnl, and the one VMBus device bound to it whose
# class is the per-adapter vGPU channel (HV_GPUP_DXGK_VGPU_GUID, include/linux/hyperv.h; dxg_vmbus_id_table in
# drivers/hv/dxgkrnl/dxgmodule.c). The global dxgkrnl channel (HV_GPUP_DXGK_GLOBAL_GUID), the other VMBus device
# dxgkrnl drives, is not touched.
#
# --dry-run: the pre-checks, the devices, the probe gate run with no bpftrace attached, and the four writes in order
#   as "would write ID > PATH": PCI unbind, VMBus unbind, PCI bind, VMBus bind. Exit 0.
# Otherwise, into DIR (default $BERINGIA_WORK/evidence/vail-YYYYmmdd-HHMMSS): a marker in /dev/kmsg; bpftrace
#   vail-probe.bt > probe.log, waited on until it prints "armed" (30 s) and then until the probe gate passes (30 s:
#   bpftrace alive, no ERROR in probe.log, the kprobe and kretprobe of dxgvmb_send_sync_msg and of
#   dxgvmb_send_get_internal_adapter_info in /sys/kernel/debug/kprobes/list; else "refused: probes not attached",
#   exit 3, sysfs untouched); the pre-checks again; the four writes, 2 s apart, SIGINT/SIGTERM/SIGHUP ignored
#   meanwhile (steps.txt); up to 10 s for a capture line; SIGINT to bpftrace; the number of capture lines
#   (steps.txt); dmesg since the marker (dmesg.txt); the post-check (post.txt: /dev/dxg, both devices bound again,
#   dzn enumerates a device); python3 -I vail_probe.py --log probe.log.
# Exit: vail_probe.py's (0 captured, 2 mismatch, 1 otherwise), 3 refused, 4 the GPU did not come back (the manual
#   recovery order is printed).
set -uo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
work=${BERINGIA_WORK:-/home/solar/beringia-work}
runq=${RUNQ_DIR:-$work/runq}
dzn_icd=${VAIL_DZN_ICD:-$work/gpu/dzn/dzn_icd.json}
bt=$here/vail-probe.bt
decoder=$here/vail_probe.py
kplist=/sys/kernel/debug/kprobes/list
pci_drv=/sys/bus/pci/drivers/dxgkrnl
vmbus_drv=/sys/bus/vmbus/drivers/dxgkrnl
vgpu_class=6e382d18-3336-4f4b-acc4-2b7703d4df4a	# HV_GPUP_DXGK_VGPU_GUID
global_class=dde9cbc0-5060-4436-9448-ea1254a5d177	# HV_GPUP_DXGK_GLOBAL_GUID
# what the probe gate waits for in the kprobes list: "TYPE FUNCTION", k = kprobe, r = kretprobe
gate_probes=("k dxgvmb_send_sync_msg" "r dxgvmb_send_sync_msg"
	"k dxgvmb_send_get_internal_adapter_info" "r dxgvmb_send_get_internal_adapter_info")

dry=0 out='' dir='' own_top='' bpid='' pci='' vmb='' vmb_others=''

say() { echo "vail-capture: $*"; }
note() { [ -z "$dir" ] || printf '%s %s\n' "$(date '+%F %T.%3N')" "$*" >> "$dir/steps.txt"; }
refuse() {
	say "refused: $*"
	note "refused: $*"
	exit 3
}
# alive PID: the process exists and is not a zombie
alive() {
	local s
	s=$(sed 's/^.*) //' "/proc/$1/stat" 2> /dev/null) || return 1
	[ -n "$s" ] && [ "${s%% *}" != Z ]
}
stop_bpftrace() {	# SIGINT (bpftrace then runs END: "done="), SIGKILL after 10 s
	local i
	[ -n "$bpid" ] || return 0
	kill -INT "$bpid" 2> /dev/null
	for i in $(seq 20); do
		alive "$bpid" || break
		sleep 0.5
	done
	if alive "$bpid"; then
		note "bpftrace ignored SIGINT for 10 s: SIGKILL"
		kill -KILL "$bpid" 2> /dev/null
	fi
	wait "$bpid" 2> /dev/null
	bpid=''
}
# shellcheck disable=SC2317	# run by the EXIT trap
on_exit() {
	stop_bpftrace
	# the evidence belongs to the owner of the directory it is in, not to root
	if [ -n "$own_top" ]; then
		chown -R "$(stat -c %u:%g "$(dirname "$own_top")")" "$own_top" 2> /dev/null
	elif [ -n "$dir" ]; then
		chown "$(stat -c %u:%g "$dir")" "$dir"/{probe.log,steps.txt,dmesg.txt,post.txt} 2> /dev/null
	fi
}
trap on_exit EXIT

usage() { echo "usage: vail-capture.sh [--dry-run] [--out DIR]  (as root)"; }
while [ $# -gt 0 ]; do
	case $1 in
	--dry-run) dry=1 ;;
	--out)
		[ $# -ge 2 ] || refuse "--out needs a directory"
		out=$2
		shift
		;;
	--out=*) out=${1#--out=} ;;
	-h | --help)
		usage
		exit 0
		;;
	*) refuse "unknown argument $1 ($(usage))" ;;
	esac
	shift
done

# --- pre-checks

tool_checks() {
	local t
	[ "$(id -u)" = 0 ] || refuse "not root (the checks read every process's open files and debugfs)"
	for t in bpftrace python3 vulkaninfo dmesg lsmod pgrep timeout flock; do
		command -v "$t" > /dev/null || refuse "$t is missing"
	done
	[ -r "$bt" ] || refuse "$bt is missing"
	[ -r "$decoder" ] || refuse "$decoder is missing"
	[ -r "$dzn_icd" ] || refuse "no dzn ICD at $dzn_icd (gpu/dxg/scripts/build-dzn.sh; or set VAIL_DZN_ICD)"
}

# dzn_summary FILE: vulkaninfo --summary through dzn alone into FILE; 0 when it lists a dzn device
dzn_summary() {
	VK_DRIVER_FILES=$dzn_icd timeout 60 vulkaninfo --summary > "$1" 2>&1 < /dev/null
	grep -q 'driverID *= *DRIVER_ID_MESA_DOZEN' "$1"
}
dzn_name() { sed -n 's/^[[:space:]]*deviceName *= *//p' "$1" | head -1; }

# dxg_holders: "PID(COMM)" of each process, other than this one, with /dev/dxg open
dxg_holders() {
	local d pid out=''
	for d in $(find /proc/[0-9]*/fd -maxdepth 1 -lname /dev/dxg -printf '%h\n' 2> /dev/null | sort -u); do
		pid=${d#/proc/}
		pid=${pid%%/*}
		[ "$pid" != "$$" ] || continue
		out+="$pid($(cat "/proc/$pid/comm" 2> /dev/null)) "
	done
	echo "${out% }"
}

# idle_checks: the machine is idle for a rebind (the plan's rebind conditions); the /dev/dxg check last
idle_checks() {
	local jobs p n
	if [ -d "$runq/running" ]; then
		jobs=$(find "$runq/running" -mindepth 1 -maxdepth 1 -printf '%f ')
		[ -z "$jobs" ] || refuse "the run queue is running ${jobs% } ($runq/running)"
	fi
	p=$(pgrep -x beringia-gpud | tr '\n' ' ')
	[ -z "$p" ] || refuse "beringia-gpud is running (pid ${p% })"
	n=$(lsmod | grep -c '^beringia')
	[ "$n" = 0 ] || refuse "$n beringia module(s) loaded: $(lsmod | awk '/^beringia/ { printf "%s ", $1 }')"
	p=$(dxg_holders)
	[ -z "$p" ] || refuse "/dev/dxg is open in $p"
}

# discover: the PCI function and the vGPU VMBus device bound to dxgkrnl, exactly one of each
discover() {
	local d n c pcis=() vgpus=() others=()
	for d in "$pci_drv"/*; do
		n=${d##*/}
		[[ $n =~ ^[0-9a-f]{4}:[0-9a-f]{2}:[0-9a-f]{2}\.[0-9]$ ]] && pcis+=("$n")
	done
	[ ${#pcis[@]} = 1 ] ||
		refuse "need exactly one PCI device bound to dxgkrnl, found ${#pcis[@]}: ${pcis[*]:-none} ($pci_drv)"
	for d in "$vmbus_drv"/*; do
		n=${d##*/}
		[[ $n =~ ^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$ ]] || continue
		c=$(tr -d '{}\n' < "$d/class_id" 2> /dev/null)
		case $c in
		"$vgpu_class") vgpus+=("$n") ;;
		"$global_class") others+=("$n (the global channel)") ;;
		*) others+=("$n (class ${c:-unreadable})") ;;
		esac
	done
	[ ${#vgpus[@]} = 1 ] ||
		refuse "need exactly one vGPU VMBus device (class $vgpu_class) bound to dxgkrnl, found ${#vgpus[@]}: ${vgpus[*]:-none} ($vmbus_drv)"
	pci=${pcis[0]}
	vmb=${vgpus[0]}
	vmb_others=$(printf '%s; ' "${others[@]}")
	vmb_others=${vmb_others%; }
}

# --- the probe gate

# kp_counts: for each of gate_probes, how many live entries the kprobes list holds; fails when it cannot be read.
# A line is "ADDR  TYPE  FUNCTION+OFFSET  [FLAGS]" (the offset is 0x4 here: past the ENDBR).
kp_counts() {
	local e out=''
	cat "$kplist" > /dev/null 2>&1 || return 1
	for e in "${gate_probes[@]}"; do
		out+="$(awk -v t="${e%% *}" -v f="${e#* }" '
			$2 == t && $0 !~ /\[(GONE|DISABLED)\]/ { split($3, a, "+"); if (a[1] == f) n++ }
			END { print n + 0 }' "$kplist") "
	done
	echo "${out% }"
}

# probe_gate PID LOG BASE: 0 when bpftrace PID is alive, LOG has no ERROR and each of gate_probes is listed more often
# than BASE (kp_counts before bpftrace started) says; else prints the first reason and returns 1
probe_gate() {
	local pid=$1 log=$2 s i was=() is=()
	read -r -a was <<< "$3"
	alive "$pid" || { echo "bpftrace (pid $pid) is not running"; return 1; }
	! grep -q ERROR "$log" || { echo "$log has an ERROR: $(grep -m1 ERROR "$log")"; return 1; }
	s=$(kp_counts) || { echo "cannot read $kplist"; return 1; }
	read -r -a is <<< "$s"
	for i in "${!gate_probes[@]}"; do
		[ "${is[i]:-0}" -gt "${was[i]:-0}" ] || { echo "not in $kplist: ${gate_probes[i]}"; return 1; }
	done
}

# wait_probes LOG BASE: up to 30 s for "armed" (printed in BEGIN, before the probes attach), then up to 30 s for
# probe_gate; prints why not and returns 1
wait_probes() {
	local log=$1 base=$2 end why
	end=$(($(date +%s) + 30))
	until grep -q '^vail_probe: armed' "$log"; do
		alive "$bpid" || { echo "bpftrace exited before it printed armed"; return 1; }
		[ "$(date +%s)" -lt "$end" ] || { echo "no \"vail_probe: armed\" in 30 s"; return 1; }
		sleep 0.5
	done
	end=$(($(date +%s) + 30))
	until why=$(probe_gate "$bpid" "$log" "$base"); do
		case $why in
		"bpftrace "* | *" has an ERROR"*) ;;	# these do not heal
		*) if [ "$(date +%s)" -lt "$end" ]; then sleep 0.5; continue; fi ;;
		esac
		echo "$why"
		return 1
	done
}

# --- the rebind

recovery() {
	cat << EOF
vail-capture: the GPU did not come back
vail-capture: manual recovery, as root, in this order (a bind that answers "Device or resource busy" is already bound):
  1. echo $pci > $pci_drv/bind
  2. echo $vmb > $vmbus_drv/bind
  3. check: ls -l /dev/dxg; ls $pci_drv $vmbus_drv; VK_DRIVER_FILES=$dzn_icd vulkaninfo --summary | grep -A8 '^GPU'
  4. if both are bound and dzn still sees no device (the adapter stayed stopped), the ordered rebind once more:
     echo $pci > $pci_drv/unbind; sleep 2; echo $vmb > $vmbus_drv/unbind; sleep 2
     echo $pci > $pci_drv/bind; sleep 2; echo $vmb > $vmbus_drv/bind
  5. last resort, from Windows: wsl.exe --shutdown, then start Ubuntu-24.04 again (restarts the WSL VM)
EOF
}

# write_step N ID PATH: one sysfs write, logged in steps.txt
write_step() {
	local err
	if err=$({ printf '%s\n' "$2" > "$3"; } 2>&1); then
		note "step $1: wrote $2 > $3"
		say "step $1: $2 > $3"
		return 0
	fi
	note "step $1: FAILED: $2 > $3: $err"
	say "step $1: FAILED: $2 > $3: $err"
	return 1
}

# post_check: appends to post.txt; prints each failure; 0 when the GPU is back
post_check() {
	local bad=0 vk try
	{
		echo "# ls -l /dev/dxg"
		ls -l /dev/dxg 2>&1
		echo "# ls $pci_drv $vmbus_drv"
		ls "$pci_drv" "$vmbus_drv" 2>&1
	} >> "$dir/post.txt"
	[ -c /dev/dxg ] || { echo "/dev/dxg is missing"; bad=1; }
	[ -e "$pci_drv/$pci" ] || { echo "$pci is not bound to dxgkrnl"; bad=1; }
	[ -e "$vmbus_drv/$vmb" ] || { echo "$vmb is not bound to dxgkrnl"; bad=1; }
	vk=$(mktemp)
	for try in 1 2 3; do
		dzn_summary "$vk" && break
		sleep 5
	done
	{
		echo "# VK_DRIVER_FILES=$dzn_icd vulkaninfo --summary 2>&1 | head -60  (try $try of 3)"
		head -60 "$vk"
	} >> "$dir/post.txt"
	grep -q 'driverID *= *DRIVER_ID_MESA_DOZEN' "$vk" || { echo "dzn enumerates no device"; bad=1; }
	rm -f "$vk"
	return $bad
}

# --- main

# a /dev/dxg descriptor inherited from the caller is closed, so that neither this script nor bpftrace holds the device
for f in "/proc/$$/fd/"*; do
	[ "$(readlink "$f" 2> /dev/null)" != /dev/dxg ] || eval "exec ${f##*/}<&-"
done
tool_checks
lock=/run/lock
[ -d "$lock" ] || lock=/run
exec 8> "$lock/vail-capture.lock"
flock -n 8 || refuse "another vail-capture is running ($lock/vail-capture.lock)"

vk=$(mktemp)
if ! dzn_summary "$vk"; then
	rm -f "$vk"
	refuse "dzn enumerates no device before the rebind (VK_DRIVER_FILES=$dzn_icd vulkaninfo --summary)"
fi
gpu_name=$(dzn_name "$vk")
rm -f "$vk"
idle_checks
discover

if [ $dry = 1 ]; then
	say "dry-run: nothing is written"
	say "pre-checks passed: dzn sees $gpu_name; run queue idle; no beringia-gpud; no beringia module; /dev/dxg not open"
	[ ! -d /mnt/wslg ] || say "note: WSLg is up; its processes (another distro) are not visible here, so the /dev/dxg check cannot see them"
	say "pci: $pci ($pci_drv)"
	say "vmbus: $vmb, the vGPU channel ($vmbus_drv); not touched: ${vmb_others:-nothing else}"
	if base=$(kp_counts); then
		if why=$(probe_gate $$ /dev/null "$base"); then
			say "probe gate: passes with no bpftrace running: a real run could not trust it"
		else
			say "probe gate, run with no bpftrace attached: $why (the expected answer here; live entries now: $base)"
		fi
	else
		say "probe gate: $kplist is not readable (debugfs) in this dry-run: a real run would refuse (probes not attached)"
	fi
	say "a real run writes into ${out:-$work/evidence/vail-<YYYYmmdd-HHMMSS>}"
	echo "would write $pci > $pci_drv/unbind"
	echo "would write $vmb > $vmbus_drv/unbind"
	echo "would write $pci > $pci_drv/bind"
	echo "would write $vmb > $vmbus_drv/bind"
	exit 0
fi

ts=$(date +%Y%m%d-%H%M%S)
d=${out:-$work/evidence/vail-$ts}
if [ ! -e "$d" ]; then	# the first directory this run creates: given to its parent's owner at exit
	own_top=$d
	while [ ! -e "$(dirname "$own_top")" ]; do own_top=$(dirname "$own_top"); done
fi
mkdir -p "$d" || refuse "cannot create $d"
[ ! -e "$d/probe.log" ] || refuse "$d already holds a capture"
dir=$d
note "vail-capture $ts, kernel $(uname -r)"
note "pre-checks passed: dzn sees $gpu_name; run queue idle; no beringia-gpud; no beringia module; /dev/dxg not open"
note "pci $pci; vmbus $vmb (vGPU channel); not touched: ${vmb_others:-nothing else}"
say "evidence: $dir"

base=$(kp_counts) || refuse "cannot read $kplist (debugfs): probes not attached"
note "kprobes listed before bpftrace (${gate_probes[*]}): $base"
marker="vail-capture: start $ts pid $$"
echo "$marker" > /dev/kmsg || refuse "cannot write /dev/kmsg"
note "marker in /dev/kmsg: $marker"

bpftrace "$bt" > "$dir/probe.log" 2>&1 < /dev/null &
bpid=$!
note "bpftrace $bt: pid $bpid"
if ! why=$(wait_probes "$dir/probe.log" "$base"); then
	say "$why"
	note "$why"
	stop_bpftrace
	refuse "probes not attached"
fi
note "probe gate passed: armed, and listed now: $(kp_counts)"
idle_checks
note "pre-checks passed again"

trap '' INT TERM HUP	# once begun, the four writes run to the end
if write_step 1 "$pci" "$pci_drv/unbind"; then
	sleep 2
	write_step 2 "$vmb" "$vmbus_drv/unbind"
	sleep 2
	write_step 3 "$pci" "$pci_drv/bind"
	sleep 2
	write_step 4 "$vmb" "$vmbus_drv/bind"
else
	note "step 1 failed: nothing was unbound, steps 2-4 skipped"
fi
trap - INT TERM HUP

seen=0
for i in $(seq 20); do
	if grep -q '^vail_probe: ret=' "$dir/probe.log"; then
		seen=1
		break
	fi
	sleep 0.5
done
if [ $seen = 1 ]; then note "a capture line is in probe.log"; else note "no capture line within 10 s of the last write"; fi
stop_bpftrace
n=$(grep -c '^vail_probe: ret=' "$dir/probe.log")
note "capture lines in probe.log: $n"
if [ "$n" -gt 1 ]; then
	note "more than one capture line: all are kept in probe.log, vail_probe.py decodes the last"
	say "$n capture lines in probe.log (all kept; the decoder uses the last)"
fi

echo "vail-capture: end pid $$" > /dev/kmsg
dmesg | awk -v m="$marker" 'index($0, m) { f = 1 } f' > "$dir/dmesg.txt"
[ -s "$dir/dmesg.txt" ] || note "the marker is no longer in dmesg: dmesg.txt is empty"

post_ok=1
if why=$(post_check); then
	note "post-check passed: /dev/dxg, $pci and $vmb bound, dzn enumerates a device"
else
	post_ok=0
	note "post-check FAILED: ${why//$'\n'/; }"
fi

dec=$(python3 -I "$decoder" --log "$dir/probe.log")
rc=$?
echo "$dec"
note "vail_probe.py: ${dec//$'\n'/ } (exit $rc)"

if [ $post_ok = 0 ]; then
	while IFS= read -r l; do say "post-check: $l"; done <<< "$why"
	recovery
	exit 4
fi
exit $rc
