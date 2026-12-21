<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Applications and sound

Running applications in the hosted macOS. Part of [the usage guide](../usage.md).

## Running Google Chrome

Google's own Chrome for macOS (the universal DMG; it has an x86_64 slice and supports macOS 13 and later) runs in the
hosted macOS. It was first run on 2026-12-01 (run `20261201-050757`: Chrome 158, 4 CPUs, its page script running, shown
live on WSLg); run `20261201-054038` loaded `https://www.baidu.com`. Chrome is fetched on the Linux side and copied into a run's disk copy; nothing of it goes into the
repository.

```sh
scripts/apps/fetch-chrome.sh                       # as your user: $BERINGIA_WORK/apps/Google Chrome.app
make -C native/linux/host KDIR=$LINUX_KDIR && make -C native/linux/loader KDIR=$LINUX_KDIR   # as your user, just before the run
sudo beringia demo chrome [URL]              # default: the offline test page tools/macos/beringia.html
sudo env DISPLAY=:0 WAYLAND_DISPLAY=wayland-0 XDG_RUNTIME_DIR=/mnt/wslg/runtime-dir \
     beringia-viewer                               # the macOS screen in a window on the Windows desktop
sudo beringia stop --run && sudo beringia net down
```

- `fetch-chrome.sh` needs 7-Zip 24.01 or later: the DMG's blocks are XZ (ULMO), and Ubuntu 24.04's 7zip is 23.01. It
  fetches the official 7-Zip 25.01 build (checked against a pinned SHA-256) when there is no new enough one. It checks
  the framework's `Versions/Current` symlink and the x86_64 slice.
- `beringia demo chrome` boots the golden image (`BERINGIA_GOLDEN`, `scripts/lib/env.sh`) on the machine's hosted CPUs
  (`BERINGIA_NCPUS`, 8 by default: Linux CPUs 1-8) with the desktop boot arguments and the CPU Metal bundle. Eight
  are not yet faster than four; what holds them back is an open problem ([current-issues.md](../current-issues.md)).
  It installs Chrome to
  `/Applications`, puts the test page in `/Users/Shared`, and opens Chrome after the login through an Aqua LaunchAgent
  (`tools/macos/open-app.sh`, whose log and Chrome's own stderr are in `/var/tmp/`). It brings up the network and
  leaves the run going (`--keep-running`).
- Chrome's flags: no first-run dialogs, a mock keychain (`--use-mock-keychain`), software rendering and compositing
  (`--disable-gpu --disable-gpu-compositing`), no updater or background traffic, a throwaway profile, and its log on
  stderr. Override them with `BERINGIA_CHROME_FLAGS`. If helper processes fail, add `--no-sandbox`.
- Drive it from `beringia-viewer` (`crates/viewer`; `cargo xtask build` and `cargo xtask install` put it beside
  `beringia`), or script it: `sudo beringia input key cmd down`, `key l`, `key cmd up`,
  `text https://www.baidu.com`, `key return`.
- `beringia-viewer` keeps the WSL session alive. Started from a script, keep its `wsl.exe` in the foreground: WSL stops an
  idle distribution and would take the viewer and the network with it.
- Options after the URL go to `beringia experiment` as they are (`--do "250:..."`, actions while the run goes), and
  `BERINGIA_CHROME_SHOTS` replaces the screenshot times (default `120,240,360,480`).

## Safari and other applications

Safari is not on the system volume since macOS 13: it is in the App cryptex, an APFS image that macOS grafts at
`/System/Volumes/Preboot/Cryptexes/App`, where `/Applications/Safari.app` points. The image has it where a Mac has it:
setup's cryptexes step restores the update's `os.dmg` and `app.dmg` with macOS's own RawImagePatch
(`beringia image cryptexes`) and image.build puts them into Preboot's `cryptex1/current`
(`beringia image build`), so every golden image carries Safari, WebKit and their frameworks as the update does;
no run copies anything for it (`safari-loads-page` passed in e2e run `20261214-205617`, on 26.5.1).

The table below is from 26.0 on the single-volume image of 2026-12-01, before that.

What works (runs `20261201-130437`, `20261201-211554` and `20261201-233146`, 4 CPUs, 1920x1080, opened over ssh with
`open -a`):

| Application | Result |
|---|---|
| Safari 26.0 | Opens a window; loads a page served from Linux on `beringia0` and runs its script (`Safari/605.1.15`, WebKit's WebContent, Networking and GPU processes, Safari's History and SafeBrowsing services). An internet page (`image.baidu.com`, opened about 5 minutes after the boot) stayed blank: macOS resolved the name, but its TCP connections to every internet address (Baidu's, Apple's, Google's, Chrome's too) stayed in `SYN_SENT` until they timed out, while Chrome had loaded `www.baidu.com` earlier in the run. In run `20261201-211554` Safari opened `www.baidu.com` 150 s after the boot and stayed blank the same way, while Linux's own `curl` of that page timed out at the same moment: new connections from WSL to the internet were going unanswered ([current-issues.md](../current-issues.md)), not a Safari problem. Through the reverse SOCKS proxy on the Linux side, whose connections leave from Windows (as Chrome uses with `--proxy-server`), Safari loaded `www.baidu.com` with its images (run `20261201-233146`; macOS's proxy set with `networksetup -setsocksfirewallproxy Ethernet 192.168.77.1 1080`) |
| Notes, Calculator, TextEdit, System Settings | Each opens its window (in WindowServer's window list and on screen); System Settings shows its General pane. None wrote a crash report |

`tests/e2e/chrome-desktop.sh` checks Safari with a page it serves itself (`safari-loads-page`) and the four
applications (`apps-open`).

## Sound

The sound macOS plays comes out of Windows' default output device: `beringia-audiod` ([crates/audiod](../../crates/audiod/README.md))
reads it from `/dev/beringia/<N>/audio` and hands it to the desktop's window, which plays it (WASAPI); the entries that show
the desktop start audiod beside the window (`beringia display (crates/cli/src/desktop/display.rs)`, log `audiod-<tag>.log`). Build it once as the
tree's owner:

```sh
cargo xtask build --release          # $BERINGIA_BUILD/target/release/beringia-audiod, and beringia-fsd
```

Without it the desktop starts without sound. macOS's end is the sound card
`BeringiaAudio.driver` (build it with `cargo xtask macos audio-hal`; the desktop entry refuses to start without it) and
the kext `BeringiaAudio` in the prelinked kernel (`beringia kc full`). In macOS the output device is
"Beringia Audio"; the volume and mute in macOS act on it. No microphone yet. The whole path:
[the sound plan](../superpowers/plans/2026-12-12-sound.md).

## Probes inside macOS

`crates/guest-probes` and `crates/guest-capture` hold small macOS programs (window list, Metal test, capture, drawing
and benchmark probes), cross-built on Linux by `cargo xtask macos` into `$BERINGIA_BUILD/tools/macos/`. `beringia image patch probe-daemon` installs one in a run's image as a LaunchDaemon (or, with
`--agent`/`--aqua`, a LaunchAgent in the login window's or the user's session); its output goes to
`/var/tmp/LABEL.log`, which `tools/debug/run-files.sh RUN_ID /var/tmp/LABEL.log` copies out after the run.
