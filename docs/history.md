<!-- SPDX-License-Identifier: GPL-2.0-only -->
# History

What was done and fixed, newest first, as it was recorded at the time. Paths and commits are those of the day:
[paths-moved.txt](paths-moved.txt) says where a file went or which commit removed it, and
[commits-elsewhere.txt](commits-elsewhere.txt) where a commit of another project or of an unpushed branch is. What works now is in
[../README.md](../README.md#what-works-today), what is open in [current-issues.md](current-issues.md), the milestones in
[../ROADMAP.md](../ROADMAP.md).

## Milestones and findings

Moved from ROADMAP.md on 2026-12-16.

- 2026-12-01: **the halt that wedged or reset the VM: the mechanism fixed.** After XNU halted, the loader answered
  every host call with an abort, a forwarded interrupt among them: Linux's handler never ran, the vector most likely
  stayed in service in a Linux CPU's local APIC, that CPU took no more interrupts, and a TLB flush to it stalled until
  RCU reset the VM (inferred from one failure, which was not reproduced). The loader now hands every forwarded vector
  to Linux before it ends a CPU's run, the host hands a vector still in service to Linux's handler when a CPU leaves
  the foreign world, every host call after the stop ends the CPU's run, and a CPU that stays in XNU without a host call
  for 5 s is recalled with an NMI (runs `20261201-134702`, `20261201-135002`).
- 2026-12-01: **Metal from inside macOS on the host's GPU, the scroll wheel, ssh.** Stage 0 of ADR 0008 is done:
  `metaltest`, an unsandboxed macOS process with `XM2V_REMOTE` set, sends its Metal calls over TCP to xnulinux's
  `xm2v-server` on dzn and gets the RTX 3060 Ti; its blit, compute and render checks pass (runs `20261201-102728`,
  `20261201-104554`; `gpu/dxg/scripts/remote-run.sh`). No other process uses it yet. The wheel scrolls Chrome (scroll
  records through `inject.py scroll`; the native viewer forwards a real wheel, not yet tried), `ssh` into macOS works
  with a key, and the two agents that spun on a missing Bluetooth service are disabled for the user (run
  `20261201-105147`).
- 2026-12-01: **dozen on the host's GPU (stage 0 of [ADR 0008](adr/0008-remote-metal-device.md), Linux
  side).** `gpu/dxg` builds Mesa's Vulkan-on-D3D12 driver for WSL2's `/dev/dxg` and runs metal2vulkan's tests on it:
  2838 of 3308 GPU device tests pass (35 only when run alone), and xnulinux's remote renderer passes `t2` and `t3`,
  drawing `t2`'s frames 4.6 times faster than on lavapipe. Nothing runs in macOS yet.
- 2026-12-01: **the Dock's icons, and applications that no longer hang.** iconservicesagent crashed in lavapipe each
  time it drew an icon, launchd delayed its restarts by up to ten minutes, and Chrome, asking it synchronously for the
  Share menu's icons, hung that long. xnulinux's two Mesa patches (`patches/mesa-lavapipe/`) fix it: in run
  `20261201-061639` the Dock shows its icons, Chrome's menus open at once, and iconservicesagent did not crash
  (17 crashes in a row before). The same run is the first of the end-to-end test `tests/e2e/chrome-desktop.sh`; it
  found a hosted CPU that did not come back after the halt, which reset the VM, and new connections from WSL to the
  internet that stall during a run. The evidence points to the host's internet path (a proxy's TUN adapter here), not
  the VM's device; it happens only while macOS runs, and the trigger is not measured yet. Through a
  reverse SOCKS proxy that leaves from Windows, Chrome in macOS opened YouTube (run `20261201-064340`).

- 2026-12-01: **Google Chrome.** `scripts/apps/fetch-chrome.sh` fetches Google's universal DMG and extracts the app
  (7-Zip 25; the framework's `Versions/Current` symlink and the x86_64 slice checked). `beringia demo chrome` boots the cryptex image on 4 CPUs and opens
  Chrome 158 on an offline test page: user agent `Chrome/158 (Macintosh; Intel Mac OS X)`, its script running. It took
  keyboard input and was shown live on the Windows desktop through the WSLg viewer at about 13 fps (run
  `20261201-050757`). A network page timed out: with XNU on Linux CPUs 1-4, Linux's `eth0` stopped receiving, because
  four of netvsc's VMBus channels were bound to those CPUs. `boot.sh` now moves them first, and Chrome loads
  `https://www.baidu.com` while XNU runs on 4 CPUs (run `20261201-054038`).
- 2026-12-01: **a gap analysis against xnulinux and Darling**
  ([docs/research/2026-12-01-gap-analysis.md](research/2026-12-01-gap-analysis.md)). The likely cause of the
  blank Dock icons is a lavapipe bug that xnulinux fixed with Mesa patches Beringia does not apply yet.
- 2026-12-01: **a fresh environment from the repository's scripts.** Setting up a new WSL distribution from scratch
  found and fixed the WSL kernel tree's release string and configuration (BTF), the missing reference sources, the
  need for gawk, glslang-tools and pahole, and a run lock shared by the distributions that use the same evidence directory. The baseline run reproduced
  run `20261130-011526` (run `20261201-031831`). The same day a full Windows drive (one 31 GB image copy per run)
  broke that distribution. `disk-copy.sh` now keeps at most two copies, deletes before it copies, and trims.

- 2026-11-30: **applications.** `tools/macos/launch-app.sh` (an Aqua LaunchAgent) runs `open -a`; Terminal and
  TextEdit both launch and open real on-screen windows — CGWindowList lists Terminal 877x499 and TextEdit 603x509 at
  layer 0, and the framebuffer shows their pixels (run `20261130-011526`). The Dock now composites its backdrop bar,
  but its icons are still placeholders.
- 2026-11-29: **the desktop.** `tools/disk/gui-user.py` (from xnulinux) makes a local administrator (`beringia` /
  `beringia`, a test account) with automatic login, and `tools/disk/hosted-settings.py` the system settings a hosted
  machine needs. The user logs in, Finder's menu bar, Spotlight, Control Center and the clock are drawn, and Dock,
  Finder, SystemUIServer, ControlCenter and WallpaperAgent run (runs `20261129-185759`, `20261129-201117`). Keyboard
  Setup Assistant stays away once BeringiaInput reports its identity through IOHIDDevice's getters.
- 2026-11-29: **the network.** `native/macos/kexts/BeringiaNet` (adapted from xnulinux's XnuEthernet) is `en0`; frames go through
  host calls 37/38 to the Linux device `beringia0` (`native/linux/host/net.c`), where `beringia net` runs DHCP, DNS and
  NAT. macOS gets 192.168.77.42, pings the host and 1.1.1.1, resolves names and fetches https://kernel.org/ (run
  `20261129-185216`).
- 2026-11-29: **Metal, on the CPU (WindowServer excepted).** WindowServer loads the plugin once it is signed, but its
  sandbox denies run-time code generation, so llvmpipe cannot JIT there; a per-run patch of the sandbox profile
  (`sandbox-allow-jit.py`, removed 2026-12-07) lifts that, and WindowServer then translates its pipelines, but on one
  CPU the login did not finish in 200 s (run `20261129-190732`). The desktop configuration leaves WindowServer
  without Metal for now.
- 2026-11-29: **Metal, on the CPU.** xnulinux's CPU Metal plugin (metal2vulkan → Vulkan → Mesa lavapipe) is built for
  x86_64 macOS entirely on Linux (`gpu/cpu-metal`) and named by `BeringiaMetalAccelerator` (`beringia_metal=1`). In
  run `20261129-171848` `MTLCreateSystemDefaultDevice` is `llvmpipe (LLVM 22.1.8, 256 bits)`, a blit and a compute
  kernel compiled at run time give correct results, and the first-boot welcome screen draws (white, with its
  "Continue" button cycling through languages); without Metal it stayed black.

- 2026-11-29: **keyboard and pointer.** `native/macos/kexts/BeringiaInput` is a synthetic HID keyboard + absolute pointer; Linux
  writes records to `/dev/beringia-input` (`native/linux/host/input.c`, `tools/input/inject.py`) and the kext takes them with host
  call 36. The cursor follows injected moves (run `20261129-132938`), and a probe app with a text field receives a
  click and the typed text "Beringia 26" with the menu bar drawn (run `20261129-133424`, `tools/macos/inputprobe.m`).
  `experiment.sh --do SECS:COMMAND` drives input during a run.

- 2026-11-29: **the first app window on screen.** A probe app (`tools/macos/redwindow.m`), run as a LaunchAgent in the
  loginwindow session, opens a red/green window and it appears in the host's screenshot, composited by WindowServer
  into the framebuffer through CoreDisplay's VRAM-mapped path (`beringia_pci=1 beringia_accel=0`, no Metal, run
  `20261129-000838`; the boot-progress screen with the wait cursor at 70 s, the window at 100 s). The earlier reading
  that "the software compositor does not present" was wrong: WindowServer presents, and Language Chooser's two
  full-screen windows are simply black (no chooser panel yet). CoreDisplay takes the IOPresentment/display-pipe path
  only for framebuffer class names containing Intel, AMD, NVDA or AppleParavirt; a pipe display additionally needs a
  Metal device, which the accelerator work (`beringia_accel=1`, the default with `beringia_pci=1`) still lacks. Probes
  that run inside macOS are built on Linux (`tools/macos/`, clang + the SDK + `ld64.lld`) and installed per run
  (`tools/disk/probe-daemon.py`, `tools/disk/tcc-grant.py`, `tools/debug/run-files.sh`).

- 2026-11-28: WindowServer runs and draws. Its own unified log (now readable on Linux) said `IOHIDSystem not found`;
  user-space backtraces in the thread dump then showed each next wait (GPU wrangler, IOSurface, Bluetooth, FSKit's
  LiveFS) and the loader gained a boot framebuffer that `BeringiaFramebuffer` drives (an IOFramebuffer with one fully
  described mode and an EDID; IONDRVSupport's own framebuffer leaves the display offline). The image had lost 23 427
  hard-linked names in extraction, powerd's launchd plist among them; `tools/disk/mtree.py` restores them from the
  OTA's mtree. The first-boot Language Chooser runs and waits for input; its window is ordered front but only the
  cursor reaches the screen, because the software compositor does not present to the framebuffer yet
  ([docs/research/m5-userspace-bringup.md](research/m5-userspace-bringup.md), section 7).
- 2026-11-27 (audit): the full 25A353 system boots from a 40 GiB APFS image on BeringiaDisk past launchd's early
  boot; kernelmanagerd checks in and ~130 Apple daemons run without a kernel panic. That took the CSR flag, the
  platform UUID from `/efi/platform/system-id`, BeringiaSMC for DSMOS, and removing a registry nub without a property
  table (patch 0044), plus IOUserSerial for a dext that kept the registry busy. WindowServer now launches and exits
  at once (`exit(1)`): there is no framebuffer or input yet, and the image still lacks most of the OS cryptex. The
  audit of the M4/M5 work and its fixes: [docs/audit/2026-11-27-m5-session-audit.md](audit/2026-11-27-m5-session-audit.md).
- 2026-11-27: BeringiaDisk mounts the APFS recovery image as `disk0`. Clearing CR4.UMIP on foreign entry fixes
  launchd's `sidt` #GP, and patch 0038 fixes property-table-less registry nubs; launchd now starts ramrod and
  syslogd and shuts down only because the target System volume is absent. The current runtime gap, evidence and
  reproduction steps are in [docs/research/m5-userspace-bringup.md](research/m5-userspace-bringup.md).
- M0 is done: a clean `xnu-12377.1.9` plus three build patches (`patches/xnu/build/`) links a 23.6 MB
  `kernel.development` on WSL2.
- M1 is done: `beringia_host.ko`'s self-test runs a minimal foreign kernel (own CR3, GDT, IDT with IST, TSS,
  selectors, MSRs, XSAVE state) on 6 CPUs for 30 s: 10.9 M world round trips, 10.9 M exceptions taken by the foreign
  IDT, 23 649 Linux interrupts (Hyper-V timer, VMBus, IPIs) forwarded to Linux, no kernel warning
  ([tests/results/m1-selftest.log](../tests/results/m1-selftest.log), `sudo beringia selftest 30 6`).
- M2 is done: `beringia_xnu.ko` loads the kernel (Mach-O, slid headers, local relocations), and hosted XNU boots
  through `vstart`, `i386_init`, the whole memory subsystem (pmap, VM bootstrap, zones) and the scheduler into
  **IOKit platform matching** (`PE_init_iokit` → phase 17). Console output and full panic backtraces reach the host
  log (`dmesg` and the synchronous `/mnt/c` trace). Hosted patches cover: the shared kernel half, TSC frequency from
  the host, a fake LAPIC page, interrupt forwarding, host timer + idle, a host CSPRNG fallback for early boot, and
  ending the run on panic instead of resetting the VM.
- 2026-11-26: the whole-VM hang at XNU's first idle was XNU resetting the host's local APIC (`lapic_reinit` →
  `legacy_init`). With that and the other hosted guards fixed, the bare kernel boots through IOKit, `trust_cache_init`
  (stubbed), `machine_lockdown` and into `bsd_init`, where it stops at "pthread kernel extension not loaded": the
  kernel collection (M4) is next. Details and run directories: [docs/current-issues.md](current-issues.md).
- 2026-11-26 (late): M5 begins. The loader boots a RAM-disk root (`ramdisk=`); HFS.kext and apfs.kext from the
  KDK mount filesystems; Apple's recovery ramdisk runs its real launchd (ignition banner), the first Apple userland
  on Beringia. Next: the ignition stall and a real system volume.
- 2026-11-26 (night): M4-c and the M4 exit. The security stack (28 kexts) loads: AppleImage4, AMFI, Sandbox,
  Quarantine, AppleSystemPolicy, AppleKeyStore; `trust_cache_init` passes; 14 minutes at the root-device wait with
  no Linux warnings. `tools/kc/deps.py` computes the kext closure (honouring `OSBundleLibraries_x86_64`).
- 2026-11-26 (evening): M4 spike. Apple's kexts link on Linux with OpenCorePkg's OcAppleKernelLib into a legacy
  prelinked kernel; with corecrypto (FIPS self-test passes) and pthread, XNU boots to "Still waiting for root device"
  and idles there cleanly for 10 minutes. Same C++ ABI as Apple's kernel (all 348 vtables, slot by slot).
  [docs/research/m4-spike.md](research/m4-spike.md).

## Problems removed from current-issues.md

Rows taken out of [current-issues.md](current-issues.md)'s table once a run showed them fixed, with that evidence;
moved here on 2026-12-16.

Removed from the table on 2026-12-16:

- "A logout panics XNU: WindowServer's restart faults in IOAccelResource2::prepare" (run `20261214-232734`): the display
  pipe's framebuffer resource, which has no memory on this device, had its prepare count taken below 0 by each display
  mode change while the pipe was active, so the new WindowServer's first flip made `IOAccelResource2::prepare` skip
  `map()` and read through NULL (CR2 0xc). BeringiaFramebuffer's `displayModeDidChange` now sets the count to 0, as
  Apple's `init_framebuffer_resource` does (`c4a4eba`). On the user's machine (runq `20261216-234316`, run
  `20261216-234338`, the GPU display path) the kext logged `prepare count -1 -> 0` four times, then `killall
  loginwindow` brought WindowServer back (pid 185, then 1257) with no trap, and the run halted cleanly.
- "173 files lack an SPDX line": every source file names its license since `4ec36e15` (the documents, scripts and
  data files got the header; `scripts/check-spdx.sh` exits 0 on main, and CI's lint job runs it).

Removed from the table on 2026-12-15:

- "The login on the warm image is still slow (launchd to the desktop about 35-40 s of guest time)": the desktop is usable
  about 18 s after the start on 26.5.1 (run `20261214-093724`, [ADR 0016](adr/0016-macos-26-5-1.md); kernel to desktop
  12.3-12.8 s in runs `20261214-092646`, `-092935`). What is left of boot speed is in the work order's item 22.

Removed from the table on 2026-12-14:

- "The OS and App cryptexes are not grafted" (2026-12-12). Since macOS 26.5.1 (25F80, [ADR 0016](adr/0016-macos-26-5-1.md))
  the golden image has the native layout: the System volume holds none of the cryptexes' files, Preboot holds Apple's
  signed `os.dmg` and `app.dmg` with their root hashes, trust caches and ticket, and macOS grafts them at boot
  (display acceptance run `20261214-044823`: Cryptexes/OS and App grafted, the dyld shared cache from
  `/System/Cryptexes/OS`).
- `ssh` out of macOS and Screen Sharing from Windows left the open work (the user, 2026-12-13).

Two findings of the same day, fixed, that were never rows: a run loaded the modules the tree had last built, not the
tree's (desktop runs skipped the build, and the loader's build had failed unseen since `06d428f`; `6c639a5`), so macOS's
TRIM had been answered with `-EINVAL`; with current modules it reaches the VHDX (run `20261214-091436`). And a CPU in a
disk request held up every TLB shootdown until its I/O ended (5.4 s of waiting in the first 30 s of a 26.0 boot, 21 s
on 26.5.1, whose compressed dyld cache frees kernel memory on every page-in); hosted patch 0075 (`30466a2`) leaves
such a CPU out, as an idle one is (1.6 and 5.2 s; ADR 0016, "Evidence").

Removed from the table on 2026-12-12 because a run shows them fixed:

- "The customer entry refuses to start after a commit that changes only documentation" (2026-12-09; met again three
  times on 2026-12-12 and 13). `tools/build/manifest.py` compared the commit the artifact was built at with HEAD on
  top of each source's sha256, so any commit made every artifact stale. It now compares only what an artifact is
  built from (its sources, dependencies, builder and outputs) and records the commit for provenance; the registry's
  source lists gained what the builders source and the commit check had covered for (`scripts/lib/env.sh`, and for
  gpud `gpu/dxg/scripts/xnulinux.sh` with `patches/xnulinux`), and `tests/tools/test_manifest.py` holds every
  file a builder sources to them.
- "A live stackshot (spindump) freezes every hosted CPU and WSL panics" (found and fixed 2026-12-13; never in the table).
- "Three Control Center extensions crash after the login" (2026-12-12). The fix (`2aa7462`, `com.apple.siriactionsd`
  no longer disabled) was already in the tree that warmed the golden image in use (`10e7ef0`, its provenance): runs
  `20261213-022506`, `20261213-023006`, `20261213-024436` and `20261213-035826` on it have no report of
  `DisplayControls`, `ScreenshotControls` or `WindowManagerControlsExtension`.
- "Eight hosted CPUs start macOS no faster than four" (2026-12-12). Kernel traces put the critical path on WindowServer
  waiting for beringia-gpud: for its GPU device (a warm serving process, `90f9731`) and for NVIDIA's driver compiling
  its first pipelines (WindowServer's pipeline states made before it asks, `22c5648`). On the same kernel, image and
  tree the desktop is usable 15.0 and 14.9 s after `desktop.sh` starts with eight CPUs, 17.1 and 18.0 s with four
  (runs `20261213-022506`, `20261213-023006`, `20261213-022622`, `20261213-022732`); a kernel trace of an eight-CPU boot
  has the desktop usable at 14.55 s of macOS's time, from 18.75 (runs `20261213-023113`, `20261212-201358`).
- "A customer start spends about 33 s on the disk before the kernel starts" (2026-12-12). Timing each step (`prep.log`
  in each run directory) put 28.9 of 32.2 s in the gate preflight, which read the whole 40 GiB golden image for its
  sha256 at every start; the disk work itself is under 3 s. The digest is now computed once per image
  (`tools/build/golden_digest.py`, `3509b73`): the preparation takes 2.7 and 3.4 s, the desktop is usable 17.8 and 17.4 s
  after `desktop.sh` starts, from 46 to 52 s (runs `20261213-020905`, `20261213-021034`).
  The CPUs of a stackshot wait for each other with interrupts off; a CPU in a disk host call (34) waits for a Linux
  interrupt that the Linux CPUs under the waiting ones cannot take, so it never joined, and the Linux watchdog panicked
  WSL on an RCU stall (consoles of 2026-12-12 20:21 and 20:25: every CPU in `stackshot_aux_cpu_entry` or
  `mp_kdp_enter`). Hosted patch 0072 (`462ec5d`) makes those waits yield to the host; the e2e check
  `stackshot-survives` (two spindumps during raw disk reads) passes in run `20261213-004204`.
- "The Launchpad (Apps) window goes away on a wheel scroll" (the user, 2026-12-09 and 2026-12-12; Spotlight aborted in
  AppKit's `PerfRegulatorStart`: `Failed to create performance regulator work interval (error 1)`, run `20261212-150620`).
  On macOS 26 AppKit asks for a `CA_CLIENT` work interval when a live scroll begins and aborts the process when it is
  refused. macOS 26.0's shipping kernel asks no privilege for that type (the 25A353 KDK's `kernel.development`,
  `work_interval_ctl`, CREATE2: type `0x30000000` and `WORK_INTERVAL_FLAG_UNRESTRICTED` skip `priv_check_cred`); the
  published xnu-12377.1.9 we build checks `PRIV_WORK_INTERVAL` for every type, and Sandbox's platform profile refuses it
  to any process without `com.apple.private.kernel.work-interval` (`beringia_privlog=1`, hosted patch 0069: "MAC policy
  Sandbox refuses privilege 1008", run `20261212-191556`). Hosted patch 0071 does as the shipping kernel (`3f2b985`);
  the e2e check `launchpad-scrolls` passes in run `20261212-194352` (Spotlight alive after four wheel notches). Whether
  the click of 2026-12-09 was the same abort is not known (nothing was kept from then).
- "On the customer entry, the first injected click ends at the lock screen" (runs `20261209-154006`, `20261209-154559`,
  `20261209-155152`). It was not the click and not a lock screen. WindowServer ended and launchd started a new one, which
  shows the login window: run `20261212-133626` (a click on the desktop changes nothing; `open -a Notes` ends WindowServer
  two seconds later with `Metal failed to build compute pipeline | function=compute_average_luma` and
  `OS_REASON_COREANIMATION`). CoreAnimation asks the Metal device with `newComputePipelineStateWithDescriptor:error:`;
  `XcmBackendDevice` did not answer that form, so `_MTLDevice`'s own method handed the request to Apple's compiler, which
  has nothing for our functions and returned nil. `7d79d21` answers every form of a pipeline state request
  (`tests/tools/test_metal_device_selectors.py`). Run `20261212-141217` on that commit: the same WindowServer process
  before and after a click, `open -a Notes` and a click in Notes; Notes runs; no such line in the log.

Removed from the table on 2026-12-07 because git or a run shows them fixed (or no longer the path in use):

- The Dock's icons, and applications hanging on iconservices (the Share-menu icons and TextEdit follow-ups are rows
  above): the Mesa patches (`216e7ff`); the baseline run
  `20261207-012709` passes `dock-icons` (4535 colours in the Dock's strip), `chrome-share-submenu` and
  `desktop-services-stable` (`e2e/result.txt:10`, `:13`, `:20`).
- The wallpaper's fallback colour: the same run passes `desktop-drawn` with 13836 colours (`e2e/result.txt:9`).
- remotemanagementd's crash loop: `tools/disk/framework-links.py` was in git (until migration step 6: the native image has the update's own links); the same run passes `no-crash-loops`
  (`e2e/result.txt:24`).
- Two agents spinning on a missing Bluetooth service: `crates/image/src/settings.rs`'s `SPIN_AGENTS` disables them; the same run
  counts 173 failed lookups in all (`no-bluetooth-spin`, `e2e/result.txt:21`).
- Linux's network stopping while XNU runs on several CPUs: `a70032d` moves the VMBus channels
  (`beringia boot:274-286`); the same run passes `vmbus-off-hosted-cpus` (`e2e/result.txt:3`). Its softirq
  follow-up is a row above.
- The display pipe presenting nothing (T13): display acceptance run `20261206-025613` shows 2099 of 2099 frames (its `gpud.log`).
- WindowServer too slow on the CPU Metal device: the GPU runs put WindowServer on the remote device instead
  (`beringia_metal=2`, row "Display smoothness" above).
- "60 frames per second at 1920x1080" and "some sites time out from WSL" are folded into the display smoothness and network rows.

Removed from the table on 2026-12-17:

- "A fresh install from the runtime package does not reach the login: the desktop stops after WindowServer": the boot
  had no DSMOS key. `beringia setup` had the key from the caller's environment (`BERINGIA_OSK_FILE`), nothing wrote
  it into the configuration, and `beringia start` then booted without it: the pager that decrypts Apple's protected
  programs waits for the key for good (a thread dump of run `20261217-091956`: loginwindow, `mds` and `sample` all
  in `apple_protect_pager_data_request` under `vm_fault_page`), so WindowServer draws and nothing logs in. Not the
  image (it logs in from the user's distribution, runq `20261217-085949-login-swap-image`), not the window (the
  correction of 2026-12-17 in that row), not the boot arguments, the kernel collection, the network or the
  framebuffer setting (one boot each). Fixed in `7db30be` and `28bb118`: `beringia desktop` refuses to boot without
  a key file and says how to set one, and setup's key step records the key it was given in a configuration that
  names none. On the test distribution with the new package: `beringia start` without a key fails in 0 s with that
  message; `beringia setup --only key.check` with the key in the environment wrote `paths.osk_file`; then two boots
  reached the desktop in 25.8 s and 12.7 s (runs `20261217-095404`, `20261217-095448`; login at 24.8 s and 11.7 s).
  The user's distribution on the same code: five boots, the desktop in 17.0 to 18.7 s (runs `20261217-094432` to
  `20261217-095124`). That setup re-runs its key step on an install that has the step's stamp and no key in the
  configuration (`28bb118`) is covered by its unit test only.
- "A dnsmasq can outlive its run and take the next boot's network": two causes found and closed. A desktop run that
  dies (or a `beringia start` that is killed) left its network up, and `beringia stop` printed `stopped` without
  looking: it now ends the run itself when the desktop's process is gone, takes the network down, and fails when
  macOS still runs (`ac45221`, `75c3d66`; run `20261217-094552`: the desktop killed with `kill -9`, `beringia stop`
  exit 0 in 7 s, no module, daemon, window or dnsmasq left). And `net up` now ends a dnsmasq of its own instance
  that is not in its pid file, and names one that belongs to another WSL distribution instead of failing later on
  the address (`aa5311e`; 2026-12-17: with the test distribution's run holding 192.168.77.1, `net up` in the user's
  distribution exited 1 with "192.168.77.1 is taken by a dnsmasq of another WSL distribution (a run there that did
  not stop): run 'beringia net down' there", and left that dnsmasq alone). Two desktops back to back start and stop
  clean (runs `20261217-094432`, `20261217-094511`), and the preflight no longer counts a zombie `beringia-gpud` as
  a running one (`5b785f0`; runq `20261217-045733` was refused by one).
