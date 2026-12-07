#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
# Save the hosted XNU's framebuffer (/dev/beringia-fb, beringia_xnu.ko fb=WxH) as a PNG. Standard library only.
#
#   sudo tools/debug/fbshot.py [OUT.png]          default: fb-YYYYmmdd-HHMMSS.png in the current directory
#   sudo tools/debug/fbshot.py --every 5 [DIR]    a series in DIR (default .): a screenshot every 5 seconds, until
#                                                 interrupted (fb-YYYYmmdd-HHMMSS.png; scripts/run/boot-visual.sh's fb/)
#   sudo tools/debug/fbshot.py --series DIR NAME  one screenshot added to DIR's series as NAME
#                                                 (scripts/run/experiment.sh's fb-<T>s.png)
#   --instance N                                 instance N's framebuffer (/dev/beringia-fbN; docs/adr/0009-two-instances.md)
#                                                default $BERINGIA_INSTANCE, else instance 0's /dev/beringia-fb
#
# The device is root-only (it shows whatever macOS displays). Pixels are XRGB8888 (bytes B, G, R, X). The PNG is
# lossless (tools/debug/shots.py): 8-bit RGBA, the X byte kept as alpha, no row padding. A series also keeps
# DIR/frames.tsv (clock epoch_ms): a screenshot with the pixels and size of the series' last line is that line alone,
# "=prev", and no file, also when each screenshot is its own process. A name that exists is not written over: that
# screenshot is not recorded (an error).
import argparse
import importlib.util
import os
import signal
import sys
import time

DEV = GEOMETRY = None


def _load(name):
    spec = importlib.util.spec_from_file_location(name, os.path.join(os.path.dirname(os.path.abspath(__file__)),
                                                                     name + ".py"))
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


shots = _load("shots")


def use_instance(n=None):
    """Instance n's framebuffer (default $BERINGIA_INSTANCE): no suffix for instance 0, as before."""
    global DEV, GEOMETRY
    n = str(os.environ.get("BERINGIA_INSTANCE", "") if n is None else n) or "0"
    if not n.isdigit():
        raise SystemExit("not an instance number: %s" % n)
    sfx = "" if int(n) == 0 else str(int(n))
    DEV = "/dev/beringia-fb" + sfx
    GEOMETRY = "/sys/class/misc/beringia-fb%s/geometry" % sfx


use_instance()


def geometry():
    with open(GEOMETRY) as f:
        w, h, stride, fmt = f.read().split()
    if fmt != "xrgb8888":
        raise SystemExit("unsupported pixel format %s" % fmt)
    return int(w), int(h), int(stride)


def grab():
    w, h, stride = geometry()
    with open(DEV, "rb", buffering=0) as f:
        raw = b""
        while len(raw) < stride * h:
            chunk = f.read(stride * h - len(raw))
            if not chunk:
                raise SystemExit("short read from %s" % DEV)
            raw += chunk
    return w, h, stride, raw


def picture():
    """(width, height, rgba) of the framebuffer now."""
    w, h, stride, raw = grab()
    return w, h, shots.rgba_from_bgra(raw, w, h, stride)


def stamp(t):
    return time.strftime("fb-%Y%m%d-%H%M%S.png", time.localtime(t))


def add(series, name, t):
    """One screenshot into the series at Unix time t; prints and returns the file column (name or =prev).
    FileExistsError when name exists."""
    w, h, rgba = picture()
    column = series.add(round(t * 1000), name, w, h, rgba)
    print(os.path.join(series.dir, name) if column == name else "%s %s" % (name, column), "%dx%d" % (w, h),
          flush=True)
    return column


def exists(e):
    return "%s exists: not written over (an earlier screenshot's file)" % e.filename


def main():
    p = argparse.ArgumentParser(description="Save the hosted XNU framebuffer as PNG")
    p.add_argument("out", nargs="*", help="PNG file; DIR with --every; DIR NAME with --series")
    p.add_argument("--every", type=float, metavar="SECONDS", help="keep adding screenshots to the series in DIR")
    p.add_argument("--series", action="store_true", help="add one screenshot to the series in DIR as NAME")
    p.add_argument("--instance", metavar="N", help="instance N's framebuffer (default $BERINGIA_INSTANCE, else 0)")
    a = p.parse_args()
    if a.instance is not None:
        use_instance(a.instance)
    if a.series or a.every:
        if (a.series and a.every) or (len(a.out) != 2 if a.series else len(a.out) > 1):
            p.error("--series DIR NAME, or --every SECONDS [DIR]")
        d = a.out[0] if a.out else "."
        os.makedirs(d, exist_ok=True)
        try:
            series = shots.Frames(d, "epoch_ms", resume=True)
        except ValueError as e:
            raise SystemExit(str(e))
        if a.series:
            try:
                add(series, a.out[1], time.time())
            except FileExistsError as e:
                raise SystemExit(exists(e))
            return
        # timeout(1) ends the series with SIGTERM: as an interrupt, so a screenshot cut short leaves nothing behind
        signal.signal(signal.SIGTERM, signal.default_int_handler)
        try:
            while True:
                t = time.time()
                try:
                    add(series, stamp(t), t)
                except FileExistsError as e:
                    print(exists(e) + "; skipped", file=sys.stderr, flush=True)
                time.sleep(a.every)
        except KeyboardInterrupt:
            return
    if len(a.out) > 1:
        p.error("one PNG file")
    path = a.out[0] if a.out else stamp(time.time())
    w, h, rgba = picture()
    shots.png_write(path, w, h, rgba)
    print(path, "%dx%d" % (w, h))


if __name__ == "__main__":
    main()
