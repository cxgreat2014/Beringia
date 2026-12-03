#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Write com.apple.CoreDisplay preferences into a mounted macOS image (T13 experiments).

    core-display-prefs.py MOUNT [GPUWRANGLER] [IOPRESENTMENT]

GPUWRANGLER: 0 writes useGPUWrangler = false (CGXMappedDisplayStart takes the IOFramebuffer producer instead of
the GPUWrangler GPU objects); anything else leaves the key alone.
IOPRESENTMENT: 1 writes useIOP + the per-GPU switches + displaySurfaceUsesIOSurface = true.  CoreDisplay's
Display::GetCurrentSurface (0x7ff804fee0c8) and Display::GetNextSurface (0x7ff804fee4de) both take the
DisplaySurfacePool branch only when UseIOPresentment() is true and DAT_7ff843a15873 == 1; that global is
GetBoolCFPreference("displaySurfaceUsesIOSurface", 0) in CGXMappedDisplayStart (0x7ff80505d1ca), so without
it the surface's __IOSurface* stays null and the type-4 plane words stay zero.  Anything else leaves the keys
alone.

The plist lives in the system domain (/Library/Preferences), which WindowServer reads as root; the earlier
useGPUWrangler experiment proved the file is honoured (the "Creating FB" GPU-path log disappeared).
"""
import os
import plistlib
import sys


def main():
    if len(sys.argv) < 2:
        sys.exit("usage: core-display-prefs.py MOUNT [GPUWRANGLER] [IOPRESENTMENT]")
    mnt = sys.argv[1]
    gpuwrangler = sys.argv[2] if len(sys.argv) > 2 else "1"
    iopresentment = sys.argv[3] if len(sys.argv) > 3 else "0"
    if gpuwrangler != "0" and iopresentment != "1":
        print("core-display-prefs: preferences left at the defaults")
        return
    directory = os.path.join(mnt, "Library/Preferences")
    path = os.path.join(directory, "com.apple.CoreDisplay.plist")
    data = {}
    if os.path.exists(path):
        with open(path, "rb") as f:
            try:
                data = plistlib.load(f)
            except Exception:
                data = {}
    if gpuwrangler == "0":
        data["useGPUWrangler"] = False
        print("core-display-prefs: useGPUWrangler = false")
    if iopresentment == "1":
        # CGXMappedDisplayStart reads the CFPreference "useIOP" (CFString 0x7ff84051e258, default 0) and the
        # per-GPU switches, then UseIOPresentment() disables itself unless the vendor mask matches; set them all.
        for key in ("useIOP", "useIOP_onNVIDIA", "useIOP_onAMD", "useIOP_onAPV", "useIOP_onIG"):
            data[key] = True
        # The second gate: GetBoolCFPreference("displaySurfaceUsesIOSurface", 0) (CFString 0x7ff84051e398) is
        # DAT_7ff843a15873; Display::GetCurrentSurface/GetNextSurface need it to be 1 to use the pool.
        data["displaySurfaceUsesIOSurface"] = True
        print("core-display-prefs: useIOP = true (and per-GPU switches)")
        print("core-display-prefs: displaySurfaceUsesIOSurface = true")
    os.makedirs(directory, exist_ok=True)
    with open(path, "wb") as f:
        plistlib.dump(data, f)
    print("core-display-prefs: wrote %s" % path)


if __name__ == "__main__":
    main()
