<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 0015 — Rust first, and one layout for the whole repository

Status: accepted (2026-12-13; the user: "我希望整个项目如无必要都是 rust 的，你可以好好设计一个比较好的开源项目组织结构，将各个模块打通好好重构一下")

## Context

**The project is written in seven languages.** Lines on `main` at `846b755`, without vendored and generated code:

| Where | What | Lines | Language |
|---|---|---|---|
| `host/`, `loader/` | the two Linux kernel modules | 9 634 | C |
| `kexts/` | macOS's platform drivers (framebuffer, disk, input, network, file sharing, sound, channel, SMC) | 13 533 | C++ (IOKit) |
| `xnu/patches`, `gpu/dxg/patches` | patches to XNU, Mesa (dzn) and xnulinux | 75 + 2 + 9 files | C |
| `gpu/cpu-metal/src/bundle` | the Metal plugin that WindowServer and applications load | 4 851 | Objective-C++ |
| `gpu/cpu-metal/src/m2v-bridge` | Metal to Vulkan in the daemon | 3 194 | Rust |
| `gpu/remote` | `beringia-gpud`, the rings, capture, display, viewer-link | 14 023 | C |
| `tools/winview` | the relay in WSLg, the Windows presenters, test programs | 10 071 | C, C++ |
| `tools/viewer` | the WSLg viewer of the desktop | 1 773 | C |
| `tools/audio`, `tools/fs` | `beringia-audiod`, the sound plug-in for macOS, `beringia-fsd` | 3 342 | C |
| `tools/macos` | programs inside macOS: the channel daemon's helpers, capture, test windows, probes | 4 268 | C, Objective-C |
| `tools/beringia`, `scripts/run`, `scripts/lib` | the command line and the run entries | 4 847 | Python, shell |
| `tools/disk`, `tools/build`, `tools/kc`, `scripts/assets` | the image, the artifacts, the kernel collection | 5 501 | Python, shell |
| `tools/debug`, `tools/perf`, `tools/docs`, `tools/repo`, `tools/worktree`, `tools/archive` | developer tools | 8 412 | Python, shell, C |
| `tests/` | tests | 19 688 | Python, shell, C |
| `app/` | `beringia`, `beringia-formats`, `beringia-image`, `beringia-sound` | 3 765 | Rust |

**A thing and its parts are spread over the tree.** For example, one window frame passes through:
- `tools/macos` (capture);
- `gpu/remote` (ring, surface table, viewer-link);
- `tools/winview` (relay, presenter).

Each has its own build, its own copy of the wire structures (`capture.h`, `vail_pool_v2.h`, `input_bridge.cpp`), and its own test style.

**The user already chose Rust for the builder, the command line and the launcher** (2026-12-12), and on 2026-12-13 for the whole project where nothing makes another language necessary.

## Decision

### 1. What stays in another language, and why

The rule: a language other than Rust only where the platform requires it. Each item below names its reason. Anything not on this list moves to Rust.

| Stays | Reason |
|---|---|
| `host/`, `loader/` | Linux kernel modules for Microsoft's WSL kernel, which is built without Rust support (`CONFIG_RUST`); the project runs on that kernel by default (the user, 2026-12-12). |
| `kexts/` | IOKit drivers are C++ classes that subclass Apple's; there is no Rust path for a kext Apple's kernel collection tools accept. |
| Patches to XNU, Mesa, xnulinux, metal2vulkan | They are patches to upstream projects, in those projects' languages. |
| xnulinux's Metal protocol code (`server.c`, `client.c`, `gen.py`), built from its pinned checkout with `patches/xnulinux` | The user's choice (2026-12-13, step 2): it stays upstream's C and Rust calls it through FFI (one C glue file per side), so that upstream's changes can still be taken. |

The Metal plugin (`gpu/cpu-metal/src/bundle`) moves to Rust as well (the user, 2026-12-13). Metal.framework loads an
Objective-C class that implements `MTLDevice` and a few dozen protocols with several hundred methods; the port declares
those classes in Rust through `objc2`. It comes last.

### 2. The layout

One Cargo workspace at the root of the repository. Code is grouped by where it runs, not by language:

```
Cargo.toml                    the workspace
crates/
  core/            beringia-core       config, paths, instances, the run queue's client
  artifacts/       beringia-artifacts  the artifacts, their manifests and the freshness check (step 9a, was tools/build)
  abi/             beringia-abi        the host <-> guest ABI (generated from native/include/beringia/abi.h by bindgen: one source)
  wire/            beringia-wire       the frame and control formats between the processes: ring, capture, viewer-link,
                                       VAIL2 sections, input records, the displays protocol
  cli/             beringia            the command line: setup, start, stop, desktop, status, config, doctor, report
  image/           beringia-image      the image builder (now tools/disk, build-container.sh, warm-golden.sh)
  formats/         beringia-formats    (as now)
  gpud/            beringia-gpud       the remote Metal device's daemon (now gpu/remote; m2v-bridge becomes a module)
  audiod/          beringia-audiod
  fsd/             beringia-fsd
  displays/        beringia-displays   layout of the two displays (the borderless windows)
  relay/           beringia-relay      runs in WSLg's system distribution
  windows/         beringia-windows    the Windows program: launcher window, desktop window, seamless windows, sound
  guest/           beringia-guest      programs inside macOS (x86_64-apple-darwin): chand, the displays agent,
                                       capture, the sound plug-in once ported, test windows and probes
xtask/                                 build, test and developer tools (now tools/debug, tools/perf, ...)
native/
  linux/host/, linux/loader/           the kernel modules
  macos/kexts/<Name>/                  the drivers
  include/beringia/                    the C headers of the ABI (abi.h, host.h)
patches/xnu/, patches/mesa/, patches/xnulinux/, patches/metal2vulkan/
tests/                                 integration and acceptance tests (Rust; they drive real runs through the queue)
docs/
```

### 3. How the modules connect

- **One definition of each wire structure.**
  - The ABI is generated from the C header into `beringia-abi`.
  - Every format between our own processes is defined once, in `beringia-wire`, and used by both ends.
- **One configuration and one set of paths**, `beringia-core`. These now live in `local.env`, `scripts/lib/env.sh`, `tools/beringia/config.py` and the Rust `beringia`.
- **Entries become subcommands of `beringia`**: `desktop.sh`, `boot.sh`, `stop.sh`, `experiment.sh`, `disk-copy.sh`. The scripts that stay are build bootstraps for the native parts (`make` for the kernel modules, the kext and plugin builds).
- **Builds go through `cargo xtask`**: `cargo xtask build` for the programs, `cargo xtask artifacts build` for the artifacts a gate needs, each with its manifest (`crates/artifacts`, step 9a; was `tools/build`).

### 4. How the move is done

- **One component at a time.**
  - Its tests move first and become Rust tests.
  - Then its code.
  - When the Rust one passes the same tests and a real run, the old code, its scripts and its documentation are deleted in the same change (no two versions side by side).
- **The customer path keeps working after every step.** The end-to-end test and the display acceptance test are the gate.
- **Order** (the user, 2026-12-13: the whole project moves first, new features after). Each step has a plan of its own,
  written when it starts, listed in `docs/superpowers/plans/2026-12-13-rust-migration.md`:
  1. The skeleton: workspace at the root, `app/*` moved into `crates/`, the parts that stay into `native/` and
     `patches/`, `beringia-core`, `beringia-abi`, `beringia-wire`.
  2. `beringia-gpud` (with m2v-bridge).
  3. The Windows side: `beringia-relay` and `beringia-windows` (the desktop window that replaces the WSLg viewer and
     the C++ presenter, and the sound player).
  4. `beringia-audiod`, `beringia-fsd`.
  5. The entries: `scripts/run`, `scripts/lib` into `beringia`.
  6. The image: `tools/disk`, `tools/kc`, `build-container.sh`, `warm-golden.sh` into `beringia-image`.
  7. The programs inside macOS: `beringia-guest` (chand, capture, the sound plug-in, test windows and probes).
  8. The Metal plugin.
  9. `xtask` (artifacts, debug and performance tools) and the tests that are left.
  The borderless windows (`docs/superpowers/plans/2026-12-13-borderless-windows.md`) come after step 9.
- **Tests and developer tools move with their components** (the user, 2026-12-13); in the end the repository holds no
  Python.

## Where things moved (step 1, 2026-12-13)

| Before | Now |
|---|---|
| `app/beringia`, `app/beringia-image`, `app/beringia-formats`, `app/beringia-sound`, `app/beringia-testdata` | `crates/cli`, `crates/image`, `crates/formats`, `crates/sound`, `crates/testdata` (package names unchanged) |
| `app/Cargo.toml`, `app/Cargo.lock`, `app/build.sh` | `Cargo.toml`, `Cargo.lock` at the root; `cargo xtask build` (output `$BERINGIA_BUILD/target`, was `$BERINGIA_BUILD/app` and `app-target`) |
| `host/`, `loader/` | `native/linux/host/`, `native/linux/loader/` |
| `kexts/` | `native/macos/kexts/` |
| `gpu/cpu-metal/src/bundle/` | `native/macos/metal-plugin/` |
| `xnu/include/beringia/` | `native/include/beringia/` (and, generated from it, `crates/abi`) |
| `xnu/patches/`, `xnu/series`, `xnu/README.md` | `patches/xnu/`, `patches/xnu/series`, `patches/xnu/README.md` |
| `gpu/dxg/patches/mesa/`, `gpu/dxg/patches/xnulinux/` | `patches/mesa-dzn/`, `patches/xnulinux/` |
| `gpu/cpu-metal/patches/mesa/`, `gpu/cpu-metal/patches/metal2vulkan/` | `patches/mesa-lavapipe/`, `patches/metal2vulkan/` |

Dated records (`docs/research/`, the plans, the ADRs) and the patches themselves keep the old paths.

## Where things moved (step 4, the Linux daemons, 2026-12-14)

| Before | Now |
|---|---|
| `tools/audio/beringia-audiod.c`, `tools/audio/Makefile` (`make -C tools/audio`) | `crates/audiod` (`beringia-audiod`; `cargo xtask build --release`, `$BERINGIA_AUDIOD`); PulseAudio through `libpulse-simple` opened when used |
| `tools/fs/beringia-fsd.c` (`tools/fs/build.sh`'s `beringia-fsd-linux`) | `crates/fsd` (`beringia-fsd`; `$BERINGIA_FSD`); `tools/fs/build.sh` builds only macOS's `beringia-mount` |
| `tests/tools/test_audiod.py`, `tests/fs/fstest.py`, `tests/fs/bfsclient.py` | `crates/audiod/tests/audiod.rs`, `crates/fsd/tests/protocol.rs` and `crates/fsd/tests/common/client.rs` (first passed on the C daemons); `display.sh`'s wiring checks in `tests/tools/test_daemon_wiring.py` |
| the audio hello, `struct audio_hello` in the C daemon and again in `crates/windows/src/sound/wire.rs` | `struct beringia_audio_hello` in `native/include/beringia/abi.h` |

## Where things moved (step 3, the Windows side, 2026-12-13)

| Before | Now |
|---|---|
| `tools/viewer/` (the WSLg viewer: `beringia-viewer`, its frame dump, `fbgen`), `scripts/lib/viewer.sh` | deleted: the desktop is shown by `beringia-windows.exe` (`crates/windows`) |
| `tools/winview/presenter_v2.cpp`, `window_manager.*`, `input_bridge.*` (`beringia-presenter.exe`) | `crates/windows` (`beringia-windows.exe`, which also shows the desktop) |
| `tools/winview/vail_relay2.c` (`vail-relay2`) | `crates/relay` (`beringia-relay`, static) |
| `tools/winview/vail_pool_v2.h` | `native/include/beringia/vail2.h` (and `crates/wire`) |
| `crates/sound` (`beringia-sound.exe`), `tools/audio/build-windows.sh` | `crates/windows/src/sound` (a thread of `beringia-windows.exe`); `cargo xtask windows` |
| `crates/gpud/src/shots.rs` | `crates/shots` (`beringia-shots`) |
| viewer link v1 (`native/include/beringia/link.h`, `native/linux/link/viewer_link.*`, `crates/gpud/src/display/link.rs`) | removed: the desktop is surface 0 of viewer link v2 (`link2.h` version 4) |
| `native/linux/link/viewer_link2.*` | `crates/gpud-loopclient/tests/c/` (beside `capture_chain_test.c`, its user) |
| the rest of `tools/winview/` (the 144 Hz and VAIL v1 experiments), `tools/perf/link-fps.c`, `crates/gpud/examples/vail-feed.rs` | `experiments/windows-display/` (archived, not built) |
| `tools/winview/vail_relay2_test.py`, `vail2_present_test.py` | `crates/relay/tests/relay.rs`, `crates/windows/tests/` |

## Where things moved (step 6, the image, 2026-12-14, under way)

| Was | Now |
|---|---|
| `scripts/assets/` (`ota.py`, `decode-pbzx.py`, `sources.json`) | removed: nothing called it; `beringia setup` fetches 26.5.1 from the package `crates/app/src/manifest.rs` names |
| `tools/disk/copy-into.py`, `chan-daemon.py` | `beringia image patch copy-into\|chan-daemon` (`crates/image/src/patch.rs`) |
| `tools/disk/tcc-grant.py`, `probe-daemon.py`, `fs-mount.py`, `windows-share.py` | `beringia image patch tcc-grant\|probe-daemon\|fs-mount\|windows-share` (`crates/image/src/{patch,jobs}.rs`) |
| `scripts/kc/build.sh`, `build-full.sh`, `tools/kc/{deps,kpibind,macho,skeleton}.py`, `scripts/xnu/{prepare,fakeroot,build,export}.sh`, `tools/build/iig_fixup.py`, `scripts/toolchain/setup.sh`, `make-shims.py` | `beringia kc build\|full\|kpibind\|deps\|skeleton` (`crates/kc`, `crates/cli/src/install/kc.rs`), `beringia xnu prepare\|fakeroot\|build\|export`, `beringia toolchain setup` (`crates/cli/src/install/{xnu,toolchain}.rs`); kcinject (C, from OpenCorePkg) and DroidVM's Python tools stay external |
| `tools/disk/build-native.sh`, `restore-cryptexes.sh`, `warm-golden.sh` (with `warm_settle.py`, `warm-converged.py`, `warm-check.py`), `apfs-volumes.py`, `apfs-inode-flags.py`, `apfs-xattr-flags.py`, `firmlinks-payload.py` | `beringia image build\|cryptexes\|warm\|volumes\|inode-flags\|xattr-flags\|firmlinks` (`crates/image/src/{build,apfs,apfs_write}.rs`, `crates/cli/src/install/{image_build,cryptexes,warm}.rs`) |
| `tools/disk/build-container.sh`, `mtree.py`, `framework-links.py`, `rootless.py`, `cache-shadows.py` | removed: the native builder (`tools/disk/build-native.sh` with `beringia image extract`, ADR 0016) replaced them |
| `tools/disk/gui-user.py`, `hosted-settings.py`, `launchd-disabled.py`, `remote-login.py` | `beringia image patch gui-user\|hosted-settings\|launchd-disabled\|remote-login` (`crates/image/src/{account,settings}.rs`) |
| the reading of `tools/disk/apfs-volumes.py` (roles, the boot's volume group) | `beringia image volumes` (`crates/image/src/apfs.rs`); the script stays for setup's image chain until it moves |
| `tools/perf/prep-times.py`, `tools/debug/run-summary.py` | `prep-times.txt` and `summary.json` written by `beringia` (`crates/cli/src/run/common.rs`, `summary.rs`) |
| `tools/debug/fbshot.py` for a run's screenshots | `beringia debug fbshot` (`crates/cli/src/run/fb.rs`); the script went in step 9b (below) |
| `tools/net/beringia-net.sh` | `beringia net up\|down\|status` (`crates/cli/src/run/net.rs`); an experiment's actions get `BERINGIA_CLI` |
| `tools/archive/logarchive_cas.py` store and assemble (migrate, a one-time move, removed) | `beringia debug logarchive store\|assemble` (`crates/cli/src/run/logarchive.rs`); mirror and refs-missing stay with `tools/docs/archive_runs.py` until step 9 |
| `tools/disk/container-mount.sh` | `beringia image mount [-o ro\|readwrite] IMAGE MOUNTPOINT`, `-u MOUNTPOINT` (`crates/cli/src/run/mount.rs`) |
| `tools/debug/harvest.sh` | `beringia debug harvest [--clear] [IMAGE] [OUTDIR]` (`crates/cli/src/run/harvest.rs`): its own private mount namespace, the store in-process through `debug logarchive` as the run's owner |

## Where things moved (step 5, the entries, 2026-12-14)

| Before | Now |
|---|---|
| `scripts/run/boot.sh`, `stop.sh`, `disk-copy.sh`, `selftest.sh`, `console-check.sh` | `beringia boot`, `stop --run`, `disk copy\|attach`, `selftest`, `console-check` (`crates/cli/src/run/`) |
| `scripts/run/experiment.sh`, `chrome-demo.sh`, `boot-visual.sh` | `beringia experiment`, `demo chrome`, `debug boot-visual` |
| `scripts/run/desktop.sh`, `scripts/lib/display.sh`, `tools/beringia/runner.py`, `phases.py` | `beringia desktop [--stop]`, `display prereq\|side\|boot-args`, `start`, `stop`, `status`, `phases` (`crates/cli/src/desktop/`) |
| `tools/beringia/beringia` (Python): `exec`, `console`, `ping`, `mux`; `tools/beringia/proto.h` | `crates/cli/src/chan/`; `native/include/beringia/chan.h` (and `crates/abi`) |
| `tools/beringia/stats.py`, `logs.py`, `config.py` (`limits`) | `beringia stats`, `logs`, `config limits` (`crates/cli/src/panel/`, `settings.rs`); `beringia-core`'s config |
| `tools/beringia/doctor.py`, `kcrc.py`, `report.py` | `beringia doctor`, `report` (`crates/cli/src/host_check/`) |
| `tools/beringia/setup.py`, `kdk.py`, `macos.py`, `disk.py` | `beringia setup`, `macos install`, `disk find\|status\|init\|grow` (`crates/cli/src/install/`); the image scripts they run move in step 6 |
| `scripts/run/wsl-recover.sh` | `beringia.exe wsl restart --force` |
| `scripts/run/wsl-restart.ps1`, `wsl-watchdog.ps1`, `install-watchdog.ps1`, `tests/run/wsl-restart.ps1`, `watchdog-console.ps1` | `crates/winhost` (`beringia.exe wsl restart\|archive-logs`, `watchdog install\|uninstall\|status`; the watchdog is `beringiad.exe`, a logon task's program without a console) and its tests; the same files and log lines |
| the control panel's `beringia.exe` (`crates/app`) | `beringia-ui.exe`: `beringia` is the command line on both sides (user, 2026-12-14) |
| the scripts' own way to the program | `scripts/lib/env.sh` exports `BERINGIA_CLI` (the caller's, else `target/beringia`, `target/release`, `target/debug`) |

## Where things moved (step 9a, the docs' evidence and the runs, 2026-12-16)

The same rules, output and exit status; the tests moved with them. Old and new were run side by side on the same
input before the old went: the evidence check on every document and on 151 of the maintainer's ledgers, the archiver's
plans and a real move (the copies' contents, modes, times and extended attributes, and the archive list).

| Before | Now |
|---|---|
| `tools/docs/check_evidence.py`, `tests/tools/test_check_evidence.py` | `cargo xtask docs evidence` (`crates/runs/src/evidence.rs`, `crates/runs/tests/evidence.rs`) |
| `tools/docs/archive_runs.py`, `tests/tools/test_archive_runs.py` | `cargo xtask runs archive` (`crates/runs/src/archive.rs`, `crates/runs/tests/archive.rs`) |
| `tools/archive/logarchive_cas.py mirror\|refs-missing`, `tests/tools/test_logarchive_cas.py`; `crates/cli/src/run/logarchive.rs` | `crates/runs/src/logarchive.rs` (`mirror_refs`, `refs_missing_bytes`, with `store` and `assemble` for `beringia debug logarchive`) |

## Where things moved (step 9a, the offline analysers, 2026-12-16)

`beringia perf TOOL` (`crates/perf`; `beringia perf` lists the tools). On every input the Python read without
stopping, the Rust prints the same bytes and exits the same (side by side: boot-timeline 135 inputs, ktsum, spinsum,
topsum, summary and hcstats 285, frame-budget, rates and present-trace 327). Where the Python stopped with a traceback
the Rust prints `TOOL: <message>` and exits 1; usage errors and `--help` are clap's words, not argparse's; hcstats
lists the kinds by name where the Python's order changed from run to run. frame-budget reads apart a gpud line that
another process's line ran into (`n=0[1635226] ...`), which stopped the Python ([current issues](../current-issues.md)),
and skips a record it cannot read, with a count on stderr. boot-timeline has `--marks`, the milestones in the form
`ktsum --marks` takes (`tools/perf/boot-record.sh` computed them in Python).

| Before | Now |
|---|---|
| `tools/perf/boot-timeline.py`, `tests/tools/test_boot_timeline.py` | `beringia perf boot-timeline` (`crates/perf/src/boot_timeline.rs`, `crates/perf/tests/boot_timeline.rs`) |
| `tools/perf/ktsum.py`, `spinsum.py`, `topsum.py`, `summary.py`, `hcstats.py`; `tests/tools/test_perf_ktsum.py`, `test_perf_spinsum.py` | `beringia perf ktsum\|spinsum\|topsum\|summary\|hcstats` (`crates/perf/src/`, `crates/perf/tests/`) |
| `tools/perf/frame-budget.py` | `beringia perf frame-budget` (`crates/perf/src/frame_budget.rs`, tests from the Python's own output in `crates/perf/tests/fixtures/frame_budget/`) |
| `tools/debug/present_trace.py`, `tests/tools/test_present_trace.py` | `beringia perf present-trace` (`crates/perf/src/present_trace.rs`, `crates/perf/tests/present_trace.rs`) |
| `tools/debug/rates.py`, `tests/tools/test_rates.py` | `beringia perf rates` (`crates/perf/src/rates.rs`, `crates/perf/tests/rates.rs`); the file went with its last importers in step 9b (below) |

## Where things moved (step 9b, the evidence checkers, 2026-12-16)

`beringia check TOOL` (`crates/checks`; `beringia check` lists the tools): what reads a run's evidence and gives a gate
its verdict. On every input the Python read without stopping, the Rust reaches the same verdict with the same reasons
and prints the same bytes (391 inputs side by side; the differences are the program's name in usage and help, an
integer wider than 127 bits in the evidence, which the Rust refuses, and the quoting of a bad `frames.tsv` header).
Where the Python stopped with a traceback the Rust prints `TOOL: <message>` and exits 1. The gates call them through
`BERINGIA_CLI`: display acceptance (`display-check`), the e2e and stress tests (`fbcheck`, `logcheck`,
`login-check`); `boot-ui-check`, `display-write-check` and `readback-ab` are run by hand. Not yet run in a boot.

| Before | Now |
|---|---|
| `tests/acceptance/display_check.py`, `tests/tools/test_display_check.py` | `beringia check display-check` (`crates/checks/src/display_check.rs`, `crates/checks/tests/display_check.rs`) |
| `tests/e2e/fbcheck.py`, `tests/e2e/logcheck.py`, `tools/debug/login_check.py` and their tests | `beringia check fbcheck\|logcheck\|login-check` (`crates/checks/src/`, `crates/checks/tests/`) |
| `tests/gpu/boot_ui_check.py`, `tests/gpu/display_write_check.py`, `tools/debug/readback_ab.py` and their tests | `beringia check boot-ui-check\|display-write-check\|readback-ab` (`crates/checks/src/`, `crates/checks/tests/`) |

## Where things moved (step 9b, the debug tools, 2026-12-16)

`beringia debug TOOL`, and the screenshot format with its readers in `crates/shots`. On every input the Python read
without stopping, the Rust prints the same bytes (422 inputs side by side); the differences are the rulings of the
earlier groups (a traceback becomes `TOOL: <message>` and exit 1, clap's usage text, ASCII digits only) and these: a
PNG's bytes (another deflate; the pixels are the same), corrupt zlib data reported without zlib's detail, and
`fbshot --every` going on after a failed grab, where the script stopped.

| Before | Now |
|---|---|
| `tools/debug/shots.py`, `tools/archive/shots_to_png.py` and their tests | `crates/shots` (`src/lib.rs`, `src/legacy.rs`, `src/migrate.rs`: `beringia debug shots-to-png`; `crates/shots/tests/series.rs`, `crates/shots/tests/migrate.rs`) |
| `tools/debug/fbshot.py`, `tests/tools/test_fbshot.py` | `beringia debug fbshot` (`crates/cli/src/run/fb.rs`, `crates/cli/tests/fbshot.rs`) |
| `tools/debug/dyldsym.py`, `flush_trace.py`, `peek2bin.py`, `symbolize.py`, `vail_probe.py` and their tests | `beringia debug dyldsym\|flush-trace\|peek2bin\|symbolize\|vail-probe` (`crates/cli/src/debug/`) |
| `tests/stress/summary.py`, `tests/host/user_return_check.py` | `beringia debug stress-summary\|user-return-check` (`crates/cli/src/debug/`) |
| `crates/gpud/scripts/snap2png.py`, `trace-summary.py` | `beringia debug snap2png\|trace-summary` (`crates/gpud/src/snap.rs`, `trace_summary.rs`) |

## Where things moved (step 9b, the input injector, 2026-12-16)

`beringia input` (`crates/cli/src/input.rs`) writes the same records to `/dev/beringia-input` as `tools/input/inject.py`
did, built from `beringia_abi`'s `beringia_input_event` (generated from `native/include/beringia/abi.h`), so the record
has one definition. Side by side on 381 inputs, the device's bytes, stdout and exit status are the same; where the
script stopped with a traceback the Rust prints `beringia input: <message>` and exits 1. `tools/input/viewer.py`, the
software display path's window (`beringia demo`, `beringia experiment` without gpud), is `beringia-viewer`
(`crates/viewer`): egui drawn with glow on winit, not through eframe, whose events carry no Super key (Command). The
records and key names both use are `crates/input`. Replayed against the script's own classes on 367 event sequences
and 16 frames, and driven side by side under Xvfb (570 records): the same bytes, but for the wheel's tilt buttons 6
and 7, which now follow the script's own table (Tk 8.6 delivered them as vertical notches), and the order keys are
released in on focus loss.

| Before | Now |
|---|---|
| `tools/input/inject.py` | `beringia input` (`crates/cli/src/input.rs`, `crates/cli/tests/input.rs`) |
| `tools/input/viewer.py` | `beringia-viewer` (`crates/viewer`, tests in `crates/viewer/tests/`); the shared records and key names in `crates/input` |

## Where things moved (step 9b, the tests of scripts and two repository tools, 2026-12-16)

Each case of `tests/tools`' Python tests has a Rust test asserting the same thing, beside what it tests, run by `cargo
test`: they set up their own tree, HOME, `local.env` and `beringia` program instead of reading the machine's, so they
run on CI. Checks of a script's or a patch's text stay text checks where the line only runs in a boot; a few became
behaviour tests (stop's order, the kext list). `cargo xtask tree-inventory` and `cargo xtask clean` print what the
scripts printed (102 inputs side by side; where `clean.py` stopped with a traceback the Rust prints `clean: <message>`
and exits 1). `crates/app` runs a `dev.queue` reader with `python3` only when it is a `.py`.

| Before | Now |
|---|---|
| `tools/repo/tree_inventory.py`, `tools/worktree/clean.py` and their tests | `cargo xtask tree-inventory\|clean` (`xtask/src/tree_inventory.rs`, `clean.rs`; `xtask/tests/`) |
| `tests/tools/test_{boot_kernel,build_modules,unifiedlog_default,runs_dir,hosted_cpus,halt_report,one_golden,daemon_wiring}.py` | `crates/cli/tests/envsh.rs` |
| `tests/tools/test_{capture_start,disk_io,audio_host,audio_hal,audio_kext,metal_switch,metal_device_selectors,work_interval,stackshot}.py` | `xtask/tests/native.rs` (C harnesses in `xtask/tests/c/`) |
| `tests/tools/test_{wslconfig,wsl_logs,open_app,display_acceptance_image_patch,image_patch_data_only,entries_boot_the_golden_account,audio_install,chan_mux_place}.py`, `test_layout.py`, `test_stress_screen.py` | `xtask/tests/scripts.rs`, `xtask/tests/layout.rs`, `crates/cli/tests/stress_screen.rs` |

`tests/tools/scripts_lib_copy.py` went with its last user, `test_artifacts.py`, when the artifact registry moved.

`experiments/windows-display/`, the archived display experiments with three Python test scripts, was removed
(`5e0aac18b8`, the user's decision of 2026-12-16): nothing built or ran it, and docs/paths-moved.txt follows the
`tools/winview/` lines that pointed into it to the removal.

## Where things moved (step 9a, the build registry, 2026-12-16)

The same registry, manifests (byte for byte but the time), messages and exit status; one ruling: a stale artifact's
`fix:` line names `cargo xtask artifacts build NAME`, the command that is left. Old and new were run side by side on one
tree in 82 cases (each command, every staleness reason, the registry overrides, builds that fail or leave no output);
the tests moved with them. `beringia` checks in-process where it ran the Python as the tree's owner.

| Before | Now |
|---|---|
| `tools/build/artifacts.py`, `scripts/build/artifacts.sh`, `tools/build/build_artifacts.py` | `cargo xtask artifacts [--gate\|--order]`, `cargo xtask artifacts build` (`crates/artifacts/src/{registry,lib}.rs`) |
| `tools/build/manifest.py`, `tools/build/check_artifacts.py` | `cargo xtask artifacts manifest write\|check`, `cargo xtask artifacts check` (`crates/artifacts/src/manifest.rs`, `lib.rs`); `beringia desktop`, the warm-up and `xtask release` call `beringia_artifacts::check` |
| `tools/build/e2e_provenance.py summary` | `cargo xtask artifacts provenance` (`crates/artifacts/src/cli.rs`) |
| `tests/gates/preflight.py` | `crates/cli/src/run/preflight.rs` (in `beringia experiment`) |
| `tools/build/golden_digest.py` | `crates/cli/src/install/warm.rs` `digest`, which already kept the same file |
| `tests/tools/test_{artifacts,artifacts_tree,manifest,check_artifacts,check_artifacts_release,build_artifacts}.py`, `test_preflight.py`, `test_golden_digest.py` | `crates/artifacts/tests/artifacts.rs`, `crates/cli/src/run/preflight.rs`'s tests, `warm.rs`'s digest test; `test_artifacts_tree.py`'s case (the tree is the tool's, not the current directory's) is xtask's `root()` |

`tools/build/gen_ioaf2_aux.py` stays: it reads a KDK, and moves when it can be checked against one.

## Where things moved (step 9b, Route C's runner and docs check, 2026-12-16)

`cargo xtask route-c-e2e` runs the real-machine Route C gates as `tests/gpu/route-c-e2e.py` did: the same arguments,
builds, stage commands, logs, `summary.txt`, checklists and exit statuses (83 cases side by side against fakes of the
repository, HOME and cargo, including failing builds and stages, stale artifacts, signals and a stage timeout).
`cargo xtask docs route-c` is the documents' check (26 cases); it asks the runner in-process instead of starting it. A
traceback became `<tool>: <message>` and exit 1 (7 cases), and the runner runs in WSL only, as the rest of xtask.

| Before | Now |
|---|---|
| `tests/gpu/route-c-e2e.py` | `cargo xtask route-c-e2e` (`xtask/src/route_c_e2e.rs`, `xtask/tests/route_c.rs`) |
| `tests/gpu/route-c-docs-check.py` | `cargo xtask docs route-c` (`xtask/src/route_c_docs.rs`, `xtask/tests/route_c.rs`) |

The repository's last Python file is `tools/build/gen_ioaf2_aux.py`: it reads a KDK, and moves when it can be checked
against one.

## Where things moved (step 7, macOS guest programs, 2026-12-20)

Every program that runs inside macOS (except XNU kexts and `XnuCpuMetal.bundle`, which is step 8) is now a Rust crate
in the root workspace, cross-compiled for `x86_64-apple-darwin` by `cargo xtask macos [NAME...]` using
`gpu/cpu-metal/scripts/darwin-cc` (host clang, `BERINGIA_SDK`, `ld64.lld` with ad-hoc signing). Output paths under
`$BERINGIA_BUILD` stay unchanged so CLI entries, release packaging and tests work without path churn.

| Before | Now |
|---|---|
| `tools/beringia/chand.c`, `tools/beringia/build.sh` | `crates/guest-chand` (`beringia-chand`, built by `cargo xtask macos chand` for macOS and `cargo build -p beringia-guest-chand` for Linux tests) |
| `tools/fs/beringia-mount.c`, `tools/fs/build.sh` | `crates/guest-mount` (`beringia-mount`, built by `cargo xtask macos fs-mount`) |
| `tools/audio/hal/{BeringiaAudioPlugIn.c,halcore.h,Info.plist,build.sh}`, `xtask/tests/c/halcore.c` | `crates/guest-audio` (`BeringiaAudio.driver` Mach-O `MH_BUNDLE`, built by `cargo xtask macos audio-hal`, plist validated in Rust) |
| `tools/macos/{beringia-capture.m,capture-probe.m,sck-window.{m,h},capture-start.{c,h},capture_ring.c,test/capture_ring_test.c}`, `xtask/tests/c/capture_start_test.c` | `crates/guest-capture` (`beringia-capture`, `capture-probe`, `capture-ring-test`, and `libberingia_guest_capture.a` linked by `capture-chain-test`; `capture_ring.h` moved to `crates/gpud-loopclient/tests/c/`) |
| `tools/macos/{redwindow.m,windowlist.c,cgprobe.c,rawimgpatch.c,metaltest.m,gpuring.c,hcbench.c,fbpaint.c}`, `tools/macos/build.sh` | `crates/guest-probes` (built by `cargo xtask macos [NAME...]`) |
| `tools/macos/{ax-agent.m,ax-probe.m,vdisplay.m,ws-flatten.c,inputprobe.m,launch-app.sh}` | Removed (superseded by `crates/displays-agent` and `crates/guest-probes`) |
| `tools/init/`, `scripts/ramdisk/` | Archived in `experiments/early-boot/{init,ramdisk}` |

## Where things moved (step 8, Metal plugin, 2026-12-20)

`XnuCpuMetal.bundle` and its build orchestration are now Rust: `crates/metal-plugin` (`beringia-metal-plugin`,
linked as a Mach-O `MH_BUNDLE` with `objc2` / `block2` and `bindgen`-generated `xnu_m2v.h` bindings),
`crates/m2v-bridge`, and `cargo xtask metal [fetch|m2v|llvm|vkloader|lavapipe|bundle|all]`. The Darwin clang/CMake
cross-compilation wrappers (`gpu/cpu-metal/scripts/darwin-{cc,c++}`, `darwin.cmake`) remain in place for cross builds.

| Before | Now |
|---|---|
| `native/macos/metal-plugin/{XnuCpuMetalPlugin.mm,XnuCpuMetalShim.h,Info.plist}` | `crates/metal-plugin/` (`src/{device,shim,command,encoders,texture,buffer,library,pipeline,sync,codegen,object,oslog,mtl_types,format,metallib,perf,m2v}.rs`, `Info.plist`) |
| `gpu/cpu-metal/src/m2v-bridge/` | `crates/m2v-bridge/` |
| `gpu/cpu-metal/scripts/{fetch-sources,build-m2v,build-llvm,build-vkloader,build-lavapipe,build-bundle}.sh` | `cargo xtask metal [fetch\|m2v\|llvm\|vkloader\|lavapipe\|bundle\|all]` (`xtask/src/metal.rs`) |

## Where things moved (step 9 final, IOAF2 aux generator, 2026-12-21)

The repository's last Python file, `tools/build/gen_ioaf2_aux.py`, was ported to `cargo xtask ioaf2-aux`
(`xtask/src/ioaf2_aux.rs`, reusing `crates/kc/src/macho.rs`) and checked side by side against the 25F80 KDK on disk:
stdout and both generated files (`BeringiaIOAF2Aux.h`, `BeringiaIOAF2AuxStubs.inc`) match byte for byte apart from the
generator name comment. Zero `.py` files remain in the repository.

| Before | Now |
|---|---|
| `tools/build/gen_ioaf2_aux.py` | `cargo xtask ioaf2-aux` (`xtask/src/ioaf2_aux.rs`) |

## Consequences

- Shell and Python remain only as bootstraps until their parts are moved. The documents that describe them change with them.
- The C++ presenter and the WSLg viewer were retired in step 3, when `beringia-windows` took the desktop.
