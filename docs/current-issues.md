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
| **ssh with keys only**: with a key, `remote-login.py` turns sshd's password and keyboard-interactive logins off (a drop-in in `/etc/ssh/sshd_config.d/`, which macOS 26's `sshd_config` includes first); the key logs in, the test account's password is refused (`Permission denied (publickey)`) | runs `20261201-130437`, `20261201-211554` (`ssh-password-refused`) |
| **Safari** 26.0 from the App cryptex (`tools/disk/app-cryptex.sh`, `tools/disk/framework-links.py`, [usage.md](usage.md#safari-and-other-applications)): it opens a window, loads a page served from Linux on `beringia0` and runs its script (user agent `Version/26.0 Safari/605.1.15`), with WebKit's WebContent, Networking and GPU processes. An internet page stayed blank: macOS's TCP connections to every internet address, Chrome's too, stayed in `SYN_SENT` (Chrome had loaded Baidu earlier in the run), and in run `20261201-211554` Linux's own `curl` of Baidu timed out at the moment Safari tried it, the row on WSL's new connections below. Through the reverse SOCKS proxy (macOS's proxy set with `networksetup`) Safari loaded `www.baidu.com` | runs `20261201-130437` (`apps/safari-local.png`), `20261201-211554` (`safari-loads-page`), `20261201-233146` (`e2e/safari-proxy.png`) |
| **Windows folders in macOS** ([usage.md](usage.md#windows-folders-in-macos)): Samba on `beringia0` only (`tools/net/beringia-share.sh`, a per-run account and password), mounted at boot at `/Volumes/Desktop` by a LaunchDaemon (`tools/disk/windows-share.py`); smbfs in the prelinked kernel, started by the codeless `kexts/BeringiaSMB`. A file made on Windows reads in macOS, one written in macOS appears on Windows; 64 MB at 37.9 MB/s to macOS and 34.8 MB/s to Windows; Finder browses it. mds crashed 8 times once the share was mounted (it does on any volume that appears after the boot in this single-volume image, and also with Spotlight's `ExternalVolumesIgnore`: 6 times in run `20261202-001845`), and with the share mounted `nobrowse`: 10 times in 11 minutes in run `20261202-022914`, with launchd's pauses growing; Spotlight is down while a share is mounted. The fix is a real Data volume (P3) | runs `20261201-233146` (`windows-share`, `e2e/finder-share.png`), `20261202-001845`, `20261202-022914` (the full `chrome-desktop.sh`: 20 of 21, `no-crash-loops` failed on mds) |
| **Notes, Calculator, TextEdit and System Settings** open their windows (`open -a` over ssh; in WindowServer's window list and on screen; System Settings shows its General pane), with no crash report | runs `20261201-130437` (`apps/app-*.png`), `20261201-211554` (`apps-open`) |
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
| **macOS boot is much slower than before** (user-reported 2026-12-06; measured from the decoded logs) | Measured from 35 decoded unified logs (2026-12-04..06) and the 2026-12-06 guest `top`. WindowServer and loginwindow spawn 2.5-4.3 s after the first record in every run (unchanged). The Dock process (`com.apple.Dock.agent`) spawns at 41.0-60.5 s: 12-04 median 47.6 s (n=21), 12-05 median 53.4 s (n=13, all 1920x1080), 12-06 sample 52.6 s. The Dock's control extensions finish at 44-82 s (up to +34 s in the slow runs, after the Dock instead of before it). The slow runs do not spawn more jobs: Pearson r=0.007 between the count in [5,40] s and the Dock time, and 215-234 jobs before the Dock in the three deep-dived runs. Per job, `WILL_SPAWN->SPAWNED` is 1.8 ms median in all of them; what grows is the gap between consecutive `WILL_SPAWN`s (median 65 ms fast, 80-81 ms slow): launchd's serial login chain advances more slowly per job, rather than a process starting slower. No crash loops; no throttle correlation (12/35/2 events in fast/slow/current). Guest `top` during the 2026-12-06 P1 phase: 93% CPU busy (69% system), load ~70, 52 tasks stuck, iconservicesagent ~0.6 and kernel_task ~0.7 CPUs of 4. CPU saturation during login was the leading explanation before the login-window samples; the 2026-12-07 samples (run `20261206-114103`, diagnose: 18-51 s) show the top 12 processes at ~1.5 of 4 cores with ~24% U-state rows and loadavg ~14 — pcpu is not saturated, but the loadavg split (runnable vs blocked) is unresolved; see the verification-boot row. The startup progress UI itself is not crashing: `system/com.apple.InstallerProgress [100]` (the boot progress-bar process) runs from guest 5.75 s and exits `exit(0)` at 39.35 s (launchd: `exited due to exit(0), ran for 33598ms`, `internal event: EXITED, code = 0`; the `process exited in a dirty state` line launchd also writes for ordinary daemons such as the audio driver service). After it exits, WindowServer's root window is black with only the cursor until the Dock/desktop draw (guest 52.6/78.7 s) — the user's "black screen with a pointer". A 1 s viewer-window capture through one boot (run `20261206-051022`; Windows-side `CopyFromScreen` of the viewer's client area, kept topmost; dir `C:\Users\solar\xnu-work\boot-visual\20261206-051022`) gives the customer-visible timeline. Run start 05:10:24; the viewer window appears 05:10:29 on a dark progress screen (bar fill grows 4->8 px). The light-grey Apple-logo screen appears at 05:10:46 (+22 s) with its bar frozen at 9/533 px of the track (~2-8% filled). At 05:10:53 (+29 s) the bar is gone and the screen is fully black (no pointer) for 42 s; from 05:11:35 the WindowServer root shows with only the cursor for ~43 s; the desktop appears ~05:12:18 (+114 s), with the ScreenCaptureKit consent alert for capture-probe on screen at 05:12:21. `/dev/beringia-fb` is a stale source after the display handoff (60/120/180 s screenshots byte-identical), so boot timing must be taken from the viewer window, not the fb. The guest's own boot UI (`InstallerProgress`, guest 5.75-39.35 s) draws while the viewer shows black: its frames never reach the viewer. A second boot captured `/dev/beringia-fb` once a second as well (run `20261206-052329`): the bar advances 1→12 px over guest ~3-12 s while the pipe still copies frames into the framebuffer; at 05:23:46 the display ring opens (the pipe's own trace: `display ring open: 47 sent ... 46 shown`) and the pipe stops copying — the framebuffer freezes at the light-grey Apple screen with the bar at 12 px and stays byte-identical through 05:28:03; the viewer's link attaches at 05:23:52 and shows the ring's surface, which is black. In between, the guest log's display-configuration pass (loginwindow `MirrorDisplays`, `colorsync.displayservices`, `AmbientDisplayAgent`, guest 14-17 s) runs. ROOT CAUSE: the boot progress UI (`InstallerProgress`, rendered through the remote Metal device) reaches the framebuffer through the pipe's copy until the display ring opens; the display reconfiguration right after recreates the surface, and the boot UI's frames never reach either output again — the ring carries only the blank desktop surface until the login session composites the desktop (guest ~50-90 s). The bar's freeze and the black window are one event | A/B did not observe a change from the display-configuration agents, but the suppression is unverified: with `MirrorDisplays` and `displaypolicyd` disabled in the run image (run `20261206-055002`, `display=stable`), the oracle still fails (blank 72 s) and the presented-surface timeline is unchanged (`sid 2` once at guest 14.5 s, `2->3` at 16.3 s, `3->5` at 18.4 s). The run has no guest userspace log and no `launchctl print-disabled` record, so if launchd ignored the overrides the null is uninformative; the surface switch is provisionally inside WindowServer/CoreDisplay's display setup (guest ~14-16.5 s). To prove the exclusion, record `launchctl print-disabled system|gui/501` in the guest on the next stable boot. Next: make the WindowServer's display surface continuous from boot — the DisplaySurfacePool path was tried (run `20261206-062759`, `P1_COREDISPLAY=iop`; the prefs are verified written by `experiment.log`) and did not give continuity: `sid 2` is still presented once (guest 18.9 s), `2->3` at 20.0 s, `3->5` at 24.2 s, blank 87 s; the per-frame viewer dump (`BERINGIA_VIEWER_DUMP`) is in place. The verification boots (runs `20261206-113855`/`114103`) recorded the offline breadcrumbs, but the 2026-12-07 audit showed they are NOT the decision: `CGXConstructVirtualFramebuffer` runs inside `setup_virtual_framebuffers()` BEFORE `CGXOnlineEnabledHardwareDisplayDevices()` is counted, so `Setting offline display 0x00000000 main` is virtual-set construction, not a hardware-offline verdict; and every CoreDisplay connect gets a fresh zeroed record in `IOFramebufferServerOpen`, so our 2 s probe open cannot latch the online byte. In the same boot WindowServer submits type-4 transactions and the ring presents 38/38 shown, so the pipe is alive; the shutdown `FindDisplayPipeForService` miss happens after the map teardown. Next: measure `conn+0x9c`/`IODisplayForFramebuffer` and `CGXSetDisplaySet`/`ROInfo+0x128` at registration, and trace the DisplaySurfacePool lifecycle (sid 2's use count/destructor/reuse) across the display reconfiguration; verify each boot with `tests/gpu/boot_ui_check.py --boot-window 30` over `scripts/run/boot-visual.sh` (short runs take ~90 s). Login: pcpu is not saturated (top 12 ~1.5 of 4 cores over 18-51 s), ~24% of the top rows are U-state and loadavg ~14 — the loadavg split is unresolved; next a sample/spindump at the stall window (including lsd's full core), before any vCPU conclusion. Shorten the login-session handoff (guest Dock/desktop 52.6/78.7 s). Sample `top` in the guest during the login window (5-60 s) on a quiet host, and A/B the current P1 configuration against (a) no probe agents before login, (b) 1280x800 against 1920x1080, (c) VRAM path against CPU Metal; correlate each job's `SPAWNED`->next-`WILL_SPAWN` gap with that sample. Sources: the run console, the decoded unified log, `experiment.sh` timestamps, the run directories' `fb-*.png`, the viewer-window capture and its `summary.txt`, the framebuffer series |
| **The display pipe presents nothing (T13)** | With `beringia_accel=1 beringia_metal=2` the pipe is created with `DisplayPipeSupported`/`TransactionsSupported` and WindowServer opens `IOAccelDisplayPipeUserClient2` (type 4, opens #1–#3); the AGDC answers 0x921 and 0x711, so IOPresentment builds its device array (runs `20261202-135401`/`172253` still logged "capabilities with no devices"). Run `20261203-113315`, the T13 trial with the 0x3 (`kAGDCFramebufferInfo`, GET/SET answered) and 0x980 answers and the corrected 0x711 type-2 block, still logs `transaction_begin` 0 and `pipe: 0 windows with presents`: `copyCapabilities` is the pipe's only step, and the pipe is otherwise active with its VBL registered. CoreDisplay's unified log shows it creates FB 1 of 1 and sets 1920x1080 on the framebuffer (`IOFBSetDisplayModeAndDepth`, fbRegID 0x100000135), maps display 0 to 0x13800040, and marks display 0x0 offline in `AddCGXDisplayDeviceToDeviceList`/`setup_virtual_framebuffers` (02:33:56–02:34:00) — the offline messages appear in every boot, with or without a pipe, so they do not by themselves say why the pipe gets no transaction; at shutdown `CGXShutdownDisplays` logs "Unable to find display pipe for IOFB service / regID: 0xaa03 / 0x100000135" (02:41:50), after the pipe teardown. WindowServer's type-0 (`newSurface`, three opens) and type-2 (`new2DContext`, one open) requests fail in this run, as they do on AppleParavirtGPU, so neither is established as the gate. Pipe drag 3.4 fps vs 11.7 fps on the CPU path (run `20261202-142305`); 0x2001, 0x925 and 0x40 match AppleParavirtGPU's unsupported behavior. Run `20261203-133128` (T13 trial with `IOFBDependentID` = the framebuffer's registry ID `0x100000132` and `IOFBDependentIndex` 0 published as AppleParavirtFramebuffer does; provider BeringiaGPU `0x100000130`) changed nothing: AppleDisplay attaches and CoreDisplay sets mode 1920x1080 on fbRegID `0x100000132`, but it still marks display 0x0 offline and the pipe logs `transaction_begin` 0 and `0 windows with presents`; kernel clean, 0 crash reports, drag 3.4 fps | The display-online decision is still open: the offline breadcrumbs are virtual-set construction before the hardware-online count, and the online byte's value at registration is unmeasured; the dependent-ID association is ruled out as the gate. Type 2 is now served by default (`Beringia2DUserClient`, a plain `IOUserClient` that logs and refuses each method): run `20261203-143506` has `WindowServer open #1 type 2 -> 0` and live output, but the pipe's 10 s counters stayed all 0 through 713 s (`last txn 0, presents 0`) — the open is necessary, not sufficient. Publishing `AppleParavirtFramebuffer` = true on the IOFB service (`beringia_fbident`, default on) changed nothing (run `20261203-150710`; AppleParavirtGPU never publishes that property, the string is only its MetaClass name). Next: display-pipe discovery — CoreDisplay's `DisplayPipeForService`/`FindDisplayPipeForService` does not associate the IOFB service with the pipe (the shutdown "Unable to find display pipe for IOFB service / regID … / 0x100000132" is the same with and without the type-2 open). The pipe and machine now log their registry identity, provider chain and the `IOAccelTypes`/`IOAccelIndex` properties the base publishes on the framebuffer; `beringia_2dprobe=0` and `beringia_fbident=0` restore the old behaviour for A/B. Runs `20261203-154953` and `20261203-162207` instrumented the connect-change: the second raise lands after the userspace mode set and WindowServer's `'chng'`/`'cena'` probes complete, but the counters stay 0. The framebuffer is online from the early open (kernel task, 6626.66 s) and creates the IODisplayConnect then; `IOFramebuffer::open` sends the mode-change and online-change (`kIOFBNotifyOnlineChange`) notifications only while the online byte differs from the last-notified byte, and the early open latches that byte with no client listening, so CoreDisplay never learns of the online state. `beringia_fbnotify` (default on) re-delivers both notifications after the userspace mode set. Run `20261203-164010` fired all three (`online notification 1/2/3: online 1, last notified 1` at 7727.59, 7737.59, 7771.16 s): no effect, counters all 0, presents 0, kernel clean. The first wall↔uptime correlation (device before pipe) was wrong: re-anchored on the driver's `setDisplayMode` trace, run `20261203-170530` (t13m) has the pipe's type-4 open and `copyCapabilities` at console 9240.448, ~1.7 s before `AddCGXDisplayDeviceToDeviceList` at 08:05:54.680, and the device still logs offline with counters 0 (drag 3.5 fps, kernel clean). Creation order is not the gate. t13m also tried `beringia_fbmode0` (answer the early `Setting mode 0x0` probe as the current mode): the driver's trace shows the early setup calls mode 1 only; `IOFramebuffer::doSetDisplayMode` treats mode 0 as "set no mode" and never calls the driver, so the change was inert and is reverted. Run `20261203-165423` (t13l) destroyed/recreated the IODisplayConnect nubs 5 s after the mode set (`beringia_fbreconnect=1`): `makeDisplayConnects -> 1` at 8581.07 s but counters still 0, presents 0, drag 3.5 fps, kernel clean, no `CGXDisplaysWillReconfigure`, no new `AddCGXDisplayDeviceToDeviceList`, and no IODisplay re-attach — WindowServer ignores in-kernel nub recreation; the 2026-12-07 audit downgraded the earlier reading: the offline breadcrumbs are virtual-set construction before the hardware-online count, and in the same verification boot WindowServer submits type-4 transactions with 38/38 presents shown, while the shutdown `FindDisplayPipeForService` miss happens after the map teardown — see docs/research/2026-12-07-display-association-boot.md and docs/research/2026-12-07-problem-audit.md |
| The welcome screen's "hello" lettering is missing | Language Chooser draws its background but not the animated lettering | Low priority: the desktop configuration skips Setup Assistant |
| Language Chooser shows no panel without Metal | With `beringia_metal=0` its two full-screen windows stay black (runs `20261128-234915`, `20261129-000123`) | Skipped by `gui-user.py` (Setup Assistant marked done) |
| **mds crash-loops whenever a volume is mounted after the boot** | With a Windows folder mounted, mds asserts each time it starts: "Trying to init dev_t ... (the new volume)", "Couldn't create MDSDisk for boot data disk. isROSP:0" (whyFail -3), "Created volume ... local:0", then `*** Assertion failure in ..., MDSDiskStorePolicy.m:608` and SIGSEGV; launchd restarts it with growing pauses (160, 320, 640 s by the end): 10 asserts in 11 minutes (run `20261202-022914`), 8 and 6 crash reports in runs `20261201-233146`, `20261202-001845`. Without a later mount there is none. mds's `__TEXT` is DSMOS-protected (`SG_PROTECTED_VERSION_1`), so its code is not read here; what it wants is inferred: "the boot data disk" is the Data volume of the boot volume group, which the single-volume image (`BeringiaSystem`, APFS role 0, no group) does not have. Tried without effect: Spotlight's `ExternalVolumesIgnore` (mds logs that it read it, then asserts), mounting the share `nobrowse`. Being tried: the volume's role set to Data on the run's disk (job `20261202-024912-apps-674187`) | The image as a proper container (System, Data, Preboot, VM; [adr/0011-apfs-container-image.md](adr/0011-apfs-container-image.md), T22). Until then `tests/e2e` reports it as `KNOWN mds-crash-loop` when a share was mounted, and `BERINGIA_SHARES=none` keeps Spotlight up |
| Crash and exit loops | The `pkd` and `mobileassetd` loops are fixed by the OS cryptex merge (their frameworks are now on disk). `iconservicesagent` still restarts (14×) but only because its Metal icon rendering fails (see the icons row); `distnoted` agent restarts are not analysed yet | Analyse `distnoted`; fix the Metal icon path |
| ~~remotemanagementd crashes about 15 times a run~~ | Every crash report (runs `20261201-105147`, `-115920`) is the same abort 0.13 s after launch, as `_rmd`, when dasd starts its `com.apple.remotemanagement.on-reboot` task about 150 s after the boot: `NSInvalidArgumentException`, `-[__NSArrayM insertObject:atIndex:]: object cannot be nil`. Its `main` loads its schema plug-ins, whose search paths start with `[[NSBundle bundleForClass:SFSafariCredentialStore] URLForResource:@"XPCServices" withExtension:nil]` (disassembly of `remotemanagementd`). That was nil: the OS cryptex's frameworks were merged into `system.cryptex.img` without a single symlink, so SafariFoundation and 24 others (WebKit, JavaScriptCore, Safari's) had `Versions/A` but no `Versions/Current`, `Resources` or `XPCServices` links, and CFBundle found nothing in them. Fixed by `tools/disk/framework-links.py` on each run's copy (`chrome-demo.sh`): remotemanagementd ran once and stayed up, and the run wrote no crash report at all; run `20261201-211554` none either (`no-crash-loops`; only a `.diag` of STExtractionService and the shutdown-stall report) | runs `20261201-130437`, `20261201-211554`; the links belong in the image builder (P3) |
| ~~Two agents spin on a missing Bluetooth service~~ | In run `20261201-054038`, `ContextStoreAgent` and `tipsd` each made about 1.33 million failed lookups of `com.apple.server.bluetooth.general.xpc` (about 533,000 in five minutes; launchd logs each one). Fixed by disabling both for uid 501 in launchd's per-user overrides (`hosted-settings.py`, `launchd-disabled.py --user 501`, `/private/var/db/com.apple.xpc.launchd/disabled.501.plist`, which macOS 26's launchd reads: `launchctl print-disabled gui/501` lists both): in runs `20261201-103204` and `20261201-105147` the whole run had 381 and 204 such lookups (WindowServer at login, corespeechd 1), and the desktop, the Dock, Finder, iconservicesagent and Chrome were fine (`tests/e2e`: `no-bluetooth-spin`, `desktop-services-stable`, the Chrome checks). `remotemanagementd` still crashes (16 reports in that run; 14 in `20261201-054038`, each followed by launchd's throttling; `intents-helper` 6) | Look at remotemanagementd's crash reports |
| ~~Applications stop answering: iconservicesagent crashes and launchd throttles it~~ | Chrome's main thread hung (a spinning cursor; XNU and WindowServer fine, the CPUs idle) in run `20261201-054038`. Its last log entry, at 12:55:14, is building the Share menu and opening an XPC connection to `com.apple.iconservices`. iconservicesagent had crashed 17 times in a row with SIGSEGV while generating images on the CPU Metal device (each instance lived 1-4 s; ReportCrash wrote no report), and launchd had pushed its respawn out exponentially (10 s ... 320 s, then "Pushing respawn out by 636 seconds"), so the synchronous request waited for over ten minutes. TextEdit's freeze (run `20261130-011526`) is most likely the same: a window asks iconservices for its document icon | Fixed with the icons (row above): in run `20261201-061639` Chrome's File menu and Share submenu open at once (`tests/e2e`: `chrome-share-submenu`). TextEdit: try again |
| ~~The network stops while XNU runs on several CPUs~~ | Fixed for the VM: in run `20261201-050757` (4 hosted CPUs on Linux CPUs 1-4) Linux's own `eth0` stopped receiving altogether, also from the host, because Hyper-V had bound four of netvsc's VMBus channels to those CPUs, which run Linux's softirqs only between their stretches in XNU. `boot.sh` now moves every VMBus channel off the hosted CPUs before the modules load (recorded as `vmbus_moved=` in `meta.txt`); in runs `20261201-054038`, `061639` and `064340` the channels stayed off them | P6: a hosted CPU should still run Linux's pending softirqs soon enough, for whatever else lands on it |
| **New connections from WSL to the internet stop being answered during a run** | Runs `20261201-061639` and `064340`: a few minutes after macOS's network comes up, Linux's own new TCP connections to the internet (even to an IP address) get no answer for minutes at a time, then work again. At the same time the VM's `eth0` takes traffic from the Windows host (a connection from Windows to the VM's address worked), DNS works, connection tracking is nearly empty (287 of 262144), and a connection from WSL to the LAN router through the same Windows NAT answered in 9 ms. So the evidence points to the Windows host's path to the internet for WSL's NAT traffic (on this host it goes through a proxy's TUN adapter), not to the VM's network device. It happens only while macOS runs and recovers once XNU has stopped, so macOS's own traffic is the likely trigger; that is not measured yet | Measure macOS's own traffic while it happens (connections and DNS queries per second through `beringia0`); a run with the host's TUN adapter off as a control; meanwhile Chrome through a proxy (`--proxy-server`) is not affected |
| linux-apfs-rw oopses reading some compressed files | Twice on this host, in two earlier boots of the VM, reading a file from a mounted run image (`python3` at 1181 s, `sha256sum` at 74478 s of uptime) hit `BUG: kernel NULL pointer dereference` in `apfs_compress_file_read_block+0x235 [apfs]`, after `query failed for id ...` lookups on the same image. The oops kills the reading process and leaves the module in an unknown state; it is not Beringia's module, but `--image-patch`, `harvest.sh` and the image tools depend on it | Find the file and report it upstream with the image's compression type; meanwhile, after such an oops, end the WSL VM before the next run |
| A hosted CPU that did not come back after the halt reset the VM (mechanism fixed; the natural failure not reproduced) | Run `20261201-061639`: after XNU's halt (launchd's path) rmmod waited in `bh_cpu_stop_all` ("cpu 1: still in the foreign world, waiting" every 10 s), a TLB flush to Linux CPU 2 never completed, and the RCU stall reset the VM. But hosted CPU 1 had left the foreign world: dmesg has "cpu 1: left the foreign world (-4096)" 54 µs after the halt, the same line never reached the trace file, and RCU did not report CPU 2 itself (it was idle in Linux). The most likely cause (inferred from this one failure): after the halt every host call returned `BH_ABORT` at once, also a `FORWARD_IRQ`, so Linux's handler never ran and never sent the EOI. That vector (most likely 0xfb, the kick IPI, which CPUs 1-3 were forwarding just before) stayed in service in Linux CPU 2's local APIC, so the CPU took no interrupt of its class or below again: none at all. The CPU thread then fell asleep in `bh_log`'s trace write and was never woken. Runs `050757` and `054038` stopped cleanly only because no CPU happened to forward an IPI as its first host call after the halt | Handled three ways. The loader forwards every vector before it ends a CPU's run (`ldr_forward`). When a CPU leaves the foreign world the host hands any vector still in service to Linux's handler, which sends the EOI, and logs it (an EOI alone is not enough: run `20261201-111713` dropped a timer interrupt, the EOI freed the APIC, but that CPU's next timer interrupt was never programmed, its RCU callbacks stopped and `rmmod beringia_host` hung in `rcu_barrier`). Once the stop is asked, every host call ends the CPU's run; a CPU that stays in XNU without a host call for 5 s (`beringia_host.ko recall_secs`) is sent NMIs: XNU's NMI handler forwards the NMI, and the loader ends the run on that CPU. NMIs go to no CPU that still makes host calls or is in Linux, because one that lands in a world switch can kill the CPU or reset the VM ([debugging.md](debugging.md#stopping-a-run), with what the recall cannot do). Reproduced with the debug knobs `debug_halt_spin`, `debug_halt_drop` and `debug_halt_calls` (run `20261201-134702`: the recall by one NMI, the re-delivery, and a CPU that kept making host calls with interrupts off left at the stop with no NMI; earlier runs `111713`, `114455`, `125635`); a normal run stops cleanly with no vector left and no NMI (run `20261201-135002`; `tests/e2e` passed clean-halt, modules-unloaded and linux-log-clean on the previous code, run `114739`). Open: in run `111713` the recalled CPU also had vector 0x20 in service from before the halt, which no Linux path should leave; the re-delivery covers it, and its log line will show whether it comes back |
| A WSL hang at the end of a ring run (once) | In run `20261202-125610` (`gpu/dxg/scripts/ring-run.sh --expect-open` with `beringia-gpud`) the Windows watchdog's probes went unanswered three times and it shut WSL down, while Linux was running (a job's logger in it wrote every 10 s throughout) and the run halted and unloaded cleanly. The hosted CPUs were idle (`ml_set_interrupts_enabled` in `machine_idle`), with the usual stream of forwarded kicks (vector 0xfb, `bh_kick`'s `smp_call_function_single_async`), as in the ring runs that passed and in batch 6's. Once in four ring runs; the cause is not known. A candidate load: every ring run writes about 1.3 GB of console log to `/mnt/c` | Reduce the console log of ring runs; see whether it happens again |
| Some sites time out from WSL | From WSL, and so from macOS, some sites (GitHub, YouTube, example.com on this host) time out while others answer. The Windows host reaches them through a local proxy that WSL's NAT traffic does not pass, and the proxy does not accept connections from WSL. A reverse SOCKS proxy whose connections leave from Windows (Windows' `ssh.exe -R` into a private sshd in WSL) works: Chrome in macOS opened YouTube through it in run `20261201-064340` (YouTube then asks a datacenter exit address to sign in before it plays a video) | A host-network question, not Beringia's: use a site WSL reaches, or a proxy that WSL can reach, added to Chrome's flags (`--proxy-server=...`; `BERINGIA_CHROME_FLAGS` replaces the defaults, so give them too) |
| **60 frames per second at 1920x1080** | Measured (below, [Performance](#performance)): macOS itself makes 7-30 new frames a second while a window is dragged or Chrome scrolls, with all four hosted CPUs 88-97% busy, and the viewer presents what it makes. iconservicesagent takes 1.2-1.9 CPUs for minutes after every boot (icon caches on the CPU Metal device, fresh image), WindowServer 1.4-1.8 CPUs while dragging. The VBL is in, on by default only with the display pipe: on the VRAM path it bought nothing, and in two of three runs with it Chrome scrolled at half the rate. Since hosted patch 0063 XNU maps the framebuffer write-back (a copy-back mapping's stores 5.6-7.3 GB/s instead of 0.12), but with the copy-back flag macOS made no more frames (drag 20, scroll 30): WindowServer's compositing is CPU-bound, so the flag stays off. Neither VBL grid halved the scroll this time (one run each). Icon caches installed into a run's copy are thrown away and rebuilt (`tools/disk/icon-caches.sh`, run `20261202-000410`). 6 and 8 hosted CPUs made Chrome slower than 4 (scroll 11-16 against 31 a second, Page Down 95-134 ms against 50), with the CPUs less busy; an idle hosted CPU does give its Linux CPU back (2.8-4.4% busy once macOS is quiet; T17) | The icon store with the LaunchServices database it was built against, or one copy of the golden image booted once and used as the image every run copies, then the copy-back flag measured again with the CPUs free (readers not flushing); fewer host calls and an idle CPU's wakeup made cheaper (polling, `idle_poll_us`, helped 8 CPUs but hurt 4) before more than 4 hosted CPUs can help; WindowServer and Chrome on the GPU (ADR 0008) |
| Not tried yet | `ssh` out of macOS, Screen Sharing; Safari on an internet page without the proxy while WSL's new connections are answered | P5 and the applications step |

## Performance

Measured with `tools/perf` ([usage.md](usage.md#measuring-the-display)) on the Chrome demo at 1920x1080 with 4 hosted
CPUs on an i5-13600KF under WSL2: `tools/perf/chrome-set.sh` as an experiment action 250 s after the modules load.
Rates are **updates** a second (runs of looks that saw a change), changed looks in brackets, and the hosted CPUs' mean
busy share; latencies are median / p90 from the input's write to the first changed pixel. These runs came before
fbperf's row estimate: a frame still being written shows in two looks, so changed looks overcount, and frames written
back to back with no unchanged look between them merge into one update, so updates can undercount; macOS's frames lie
between the two (the median gap between changed looks, 29-133 ms here, says most frames were apart).

| measurement | before: no VBL (`102023`) | VBL (`110216`) | VBL, with `top` (`112742`) | VBL + copy-back flag (`110937`) | no VBL, final kext, with `top` (`113514`) |
|---|---|---|---|---|---|
| idle (the page's 1 Hz ticker) | 1.1/s (1.2) | 7.8/s (8.0), CPUs 61% | 7.9/s (8.0), CPUs 81% | 4.9/s (5.0), CPUs 57% | 7.5/s (7.5), CPUs 72% |
| drag Chrome's window, pointer at 120 Hz | 19.0/s (33.5) | 19.3/s (31.3), CPUs 93% | 18.9/s (31.7), CPUs 94% | **7.3/s** (11.7), CPUs 95% | 18.3/s (30.8), CPUs 90% |
| scroll: Page Down 8 a second | 29.5/s (47.7) | **15.4/s** (23.8), CPUs 92% | **14.6/s** (22.3), CPUs 94% | 30.4/s (47.8), CPUs 88% | 29.8/s (46.3), CPUs 90% |
| drag again on the long page, the native viewer presenting | - | 7.0/s (11.3); viewer 7.2 fps | 6.8/s (11.5); viewer 7.1 fps | 7.2/s (12.0) | 6.8/s (11.2); viewer 7.2 fps |
| pointer move to the cursor's pixels | 18.6 / 25.9 ms | 15.1 / 22.9 ms | 16.4 / 26.2 ms | 17.5 / 39.2 ms | 15.2 / 23.8 ms |
| Page Down / Page Up to the page's pixels | 50.3 / 70.2 ms | 79.8 / 98.5 ms | 80.3 / 92.8 ms | 49.9 / 55.0 ms | 83.6 / 135.4 ms |
| click on Chrome's File menu / Escape to the menu's pixels | 77.0 / 98.2 ms | 77.5 / 106.0 ms | 78.0 / 107.5 ms | 81.3 / 104.9 ms | 70.7 / 102.2 ms |

(Runs `20261201-...`; `tools/perf/summary.py RUN_DIR...` prints this table from the runs' `perf/perf.jsonl`. The
control run's shutdown hung, a hosted CPU's Linux CPU in a soft lockup, and the watchdog reset the VM; its numbers were
written before.)

- **The CPUs are the limit.** During every drag and scroll all four hosted CPUs were 88-97% busy, and 47-84% busy with
  nothing driven. `top` inside macOS through the whole measurement (`tools/perf/macos-top.sh`, run `20261201-112742`,
  `tools/perf/topsum.py`): **iconservicesagent used 120-186% CPU without a break** (mean 156%, four minutes of CPU
  time by 250 s): every run boots a fresh copy of the golden image, so it builds its icon caches again, on the CPU
  Metal device. **WindowServer** used 20-50% with nothing moving and **140-177% while a window was dragged** (about
  90 ms of CPU a frame at 19 frames a second), and the CPUs' system time rose from 20-30% to 50%; Chrome 10-40%,
  trustd up to 30%, kernel_task about 10%. Within a configuration drag and scroll agreed within about 5% (drag
  18.3-19.3 without the copy-back flag; scroll 29.5-29.8 in the two runs without the VBL, 14.6-15.4 in two of the three
  with it); idle did not (1.1 to 7.9 updates a second, with the background load of the moment).
- **The viewer presented as many frames as macOS made**: 7.1-7.2 a second while macOS made 6.8-7.2 updates (the same
  10 s, on the long page); with a generated source it reaches WSLg's 59-60. No run measured the long page with the
  viewer off, so whether its own load slowed macOS there is not known.
- **The VBL** (BeringiaFramebuffer, 2026-12-01) works: IOFramebuffer registers its handler, the timer delivers
  60 Hz until WindowServer's shared memory exists (VBL 512 before the first disable), then IOFramebuffer's VBL
  throttling (on by default) enables it for one VBL about every five seconds, to re-anchor the VBL time it keeps in
  the shared memory WindowServer maps. IOFramebuffer computes the VBL period from the mode's timing with or without
  the interrupt (IOGraphics `setVBLTiming`). On the VRAM path it bought nothing (drag 18.9-19.3 against 18.3-19.0
  without), and **in two of the three runs with it Chrome scrolled at half the rate** (14.6 and 15.4 frames a second
  against 29.5 and 29.8 in the two runs without; the third run with it, which also had the copy-back flag, scrolled at
  30.4): possibly a phase effect, Chrome's frames missing every other composite, not measured. So the VBL is on by
  default only with the display pipe (`beringia_pci=1` and `beringia_accel` not 0), for its transactions; on the VRAM
  path `beringia_vbl=1` turns it on. The pipe's VBL is built but not exercised: nothing presents through the pipe
  until WindowServer runs on Metal. The timer's grid anchored at absolute time 0 was tried since (below): the halving
  did not come back with either grid.
- **The copy-back flag made drags slower** (7.3 frames a second against about 19, one run): CoreDisplay, told the VRAM
  may be cached, probably reads it back, at uncached speed (below). It is off by default; `beringia_fbcache=1` sets it.
  With the framebuffer write-back (below) the flag no longer slows drags.
- **The framebuffer is uncached in XNU**, whatever a mapping asks for: `beringia_fbbench=1` measured 182-193 MB/s
  writes and 49-93 MB/s reads through a copy-back mapping, the same as write-combining (82-194 / 100-113) and
  uncached (147-181 / 52-101), with 8-byte stores and loads, against 4823 MB/s writes on RAM XNU manages (runs
  `20261201-110216`, `-110937`, `-112742`; its 16562 MB/s reads re-read the 4 MB just written, from the cache, so they
  overstate what reads of a cacheable framebuffer from memory would give). XNU's pmap (`pmap_get_cache_attributes`) maps every page
  outside its managed RAM uncached, and the loader puts the framebuffer outside it. CoreDisplay maps the VRAM
  copy-back when the framebuffer sets `kFramebufferSupportsCopybackCache` (BeringiaFramebuffer does with
  `beringia_fbcache=1`; off by default), but the pages stay uncached. A drag writes about 2.5 MB a frame, 6-13 ms of
  stores at these rates (less with WindowServer's wider stores); if WindowServer also reads the VRAM back, every MB
  read costs 10-20 ms. Hosted patch 0063 changed that (below).
- **Latency**: the cursor follows a move in 15-19 ms (median; the target is 50 ms); Chrome's page answers Page Down in
  50-80 ms and its File menu opens in about 80 ms, both CPU-bound like the frame rate.
- **The row estimate**, measured once (run `20261201-135358`, the final kext, default configuration): a drag read 27.0
  estimated frames a second against 19.7 updates and 36.0 changed looks, with the hosted CPUs 99-100% busy, so some
  frames were written back to back and the updates above probably undercount drags; one run, and how well the estimate
  fits WindowServer's writes (one pass per frame?) is not known. Idle read 9.0, the cursor 23.0 ms median. That run's
  shutdown hung (a hosted CPU stayed in the foreign world, the known halt problem) and the watchdog reset the VM. The
  kext before the review fixes passed every `tests/e2e/chrome-desktop.sh` check at 1920x1080 but `linux-network` (run
  `20261201-115920`); that check measured the host's internet path, not Beringia, and has been removed.

### A write-back framebuffer, icon caches and the VBL grid (2026-12-01, evening)

The same set (`chrome-set.sh` 250 s after the modules load, 1920x1080, 4 CPUs, `top` inside macOS), one run each:

Rates are updates a second (changed looks in brackets; with fbperf's row estimate, from run `234209` on, the estimate
first: estimate / updates (looks)), with the hosted CPUs' mean busy share; latencies median / p90.

| measurement | `beringia_fbwb=0` (`131712`) | patch 0063 (`214939`) | + copy-back flag, readers flushing (`215635`) | + flag, readers not flushing (`234209`) | VBL, old grid (`234948`) | VBL, grid from 0 (`235701`) | icon caches installed (`000410`) |
|---|---|---|---|---|---|---|---|
| idle | 7.6 (7.8), 88% | 8.7 (8.8), 75% | 7.6 (7.7), 71% | 5.1 / 5.1 (5.1), 61% | 4.7 / 4.7 (4.8), 59% | 7.6 / 7.6 (7.6), 64% | 6.5 / 6.4 (6.6), 75% |
| drag | 16.0 (26.5), 96% | 18.4 (31.9), 98% | 19.4 (20.6), 90% | 20.5 / 20.2 (22.4), 89% | 21.1 / 16.3 (26.5), 90% | 19.8 / 15.8 (27.1), 95% | 10.3 / 7.7 (12.9), 94% |
| scroll (Page Down 8/s) | 30.1 (45.2), 89% | 30.5 (46.1), 90% | 25.3 (27.8), 88% | 30.1 / 30.1 (33.2), 87% | 33.0 / 30.5 (46.1), 88% | 29.7 / 28.1 (42.0), 90% | 33.5 / 30.7 (46.6), 89% |
| drag with the viewer; viewer fps | 7.0 (11.5); 7.4 | 7.0 (11.8); 7.2 | 7.4 (8.0); 6.6 | 7.3 / 7.3 (8.2); 6.6 | 9.0 / 7.0 (11.6); 7.1 | 8.8 / 7.2 (11.7); 7.6 | 9.5 / 7.4 (12.6); 7.3 |
| cursor | 19.0 / 26.1 ms | 16.9 / 23.0 ms | 16.2 / 23.3 ms | 16.6 / 25.7 ms | 17.4 / 25.4 ms | 18.4 / 23.6 ms | 17.6 / 24.6 ms |
| Page Down / Up | 51.9 / 72.3 ms | 52.4 / 73.1 ms | **139.4 / 235.8 ms** | 49.3 / 65.6 ms | 51.4 / 79.3 ms | 50.6 / 63.4 ms | 49.3 / 64.4 ms |
| File menu | 74.8 / 95.4 ms | 85.5 / 103.4 ms | 90.9 / 109.0 ms | 77.8 / 100.6 ms | 70.6 / 99.0 ms | 75.3 / 102.1 ms | 86.2 / 100.2 ms |
| iconservicesagent, mean CPU | 1.14 (11 min, the last 2 idle) | 1.52 | 1.50 | 1.54 | 1.52 | 1.50 | 1.57 |

(Runs `20261201-...` and `20261202-000410`; every run halted cleanly.)

- **XNU maps the framebuffer write-back now** (hosted patch 0063, `beringia_fbwb`, on by default): `pmap_init` takes
  the framebuffer's pages from the boot arguments' video base, row bytes and height, and `pmap_get_cache_attributes`
  gives them write-back instead of the uncached type of every other page outside XNU's managed RAM. A mapping that
  asks for write-combining or uncached still gets that. Through a copy-back mapping (`beringia_fbbench=1`) stores went
  from 0.12 GB/s to 5.6-7.3 GB/s and loads from cold memory from 0.09 to 0.94-1.0 GB/s; write-combining and uncached
  mappings stayed at 0.16-0.20 / 0.11 GB/s (runs `214939`, `215635`; `131712` with `beringia_fbwb=0`). Linux maps the
  same memory write-back (`host/fb.c`) and XNU runs with Linux's PAT, so a copy-back mapping now has one memory type
  on both sides; XNU's write-combining and uncached mappings are UC- under Linux's PAT, which a CPU that snoops its own
  caches keeps coherent (`host/fb.c` has the reasoning).
- **The patch alone changes nothing for WindowServer** (`beringia_fbwb` 0 against 1: drag 16.0 and 18.4, scroll 30.1
  and 30.5): CoreDisplay maps the VRAM write-combining unless the framebuffer sets the copy-back flag
  (`beringia_fbcache=1`), and that is UC- under Linux's PAT.
- **The copy-back flag** (`beringia_fbcache=1`) with the patch makes WindowServer's stores cached: a frame now lands in
  one look (changed looks about equal to updates, against 1.5-1.7 times without), and the copy-back mapping's stores
  run at 5.6-7.3 GB/s. But macOS made no more frames: drag 20.5 estimated (20.2 updates) against 18.4 updates without
  the flag (`214939`) and 19.8-21.1 estimated in the two runs without it that had the row estimate (`234948`,
  `235701`, with the VBL); scroll 30.1 against 30.5 and 29.7-33.0; the hosted CPUs as busy. WindowServer's compositing, not its stores, is what the CPUs
  spend the frame on. Measured with the readers flushing, as before, it looked worse (scroll 25.3, Page Down 139 ms):
  fbperf flushes the whole screen 240 times a second, which with a write-back framebuffer evicts the lines
  WindowServer is working on; without the flush (`BERINGIA_PERF_NO_FLUSH=1`, `chrome-set.sh`) the latency was 49 ms
  again. So `beringia_fbwb` is on by default (no change without the flag, and the memory types now agree) and the flag
  stays off; it is worth measuring again once the CPUs are not saturated, with readers that do not flush.
- **iconservicesagent** used 1.1-2.0 CPUs (mean 1.5) through every measurement, and BackgroundShortcutRunner about one
  more for minutes; in run `131712`, kept 11 minutes, iconservicesagent stopped about 7.5 minutes after the boot and
  BackgroundShortcutRunner about 1.5 minutes later, and macOS then idled at 97% (`top` from about 60 s on, every 4 s). What it builds:
  `/Library/Caches/com.apple.iconservices.store` (1335 `.isdata` files, 1.4 GB, after 9 minutes in run `121334`; 1727,
  1.9 GB, after 13 minutes in run `124047`), the account's index of it and the CPU Metal plugin's shader caches in
  the account's `C/` directory. `tools/disk/icon-caches.sh` harvests them from a finished run and installs them into
  a run's copy (10 s for 1.9 GB). The first try installed `C/` without the account directory's other parts (`0/`, with
  LaunchServices' database, `T/` and `X/`): iconservicesagent still used 1.6 CPUs, Chrome did not take the drag or the
  scroll (run `223732`), and in the next run lsd and trustd kept the four CPUs fully busy and Chrome drew nothing by
  250 s (`224452`); the tool now makes the whole account directory. With the account directory whole (run `000410`) Chrome
  behaved, but iconservicesagent still used 1.6 CPUs, and afterwards the store held 1162 files of that run's own: it
  had thrown the installed ones away. Most likely the store is valid only with the LaunchServices database it was built
  against, which every run makes fresh (not verified). The baseline stands: iconservicesagent 1.5 CPUs and
  BackgroundShortcutRunner up to one more for the first 8-9 minutes of every run. Next: the LaunchServices database
  harvested with the store, or one copy of the golden image booted once and used as the image every run copies.
- **The VBL grid** (BeringiaFramebuffer, second version): VBL *n* is now due *n* periods after absolute time 0, with
  IOFramebuffer's own period (16666666 ns at 60 Hz), the grid IOFramebuffer's `getTimeOfVBL` puts VBLs on until a VBL
  has come; `beringia_vblgrid=0` brings back the first version's grid from the first arm, `beringia_vblphase=US`
  moves it. Neither grid halved Chrome's scroll this time (30.5 updates with the old grid, 28.1 with the new, against
  30.1-30.7 without the VBL, one run each), so the halving in two of the perf runs did not reproduce and the new grid
  cannot be shown to help. The VBL stays off by default on the VRAM path. Both runs with it halted cleanly with the
  timer armed.
- **The kext review fixes** are in every run of this table from `234209` on: a VBL registration that comes while the
  framebuffer stops is refused, so no timer is left on its work loop; the display pipe asks the framebuffer for one VBL
  whenever a transaction goes live, whatever its VBL enable state, so the transaction completes even if nothing else
  would ask; the pipe releases its framebuffer after the base's `free()`. The VRAM path booted and halted cleanly with
  them; the pipe's parts are built, not exercised (nothing presents through the pipe until WindowServer runs on Metal).

### More hosted CPUs, and what an idle one costs Linux (T17, 2026-12-02)

The same set on 4, 6 and 8 hosted CPUs (Linux CPUs 1-4, 1-6, 1-8), one job, then 30 s of Linux's own view of its CPUs
once macOS is quiet (660 s after the modules load: `tools/perf/linux-cpu.sh`), and the loader's per-CPU lines every
30 s (`beringia_xnu.ko stats_secs`: the share of the time each hosted CPU spent in `BERINGIA_CALL_IDLE`, and its host
calls a second by kind). Rates are estimated / updates (changed looks), CPUs the hosted CPUs' busy share:

| measurement | batch 5 / T5, 4 CPUs | 4 CPUs (`031008`) | 4 CPUs (`032827`) | 6 CPUs (`034032`) | 8 CPUs (`035251`) |
|---|---|---|---|---|---|
| drag | 16-21 updates, 87-98% | 23.0 / 18.1 (29.0), 97% | 23.6 / 18.4 (30.7), 98% | 20.0 / 15.4 (23.2), 78% | 19.1 / 15.7 (21.4), 68% |
| scroll | 28-33 updates, 87-90% | 31.0 / 29.1 (46.6), 98% | 31.2 / 29.9 (46.3), 98% | **11.2 / 11.1** (18.9), 79% | **16.0 / 15.5** (20.3), 67% |
| Page Down / Up | 49-52 / 63-79 ms | 53.6 / 73.8 ms | 50.2 / 72.3 ms | **95.3 / 109.7 ms** | **133.7 / 150.6 ms** |
| File menu | 71-91 ms | 71.5 / 126.7 ms | 88.3 / 107.3 ms | 92.5 / 108.3 ms | 108.7 / 130.7 ms |
| cursor | 15-19 ms | 17.7 / 28.9 ms | 16.1 / 21.6 ms | 18.8 / 53.8 ms | 17.5 / 24.9 ms |
| host calls per CPU a second, during the set | - | 4,500-11,100 | 4,300-10,600 | 3,000-8,700 | 2,700-8,400 |
| quiet: hosted CPUs busy in Linux | - | **4.4%** (the others 2.4%) | 42.5% (the others 52.5%) | **2.8%** | **2.8%** |
| quiet: time in `BERINGIA_CALL_IDLE` | - | 93-96% | 91-92% | 95-97% | 96-97% |
| iconservicesagent, mean CPU (T17: over 60-700 s, the last 2-3 minutes quiet; T5: 60-540 s) | 1.5 | 1.03 | 1.04 | 1.12 | 1.05 |
| with `idle_poll_us=200`: drag; scroll; Page Down | - | - | 24.9 / 18.8; 31.3 / 28.2; 80.5 / 195.2 ms (`084517`) | 20.4 / 15.9; 15.4 / 14.8; 78.6 / 97.5 ms (`083307`) | 17.5 / 14.4; 31.0 / 29.5; 90.6 / 182.6 ms (`082046`) |
| with `idle_poll_us=200`: quiet, hosted CPUs busy in Linux | - | - | 5.8% | 6.4% (the others 7.3%) | 3.4% |

- **An idle hosted CPU already gives its Linux CPU back.** XNU's `machine_idle` makes `BERINGIA_CALL_IDLE` with its
  next timer deadline, and `bh_idle` sleeps in Linux until that deadline, a kick from another CPU, a pending interrupt
  or the stop (4 ms at most when XNU has no deadline). Once macOS was quiet the loader counted 91-98% of each hosted
  CPU's time in that call, and Linux counted the hosted CPUs 2.8-4.4% busy (runs `031008`, `034032`, `035251`; the
  second 4-CPU run's quiet sample, 42.5%, came while the rest of Linux was 52.5% busy with something else). The
  hosted CPUs read 87-98% busy only while macOS itself was busy: iconservicesagent and BackgroundShortcutRunner for
  the first 8-9 minutes after every boot, then the measured drags and scrolls.
- **More CPUs made Chrome slower, not faster.** With 6 and 8 CPUs the hosted CPUs were 67-79% busy during the drags
  and scrolls instead of 97-98%, but Chrome scrolled at 11-16 updates a second instead of 30-31 and answered Page Down
  in 95-134 ms instead of 50. macOS's own background load was the same (iconservicesagent 1.0-1.1 CPUs on average).
  The likeliest cause (inferred): with more CPUs idle at any moment, more of XNU's hand-offs between CPUs (a thread made
  runnable on another CPU, a TLB shootdown) wake a CPU that sleeps in Linux, and each such wakeup goes through Linux's
  scheduler and, in this VM, Hyper-V's wakeup of the halted virtual CPU. In the 8-CPU run 10% of the Linux interrupts
  that reached a hosted CPU landed just after `machine_idle`'s host call returned, against 4% with 4 CPUs.
  `beringia_host.ko idle_poll_us` (new, off by default) makes an idle CPU poll for a wakeup before it sleeps, with an
  adaptive window as KVM's halt polling has. With a 200 us window (one run each: `082046` with 8 CPUs, `083307` with
  6, `084517` with 4) the 8-CPU scroll came back to 31.0 updates a second (29.5) and its Page Down to 90.6 ms median
  (182.6 at p90), 6 CPUs scrolled at 15.4 and answered in 78.6 ms, but 4 CPUs answered Page Down in 80.5 ms (195.2 at
  p90) instead of 50, with drag and scroll as before (24.9 and 31.3 estimated). Quiet, the hosted CPUs read 3.4-6.4%
  busy instead of 2.8-4.4%. None of it beats 4 CPUs without polling, and it hurt the default 4, so `idle_poll_us`
  stays 0. (Inferred, not measured: a polling CPU may slow the XNU work on its hyperthread sibling, another hosted
  CPU.)
- **Host calls.** While macOS was busy each hosted CPU made 3,000-15,000 host calls a second, each a world switch out
  and back: 2,000-5,300 timer programmings (`SET_TIMER`; fewer than 3% to the deadline already set), 700-2,600 IPIs
  sent, 1,000-3,900 Linux interrupts forwarded (the ticks, the kicks of those IPIs, the timers) and, during the boot,
  up to 4,000 block I/O and other calls. The world-switch self-test made about 60,000 host calls a second per CPU
  (`tests/results/m1-selftest.log`), so at these rates the switches alone may take 5-25% of a busy CPU (inferred: the
  cost of one switch in a running macOS is not measured). Quiet, a hosted CPU made 600-1,700 a second.
- **For T18 (lock spinning, IPIs).** Where Linux's interrupts found the hosted CPUs in the kernel (every 100th forwarded
  interrupt is logged with its address): `ml_set_interrupts_enabled` 52-54% (interrupts held while XNU had them off),
  `machine_idle` 4-10%, then `hw_lck_ticket_contended` 1.0-1.4% and `lck_rw_grab` 0.7-0.9% (spinning on contended
  ticket and read-write locks), `pmap_flush_tlbs` 0.7-0.8% (TLB shootdowns waiting for the other CPUs), rising slightly
  with the CPU count. A ticket lock that spins while its holder's CPU is out of XNU (a host call, a Linux interrupt, a
  yield) is what a paravirtual ticket lock fixes. The sample is biased toward where interrupts get in: it sees only
  code that runs with interrupts on, so spinning with them off hides in the `ml_set_interrupts_enabled` share and the
  1-1.4% is a floor. Assessment (not measured): at 4 CPUs a paravirtual ticket lock would likely buy a few percent;
  the 3,000-15,000 host calls a second of a busy CPU and the cost of waking an idle one look like the larger targets,
  and spin time measured directly (an XNU counter in `hw_lck_ticket_contended`) should come before T18.

### Where a hosted CPU's time goes (T15, 2026-12-02)

Measured with XNU timing every host call's round trip (hosted patch 0065, `beringia_hcstats=1`) and the loader timing
its own handling of the same calls (`beringia_xnu.ko stats_timing=1`), both from the TSC, in quarter-octave histograms
every 30 s (`tools/perf/hcstats.py RUN_DIR`), on the Chrome set with 4 hosted CPUs (runs `20261202-102327`, the timer
as before, and `-103536`, the lazy timer):

| kind (base run, whole run) | calls | XNU's round trip, mean / median | the loader's handling, mean / median | the rest: the world switch out and back |
|---|---|---|---|---|
| timer programming (`SET_TIMER`) | 7,957,101 | 27.1 / 18.8 us | 4.7 / 0.44 us | **22.4 us** |
| forwarded Linux interrupt | 4,368,438 | 30.2 / 18.8 us | 7.2 / 0.73 us | **23.0 us** |
| IPI sent | 3,395,105 | 25.6 / 18.8 us | 2.4 / 1.0 us | **23.2 us** |
| idle (sleeps in Linux) | 1,109,537 | 0.97 ms / 94 us | - | - |
| console line | 1,718 | 9.2 / 0.53 ms | - | - |

(Medians are bucket floors: 18.8 us is the bucket from 65,536 to 81,920 TSC cycles, 18.8-23.4 us; the p99 of a timer
call was 225 us, of a forwarded interrupt 300 us.)

- **A world switch out and back costs about 20 us**, 20-50 times the host's handling of most calls. While macOS was
  busy a hosted CPU made about 10,000 such calls a second (interval 10: 1.26 million timer, IPI and interrupt calls in
  30 s on 4 CPUs), so the switches took about a quarter of its time. The likeliest cause (inferred, measured next):
  each round trip reads and writes about 60 MSRs and DR7 (the switch's own 44 MSR accesses, and the state safety net's
  snapshot before the entry and check after the exit, 2 x 9 more), and in a Hyper-V guest many of them (IA32_APIC_BASE,
  MTRR_DEF_TYPE, MISC_ENABLE, DEBUGCTL, the PMU controls, DR7) exit to the hypervisor. The self-test's 60,000 host calls
  a second per CPU (16.5 us a loop, `tests/results/m1-selftest.log`) agree.
- **What the forwarded interrupts are** (busy intervals, all 4 CPUs, a second): 3,600-8,700 kicks (vector 0xfb, the
  call-function IPI `bh_kick` sends a running CPU when XNU sends it an IPI), 1,300-2,900 timers (0xed, Hyper-V's
  synthetic timer: Linux's own 250 Hz tick and the host timers that carry XNU's deadlines), 400-1,200 device
  interrupts (below 0xe0). An XNU IPI to a running CPU thus costs two round trips, the sender's and the target's.
- **Kernel paths from user space** (`tools/perf/hcbench.sh`, `tools/macos/hcbench.c`; macOS in the quiet phase, 600 s
  after the boot, Linux on CPU 18 of the same VM):

  | test | Linux (WSL2) | macOS, timer as before (`102327`) | macOS, lazy timer (`103536`) |
  |---|---|---|---|
  | getppid | 55 ns | 663 ns | 689 ns |
  | pipe round trip (two processes) | 1.6 us | 127 us | 58 us |
  | fork + wait | 88-102 us | 1.52 ms | 0.81 ms |
  | posix_spawn of true(1) + wait | 236-247 us | 18.2 ms | 18.4 ms |
  | mmap + munmap, 64 KiB | 1.2-1.3 us | 2.4 us | 2.4 us |
  | page fault (first write) | 0.81-0.84 us | 2.6 us | 2.6 us |
  | thread round trip (condition variables) | 2.5 us | 128 us | 41 us |

  A system call costs 12 times Linux's: XNU boots with `-pmap_pcid_disable`, so its kernel entries and exits that
  change CR3 flush the TLB (inferred, not measured apart). Anything that wakes another CPU (a pipe, a condition
  variable) costs 25-80 times Linux's: an IPI to a running CPU is two world switches, and one to a sleeping CPU also a
  Linux wakeup. posix_spawn's 18 ms is mostly the new process's own start (dyld, the shared cache, code signing);
  not broken down. Reference numbers from a real Mac were not measured here.
- **The lazy timer** (hosted patch 0066, now on by default; `beringia_lazytimer=0` turns it off): XNU leaves out a
  timer programming when the host's armed timer fires at or before the new deadline (the host clears the armed
  deadline when its timer fires, as the TSC-deadline MSR does). In the busy phase 40-49% of the timer calls were of
  that kind (`later` in the loader's lines); over the whole run the timer calls fell from 7.96 to 3.12 million (-61%),
  all host calls from 16.8 to 11.2 million, and in the microbenchmarks a pipe round trip took 58 us instead of 127, a
  thread round trip 41 us instead of 128, fork 0.81 ms instead of 1.52 (and again in run `151816`: 3.58 million timer
  calls, a pipe round trip 62 us, a thread round trip 44 us, fork 0.84 ms). The Chrome set did not settle it either way:
  each run had one outlier (scroll 9.4 a second with the old timer, drag 8.3 with the lazy one) against otherwise
  equal numbers (drag 23.3 and scroll 31.6, Page Down 122 and 48 ms).
- **The state safety net's share of a switch** (`statecheck_every`, runs `20261202-151816` with the net on every
  round trip and `-153032` on every 64th, both with the lazy timer): the round trip's median fell from the 18.8 us
  bucket to the 16.4 us one, its mean from 27.7 to 22.3 us for timer calls, 31.2 to 25.7 for interrupts and 26.4 to
  21.0 for IPIs: the net's snapshot and check (2 x 8 MSRs and DR7) cost about 5.5 us of each round trip. A pipe round
  trip in macOS took 48 us instead of 62, a thread round trip 41 instead of 44. The remaining 17-18 us is the switch
  itself. `statecheck_every` stays 1 by default: with a larger N a change the foreign kernel makes in the N - 1
  unchecked round trips before a run ends is never put back (the self-test's `selftest_tamper` relies on the check
  after every exit); runs that want the speed can set it (it is writable).
- **The reductions, by expected gain** (a busy hosted CPU makes about 10,000 host calls a second at about 25 us
  each, a quarter of its time):
  1. **A cheaper world switch** (all kinds): the net on every Nth exit saves 5.5 us of 25 (above). The rest of the
     17-18 us is about 44 MSR accesses, two CR3 loads (XNU runs without PCIDs, so each flushes the TLB),
     XSAVE/XRSTOR and the FPU hand-over; `bh_world_capture_linux` alone re-reads 11 of Linux's MSRs on every round
     trip although they do not change while the thread runs. Estimated: if half of what is left goes, about 8-10% of
     a busy CPU. Not measured apart yet.
  2. **The lazy timer** (done, on by default): 55-61% fewer timer calls, 1,700-3,300 fewer round trips a second on a
     busy CPU, about 5-9% of it; the microbenchmarks that wake another CPU halved.
  3. **IPIs without the host** (not done): an XNU IPI to a running CPU costs two round trips (the sender's IPI call
     and the target's forwarded kick, vector 0xfb), 1,000-2,600 a second each on a busy CPU. XNU writing the target's
     x2APIC ICR itself, with a vector it handles and acknowledges itself, would save both: about 5-12% of a busy CPU,
     but it needs a vector Linux never uses on the hosted CPUs.
  Linux's own 250 Hz tick (part of vector 0xed) costs about 0.6% of a busy CPU; without `nohz_full` in the WSL kernel
  it stays.

## Known limitations and deliberate bring-up choices

| Area | State |
|---|---|
| CPUs | **1 to 64 hosted CPUs** (`beringia_xnu.ko ncpus=`, `BERINGIA_NCPUS`; default 1). 1, 2 and 4 CPUs boot to the desktop kernel-clean; Dock and Finder start 99 s (1), 65 s (2) and 36 s (4) after launchd (runs `20261130-095123`, `-094131`, `-100229`). A 10-minute soak at 4 CPUs finished kernel-clean with no RCU stall or soft lockup (run `20261130-101342`). Open: a CPU stuck in XNU with interrupts off and making no host calls is recalled with an NMI when the run stops (`recall_secs`), but while the run goes it cannot be sampled, and the WSL kernel panics on the RCU stall; the thread dump refuses to run with more than one CPU; once, while a secondary CPU hung during bring-up, the boot CPU took an IDT-gate #GP on the first interrupt after a 10 s interrupts-off wait (runs `20261130-090157`, `-091542`; gates and IDTR verified intact; not reproduced since). |
| Memory | **A fixed 7 GiB carve-out** (3 GiB below 4 GiB + 4 GiB above), reserved at WSL boot with `memmap=` and claimed by `beringia_host.ko carve=` (ADR 0001). The high part can now come from Linux per run instead (ADR 0007, `ram=`/`BERINGIA_RAM`: the CMA area from `cma=`, else `alloc_contig_pages`, the order of xnulinux's `fki_contig_alloc`), so it returns to Linux between runs. Implemented and built (2026-12-01), **not validated by a boot yet**; the `.wslconfig` change (`memmap=3G… cma=4G@0x400000000-0x500000000`) is the host's to make |
| Two instances | Two runs at once (ADR 0009): `beringia_host1.ko` and `beringia_xnu1.ko` beside instance 0's, each with 3.5 GiB of the reservation, 4 Linux CPUs, its own devices and network. Both booted to Chrome and were driven and stopped at the same time (runs `20261201-225436` and `-i1`, `tests/e2e/two-instances.sh`). In 3.5 GiB logging in is slower: about six minutes after both booted the Dock was not drawn yet (load average about 48, 1.1 GB compressed); ten minutes after, both passed all of `tests/e2e/chrome-desktop.sh` (runs `20261201-232004` and `-i1`). More memory per instance needs a CMA area: `alloc_contig_pages` found no piece (run `20261201-231054`). Two `boot.sh` moving the same VMBus channel at once hung one of them (Linux matched two Hyper-V answers to one request); the moves are serialized now, under one machine-wide boot lock. Open: in run `20261202-024130` instance 0's Chrome hung building the Share submenu (a spinning cursor; 27% of its memory free, 1.6 GB compressed) while instance 1 passed everything, the way Chrome waited for iconservices in the row above; not seen with all the memory. |
| System image | One APFS volume (role 0), not the System/Data/Preboot/VM container macOS expects; built by hand during M5 (`mkapfs` and linux-apfs-rw), not reproducible from this repository yet. Each run boots a device-mapper snapshot of a golden image (`scripts/run/disk-copy.sh`; made in 0.05 s, where the 30 GB copy, still the fallback, took about a minute; run `20261201-213950` wrote 3.6 GB into it and passed `tests/e2e/chrome-desktop.sh` as on a copy), with per-run changes applied by `experiment.sh --image-patch`: the CPU Metal bundle, `hosted-settings.py`, `gui-user.py`. No `SF_RESTRICTED` flags (hence `CSR_ALLOW_UNRESTRICTED_FS`); `/System/Volumes/Preboot` is a directory hidden from `statfs64` (patch 0039, `beringia_hide_preboot=1`). bluetoothd is disabled (no controller). |
| Code signing | `amfi_get_out_of_my_way=1` in the desktop configuration: the CPU Metal plugin's libraries are ad-hoc signed, and WindowServer and apps load them only without library validation. A self-written unsigned `/sbin/launchd` is still rejected ("platform binaries only"). No full-system static trust cache from the loader; patch 0029 remains as the no-image4 fallback. |
| kexts | A legacy prelinked kernel; kernelmanagerd cannot load the on-disk `SystemKernelExtensions.kc` (expected). BeringiaPlatform and its BeringiaCPU objects are linked into the kernel (no kexts). BeringiaSMC serves DSMOS only, with the key the user supplies (`BERINGIA_OSK_FILE`). |
| Display | One mode at the boot framebuffer's size (`BERINGIA_FB`, default 1280x800; 1920x1080 tested), 60 Hz, through `/dev/beringia-fb`, with a 60 Hz VBL from a kext timer (`beringia_vbl`). The accelerator path (`beringia_accel=1`, a display pipe) is kept for a hardware Metal device later; WindowServer needs Metal on it. XNU maps the framebuffer uncached whatever a mapping asks for (it is outside XNU's managed RAM, see [Performance](#performance)), and under Linux's PAT its WC mappings would be UC- anyway. |
| Input | One keyboard (US key positions) and one absolute pointer with buttons and a tilt wheel (scrolling in whole notches, vertical checked in a run, horizontal not yet; a touchpad's fractions add up in the kext). No pixel-precise scrolling, momentum or trackpad gestures. The wheel scrolls the classic way (natural scrolling off, `hosted-settings.py`). The native viewer's wheel (Wayland axis events from WSLg) is built but untested with a real Windows mouse, which needs a person at the machine: wheel events injected on the Windows side (`mouse_event`) did not reach the WSLg window, so it cannot be automated here. |
| Network | One link, NAT through Linux (`tools/net/beringia-net.sh`, run by hand or by `experiment.sh --do`); no bridging, no IPv6 routing/connectivity (a link-local `fe80::` address only). The WSL kernel has no `nft_ct`, so the NAT table has no connection-state rule. `ws-metal-trial.sh` now starts DHCP/DNS/NAT at 3 s like `chrome-demo.sh` and cleans it up on exit; `BERINGIA_TRIAL_NET=0` is the explicit offline-only switch. On this host WSL's direct internet path can time out while its Windows-egress reverse SOCKS tunnel works; `BERINGIA_TRIAL_PROXY=socks5://192.168.77.1:1080` gives only the trial's Chrome that route and installs a direct-versus-proxy guest probe. |
| kalloc_type | Degraded to size-based data zones (upstream LLVM has no `__builtin_xnu_type_summary`); no hang observed. |
| Block I/O | BeringiaDisk mounts APFS read-write, reports a volatile write cache; a flush is an `fsync` of the image on the host; force-unit-access writes are not honoured individually. |
| NMI / #MC | In the foreign world an NMI enters XNU's NMI handler, whose hosted path forwards it as vector 2 (to Linux's handler through `int $2`, or, for the host's own recall NMI at the stop, it ends the CPU's run); not otherwise used yet (no sampling of a running CPU). A #MC enters XNU's own handler. |
| NVRAM | IODTNVRAM is a stub; IONVRAM is announced as ready. |
| Linux latency | While XNU runs with interrupts off, that Linux CPU takes no interrupts. Measure before SMP. |
| Host memory | Copying 30 GB images fills WSL's page cache, which Windows does not get back by itself. `.wslconfig` has `autoMemoryReclaim=dropCache`, and `experiment.sh` drops the cache after the disk is made and after the run. A snapshot (the default) copies nothing; the run's reads still go through the page cache. |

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
- **The stop brings every CPU back** (`bh_cpu_stop_all`): a forwarded interrupt is handed to Linux even when the run
  is over; the host hands any vector still in service to Linux's handler when a CPU leaves the foreign world (and logs it);
  every host call after the stop ends the CPU's run; a CPU that stays in XNU without a host call for `recall_secs`
  (default 5 s) is recalled with NMIs ([debugging.md](debugging.md#stopping-a-run)).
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


### 2026-12-04: remote Metal 显示读回被 client/daemon op 表错位阻塞

`syncToIOSurface` 的空错误不是 surface layout，而是 macOS shim 与 gpud 的生成 op 表不一致：daemon 日志
`message 148 is not a call` 与 `texture_display_register failed:`（空错误）同现；`display_register` 与
`GET_BYTES_CHANGED` 的编号在两端错位，读回应答被误解析。修复是从同一份 `xnu_m2v.h` 重建 dist m2v、CPU bundle、
remote client shim 和 daemon；详见 `research/2026-12-03-display-gate.md` 的 2026-12-04 一节。CPU 启动的
10 秒超时问题已单独修复（host AP 线程预创建，见 `architecture.md` §6）。


### 2026-12-04 更新：op 表问题已解决；seed 与 run 目录

- 上面的 op 表错位已修复并验证：dist m2v → CPU bundle → remote client shim → daemon（同一 checkout 的
  `gen.py`，再链接 BGR10A2 补丁的 bridge）。`message 148 is not a call` 0 次，注册/读回成功，
  `syncToIOSurface` 无错误；随后 30/30、123/123 PRESENT 为 SHOWN。
- seed 是写锁计数（`IOSurface::lockSurface` 0x9014），不是内容代次；插件注册解锁后的 seed，daemon 只在
  present 比图像更旧时拒绝。详见 display-gate 的 2026-12-04 结果一节。
- 运行目录：live run 目录必须留在 Windows 挂载（watchdog 把 console.log 镜像进去并读 `run/armed`）；
  已完成 run 的证据归档到 `/home/solar/beringia-work/evidence`，与
  `$BERINGIA_WORK/runs/<id>/disk.cow`（40 GiB 稀疏磁盘副本，同名冲突）分开。`BERINGIA_RUNS_DIR` 已加入
  `scripts/lib/env.sh`，本机 `local.env` 指回 Windows 的 runs。
- AP vCPU 线程的 10 秒启动超时：host 在模块加载时预创建并绑定，`CPU_START` 只唤醒；4 vCPU 实测唤醒
  6–22 µs，见 `architecture.md` §6。

### 2026-12-04 晚：viewer-link 黑屏、粉块、present 模式与 keep run

这一轮用源码 + 回环实验（假 daemon 喂已知图案）定位并修掉了四个用户可见问题：

- **viewer-link 黑屏（根因）**：`tools/viewer/viewer.c` 只在 framebuffer 映射失败（`--read`）时才分配
  `src.buf`；正常映射 `/dev/beringia-fb` 时它是 NULL。link 路径把 `src.buf` 传给
  `bgr_link_client_frame()`，后者在 `!dst` 时直接返回 0，于是每一帧都被当成“没有新帧”丢掉，窗口保持
  framebuffer 的最后一帧（启动时是黑的），只有 FPS 叠加层在刷新；gpud 侧 `link: 1 client, N published`
  完全正常。修复：link 首次接管像素时按需分配 `src.buf`（viewer.c 的 grab() link 分支）。用假 daemon
  发布纯绿 1920x1080 验证：修复前窗口黑、修复后整窗绿；独立客户端回环测试 `viewer_link` 库本身 PASS。
- **ring 关闭后 viewer 冻结**：gpud 只在 display ring 打开时发布；ring 关闭（keep run 的 daemon supervisor
  退出、或 pipes 回落到 framebuffer）后连接仍在，但帧计数不动。viewer 现在在 link 静默 0.5 s 后同时
  比较 framebuffer，link 恢复发布时再切回（`src.link_last`，viewer.c grab()）。
- **右下角粉块**：`BeringiaAccelerator.cpp` presentSurface 的 16×16 `0x00FF00FF` 诊断哨兵，每次把
  帧拷进 framebuffer 就覆盖屏幕右下角。删除哨兵与每次 present 的 4096 字节采样探针（保留一次性 scanout
  日志）。ring 关闭后由 kext 拷贝时不再出现粉块。
- **present 模式与可用的 keep run**：新增 `present2` 变体（`beringia_present=2`：先发送，发送失败才拷贝），
  实测 ring 打开时 `0 copied, N sent`，去掉了每帧 8.3 MB 的 CPU 拷贝。`ws-metal-trial.sh` 在
  `BERINGIA_TRIAL_KEEP` 下保留 beringia-gpud 和 viewer，并留在 job 里等模块卸载（`BERINGIA_TRIAL_VIEW_INPUT`
  给 viewer 输入）；此前 trial 脚本退出会带走 daemon supervisor，guest 侧出现
  `gpu: the daemon closed the device; N rings dead`，display ring 关闭、所有 present 退回 CPU 拷贝，
  这正是“keep 实例越用越卡”的原因。
- **main ABI 补洞**：main 的 `xnu_m2v.h` 与 `lib.rs` 缺 `xm2v_texture_display_register`（plugin 和 gpud
  都在用），从 main 重编会生成不同的 op 表。已按 gpu12 追加到原型列表末尾（gen.py 的编号是位置相关的），
  Rust 侧补 no-op 桩；gpud 用同一头文件重建。
- **gpud framebuffer 引导发布补 flush**：link 的 fb bootstrap 用 write-back 映射读 `/dev/beringia-fb`，
  `host/fb.c` 要求映射读者自行 clflush；`display_fb_image()` 现在发布前 flush。

仍未关闭（按影响排序，均有源码位置）：
- gpud 每帧对同一 IOSurface 做两次读回并新建 ~8 MB memfd（`gpu/remote/gpud.c` 的 display 读回与 image
  注册路径）；回环实测 4 MB≈4–5 ms，两次 1080p 读回约 16–20 ms/帧，构成 50–60 fps 上限，但不是当前
  1–9 fps 的唯一原因（8 fps 时的 hosted CPU 接近饱和，见 perf-lag 审计）。
- viewer-link 只传整帧、不带 PRESENT 的 damage 矩形，发布端和客户端各整帧拷贝一次。
- `displayModeDidChange` 手工置 pipe active 字节（+0x298），没有建立基类的 framebuffer resource；
  `isTransactionComplete` 用 VBL/帧定时器而不是真实显示完成事件。
- `display_lookup_image` 的 seed 守卫（`p->seed && e->seed > p->seed`）对等值/回退的旧 image 仍偏宽松；
  link 客户端表在 `pollfds()` 与 `polled()` 之间被 publish 压缩，文档的 fd/index 配对只在无 drop 时成立。
- gpu12 树仍是粉块/黑屏修复前的版本（main 已修）；构建一律以 main 为准。

### 2026-12-04 晚：Safari 在 trial 镜像里是问号

T13 trial 的镜像补丁从不安装 App cryptex（`chrome-demo.sh` 会装），而 macOS 13+ 的 Safari 不在系统卷上：
Dock 的默认 tile（`Dock.app/Contents/Resources/default.plist`）与 `/Applications/Safari.app` 都经过
`/System/Cryptexes/App -> /System/Volumes/Preboot/Cryptexes/App`，后者不存在时链接悬空，Dock 画成问号、
Safari 无法启动（LaunchServices 无关）。新增 `tools/disk/safari-app.sh MOUNTPOINT`：按 chrome-demo 的顺序
跑 `framework-links.py` + `app-cryptex.sh`，并在启动前断言两个 cryptex 路径存在；`ws-metal-trial.sh` 在
Chrome 拷贝之后、`gui-user.py` 之前调用它（`BERINGIA_APP_CRYPTEX` 未配置时跳过，与 chrome-demo 一致）。
本机 `local.env` 增补 `BERINGIA_APP_CRYPTEX=.../090-87766-656.dmg`。

### 2026-12-04 夜：guest 侧 CPU 与 damage 的源码结论

- **交互时的 CPU 大头不是 WindowServer**：在 run `20261204-084704` 的 guest top（`macos-top.sh`，boot 后
  100–140 s，同时注入指针移动）里，`BackgroundShortcuts`（WorkflowKit 的 BackgroundShortcutRunner，由
  `com.apple.siriactionsd` 启动）稳定在 **98–99% 的一个 CPU**，`iconservicesagent` 30–80%，
  `WindowServer` 只有 5–21%，`kernel_task` 5–21%，整机 **0% idle**（38% user / 61% sys）。这不是 GPU
  管线单点，而是 guest 后台服务在 4 个 vCPU 上与合成器抢时间。
- 修复：`hosted-settings.py` 的 `SPIN_AGENTS` 增加 `com.apple.siriactionsd`（与 ContextStoreAgent/tipsd
  同一机制，对 uid 501 在 launchd 用户覆盖里禁用）。run `20261204-085450` 复测：`BackgroundShortcuts`
  从 top 消失，idle 从 0% 升到 20–60%；剩余大头是 `iconservicesagent`（42–64%，每次 boot 重建图标缓存）
  和 `ReportCrash`（18–42%，待查）。
- **damage 矩形不可用（源码 + 实测）**：IOAF2 确实导出
  `IOAccelDisplayPipeTransaction2::getPlaneDirtyRect`（0x4f224，读 `*(this+0x38)+plane*0x70+0x68/0x70`），
  但运行中的值不是矩形（例如 `1676646144,-39 0x0`），说明 WindowServer 没有通过
  `set_transaction_args` 填它。`bgr_display_present.damage_*` 继续是整屏；端到端 damage 需要另找来源
  （比较帧或 SkyLight 的 damage 跟踪），不能靠这个 API。
- `tools/perf/link-fps`：present2 下 framebuffer 是旧帧，`fbperf`/`fbshot` 失效；新工具按 viewer 的方式
  连接 viewer link，统计每秒帧数与拷贝 MB/s（`sudo tools/perf/link-fps --seconds 20`）。
- **输入 stall 的根因（已修）**：`/dev/beringia-input` 不再是字符设备，而是**普通文件**。
  `inject.py` 的 `open(device, "wb")` 在设备节点缺失时会 O_CREAT 建出这个文件，之后所有输入写进文件、guest
  一无所知；更糟的是它会在下次模块加载时**遮住** misc 设备节点，于是后续 run 全都“聋”。修复：
  - `inject.py` 改为 `os.open(O_WRONLY|O_CLOEXEC)`，`fstat` 必须是字符设备，否则报错退出；
  - `viewer.c` 打开后同样校验 `S_ISCHR`，不是设备则 “view only” 并报错；
  - `boot.sh` 在加载模块前删除 `/dev/beringia-*` 下任何非字符设备（针对 `BERINGIA_SFX`）。
  验证 run `20261204-093324`：节点为 `crw-rw---- 10,261`，trace 出现
  `BeringiaHIDDevice: first input record`，点击能打开 Chrome 的 File 菜单；拖动 10 s：link-fps
  **10.9 帧/s**（峰值 15，86 MB/s），hosted CPU 1-4 **75%** 忙。fbperf 读 framebuffer（present2 下是旧帧），
  其 “frames 0” 不再作为判据，改用 link-fps。

### 2026-12-04 深夜：单次读回（single-readback cut）

目标：去掉每帧两次 8.3 MB 的 GPU→CPU 读回（guest 的 `syncToIOSurface` 一次，daemon 的 image
registration 一次），只保留 guest 那次。做法是让 PRESENT 携带 scanout IOSurface 的**物理页列表**，daemon
直接映射 guest RAM 发布。

- **实测发现 IOSurface 内存不是连续的**：`getPhysicalSegment(0)` 只给 4096 字节（UPL 后备），单 PA 方案
  不成立；而且 `getPhysicalSegment` 在 descriptor 未 wire 时会 panic
  （`IOGMD: not wired for the IODMACommand`, `IOMemoryDescriptor.cpp:3316`），必须先 `prepare()`。
- ABI：`bgr_display_present` 改为 `pagelist_pa`/`pagelist_pages`（88 字节）；`abi.h` 增加
  `BERINGIA_GPU_GUEST_MAP_BASE`（1 TiB，mmap 偏移命名空间，与 ring 的 id*stride 不冲突）。
- kext（`BeringiaAccelerator.cpp`）：`surfacePageList()` 按 **surface id + 几何** 缓存页表（16 KiB，
  物理连续、wired），一次性 `prepare`→逐段 `getPhysicalSegment`→`complete`；**不要按 descriptor 指针缓存**
  —— `getMemoryDescriptor()` 可能每次返回新包装，按指针缓存会导致每帧重建页表（2048 次取段，guest CPU
  98%、WindowServer 饿死、UI agent 连环崩溃，已实测并修掉）。
- host（`host/gpu.c`）：`gpu_mmap` 的 1 TiB 命名空间映射页表；fault 时从 guest 页表取该页的 PA，
  `bh_phys` 校验后 `vmf_insert_pfn`。
- daemon：`gpudev_map_guest()` 映射页表，`display_guest_image()` 优先用它发布；`BERINGIA_DISPLAY_REG=0`
  时 `xm2v_texture_display_register` 只注册元数据（fd=-1，无读回），PRESENT 没有可用页表时 kext 回退到
  framebuffer 拷贝并置 `BGR_DISPLAY_IN_FB`。
- 验证 run `20261204-101316`：`0 copied, 36/36 shown`，daemon 无 “page list PA not mappable”，无 panic、
  无 agent 崩溃；拖动 12 s：link-fps **16.5 帧/s**（基线 10.9，+50%），presents 8.75/s，hosted CPU 96%。
- 仍剩：guest 的 `syncToIOSurface` 读回（每帧 8–10 ms）与 WindowServer 的命令量是当前上限；下一步是
  帧差 damage（减少 daemon/viewer 的整帧拷贝）与零拷贝 spike。
- **2026-12-04  correctness 回退**：后续 A/B 证明 PRESENT/fence 不包含插件异步 CPU flush 的完成确认，
  直映射可读到全零或旧页面，连续截图出现正常帧与水平噪线交替；registered readback 对照则持续正常。
  `BERINGIA_DISPLAY_GUEST` 现在默认关闭，只有显式设为 1 才启用该实验路径；默认恢复 registered
  readback。要重新启用 single-readback，必须先增加 GPU 完成 → CPU flush → display PRESENT 的明确 ack，
  不能把 IOAF2 fence 或 shared-event host setter 当作这个 ack（run `20261204-181141`，12/12 正常）。

### 2026-12-04 深夜（二）：帧差 damage 实测为负、零拷贝 spike 结论

- **帧差 damage（已实现、实测、回退）**：在 viewer_link 里加了每帧行掩码（`damage_valid/damage_seq/
  damage_mask`）：发布端与上一槽逐行 `memcmp`、只让 viewer 跳过未变化行；`need_full`（新 viewer 接入/重建
  pool）强制整帧；客户端只有 `f1 == last_frame + 1` 才按掩码拷贝，跳帧时整帧（否则掩码相对的是上一发布帧，
  会留下残影——第一次实现就是这样出错的）。实测 run `20261204-102139`（稳定后）：拖动 12 s link-fps
  **6.2 帧/s**，对比单次读回的 **16.5 帧/s**，host CPU 63%；每帧多一次 8.3 MB `memcmp`、跳帧又退回整帧拷贝，
  净收益为负。已 `git checkout` 回退，damage 需要真正的 damage 来源（transaction API 已被证明不可用），
  暂缓。
- **零拷贝 spike（结论：当前栈不可行）**：`tools/perf/vk-probe`（`-lvulkan`，`VK_ICD_FILENAMES=dzn_icd.json`）
  查询 dzn：实例扩展 **没有 `VK_KHR_surface`/`VK_KHR_wayland_surface`**（dzn 未启用 Wayland WSI，也没有
  swapchain）；设备扩展有 `VK_KHR_external_memory_fd`/`external_semaphore_fd`，但 **没有
  `VK_EXT_external_memory_dma_buf`、没有 DRM format modifiers、也没有 `VK_EXT_external_memory_host`（47 个设备扩展全列过，无法导入 host/guest 指针）**。因此既不能由 dzn 直接向 WSLg 的
  Wayland 合成器 present，也不能导出 dmabuf 给 viewer/合成器导入；OPAQUE_FD 外部内存没有显示端的导入方。
  60 fps 的零拷贝前提在 dzn/WSLg 上不成立，需要 dzn 增加 dma_buf 导出或 Wayland WSI，或换一条显示通路
  （例如 host 侧直接合成）。探针工具已加入 `tools/perf`。
- **每帧一次 GPU→CPU 读回是结构性的**：显示端（viewer 的 wl_shm pool）消费的是 CPU 内存里的像素。guest 的
  `syncToIOSurface` 和 daemon 的 image registration 是同一份拷贝的两种来源，单次读回 cut 只是选了前者；
  去掉最后一次只能是零拷贝，而零拷贝被 dzn 挡住（上一节）。所以“消除读回”不可行，能做的只是优化它的成本。
- **拖动时的 guest top（run `20261204-121704`，登录后 300–340 s，同时拖动）**：guest **50–77% idle**（不是
  CPU 饱和）；`iconservicesagent` 仍占 **35–131%**（0.5–1.3 个核），`WindowServer` **22–42%**，
  `kernel_task` 峰值 77%，其余是 Spotlight/corespotlightd/mobileassetd。16 fps 是串行延迟（读回 ~10 ms +
  publish/viewer 拷贝 + WindowServer 每帧工作）而不是算力耗尽。
- **15 分钟重启的证据不足**：XNU 的 userspace watchdog 触发的是 **panic**（`DEBUGGER_OPTION_USER_WATCHDOG`），
  而 console 里的 shutdown 是 launchd 收到 SIGTERM 的优雅路径，与 `stop.sh` 的 halt 一致；先前看到的“开机
  画面”已确认是 viewer 回退 bug（已修）。B 项降级为 30 分钟 soak 验证，不先改代码。
- 新增 `tests/gpu/viewer-link.{c,sh}`：无 guest/daemon 的 link 回环测试（两帧、第二帧改首行），已通过；
  `ws-metal-trial.sh` 的 summary 在配置了 `BERINGIA_APP_CRYPTEX` 时检查 Safari 安装行，缺失即 FAILLINE。
- **WSLg 的显示通路（实测接口）**：`wayland-info` 在 WSLg 的 `wayland-0` 上列出 `wl_shm`、
  `weston_rdprail_shell`、`wp_presentation`，但**没有 `zwp_linux_dmabuf_v1`、没有 `wl_drm`**。WSLg 的合成器
  只能接收 CPU 像素（wl_shm），再经 RDP RAIL 送到 Windows。也就是说 WSLg 的“加速”在渲染侧（dzn 经
  `/dev/dxg` 用 D3D12 渲染），显示传输本身就是 wl_shm→RDP 的 CPU 通路；它不能导入 dmabuf，与 dzn 不能导出
  dmabuf 一起，把零拷贝两端都堵死了。我们的 viewer 走的就是同一条通路，而且已经在用 tile damage 调
  `wl_surface_damage_buffer`，RDP 后端按这些区域发送——显示传输已经是 damage 化的，瓶颈在 guest 的帧生产。
  （本地 `C:\...\ws\WSL` 源码只有 WSLg 的薄启动器 `src/windows/wslg/main.cpp`；weston/RDP 后端在独立的
  wslg 仓库，dxgkrnl 在内核分支。）
- `C:\...\ws\wslg` 仓库确认了启动方式：`weston --backend=rdp-backend.so --xwayland
  --shell=rdprail-shell.so`（weston 9 + FreeRDP 2.4.0，RDP 走 **vsock**，RAIL 应用窗口；`rdpgfx` 通道协商
  到 10.x caps）。`vendor/` 是空的：weston/FreeRDP 按 `config/BUILD.md` 从 microsoft/weston-mirror、
  microsoft/FreeRDP-mirror 克隆后构建。所以 WSLg 的加速模型是“应用用 dzn/D3D12 渲染 + weston 合成 + RDP
  位图更新传输”，没有共享 GPU 表面；与 `wayland-info` 没有 dmabuf/`wl_drm` 一致。
- `C:\...\ws\WSL2-Linux-Kernel`（dxgkrnl）确认内核没有 dma-buf/PRIME 导出（搜到的 `dma_buffer` 是 D3D11
  的 test buffer 字段）；`Microsoft/config-wsl` 里 `CONFIG_UDMABUF`、`CONFIG_DMABUF_HEAPS`、`CONFIG_DRM_VKMS`、
  `CONFIG_DRM_VIRTIO_GPU` **全部未启用**，内核里没有虚拟显示驱动。GPU 命令提交仍有 D3DKMT→VMBus 往返，
  不能把普通同步调用的延迟忽略。上述“零拷贝不可行”结论只适用于当时的 **dzn→WSLg/wl_shm** 路线；
  后续 144 Hz B4/B5 源码审计另发现 `D3DKMTShareObjectWithHost`/`object_vail_nt_handle`，可把 D3D 对象交给
  VAIL，native Windows import 是否可用仍需最小原型验证，不能继续笼统写成内核没有任何共享句柄通路。

### 2026-12-04：144 Hz G0 首个真 GPU 预算基线

- run `20261204-214144` 使用已验证的 `build144-family/remote-client` 和带 G0 的 gpud，WindowServer 真 remote
  ring 打开。guest 几何是 **1280×800**，不是 1080p；1080p 数据目前只来自独立 bench，二者不能混写。
- display ring 共 **2,253/2,253 SHOWN**，UNKNOWN/dropped/bad 和 seq gap/repeat/out-of-order 全为 0。
  288 个逐秒时钟锚点覆盖 454.480 s，display seq **4.949/s**；这不是 144 Hz 验收，而是当前稳定版基线。
- gpud 第二次 registration readback 共 8,165 次：mean **7.291 ms**，整段直方图 p50≤6.944 ms、p95≤20 ms、
  p99≤50 ms。display process mean 0.952 ms、p95≤2 ms；viewer publish mean 0.944 ms、p95≤2 ms。
  超支首先在 readback 与 guest 生产，不在 viewer publish。
- 原始 unified log 的 guest 直方图（调用上下文，**不能相加**）：`get_bytes` 10,595 次 mean 13.098 ms；
  `flush_iosurfaces` 15,553 次 mean 9.010 ms；`wait_async` 15,558 次 mean 26.210 ms；
  `writer_wait` 3,827 次 mean 37.701 ms。旧 guest 日志未输出 bins，因此只能汇总均值和逐窗口范围，不能伪造
  整段 p95；后续日志已补 16 个原始 bin。
- 报告由 `tools/perf/frame-budget.py` 从 gpud log 与 `unifiedlog.jsonl.gz` 生成，保存在该 run 的
  `trial/frame-budget.{md,json}` 和 `frame-anchors.csv`。`recv_ns-guest_ns` 同时含时钟偏差和传输延迟，报告不把它
  当成绝对单向延迟。
- 另一次 run `20261204-213120` 因 trial 默认装入 2026-12-01 旧 bundle，WindowServer 缺少 selector 连续崩溃，
  0 serving/display ring，明确排除。`20261204-214144` 的 macOS 无崩溃报告，但 gpud 在 run teardown 时出现
  SIGBUS；发生在帧数据采完之后，仍需修正 teardown 顺序，不能把 daemon 崩溃写成正常退出。

### 2026-12-05：B4 仍被 host 拒绝，B5/B6 共享 Section 微基准通过

- B4 的合法 cross-adapter heap、row-major copy-only 1080p texture 和 shared fence 都创建成功，但
  `ID3D12VirtualizationGuestDevice::ShareWithHost` 对 heap 与 fence 都被 host 以 `c0000001` 拒绝；
  ioctl 确实到达 `LX_DXSHAREOBJECTWITHHOST`。目前没有有效 VAIL NT handle，也没有成功 native GPU import，
  不再无依据更换 flags。
- B5 已定位早先 `OpenFileMappingW` 失败的真正原因：WSL 在
  `\Sessions\<id>\BaseNamedObjects\WSL\<VM-GUID>\wslg` 下创建 Section，普通 GUID 相对名找错目录。
  native `NtOpenSection` 用完整路径成功映射真实 Weston pool，区域恰为 8,294,400 B，受控像素持续变化。
  `OPEN_POOL` 是 msrdc 的显示注册，不是另一 native 进程直接映射自有 Section 的前提。
- host→guest 的同页控制字写入在 5 秒后仍不可见，不能用于 ACK；控制走 AF_VSOCK，guest→host 像素走 VAIL。
  延迟验收只使用 Windows QPC 的“触发→完整 payload 可读”，不再混用 guest wall/monotonic 与 Windows 时钟。
- 自有 3 槽、逐 32-bit word 校验的 60 s B5：**8640/8640、144.000 新帧/s**，gap/old/stable-bad/zero 全 0；
  p50/p95/p99 = **3.804/5.433/6.128 ms**，最大 20.224 ms。B6 的 1/2/3/4 槽 × 0/5 ms 矩阵也全 0
  stable-bad/zero。1 槽虽能跑 144，但 10 s 重试 9,934,418 次；2 槽仅 23,630 次，p95/p99=5.954/6.571 ms，
  因此先选 2 槽。5 ms 同步末端延迟让所有槽降到约 64 新帧/s，证明必须异步 upload/Present 和有界合并，
  不能靠更多槽或无界队列。完整依据与矩阵见 `docs/research/2026-12-04-high-refresh.md` 和仓库外
  `build144-b4/vail/matrix-20261205-001/`。
- 以上只证明共享数据面微基准，不代表 macOS 已生产 144 新帧/s，也未完成 VAIL→D3D11/D3D12 upload/Present、
  slot ACK/ownership、CPU flush ack 或真实 guest 联调。G2 的故障注入仍是进入产品路径前的硬门槛。

### 2026-12-05：G2 通过，G3 尾延迟未过；真实 VAIL 已接通但 guest 仍约 1.24 新帧/s

- **G2 已完成**：`g2-20261205-002` 的 normal/reorder/duplicate/drop/stale/timeout 全部 `old_seq=0`、
  `stable_bad=0`、`zero=0`。Linux 只接受精确 `{slot, frame}` ACK；重复/旧 ACK 拒绝，丢 ACK 安全停顿或合并，
  不会超时覆写。最新槽 odd 时不再回退显示旧槽。STOP 允许留下一个从未读取的最终 busy 槽，不伪造 ACK。
- **G3 吞吐通过、延迟未通过**：独立 VAIL receiver + 两个 Windows 本地 buffer + D3D11 flip presenter 在
  120 秒内上传 17,273/17,280 新帧（143.93/s），ACK failure=0；但 p95 Present 年龄为 **14.719 ms**，仍高于
  2 VBL=13.888 ms，不能记为完整 G3 验收。flip/MPO 下 GDI/PrintWindow/Desktop Duplication 黑图是捕获限制；
  backbuffer 直接读回与 `DXGI_SWAP_EFFECT_DISCARD` 对照已证明 RGB 像素存在，性能仍只取 flip 路径。
- **真实 relay 已实现**：`vail_relay.c` 将 viewer-link 帧直接复制到空闲 VAIL 槽，native 用
  `--vail-no-trigger` 接收。槽内分别保存 link publish seq、guest display PRESENT seq 和 VBL。异步生产暴露出
  “旧的未选中槽永远不 ACK、双槽退化成单槽”的问题；Windows 现在对稳定且已被取代的源槽发精确 ACK，并在
  pool 内去重所有 ACK，不再让 `busy=20,...` 永久占用。
- **运行位置按 WSL 源码修正**：`WSLGd` 只在 system distro 挂载 `virtiofs("wslg", ..., "dax")`，relay 因此
  在 system distro 使用现有 `/mnt/shared_memory`；`/mnt/wslg` 是 user/system 共享 tmpfs，可放 viewer-link
  socket，`/mnt/wslg/distro` 可访问 user distro 的 relay 二进制。不再尝试给 user distro 添加持久 mount。
- **旧路径不是有效真实帧**：plain `pipe` 为 copy-only，旧 `remote-bgr10` 即使收到 `present2` 的 PRESENT 也始终
  `link: 2 clients, 0 published`，原 viewer 实际走 framebuffer fallback。当前 `gpu-main` 已重新构建 gpud 到
  `build144-b4/gpud`，真实验证必须显式选择它和 `pipe+present2`。
- **首个真实关联结果**：run `20261205-031300` 的原 live viewer 明确显示 `frames from beringia-gpud`。
  native 收到 149 个真实 macOS 帧、upload 148，link/display gap 都为 0，display seq=151、VBL=151；
  relay ACK 149/149、拒收 0。可是 active receive 仅 **1.24 fps**，Windows 143.44 Present/s 大部分是重复帧，
  严格 144 仍未实现。native receive p50/p95=4.838/5.486 ms，单项已占 6.944 ms 预算的大部。
- **仍未关闭**：guest 生产端 B1/B2/B3、receive copy 与 G3 尾延迟、B7 CPU flush ack、30 分钟 soak、真实多应用/
  多站点可见验收。run `20261205-031300` 仍复现 gpud teardown SIGBUS。所有日志均在 `build144-b4/vail/`，
  详细 G2/G3/真实数据见 `docs/research/2026-12-04-high-refresh.md`。

### 2026-12-05：active 预算与 guest-page ACK 实验回退

- **G3 后续已完整通过**：trigger 模式恢复 upload ACK 背压，只有 no-trigger relay 提前退休旧源槽。120 秒
  `present-20261205-003` 上传 17,263/17,280 新帧（**143.86/s**），Present age p95=**10.604 ms**，
  同时满足 ≥143.5/s 和 <2 VBL；receive p50=0.612 ms，ACK failure=0。该结果仍仅是 Windows/VAIL 合成验收。
- native VAIL 拷贝从逐字节改为对齐 64-bit 纯加载后，真实 receive p50/p95 从 4.838/5.486 ms 降到
  **2.106/3.317 ms**；合成对照 p50=0.624 ms。seqlock 和只读映射约束未变。
- run `20261205-033955` 使用 144 Hz 输入 drag，active 10 秒窗口峰值只有 **9.49 新 display seq/s**。
  `display_process=1.549 ms`、`viewer_publish=1.542 ms` 在预算内，但 `register_readback=8.479 ms`、
  `register_total=8.649 ms`，第二次 GPU readback 是当前首个明确超 6.944 ms 的生产环节。
- run `20261205-035330` 尝试用精确 registration/seed 作为 guest 物理页直接映射的 ACK。虽然第二次 readback
  降为 0、active 峰值暂时到 13.1/s，但出现 **447 SHOWN / 1078 UNKNOWN、native display gaps=562**，110 秒
  真实截图仍满幅水平彩色噪线。该路线 correctness 失败，代码已撤回，稳定 gpud 已重建，默认路径未启用。
- WSL 源码给出的同步语义是：GL draw 后由 `glReadPixels` 写入 CPU target，返回后才 `PresentBuffer`，客户端
  `PresentBufferAck` 后才复用 buffer（`rdprail.c:2737-2795,1305-1329`、`gl-renderer.c:2817-2834`）。
  后续 single-readback 必须保留“CPU 可见同步完成→发布→ACK→复用”，不能把 registration 当作 guest RAM
  alias 已可安全发布的证明。下一步应优化实际 readback 的目标缓冲和所有权，而不是绕过 CPU sync。

### 2026-12-05：Route C V1 窗口显示（安装、回退与限制）

- **本机（无 guest）六个 loopback 阶段全部 PASS**：capture-ring、capture-surface、capture-chain、
  viewer-link2、vail-relay2、vail2-present（`tests/gpu/route-c-e2e.py` 6/6）。`capture-chain` 跑真实
  gpud loopback → capture ring → surface 表 → viewer-link v2 → fake relay，断言 FRAME 像素、ACK、两条 UNMAP
  路径与 1080p ≥55 fps 端到端速率。真实 **P1/P2/P3/30 分钟 soak 全部 PENDING**：没有 boot、没有 runq、
  没有 VM；本机 PASS 不能当作真实验收。
- **链路**：gpud 默认把窗口帧经 viewer-link v2 交给运行在 **WSLg system distribution** 的 relay，并打印
  `viewer link v2 READY path=...`；relay 的 object 在 Windows 的
  `\Sessions\<n>\BaseNamedObjects\WSL\<VM-GUID>\wslg\<name>`，presenter 用 `--vm` + section 名自行推导。
  P2 没有 relay，用 `BERINGIA_CAPTURE_SINK=1` 的 A3 测试 sink 只测 capture/assembly；默认路径不会假装
  帧已被显示。
- **行为**：窗口默认 60 fps，最前台应用的所有窗口 120 fps，**不做每窗口 144**；固定 1920×1080、1:1 点/像素，
  输入按 HID 绝对轴 0..32767 归一化；surface 0 的全屏 B7 状态机与现有 presenter 完全不变，窗口
  surface 1..16 置顶在旁边，最多 16 个。
- **关闭/淘汰**：`WM_CLOSE` 只隐藏 Windows 窗口并停止 Present/ACK，**不停 guest 的 SCK 流、不关 guest
  窗口**；relay 的 500 ms stall 释放未 ACK 槽，guest 继续捕获。第 17 个 surface 先淘汰隐藏/最小化窗口，
  否则拒绝并计数。
- **模式与输入**：`Alt+F11` 隐藏/显示窗口（捕获、Present、ACK 继续，全屏不受影响）；`Alt+drag` 移动窗口；
  其余客户区都是 guest 输入；`Alt+Enter` 转发给 guest，不会被 surface 窗口拿去独占全屏。输入是**全局 HID
  路由**：按键到 guest 自己聚焦的窗口，点击被遮挡的 Windows 窗口会命中 guest 最上面的窗口；V1 没有按 surface
  定向或 guest 侧窗口激活。窗口位置是固定级联，不是 guest 原点；原点只用于指针映射。
- **TCC**：产品路径（Aqua LaunchAgent + `--request` + `--keepalive` + `--seconds 0`）的系统提示**尚未验证，
  PENDING**（P1b/P2b；P1/P2 只用 `tcc-grant.py` 按路径授权）。测试镜像用
  `probe-daemon.py --aqua`（单一用户会话，不是 LoginWindow/Aqua 两个实例）加路径授权；未授权时 agent 在
  preflight 以 3 退出，不产生半流。`--all` 不传 `--fps` 时最前台应用的所有窗口 120 fps，其余 60。
- **回退**：不启动 `beringia-presenter` 就不显示窗口，全屏不受影响；不启动 agent 或 relay 就没有
  capture surface；旧 host 拒绝 capture/open flag 时 agent 以 8 退出，不产生半流；relay 拒绝 v2 或断开
  不会停掉 agent（gpud 计数丢帧/进入 STALLED），全屏保持。
- **不在 V1**：C2 的 `SLContentStream`、C3 的 WindowServer 内 `WSCaptureStream`、每窗口 144、
  多显示器/DPI、菜单栏/Dock 的窗口化、代码签名/公证/安装器（P6）。
- **依据**：`docs/research/2026-12-05-route-c-v1-acceptance.md`（验收表、P1/P2/P3/soak 命令与观测）、
  `tests/gpu/route-c-e2e.py`、`tests/gpu/route-c-docs-check.py`；安装与回退另见
  `tools/winview/README.md` 和 `tools/disk/README.md` 的 Route C V1 一节。

### 2026-12-05：旧构建产物事故与 manifest 门禁

- **事故**：P1 GPU 连续两次 boot 卡在启动画面，WindowServer 在 `MetalTiledBacking::PrepareForUse` abort；
  每 run 复制的是 **2026-12-01** 的 `XnuCpuMetal.bundle`，而 12-04 已修好该选择器。同一天 `run-p1.sh`
  又从 `$BERINGIA_WORK/build/gpu/remote/beringia-gpud`（12-02）取 gpud，当前产物在
  `$BERINGIA_WORK/gpu/remote`（12-05）。按路径取文件、无来源记录、无新鲜度检查是根因。
- **门禁**：产物统一由 `scripts/build/artifacts.sh` 构建，每个产物目录写 `manifest.json`（schema 1：
  commit/dirty、源码与输出的 sha256、依赖 manifest 哈希）。`tools/build/check_artifacts.py --gate NAME`
  在本地 e2e、`BERINGIA_GATE` 真机 preflight 前拒绝陈旧产物；`scripts/run/experiment.sh` 把 preflight 的
  来源行写进 `meta.txt`。规范见 `docs/development/layout.md` 与 `docs/development/testing.md`，设计与执行
  记录见 `docs/research/2026-12-05-build-artifact-hygiene.md`。
- **现状**：上述 P1 GPU run 的 capture 结果功能上通过（phase A/B preflight=1、红窗内容、
  resize/hide/show/close），但它用了旧 gpud，不能当作 HEAD 的 gate 证据；已修 `run-p1.sh` 的 gpud
  路径并用新 gpud 重跑。
