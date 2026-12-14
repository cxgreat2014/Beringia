<!-- SPDX-License-Identifier: GPL-2.0-only -->
# tools/beringia: a shell and commands in macOS without the network

`beringia exec` runs a command in the hosted macOS and `beringia console` opens a login shell there, over the
console channel: a byte stream between Linux's `/dev/beringia-chan` (`native/linux/host/chan.c`) and macOS's `/dev/beringia-chan`
(`native/macos/kexts/BeringiaChannel`), carried by host calls 42 and 43 ([ADR 0008](../../docs/adr/0008-remote-metal-device.md),
"Stage 1 interface"). It works while macOS's network is down or not configured. It is Beringia's counterpart of
Darling's `darling shell` and xnulinux's `/dev/xnu-chan0`.

| File | What |
|---|---|
| `beringia` | The Linux command (Python 3) for the commands not yet in Rust; `exec`, `console`, `ping` and `mux` are the Rust `beringia`'s (`crates/cli/src/chan`) |
| `chand.c` | `beringia-chand`, macOS's end: holds macOS's `/dev/beringia-chan` and runs the sessions; also builds on Linux for the tests |
| [`native/include/beringia/chan.h`](../../native/include/beringia/chan.h) | The protocol's numbers, for `chand.c`; the Rust side has them from `crates/abi` |
| `build.sh` | Builds `beringia-chand` for the image (`$BERINGIA_BUILD/tools/beringia/beringia-chand`), or with `--linux` for this machine |
| `phases.py` | Watches a boot and says each phase when it is reached (`scripts/run/desktop.sh` runs it; [docs/usage.md](../../docs/usage.md#running-the-desktop)) |
| `runner.py` | `beringia start`, `stop` and `status`: the desktop entry with its phases as events |
| `config.py`, `doctor.py`, `kcrc.py`, `setup.py`, `report.py` | The launcher's other commands: the configuration file, the checks of the machine (with the kernel's symbol versions), the preparation steps, the diagnostic archive ([docs/config.md](../../docs/config.md)) |

`tools/disk/chan-daemon.py` installs the daemon in an image as the LaunchDaemon `org.beringia.chand` (an interactive
job: with launchd's default limits for a daemon, a command waited tens of seconds for its turn in the minute after a
login, run `20261212-042052`). `scripts/run/desktop.sh` does that for its run's snapshot, and
`scripts/run/chrome-demo.sh` whenever the daemon is built. `scripts/run/boot.sh` gives Linux's device to the tree's
owner and makes that user's directory for the multiplexer's socket in the instance's state directory, for sessions
without `XDG_RUNTIME_DIR`. Usage: [docs/usage.md](../../docs/usage.md#a-shell-and-commands-without-the-network).

## The shape, and why

- **Host and kernels carry bytes; user space does the rest.** `native/linux/host/chan.c` and the kext move a byte stream and
  nothing else: two bounded rings each, no parsing, no per-session state in kernel code. Sessions, users, ptys and flow
  control are in two user-space programs, where a bug costs a process and not the VM, and which the loopback test runs
  on Linux without macOS (`tests/chan/`).
- **A kext with a character device, not a user client.** The daemon uses plain `open`, `read`, `write` and `select`,
  the same calls as on Linux, so the one `chand.c` runs in macOS and in the tests. The kext polls the host like
  BeringiaNet; device event bit 1 will wake its thread when gpu-xnu's event patch lands.
- **Resets mark the start of a new stream exactly.** Either end restarts on its own (the daemon is restarted by
  launchd, a Linux client exits). Both kernels report a restart of the other end as one `ECONNRESET` from read or
  write, after emptying both directions and refusing writes until it has been reported (abi.h, `native/linux/host/chan.c`). So
  every byte after a reset belongs to the new stream, and the framing needs no resynchronisation: a frame with a bad
  header means a bug, and the side that sees one reopens its end, which resets both.
- **One holder of the device, a multiplexer for many commands.** The device has one opener at a time. `beringia`
  starts `beringia mux` on demand, which holds the device, serves every `beringia` process of the same user, and exits
  after 30 s without clients. So a console and any number of `exec`s run at once.
- **The multiplexer's socket is the user's own.** What goes through it is argv, the environment given, stdin (a
  password typed into `console`) and output written to a raw terminal, so nobody else may stand in for either end:
  - It is a file socket in a directory only that user can enter: `$XDG_RUNTIME_DIR/beringia/` (systemd's
    `/run/user/UID`), else `/run/beringiaN/mux-UID/` in the instance's state directory, one per instance and channel
    (`muxN-HASH.sock`, with a lock that keeps one multiplexer each). The directory must be the user's, mode 0700,
    under a parent that only its owner (the user or root) can change; otherwise `beringia` refuses it.
  - The client asks who answered (`SO_PEERCRED`) before it sends a byte, and refuses any uid but its own; the
    multiplexer refuses clients of any uid but its own.
  - So root and the device's owner each have their own multiplexer, and only one of them can hold the device at a
    time (the other is told who holds it).
  - It used to be an abstract socket with a fixed name, which any local user could bind while no multiplexer ran, and
    which other WSL distributions and host-network containers share (batch 7 review).
- **Per instance** ([ADR 0009](../../docs/adr/0009-two-instances.md)): `native/linux/host/chan.c` is in both host modules, so
  instance 1's device is `/dev/beringia-chan1`; `beringia -i 1` (or `BERINGIA_INSTANCE=1`) uses it and its own
  multiplexer. `boot.sh` gives the device to the tree's owner; the loader hangs it up when it unloads.
- **Flow control per session.** Every session has a window each way, as an SSH channel has: the sender never has more
  than the window in flight, and the receiver grants more as its consumer takes the bytes. A session whose reader
  stalls (a `| less` left open) holds up only itself; the multiplexer's buffers stay bounded by the windows.
- **Commands run as given.** `exec` passes argv as it is, without a shell (as `docker exec` does, unlike `ssh`), so
  nothing needs quoting twice; `beringia exec sh -c '...'` for a pipeline. The environment is the user's basics
  (`HOME`, `USER`, `LOGNAME`, `SHELL`, `PATH`, `TMPDIR`, `LANG`, and `TERM` on a pty) plus `-e NAME=VALUE`; Linux's own
  environment is not passed, as its paths and locales mean nothing in macOS.

## The protocol

Frames back to back on the stream, little-endian: a 12-byte header, then the payload (at most 65536 bytes).

| Offset | Size | Field |
|---|---|---|
| 0 | 2 | magic `0x4342` ("BC") |
| 2 | 1 | type |
| 3 | 1 | flags (DATA, EOF: the stream: 0 stdin, 1 stdout, 2 stderr) |
| 4 | 4 | session (0 for HELLO; chosen by the client, unique among its open sessions) |
| 8 | 4 | payload length |

| Type | From | Payload |
|---|---|---|
| 1 HELLO | both | u32 version (1), u32 flags (bit 0: answer me), text. Sent first on every new stream with bit 0; the receiver drops every session of the earlier stream and answers with bit 0 clear |
| 2 OPEN | client | fields, each u8 tag, u32 length, bytes: 1 argument (repeated; none: the login shell), 2 `NAME=VALUE` (repeated), 3 user (empty: the daemon's default), 4 working directory (default: home), 5 pty: u16 rows, u16 cols, then `TERM`, 6 u32 the client's output window (default 256 KiB) |
| 3 OPENED | daemon | u32 pid, u32 the daemon's stdin window |
| 4 DATA | both | bytes of the stream in flags, counted against the receiver's window |
| 5 EOF | both | none: the stream in flags ended (stdin: the command's stdin is closed; on a pty, VEOF is sent) |
| 6 WINDOW | both | u32: the sender may send that many more DATA bytes |
| 7 SIGNAL | client | a signal name (`INT`, `TERM`, `HUP`, ...: Linux's and macOS's numbers differ), sent to the session's process group (on a pty, its foreground job) |
| 8 RESIZE | client | u16 rows, u16 cols of the pty |
| 9 EXIT | daemon | u8 how (0 exited, 1 killed by a signal, 2 did not start), 3 pad, i32 status, signal number or suggested exit status (127: not found, 126: not runnable, 1: other), then the signal's name or the error. Ends the session |
| 10 CLOSE | client | none: the client gives up; the processes get SIGHUP (and SIGCONT), then SIGKILL after 2 s. Nothing follows |

A session ends with EXIT once its process has been reaped and its output has reached end of file, or has been idle
for a second with the client's window open (so `sleep 100 &` does not hold `exec` open, and output that waits for the
window is never cut short). A client that disconnects from the multiplexer has its sessions closed.

The multiplexer speaks the same frames to its clients and maps their session ids onto its own; it greets each client
with the daemon's HELLO once macOS's end has answered, and fails its sessions (EXIT, how 2, status 255) when the
stream is reset.

## Tested

Without macOS, 2026-12-01: `tests/chan/loopback.py` (since 2026-12-14 `crates/cli/tests/chan.rs`) over a Unix socket passed its 18 checks (exec, stdin, exit
statuses, signals, cwd and environment, a pty, 5 MiB through `cat`, 32 MiB of output, sessions independent of a stalled
one, a console on a pty, the daemon and the multiplexer restarted). `tests/chan/run.sh` (run queue job
`20261201-220550-console-chan-541725`) passed the same checks and `exec -u nobody` through `native/linux/host/chan.c` in a test
module, whose stand-in for the kext polls every jiffy: 16 MB/s each way, with no warning in Linux's log.

In macOS, run `20261202-002732` (the desktop configuration, `chrome-demo.sh`; job
`20261201-234915-console-phase3-608616`): BeringiaChannel made macOS's `/dev/beringia-chan`, launchd started
`beringia-chand` at boot, and `beringia ping` answered in 4 ms (`Darwin 25.0.0`). `exec uname -a` and `exec sw_vers`
(macOS 26.0, 25A353), two lines through `tr`, `exit 42` with stderr kept apart, 127 for a missing command, `id -un`
giving `beringia` by default and `root` with `-u root`, and a console on a pty (`ls /` listed Applications, System,
Users; `exit` ended it with status 0) all worked. 32 MiB of output came at 67 MB/s; 8 MiB into `shasum` took 0.32 s.
The device was the tree owner's (`boot.sh`). At the stop, the loader's hangup made the multiplexer exit, the host
module unloaded, and the daemon logged its own stop at launchd's shutdown.

## Exit statuses of `beringia`

The command's exit status; 128 + N when a signal killed it (Linux's number for the signal's name); 127 or 126 when it
could not start; 255 when the channel failed (no answer within `--wait`, a reset, the multiplexer gone); 141 when this
side's stdout closed (the command is then closed too).
