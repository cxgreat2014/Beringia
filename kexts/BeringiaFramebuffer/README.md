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
  `unregisterInterrupt`), on a fixed grid (VBL *n* at *n*/60 s after the first), so the phase holds across disable and
  enable. IOFramebuffer's own handler keeps the VBL time and period in the shared memory WindowServer reads (with
  IOFramebuffer's default VBL throttling it enables the interrupt for one VBL about every five seconds); the display
  pipe's handler is meant to retire its transactions (built, not exercised). It is on by default only with the display
  pipe (`beringia_pci=1`, `beringia_accel` not 0): on the VRAM path it bought nothing measurable, and in two of three
  runs with it Chrome scrolled at half the rate (docs/current-issues.md, Performance). `beringia_vbl=1` turns it on, `0` off, `2` calls the handlers on every tick
  even while disabled. IOGraphics' own `niog=2` (clears `kIOGDbgVBLThrottle`) keeps IOFramebuffer's interrupt
  enabled, so that every VBL updates the shared VBL time and count (not tried yet).
- **Copy-back VRAM, prepared** (`beringia_fbcache=1`, off by default): the "VRAM" is carve-out RAM that Linux maps
  write-back, so `getPixelInformation` may set `kFramebufferSupportsCopybackCache`, and CoreDisplay then maps it with
  `kIOMapCopybackCache` (it tests that flag before its `IOConnectMapMemory(kIOFBVRAMMemory)`); without it, it maps the
  VRAM write-combining, which under Linux's PAT is UC-. It cannot speed anything up yet: XNU's pmap maps every page
  outside its managed RAM uncached whatever the mapping asks for (`pmap_get_cache_attributes`), and the framebuffer is
  outside it. `beringia_fbbench=1` logs the VRAM's bandwidth through copy-back, write-combining and uncached mappings,
  and XNU's own RAM's for comparison, once at start (`BeringiaFramebuffer: bench: ...`, in the run's `trace.txt`):
  about 190 MB/s writes and 50-110 MB/s reads through all three (run `20261201-110216`), against 4.8 GB/s writes on
  XNU's own RAM (its read figure re-reads the 4 MB just written, from the cache, and overstates memory reads).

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
or once a frame's time (1/60 s) has passed since, whether the VBL is enabled or not (`submitTransaction` has copied
its pixels by then): presents are meant to be paced at 60 Hz and never pile up; with `beringia_vbl=0` it completes at
once. The pipe retains its framebuffer and unregisters its VBL handler in `free()`. Built and linked; not exercised
yet, because nothing presents through the pipe until WindowServer runs on Metal (`beringia_accel=1`).

`beringia_accel=0` keeps the PCI device, the AGDC service and the framebuffer but creates no accelerator. CoreDisplay
then takes its VRAM-mapped display path, the one Apple's own `AppleBochVGAFB` uses: it chooses the IOPresentment/pipe
path only for framebuffer class names containing Intel, AMD, NVDA or AppleParavirt
(local notes, `$BERINGIA_WORK/analysis/q1-bochs/notes.md`).
