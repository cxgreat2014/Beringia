<!-- SPDX-License-Identifier: GPL-2.0-only -->
# How Beringia's macOS differs from a Mac's

Status of 2026-12-22, macOS 26.5.1 (25F80). Everything Beringia's macOS has or lacks that the same release on a Mac
would not, with the reason and where it is done. The image builder writes what Apple's update writes and nothing else
(`crates/image/src/build.rs:15-30`); the rest of this list is what a hosted machine needs on top. Section 1's first three
rows are the image builder's own deviations, for the user's confirmation (work order item 12); the rest follow from
running macOS under Linux instead of on a Mac's firmware.

## 1. In the system image (made once: `beringia image build`, then `beringia image prepare` or `beringia image warm`)

Where the user sets macOS up themselves (the default, [ADR 0018](adr/0018-the-user-sets-macos-up.md)) the image has
no account: rows 5 and 6 are only in a warmed image (`beringia setup --account ready`), and the hosted settings of
rows 7 to 11 are written by `beringia image prepare` (`crates/cli/src/install/prepare.rs`).

| # | What | Why | Where |
|---|---|---|---|
| 1 | `BTAudioHALPlugin.driver` moved from `/System/Library/Audio/Plug-Ins/HAL` to `HAL.beringia-disabled` | With bluetoothd disabled (row 2, until 2026-12-18) the plug-in retried bluetoothd's service without pause, about 7000 log entries a second. Whether it is quiet now that bluetoothd runs is 未核实; until that is checked it stays moved | `crates/image/src/build.rs:216-222` |
| 2 | (gone, 2026-12-18) `com.apple.bluetoothd` was disabled; it runs now | Without `IOBluetoothHCIController` it waited forever for a controller, and its clients with it. `IOBluetoothFamily.kext` is in the kernel collection now (`scripts/kc/full-system.kexts`), bluetoothd finds the controller and answers "Unsupported" at once (`BeringiaFirstRun`, run `20261218-114744`). Disabling it had left a race in IOBluetooth's clients that hung Language Chooser on some first boots. An update of an older image takes the override away | `crates/image/src/build.rs` (the Data volume's overrides) |
| 3 | `com.apple.cloudd` disabled | It aborts at boot on a volume without data protection (SIGILL, run `20261203-134432`) | `build.rs:302-306` |
| 4 | The System volume is not sealed (`Sealed: No`, mounted read-only) | Accepted long-term non-goal: no Linux tool writes APFS's `fext`/integrity hash tree for Apple's signed `root_hash`, XNU on x86_64 does not require one, and `apfs.kext` mounts an unsealed root cleanly without kernel patches. Not needed for self-setup (`own` mode) because macOS updates are installed by Beringia rather than macOS's built-in Software Update | [ADR 0016](adr/0016-macos-26-5-1.md), [ADR 0018](adr/0018-the-user-sets-macos-up.md), [current-issues.md](current-issues.md), `docs/research/2026-12-12-image-audit.md` (S4) |
| 5 | A test account `beringia` / `beringia` (uid 501, administrator), automatic login, Setup Assistant marked done, the account's preferences for a hosted machine (WebKit's GPU process for the DOM, the wheel's classic direction) | The machine boots to a desktop with no one at its setup. The password is public: Remote Login takes keys only (row 15) | `crates/image/src/account.rs:211-216` |
| 6 | `com.apple.ContextStoreAgent` and `com.apple.tipsd` disabled for uid 501 | With bluetoothd off (row 2, until 2026-12-18) both retried the Bluetooth service, about 1.3 million failed lookups each in a run (`20261201-054038`). Whether they are quiet now that bluetoothd runs is 未核实 | `crates/image/src/settings.rs:119-124` |
| 7 | `kern.memorystatus_highwater_enabled=0` in `/etc/sysctl.conf` | The CPU Metal device does a GPU's work inside the process that asks for it; with the high-water marks of a real GPU's clients WindowServer's device fails with OutOfMemory | `settings.rs:142-144` |
| 8 | BeringiaInput's keyboard recorded as ANSI | Keeps Keyboard Setup Assistant away | `settings.rs:145-146` |
| 9 | No display, system or disk sleep (`org.beringia.awake` runs `pmset`) | A hosted display has nothing to wake it | `settings.rs:147` |
| 10 | No screen saver (`org.beringia.nosaver` at login) | The aerial video, decoded in software, takes the CPUs | `settings.rs:148` |
| 11 | `XnuCpuMetal.bundle` in `/Library/GPUBundles` (written again each run) | The Metal device for applications | `crates/cli/src/install/warm.rs:570` |

## 2. Each run, on the run's copy-on-write copy (the image itself is not changed)

| # | What | Why | Where |
|---|---|---|---|
| 12 | `BeringiaAudio.driver` in `/Library/Audio/Plug-Ins/HAL` | Bidirectional audio: macOS sound output to Windows speakers and on-demand Windows microphone input | `crates/cli/src/desktop/desktop.rs` |
| 13 | `org.beringia.chand` (`/usr/local/libexec/beringia/beringia-chand`) | The channel Linux's `beringia` runs commands through (`beringia exec`, status, stop) | `crates/image/src/patch.rs:228-232` |
| 14 | `org.beringia.displays` (`beringia-displays-agent`), allowed Accessibility in the system TCC database by its path, one Space across the displays | The borderless windows. By path, not the MDM way the user chose (work order item 8, open) | `patch.rs:324-367`, `patch.rs:456-461` |
| 15 | When configured: Remote Login (keys only), BeringiaFS's mounts (`org.beringia.fs`), a Windows share | `ssh` into macOS, Windows' folders in Finder | `settings.rs:282-288`, `crates/image/src/jobs.rs:249-252` |

## 3. The kernel and the boot

| # | What | Why | Where |
|---|---|---|---|
| 16 | XNU 12377.121.6 built from Apple's published source with 3 build patches and 82 hosted ones | It runs under Linux on borrowed CPUs, not on a Mac's hardware | `patches/xnu/series` |
| 17 | A legacy prelinked kernel: Apple's kexts from the KDK (63 with Beringia's) and Beringia's nine (Audio, Channel, Disk, FS, Framebuffer, Input, Net, SMB, SMC) | Built on Linux (`beringia kc full`); the devices are paravirtual | `native/macos/kexts/` |
| 18 | No Mac firmware: the Linux loader hands XNU its boot arguments, device tree and an NVRAM bank in `/chosen` | There is no `boot.efi`; 26.5's IONVRAM panics without `nvram-bank-size` | `native/linux/loader/boot.c`, ADR 0016 |
| 19 | SIP relaxed: `csrActiveConfig` 0x6f (untrusted kexts, unrestricted file system, task_for_pid, kernel debugger, unrestricted DTrace and NVRAM), as `csrutil disable` sets it | Accepted posture for personal/developer & self-setup installs: with 0x6d (file system protection on), `/Library/GPUBundles/XnuCpuMetal.bundle` is refused (breaking GPU acceleration/WindowServer) and unflagged Data-volume SIP paths trigger `XProtect`/`mobileassetd` errors. Only revisit (with Data-volume flags + trust cache) if future enterprise/compliance requirements demand it | `native/linux/loader/boot.c`, [current-issues.md](current-issues.md), [2026-12-07-system-image-root-fix.md](research/2026-12-07-system-image-root-fix.md) §9.7–9.10 |
| 20 | AMFI off (`amfi_get_out_of_my_way=1`) | Accepted alongside row 19: Beringia's own programs and bundles (such as `XnuCpuMetal.bundle`) are ad-hoc signed; keeping AMFI on would require a custom trust cache and AMFI/Metal verification work | `crates/cli/src/desktop/display.rs:25`, [current-issues.md](current-issues.md) |
