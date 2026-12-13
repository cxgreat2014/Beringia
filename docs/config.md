<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Beringia Configuration (`~/.config/beringia/config.toml`)

User-facing settings live in `~/.config/beringia/config.toml` (override path with `BERINGIA_CONFIG`).
Developer build paths remain in `$BERINGIA_ROOT/local.env`. When `scripts/lib/env.sh` is sourced,
any variable already set in the environment or `local.env` takes precedence over `config.toml`.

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
| `cpus` | int | `1`–`64` | `8`, or half of the machine's CPUs where that is fewer | `BERINGIA_NCPUS` | The machine's hosted CPUs, Linux CPUs 1 and up (`scripts/lib/env.sh`, `scripts/run/boot.sh`, `native/linux/loader/main.c` `ncpus=`). One run has all of them; two instances at once have half each ([ADR 0009](adr/0009-two-instances.md)) |
| `memory.low_gib` | int | `1`–`3` | `3` | `BERINGIA_MEM_LOW_GIB` | Low carve-out below 4 GiB (GiB; requires WSL restart to change `.wslconfig` `memmap=`) |
| `memory.high_gib` | int | `0`–`128` | `4` | `BERINGIA_MEM_HIGH_GIB` | High carve-out above 4 GiB (GiB; requires WSL restart to change `.wslconfig` `memmap=`) |
| `display.path` | string | `gpu`, `software` | `gpu` | `BERINGIA_DISPLAY_PATH` | `gpu` uses `beringia_metal=2 beringia_present=2`; `software` switches both to `0` in `scripts/run/desktop.sh` |
| `display.width` | int | `640`–`4096`, multiple of 8 | `1280` | `BERINGIA_FB` (`WxH`) | Boot framebuffer width (`scripts/run/boot.sh:131`, `native/linux/loader/main.c:276` `fb=WIDTHxHEIGHT`) |
| `display.height` | int | `480`–`4096` | `800` | `BERINGIA_FB` (`WxH`) | Boot framebuffer height (`native/linux/loader/main.c:276`) |
| `network.enabled` | bool | `true`, `false` | `true` | `BERINGIA_NETWORK_ENABLED` (`1`/`0`) | Controls whether `scripts/run/desktop.sh` brings up `tools/net/beringia-net.sh` |
| `share.windows_dir` | string | path or `""` | `""` | `BERINGIA_SHARE_WINDOWS_DIR` | Optional Windows folder to share with macOS |
| `boot.verbose` | bool | `true`, `false` | `false` | `BERINGIA_BOOT_VERBOSE` (`1`/`0`) | When `false`, strips `-v debug=0x8 serial=3 startup_debug=1` in `scripts/run/desktop.sh` |
| `instance` | int | `0` or `1` | `0` | `BERINGIA_INSTANCE` | Hosted instance index (`docs/adr/0009-two-instances.md`); only exported when non-zero |
| `paths.assets` | string | path or `""` | `""` | `BERINGIA_ASSETS` | Directory holding macOS 26 (25A353) assets and golden image |
| `paths.kdk` | string | path or `""` | `""` | `BERINGIA_KDK` | Extracted Apple KDK directory |
| `paths.osk_file` | string | path or `""` | `""` | `BERINGIA_OSK_FILE` | Path to the 64-byte DSMOS key file (contents never printed) |
| `disk.vhdx` | string | Windows path | `""` | — | The user's system disk, a VHDX (beringia.exe makes and attaches it; `tools/beringia/disk.py`) |
| `disk.ptuuid` | string | GUID | `""` | `BERINGIA_SYSTEM_PTUUID` | That disk's GPT GUID, by which WSL's side finds it; set: `scripts/run/desktop.sh` boots it as it is (its writes kept), not a snapshot of the golden image |
| `dev.queue` | string | path or `""` | `""` | — | Developer mode: the run queue's reader (r0's `runq-list.py`) whose JSON beringia.exe's queue page shows |
