#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""System settings the hosted macOS needs, written into a mounted system image (run as root; for a container, its Data
volume, as tools/disk/container-mount.sh mounts it read-write: everything below is on it).

    hosted-settings.py MOUNTPOINT

From xnulinux's scripts/mk-macvm-disk.sh (github.com/AFK-surf/xnulinux at dc8b093, GPL-2.0-only), the parts that apply:

- /private/etc/sysctl.conf: kern.memorystatus_highwater_enabled=0. The CPU Metal device does a GPU's work in the process
  that asks for it (WindowServer, WebKit's GPU process), over the jetsam high-water marks set for a real GPU's clients;
  with them on, the plugin's Vulkan device fails in WindowServer with OutOfMemory(Host). launchd applies sysctl.conf.
- /Library/Preferences/com.apple.keyboardtype.plist: the type of BeringiaInput's keyboard (vendor 0x1209, product 1:
  "1-4617-0") as ANSI (40), as Keyboard Setup Assistant records a keyboard it cannot identify. What actually keeps the
  assistant away at login is BeringiaInput reporting its identity (vendor 0x1209 / product 1); this plist is the
  belt-and-suspenders (run 20261129-201117).
- No display or system sleep (a LaunchDaemon running pmset): a hosted display has no one to wake it, and its sleep locks
  the session after ten idle minutes.
- No screen saver (a LaunchAgent writing the user's per-host setting at login): after its idle time it plays the aerial
  video, decoded in software, which takes the CPUs, then locks the session.

Beringia's own:

- ContextStoreAgent and tipsd off for uid 501 (gui-user.py's account), in launchd's per-user overrides
  (/private/var/db/com.apple.xpc.launchd/disabled.501.plist, tools/disk/launchd-disabled.py --user): with bluetoothd
  disabled (no controller, tools/disk/build-container.sh) both retry com.apple.server.bluetooth.general.xpc without
  pause, about 1.3 million failed lookups each over run 20261201-054038, every one logged by launchd.
- siriactionsd off for uid 501 at login: it starts WorkflowKit's BackgroundShortcutRunner
  (com.apple.WorkflowKit.BackgroundShortcutRunner.sb), which in the hosted system spins at 98-99% of one CPU with no
  automations to run. In run 20261204-084704's guest top (macos-top.sh) it was the largest CPU user during the boot
  window, ahead of WindowServer (5-21%), with the guest at 0% idle; Shortcuts automation has nothing to do here.

The scroll wheel's classic direction is the account's own preference: tools/disk/gui-user.py sets it with the account.
"""
import importlib.util
import os
import plistlib
import sys

SPIN_AGENTS = ["com.apple.ContextStoreAgent", "com.apple.tipsd", "com.apple.siriactionsd"]
GUI_UID = 501   # tools/disk/gui-user.py's default account


def dump(path, value, mode=0o644):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        plistlib.dump(value, f)
    os.chown(path, 0, 0)
    os.chmod(path, mode)


def launchd_disabled():
    spec = importlib.util.spec_from_file_location(
        "launchd_disabled", os.path.join(os.path.dirname(os.path.abspath(__file__)), "launchd-disabled.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def main():
    if len(sys.argv) != 2:
        sys.exit("usage: hosted-settings.py MOUNTPOINT")
    root = sys.argv[1]
    # a single-volume image's root, or a container's Data volume (where private/var/db is), as launchd-disabled.py takes
    if not os.path.isdir(os.path.join(root, "System/Library")) and \
       not os.path.isdir(os.path.join(root, "private/var/db")):
        sys.exit("%s does not look like a mounted system volume" % root)

    path = os.path.join(root, "private/etc/sysctl.conf")
    lines = open(path).read().splitlines() if os.path.exists(path) else []
    lines = [l for l in lines if not l.startswith("kern.memorystatus_highwater_enabled")]
    lines.append("kern.memorystatus_highwater_enabled=0")
    with open(path, "w") as f:
        f.write("\n".join(lines) + "\n")
    os.chown(path, 0, 0)
    os.chmod(path, 0o644)

    path = os.path.join(root, "Library/Preferences/com.apple.keyboardtype.plist")
    prefs = plistlib.load(open(path, "rb")) if os.path.exists(path) else {}
    prefs.setdefault("keyboardtype", {})["1-4617-0"] = 40
    with open(path, "wb") as f:
        plistlib.dump(prefs, f)
    os.chown(path, 0, 0)
    os.chmod(path, 0o644)
    dump(os.path.join(root, "Library/LaunchDaemons/org.beringia.awake.plist"), {
        "Label": "org.beringia.awake", "RunAtLoad": True,
        "ProgramArguments": ["/usr/bin/pmset", "-a", "displaysleep", "0", "sleep", "0", "disksleep", "0"]})
    dump(os.path.join(root, "Library/LaunchAgents/org.beringia.nosaver.plist"), {
        "Label": "org.beringia.nosaver", "RunAtLoad": True, "LimitLoadToSessionType": "Aqua",
        "ProgramArguments": ["/usr/bin/defaults", "-currentHost", "write", "com.apple.screensaver", "idleTime", "-int",
                             "0"]})
    spin_agents = list(SPIN_AGENTS)
    # High-refresh A/B only: the latency histogram showed iconservicesagent issuing as many command waits as
    # WindowServer on the same remote queue. This is opt-in; a normal desktop keeps its icon service.
    if os.environ.get("BERINGIA_DISABLE_ICONSERVICES") == "1":
        spin_agents.append("com.apple.iconservicesagent")
    launchd_disabled().update(root, spin_agents, True, uid=GUI_UID)
    print("hosted-settings: sysctl.conf (memorystatus high-water off), keyboard type ANSI, no sleep, no screen saver, "
          "%s off for uid %d" % (" and ".join(a.split(".")[-1] for a in spin_agents), GUI_UID))


if __name__ == "__main__":
    main()
