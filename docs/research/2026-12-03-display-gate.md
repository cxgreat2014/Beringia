<!-- SPDX-License-Identifier: GPL-2.0-only -->
# T13 display gate: what changed on 2026-12-03 and what is next

Short record of the evening's experiments on ADR 0008 stage 3 (`presents`), with the runs that show each step.

## Steps that now pass

- **type-0 user client open**: `BeringiaAccelerator::newUserClient` serves type 0 with the plain `Beringia2DUserClient`
  when `beringia_present=1`, instead of falling through to IOAF2's `newSurface()` (NULL) and `0xe00002c7`. Runs
  `20261203-231227`, `-232340`, `-233403`: `WindowServer open type 0 -> 0, a Beringia2DUserClient` (four opens).
- **selector 7 (IOAccelSurface set_id_mode)**: answered success (restored after the `-232340` control). With it,
  CoreDisplay proceeds to create a display device; without it, WindowServer closes the type-0 client and stays on the
  virtual display (control run `20261203-232340`: WindowServer alive, no presents).
- **Metal device for the accelerator**: CoreDisplay's `CreateDisplayForCGXDisplayDevice` requires
  `MTLCopyDeviceForRegistryID(accelerator)`; the XnuCpuMetal plugin failed `xm2v_device_open` with
  `OutOfMemory(Host)` because WindowServer's sandbox denies dynamic code generation (llvmpipe cannot JIT). The trial's
  image patch now runs `tools/disk/sandbox-allow-jit.py com.apple.WindowServer`; run `20261203-233403` has **zero**
  `OutOfMemory(Host)` lines, 19 rings opened, WindowServer alive, 0 crash reports.
- **Host and daemon display ring** (ADR 0008 stage 3 draft): `beringia_gpu_open` accepts
  `BERINGIA_GPU_OPEN_DISPLAY` and the OPEN record carries it; `beringia-gpud` serves a display-flagged ring itself,
  parses `BGR_DISPLAY_PRESENT` and answers `BGR_DISPLAY_PRESENTED` (`UNKNOWN`, `host_ns 0` until a GPU-image lookup
  exists). Both compiled (`host/beringia_host.ko`, `gpu/remote/scripts/build.sh`).

## Still open

`transaction_begin` never happens: `copyCapabilities` is the pipe's only step, counters stay 0, `presents 0`
(`20261203-233403`). The display is still marked offline (`AddCGXDisplayDeviceToDeviceList`,
`setup_virtual_framebuffers`) — the same messages appear with and without a pipe, so they are not by themselves the
gate.

Two candidate causes, one tried, one deferred:

1. **Pipe discovery**: the display pipe is an `IOService` whose registry ID is **0** and whose provider is **(none)**;
   CoreDisplay's `FindDisplayPipeForService` is the lookup that later logs "Unable to find display pipe for IOFB
   service". `beringia_pipereg=1` v1 attached the pipe to the display machine inside `found_framebuffer()` and called
   `registerService()`.
   - **v1 panicked** (run `20261203-235722`): page fault in `IOService::attach`, from
     `BeringiaDisplayMachine::found_framebuffer + 0x273`, while `IOAccelDisplayMachine::start()` was still walking the
     provider's children. The last log line is `pipe 0 … provider (none)`; neither the "registered" nor the "attach
     failed" line printed, so the fault is inside `attach()` itself. Attaching a child to the machine in the middle of
     the machine's own start is not safe.
   - **v2 also panicked** (run `20261204-000002`): the attach moved to
     `BeringiaAccelerator::startDisplayMachine()` after `machine->start(provider)` returned, and the same kernel
     address faulted again (`0xffffff8020b7a67b`, page fault, after "display pipe 0 inactive until CoreDisplay
     connects it"). Timing is not the variable: the pipe object that `IOAccelDisplayPipe::init` builds is not
     attachable afterwards, so `beringia_pipereg` is disabled (the boot arg now only logs). "Provider none" and
     registry ID 0 are how the base hands the pipe out; the type-4 open proves CoreDisplay reaches it without a
     registry identity, and the shutdown `FindDisplayPipeForService` line is likely normal teardown.
2. **Connect nub recreation**: `+reconnect` (`beringia_fbreconnect=1`) re-creates the IODisplayConnect nubs after the
   userspace mode set — already tried once in run `20261203-165423` with no effect; re-run as control `20261203-234700`
   after the type-0/selector-7/JIT changes: **also no effect** (`presents=0 submit=0 validate=0 perform=0`).

## Next boot

Pipereg is closed (both shapes panic). The next measurement is what CoreDisplay does after `copyCapabilities`: the
type-4 client's method stream (a logging subclass like `Beringia2DUserClient`) and the presentment device array
(`IOPresentment`), plus the display-online decision (`CGXMappedDisplayStart` never appears).

### Correction: the display was online; the remaining gate is the present scheduling

The full-flow dumps (`r0/scratchpad/ghidra-dump`, script-driven) resolve the online question the other way: in run
`20261204-020529` `IOFBConnect+0x9c` was 5 (bit0 = 1). The `Setting offline display ... AddCGXDisplayDeviceToDeviceList`
breadcrumb is emitted **before** `UpdateCGXDisplayDevice` writes `ROInfo+0x128`; it reads a zero-initialized slot.
The post-update offline branch (`0x7ff805087e3d`) never fires, and the pass-2 `ext sel 4` before the first selector 0
proves `[rec+0x9c] & 1` was 1. `CGXOnlineEnabledHardwareDisplayDevices()` therefore counts the device and
`CGXSetDisplaySet(0)` selects the hardware set.

What still fails: no per-frame transactions reach the pipe (3 at boot, then none, `presents 0`).

- `_CoreDisplay_Display_PresentDisplaySurface` requires `display->cgxDevice->+0x14c == 1` (set by
  `FindDisplayPipeForService(fbRegID)` in `CreateDisplayForCGXDisplayDevice`) and a global bit
  (`DAT_7ff843a1587c & 8`). Boot transactions prove the pipe path can work.
- `WS::Updater::UpdateDisplays` has one direct caller, `_CGXUpdateDisplay`, which builds its display vector from
  its arguments (`[param_2, param_1)`); the scheduler (`update_display_callback`,
  `WSSchedulerRunDeferredUpdate`, `transitionTimerCallback`) supplies it. No per-frame transactions means either
  the display is not in the scheduler's display vector, or WindowServer composites elsewhere.
- Evidence for the "elsewhere" path: our `getApertureRange` is called at boot (4 times), and CoreDisplay's
  `Framebuffer` construction maps the framebuffer (`IOConnectMapMemory` 0x6e/0x64). WindowServer can composite
  into that VRAM mapping (`_CompositeDestinationCreateCommon`) instead of presenting a pooled
  `DisplaySurface` through the DisplayPipe — exactly the shape of "3 setup transactions, then nothing while the
  screen still updates through `/dev/beringia-fb`".

Next: confirm the compositor destination selection in `full/SkyLightUpdate/` (`CDDisplay::render_update`,
`UpdateDisplays`) and compare with `AppleParavirtFramebuffer`'s aperture/scanout behavior, then decide whether the
driver must stop offering the direct VRAM compositing path so WindowServer presents through the pipe. This is
offline pseudocode analysis first; only then a boot.

### Experiment: deny the VRAM aperture (run `20261204-025633`, `+noap`)

`beringia_noaperture=1` makes `getApertureRange` return NULL. Result: WindowServer still opened the framebuffer and
`denying aperture 0 to WindowServer` fired, but the desktop never came up — the captured framebuffer shows the boot
progress screen (dark, progress bar), `submit=0` (not even the three setup transactions), and the run fails. So the
VRAM mapping is not an optional shortcut: WindowServer needs it to draw at all with the current framebuffer design.

Consequence: the remaining presents gate is architectural, not a flag. Making WindowServer present through the
DisplayPipe requires the compositor destination to be an IOSurface presented via `Display::Present` (what
`CDDisplay::render_update`'s `_WSCompositeDestinationCreateWithIOSurface` / Metal-texture branches do) while the
boot/console still has a drawable framebuffer. That is a design change to the framebuffer/accelerator split, not a
boot arg.

### `useIOP` + `displaySurfaceUsesIOSurface` + the vendor class name (decoded from the pseudocode)

`CGXMappedDisplayStart` initializes `DAT_7ff843a1586d` from `GetBoolCFPreference("useIOP", 0)` — the CFString at
`0x7ff84051e258` decodes to `useIOP`, and the default byte `DAT_7ff843a16160` is `0`. `UseIOPresentment()` combines
`useIOP` with `useIOP_onNVIDIA/AMD/APV/IG` and the capability mask `_DAT_7ff843a1abc4`; with the default zeros it
returns false. `GetCurrentSurface`/`GetNextSurface`/`IsReady` use the IOSurface-backed DisplaySurfacePool only when
`UseIOPresentment()` is true (and `displaySurfaceUsesIOSurface`, which is `GetBoolCFPreference("displaySurfaceUsesIOSurface", 0)` — CFString
0x7ff84051e398 — so it defaults to 0, not 1). With either preference at its default the pool is never used, the
DisplaySurface's `__IOSurface*` stays null, and the type-4 plane words are zero. `Display::GetNextSurface`
(0x7ff804fee4de) creates the pool lazily (`new DisplaySurfacePool(display, ...)` at `display+8`) only under the
same condition; `GetCurrentSurface` additionally needs `display+8 != 0`.

`tools/disk/core-display-prefs.py` now writes `useIOP`, the four per-GPU switches and `displaySurfaceUsesIOSurface`
into the image's system preferences (same mechanism as `useGPUWrangler`, no binary patching). Verification boot
`20261204-030725`: expected observable is nonzero plane words in the selector-8 structure and a growing `presents`
counter; if the capability mask still disables it, read `_DAT_7ff843a1abc4`'s writer next.

**The mask writer (read before the boot):** `_GetGPUVendorForFramebufferService` (0x7ff80509120c) classifies a
framebuffer by its **runtime class name**, not a property: `IOObjectCopyClass(service)` (stub 0x7ff8050a5838),
then `CFStringFind(classString, key, 1)` (stub 0x7ff8050a530a -> CFStringFind 0x7ff802bb4d28; option 1 is
`kCFCompareCaseInsensitive`, i.e. a case-insensitive substring search) over the CFStrings 0x7ff8405273d8 `Intel`
-> 2, 0x7ff8405233b8 `AMD` -> 4, 0x7ff8405273f8 `AppleParavirt` -> 0x10, 0x7ff84051f8b8 `NVDA` -> 8; any other
vendor returns code 1. The block invoke (0x7ff805091400) ORs the codes of all `IOFramebuffer` services into
`_DAT_7ff843a1abc4` and then clears bit 0 (0x7ff805091470/0x7ff80509147e) — for an unknown vendor the mask is
**0**. `UseIOPresentment()` disables itself when the mask is 0 (`(uVar2 & mask) != mask`), so
`useIOP=1` alone cannot work: the *class name* must contain `AppleParavirt`. The earlier `AppleParavirt` property
(boot `20261204-031246`) was therefore ineffective, as that run showed; the class is now named
`BeringiaAppleParavirtFramebuffer` with a `BeringiaFramebuffer` typedef so all out-of-line definitions are
unchanged. With mask 0x10 and `uVar2 = 0x1E` the `UseIOPresentment` check passes; the observable stays "plane ids
nonzero / presents grows".

### Type-4 probe result (run `20261204-001429`, `+t4probe`)

- client #1 selector 0 `set_pipe_index` -> 0, out0 0x1, pipe bound;
- client #2 selector 0 -> 0, out0 0x1, pipe `0xffffff…` bound and still held at the 10 s sample (pipe+0xe8 =
  client #2); selector 3 `request_notify` -> 0;
- client #3 (open ~2.4 s later, most likely `InitializeDisplayPipes`/`CGXMappedDisplayStart`) selector 0 ->
  **0xe00002c5**, pipe none, index 0xffffffff: the pipe was still owned;
- clients #4/#5 open but send no selector.
- `begin … submit` and presents stay 0.

So the type-4 ABI and pipe binding are complete; the open question is whether the failed third create is what keeps
the display from starting. `beringia_t4steal=1` (probe-only, `+t4steal`) clears a stale pipe+0xe8 owner before
selector 0; the first attempt (`20261204-001647`) did not fire because the pipe pointer was only recorded in the 10 s
sample, and is being re-run as `20261204-002849` with the pointer recorded at each selector log.

### Steal result (run `20261204-002937`, `+t4steal`): transactions start, planes are empty

- client #3's `set_pipe_index` now returns **0** (the probe cleared client #2's `pipe+0xe8` first); the pipe is
  claimed again.
- The pipe's 10 s line changes from all-zero to
  `begin 2 end 2 validate 2 perform 0 submit 2, last txn 0x2, presents 0`; the step log has
  `transaction_begin #1/#2`, `transaction_end`, `validateTransaction`, `submitTransaction`.
- `submitTransaction` finds **no plane 0 surface**: `transaction without plane 0 surface (p0: 0/0 0/0, p1: 0/0)`, so
  `countPresent` is never reached and presents stay 0.
- Conclusion: the third type-4 create (most likely `InitializeDisplayPipes`/`CGXMappedDisplayStart`) is the gate that
  kept the pipe from receiving transactions; once it binds, WindowServer submits transactions. The next gate is the
  plane surface binding — the transaction carries zero surface/resource ids. The next boot (`+t4steal` with the probe's
  selector-8 structure dump, run `20261204-003116`) logs the 0x118-byte `transaction_end` words around
  `0x20 + plane*0x40` to see whether userspace sends ids that IOAF2 fails to resolve, or zeros.

### Plane dump (run `20261204-003159`, `+t4steal` + selector-8 dump)

- `transaction_end #2 structure 280 bytes, words 0..31: 00000000 … 00000002 (at word 4) … 00000000` — every plane
  word at `0x20 + plane*0x40` is **zero**; userspace submits transactions with no plane surface at all (only word 4,
  offset 0x10, is 2).
- So IOAF2 is not failing to resolve ids; WindowServer never sets one. The compositor has no display surface bound,
  consistent with the display still being on the offline/virtual path. The next question is the display-online
  decision (`AddCGXDisplayDeviceToDeviceList` / `CGXMappedDisplayStart`), not the transaction ABI.
- Negative result on the capabilities dictionary: AppleParavirtGPU's `Info.plist` personality carries exactly
  `IOAccelDisplayPipeCapabilities = {DisplayPipeSupported: true, TransactionsSupported: true}` — the same two
  booleans `BeringiaAccelerator::publishCapabilities` publishes, with no device entries. "capabilities with no
  devices" is therefore normal for Apple's paravirt GPU and not our gate.

### Next hypothesis: the display machine was never attached, so power callbacks never arrive

AppleParavirtGPU's symbol table shows `AppleParavirtDisplayMachine` overriding `framebuffer_did_power_on`,
`framebuffer_will_power_off`, plus `AppleParavirtDisplayPipe` overriding `performTransaction`,
`enableTransactionInterrupt`, `signalTransactionComplete`. Our machine does not override the power callbacks at all
and was never attached to the accelerator (`newDisplayMachine()` creates it; nothing calls `attach`), so it has no
IORegistry entry (`fPropertyTable == NULL`, the pipereg panic) and no power-management parent — the callbacks cannot
reach it. Run `20261204-003449` (`+t4steal`) attaches the machine to the accelerator in `startDisplayMachine()`
before the walk and logs both power callbacks, to test whether the panel ever powers on.

**Attach panicked** (run `20261204-004237`): `BeringiaAccelerator::startDisplayMachine + 0x29` faulted in
`IOService::attach` — the machine the base returns is not attachable either, exactly like the pipe. The attach is now
gated (`beringia_machattach`, default off) so no boot can trip it. The power callbacks stay instrumented; whether the
base ever invokes them is visible without the attach. Ghidra decompilation of AppleParavirtGPU shows its
`framebuffer_did_power_on`/`will_power_off` are one-instruction thunks into base vtable slots, i.e. Apple adds no
logic there; the behavior, if any, is IOAF2's.

### The online decision, from CoreDisplay (Ghidra/objdump, workstream gpu-phase2)

The offline/virtual choice is a single byte, `CGXMappedDisplay.online` (+0x21). Its producers read
`gConnectRefDict[connect] + 0x9c` bit 0, which `IOFBUpdateConnectState` computes as
`(IODisplayForFramebuffer(conn->service) != 0)` — an IODisplay-conforming service must be in the IOService subtree of
the IOFramebuffer service *at that moment*. `IOFBCreateSharedCursor` runs the update only when `IOFBDependentIndex`
reads 0 at `IOFramebufferServerOpen`; `IOFBDependentID` groups the connection chain it walks. 'cena', AGDC attributes,
AppleParavirtFramebuffer identity and the type-4 pipe are **not** inputs to this decision (this corrects the older
"online byte latch" note). The chat-companion probes now log, at every `open()` and at the first
`getCurrentDisplayMode`/`getInformationForDisplayMode`, the caller process and whether an IODisplay descends from the
framebuffer right now (`BeringiaFramebuffer::probe …`).

### Capabilities dictionary (run `20261204-004420`)

`capabilities.patch` publishes a real `PipelineDictionaryVersion`/`EndPointDictionary`/`DeviceArray`/`PlaneArray`
payload (constructed from the IOPresentment parser, not copied from an Apple producer). In that boot CoreDisplay no
longer logs "capabilities with no devices" or "device with no planes", so `LoadCapabilities` now succeeds — but the
transactions still carry zero plane surfaces and presents stay 0, so the dictionary was not the surface gate.

### Online probe (run `20261204-005449`) and the early-open anomaly

The probe at WindowServer's open shows `IODisplay present, IOFBDependentID 0x100000131, IOFBDependentIndex 0`, and the
trial still logs `Setting offline display … in AddCGXDisplayDeviceToDeviceList` / `CGXConstructVirtualFramebuffer`, with
`presents=0`. So the IODisplay-timing hypothesis (H1) is dead: the display object exists at the instant CoreDisplay
opens the framebuffer. What remains is the connect-dictionary/service match (H2/H3), which the `useGPUWrangler=false`
boot (`BERINGIA_TRIAL_GPUWRANGLER=0`, run `20261204-005920`) tests by making CGXMappedDisplayStart use the
IOFramebuffer producer.

In this same boot, the old `opened at boot` and `display AppleDisplay attached` lines are **absent**, and the new
`probe open enters` line never fired for the kernel task — the new `open()` override may have changed or blocked the
early-open path. The next build logs the early-open scheduling, its entry, and splits the open probe into
enter/result, so the early open's fate is visible in the nowrangler boot.

### The first open locks the online byte (Ghidra, CoreDisplay 25A353)

`IOFBCreateSharedCursor` looks up the per-service `IOFBConnect` in `gConnectRefDict` and does nothing unless
`connect+0x1de == 0`; on the way through it writes the `0x101` sentinel at that same field
(`CoreDisplay/7ff804fcb333__IOFBCreateSharedCursor.c:128,446`). `IOFramebufferServerOpen` reuses an existing
connect for the service, so **the first open of the framebuffer computes the online byte once and sets the
sentinel**; every later open (WindowServer's) reuses the connect and skips the update.

Our `earlyOpen` does exactly that first open 2 s after start — at which point the probe shows `IODisplay absent`
(AppleDisplay attaches only after that open). The byte is therefore computed as 0 and can never be recomputed;
WindowServer's later open sees `IODisplay present` but only reuses the poisoned connect. This explains why the
producer switch (`useGPUWrangler=false`, run `20261204-010553`), the reconnect control and every notification
experiment left the display offline, and why only the early-open runs were ever offline.

Experiment `20261204-012206` (`+connects`): `beringia_earlyopen=0 beringia_connects=1` creates the
IODisplayConnect nubs from a thread call without opening the framebuffer
(`BeringiaFramebuffer::earlyConnect`), so AppleDisplay can attach before WindowServer's first open and that open
computes online = 1. The boot logs `early connect enters` / `early makeDisplayConnects -> N`, the per-open probe,
and then the CGX breadcrumbs (online vs offline) and the pipe counters.

**Result: still offline** (run `20261204-012231`): no early open, `makeDisplayConnects -> 1`, `IODisplay present`
at WindowServer's open entry *and* at the first mode queries, but the CGX breadcrumbs still mark the display offline,
planes stay 0 and presents 0. The ordered trace shows the two `display AppleDisplay attached` events **after** the
open begins (lines 6797/6812 vs the open's 6785), while the presence probe already reported an IODisplay at 6786 —
so the attach bookkeeping and the actual registry state disagree, or the display seen by the update is a different
object. The remaining unknown is the exact service CoreDisplay's connection resolves at `IOFBCreateSharedCursor`;
a `beringia_fbprobe` IOFramebufferUserClient selector-0 interposer (workflow `fb-uc-probe`) is being built to log
that service, the IODisplay presence at the call, and the caller.

### fbprobe analysis: the decision is in pass 0, selector 0 is downstream

From the IOGraphicsFamily/CoreDisplay dumps (`probe-fb/ANALYSIS.md`):

- `IOFBCreateSharedCursor` runs `IOFramebufferServerOpen(connect)`, then, only if `connect+0x1de == 0` and
  `connect+0x30` (`IOFBDependentIndex`) is 0, enters **pass 0**: writes the `0x0101` latch and calls
  `IOFBUpdateConnectState(connect)` — the only call site. Pass 2 (selectors 2/3/4/5: current mode, mode info, set
  mode) runs **only when `connect+0x9c & 1` was set**, i.e. when UpdateConnectState found the display. The
  selector-0 `extCreateSharedCursor` call comes last and touches only cursor memory.
- Therefore selector 0 is downstream of the decision and cannot change it, but the presence/absence of pass-2
  external methods on the first fb user client is a kernel-observable proxy for "online was 1".
- `connect->service` = `IOConnectGetService(connect)` = `client+0xd8`, the exact IOFramebuffer instance the client
  was opened on (the type-0 client's `start` casts it). `IODisplayForFramebuffer` is
  `IOObjectConformsTo(service,"IODisplay")` else a **recursive** `IORegistryEntryCreateIterator(service,"IOService")`
  scan. `IOFramebuffer::open` never destroys nubs; on the first open it calls `displaysOnline(true)` →
  `makeDisplayConnects` once (no existence check), which is why the `+connects` boot has **two** nubs and two attach
  lines (earlyConnect's, then the first open's). A second open early-returns and does nothing.

Consequence: with `beringia_earlyopen=0 beringia_connects=1`, WindowServer's open is the first `IOFramebuffer::open`;
it creates the second nub inside `open`, AppleDisplay attaches asynchronously, and `CreateSharedCursor`'s pass 0 may
still run before that attach completes. The fbprobe boot (`+fbprobe`, run `20261204-014431`) logs the first client's
selector sequence (pass 2 vs straight to selector 0), the service regID, and whether an IODisplay is under it, which
distinguishes H2 (record/key mismatch) from timing/H3.

**fbprobe observations** (run `20261204-015510`, `+connects+fbprobe`, first fixed probe): the first type-0 client is
interposed; its provider resolves to `svc 0x100000132 (BeringiaFramebuffer)`, `depID 0x100000132`, `depIdx 0`, and
`displays 2` are present at selector 0, with `before 14` external methods ahead of it (selectors 18, 2, 6, 7, 5, 1,
2, 1, 18, 19, 4; the 2/5/4 ones are the pass-2 candidates). `open enter` sees `displays 1`, two attaches land during
the open, `open exit` sees `displays 2`. Because `IOFramebufferOpen` itself also issues mode/attribute calls, the
presence of selector 2/5/4 before selector 0 is not yet proof that `+0x9c bit0` was 1 at pass 0; the control boot
`20261204-015618` (`+fbprobe`, default early open, display absent at the first open) provides the contrasting stream
to attribute the calls.

**Control comparison** (run `20261204-020529`): the first-client streams are essentially identical (same
18/2/6/7/5/1/2/1/18/19/8/4 sequence, `before 14`), with `displays 1` vs `displays 2` at selector 0, and both runs end
offline with presents 0. So the selector-order proxy cannot attribute the decision, and the online failure is not
caused by our open style: with an IODisplay demonstrably present, CoreDisplay still evaluates 0. The value lives in
WindowServer's heap, so the next experiment is an image-level diagnostic: `tools/disk/core-display-online-patch.py`
(env `BERINGIA_COREDISPLAY_ONLINE_PATCH=1`) rewrites two instructions in the image's dyld cache so
`UpdateCGXDisplayDevice` always sets `ROInfo+0x128 = 1` (AND→OR, JNZ→JMP), testing whether online is the remaining
gate before presents. It is a per-run image patch for diagnosis only, not a distribution artifact; the tool verifies
the original bytes first. Run `20261204-020740` (`+t4steal` with the patch) is queued behind the control.

### Pool path result (run `20261204-033453`): WindowServer crashes in the Metal display blit

The class-name + `displaySurfaceUsesIOSurface` boot **opened the gate and moved WindowServer onto the IOP present
path**, then WindowServer crashed 16 times (crash reports `WindowServer-…103542` ff.). The trace proves the class
rename took effect (`FBASSOC … class BeringiaAppleParavirtFramebuffer`), the prefs were written, and the display was
online; presents/submit stayed 0 because each WindowServer instance aborted before the pipe commit.

The first crash's `exceptionReason` is a missing ObjC selector:

```
-[… copyFromBuffer:sourceOffset:sourceBytesPerRow:sourceBytesPerImage:sourceSize:toTexture:
     destinationSlice:destinationLevel:destinationOrigin:options:]: unrecognized selector …
  CoreDisplay::DisplayPipe::RunFullDisplayPipe(UseCountProxy<DisplaySurface*>)
  CoreDisplay::DisplayPipe::RunGPUDisplayPipe() -> Commit -> Display::Present
  WS::Displays::CDDisplay::present_update -> WS::Updater::UpdateDisplays -> CGXUpdateDisplay
```

Source of the call: `RunFullDisplayPipe` 0x7ff80507265e, send at 0x7ff80507665b, selector selref
0x7ff840528700 decoded to exactly that options: form; the receiver is the `blitCommandEncoder` obtained at
0x7ff8050765fc-0x7ff805076641 from the Metal command buffer, and the options argument is 0 (the call site zeroes
`[RSP+0x48]`). Our `XcmBlitEncoder` implemented only the options-less variants, so the remote Metal encoder threw
`doesNotRecognizeSelector:` inside WindowServer. This path is *new* because before the pool/IOP gate WindowServer
composited into the framebuffer instead of running CoreDisplay's Metal display pipe.

Fix: `gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm` now implements the `options:` overloads of the buffer→texture,
texture→buffer and texture→texture blits (the xm2v blit API has no option bits; they delegate to the existing
methods, and CoreDisplay passes `MTLBlitOptionNone`). The bundle and the remote client were rebuilt into
`$BERINGIA_WORK/wt/gpu12/remote-client-t13`, and the next boot (`t13-options-blit-useiop`) repeats this run.

### First real plane (run `20261204-034728`): IOAF2's GPU-address allocator panics

With the `options:` blit overloads in the bundle, WindowServer no longer aborted. The next boot produced the first
non-empty display transaction and then panicked in the kernel:

```
panic: kernel trap, page fault, CR2 = 0
  IOAccelTask::allocate(IOAccelMemoryMap const*) + 0x4c          (NULL deref)
  IOAccelMemoryMap::allocGPUVirtualAddress() + 0x2d
  IOAccelResource2::prepare() + 0xbf
  IOAccelDisplayPipe::set_current_plane_ioSurfaceDeviceCache(...) + 0x1bc
  IOAccelDisplayPipeTransaction2::set_transaction_args(...) + 0x1d4
  IOAccelDisplayPipe::transaction_end(...) + 0x9f
  IOAccelDisplayPipeUserClient2::transactionEnd(...) -> beringiaType4ExternalMethod
```

Read from the dumps: `IOAccelMemoryMap::init` (0x5237e) stores `type = 0` at map+0x78 and calls
`[task vtable+0x140]` later; `IOAccelTask::allocate` (0x39460) loads
`task->allocators[map->type]` from `task+0x168+type*8` and dereferences it. `IOAccelTask::init` (0x38fc4) fills
those slots **only** from its `IORangeAllocator **allocators` argument; our `makeTask()` passed count 0/nullptr, so
`task+0x168` stayed zero and the first plane's `IOAccelResource2::prepare` faulted. The comment “the display-only
stack never uses GPU virtual addresses” was wrong once the scanout surface became a real IOSurface.

Fix in `BeringiaAccelerator::makeTask()`: create one `IORangeAllocator`, pass it as `allocators[0]` to
`IOAccelTask::init(this, 1, allocators)`, and release our reference (init retains it). The address is bookkeeping
for the remote GPU; the display path still copies the surface's pages.

The first version of that fix used alignment 1 and no reserved range; boot `20261204-035059` then showed **no panic
and submit 4, validate 4, but presents 0** — `submitTransaction` entered and returned early (the step log counted it;
no "transaction without plane" line, so `txn+0x58` was nonzero): `IOAccelDisplayPipeTransaction2::prepare` had
failed. Reading the reference driver settles why: `AppleParavirtTask::init` (0x35b0, dumped under
`full/AppleParavirtTask`) does
`IORangeAllocator::init(vaSize - 1, 0x1000, 0x400, 0)` then `allocateRange(0, 0x1000)` — page alignment and the
zero page reserved, because `IOAccelMemoryMap::allocGPUVirtualAddress` treats a returned address of **0** as
failure. Our first allocation was 0, so resource prepare failed. The allocator now matches the reference
(alignment 0x1000, capacity 0x400, `allocateRange(0, 0x1000)`); compile-checked. Boot `t13-gpu-va-page` is queued.

### The IOP present call chain, read end to end

WindowServer side (all dumps under `full/CoreDisplayFull`):

1. `WS::Updater::UpdateDisplays` -> `WS::Displays::CDDisplay::present_update` -> `CoreDisplay::Display::Present` ->
   `Display::Commit` -> `DisplayPipe::Commit` -> `RunGPUDisplayPipe` -> `RunFullDisplayPipe` (0x7ff80507265e).
2. `RunFullDisplayPipe`'s complete selector set (from its `.dis` selrefs, decoded): `setTexture:`,
   `setLoadAction:`, `setClearColor:`, `commandBuffer`, `isRemovable`, `maxTextureWidth1D`, `width`,
   `setTextureType:`, `setWidth:`, `setHeight:`, `setDepth:`, `setPixelFormat:`, `setArrayLength:`,
   `setMipmapLevelCount:`, `newTextureWithDescriptor:`, `blitCommandEncoder`, `length`, `setProtectionOptions:`,
   `renderCommandEncoderWithDescriptor:`, `setRenderPipelineState:`, `setVertexBytes:length:atIndex:`,
   `setVertexBuffer:offset:atIndex:`, `setFragmentBytes:length:atIndex:`, `setFragmentSamplerState:atIndex:`,
   `drawPrimitives:vertexStart:vertexCount:`, `newBufferWithBytes:length:options:`, `newBufferWithLength:options:`,
   `contents`, `endEncoding`, `setNormalizedCoordinates:`, `setSAddressMode:`, `setTAddressMode:`, `setMinFilter:`,
   `setMagFilter:`, `newSamplerStateWithDescriptor:`, `commit`, `waitUntilScheduled`, and the
   `...destinationOrigin:options:` blit forms. Descriptor setters (`setTexture:`/`setLoadAction:`/...,
   texture-descriptor and sampler-descriptor setters) are Apple's MTL*Descriptor classes; everything sent to our
   objects is covered: `commandBuffer` (queue), the three `options:` blits, `setProtectionOptions:` and
   `waitUntilScheduled` (command buffer), and the dynamic `XcmBackendDevice` table entries
   (`newTextureWithDescriptor:`, `newBufferWithBytes:length:options:`, `newBufferWithLength:options:`,
   `newSamplerStateWithDescriptor:`, `isRemovable`, `maxTextureWidth1D`).
3. Userspace then submits the type-4 transaction (`transaction_begin` selector 4, `transaction_end` selector 8).

Kernel side (all dumps under `full/IOAF2Full`):

4. `IOAccelDisplayPipe::transaction_end` (0x4b6ce) unlinks the transaction, calls pipe `beginTransaction`
   (our override), then `set_transaction_args` (0x4b808).
5. For a plane of kind 1 (IOSurface), `set_transaction_args` calls `IOSurfaceRoot::lookupSurface(id)`, then
   `IOGraphicsAccelerator2::deviceCacheForIOSurface` (0x3ee00) -> `newResourceWithIOSurfaceDeviceCache`
   (0x22780): `accelerator 0x900 resourceTypeForIOSurface` (our override), `0x8d0 createResource` (inherited
   base), `IOAccelSysMemory::withMemoryDescriptor` (0x54c92, checks length against
   `accelerator 0x988 getMaxSingleSysMemorySize` and calls `0x8b8 createSysMemory` — our override), then
   `set_current_plane_ioSurfaceDeviceCache` (0x4e344), whose cache-ready call runs
   `IOAccelResource2::prepare` (0x26fe4) -> `IOAccelMemoryMap::init` (0x5237e, type 0 at map+0x78) ->
   `allocGPUVirtualAddress` (0x527ca) -> `IOAccelTask::allocate` (0x39460, allocator at task+0x168).
6. The gamma-table setters (0x4a09a/0x4a0ea/0x4a1f4/...) only retain/release framework objects; no accelerator hook.
7. `set_transaction_args` ends with pipe `validateTransaction` (slot 0x8a0; our override returns the base's 0).
8. `transaction_end` then calls `IOAccelDisplayPipeTransaction2::prepare` (0x4b100): for each plane resource
   `checkDirty` + `prepare` (slot 0x170), increments the IOSurfaces' use counts, builds the barrier event, and
   queues the transaction.
9. `transaction_queue` (0x4b318) runs `event_interrupt_gated` (0x4c9c2) on a VBL: it calls pipe
   `performTransaction` (0x8a8, our override), `submitTransaction` (0x8b8, our override: plane-0
   `getPlaneIOSurface`, copy into scanout memory, countPresent, optional display-ring PRESENT),
   `isTransactionComplete` (0x8b0, our override) and `signalTransactionComplete` (0x8e0, our override).

The pieces still left to the base and worth watching in the log: `freeToPrepareMapping` (fallback when a mapping
is not prepared; returns false -> `set_transaction_args` reports an error, not a panic) and
`IOAccelResource2::prepare`'s "failed to allocate GPU virtual address for mapping" path.

### The compositor's tiled backing (run `20261204-035059`): a second missing device selector

The allocator-only run still had 16 WindowServer aborts, and their reason is not the display pipe:

```
-[… newTiledTextureWithDescriptor:offset:bytesPerRow:]: unrecognized selector sent to instance
  MetalTiledBacking::PrepareForUse(MetalContext*, unsigned long long) + 700
  MetalTiledBacking::RenderToDestination(MetalContext*, WSCompositeSourceLayer*, WSCompositeDestination*)
  MetalCompositeLayers -> CompositorMetal::composite -> CDDisplay::render_update
```

`MetalTiledBacking::PrepareForUse` (SkyLight 0x7ff808ebf37c; the send at +0x2bc, 0x7ff808ebf635) asks the
**device** for a tiled texture. The receiver is our dynamic `XcmBackendDevice`, which only forwards to
`_MTLDevice`; `_MTLDevice` does not implement the SPI, so the compositor's every update threw
`doesNotRecognizeSelector:` and WindowServer crash-looped (the pipe still saw 4-10 transactions between
restarts, all with presents 0). The descriptor-based SPI has two siblings
(`newTiledTextureWithBytesNoCopy:length:[deallocator:]descriptor:offset:bytesPerRow:`) on the same device;
`Metal.bin` carries all three strings.

The receiver is **not** the device. Disassembling `PrepareForUse` around the send shows
`0x7ff808ebf4d6` first making `newBufferWithBytesNoCopy:length:options:deallocator:` (selref
0x7ff840af3268) on `[CustomPerDeviceData+0x78]` — the Metal device — and storing the result at
`CustomPerDeviceData+0x18`; the crashing send at `0x7ff808ebf635` then goes to **that MTLBuffer**
(descriptor in RDX, offset in RCX, bytesPerRow in R8). The selector stack slots decode to
`setStorageMode:` (0x7ff840af3208), `newTextureWithDescriptor:` (0x7ff840af2510) and the tiled
selector (0x7ff840af3270): the tiled-texture SPI is an MTLBuffer method (a tiled view over the buffer's
bytes), and the other branch uses the buffer's ordinary `newTextureWithDescriptor:`.

Fix: `XcmBuffer (LinearTextures)` in `XnuCpuMetalPlugin.mm` implements
`newTiledTextureWithDescriptor:offset:bytesPerRow:` by delegating to its existing
`newTextureWithDescriptor:offset:bytesPerRow:` (`xm2v_buffer_new_texture`, a buffer-backed texture).
dzn keeps every texture linear, so the tiled view is the same view. (The first attempt registered it on
`XcmBackendDevice`; that entry is harmless but the receiver was the buffer, which is why the
`t13-tiled-texture` boot still crash-looped.) The bundle and `remote-client-t13` are rebuilt and the
corrected boot `t13-tiled-buffer` is queued after cancelling the wrong-receiver run.

### Rules that came out of this

Every trial boots with a live view: `ws-metal-trial.sh` starts a view-only `beringia-viewer` (FPS line drawn) as soon
as `/dev/beringia-fb` appears; `scripts/run/chrome-demo.sh` does the same for ordinary runs. Headless is a job bug,
not an option (`r0/agent-common.md`, "Every test is watchable").

### 2026-12-04: presents 通了，画面仍黑——探针设计

run `20261204-051045`：`presents=25 submit=25 validate=25`，每帧 copied，fb 仍只有光标（`lit=0.0 colours=6`）。
事务链已经打通，剩下的问题只有一个：进扫描面的像素来自哪里、是不是黑的。

run `20261204-051535`（SHOTS=120,240）**无效**：早期启动挂住，`rings opened 0`、`presents=0`，120s/240s 截图
字节相同（白底启动画面）。所以"登录时序"还没有被检验，需要下一轮有效 boot。

下一轮 boot 的探针（按源码分支写定，不靠试错）：

1. `presentSurface`：拷贝后对源和扫描面各取最多 4096 个均匀样本，打印 `srcNZ/dstNZ`。`srcNZ==0` 表示合成器给的
   表面自身是黑的；`srcNZ>0` 且 `dstNZ==0` 表示拷贝或扫描面目标错。
2. `submitTransaction`：`p.seed = surface->getLockSeed()`（IOSurfaceKext 0x108b6；userspace `IOSurfaceGetSeed`
   读同一个字），让 gpud `display_lookup_image` 的 seed 比较生效（`display.h` 的注释就是这条返回补丁）。
3. 答案解析：kext 侧曾出现 `answers=21` 但 `shown/unknown/dropped` 全 0，说明解析分支没进；在
   `BeringiaGPUUserClient.cpp` 对第一条 op/len 不匹配的答案打印原始字段，一次定位。


### 2026-12-04: layout 探针否定了 surface 假设，根因是 client/daemon op 表错位

给插件 `syncToIOSurface` 的 layout 失败分支补了日志（surface id、plane/planeCount、rootBase、allocSize、bpr、
宽高、纹理/surface 格式），并用“工作 bundle + 仅替换插件二进制”的 `remote-client-t13-debug2` 跑了
`20261204-062246`：

- **没有出现 `syncToIOSurface plane layout failed`**，说明 `xcmIOSurfacePlaneLayout` 成功，失败发生在协议层。
- gpud 日志同时出现：
  - `[pid] message 148 is not a call` —— 客户端发的 op 号 148 在 daemon 的 switch 里没有分支；
  - `[pid] texture_display_register failed: ` —— daemon 在另一个 op 号上执行了 display_register，bridge 错误串为空。
- 结论：macOS 侧 shim（`libxnu_m2v.dylib`，04:12 构建）与 Linux daemon（05:53 构建）的 `gen_ops.h` 编号不一致。
  `display_register` 在两边被插到不同位置；`GET_BYTES_CHANGED` 是 op 表最后一项，同样整体偏移，于是
  `get_bytes` 的应答被客户端按错误 op 解读（`p[0]==0`），插件只看到空 `xm2v_last_error()`——就是黑帧链路上
  那条 `syncToIOSurface failed (...): ` 空错误的来源。
- 修复（同一份 `xnu_m2v.h` 重建全部三端，顺序进行中）：`build-m2v.sh`（dist 头文件与本地 bridge）→
  `build-bundle.sh`（CPU bundle）→ `build-remote-client.sh`（shim，重新生成 client op 表）→ 同一 checkout 的
  `gpu/remote/scripts/build.sh`（重新生成 server op 表）再链接打过 BGR10A2 补丁的 bridge。
- 验收：gpud 不再报 `message 148 is not a call`；`texture_display_register` / `get_bytes` 成功；显示环
  `shown` 才能从 0 变正。


### 结果（2026-12-04 07:00）：读回、SHOWN 与桌面

- 三端同源重建完成（dist m2v → CPU bundle → remote client shim → 同一 checkout 的 daemon，daemon 再链接打过
  BGR10A2 补丁的 bridge）。验证 run：`message 148 is not a call` 归零；`texture_display_register` /
  `get_bytes` 不再失败；`syncToIOSurface` 不再报错。
- seed 的语义按源码确定：`IOSurface::lockSurface`（0x9014）在写锁（flags bit0=0）时把
  `*(surface+0x178+0xc)` 加一，读锁不改；`unlockSurface`（0x9550）只把 +0x10（unlock seed）加一。插件原先
  注册加锁前的 seed，而 PRESENT 读取加锁后的值（present == image + 1），`display_lookup_image` 把它当成
  “CPU 之后又画过”。修复：插件在解锁后注册 `IOSurfaceGetSeed`；daemon 只在 `image.seed > present.seed`
  （present 更旧）时拒绝。验证：30/30、123/123 PRESENT 全部 SHOWN。
- 内容到达 framebuffer：`fb-20s` 是登录 UI（0xBF 底 + 文字）；`fb-90s/120s` 是桌面（3,7xx / 4,5xx 色，
  壁纸 `0x0a3d5c`/`0x2d2d32`）。35–60 s 的黑帧是 installer/login 转场（本机图形会话约 85–90 s 起来），
  不是管线故障；同一时刻 presents 持续、图像像素来自合成器。
### 结果（2026-12-04 晚）：viewer link 黑屏与 keep run

- **黑屏根因（viewer 侧，不是 daemon）**：`tools/viewer/viewer.c` 只在 framebuffer 映射失败时才分配
  `src.buf`；`/dev/beringia-fb` 正常映射时它是 NULL。link 分支把 NULL 交给 `bgr_link_client_frame()`，
  后者在 `!dst` 时返回 0，viewer 把它当成“没有新帧”：窗口保持最后一帧 framebuffer 画面（启动时黑），
  只有 FPS 叠加层刷新。gpud 侧 `link: 1 client, N published, K doorbells` 一直正常。修复：首次用 link
  像素时按需分配 `src.buf`。验证：假 daemon 向真实 viewer 发布纯绿 1920x1080，修复前整窗黑、修复后整窗绿；
  独立客户端对 `viewer_link` 库的回环测试 PASS（发布像素逐字节读回）。
- **ring 关闭后的冻结**：gpud 只在 display ring 打开时发布；ring 关闭（trial 结束、daemon supervisor
  退出）后连接仍在但帧计数不动，viewer 原先不会回看 framebuffer。现在 link 静默 0.5 s 后同时比较
  framebuffer，link 恢复后自动切回。
- **present=2 与 keep**：`beringia_present=2` 先发送、发送失败才拷 framebuffer；实测 ring 打开时
  `0 copied, N sent, N shown`（不再每帧 8.3 MB 的 CPU 拷贝）。`BERINGIA_TRIAL_KEEP` 下 trial 脚本保留
  beringia-gpud 和 viewer 并留在 job 内；此前脚本退出会带走 daemon supervisor，客机记录
  `gpu: the daemon closed the device; N rings dead or closed`，display ring 关闭、presents 全部退回拷贝。
  验证 run `20261204-075810`：18 个 AGX ring（WindowServer 的 `AGXDeviceUserClient` + 应用）、
  `present-path: daemon`、ring 关闭后由 viewer 的 fb 回退保持画面；客机约 15 分钟时 launchd 自行
  `reboot(2)` 一次（installer 流程），重启后 boot args 保留（present=2 metal=2），display ring 重新打开。
- 仍开放：link 只传整帧、不带 damage 矩形；gpud 对同一 IOSurface 的读回与 memfd 生命周期（审计记录在
  `docs/current-issues.md` 的 2026-12-04 晚一节）。

- 仍开放：WindowServer 启动早期仍出现 `AddMainOfflineBreadcrumb`。online 字节在第一次
  `IOFBCreateSharedCursor` 的 pass 0 一次算出（0x7ff804fcb333：`connect+0x1de` 写 0x101 哨兵，随后
  `IOFBUpdateConnectState` 0x7ff804fc4e94 由 `IODisplayForFramebuffer` 决定 `connect+0x9c` bit0）。镜像补丁
  （`core-display-online-patch.py`）会让客机在签名校验后 panic（dyld cache `tainted:1`），不能作为验证或修复
  手段；合法的 online 生产者仍待实现。
