<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Current implementation issues and open work

An honest account of where Beringia stands, what is broken, and what is next. Every "reaches X" below names the run
directory (`$BERINGIA_WIN_DIR/runs/<id>/`, see [debugging.md](debugging.md)) that shows it. For the architecture, see
[architecture.md](architecture.md); for the plan, [plan.md](plan.md); for milestones, [../ROADMAP.md](../ROADMAP.md).
How the system got from `launchd` to WindowServer is recorded in
[research/m5-userspace-bringup.md](research/m5-userspace-bringup.md).

## Where things stand (2026-12-01)

**The hosted macOS 26 boots to the desktop** with the configuration in [usage.md](usage.md#running-the-desktop):

| What | Evidence |
|---|---|
| A local user (`beringia`, `tools/disk/gui-user.py`) logs in automatically; Finder's menu bar, Spotlight, Control Center and the clock are drawn; Dock, Finder and SystemUIServer run | runs `20261129-185759`, `20261129-201117`, `20261129-212332` (kernel clean) |
| Keyboard Setup Assistant no longer opens at login (BeringiaInput reports vendor 0x1209 / product 1 through `IOHIDDevice`'s identity methods; `hosted-settings.py` records it as ANSI) | run `20261129-201117` |
| Keyboard and pointer from Linux: the cursor follows injected moves, an app receives clicks and text, 102 of 102 keys arrive, 200 coalesced moves lose nothing | runs `20261129-132938`, `-133424`, `-134106`, `-135055` |
| A live viewer on WSLg (`tools/input/viewer.py`) | `viewer.py --bench`: 3.3 ms per frame |
| **The scroll wheel**: scroll records (type 3, 120ths of a notch) from `inject.py scroll` (the viewers forward their wheel too, not yet tried with a real one), through `host/input.c` to BeringiaInput's Wheel and AC Pan axes; 5 notches move a long page in Chrome by about ten 64-pixel rows, in the classic direction, and 5 back return it to its top | run `20261201-105147` at 1920x1080 (`e2e/scroll-*.png`, `chrome-scrolls`); run `20261201-103204` scrolled the other way (macOS's "natural" default, before `hosted-settings.py` wrote the setting into the localized user templates too) |
| **ssh into macOS**: Remote Login with a key (`tools/disk/remote-login.py`, `BERINGIA_SSH_KEY`); `ssh beringia@192.168.77.42 'uname -a; sw_vers'` from WSL answers in 0.65 s (Darwin 25.0.0, macOS 26.0 25A353) | runs `20261201-103204`, `20261201-105147` (`e2e/ssh.txt`, `ssh-into-macos`) |
| WindowServer composites application windows onto the screen (the VRAM-mapped path, `beringia_pci=1 beringia_accel=0`) | run `20261129-000838` |
| Metal for applications: `metaltest` blit and compute PASS on the CPU Metal device; Language Chooser draws its Metal background | run `20261129-171848` |
| Network: `en0` gets 192.168.77.42 by DHCP from Linux, pings the host and 1.1.1.1, resolves names, fetches `https://kernel.org` (200) | run `20261129-185216` |
| **Applications**: `open -a Terminal` and `open -a TextEdit` launch both and they open real on-screen windows (Terminal 877x499, TextEdit 603x509; in CGWindowList and in the framebuffer) | run `20261130-011526`; reproduced from a freshly built environment in run `20261201-031831` |
| **Google Chrome** 158 runs (`scripts/run/chrome-demo.sh`, [usage.md](usage.md#running-google-chrome)): it opens the offline test page, which shows user agent `Chrome/158 (Macintosh; Intel Mac OS X)`, platform `MacIntel`, 4 CPUs and a script running for minutes; it takes keyboard input, and it loads a real page from the internet (`https://www.baidu.com`, with its images and fonts, while XNU runs on 4 CPUs). The WSLg viewer showed it live on the Windows desktop at about 13 frames per second | runs `20261201-050757`, `20261201-054038` |

The kernel is a legacy prelinked kernel with **55 kexts**: the 50 Apple kexts in
[scripts/kc/full-system.kexts](../scripts/kc/full-system.kexts) (security, storage, APFS, SMC, DSMOS, serial, HID,
graphics, GPU wrangler, IOSurface, LiveFS, EndpointSecurity, networking) and Beringia's five, built together by
`scripts/kc/build-full.sh`.

## Open problems

| Problem | What is known | Next |
|---|---|---|
| ~~Icons are not rendered (Dock, System Settings)~~ | Fixed by xnulinux's Mesa patches (`gpu/cpu-metal/patches/mesa/`): in run `20261201-061639` the Dock shows its icons (4326 colours in its strip, `tests/e2e`), notifications show Chrome's icon, and Chrome's Share submenu has icons; iconservicesagent did not crash once (17 times in a row in run `20261201-054038`). Before: the OS cryptex merge had fixed the missing frameworks (run `20261130-074327`), and what remained was iconservicesagent crashing in lavapipe, which also logs `unable to find unknown slice ... in binary archive` | A few Share services' icons (Notes, Freeform, Reminders) are still blank: see what iconservicesagent logs for them |
| ~~The wallpaper is the fallback colour~~ | Fixed by the OS cryptex merge: the mid-screen region now shows 2332 distinct colours (the wallpaper image), up from a flat 1 (run `20261130-074327`) | — |
| **WindowServer on CPU Metal is too slow** | WindowServer's sandbox denies dynamic code generation, so llvmpipe cannot JIT there (`OutOfMemory(Host)` from the plugin); `tools/disk/sandbox-allow-jit.py` lifts that, but with one CPU the login did not finish in 200 s (run `20261129-190732`). The desktop configuration therefore leaves WindowServer on the VRAM path and gives Metal to applications only | Several CPUs (P6), a persistent shader cache; then try again |
| The welcome screen's "hello" lettering is missing | Language Chooser draws its background but not the animated lettering | Low priority: the desktop configuration skips Setup Assistant |
| Language Chooser shows no panel without Metal | With `beringia_metal=0` its two full-screen windows stay black (runs `20261128-234915`, `20261129-000123`) | Skipped by `gui-user.py` (Setup Assistant marked done) |
| Crash and exit loops | The `pkd` and `mobileassetd` loops are fixed by the OS cryptex merge (their frameworks are now on disk). `iconservicesagent` still restarts (14×) but only because its Metal icon rendering fails (see the icons row); `distnoted` agent restarts are not analysed yet | Analyse `distnoted`; fix the Metal icon path |
| ~~Two agents spin on a missing Bluetooth service~~ | In run `20261201-054038`, `ContextStoreAgent` and `tipsd` each made about 1.33 million failed lookups of `com.apple.server.bluetooth.general.xpc` (about 533,000 in five minutes; launchd logs each one). Fixed by disabling both for uid 501 in launchd's per-user overrides (`hosted-settings.py`, `launchd-disabled.py --user 501`, `/private/var/db/com.apple.xpc.launchd/disabled.501.plist`, which macOS 26's launchd reads: `launchctl print-disabled gui/501` lists both): in runs `20261201-103204` and `20261201-105147` the whole run had 381 and 204 such lookups (WindowServer at login, corespeechd 1), and the desktop, the Dock, Finder, iconservicesagent and Chrome were fine (`tests/e2e`: `no-bluetooth-spin`, `desktop-services-stable`, the Chrome checks). `remotemanagementd` still crashes (16 reports in that run; 14 in `20261201-054038`, each followed by launchd's throttling; `intents-helper` 6) | Look at remotemanagementd's crash reports |
| ~~Applications stop answering: iconservicesagent crashes and launchd throttles it~~ | Chrome's main thread hung (a spinning cursor; XNU and WindowServer fine, the CPUs idle) in run `20261201-054038`. Its last log entry, at 12:55:14, is building the Share menu and opening an XPC connection to `com.apple.iconservices`. iconservicesagent had crashed 17 times in a row with SIGSEGV while generating images on the CPU Metal device (each instance lived 1-4 s; ReportCrash wrote no report), and launchd had pushed its respawn out exponentially (10 s ... 320 s, then "Pushing respawn out by 636 seconds"), so the synchronous request waited for over ten minutes. TextEdit's freeze (run `20261130-011526`) is most likely the same: a window asks iconservices for its document icon | Fixed with the icons (row above): in run `20261201-061639` Chrome's File menu and Share submenu open at once (`tests/e2e`: `chrome-share-submenu`). TextEdit: try again |
| ~~The network stops while XNU runs on several CPUs~~ | Fixed for the VM: in run `20261201-050757` (4 hosted CPUs on Linux CPUs 1-4) Linux's own `eth0` stopped receiving altogether, also from the host, because Hyper-V had bound four of netvsc's VMBus channels to those CPUs, which run Linux's softirqs only between their stretches in XNU. `boot.sh` now moves every VMBus channel off the hosted CPUs before the modules load (recorded as `vmbus_moved=` in `meta.txt`); in runs `20261201-054038`, `061639` and `064340` the channels stayed off them | P6: a hosted CPU should still run Linux's pending softirqs soon enough, for whatever else lands on it |
| **New connections from WSL to the internet stop being answered during a run** | Runs `20261201-061639` and `064340`: a few minutes after macOS's network comes up, Linux's own new TCP connections to the internet (even to an IP address) get no answer for minutes at a time, then work again. At the same time the VM's `eth0` takes traffic from the Windows host (a connection from Windows to the VM's address worked), DNS works, connection tracking is nearly empty (287 of 262144), and a connection from WSL to the LAN router through the same Windows NAT answered in 9 ms. So the evidence points to the Windows host's path to the internet for WSL's NAT traffic (on this host it goes through a proxy's TUN adapter), not to the VM's network device. It happens only while macOS runs and recovers once XNU has stopped, so macOS's own traffic is the likely trigger; that is not measured yet | Measure macOS's own traffic while it happens (connections and DNS queries per second through `beringia0`); a run with the host's TUN adapter off as a control; meanwhile Chrome through a proxy (`--proxy-server`) is not affected |
| linux-apfs-rw oopses reading some compressed files | Twice on this host, in two earlier boots of the VM, reading a file from a mounted run image (`python3` at 1181 s, `sha256sum` at 74478 s of uptime) hit `BUG: kernel NULL pointer dereference` in `apfs_compress_file_read_block+0x235 [apfs]`, after `query failed for id ...` lookups on the same image. The oops kills the reading process and leaves the module in an unknown state; it is not Beringia's module, but `--image-patch`, `harvest.sh` and the image tools depend on it | Find the file and report it upstream with the image's compression type; meanwhile, after such an oops, end the WSL VM before the next run |
| **A hosted CPU that does not come back after the halt resets the VM** | Run `20261201-061639`: XNU halted through launchd's path, but one hosted CPU stayed in the foreign world ("cpu 1: still in the foreign world, waiting" every 10 s for three minutes, while rmmod waited in `bh_cpu_stop_all`). A kernel worker's TLB flush (`drain_vmap_area_work` → `flush_tlb_kernel_range` → `on_each_cpu`) sent that CPU an IPI it never took; the sender stalled, and with the fail-fast settings still on the RCU stall became a panic and the VM restarted (the watchdog recorded `vm-exited`). Runs `20261201-050757` and `20261201-054038` stopped cleanly with the same modules | `stop.sh` now puts the fail-fast settings back as soon as XNU has halted, before rmmod. The fix is a way to bring such a CPU back: an NMI (the NMI forwarding design of P6), and finding which halt path leaves a CPU with interrupts off |
| Some sites time out from WSL | From WSL, and so from macOS, some sites (GitHub, YouTube, example.com on this host) time out while others answer. The Windows host reaches them through a local proxy that WSL's NAT traffic does not pass, and the proxy does not accept connections from WSL. A reverse SOCKS proxy whose connections leave from Windows (Windows' `ssh.exe -R` into a private sshd in WSL) works: Chrome in macOS opened YouTube through it in run `20261201-064340` (YouTube then asks a datacenter exit address to sign in before it plays a video) | A host-network question, not Beringia's: use a site WSL reaches, or a proxy that WSL can reach, added to Chrome's flags (`--proxy-server=...`; `BERINGIA_CHROME_FLAGS` replaces the defaults, so give them too) |
| Not tried yet | `ssh` out of macOS, Screen Sharing, Safari | P5 and the applications step |

## Known limitations and deliberate bring-up choices

| Area | State |
|---|---|
| CPUs | **1 to 64 hosted CPUs** (`beringia_xnu.ko ncpus=`, `BERINGIA_NCPUS`; default 1). 1, 2 and 4 CPUs boot to the desktop kernel-clean; Dock and Finder start 99 s (1), 65 s (2) and 36 s (4) after launchd (runs `20261130-095123`, `-094131`, `-100229`). A 10-minute soak at 4 CPUs finished kernel-clean with no RCU stall or soft lockup (run `20261130-101342`). Open: NMIs are not forwarded, so a CPU stuck with interrupts off can be neither stopped nor sampled (the WSL kernel then panics on the RCU stall); the thread dump refuses to run with more than one CPU; once, while a secondary CPU hung during bring-up, the boot CPU took an IDT-gate #GP on the first interrupt after a 10 s interrupts-off wait (runs `20261130-090157`, `-091542`; gates and IDTR verified intact; not reproduced since). |
| Memory | **A fixed 7 GiB carve-out** (3 GiB below 4 GiB + 4 GiB above), reserved at WSL boot with `memmap=` and claimed by `beringia_host.ko carve=` (ADR 0001). The high part can now come from Linux per run instead (ADR 0007, `ram=`/`BERINGIA_RAM`: the CMA area from `cma=`, else `alloc_contig_pages`, the order of xnulinux's `fki_contig_alloc`), so it returns to Linux between runs. Implemented and built (2026-12-01), **not validated by a boot yet**; the `.wslconfig` change (`memmap=3G… cma=4G@0x400000000-0x500000000`) is the host's to make |
| System image | One APFS volume (role 0), not the System/Data/Preboot/VM container macOS expects; built by hand during M5 (`mkapfs` and linux-apfs-rw), not reproducible from this repository yet. Each run boots a 30 GB copy of a golden image (`scripts/run/disk-copy.sh`), with per-run changes applied by `experiment.sh --image-patch`: the CPU Metal bundle, `hosted-settings.py`, `gui-user.py`. No `SF_RESTRICTED` flags (hence `CSR_ALLOW_UNRESTRICTED_FS`); `/System/Volumes/Preboot` is a directory hidden from `statfs64` (patch 0039, `beringia_hide_preboot=1`). bluetoothd is disabled (no controller). |
| Code signing | `amfi_get_out_of_my_way=1` in the desktop configuration: the CPU Metal plugin's libraries are ad-hoc signed, and WindowServer and apps load them only without library validation. A self-written unsigned `/sbin/launchd` is still rejected ("platform binaries only"). No full-system static trust cache from the loader; patch 0029 remains as the no-image4 fallback. |
| kexts | A legacy prelinked kernel; kernelmanagerd cannot load the on-disk `SystemKernelExtensions.kc` (expected). BeringiaPlatform and its BeringiaCPU objects are linked into the kernel (no kexts). BeringiaSMC serves DSMOS only, with the key the user supplies (`BERINGIA_OSK_FILE`). |
| Display | 1280x800, one mode, through `/dev/beringia-fb`. The accelerator path (`beringia_accel=1`, a display pipe) is kept for a hardware Metal device later; WindowServer needs Metal on it. XNU runs under Linux's PAT, so the framebuffer's WC mappings are UC- (correct, slower than on hardware). |
| Input | One keyboard (US key positions) and one absolute pointer with buttons and a tilt wheel (scrolling in whole notches, vertical checked in a run, horizontal not yet; a touchpad's fractions add up in the kext). No pixel-precise scrolling, momentum or trackpad gestures. The wheel scrolls the classic way (natural scrolling off, `hosted-settings.py`). The native viewer's wheel (Wayland axis events from WSLg) is built but not yet exercised with a real Windows wheel: wheel events injected on the Windows side (`mouse_event`) did not reach the WSLg window. |
| Network | One link, NAT through Linux (`tools/net/beringia-net.sh`, run by hand or by `experiment.sh --do`); no bridging, no IPv6 routing/connectivity (a link-local `fe80::` address only). The WSL kernel has no `nft_ct`, so the NAT table has no connection-state rule. |
| kalloc_type | Degraded to size-based data zones (upstream LLVM has no `__builtin_xnu_type_summary`); no hang observed. |
| Block I/O | BeringiaDisk mounts APFS read-write, reports a volatile write cache; a flush is an `fsync` of the image on the host; force-unit-access writes are not honoured individually. |
| NMI / #MC | **Not forwarded yet**: in the foreign world they enter XNU's own handlers. |
| NVRAM | IODTNVRAM is a stub; IONVRAM is announced as ready. |
| Linux latency | While XNU runs with interrupts off, that Linux CPU takes no interrupts. Measure before SMP. |
| Host memory | Copying 30 GB images fills WSL's page cache, which Windows does not get back by itself. `.wslconfig` has `autoMemoryReclaim=dropCache`, and `experiment.sh` drops the cache after the copy and after the run. |

## Next steps, in order

1. The desktop: the Dock and a wallpaper; check that the screen stays unlocked past ten minutes (the no-sleep and
   no-screen-saver settings in `hosted-settings.py` run, run `20261129-212332`, but a long run has not been made).
2. Applications: Terminal and TextEdit, then Safari and Chrome. Safari and WebKit need the OS cryptex's content and
   the App cryptex, so this is also the start of P3.
3. The system image from this repository (P3): the hard-link repair, the overrides, the account and the settings as
   build steps; the whole OS cryptex; later a real APFS container (System, Data, Preboot, VM) with `SF_RESTRICTED`,
   so the Preboot hide and `CSR_ALLOW_UNRESTRICTED_FS` can go.
4. `ssh` out of macOS and Screen Sharing (`ssh` into it works); `beringia-net.sh` started with the run.
5. Several CPUs, NMI/#MC forwarding, then the 30-minute stress run (P6); the CLI, service and CI (P7).

## Important fixes during M5 and M7

| Problem | Root cause | Fix |
|---|---|---|
| launchd waited forever after the ignition banner | `hw.osenvironment` is released by `registerNVRAMController`, which the hosted NVRAM stub bypasses | hosted patch 0035: BeringiaPlatform calls `sysctl_unblock_osenvironment()` |
| launchd died with `EXC_BAD_ACCESS`, code `0xd 0` after ignition | Linux left **CR4.UMIP** set; macOS executes `sidt` in userspace in `__os_cpu_number`, which then raises #GP | `world_asm.S` clears CR4.UMIP on every foreign entry; `to_linux` restores Linux's saved CR4 unconditionally |
| softwareupdated panicked the kernel in `serializeProperties` | an `IOPlatformDevice` without a property table, made from the IODTNVRAM stub | patch 0045: BeringiaPlatform does not make a nub of the NVRAM service (0038 and 0044 were the earlier workarounds) |
| configd, opendirectoryd, remoted and kernelmanagerd blocked in `gethostuuid()` | x86 derives `IOPlatformUUID` from `/efi/platform/system-id` | the loader supplies `system-id`; patch 0041 publishes the UUID |
| XNU could write the host's RAM through its physmap | every physical page up to `phys_top` was mapped writable | hosted patch 0037: only the carve-outs are mapped |
| The shared cache was refused (`vnode is not SIP-protected`) | the loader set `csrActiveConfig` without `kBootArgsFlagCSRActiveConfig` | `0x6f` with the flag |
| CarbonCore aborted; then `cryptexd` aborted | `/System/Volumes/Preboot` is a plain directory on the root volume | patch 0039 hides it from `statfs64`; patch 0049 exempts `cryptexd` |
| WindowServer waited forever in `IOKitWaitQuiet()`; then exited after 86 ms | a serial dext needed `IOUserSerial`; `IOHIDSystem not found` | both in the prelinked kernel |
| powerd never ran (`timed`, `coreaudiod`, `apsd` failed) | 23 427 hard-linked file names lost in the image's extraction | `tools/disk/mtree.py --fix-hardlinks` |
| Only the cursor reached the screen | CoreDisplay's DisplayPipe needs a PCI GPU with an accelerator; but for a framebuffer whose class name is not Intel/AMD/NVDA/AppleParavirt it maps VRAM instead | `BeringiaPCI` (a virtual PCI GPU) with `beringia_accel=0`: WindowServer composites into the VRAM (run `20261129-000838`) |
| WindowServer refused the CPU Metal plugin | its libraries were unsigned | ad-hoc signatures and `@rpath` names at link time (`gpu/cpu-metal`) |
| Keyboard Setup Assistant opened at every login | `IOHIDDevice::start()` publishes the identity methods' values over properties set before it | `BeringiaInput` overrides `newVendorIDNumber()` and the other identity methods |
| `netif_rx` ran with interrupts off (found in review) | the host-call context has interrupts off, and `netif_rx` enables bottom halves | `bh_net_send` enables interrupts around it, as xnulinux does |

## Earlier host-stability fixes

| Problem | Root cause | Fix |
|---|---|---|
| The whole WSL VM wedged the first time XNU idled | The hosted LAPIC uses the xAPIC ops on a RAM page, so `is_x2apic == FALSE`. `lapic_configure()` → `lapic_reinit()` read the *real* `IA32_APIC_BASE`, saw the host's x2APIC mode and called `legacy_init()`, which disables the real local APIC and re-enables it in xAPIC mode. That CPU never received another interrupt; Linux stalled waiting for its IPIs. | XNU patch "never reprogram the host's local APIC" |
| XNU writes CPU state the world switch does not switch | `pat_init`/MTRRs (with CR0.CD + `wbinvd`), the AP trampoline at physical 0x2000 (host RAM), MCA banks, TSX/SRBDS MSRs, PMU fixed counters | XNU patch "leave the host's memory types, MCA banks, errata MSRs and PMU alone"; PCIDs disabled in code |
| A timer delivered by a forwarded interrupt was missed | `interrupt()` read the pending word before forwarding | read after forwarding, atomically |
| `kernel_bootstrap_thread` blocked forever in `ml_wait_max_cpus` | nobody called `ml_set_max_cpus` (normally the ACPI CPU interrupt controller) | BeringiaPlatform announces the host's CPU count |
| 2 × 30 s waits in `IOKitInitializeTime` | no IORTC, no IONVRAM | BeringiaPlatform publishes both; time of day from the host |
| `trust_cache_init` panic | no AppleImage4/AMFI in a bare kernel | bring-up stub (no trust caches) until the KC brings AMFI |
| idle wait of 4 s instead of 4 ms | unit error in `bh_idle` | fixed |
| boot-args with spaces lost | the kernel splits module parameters at spaces | `boot.sh` passes `boot_args="..."` |

## Safety nets now in place

- **State safety net** (`beringia_host.ko statecheck=1`, default, load-time only): after every exit from the foreign
  world, CR8, DR7, IA32_PAT, EFER, IA32_APIC_BASE, DEBUGCTL, MTRR_DEF_TYPE, MISC_ENABLE and the PMU controls are
  compared with their values at entry; differences are logged once and restored. A changed IA32_APIC_BASE, or an MSR
  that cannot be written back, ends the run. CR4 is restored by the switch itself on every exit (it clears UMIP for
  the foreign world); the net reports if the foreign kernel changed its own copy.
- **Restricted physmap**: only the carve-outs are mapped; an access to unrelated host RAM faults instead of silently
  corrupting it.
- **Self-test** covers sleeping inside a host call (`selftest_sleep`) and the safety net (`selftest_tamper`).
- **Thread dump** (`echo 1 > /sys/module/beringia_xnu/parameters/dump`), `tools/debug/symbolize.py`, and fatal
  userspace exception logging (hosted patch 0036); since patch 0047 also user stacks (`dump=NAME`, named with
  `tools/debug/dyldsym.py`) and user-memory peeks. macOS's own logs: `tools/debug/harvest.sh`.
- **One experiment at a time**: `scripts/run/experiment.sh` takes a lock, boots a fresh copy of the golden image,
  takes screenshots, runs timed actions (`--do`), stops the run in order (patch 0048) and keeps everything in the run
  directory; `tools/debug/run-files.sh` reads files from a run's image afterwards.
- **Run directories, host-side console log and the watchdog**: [debugging.md](debugging.md).
- **Host isolation tests**: `tests/host/` memcheck/fpcheck pass on a quiet host and detect deliberate corruption.

The 2026-11-27 audit of the M5 work, with every finding and what was done about it, is
[audit/2026-11-27-m5-session-audit.md](audit/2026-11-27-m5-session-audit.md); the display work is audited in
[audit/2026-11-28-p1-accelerator-audit.md](audit/2026-11-28-p1-accelerator-audit.md).
