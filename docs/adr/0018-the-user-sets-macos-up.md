<!-- SPDX-License-Identifier: GPL-2.0-only -->
# ADR 0018: the user sets macOS up

Status: accepted (2026-12-17, the user's decision). Plan:
[2026-12-17-self-setup-default.md](../superpowers/plans/2026-12-17-self-setup-default.md).

## Context

Until now every install ended with `beringia image warm`: three boots that made a test account `beringia` /
`beringia`, logged it in and waited until macOS's first-login work was done. Measured on a new user's install
(2026-12-17, distribution `BeringiaE2E`): 13 min 49 s of a 33 min 08 s setup. The machine the user then got was not
theirs: a ready-made account with a password everyone knows, Setup Assistant marked done, the language and region
nobody chose.

A person who installs macOS expects macOS's own first start: choose a language, make an account.

## Decision

- An install has an **account mode**, kept in the configuration as `setup.account` (`BERINGIA_ACCOUNT_MODE`):
  - `own` (the default of a new install): the user makes the account in macOS's own Setup Assistant at the first
    start. Setup ends with `image.prepare` (`beringia image prepare`: the container copied, the hosted settings and
    the CPU Metal bundle written, no account, no boot; about a minute), and the golden image is `system.own.img`.
  - `ready`: the ready-made account of a warmed image (`image.warm`, `system.warm.img`), as before.
    `beringia setup --account ready` chooses it.
  An install that has a warmed image and says nothing stays `ready`: nothing re-runs after an upgrade.
- In `own` mode the desktop entry boots **the user's own system**, a file `$BERINGIA_WORK/system/macos.img`: a sparse
  copy of the golden image made at the first start and booted as it is at every later one, not a snapshot thrown
  away at the stop. What Setup Assistant wrote is there the next time. `beringia disk reset --yes` removes it (the
  next start begins macOS's setup again); `beringia disk status` names it. A configured system disk (`disk.uuid`)
  comes first, as before.
- The first start says `setup` between `windowserver` and `login` (`BERINGIA_PHASE setup waiting`, with the hint
  "finish macOS's setup in the window"), and from WindowServer on the boot has no time limit in `own` mode: a person
  is at macOS's setup or at its login window for as long as they like.
- The per-account patches of a start (the displays agent's grant and its Spaces preference, the channel's default
  session) do not name the account: they find the first account with uid 501 or more on the disk, and do nothing
  while there is none; a record that cannot be read is passed over. The folders' patches (`image patch fs-mount`,
  `windows-share`) take the image's account too, and refuse while there is none.
- `beringia doctor` checks the mode's image, and in `own` mode says where the system disk stands: not made yet, being
  set up, set up (a mark beside the disk, written when a start of it reaches the desktop).

### What Setup Assistant needed

Setup Assistant had never been run under Beringia (the test account's patch marked it done). It took these changes,
each found by a boot (records in `r0/scratchpad/sdd/2026-12-17-self-setup/progress.md`, runs `20261217-131312` to
`20261217-163705`):

| What stopped it | The change |
|---|---|
| Language Chooser stays at "Pair Your Keyboard": Beringia's keyboard (transport `Virtual`) does not count | The loader starts the kernel with NVRAM `lca_has_keyboard=1`, `lca_has_mouse=1` (the chooser reads them) |
| Setup Assistant exits: `MBSetupUser: createHomeDirectory failed … Cannot find IO object of class AppleDiskImagesController` | `AppleDiskImages2.kext` in the kernel collection (`scripts/kc/full-system.kexts`) |
| The Metal device refused three compute kernels of Apple's image code (`NeedsInput(StageInputDescriptor)`) | The plugin passes a compute pipeline's stage input descriptor to the bridge |
| The GPU's memory filled (7.9 of 8 GB) while Language Chooser kept drawing behind Setup Assistant; D3D12 removed the device | A command buffer's copy into its IOSurface is not made when a later one will make it again (`syncToIOSurfaceUnlessSuperseded:`) |
| Setup Assistant died at "Create a Mac Account" (the account pictures: AvatarKit on VFX, which draws subdivision surfaces as tessellated patches and indexed an empty array on a device without tessellation) | The device tessellates: `supportsTessellation`, `maxTessellationFactor` 64, the pipeline's tessellation state and the patch draws through the bridge and the wire (operations 154 to 157) |

With them a walk from the welcome screen to the desktop was done by pointer and keyboard through Beringia's window
(run `20261217-162339`: account made, licence, location, time zone, analytics, Screen Time, appearance, update
settings, desktop 12 minutes after the start, most of it the person's own time), and the next boot stopped at the
login window, took the password and reached the desktop (run `20261217-163705`).

## Consequences

- A new install's setup is shorter by the warm-up, and the first-login work the warm-up used to absorb (ADR 0013)
  now happens once in front of the user, after they make their account.
- The golden image stays needed after the system disk is made: every start's image patch reads macOS's System volume
  from it (the disk's own cannot be mounted beside its Data volume). A start without it says so and how to make it
  again (`beringia setup --only image.prepare`); the disk is kept.
- The first start's copy of the golden image is outside the boot's time limit: the limit counts from the modules'
  load on that start.
- The user's system is a 40 GiB sparse file beside the golden image; the first start refuses, with the figures, when
  the file system has too little free for it.
- The acceptance gates, the development trees and `beringia image warm` stay on `ready` mode: a boot that must reach
  the desktop with nobody at the window needs an account that logs in by itself.
- Setup Assistant offers things a hosted macOS does not have: signing in with an Apple Account (未核实 whether it
  works; the test skipped it), Location Services, automatic macOS updates (an update of the hosted system is installed
  by Beringia's own update, not by macOS — users should leave macOS's built-in **Automatic Updates** off so macOS does
  not attempt an OTA that mismatches the host-supplied XNU/KC).
- **Security posture (`0x6f`, AMFI off, unsealed System volume) stays as-is (2026-12-22)**: Self-setup does not require
  SIP tightening (`0x6d`) or a Sealed System Volume (SSV). SSV's primary benefit (native Apple OTA verification) does
  not apply under Beringia's update model, and tightening SIP to `0x6d` blocks the ad-hoc-signed `XnuCpuMetal.bundle`
  needed for GPU acceleration; meanwhile `beringia disk reset` lets users cleanly recreate `macos.img` from the
  immutable golden image at any time. See [current-issues.md](../current-issues.md#3-system-image--security-posture-accepted-design-posture)
  and [image-deviations.md](../image-deviations.md).
- Open: on 2 of 6 first boots before the Metal fixes Language Chooser never showed its window (its main thread
  waited in `-[IOBluetoothCoreBluetoothCoordinator init]`; bluetoothd is disabled because there is no controller).
  Not seen in the 9 first boots since; not explained. [current-issues.md](../current-issues.md) has the row.
