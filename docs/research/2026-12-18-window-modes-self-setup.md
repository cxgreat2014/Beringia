<!-- SPDX-License-Identifier: GPL-2.0-only -->
# The borderless and windows modes on a self-setup install: the window could not reach the agent

2026-12-18. macOS 26.5.1 (25F80), distribution `BeringiaFirstRun` (package of `f9931e1f`, the CLI and the window
program replaced by builds of `91962687` and then of this fix). Evidence: runs `20261218-153244` and
`20261218-153510` (the two faults), `20261218-154803` (borderless) and `20261218-160615` (windows) with the fix. The
logs and the recordings are on the PC under `r0/scratchpad/sdd/2026-12-18-video2/`.

## What was seen

With `display.mode` set to `borderless` or `windows`, macOS started and the desktop window showed display 1, but no
window ever left it and the windows mode showed nothing at all: the window's log never said `agent linked`.

## Two causes, one after the other

1. **The window asked the wrong distribution.** `beringia desktop` gave the window program `--distro` from
   `WSL_DISTRO_NAME` read straight from the environment (`crates/cli/src/desktop/desktop.rs`). The control panel and
   the documents start it through `sudo`, whose `env_reset` drops that variable, so the window got an empty name, and
   `wsl.exe` without `-d` ran in the PC's default distribution: run `20261218-153244`'s window log has
   `getpwnam(beringia) failed`. `machine::wsl_distro` already reads the name with the fallback (`/etc/wsl.conf`'s
   and the registry's); the desktop now uses it in both places.
2. **The agent's control ran as a user that is not there.** The window's command was
   `beringia exec -u beringia -- beringia-displays-agent --ctl` (`crates/windows/src/link.rs`). `beringia` is the
   account of an image that Beringia warmed; a system the user set up themselves has the account they made. Run
   `20261218-153510`'s window log has `beringia: no user beringia`. Without `-u`, `exec` runs as the channel
   daemon's account, which is the logged-in user: the one the agent runs as.

## Checked

Run `20261218-154803` (borderless): `display 2 is 2048x1152 at 1280,-1`, `agent linked`, Calculator and Finder
carried out of the desktop window and back. Run `20261218-160615` (windows): Safari, Finder, Calculator and the menu
bar each a window of their own. Tests: `the_window_is_told_the_distribution_also_under_sudo`,
`the_wsl_command_runs_the_agents_ctl_as_the_account`.

Not checked: an image warmed by Beringia (its account is `beringia`, which is also the one the channel daemon runs
as, so the command without `-u` reaches the same user; no boot of such an image was made with this change).
