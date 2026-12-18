<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Language Chooser stuck on a first boot: IOBluetooth's lost wake-up, and bluetoothd without its controller

2026-12-18. macOS 26.5.1 (25F80). Evidence: distribution `BeringiaFirstRun` (a system the control panel's first-run
install made, package of `f9931e1f`), runs `20261218-073825` (the hang, sampled), `20261218-114744` (the fix tried on
a running system) and `20261218-121437` onwards (first boots with the fix). The sample, the disassembly and the
scripts are on the PC under `r0/scratchpad/sdd/2026-12-18-chooser/` and `r0/scratchpad/sdd/2026-12-18-video/`.

## What was seen

On some first boots the Apple logo stayed and Language Chooser never showed its window (2 of 6 on 2026-12-17, 1 of 2
on 2026-12-18). Its main thread sat in `applicationDidFinishLaunching` →
`+[IOBluetoothHostController defaultController]` → `-[IOBluetoothCoreBluetoothCoordinator init]` →
`dispatch_semaphore_wait`, forever. Killing it did not bring a working one.

## Why: two things on top of each other

1. **bluetoothd had no controller to find.** `IOBluetoothFamily.kext` was not in the kernel collection, so
   `IOBluetoothHCIController` (its personality matches `IOResources`, no hardware needed) never appeared. bluetoothd
   logs "Couldn't find IOBluetoothHCIController service, waiting for it to appear" and answers nobody
   (`docs/research/m5-userspace-bringup.md`). The answer to that, in the M5 bring-up, was to disable
   bluetoothd in the image.

2. **With bluetoothd disabled, IOBluetooth's clients race against themselves.** From the disassembly of
   IOBluetooth in 26.5.1's shared cache:
   - `-[IOBluetoothCoreBluetoothCoordinator init]`, when `os_variant_is_basesystem("com.apple.bluetooth")` is false
     (any installed system), creates its `CBCentralManager` with itself as the delegate on its own queue, *then*
     creates a semaphore, stores it in a global, and waits on it without a timeout.
   - `-[IOBluetoothCoreBluetoothCoordinator centralManagerDidUpdateState:]` signals that global once, inside a
     `dispatch_once`, and only if the global is not nil.

   So the first state update has to arrive after the main thread stored the semaphore. With a bluetoothd that
   answers over XPC it always does. With bluetoothd disabled the connection is invalid at once, CoreBluetooth
   reports its state from the coordinator's queue immediately, and now and then that happens before the semaphore
   exists: the one signal is spent on nil and the main thread waits forever. Every process that asks for
   `defaultController` plays this lottery; Language Chooser is the one a user sees.

## The fix

`IOBluetoothFamily.kext` in the kernel collection (`scripts/kc/full-system.kexts`), and bluetoothd no longer
disabled in the image (`crates/image/src/build.rs`; an update of an older image removes the override).

On a running system (run `20261218-114744`): `IOBluetoothHCIController` is registered and matched; bluetoothd
started with `launchctl enable` + `bootstrap` stays up and tells each client `state "Unsupported"`;
`IOBluetoothHostController.defaultController` returns within a second, 5 of 5; `system_profiler
SPBluetoothDataType` shows a controller `APPLE_VIRTUAL`, state Off. The log rate and the CPU of WindowServer,
audiomxd and configd at the login window are the same with bluetoothd on and off.

Six first boots in a row of a fresh copy of the prepared image with the override taken away (runs `20261218-121437`,
`-121741`, `-121836`, `-122059`, `-122322`, `-122421`): each time bluetoothd was up, its log has `Sending 'state
updated' event with state "Unsupported"` to Language Chooser's session, and the chooser's sample 30 s after it
started has no frame in the coordinator. The welcome screen was on the display each time. Six boots do not prove a
race gone; what they show is that the chooser now gets its answer from bluetoothd over XPC, as on a Mac, instead of
from a connection that is invalid from the start.

## Not done

- `BTAudioHALPlugin.driver` is still moved aside and `ContextStoreAgent` / `tipsd` are still disabled for the
  ready-made account (`docs/image-deviations.md` rows 1 and 6). Their reasons were bluetoothd being off; whether
  they are quiet with it on is 未核实.
- A system set up before this change keeps bluetoothd disabled until macOS is updated through Beringia; in it,
  `sudo launchctl enable system/com.apple.bluetoothd` and a restart does the same (with the new kernel collection).
