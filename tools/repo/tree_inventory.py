#!/usr/bin/env python3
"""List content in a git tree that is reachable from no ref of a canonical repository.

Items: uncommitted (changed tracked path), untracked (non-ignored file), stash
(stash entry) and commit (commit of the tree). Content counts as preserved when
its object is in `git rev-list --objects --all` of the canonical repository.
"""
import argparse
import hashlib
import os
import subprocess
import sys
from pathlib import Path

GIT = ["git", "-c", "safe.directory=*"]


def _git(repo, *args, check=True, stdin=None):
    r = subprocess.run(GIT + ["-C", str(repo), *args], input=stdin,
                       capture_output=True, check=False)
    if check and r.returncode != 0:
        raise RuntimeError(f"git {' '.join(args)} failed in {repo}: {r.stderr.decode(errors='replace').strip()}")
    return r.stdout


def reachable_objects(canonical):
    out = _git(canonical, "rev-list", "--objects", "--all").decode()
    return {line.split(" ", 1)[0] for line in out.splitlines() if line}


def _blob_shas(tree, paths):
    """Blob id of the current content of each path (relative to tree), batched."""
    result = {}
    regular = []
    for p in paths:
        full = Path(tree) / p
        if full.is_symlink():
            data = os.readlink(full).encode()
            result[p] = hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest()
        elif full.is_file() and "\n" not in p:
            regular.append(p)
    if regular:
        out = _git(tree, "hash-object", "--stdin-paths",
                   stdin="\n".join(regular).encode() + b"\n").decode().split()
        result.update(zip(regular, out))
    return result


def inventory(tree, canonical, reachable=None):
    tree = Path(tree)
    if reachable is None:
        reachable = reachable_objects(canonical)
    items = []

    # uncommitted: changed tracked paths whose current content is not preserved
    has_head = subprocess.run(GIT + ["-C", str(tree), "rev-parse", "-q", "--verify", "HEAD"],
                              capture_output=True).returncode == 0
    if has_head:
        fields = _git(tree, "diff", "--name-status", "--no-renames", "-z", "HEAD").decode().split("\0")
        changed = {fields[i + 1]: fields[i] for i in range(0, len(fields) - 1, 2)}
        shas = _blob_shas(tree, [p for p, s in changed.items() if s != "D"])
        for path, status in changed.items():
            if path in shas and shas[path] not in reachable:
                items.append({"kind": "uncommitted", "ref": path, "detail": status})

    # untracked, non-ignored files
    names = [n for n in _git(tree, "ls-files", "--others", "--exclude-standard", "-z").decode().split("\0") if n]
    shas = _blob_shas(tree, names)
    for path in names:
        if path in shas and shas[path] not in reachable:
            size = os.lstat(tree / path).st_size
            items.append({"kind": "untracked", "ref": path, "detail": str(size)})

    # stash entries
    for line in _git(tree, "stash", "list", "--format=%H\t%gd").decode().splitlines():
        sha, name = line.split("\t")
        if sha not in reachable:
            items.append({"kind": "stash", "ref": name, "detail": sha})

    # commits of the tree itself (stash commits excluded)
    if has_head or _git(tree, "for-each-ref", "--count=1").strip():
        log = _git(tree, "log", "--exclude=refs/stash", "--all", "--format=%H\t%s").decode()
        for line in log.splitlines():
            sha, _, subject = line.partition("\t")
            if sha not in reachable:
                items.append({"kind": "commit", "ref": sha, "detail": subject})
    return items


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--canonical", required=True)
    ap.add_argument("trees", nargs="+")
    args = ap.parse_args(argv)
    reachable = reachable_objects(args.canonical)
    for tree in args.trees:
        items = inventory(tree, args.canonical, reachable)
        for i in items:
            print(f"{tree}\t{i['kind']}\t{i['ref']}\t{i['detail']}")
        print(f"TOTAL {tree} {len(items)}")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (RuntimeError, OSError) as e:
        print(f"error: {e}", file=sys.stderr)
        sys.exit(1)
