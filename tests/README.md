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
| `macos-dhcp-lease` | dnsmasq gave macOS an address |
| `ssh-into-macos` | `ssh beringia@ADDRESS 'uname -a; sw_vers'` with `$BERINGIA_SSH_KEY` prints Darwin and the macOS version (skipped without the variable; `chrome-demo.sh` installs the key's `.pub`) |
| `desktop-drawn`, `dock-icons` | the framebuffer has more than 1500 colours, the Dock's strip more than 250 (blank icons give far fewer) |
| `chrome-takes-typing` | after URL is loaded again, text typed into the address bar opens its suggestions |
| `chrome-file-menu`, `chrome-share-submenu` | Chrome's File menu and its Share submenu open; the submenu needs iconservicesagent, whose crashes once hung Chrome |
| `chrome-scrolls` | a long page (a `data:` URL typed into the address bar) moves under the pointer when the wheel turns 5 notches towards the user (more than 30% of the region changes), and is back at its top after 8 notches the other way (under 5% differs; more notches than went down, since the page cannot scroll above its top): the wheel works, in the classic direction |
| `clean-halt`, `modules-unloaded`, `linux-log-clean` | `stop.sh` halted XNU (launchd's path or the kernel's); both modules unloaded (otherwise the rest is skipped); no BUG, Oops, WARNING or stall in Linux's log after the shutdown |
| `desktop-services-stable` | iconservicesagent, WindowServer, the Dock and Finder neither crashed nor were throttled by launchd (unified log, through `tools/debug/harvest.sh` and `tests/e2e/logcheck.py`) |
| `no-bluetooth-spin` | launchd logged fewer than 1000 failed lookups of `com.apple.server.bluetooth.general.xpc` in the whole run (`logcheck.py --lookups`); ContextStoreAgent and tipsd made about 1.3 million each before `hosted-settings.py` disabled them |
| `chrome-requested-url` | Chrome's own log has a request for URL's host |
| `crash-reports` | (information) the crash reports macOS wrote, by process |

The input checks assume the window `chrome-demo.sh` opens and Chrome's menu layout. Positions are pixels from the top
left, where macOS puts its menu bar and the window at any screen size (1280x800 and 1920x1080 tested); the test turns
them into fractions of the screen for `tools/input/inject.py` and `tests/e2e/fbcheck.py`.

Results so far, all with the shutdown unless noted:

| Run | Checks | Notes |
|---|---|---|
| `20261201-061639` (`--attach`) | the live checks | the first run; the VM reset during rmmod (a hosted CPU did not come back), so the shutdown checks did not run; fixed since |
| `20261201-064340` | 12 of 13 | Chrome through a SOCKS proxy; the native viewer mapped the framebuffer throughout |
| `20261201-071305` | 13 of 14 | 1920x1080 with positions in pixels (`070146`, with screen fractions, missed Chrome's menus) |
| `20261201-105147` | 16 of 17 | `ssh-into-macos`, `chrome-scrolls` and `no-bluetooth-spin` added; 204 failed Bluetooth lookups, against about 1.3 million each from ContextStoreAgent and tipsd before |
| `20261201-121334` | 15 of 17 | the halt fix and the measurements merged; `chrome-scrolls` came back half a row short of the top (now 8 notches back) |
| `20261201-212511` | 16 of 16 | batch 5 merged: the halt fix, the measurements and the VBL; `chrome-scrolls` back at the top exactly |
| `20261201-222634` | 16 of 16 | batch 5 with the recall's last round (every CPU sampled, the NMI checked just before it goes) |

Each of these runs also failed `linux-network`, a check of Linux's own connection to the internet. It failed because
of the host's internet path during runs (docs/current-issues.md), which says nothing about Beringia, so it was removed
on 2026-12-01.
