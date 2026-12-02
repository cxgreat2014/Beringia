# BeringiaFramebuffer

An `IOFramebuffer` for the boot framebuffer the Beringia loader reserves (`beringia_xnu.ko fb=WxH`, default 1280x800,
XRGB8888). It matches the device-tree node `/display` by its `compatible` (`beringia,framebuffer`, probe score 30000,
above IONDRVSupport's `IONDRVFramebuffer`, which takes the node when this kext is absent) and takes the memory from the
node's `reg` range and the geometry from the boot console (`PE_Video`).

What it adds over IONDRVSupport's `IOBootNDRV`, and why:

- **One fully described mode**: 60 Hz, a CVT reduced-blanking detailed timing, and an EDID (vendor `BRN`, product 1,
  the timing as its preferred mode), so CoreDisplay can build a mode list and identify the display.
- **It opens itself at boot** (two seconds after `start`, from a thread call), so the display connection and
  AppleDisplay exist before WindowServer looks: CoreDisplay calls a connection without an `IODisplay` unusable,
  builds no mode list (`Setting mode 0x0`) and composites into a virtual framebuffer.
- **The connect-change interrupt** (`'dci '`), raised once when the display attaches, so WindowServer rebuilds the
  connection if it looked earlier anyway.

- **A 60 Hz vertical blank** (2026-12-01): a timer on the framebuffer's work loop calls every registered `'vbl '`
  handler while its interrupt is enabled (`registerForInterruptType` / `setInterruptState` /
  `unregisterInterrupt`), on a fixed grid (below), so the phase holds across disable and enable. IOFramebuffer's own
  handler keeps the VBL time and period in the shared memory WindowServer reads (with IOFramebuffer's default VBL
  throttling it enables the interrupt for one VBL about every five seconds); the display pipe's handler is meant to
  retire its transactions (built, not exercised). It is on by default only with the display pipe (`beringia_pci=1`,
  `beringia_accel` not 0): on the VRAM path it bought nothing measurable, and in two of three runs with it Chrome
  scrolled at half the rate (docs/current-issues.md, Performance). `beringia_vbl=1` turns it on, `0` off, `2` calls
  the handlers on every tick even while disabled. IOGraphics' own `niog=2` (clears `kIOGDbgVBLThrottle`) keeps
  IOFramebuffer's interrupt enabled, so that every VBL updates the shared VBL time and count (not tried yet). A
  registration that comes while the framebuffer stops is refused, so no timer is left on the work loop of a freed
  framebuffer (the pipe registers again from `displayModeDidChange` during termination).
- **The VBL grid** (2026-12-01, second version): VBL *n* is due at *n* periods after absolute time 0. The period is
  IOFramebuffer's own (`setVBLTiming`: the mode's pixel count over its pixel clock, in whole nanoseconds, 16666666 ns
  here), so the timer and IOFramebuffer cannot drift apart. Until a VBL has come, IOFramebuffer's shared VBL time is 0,
  and its `getTimeOfVBL` puts VBLs on that period's grid from absolute time 0; each throttled VBL then moves the shared
  time to the timer's tick. The first version started its grid at the first arm, at whatever phase the boot left it.
  `beringia_vblphase=US` moves the grid by US microseconds (an experiment knob); `beringia_vblgrid=0` brings back the
  first version's grid. The `BeringiaFramebuffer: WxH ...` line at start names the grid and the period. With the VBL
  on, neither grid halved Chrome's scroll (runs `20261201-234948`, old grid, and `-235701`, grid from 0: 30.5 and 28.1
  updates a second against 30.1-30.7 without the VBL), so the halving seen before did not reproduce and the VBL stays
  off by default on the VRAM path.
- **Copy-back VRAM** (`beringia_fbcache=1`, off by default): the "VRAM" is carve-out RAM that Linux maps write-back,
  so `getPixelInformation` may set `kFramebufferSupportsCopybackCache`, and CoreDisplay then maps it with
  `kIOMapCopybackCache` (it tests that flag before its `IOConnectMapMemory(kIOFBVRAMMemory)`); without it, it maps the
  VRAM write-combining, which under Linux's PAT is UC-. Stock XNU's pmap maps every page outside its managed RAM
  uncached whatever the mapping asks for, and the framebuffer is outside it; hosted XNU patch 0063 gives the
  framebuffer's pages write-back (`beringia_fbwb=0` brings back the stock behaviour), so a copy-back mapping is now
  cached. `beringia_fbbench=1` logs the VRAM's bandwidth through copy-back, write-combining and uncached mappings, and
  XNU's own RAM's for comparison, once at start (`BeringiaFramebuffer: bench: ...`, in the run's `trace.txt`): with
  the patch the copy-back mapping writes 5.6-7.3 GB/s (0.12 GB/s without it) and reads 0.94-1.0 GB/s from cold
  memory (0.09 GB/s), while write-combining and uncached stay at 0.16-0.20 GB/s writes and 0.11 GB/s reads (runs
  `20261201-214939`, `-215635`, against `-131712` with `beringia_fbwb=0`); XNU's own RAM gave 2.0-6.2 GB/s writes
  (its read figure re-reads the 4 MB just written, from the cache, and overstates memory reads). With the flag
  WindowServer's frames land in memory within one of fbperf's looks, but macOS made no more of them (drag 20.5 and
  scroll 30.1 a second, run `20261201-234209`, against 18.4-21.1 and 28-33 without): its compositing is CPU-bound,
  so the flag stays off by default. With it, read the framebuffer without flushing (`fbperf --no-flush`, the viewer's
  `--no-flush`): flushing the whole screen 240 times a second evicts the lines WindowServer works on and tripled
  Chrome's Page Down latency (run `-215635`).

No cursor, gamma or CLUT hardware: the cursor is IOFramebuffer's software cursor, gamma and CLUT calls succeed and are
ignored. The first calls of each entry point are logged (`BeringiaFramebuffer: ...`).

State (2026-11-28): CoreDisplay sets mode 1 (`Mode has dimensions 1280x800`) and WindowServer orders windows front, but
nothing but the cursor reaches the screen yet ([../../docs/current-issues.md](../../docs/current-issues.md)).

```sh
kexts/BeringiaFramebuffer/build.sh      # $BERINGIA_BUILD/kexts/BeringiaFramebuffer/BeringiaFramebuffer.kext
```

Like the other Beringia kexts it defines a `kmod_info` (`KMOD_EXPLICIT_DECL`): OpenCore's kext linker (`tools/kc`)
refuses a kext without one (`InternalPrelinkKext` returns `EFI_UNSUPPORTED`, reported as `FAIL ... (8000000000000002)`).

## The virtual PCI device (experiment: `beringia_pci=1`)

GPUWrangler lists a display GPU only with an `IOPCIDevice` ancestor, and IOPresentment's device map needs a PCI
display-class device: a bare `IOFramebuffer` on the device-tree node is a "no GPU" (`(NG) ... pci 0 ... accel 0`) and
never receives pixels. `BeringiaPCI.cpp` therefore publishes a virtual `IOPCIDevice` (106b:eeee, class 0x030000, config
space synthesized by `configRead*`, properties published in `start`) under the node, and starts a second
`BeringiaFramebuffer` under it whose VRAM comes from `PE_Video`.

It is not on by default (`beringia_pci=1` in `BERINGIA_BOOT_ARGS` enables it). Getting a synthetic device through
IOPCIFamily took four experiments, each one visible in the log:

| Run | Result |
|---|---|
| `20261128-062114` | `IOPCIDevice::attach()` faults without an `IOPCIBridge` provider |
| `20261128-062407` | with `IOService::attach()`, `AppleGPUWrangler` faults reading the device's bridge pointer |
| `20261128-064951` | a `BeringiaPCIBridge` (`IOPCIBridge`, ten overrides) fixes that; 106b:eeee was replaced by 106b:0be1 because AppleParavirtGPU matches the former and its `getResources()` faults |
| `20261128-065558` | the configurator path then faults in `IOPCIBridge::matchKeys` |
| `20261128-065909` | **gate passed**: with `getResources()` overridden and the bridge's matching/probing neutralized, GPUWrangler lists the GPU as PCI: `gpu 0xf9ce flags 0x10 (IG) vid.did=106b.0be1 ... pci 0x100000126 ... fb0:-1 0x100000127 /BeringiaFramebuffer` — a real GPU id, not the 0x8000 no-PCI fallback |

What a synthetic device cannot do is let IOPCIFamily configure or match drivers through it (it walks resource state only
a host bridge sets up), so `BeringiaPCIBridge` refuses to match or probe and `BeringiaPCIDevice::getResources()` is a
no-op. Nothing needs that yet: the device is created directly, and drivers for it will be created the same way.

## The AGDC service (BeringiaGPUControl)

GPUWrangler stores an AGDC service in the GPU record (`agdc`), and IOPresentment opens that service's user client
(type 2) and asks kAGDCVendorInfo (selector 1) and kAGDCGPUCapability (selector 0x980) before it can build the device
map that CoreDisplay's DisplayPipe needs. The KDK ships no headers for `AppleGraphicsDeviceControl`, so
`AppleGraphicsDeviceControl.h` is a source-level reconstruction from the KDK binary (vtable order, the one pure
virtual, the attribute protocol and the two struct layouts, with static asserts). `BeringiaGPUControl` answers the two
vendor selectors: platform 106b:0be1 with iface 2, and one framebuffer - the service objects, not registry IDs, which
is what the base class converts for the user client (run 20261128-121204 faulted on IDs).

Run `20261128-121723`: `agdc 0x100000127 /BeringiaGPUControl` in the GPU record, and **IOPresentment no longer logs
`Unable to acquire map`** - the map exists. The display is still offline: the next step is the IOAccelerator and its
display pipe (`accel 0` in the record).

## The accelerator (BeringiaAccelerator; `beringia_pci=1`, switch off with `beringia_accel=0`)

`BeringiaAccelerator.cpp` is a display-only `IOGraphicsAccelerator2` with a display machine and one display pipe
(`IOGraphicsAccelerator2.h` and `BeringiaIOAF2Aux.h` are reconstructions from the KDK binary). With it, CoreDisplay
builds a real display on the pipe (gate 13, run `20261128-141144`; kernel clean, pipe active) and then WindowServer
asserts `Failed to create MetalDevice`: a display with a pipe needs a Metal device for the accelerator, and there is no
Metal driver yet. The plan (v5, phase P1B) is a CPU Metal plugin named by this service, as xnulinux does. Pipe
transactions so far carry no plane-0 surface, so `submitTransaction()` has not presented a frame yet. The history
and the corrections to earlier claims: [docs/audit/2026-11-28-p1-accelerator-audit.md](../../docs/audit/2026-11-28-p1-accelerator-audit.md).

The pipe's VBL (2026-12-01): `BeringiaDisplayPipe::displayModeDidChange` registers the base's exported handler
`IOAccelDisplayPipe::signalVBLInterrupt` with the framebuffer, as the base's own `displayModeDidChange` (IOAF2
0x4a8b4) does before the part that cannot work here (`init_framebuffer_resource`), and leaves it disabled until a
transaction arms it. The base completes the live transaction only when `isTransactionComplete` says so, and its own
answer ("older than the live one") is never true for the live one itself, so a pipe used to keep its first
transaction live forever and block the fifth `transaction_queue` in `wait_for_queue_slot_gated`.
`BeringiaDisplayPipe::isTransactionComplete` now completes the live transaction at the first VBL after it went live,
or once a frame's time (1/60 s) has passed since (`submitTransaction` has copied its pixels by then): presents are
meant to be paced at 60 Hz and never pile up; with `beringia_vbl=0` it completes at once. "Not yet" only works if
something asks again, and the pipe's VBL, which makes the base ask, may be disabled while a path waits for the live
transaction (nothing shows that the base's own timeout timer asks). So when a transaction goes live the pipe asks the
framebuffer for one VBL whatever its enable state (`beringia_framebuffer_hold_vbl`); that tick counts the VBL and
signals the base, which asks again and completes it. The pipe retains its framebuffer, unregisters its VBL handler in
`free()` and releases the framebuffer after the base's `free()`. Built and linked; not exercised yet, because nothing
presents through the pipe until WindowServer runs on Metal (`beringia_accel=1`).

`beringia_accel=0` keeps the PCI device, the AGDC service and the framebuffer but creates no accelerator. CoreDisplay
then takes its VRAM-mapped display path, the one Apple's own `AppleBochVGAFB` uses: it chooses the IOPresentment/pipe
path only for framebuffer class names containing Intel, AMD, NVDA or AppleParavirt
(local notes, `$BERINGIA_WORK/analysis/q1-bochs/notes.md`).

## The Metal device and the remote device's user client (BeringiaMetalAccelerator; `beringia_metal=1` or `2`)

`BeringiaMetalAccelerator.cpp` is the registry entry that names the CPU Metal plugin ([gpu/cpu-metal](../../gpu/cpu-metal/README.md)).
For ADR 0008's stage 1 it also names a user client, `AGXDeviceUserClient` (`BeringiaGPUUserClient.cpp`): Apple GPUs'
class name, which sandbox profiles admit (xnulinux's finding with its XnuDrm kext). The interface the client library
uses is `BeringiaGPUUserClient.h` (MIT, so that the GPL client library includes it too):

- `IOServiceOpen` with type `'BGRN'` (any other type gets no client), then OPEN (selector 0, in: the ring's data size,
  0 for 1 MiB; out: id, data size, ring size, flags). OPEN allocates the ring (wired, physically contiguous,
  `4096 + 2 * data_size`; smaller rings, down to 64 KiB, if contiguous memory is short), fills its header and
  registers it with `BERINGIA_CALL_GPU_OPEN`. The request sits in a kernel-only page, so a process never names a
  physical address. `IOConnectMapMemory64` type 0 maps the ring into the process.
- KICK (selector 1) makes `BERINGIA_CALL_GPU_KICK`; WAIT (selector 2) sets the bit of what it waits for in
  `guest_sleeping` (`gpu/remote/ring.h`: data or room; counted per bit, so one thread waking does not clear it under
  another), looks again after a full barrier and sleeps until the watched counter moves, the ring stops being OPEN, a
  timeout or a signal. The header is `ring.h`'s too (`bgr_init_header`). Sleepers are
  woken by device event bit 0 (`BERINGIA_DEVICE_GPU`, ABI 5), registered at start through
  `callPlatformFunction("beringia_device_event_register")`: the handler runs in interrupt context and only wakes. On
  a kernel without device events WAIT sleeps at most 1 ms at a time.
- Closing the connection, or the process dying (`clientDied`), makes `BERINGIA_CALL_GPU_CLOSE`, which never blocks. A
  reaper frees the pages only once the host has stored CLOSED in the ring's state word (on the device event, and
  every 100 ms while a ring waits). The word is in the kernel-only page of the open request (`state_pa`): the ring's
  header is the process's to write, and a process that writes CLOSED there only gets a log line ("its header says
  CLOSED and its host does not: the pages stay"). A ring whose host never says CLOSED is never freed.
- No IOKit per-client lock around the methods (`kIOUserClientDefaultLockingKey` false): a WAIT asleep does not hold
  `IOServiceClose`. The methods and the close order themselves (the client's lock, the ring's references).
- Against a loader without calls 39-41, `GPU_OPEN` answers `-ENOSYS` and OPEN `kIOReturnUnsupported` (one log line);
  with no daemon on the host, `-ENODEV` and `kIOReturnNotAttached`. The client library then gives the process the CPU
  device.
- At most 64 rings (128 MiB wired at the default size).
- Before its first ring the kext asks the host once whether it has the calls (a `GPU_KICK` of no ring: `-ENOSYS` or
  not), so that against an older loader no process wires and frees a ring for nothing.
- The accelerator's `BeringiaDeviceEvents` property counts the device events of bit 0 it has taken (updated from a
  thread call), for tests.

Built and linked into the KC (`kcinject: OK`, every import bound); the run that checks it is in
[gpu/dxg/README.md](../../gpu/dxg/README.md#stage-1-the-ring-from-the-macos-side).
