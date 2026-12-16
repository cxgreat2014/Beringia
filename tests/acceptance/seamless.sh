#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# The borderless windows' acceptance (docs/superpowers/plans/2026-12-13-borderless-windows.md, Task 8): one boot of
# the customer's entry, `beringia desktop`, in the borderless mode (BERINGIA_DISPLAY_MODE=borderless; its image patch
# puts beringia-displays-agent, its Accessibility and one Space across the displays into every desktop image), then,
# driven over the console channel and the window's poke (crates/windows/examples/poke.rs):
#   agent      the agent runs in the user's session with Accessibility (its log: "AX trusted true")
#   display2   display 2 is made and the window says where macOS placed it
#   piece      redwindow (--animate 60), moved to display 2 by the agent, is a window of its own in Windows, of its size
#   rate       its frames reach that window at 57 fps or more over 60 s (a 60 fps source, 5 % short)
#   cpu        WindowServer's CPU with the animation on display 2 is at most 10 points above it on display 1
#   rate1      (INFO) the desktop window's frame rate with the animation on display 1, the agent running (the
#              window's figures: "display 1: N frames")
#   back       moved back to display 1, the window of its own goes
#   carry      a left drag (poke down, moves, up) on TextEdit's title bar out of the desktop window carries it to
#              display 2: a window of its own in Windows
#   drop       the same drag let go inside the desktop window brings it back to display 1
#   carry-finder  the drag, quick (no pause between the moves), on a Finder window: carried too (run 20261215-023247:
#              Finder's own frame lagged WindowServer's, the agent did not find its AX window)
#   shutdown   macOS shut down from inside (shutdown -h now, as the Apple menu's Shut Down) ends the desktop run
# SEAMLESS_MODE=windows boots the windows-only mode instead (option A: display 1 main and out of sight, display 2
# beside it; the desktop window hidden): agent, display2, piece and rate as above, and
#   desktop-hidden  the desktop window is not visible
#   carry-new  TextEdit, opened (on display 1), becomes a window of its own on display 2 without a drag
#   apps       Calculator and Finder too
#   menubar    display 1's menu bar is a window of its own (a topmost tool window)
#   menu-open  the Apple menu, clicked through the agent, is a window of its own; clicked again, it goes
#   shutdown   as above; then
#   windows-gone  no window of beringia-windows is left
# Each prints PASS, FAIL or SKIP; summary.txt in the evidence directory ($BERINGIA_WORK/acceptance/seamless-<time>).
# A runq job (root): r0/runq.sh submit --name seamless --slot whole -- tests/acceptance/seamless.sh
# The desktop mode's own checks are the display acceptance test's (tests/acceptance/display-acceptance.sh); the
# windows-only mode's menu bar is checked shown (display.menubar hidden is not).
set -uo pipefail
repo=$(cd "$(dirname "$0")/../.." && pwd) || exit 1
cd "$repo" || exit 1
. scripts/lib/env.sh
B=$BERINGIA_CLI
mode=${SEAMLESS_MODE:-borderless}
case $mode in borderless|windows) ;; *) echo "SEAMLESS_MODE: borderless or windows" >&2; exit 2;; esac
ev=$BERINGIA_WORK/acceptance/seamless-$mode-$(date +%Y%m%d-%H%M%S)
mkdir -p "$ev" || exit 1
owner=$(stat -c %U "$repo")
say() { printf '%s %s\n' "$(date +%H:%M:%S)" "$*" | tee -a "$ev/run.log"; }
result() { printf '%s %s %s\n' "$1" "$2" "${3:-}" | tee -a "$ev/summary.txt"; }
grep -q '^beringia_' /proc/modules && { say "a run is loaded"; exit 1; }
red=$BERINGIA_BUILD/tools/macos/redwindow
poke=$BERINGIA_WIN_DIR/poke$BERINGIA_SFX.exe
[ -x "$red" ] || { say "no $red (cargo xtask artifacts build --gate display-acceptance)"; exit 1; }
cp "$BERINGIA_BUILD/windows/poke.exe" "$poke" || { say "cannot copy poke to $poke"; exit 1; }
say "evidence=$ev mode=$mode"

# ---- the desktop, borderless -------------------------------------------------------------------
desk_pid=
collected=
logs_from_macos() {
  [ -z "$collected" ] || return 0
  collected=1
  guest -s 10 'cat /var/tmp/org.beringia.displays.log' >"$ev/agent.log" 2>&1
  guest -s 10 'grep -v ": session [0-9]*: pid" /var/tmp/org.beringia.chand.log' >"$ev/chand.log" 2>&1
}
# alive: the desktop's process is there and not a zombie (kill -0 says yes to one)
alive() { [ -n "$(ps -o stat= -p "$1" 2>/dev/null | grep -v Z)" ]; }
finish() {
  set +e
  if [ -n "${logs:-}" ]; then
    logs_from_macos
  fi
  if [ -n "$desk_pid" ] && kill -0 "$desk_pid" 2>/dev/null; then
    "$B" desktop --stop >"$ev/stop.log" 2>&1
    for _ in $(seq 120); do kill -0 "$desk_pid" 2>/dev/null || break; sleep 1; done
    kill -0 "$desk_pid" 2>/dev/null && { kill -TERM "$desk_pid"; wait "$desk_pid"; }
  fi
  [ -z "${logs:-}" ] || cp "$logs"/windows-desktop.log "$logs"/gpud-desktop.log "$ev"/ 2>/dev/null
  chown -R "$owner" "$ev" 2>/dev/null
  say "done"
}
trap finish EXIT
BERINGIA_DISPLAY_MODE=$mode BERINGIA_DISPLAY_MENUBAR=shown "$B" desktop >"$ev/desktop.log" 2>&1 &
desk_pid=$!
t0=$(date +%s)
until grep -q 'macOS is up' "$ev/desktop.log"; do
  kill -0 "$desk_pid" 2>/dev/null || { say "the desktop ended: $(tail -5 "$ev/desktop.log")"; exit 1; }
  [ $(( $(date +%s) - t0 )) -lt 900 ] || { say "no desktop in 15 minutes"; exit 1; }
  sleep 3
done
logs=$(sed -n 's/.*logs in \([^ ]*\).*/\1/p' "$ev/desktop.log" | head -1)
wlog=$logs/windows-desktop.log
say "macOS is up after $(( $(date +%s) - t0 )) s; logs $logs"
sleep 20 # the login's apps settle; the window links to the agent

# a command in macOS over the console channel (as the tree's owner, whose the channel is); stdin passed when -i
guest() {
  local secs=30 user=root stdin=-n
  while [ $# -gt 1 ]; do case $1 in -s) secs=$2; shift 2;; -u) user=$2; shift 2;; -i) stdin=; shift;; *) break;; esac; done
  timeout $(( secs + 30 )) runuser -u "$owner" -- env HOME="$(getent passwd "$owner" | cut -d: -f6)" \
    "$B" exec --wait "$secs" -u "$user" $stdin -- /bin/sh -c "$1"
}
ctl() { guest -u beringia "(printf '$1\n'; sleep 3) | /usr/local/libexec/beringia/beringia-displays-agent --ctl"; }
# the windows of layer 0 as "NUMBER OWNER X,Y WxH" in global points (CGWindowList through JXA: no permission needed)
guest -i 'cat > /var/tmp/seamless-list.js' <<'JS'
ObjC.import('CoreGraphics');
ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo(17, 0))).filter(w => w.kCGWindowLayer == 0).map(w =>
  w.kCGWindowNumber + ' ' + w.kCGWindowOwnerName + ' ' + w.kCGWindowBounds.X + ',' + w.kCGWindowBounds.Y + ' ' +
  w.kCGWindowBounds.Width + 'x' + w.kCGWindowBounds.Height).join('\n');
JS
list() { guest 'launchctl asuser 501 osascript -l JavaScript /var/tmp/seamless-list.js'; }
poke() { (cd "$BERINGIA_WIN_DIR" && "$poke" --instance "${BERINGIA_INSTANCE:-0}" "$@") >>"$ev/poke.log" 2>&1; }
# the window's latest list of display 2's windows, and whether it holds window $1
d2_list() { grep -a 'display 2 windows (' "$wlog" | tail -1; }
d2_has() { d2_list | grep -q -E "[(:;] ?$1 "; }
wait_for() { local n=$1; shift; for _ in $(seq "$n"); do "$@" && return 0; sleep 1; done; return 1; }
# display 1's menus as the window last heard them ("WID LAYER X,Y WxH; ...")
d1_menus() { grep -a 'display 1 menus (' "$wlog" | tail -1; }
d1_has_layer() { d1_menus | grep -q -E "[(:;] ?[0-9]+ $1 "; }
d1_has_menu() { d1_menus | grep -q -E "[(:;] ?[0-9]+ (1[0-9][0-9]|[2-9][0-9][0-9]) "; }
# beringia-windows' top-level windows on the Windows screen: "CLASS VISIBLE EXSTYLE X,Y WxH" (EnumWindows)
winlist() {
  powershell.exe -NoProfile -Command '
Add-Type @"
using System; using System.Text; using System.Runtime.InteropServices;
public static class W {
  public delegate bool P(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(P p, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern int GetWindowLong(IntPtr h, int i);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  public struct R { public int l, t, r, b; }
}
"@
$ids = @(Get-Process | Where-Object { $_.ProcessName -like "beringia-windows*" } | ForEach-Object { $_.Id })
$out = New-Object System.Collections.Generic.List[string]
[void][W]::EnumWindows({ param($h, $l)
  $p = 0; [void][W]::GetWindowThreadProcessId($h, [ref]$p)
  if ($ids -contains $p) {
    $c = New-Object Text.StringBuilder 64; [void][W]::GetClassName($h, $c, 64)
    $r = New-Object W+R; [void][W]::GetWindowRect($h, [ref]$r)
    $out.Add(("{0} {1} {2:x} {3},{4} {5}x{6}" -f $c, [int][W]::IsWindowVisible($h), [W]::GetWindowLong($h, -20), $r.l, $r.t, ($r.r - $r.l), ($r.b - $r.t)))
  }
  $true }, [IntPtr]::Zero)
$out' 2>/dev/null | tr -d '\r'
}

# ---- agent, display2 -----------------------------------------------------------------------------
# the agent's trace on (each message with its time, in agent.log); the window links again by itself
guest 'touch /var/tmp/beringia-displays.trace; launchctl kickstart -k gui/501/org.beringia.displays' >/dev/null
sleep 8
guest 'launchctl print gui/501/org.beringia.displays | grep -E "^\tstate|^\tpid"; cat /var/tmp/org.beringia.displays.log' >"$ev/agent.txt" 2>&1
if grep -q 'state = running' "$ev/agent.txt" && grep -q 'AX trusted true' "$ev/agent.txt"; then result agent PASS
else result agent FAIL "$(tail -2 "$ev/agent.txt" | tr '\n' ' ')"; fi
placed=$(grep -a 'display 2 is ' "$wlog" | tail -1)
set -- $(sed -n 's/.*display 2 is \([0-9]*\)x\([0-9]*\) at \(-\?[0-9]*\),\(-\?[0-9]*\).*/\1 \2 \3 \4/p' <<<"$placed")
# display 1 is main at (0, 0) in both modes, display 2 beside it
d1x=0
if [ $# = 4 ] && ! grep -q "not the layout's" <<<"$placed" && [ "$3" -gt 0 ]; then
  d2x=$3 d2y=$4
  result display2 PASS "${1}x$2 at $3,$4"
else result display2 FAIL "${placed:-the window never said}"; d2x=; fi

# ---- piece, rate, cpu, back ------------------------------------------------------------------------
if [ -n "$d2x" ]; then
  guest -i 'cat > /usr/local/libexec/beringia/redwindow && chmod 755 /usr/local/libexec/beringia/redwindow' <"$red"
  guest 'launchctl asuser 501 sudo -u beringia /usr/local/libexec/beringia/redwindow --level 0 --seconds 600 --animate 60 > /var/tmp/rw.log 2>&1 & sleep 5; cat /var/tmp/rw.log' >"$ev/redwindow.txt" 2>&1
  rw=$(grep -o 'window [0-9]*' "$ev/redwindow.txt" | head -1 | cut -d' ' -f2)
  cpu() { guest -s 40 'p=$(pgrep -x WindowServer); top -l 4 -s 5 -pid $p -stats pid,cpu | grep "^$p" | tail -3' | awk '{s += $2; n++} END {if (n) printf "%.1f", s / n}'; }
  from1=$(grep -a -c 'display 2: ' "$wlog")
  on1=$(cpu)
  rate1=$(grep -a 'display 2: ' "$wlog" | tail -n +$((from1 + 1)) |
    sed -n 's/.* frames in \([0-9.]*\) s .*display 1: \([0-9]*\) frames.*/\2 \1/p' |
    awk '{f += $1; t += $2} END {if (t) printf "%.1f", f / t}')
  if [ "$mode" = borderless ]; then
    result rate1 INFO "${rate1:-none} fps (the desktop window, redwindow animating on display 1)"
  fi
  ctl "move $rw $((d2x + 200)) $((d2y + 150))" >/dev/null
  if [ -n "$rw" ] && wait_for 10 d2_has "$rw" && d2_list | grep -q "$rw \"redwindow\" 200,150 640x400"; then result piece PASS "$(d2_list)"
  else result piece FAIL "window ${rw:-?}: $(d2_list)"; fi
  sleep 5
  from=$(grep -a -c 'display 2: ' "$wlog")
  sleep 62
  rate=$(grep -a 'display 2: ' "$wlog" | tail -n +$((from + 1)) | sed -n 's/.* \([0-9]*\) frames in \([0-9.]*\) s.*/\1 \2/p' |
    awk '{f += $1; t += $2} END {if (t) printf "%.1f", f / t}')
  awk -v r="${rate:-0}" 'BEGIN {exit !(r >= 57)}' && result rate PASS "$rate fps" || result rate FAIL "${rate:-none} fps"
  on2=$(cpu)
  if [ "$mode" = borderless ]; then
    awk -v a="${on1:-x}" -v b="${on2:-x}" 'BEGIN {exit !(a != "x" && b != "x" && b <= a + 10)}' &&
      result cpu PASS "WindowServer ${on2}% on display 2, ${on1}% on display 1" ||
      result cpu FAIL "WindowServer ${on2:-?}% on display 2, ${on1:-?}% on display 1"
    ctl "move $rw $((d1x + 200)) 150" >/dev/null
    if wait_for 10 sh -c "! grep -a 'display 2 windows (' '$wlog' | tail -1 | grep -q -E '[(:;] ?$rw '"; then result back PASS
    else result back FAIL "$(d2_list)"; fi
  else
    result cpu INFO "WindowServer ${on2:-?}% with the animation on display 2 (display 1's figure is not to be had: a window there is carried at once)"
  fi
  guest "pkill -f /usr/local/libexec/beringia/redwindow" >/dev/null
else
  for c in piece rate cpu back; do result $c SKIP "no display 2"; done
fi

# ---- the windows-only mode ------------------------------------------------------------------------------
if [ "$mode" = windows ]; then
  winlist >"$ev/winlist-up.txt"
  if grep -q '^BeringiaDesktop 0 ' "$ev/winlist-up.txt" && ! grep -q '^BeringiaDesktop 1 ' "$ev/winlist-up.txt"; then
    result desktop-hidden PASS
  else result desktop-hidden FAIL "$(grep BeringiaDesktop "$ev/winlist-up.txt" | tr '\n' ';')"; fi
  # carry-new: a window that opens on display 1 is carried to display 2 by the agent, no drag
  guest 'echo seamless > /Users/Shared/seamless.txt && chmod 666 /Users/Shared/seamless.txt && launchctl asuser 501 /usr/bin/open -a TextEdit /Users/Shared/seamless.txt; sleep 6' >/dev/null
  te=$(list | awk '$2 == "TextEdit" {print $1; exit}')
  if [ -n "$d2x" ] && [ -n "$te" ] && wait_for 10 d2_has "$te"; then result carry-new PASS "$(d2_list)"
  else result carry-new FAIL "TextEdit ${te:-not open}; $(list | tr '\n' ';'); $(d2_list)"; fi
  # apps: Calculator and Finder too
  guest 'launchctl asuser 501 /usr/bin/open -a Calculator; launchctl asuser 501 /usr/bin/open /Applications; sleep 6' >/dev/null
  list >"$ev/apps.txt"
  ca=$(awk '$2 == "Calculator" {print $1; exit}' "$ev/apps.txt"); fi_=$(awk '$2 == "Finder" {print $1; exit}' "$ev/apps.txt")
  if [ -n "$ca" ] && [ -n "$fi_" ] && wait_for 10 d2_has "$ca" && wait_for 10 d2_has "$fi_"; then result apps PASS "$(d2_list)"
  else result apps FAIL "Calculator ${ca:-?} Finder ${fi_:-?}; $(d2_list)"; fi
  # menubar: display 1's menu bar (layer 24) reported and shown as a topmost tool window
  winlist >"$ev/winlist-apps.txt"
  # WS_EX_TOOLWINDOW (0x80) | WS_EX_TOPMOST (0x8)
  tools=0
  while read -r cls vis ex _; do
    [ "$cls" = BeringiaSurface ] && [ "$vis" = 1 ] && (( (16#$ex & 0x88) == 0x88 )) && tools=$((tools + 1))
  done <"$ev/winlist-apps.txt"
  if wait_for 10 d1_has_layer 24 && [ "$tools" -ge 1 ]; then result menubar PASS "$(d1_menus); $tools tool windows"
  else result menubar FAIL "$(d1_menus); $tools tool windows"; fi
  # menu-open: the Apple menu (display 1's top left) clicked through the agent opens; clicked again, it goes
  ctl 'pointer 18 11 0\npointer 18 11 1\npointer 18 11 0' >/dev/null
  if wait_for 10 d1_has_menu; then
    winlist >"$ev/winlist-menu.txt"
    open_=$(d1_menus)
    ctl 'pointer 18 11 1\npointer 18 11 0' >/dev/null
    if wait_for 10 sh -c "! grep -a 'display 1 menus (' '$wlog' | tail -1 | grep -q -E '[(:;] ?[0-9]+ (1[0-9][0-9]|[2-9][0-9][0-9]) '"; then
      result menu-open PASS "$open_"
    else result menu-open FAIL "the menu stayed: $(d1_menus)"; fi
  else result menu-open FAIL "no menu: $(d1_menus)"; fi
  for c in carry drop carry-finder; do result $c SKIP "no desktop window in the windows-only mode"; done
fi

if [ "$mode" = borderless ]; then

# ---- carry, drop ------------------------------------------------------------------------------------
# TextEdit at a known place of display 1; a drag on its title bar (poke: points of macOS's display, beyond it outside
# the desktop window's picture)
guest 'echo seamless > /Users/Shared/seamless.txt && chmod 666 /Users/Shared/seamless.txt && launchctl asuser 501 /usr/bin/open -a TextEdit /Users/Shared/seamless.txt; sleep 6' >/dev/null
te=$(list | awk '$2 == "TextEdit" {print $1; exit}')
if [ -n "$d2x" ] && [ -n "$te" ]; then
  ctl "move $te 300 200" >/dev/null; sleep 2
  list >"$ev/carry-before.txt"
  poke move 520 212; poke down 520 212
  for x in 700 900 1100 1270 1300 1350 1400; do poke move $x 230; sleep 0.2; done
  sleep 3
  list >"$ev/carry-out.txt"
  ox=$(awk -v w="$te" '$1 == w {split($3, p, ","); print int(p[1]); exit}' "$ev/carry-out.txt")
  # carried: wholly on display 2 (a window straddling the edge is listed too, and is not carried)
  if [ -n "$ox" ] && [ "$ox" -ge "$d2x" ] && d2_has "$te"; then result carry PASS "TextEdit at x $ox; $(d2_list)"
  else result carry FAIL "TextEdit x ${ox:-?}; $(d2_list)"; fi
  for x in 1300 1100 900; do poke move $x 300; sleep 0.2; done
  poke up 900 300; sleep 3
  list >"$ev/carry-back.txt"
  tx=$(awk -v w="$te" '$1 == w {split($3, p, ","); print int(p[1]); exit}' "$ev/carry-back.txt")
  if ! d2_has "$te" && [ -n "$tx" ] && [ "$tx" -lt 1280 ]; then result drop PASS "TextEdit at x $tx on display 1"
  else result drop FAIL "TextEdit x ${tx:-?}; $(d2_list)"; fi
else
  result carry SKIP "no display 2 or no TextEdit window"; result drop SKIP "no display 2 or no TextEdit window"
fi

# ---- carry-finder ------------------------------------------------------------------------------------
# a Finder window at a known place; the drag on its title bar's row (right of the buttons, over the sidebar), its
# moves with no pause between them
guest 'launchctl asuser 501 /usr/bin/open /Applications; sleep 5' >/dev/null
fw=$(list | awk '$2 == "Finder" {print $1; exit}')
if [ -n "$d2x" ] && [ -n "$fw" ]; then
  ctl "move $fw 300 200" >/dev/null; sleep 2
  list >"$ev/finder-before.txt"
  poke move 450 218; poke down 450 218
  for x in 600 800 1000 1200 1270 1300 1400 1500; do poke move $x 240; done
  sleep 3
  list >"$ev/finder-out.txt"
  poke up 1500 240; sleep 2
  fx=$(awk -v w="$fw" '$1 == w {split($3, p, ","); print int(p[1]); exit}' "$ev/finder-out.txt")
  if [ -n "$fx" ] && [ "$fx" -ge "$d2x" ] && d2_has "$fw"; then result carry-finder PASS "Finder at x $fx; $(d2_list)"
  else result carry-finder FAIL "Finder x ${fx:-?}; $(d2_list)"; fi
else
  result carry-finder SKIP "no display 2 or no Finder window"
fi
fi

# ---- shutdown ----------------------------------------------------------------------------------------
logs_from_macos
guest -s 10 'shutdown -h now' >/dev/null 2>&1
for _ in $(seq 180); do alive "$desk_pid" || break; sleep 1; done
if ! alive "$desk_pid" && grep -q 'macOS shut down' "$ev/desktop.log"; then
  wait "$desk_pid"; desk_pid=
  result shutdown PASS "$(grep -a 'macOS shut down\|XNU had halted\|stopped' "$ev/desktop.log" | tr '\n' ' ')"
else
  result shutdown FAIL "$(alive "$desk_pid" && echo 'the desktop is still running: ')$(tail -3 "$ev/desktop.log" | tr '\n' ' ')"
fi
if [ "$mode" = windows ]; then
  sleep 5
  winlist >"$ev/winlist-down.txt"
  if ! grep -q ' 1 ' "$ev/winlist-down.txt"; then result windows-gone PASS
  else result windows-gone FAIL "$(tr '\n' ';' <"$ev/winlist-down.txt")"; fi
fi

grep -q ' FAIL' "$ev/summary.txt" && { say "FAIL"; exit 1; }
say "PASS"
