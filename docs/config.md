<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Beringia Configuration (`~/.config/beringia/config.toml`)

User-facing settings live in `~/.config/beringia/config.toml` (override path with `BERINGIA_CONFIG`).
Developer build paths remain in `$BERINGIA_ROOT/local.env` (`NAME=VALUE` and `: "${NAME:=VALUE}"` lines; anything else is an
error that names the line). When `scripts/lib/env.sh` is sourced (it asks `beringia env --shell`, crates/core),
any variable already set in the environment or `local.env` takes precedence over `config.toml`.

`beringia config limits` prints, as JSON, what this machine allows the configuration page: `carve_gib`, the memory macOS can have without a change to `.wslconfig` (BERINGIA_CARVE's ranges that the kernel's command line reserves), and `linux_cpus`.

## CLI

```sh
beringia config show [--json]
beringia config get KEY [--json]
beringia config set KEY VALUE [--json]
```

Invalid keys or out-of-range values print the valid range to stderr and exit with code `2`.
`paths.osk_file` stores only the file path; `beringia config` never reads or prints the key file's contents.

## Keys

| Key | Type | Valid values | Default | Environment variable | Notes |
|---|---|---|---|---|---|
| `cpus` | int | `1`–`64` | `8`, or half of the machine's CPUs where that is fewer | `BERINGIA_NCPUS` | The default hosted CPUs per run (`beringia boot --cpus`, [ADR 0019](adr/0019-dynamic-multi-instance.md)). When `BERINGIA_INSTANCE` is set without `BERINGIA_NCPUS_<N>`, defaults to half so two instances share the machine automatically |
| `memory.low_gib` | int | `1`–`3` | `3` | — | The part below 4 GiB of what `.wslconfig`'s `memmap=` reserves for macOS (GiB). beringia-ui.exe sets it with the reservation it writes; no boot reads it: a run takes all of the reservation |
| `memory.high_gib` | int | `0`–`128` | `4` | — | The part above 4 GiB of that reservation (GiB); as `memory.low_gib` |
| `display.path` | string | `gpu`, `software` | `gpu` | `BERINGIA_DISPLAY_PATH` | `gpu` uses `beringia_metal=2 beringia_present=2`; `software` switches both to `0` in `beringia desktop` |
| `display.width` | int | `640`–`4096`, multiple of 8 | `1280` | `BERINGIA_FB` (`WxH`) | Boot framebuffer width (`beringia boot:131`, `native/linux/loader/main.c:276` `fb=WIDTHxHEIGHT`) |
| `display.height` | int | `480`–`4096` | `800` | `BERINGIA_FB` (`WxH`) | Boot framebuffer height (`native/linux/loader/main.c:276`) |
| `network.enabled` | bool | `true`, `false` | `true` | `BERINGIA_NETWORK_ENABLED` (`1`/`0`) | Controls whether `beringia desktop` brings up `beringia net` |
| `share.drives` | bool | `true`, `false` | `true` | `BERINGIA_SHARE_DRIVES` (`1`/`0`) | Native `BeringiaFS` auto-mount of all Windows drives as `/Volumes/C`, `/Volumes/D`… ([ADR 0010](adr/0010-host-filesystem.md), [ADR 0020](adr/0020-windows-binaries-and-install.md)) |
| `share.windows_dir` | string | path or `""` | `""` | `BERINGIA_SHARE_WINDOWS_DIR` | Legacy optional SMB single-folder share (CLI only) |
| `boot.verbose` | bool | `true`, `false` | `false` | `BERINGIA_BOOT_VERBOSE` (`1`/`0`) | When `false`, strips `-v debug=0x8 serial=3 startup_debug=1` in `beringia desktop` |
| `instance` | int | `0`–`63` | `0` | `BERINGIA_INSTANCE` | Hosted instance index ([ADR 0019](adr/0019-dynamic-multi-instance.md)); only exported when non-zero |
| `paths.assets` | string | path or `""` | `""` | `BERINGIA_ASSETS` | Directory holding macOS 26.5.1 (25F80) assets and golden image |
| `paths.kdk` | string | path or `""` | `""` | `BERINGIA_KDK` | Extracted Apple KDK directory |
| `paths.osk_file` | string | path or `""` | `""` | `BERINGIA_OSK_FILE` | Path to the 64-byte DSMOS key file (contents never printed) |
| `disk.vhdx` | string | Windows path | `""` | — | The user's system disk, a VHDX (beringia-ui.exe makes and attaches it; `crates/cli/src/install/user_disk.rs`) |
| `disk.uuid` | string | GUID | `""` | `BERINGIA_SYSTEM_UUID` | The UUID of the APFS container on that disk (the golden image is a bare container), by which WSL's side finds it; set: `beringia desktop` boots it as it is (its writes kept), not a snapshot of the golden image |
| `display.scale` | string | `default`, `larger`, `space` | `default` | — | beringia-ui.exe's 缩放; kept for macOS's display modes (not yet applied at boot) |
| `display.refresh` | int | `60`, `120`, `144` | `60` | — | beringia-ui.exe's 刷新率; kept for the desktop window's frame rate (not yet applied) |
| `display.mode` | string | `desktop`, `borderless`, `windows` | `desktop` | — (`BERINGIA_DISPLAY_MODE` wins, for a test) | `beringia desktop` starts the window in this mode ([usage](usage/display.md#borderless-windows)) |
| `display.menubar` | string | `shown`, `hidden` | `shown` | — (`BERINGIA_DISPLAY_MENUBAR` wins) | the windows-only mode: whether macOS's menu bar is a window of its own (the menus opened from it are shown either way) |
| `display.redock` | string | `full`, `explicit` | `full` | — (`BERINGIA_DISPLAY_REDOCK` wins) | Hybrid (`borderless`) mode re-dock policy: `full` requires the detached window's entire bounds inside the macOS desktop window (with drop-zone preview); `explicit` requires holding `Alt` on drop (live hot-switched) |
| `display.gpu` | string | `auto`, `software`, or `vendor:device` hex (e.g. `10de:28a0`) | `auto` | — | Selects the host Vulkan GPU adapter for `beringia-gpud` (`beringia gpus`) or forces software rendering |
| `sound.output` | string | device name or `""` | `""` | — | Windows output device for macOS's sound; `""`: Windows' default |
| `sound.input` | string | device name or `""` | `""` | — | Windows input device for macOS's microphone; `""`: Windows' default |
| `sound.mic_on_demand` | bool | `true`, `false` | `true` | — | Open the microphone only while macOS records |
| `input.win_as_cmd` | bool | `true`, `false` | `true` | — | The Windows keys are Command in the desktop window; `false`: they stay Windows' |
| `input.natural_scroll` | bool | `true`, `false` | `true` | — | `false` reverses the wheel in the desktop window (macOS keeps natural scrolling on) |
| `input.scroll_speed` | string | `slow`, `medium`, `fast` | `medium` | — | The wheel in the desktop window: ×0.5, ×1, ×2 (the pointer is absolute: its speed is Windows') |
| `input.ime_mode` | string | `macos`, `windows` | `macos` | — | Single-owner mutually exclusive IME (`v1.2.0`, hot-switched): `macos` disables Windows IME (`ImmAssociateContextEx`) while the macOS window is focused so macOS owns CJK input exclusively; `windows` locks macOS to US ASCII (`TISSelectInputSource`) and commits Windows IME text via `SendText` |
| `input.ime_passthrough` | bool | `true`, `false` | `true` | — | Legacy alias retained for compatibility; superseded by `input.ime_mode` |
| `network.host_dns` | bool | `true`, `false` | `true` | `BERINGIA_HOST_DNS` (`1`/`0`) | Forward Windows/WSL `/etc/resolv.conf` upstream DNS servers into macOS `dnsmasq` |
| `share.clipboard` | bool | `true`, `false` | `true` | — | Bidirectional text and PNG image clipboard synchronization between Windows and macOS |
| `share.clipboard_files` | bool | `true`, `false` | `true` | — | Zero-copy clipboard file path sync over `BeringiaFS` (`/Volumes/<Drive>/...`) |
| `guest.trim` | bool | `true`, `false` | `true` | — | Run versioned idempotent `beringia-trim` in macOS (disables Spotlight on mounted drives and heavy idle daemons) |
| `guest.sync_timezone` | bool | `true`, `false` | `true` | — | Sync macOS `/etc/localtime` to the host system IANA timezone at boot |
| `startup.autostart` | bool | `true`, `false` | `false` | — | Start macOS at Windows sign-in (beringia-ui.exe registers it) |
| `startup.on_close` | string | `keep`, `sleep` | `keep` | — | Closing the desktop window: macOS keeps running, or warm-suspends via `BERINGIA_CTL_SUSPEND` |
| `startup.idle_suspend_mins` | int | `0`–`1440` | `0` | — | Idle auto-suspend timeout in minutes (`0` disables auto-suspend; warm RAM-resident pause with ~2 s resume) |
| `disk.auto_snapshots` | bool | `true`, `false` | `true` | — | beringia-ui.exe takes a snapshot of the system disk at the first start of a day (and before an update) and keeps the newest seven automatic ones (`crates/app/src/snapshots.rs`) |
| `disk.grow_pending` | bool | `true`, `false` | `false` | — | Set when beringia-ui.exe grew the disk file; the next run's macOS grows its APFS container (`diskutil apfs resizeContainer`) and beringia-ui.exe clears it |
| `dev.queue` | string | path or `""` | `""` | — | Developer mode: optional external queue-reader executable whose JSON output `beringia-ui.exe`'s developer queue page renders |
