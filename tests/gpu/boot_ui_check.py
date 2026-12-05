#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""boot_ui_check: the boot UI continuity oracle over a boot's viewer capture.

    python3 -I tests/gpu/boot_ui_check.py DIR [--gap-max S] [--boot-window S] [--json OUT]

DIR is a boot-visual capture directory (scripts/run/boot-visual.sh): cap-<epoch-ms>.bmp frames of the
viewer window's client area, one per second (or another interval), plus captures.log.

The checker classifies every frame and fails when the viewer shows blank content (the black screen with
at most a cursor) for longer than --gap-max seconds between the first boot-progress frame and the first
desktop frame. With --boot-window S the contract is narrower (the short verification runs): no blank
frame may appear from the first boot frame through S seconds, the capture must reach that far, and no
desktop is expected (the run stops before the login session). The boot UI counts as visible when the
frame is the light-grey Apple screen or the dark progress screen with a progress bar; the desktop counts
as visible from the moment the frame carries real content (at least 3% of pixels with a channel above
180: the menu bar/windows/an alert) and is not one flat light grey.

Exit codes: 0 pass, 1 fail, 2 input error.
"""
import argparse
import glob
import json
import os
import re
import struct
import sys

BOOTGRAY_MIN = 0.40          # the light Apple-logo screen is nearly all of one grey
BLANK_MEAN = 8.0             # pure black
DARK_MEAN = 80.0             # the dark progress screen and the dark WindowServer root
DARK_CONTENT_MAX = 0.02      # in a dark frame this little content is the cursor/FPS badge: still black
DESKTOP_CONTENT_MIN = 0.03   # the desktop's menu bar, windows and alert clear this
DESKTOP_BOOTGRAY_MAX = 0.10  # a real desktop is not one flat light grey (the grey boot screen fading in is 0.2-0.4)
GAP_MAX_S = 5.0
SAMPLE_STEP = 3


def read_bmp(path):
    d = open(path, "rb").read()
    if d[:2] != b"BM":
        raise ValueError("not a BMP: %s" % path)
    off = struct.unpack_from("<I", d, 10)[0]
    hdr = struct.unpack_from("<IiiHHIIiiII", d, 14)
    w, h, bpp, comp = hdr[1], hdr[2], hdr[4], hdr[5]
    if comp != 0 or bpp not in (24, 32):
        raise ValueError("unsupported BMP %s: %dx%d bpp=%d comp=%d" % (path, w, h, bpp, comp))
    row = ((w * bpp + 31) // 32) * 4
    topdown = h < 0
    h = abs(h)
    px = []
    for y in range(h):
        sy = y if topdown else h - 1 - y
        base = off + sy * row
        px.append(d[base:base + w * (bpp // 8)])
    return w, h, bpp // 8, px


def luma(b, g, r):
    return (r * 299 + g * 587 + b * 114) // 1000


def frame_metrics(w, h, bpp, px):
    total = luma_sum = gray = content = 0
    step = max(1, SAMPLE_STEP)
    for y in range(0, h, step):
        line = px[y]
        for x in range(0, w, step):
            o = x * bpp
            b, g, r = line[o], line[o + 1], line[o + 2]
            l = luma(b, g, r)
            total += 1
            luma_sum += l
            if 185 <= l <= 235 and abs(r - g) <= 8 and abs(g - b) <= 8:
                gray += 1
            if max(r, g, b) > 180:
                content += 1
    mean = luma_sum / max(total, 1)
    return mean, gray / max(total, 1), content / max(total, 1)


def bar_fill(w, h, bpp, px):
    """The longest dark run in the boot screen's progress-bar band, in pixels."""
    y0, y1 = int(h * 0.82), min(h, int(h * 0.97))
    best = 0
    for y in range(y0, y1, 2):
        line = px[y]
        lum = [luma(line[x * bpp], line[x * bpp + 1], line[x * bpp + 2]) for x in range(w)]
        mid = lum[len(lum) // 2 - 20:len(lum) // 2 + 20]
        bg = max(mid) if mid else 0
        run = 0
        for l in lum:
            if l <= bg - 25:
                run += 1
                if run > best:
                    best = run
            else:
                run = 0
    return best


def classify(w, h, bpp, px):
    mean, gray, content = frame_metrics(w, h, bpp, px)
    fill = bar_fill(w, h, bpp, px)
    if gray >= BOOTGRAY_MIN:
        cls = "boot"
    elif mean < BLANK_MEAN:
        cls = "blank"
    elif mean < DARK_MEAN and content < DARK_CONTENT_MAX:
        # The dark progress screen carries a bar and no real content; the dark WindowServer
        # root (cursor only) is blank. A dark desktop clears DARK_CONTENT_MAX and falls
        # through: its Dock is a bar-shaped dark run too, so content is the discriminator.
        cls = "boot" if fill > 0 else "blank"
    elif content >= DESKTOP_CONTENT_MIN and gray < DESKTOP_BOOTGRAY_MAX:
        cls = "desktop"
    else:
        cls = "other"
    return cls, dict(mean=mean, bootgray=gray, content=content, fill=fill)


def load_frames(d):
    frames = []
    for f in glob.glob(os.path.join(d, "cap-*.bmp")):
        m = re.search(r"cap-(\d+)\.bmp$", f)
        if m:
            frames.append((int(m.group(1)), f))
    frames.sort()
    return frames


def median_step(seq):
    diffs = sorted(b[0] - a[0] for a, b in zip(seq, seq[1:]))
    if not diffs:
        return 1000
    mid = len(diffs) // 2
    return diffs[mid] if diffs[mid] > 0 else 1000


def main():
    ap = argparse.ArgumentParser(description="boot UI continuity over a viewer capture")
    ap.add_argument("dir")
    ap.add_argument("--gap-max", type=float, default=GAP_MAX_S, metavar="S")
    ap.add_argument("--boot-window", type=float, metavar="S",
                    help="require the boot UI from the first boot frame through S seconds "
                         "(the short verification runs; no desktop expected)")
    ap.add_argument("--json", metavar="OUT")
    a = ap.parse_args()
    frames = load_frames(a.dir)
    if not frames:
        print("boot-ui-check: no cap-*.bmp frames in %s" % a.dir, file=sys.stderr)
        return 2
    seq = []
    for ms, f in frames:
        try:
            w, h, bpp, px = read_bmp(f)
            cls, st = classify(w, h, bpp, px)
        except (OSError, ValueError) as e:
            print("boot-ui-check: %s: %s" % (f, e), file=sys.stderr)
            return 2
        seq.append((ms, cls, st))
    first_boot = next((x for x in seq if x[1] == "boot"), None)
    if first_boot is None:
        print("boot-ui-check: no boot frame in %s" % a.dir, file=sys.stderr)
        return 2
    first_desk = next((x for x in seq if x[1] == "desktop" and x[0] > first_boot[0]), None)

    t_boot = first_boot[0]
    last = None
    for ms, cls, st in seq:
        if cls != last:
            print("T%+8.1f s %-8s (mean %5.1f bootgray %.2f content %.3f fill %3d)" % (
                (ms - t_boot) / 1000.0, cls, st["mean"], st["bootgray"], st["content"], st["fill"]))
            last = cls

    summary = dict(dir=a.dir, frames=len(seq), first_boot_ms=t_boot,
                   first_desktop_ms=first_desk[0] if first_desk else None,
                   gap_max_s=a.gap_max, boot_window_s=a.boot_window,
                   longest_blank_s=0.0, verdict="fail")
    if a.boot_window:
        # The short verification: no black screen may appear through the window, and the capture must
        # reach its end (a run stopped early must not pass on the frames it happened to keep). Other
        # transitional frames (the grey screen fading in) are part of the boot UI, not failures.
        step = median_step([(ms, None) for ms, _c, _s in seq])
        end = t_boot + int(a.boot_window * 1000)
        last_ms = seq[-1][0]
        if last_ms + step < end:
            print("FAIL: the capture ends at T%+.1f s, before the %.1f s boot window ends" % (
                (last_ms - t_boot) / 1000.0, a.boot_window))
            if a.json:
                with open(a.json, "w") as f:
                    json.dump(summary, f, indent=2)
            return 1
        for ms, cls, st in seq:
            if ms < t_boot or ms > end:
                continue
            if cls == "blank":
                print("FAIL: a blank frame at T%+.1f s inside the %.1f s boot window (mean %5.1f "
                      "bootgray %.2f content %.3f fill %3d)" % (
                          (ms - t_boot) / 1000.0, a.boot_window,
                          st["mean"], st["bootgray"], st["content"], st["fill"]))
                if a.json:
                    with open(a.json, "w") as f:
                        json.dump(summary, f, indent=2)
                return 1
        summary["verdict"] = "pass"
        print("PASS: no blank frame from T+0.0 s through T%.1f s (window %.1f s)" % (
            a.boot_window, a.boot_window))
        if a.json:
            with open(a.json, "w") as f:
                json.dump(summary, f, indent=2)
        return 0
    if first_desk is None:
        print("FAIL: no desktop frame after the boot UI; the viewer never showed the desktop")
        if a.json:
            with open(a.json, "w") as f:
                json.dump(summary, f, indent=2)
        return 1

    step = median_step([(ms, None) for ms, _c, _s in seq])
    run_start = None
    worst = 0.0
    worst_end = None
    for ms, cls, _st in seq:
        if ms < t_boot or ms >= first_desk[0]:
            continue
        if cls == "blank":
            if run_start is None:
                run_start = ms
            dur = (ms - run_start + step) / 1000.0
            if dur > worst:
                worst, worst_end = dur, ms
        else:
            run_start = None
    summary["longest_blank_s"] = worst
    if worst > a.gap_max:
        print("FAIL: a blank run of %.1f s ends at T%+.1f s (max %.1f s): the viewer showed nothing" % (
            worst, (worst_end - t_boot) / 1000.0, a.gap_max))
        if a.json:
            with open(a.json, "w") as f:
                json.dump(summary, f, indent=2)
        return 1
    summary["verdict"] = "pass"
    print("PASS: boot UI from T+0.0 s, desktop at T%+.1f s, longest blank %.1f s" % (
        (first_desk[0] - t_boot) / 1000.0, worst))
    if a.json:
        with open(a.json, "w") as f:
            json.dump(summary, f, indent=2)
    return 0


if __name__ == "__main__":
    sys.exit(main())
