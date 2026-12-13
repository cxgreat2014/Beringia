#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""A summary of a beringia-gpud trace (gputrace.c, BERINGIA_GPUD_TRACE): one ringN-PID.trace.

    trace-summary.py TRACE [--passes]

- Activity: command buffers committed, passes, draws and bytes of replace_region in each 10 s of the process's life.
- Textures: each one made (size, format, usage), how it got its content on this device (replace_region, a pass that
  rendered into it, a blit), and how often it was sampled. A texture sampled before anything wrote it on this device
  is listed: it reads zeros here, whatever the guest's surface holds.
- With --passes, every render pass: its attachments and load actions, the pipelines it set (their fragment
  functions) and the textures it sampled.
"""
import collections
import re
import sys

LINE = re.compile(r"^(\d+(?:\.\d+)?) (\w+) ?(.*)$")


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    show_passes = "--passes" in sys.argv[2:]
    tex = {}            # t -> description
    written = {}        # t -> first time it got content, and how
    sampled = collections.Counter()
    sampled_unwritten = collections.OrderedDict()
    windows = collections.defaultdict(lambda: collections.Counter())
    pso_fs = {}
    enc_cb = {}
    cur = {}            # encoder -> pass record
    passes = []
    for raw in open(sys.argv[1], errors="replace"):
        m = LINE.match(raw.rstrip("\n"))
        if not m:
            continue
        t, ev, rest = float(m.group(1)), m.group(2), m.group(3)
        w = windows[int(t // 10000) * 10]
        f = rest.split()
        if ev == "tex":
            tex[f[0]] = " ".join(f[1:])
        elif ev == "rel":
            pass
        elif ev == "replace":
            w["replace"] += 1
            written.setdefault(f[0], (t, "replace"))
        elif ev == "rpso":
            fs = next((x[3:] for x in f if x.startswith("fs=")), "-")
            pso_fs[f[0]] = fs
        elif ev == "pass":
            w["passes"] += 1
            rec = {"t": t, "cb": f[0], "enc": f[1], "att": f[2:], "fs": [], "tex": []}
            enc_cb[f[1]] = f[0]
            cur[f[1]] = rec
            passes.append(rec)
            for a in f[2:]:
                am = re.match(r"(c\d|depth|stencil)=(t\d+)\(l(\d)", a)
                if am:
                    tt, load = am.group(2), am.group(3)
                    if load == "1" and tt not in written:
                        sampled_unwritten.setdefault(tt, (t, "loaded by a pass"))
                    written.setdefault(tt, (t, "rendered"))
        elif ev == "pipe":
            if f[0] in cur:
                cur[f[0]]["fs"].append(pso_fs.get(f[1], f[1]))
        elif ev in ("ftex", "vtex", "ktex", "use", "argtex"):
            tt = f[2] if ev != "argtex" else f[1]
            sampled[tt] += 1
            if tt not in written and tt != "t0":
                sampled_unwritten.setdefault(tt, (t, ev))
            if f[0] in cur:
                cur[f[0]]["tex"].append(tt)
        elif ev in ("draw", "drawi"):
            w["draws"] += 1
        elif ev == "dispatch":
            w["dispatches"] += 1
        elif ev in ("b2t", "t2t"):
            dst = f[f.index("->") + 1] if "->" in f else None
            if dst:
                written.setdefault(dst, (t, ev))
            w["blits"] += 1
        elif ev == "commit":
            w["commits"] += 1
        elif ev == "end" and f and f[0] in cur:
            del cur[f[0]]
    print("activity (per 10 s of the serving process's life):")
    for k in sorted(windows):
        c = windows[k]
        print("  %4d s: %3d commits %3d passes %5d draws %3d dispatches %3d blits %4d replace_region" %
              (k, c["commits"], c["passes"], c["draws"], c["dispatches"], c["blits"], c["replace"]))
    print("\n%d textures made, %d sampled" % (len(tex), len(sampled)))
    print("sampled or loaded before this device wrote them (%d):" % len(sampled_unwritten))
    for tt, (t, how) in sampled_unwritten.items():
        print("  %s at %.1f s by %s: %s; written %s" % (tt, t / 1000, how, tex.get(tt, "?"),
              "at %.1f s (%s)" % (written[tt][0] / 1000, written[tt][1]) if tt in written else "never"))
    if show_passes:
        print("\npasses:")
        for p in passes:
            print("  %.1f s %s %s %s | fs %s | sampled %s" % (p["t"] / 1000, p["cb"], p["enc"], " ".join(p["att"]),
                  ",".join(sorted(set(p["fs"]))), " ".join(sorted(set(p["tex"]), key=lambda s: int(s[1:])))))


if __name__ == "__main__":
    main()
