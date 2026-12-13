#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""boot_ui_check: the boot UI continuity oracle over a boot's window capture.

    python3 -I tests/gpu/boot_ui_check.py DIR [--gap-max S] [--boot-window S] [--json OUT]

DIR is a capture directory of scripts/run/boot-visual.sh: the desktop window's client area, one frame per second (or
another interval), as lossless PNGs and frames.tsv (tools/debug/shots.py: a frame with the pixels of the one before is
its line alone, "=prev"; a line may name any earlier PNG), plus captures.log. The window's own dump (DIR/window; DIR/viewer in a capture of the WSLg viewer) and
beringia-gpud's present dump are in the same format and read the same way. A directory from before the PNGs
(cap-<epoch-ms>.bmp) is read as it is, and so are the BMPs a migration has not converted yet (shots.series).

The checker classifies every frame and fails when the viewer shows blank content (the black screen with
at most a cursor) for longer than --gap-max seconds between the first boot-progress frame and the first
desktop frame. With --boot-window S the contract is narrower (the short verification runs): no blank
frame may appear from the first boot frame through S seconds, the capture must reach that far, and no
desktop is expected (the run stops before the login session). The boot UI counts as visible when the
frame is the light-grey Apple screen or the dark progress screen with a progress bar; the desktop counts
as visible from the moment the frame carries real content (at least 3% of pixels with a channel above
180: the menu bar/windows/an alert) and is not one flat light grey. Only R, G and B count, not alpha.

Exit codes: 0 pass, 1 fail, 2 input error.
"""
import argparse
import importlib.util
import json
import os
import sys


def _load(name):
    here = os.path.dirname(os.path.abspath(__file__))
    spec = importlib.util.spec_from_file_location(name, os.path.join(here, "..", "..", "tools", "debug", name + ".py"))
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


shots = _load("shots")

BOOTGRAY_MIN = 0.40          # the light Apple-logo screen is nearly all of one grey
BLANK_MEAN = 8.0             # pure black
DARK_MEAN = 80.0             # the dark progress screen and the dark WindowServer root
DARK_CONTENT_MAX = 0.02      # in a dark frame this little content is the cursor or the --fps badge: still black
DESKTOP_CONTENT_MIN = 0.03   # the desktop's menu bar, windows and alert clear this
DESKTOP_BOOTGRAY_MAX = 0.10  # a real desktop is not one flat light grey (the grey boot screen fading in is 0.2-0.4)
GAP_MAX_S = 5.0
SAMPLE_STEP = 3


def luma(b, g, r):
    return (r * 299 + g * 587 + b * 114) // 1000


def frame_metrics(w, h, px):
    """px: R, G, B, A bytes, rows top-down (shots.image_read)."""
    total = luma_sum = gray = content = 0
    step = max(1, SAMPLE_STEP)
    for y in range(0, h, step):
        for x in range(0, w, step):
            o = (y * w + x) * 4
            r, g, b = px[o], px[o + 1], px[o + 2]
            l = luma(b, g, r)
            total += 1
            luma_sum += l
            if 185 <= l <= 235 and abs(r - g) <= 8 and abs(g - b) <= 8:
                gray += 1
            if max(r, g, b) > 180:
                content += 1
    mean = luma_sum / max(total, 1)
    return mean, gray / max(total, 1), content / max(total, 1)


def bar_fill(w, h, px):
    """The longest dark run in the boot screen's progress-bar band, in pixels."""
    y0, y1 = int(h * 0.82), min(h, int(h * 0.97))
    best = 0
    for y in range(y0, y1, 2):
        line = px[y * w * 4:(y + 1) * w * 4]
        lum = [luma(b, g, r) for r, g, b in zip(line[0::4], line[1::4], line[2::4])]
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


def classify(w, h, px):
    mean, gray, content = frame_metrics(w, h, px)
    fill = bar_fill(w, h, px)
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
    """[(ms, path)] of every frame in time order, a repeated one with the path of the file holding its picture."""
    return [(f.time, os.path.join(d, f.file)) for f in shots.series(d)[1]]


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
    try:
        frames = load_frames(a.dir)
    except (OSError, ValueError) as e:
        print("boot-ui-check: %s: %s" % (a.dir, e), file=sys.stderr)
        return 2
    if not frames:
        print("boot-ui-check: no frames in %s (frames.tsv, or cap-*.bmp from before the PNGs)" % a.dir,
              file=sys.stderr)
        return 2
    seq, seen = [], {}
    for ms, f in frames:
        if f not in seen:           # a picture several frames show is classified once
            try:
                seen[f] = classify(*shots.image_read(f))
            except (OSError, ValueError) as e:
                print("boot-ui-check: %s: %s" % (f, e), file=sys.stderr)
                return 2
        cls, st = seen[f]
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
