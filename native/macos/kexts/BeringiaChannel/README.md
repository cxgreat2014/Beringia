<!-- SPDX-License-Identifier: APSL-2.0 -->
# BeringiaChannel

macOS's end of the console channel ([ADR 0008](../../../../docs/adr/0008-remote-metal-device.md), "Stage 1 interface"):
the character device `/dev/beringia-chan` (root, 0600, one opener at a time), whose bytes go to and come from Linux's
`/dev/beringia-chan` (`native/linux/host/chan.c`) through `BERINGIA_CALL_CHAN_WRITE` / `_CHAN_READ` (42/43,
`native/include/beringia/abi.h`). Its user is `beringia-chand` (`tools/beringia/`), which runs `beringia exec` and
`beringia console` sessions.

- A kernel thread polls the host like BeringiaNet, every 1 ms for a second after traffic and every 10 ms otherwise,
  and only while the device is open. It moves bytes between the host calls, a page at a time through two physically
  contiguous pages, and two 64 KiB rings. `read`, `write` and `select` serve the rings; a write also sends at once.
- `select` works; `poll` and kqueue may not (poll goes through kqueue, which a kext's device does not join by
  itself), so the daemon uses `select`. The `struct selinfo` the kernel needs is private: the kext mirrors its
  xnu-12377.1.9 x86_64 layout, which is fixed because Beringia builds that kernel.
- Opening and closing the device reset the stream (both rings emptied, `CHAN_WRITE(0, 0)` to the host). When the host
  reports that Linux's end restarted (`-ECONNRESET` from a host call), the rings are emptied and the daemon's next
  `read` or `write` fails with `ECONNRESET`, once.
- Host-call errors are Linux errno values (`BERINGIA_EAGAIN`, `BERINGIA_ECONNRESET` in abi.h), not macOS's.
- With a loader that lacks call 42 (`-ENOSYS` at the probe in `start`), the device is not made.
- Device event bit 1 (gpu-xnu's event patch, ABI 5) is to wake the thread (`wakeup(&fPollWake)` from its handler),
  after which the idle poll can be slower. Not done yet.

    native/macos/kexts/BeringiaChannel/build.sh   # $BERINGIA_BUILD/kexts/BeringiaChannel/BeringiaChannel.kext
    scripts/kc/build-full.sh         # the full-system KC with it

Validation: `tools/kc/kpibind.py --strict` finds every import exported by its KPI libraries (316 imports). Run
`20261202-002732`: the kext made `/dev/beringia-chan` (major 30), `beringia-chand` used it with `select`, and
`beringia exec` and `console` worked through it (32 MiB of output at 67 MB/s; tools/beringia/README.md, "Tested").
