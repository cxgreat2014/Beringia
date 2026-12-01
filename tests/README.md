# tests/ (GPL-2.0-only)

- `host/`: the world-switch self-test of `beringia_host.ko` (M1) and the memory and FPU checks it runs
  (`tests/host/run.sh`).
- `e2e/`: end-to-end tests of a whole run, from the boot to the shutdown, against a real hosted macOS.
- `results/`: recorded results of milestone checks.

## End-to-end: the desktop and Google Chrome

```sh
sudo tests/e2e/chrome-desktop.sh [URL]                  # boots a run (scripts/run/chrome-demo.sh), tests it, stops it
sudo tests/e2e/chrome-desktop.sh --attach [URL]         # tests the run that is going, then stops it
sudo tests/e2e/chrome-desktop.sh --attach --keep-running   # only the checks that need no shutdown
sudo BERINGIA_SSH_KEY=$HOME/beringia-work/ssh/id_ed25519 tests/e2e/chrome-desktop.sh   # with the ssh check
```

It writes `<run dir>/e2e/result.txt`, one `PASS`, `FAIL` or `SKIP` line per check, and keeps the frames it
compared. The exit status is 0 only if no check failed. It takes about ten minutes with the boot.

| Check | What passes |
|---|---|
| `xnu-running` | the loader's `state` is `running` |
| `vmbus-off-hosted-cpus` | no VMBus channel targets a hosted CPU (boot.sh moved them; the moves are in `meta.txt`) |
| `linux-network` | Linux's network device received packets and `$BERINGIA_E2E_PROBE` (default Baidu) answered; on a failure `$BERINGIA_E2E_LAN` (a LAN address) is tried too, to tell the host's internet path from the VM |
| `macos-dhcp-lease` | dnsmasq gave macOS an address |
| `ssh-into-macos` | `ssh beringia@ADDRESS 'uname -a; sw_vers'` with `$BERINGIA_SSH_KEY` prints Darwin and the macOS version (skipped without the variable; `chrome-demo.sh` installs the key's `.pub`) |
| `desktop-drawn`, `dock-icons` | the framebuffer has more than 1500 colours, the Dock's strip more than 250 (blank icons give far fewer) |
| `chrome-takes-typing` | after URL is loaded again, text typed into the address bar opens its suggestions |
| `chrome-file-menu`, `chrome-share-submenu` | Chrome's File menu and its Share submenu open; the submenu needs iconservicesagent, whose crashes once hung Chrome |
| `chrome-scrolls` | a long page (a `data:` URL typed into the address bar) moves under the pointer when the wheel turns 5 notches towards the user (more than 30% of the region changes), and is back at its top after 5 notches the other way (under 5% differs): the wheel works, in the classic direction |
| `clean-halt`, `modules-unloaded`, `linux-log-clean` | `stop.sh` halted XNU (launchd's path or the kernel's); both modules unloaded (otherwise the rest is skipped); no BUG, Oops, WARNING or stall in Linux's log after the shutdown |
| `desktop-services-stable` | iconservicesagent, WindowServer, the Dock and Finder neither crashed nor were throttled by launchd (unified log, through `tools/debug/harvest.sh` and `tests/e2e/logcheck.py`) |
| `no-bluetooth-spin` | launchd logged fewer than 1000 failed lookups of `com.apple.server.bluetooth.general.xpc` in the whole run (`logcheck.py --lookups`); ContextStoreAgent and tipsd made about 1.3 million each before `hosted-settings.py` disabled them |
| `chrome-requested-url` | Chrome's own log has a request for URL's host |
| `crash-reports` | (information) the crash reports macOS wrote, by process |

The input checks assume the window `chrome-demo.sh` opens and Chrome's menu layout. Positions are pixels from the top
left, where macOS puts its menu bar and the window at any screen size (1280x800 and 1920x1080 tested); the test turns
them into fractions of the screen for `tools/input/inject.py` and `tests/e2e/fbcheck.py`.

First result (run `20261201-061639`, the run that tested xnulinux's Mesa patches, with `--attach`):
`xnu-running`, `vmbus-off-hosted-cpus`, `macos-dhcp-lease`, `desktop-drawn` (5555 colours), `dock-icons` (4326),
`chrome-file-menu` and `chrome-share-submenu` passed. `linux-network` failed: Linux's own `curl` got no answer about
11 minutes into the run (docs/current-issues.md); `chrome-takes-typing` failed with it, because the page could not be
loaded again. The shutdown checks did not run: a hosted CPU did not come back after the halt and the VM reset during
rmmod (docs/current-issues.md); `stop.sh` now takes the fail-fast settings off before it unloads, and the test limits
`stop.sh` to ten minutes.

Second result (run `20261201-064340`, with Chrome through a SOCKS proxy, `--keep-running`): eight checks passed,
`chrome-takes-typing` included; `linux-network` failed again, and the router on the LAN answered at the same time,
so the failing part is the host's path to the internet (docs/current-issues.md).
Then the same run with `--attach` and the shutdown: 12 of 13 checks passed. The halt was clean, Linux's log had no
error, iconservicesagent, WindowServer, the Dock and Finder had no crash or throttling, and Baidu was in Chrome's log.
`linux-network` failed for the same reason, with the LAN answering. The native viewer had the framebuffer mapped
throughout; the modules unloaded, and the viewer ended on the SIGBUS of its revoked mapping.

At 1920x1080 (`BERINGIA_FB=1920x1080`) the first version's screen-fraction positions missed Chrome's menus (run
`20261201-070146`), so positions are now pixels from the top left. This version, run `20261201-071305` at 1920x1080
from the boot to the shutdown: 13 of 14 checks passed, the Chrome checks and `modules-unloaded` included, with the
native viewer mapping the framebuffer until the end; `linux-network` failed with the LAN answering.

With `ssh-into-macos`, `chrome-scrolls` and `no-bluetooth-spin` (run `20261201-105147`, 1920x1080, from the boot to the
shutdown, `BERINGIA_SSH_KEY` set): 16 of 17 checks passed. ssh answered with Darwin 25.0.0 and macOS 26.0 (25A353);
5 notches changed the whole page region and 5 back restored it exactly; the run had 204 failed Bluetooth lookups
(WindowServer's at login), against about 1.3 million each from ContextStoreAgent and tipsd before. `linux-network`
failed as before (the host's internet path).
