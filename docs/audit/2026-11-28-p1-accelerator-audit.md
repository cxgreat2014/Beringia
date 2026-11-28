<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Audit of the P1 accelerator work (2026-11-28)

The uncommitted accelerator integration (`BeringiaAccelerator`, `BeringiaDisplayMachine`, `BeringiaDisplayPipe`), the
claims in the local progress notes, and the P2 input draft were reviewed after the previous working session ended
mid-build. Every finding below was checked against the code and, where
possible, a boot; the run directories are `$BERINGIA_WIN_DIR/runs/<id>/` (see [../debugging.md](../debugging.md)).

## Findings and fixes

### F1. `initFramebufferResource` returned the wrong object — kernel panic (fixed)

`IOAccelDisplayPipe::init_framebuffer_resource()` calls the display machine's `initFramebufferResource()` and then
treats the result as an **`IOAccelMemoryMap`**: it calls slot `+0x138` on it (`IOAccelMemoryMap::prepare`), stores it
at scanout-resource `+0x88`, and lets `IOAccelResource2::map()` use it. The reconstructed
`IOGraphicsAccelerator2.h` declared the return type as `IOAccelResource2 *`, so the integration returned the scanout
resource itself. On the first CoreDisplay mode change the base then dispatched `prepare()` into
`IOAccelResource2::init()` with a bogus shared pointer:

    run 20261128-140400: Kernel trap, CR2=0xffffff9a5b6fc69c
    IOAccelResource2::init + 0xc8 <- map + 0x1b0 <- prepare + 0xa4
      <- init_framebuffer_resource + 0x279 <- displayModeDidChange + 0x6f
      <- IOAccelDisplayMachine::display_mode_did_change

Fix: return `NULL` like the base class (there is no GPU memory map behind a boot framebuffer), correct the header
return type to `IOAccelMemoryMap *` for both the machine and the pipe, and stop using that path for activation
(F2).

### F2. "Let CoreDisplay drive the mode change" was an unvalidated deferral (fixed)

After the previous fault (run `20261128-133856`) the code stopped calling
`IOAccelDisplayPipe::displayModeDidChange()` in `startDisplayMachine()` and the comment claimed CoreDisplay would
drive it later. Run `20261128-140400` shows CoreDisplay doing exactly that two seconds later — and the same fault
returned. The deferral hid F1 rather than fixing it.

Fix: `BeringiaDisplayPipe::displayModeDidChange()` is now overridden. It sets the KDK's per-pipe active byte
(`+0x298`, the field the base sets) and logs, which is all the present path needs; the pixels are copied by
`submitTransaction()`, not by a GPU mapping.

### F3. Scanout through the pipe — NOT validated (corrected by the second audit)

The first version of this document claimed that the 75 s screenshot of gate 13 showed frames written by
`submitTransaction()`. That is wrong. No run has ever logged `BeringiaDisplayPipe: presenting IOSurface`; every
transaction that reached the pipe carried no plane-0 surface (`transaction without plane 0 surface`, runs
`20261128-143954`, `-145639`, `-222241`). The grey screen with the progress bar is what was in the framebuffer
before WindowServer took the display, not compositor output. What gate 13 does show is: kernel clean, the pipe marked
active, and CoreDisplay building a display for it.

### F4. The `+0x28` prepare-count pin does not do what the notes claim (removed)

`accel-impl/notes.md` says pinning `IOAccelResource2 + 0x28 = 1` lets `prepare()` succeed without a GPU backing
store. `init_framebuffer_resource()` clears `+0x28` at `IOAF2 0x4a75e` before calling `prepare()`, so the pin cannot
help on that path, and since F2 the path is not used at all. The first audit left the pin and its wrong comment in
the code; the second audit removed the pin together with the `createResource()` override, and the bring-up logging
in `newResource()`/`newSysMemory()`. Validated in run `20261128-224319` (see the table).

### F5. Stale progress notes (fixed by the second audit)

`PROGRESS.md` listed six local commits "not pushed" (`6871748`, `95ec80c`, `1d0d7e8`, `1d9ecbb`, `9eae153`,
`f043cdb`); `git log origin/main..HEAD` is empty — all of them are on origin/main. It also described gate 11 as
"running" without recording its panic. The first audit marked this fixed but did not edit the file; the second audit
did.

### F6. New blocker: a display pipe requires a Metal device (open)

With a real display (pipe), WindowServer aborts in `CoreDisplay::Display`:

    CoreDisplay/Display/Display.cpp:0xc9a: assert "Failed to create MetalDevice (%s)"
    CoreDisplay_CreateDisplayForCGXDisplayDevice <- ... <- WSInitialize   (run 20261128-141144)

`CoreDisplay::CreateMetalDevice(acceleratorRegistryID)` calls `MTLCopyDeviceForRegistryID`; no Metal driver is
registered for the Beringia accelerator, so it returns NULL and the constructor asserts **only when the display has
a display pipe** (`CoreDisplay` stores that at display-device `+0x14c`; `FindDisplayPipeForService` found ours).
When CoreDisplay does not use the pipe the assert is not reached and WindowServer runs, but no composited frames are
scanned out. (The first audit read the "Setting offline display" lines as the display being offline; they appear on
every boot, and the display is online — see "What is still open".) That holds both without the accelerator
(`20261128-143509`, `beringia_pci` off) and with the accelerator and an active pipe when CoreDisplay is told not to
use the GPU wrangler (`useGPUWrangler=false`: `-143954`, `-145639`, `-222241`). Using the pipe is what makes CoreDisplay
create a Metal device — and there is none.

Patching the assert out of CoreDisplay does not work (run `20261128-223921`): the dyld shared cache is code-signed
page by page, and the kernel rejects the modified page even with `amfi_get_out_of_my_way=1`
(`CODE SIGNING: process 145[WindowServer]: rejecting invalid page ... offset 0x4ff5000 in file
dyld_shared_cache_x86_64h ... tainted:1`). Because the page belongs to the shared cache, that is a kernel panic, not
just a killed process. Any approach that edits Apple binaries in the shared cache is closed.

Preferences decoded from `CoreDisplay::InitializeUserDefaults` (`com.apple.CoreDisplay`, read with
`kCFPreferencesAnyUser|kCFPreferencesCurrentHost` from `/Library/Preferences/com.apple.CoreDisplay.plist`) gave no
supported switch for this: `useMetal` only affects state dumps, and `enableInitializationAssert` guards the
framebuffer-open error, not this assert.

### F7. P2 input draft: no errors found

`analysis/p2-input/` has a compilable `IOHIDDevice` subclass, the ABI 5 draft (call 36 is free; 35 is the last used)
and `inject.py`; the design (combo keyboard + absolute pointer, `IOHIDEventDriver.kext` added to the collection at
integration) is sound. Not integrated yet, so it was not boot-tested.

## Evidence runs

| Run | What it tests | Result |
|---|---|---|
| `20261128-133311` | accelerator task before start | start failed, fixed |
| `20261128-133856` | premature `displayModeDidChange()` | panic in `IOAccelResource2::init` (F1 trigger) |
| `20261128-134517` | defer the mode change | panicked in `IOGraphicsAccelerator2::requestProbe` |
| `20261128-140400` | `requestProbe` override (gate 12) | probe fixed; deferred path faulted as F1 |
| `20261128-141144` | push-active override (gate 13) | kernel clean, pipe active, progress bar on screen; WindowServer Metal assert |
| `20261128-143954` | + `useGPUWrangler=false` | kernel clean, WindowServer stable, no crash; still no GUI frames |
| `20261128-143509` | no accelerator, `beringia_pci` off + linear display surface | WindowServer stable, screen black |
| `20261128-145639` | B + transaction tracing | transactions arrive with no plane surfaces; scanout resource created (type 0x40) |
| `20261128-222241` | B + `displaySurfaceUsesIOSurface=false` (run D) | kernel clean, no WindowServer crash, kernel software cursor drawn at 60/120 s (as in pre-accelerator run `20261128-035849`); CoreDisplay log identical to C; no composited frames |
| `20261128-223921` | gate 13 + CoreDisplay assert patched in the shared cache, `amfi_get_out_of_my_way=1` (run E) | **kernel panic**: CODE SIGNING rejects the patched shared-cache page in WindowServer |
| `20261128-224319` | gate 13 config after removing the `+0x28` pin, `createResource()` override and debug logs (run V) | same as gate 13: kernel clean, pipe active, WindowServer Metal assert (9 restarts) — no regression |

## Process findings (second audit)

These are mistakes in how the first audit worked, not in the code:

1. **A conclusion drawn from the wrong run.** "Without the pipe the display stays offline; the hybrid confirms a hard
   fork" was written while run D was still booting; the evidence quoted was run C's log. D's actual result (software
   cursor, otherwise the same as C) was never examined.
2. **Two experiments at once.** Run E was launched while D was still running. The harness refused it at boot, but
   only after it had made and patched a 30 GB disk copy (`runs/20261128-222257`, never booted). Wait for a run's
   completion notification before starting the next.
3. **Cross-run log contamination in `console.log`.** `dmesg.txt`/`dmesg-stop.txt` are per run (`boot.sh` clears the
   ring), but `console.log` is the Windows watchdog's mirror of the whole VM's console since it booted, so it holds
   earlier runs too (run D's copy contains run C's `newResource -> 0xffffff8b5d42bb80`). Counting matches over the
   whole file over-counts. Since this audit `boot.sh` writes `beringia: run <id> begins` into the kernel log and
   `experiment.sh` cuts `console-run.log` from that marker; `experiment.sh` also holds its own lock from the disk
   copy on, so finding 2 cannot recur.
4. Claims marked "fixed" (F4 comment, F5 notes) that had not been changed.

## What is still open

1. The Metal requirement above. The supported no-Metal display path in stock macOS 26 is the plain PCI framebuffer:
   `AppleVirtualGraphics.kext` (`AppleBochVGAFB`, `IOPCIPrimaryMatch 0x11111234`; `AppleCirrusGD5446FB`) still ships
   in the 25A353 KDK and drives QEMU std-VGA without an accelerator or Metal. CoreDisplay chooses the
   IOPresentment/pipe path only for framebuffer class names containing Intel/AMD/NVDA/AppleParavirt; ours, like
   Apple's Bochs driver, gets the legacy VRAM path, and the "Setting offline display 0x00000000" lines appear on
   every boot (they are not the failure). Without the accelerator the display is online (run `20261128-035849`), so
   the black screen is downstream: nothing composited, or the pixels not reaching physical VRAM. Analysis in
   local notes `$BERINGIA_WORK/analysis/q1-bochs/notes.md` (not in the repository).
2. Once WindowServer can run with the pipe, the next kernel-side piece is the accelerator's type-2 user client
   (`new2DContext`, `newSurface` return NULL) and the transaction's surface path
   (`deviceCacheForIOSurface`); in run `20261128-145639` transactions arrive with no plane surfaces.
