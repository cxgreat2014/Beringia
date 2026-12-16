<!-- SPDX-License-Identifier: GPL-2.0-only -->
# WSL: recovery, restarts and the watchdog

When the WSL VM itself is in trouble. Part of [the debugging guide](../debugging.md).

## Recovering a wedged WSL VM

If WSL stops responding (an XNU or world-switch bug can wedge the guest), restart it from Windows with the one restart
path (next section), forced:

```powershell
& $env:USERPROFILE\xnu-work\beringia.exe wsl restart --force --reason wedged
```

`--force` is `wsl --shutdown --force` (plain `--shutdown` can block forever on a stuck instance). During an armed run the watchdog shuts the VM down for you, after saving the
evidence (below), and runq-service restarts it. Afterwards, read the run directory (the console log first), then boot
again.

Do not try to free a stuck `rmmod` by taking a Linux CPU offline (`/sys/devices/system/cpu/cpuN/online`): with that
CPU's timer dead (a lost timer interrupt, run `20261201-111713`), the offline itself hung and WSL stopped answering
until the watchdog ended the VM.

## Restarting WSL and the console log

The host-side console log (`.wslconfig` `debugConsoleLogFile`, here `%USERPROFILE%\xnu-work\logs\wsl-console.log`) is
one file. WSL opens it at every VM start with `OPEN_ALWAYS` and `FILE_APPEND_DATA`, shared for reading and writing but
not for deletion, and never truncates or rewrites it (microsoft/WSL `src/windows/service/exe/WslCoreVm.cpp`,
`WslCoreVm::Initialize`; on this machine a `DELETE` open of the live log is a sharing violation and a `FILE_WRITE_DATA`
open is not). So it is not started again when the VM starts or crashes: from 2026-11-26 to 2026-12-07 it grew to 2.9 GB
over 120 Linux boots. It can only be renamed while the VM is down, so it is rotated at our own restarts, all of which go
through `beringia.exe wsl restart` (`crates/winhost/src/restart.rs`; `beringia.exe watchdog install` copies the program
to `%USERPROFILE%\xnu-work\beringia.exe`, a Windows disk, so that it runs while WSL is down):

1. `wsl --shutdown` (`--shutdown --force` after 90 s, or when the VM is still up half a minute later, or at once with
   `--force`), then the VM's `vmmemWSL` process gone (exit 1 if it stays);
2. up to 60 s for the watchdog to save and disarm armed runs (it copies their part of the log when their VM goes);
3. the log renamed to `wsl-console-<yyyyMMdd-HHmmss>.log` next to it. Not when it is still in use or a run is still
   armed: then a warning, no rotation, and the restart goes on;
4. `wsl -d Ubuntu-24.04 -- true` (exit 2 if it fails), and a check that WSL made a new `wsl-console.log` and writes to
   it (exit 3 if not);
5. only then, with WSL up and only after a restart that worked, the archive: only the newest rotated log stays on C:,
   older ones go to `--archive-dir` (default `E:\beringia-archive\console-logs`). A copy is written through (`FILE_FLAG_WRITE_THROUGH`, then
   flushed to the disk) and checked by its size and by a SHA-256 read past the Windows cache (`FILE_FLAG_NO_BUFFERING`:
   E: is a USB disk with write caching, and a read-back from the cache would not show that the bytes reached it); only
   then is the C: file deleted. It stays on C:, with a warning, when the archive directory's parent is missing, a copy differs,
   or 600 s pass (`--archive-seconds`); nothing is copied with `--no-archive` or while
   `%USERPROFILE%\xnu-work\console-archive.hold` exists (its first line, the reason, is logged): create that file to
   keep the restarts off E:. `beringia.exe wsl archive-logs` is this step alone.

Its log is `%USERPROFILE%\xnu-work\wsl-restart.log`; exit status 0 (warnings in the log), 1 the VM did not go down, 2 it
did not start, 3 no new console log. runq-service (`r0/runq`) runs it, with
`--no-archive`, for its automatic restart after a wedge and, with `--if-down` (nothing while the VM runs, no shutdown when it
is down), whenever it finds the distribution down and starts it again: after a crash, or after the watchdog's
`wsl --shutdown --force` on a hang. Then it starts the archive apart (`wsl archive-logs`), without waiting for it, so that
WSL never waits on E:. A VM that resets by itself (a panic, `panic=-1`) and is started again at once by some `wsl.exe`,
before runq-service sees it down, is not rotated there: it goes on appending to the same file, and the next rotation
takes those bytes with the rest. Without `wsl2.debugConsoleLogFile` in `.wslconfig` there is no log, and the restart only
shuts WSL down and starts it. `crates/winhost/tests/restart.rs` tests the restart with a stand-in `wsl.exe`, VM and
clock; `crates/cli/tests/windows.rs` runs `beringia.exe` itself with a stand-in `wsl.exe` (`cargo xtask test-windows`).
Until 2026-12-14 this was `scripts/run/wsl-restart.ps1` (Windows PowerShell), with the same steps, files and lines.

A run's copies of the log hold only its own bytes: since `b13d9a9` (2026-12-07) the watchdog copies only the run's
part (see [The watchdog](#the-watchdog)), and `beringia console-check`, run by `beringia experiment` at the end of a
run, writes `console_check=ok` or `console_check=FAIL ...` into `meta.txt` (a watchdog copy over its 64 MB cap, or
another run's begin marker of the same instance before the run's own in `console.log`).

Runs from before `b13d9a9` held whole copies of the log, 2-3 GB each. On 2026-12-07 all 119 such copies of 100 MB or
more were cut down: the 11 in C:'s runs directory (30,036,819,286 bytes freed) and the 108 in `$BERINGIA_ARCHIVE/runs`
(224,977,576,815 bytes freed; 2,615,348,415 bytes kept there). A copy is cut only if it is byte for byte a prefix of the
log (the SHA-256 of the whole file against that of the log's prefix of the same length; all 119 were); it then keeps
only the bytes that no smaller copy has, so that each byte is kept once, in the copy of the first run that had it, and
the kept bytes of all 119 join up from byte 0 to byte 2,815,461,811 of the log. Its first line,
`beringia-dedupe: ...`, says which bytes of the log the file holds (with their SHA-256 and the whole copy's), in which
run's copy the bytes before them are, and where the log went; a copy of the same size as an earlier one keeps only that
line. A line number in such a file is the old one less the lines before its first byte, plus one. Every cut copy is in
`$BERINGIA_ARCHIVE/console-logs/run-console-dedupe-20261207.tsv`. The log itself (rotated by `wsl-restart.ps1` at
17:52 that day; `wsl-restart.log` names the file) still holds all of these bytes.

## The watchdog

`beringiad.exe` (`crates/winhost`; started at logon by the scheduled task `BeringiaWSLWatchdog`, as the user; until
2026-12-14 `scripts/run/wsl-watchdog.ps1`, whose files and log lines it keeps) protects **armed runs** only:

- `beringia boot` arms it by writing `$BERINGIA_WIN_DIR/run/armed` (run id, instance, run directory, distro, expiry, stop
  script; instance 1 writes `run1/armed`) just before it loads the modules (and disarms it again if loading fails); `beringia stop --run` disarms it, but only once both
  modules are really unloaded.
- **expired** (after `BERINGIA_WATCH_MINUTES`): the watchdog runs the run's stop command (`beringia stop --run`) itself (as root, an orderly
  unload) and then disarms. It must: its 10-second probes are what keep an otherwise idle WSL VM running, and once
  they stop WSL shuts the VM down within a minute or so, which would kill a still-running XNU with its disk image
  mounted read-write. `beringia stop --run` finds an expired run's directory through `$BERINGIA_WIN_DIR/run/last`.
- While nothing is armed it never runs `wsl.exe`, so it neither keeps the VM alive nor starts it again after a crash;
  it only reads the console log's length every poll, which is where the next run's part of the log begins.
- While a run is armed it polls every 10 s: it copies the run's part of the host-side console log into the run
  directory (below), checks that
  the WSL VM is alive (the `vmmemWSL` process, with the same id as when the run started) and that the distro answers
  `wsl -e true` within 20 s. It checks the VM rather than `wsl --list --running` on purpose: WSL stops an idle
  distro after a few seconds while the VM, and XNU in its kernel, keep running.
- **vm-exited** (VM process gone or replaced, typically a panic with `panic=-1`): evidence saved, run disarmed.
- **hang** (no answer three polls in a row, about a minute and a half): evidence saved, then
  `wsl --shutdown --force` (this kills all WSL distros), run disarmed.
- It watches every marker (`run/armed`, `run1/armed`) as a run of its own: each is mirrored and expires on its
  own, and its stop command runs with its `BERINGIA_INSTANCE`. A dead or hung VM is an incident of every armed run (each
  run directory gets the evidence), and the VM is shut down once. Tested with `--dry-run --once` on markers in a scratch
  `--state-dir`: an expired instance 1 run disarmed while instance 0's stayed armed, and a simulated hang made an
  incident in both run directories.
- Evidence: `incident-*.txt`, `console-*.log` and `watchdog-*.log` in the run directory. The watchdog's own log is
  `%USERPROFILE%\xnu-work\beringia-watchdog.log` (state changes and incidents only).
- **Console copies.** The console log covers the VM's whole lifetime (2.8 GB on 2026-12-07), and until 2026-12-07
  every armed run got all of it, twice after an incident. A run directory now gets only the run's part: the bytes
  from the log's length at the last poll that read it before the run was first seen, so before `beringia boot` armed it (a
  poll that cannot open the log keeps the length it had). Each run has its own offsets, saved next to its marker
  (`run/watchdog.state`, `run1/watchdog.state`): a restarted watchdog goes on where it was, and a run whose VM changed
  meanwhile is a vm-exited incident. In the run directory:
  - `console.log`: the run's part, appended per poll and never rewritten, up to 64 MB (`--console-cap-mb`), then a
    `beringia-watchdog:` note line with the byte to go on reading from in the host-side log;
  - `console-<time>.log` (an incident): the run's part, its last 64 MB if larger (the panic or stall is at the end);
    for a hang that went on printing past 64 MB, 32 MB from 16 MB before the last poll that got an answer, a note line,
    and the last 32 MB. `incident-*.txt` gives the run's part (`console_log_part`) and the bytes copied
    (`console_log_bytes`);
  - `console-tail.log`: a run past 64 MB that ended in order (`beringia stop --run`, or expired): the last 64 MB that `console.log`
    lacks;
  - `console-before.log`: a run armed before the watchdog started, with no saved offsets: the log's last 64 MB when the
    watchdog took it over (`console.log` begins there, with a note line).

  The log is known by the last 4 KB copied: when they are gone or differ, the log is a new file (`beringia.exe wsl restart`
  rotated it and WSL made a new one at the next start), and the copy goes on from the new log's byte 0 after a note
  line. A copy counts only the bytes that reached the file (a log that shrinks,
  a full disk), so nothing is copied twice. 64 MB: a run's part measured 0.2 to 8.7 MB in 21 of 23 consecutive runs
  from 2026-12-05 to 12-07 (the growth of the log from one run's copy to the next; 58 and 146 MB for the two with the
  most output between them), and the experiment entry's `console-run.log` was 2.1 to 7.3 MB, about 1 MB a minute: 64 MB
  holds such a run's whole part even over the default 60-minute armed period, and for an incident far more than the
  panic, the RCU-stall or soft-lockup backtraces and the lines that led to them. `crates/winhost/tests/watchdog.rs`
  checks all of this on a stand-in log (and, on Windows, the real sharing rules).

```powershell
# install or update: ends a running beringiad.exe, copies beringia.exe and beringiad.exe to %USERPROFILE%\xnu-work,
# registers the logon task and starts it (`status` shows the task and the process, `uninstall` removes both)
.\beringia.exe watchdog install
# try it without consequences (a simulated hang; never shuts WSL down). One beringiad runs at a time: end the task's
# first (schtasks /End /TN BeringiaWSLWatchdog). It has no console: read its log file.
& $env:USERPROFILE\xnu-work\beringiad.exe --dry-run --probe-command 'sleep 60' --probe-timeout 3 --poll-seconds 2
```

`cargo xtask windows` builds both into `$BERINGIA_BUILD/windows`; run `beringia.exe watchdog install` from a Windows
path (copy the two programs out of `\\wsl.localhost\...` first if Windows refuses to start them from there).
