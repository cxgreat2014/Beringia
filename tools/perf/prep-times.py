#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""prep-times.py PREP_LOG: each step of a boot's preparation and its seconds, longest first, from the marks
scripts/lib/env.sh's prep_mark wrote (one line each: seconds since the epoch, then the step that ended)."""
import sys


def steps(lines):
    marks = []
    for line in lines:
        t, _, name = line.strip().partition(" ")
        try:
            marks.append((float(t), name))
        except ValueError:
            continue
    return [(b[1], b[0] - a[0]) for a, b in zip(marks, marks[1:])], (marks[-1][0] - marks[0][0] if marks else 0.0)


def main(argv):
    if len(argv) != 2:
        print("usage: prep-times.py PREP_LOG", file=sys.stderr)
        return 2
    with open(argv[1], encoding="utf-8") as f:
        rows, total = steps(f)
    for name, secs in sorted(rows, key=lambda r: -r[1]):
        print("%7.2f s  %s" % (secs, name))
    print("%7.2f s  in all, %s" % (total, "start to the last mark"))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
