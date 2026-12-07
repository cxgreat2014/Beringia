# tools/ (GPL-2.0-only; tools/kc BSD-3-Clause)

| Directory | What |
|---|---|
| `build/` | Build helpers for the kexts (`iig_fixup.py`, `gen_ioaf2_aux.py`) |
| `kc/` | Prelinked kernel builder: the kernel plus Apple kexts linked with OpenCorePkg ([kc/README.md](kc/README.md)); `scripts/kc/build-full.sh` drives it |
| `disk/` | The system image, an APFS container built with Safari's App cryptex, the framework links and the bring-up overrides (`build-container.sh`); changes to a mounted system image: hard-link repair (`mtree.py`), the test account and automatic login (`gui-user.py`), hosted settings, Remote Login (`remote-login.py`), the Windows folders (`windows-share.py`), the console channel's daemon (`chan-daemon.py`), copying files in, probes, TCC grants ([disk/README.md](disk/README.md)) |
| `debug/` | Run-time debugging ([../docs/debugging.md](../docs/debugging.md)): `symbolize.py` (kernel addresses), `dyldsym.py` (user addresses in the dyld shared cache), `peek2bin.py` (memory peeks to a binary), `fbshot.py` (screenshots of the framebuffer), `shots.py` (the screenshot series' format: lossless PNGs and `frames.tsv`, a repeated frame a line and not a file; `shots.cs` writes it for `boot-visual.ps1`, `gpu/remote/shots.c` for beringia-gpud and the viewer), `harvest.sh` (macOS's own logs from the image), `run-summary.py` (summary.txt/json of a run directory), `run-files.sh` (files from a finished run's image) |
| `input/` | `inject.py` (keys, text, pointer moves, clicks and the scroll wheel to `/dev/beringia-input`) and `viewer.py` (a live window with keyboard, pointer and wheel, on WSLg or any X11/Wayland display) |
| `viewer/` | `beringia-viewer`, the native Wayland viewer (maps the framebuffer, copies and damages only the changed tiles, 60 fps on WSLg; keyboard and pointer as `viewer.py`), and `fbgen`, a test-pattern source for it ([../docs/usage.md](../docs/usage.md#the-native-viewer)) |
| `perf/` | `fbperf`: the hosted macOS's new frames per second (tile compare of the mapped framebuffer, 240 looks a second), the hosted CPUs' load, and input-to-pixel latency (events through `/dev/beringia-input`); `fbperf.sh` puts its numbers in the run directory, `chrome-set.sh` runs the standard set on Chrome, `summary.py` compares runs, `macos-top.sh` and `topsum.py` name the busiest processes inside macOS, `linux-cpu.sh` gives Linux's view of its CPUs, `hcbench.sh` runs the kernel-path microbenchmarks on Linux and in macOS and `hcstats.py` what each kind of host call costs ([../docs/usage.md](../docs/usage.md#measuring-the-display)) |
| `fs/` | BeringiaFS's Linux server (`beringia-fsd`), macOS's mount helper (`beringia-mount`) and `beringia-fs.sh`, which starts the server for a run: Windows folders as `/Volumes/NAME` without the network ([fs/README.md](fs/README.md)) |
| `beringia/` | `beringia exec` and `beringia console`: commands and a login shell in macOS over the console channel, without the network; `beringia-chand`, macOS's end, and the protocol ([beringia/README.md](beringia/README.md)) |
| `net/` | `beringia-net.sh up/down/status`: the Linux end of macOS's `en0` (address, DHCP and DNS with dnsmasq, NAT); `beringia-share.sh prepare/up/down/status`: Windows folders for macOS (Samba on `beringia0` only, a per-run account and password), mounted in macOS by `share-mount.sh` ([../docs/usage.md](../docs/usage.md#windows-folders-in-macos)) |

With two instances ([../docs/adr/0009-two-instances.md](../docs/adr/0009-two-instances.md)), the tools take the
instance from `BERINGIA_INSTANCE`: `beringia-net.sh` sets up `beringiaN` on 192.168.(77+N).0/24, `inject.py` (`-i N`),
`viewer.py`, `fbshot.py` and `beringia-viewer` (`--instance N`) and `fbperf` use `/dev/beringia-fbN` and
`/dev/beringia-inputN`, `fbperf.sh` and `chrome-set.sh` the instance's run directory. An explicit device path still
wins.
| `macos/` | Small macOS programs used as probes (window list, Metal test, input, network, drawing; `hcbench.c`, kernel-path microbenchmarks that also build for Linux), cross-built on Linux by `build.sh` and installed with `disk/probe-daemon.py`; `metal-remote.sh` runs the Metal test on the CPU device and on the host's GPU in turns ([../gpu/dxg/README.md](../gpu/dxg/README.md#the-macos-half-verified)) |
| `init/` | A minimal hand-written `launchd` and `hello` for early ramdisk bring-up |
