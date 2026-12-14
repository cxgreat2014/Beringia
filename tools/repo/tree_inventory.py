#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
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
    """Blob id of the current content of each path (relative to tree).

    Paths that cannot be hashed (directories, gitlinks, vanished files) are absent
    from the result; callers must report them rather than drop them.
    """
    result = {}
    batch = []
    for p in paths:
        full = os.path.join(tree, p)
        if os.path.islink(full):
            data = os.fsencode(os.readlink(full))
            result[p] = hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest()
        elif os.path.isfile(full):
            if "\n" in p:
                result[p] = _git(tree, "hash-object", "--", p).decode().strip()
            else:
                batch.append(p)
    if batch:
        out = _git(tree, "hash-object", "--stdin-paths",
                   stdin=os.fsencode("\n".join(batch) + "\n")).decode().split()
        result.update(zip(batch, out))
    return result


def _split_z(raw):
    return [os.fsdecode(x) for x in raw.split(b"\0")]


def _head_state(tree):
    """'born', or 'unborn' (HEAD names a branch with no commit yet); anything else is an error."""
    if subprocess.run(GIT + ["-C", str(tree), "rev-parse", "-q", "--verify", "HEAD"],
                      capture_output=True).returncode == 0:
        return "born"
    sym = subprocess.run(GIT + ["-C", str(tree), "symbolic-ref", "-q", "HEAD"], capture_output=True)
    if sym.returncode == 0:
        ref = sym.stdout.decode().strip()
        if subprocess.run(GIT + ["-C", str(tree), "show-ref", "--verify", "-q", ref],
                          capture_output=True).returncode != 0:
            return "unborn"
    raise RuntimeError(f"broken HEAD in {tree}")


def inventory(tree, canonical, reachable=None):
    tree = str(tree)
    if reachable is None:
        reachable = reachable_objects(canonical)
    items = []

    # uncommitted: changed tracked paths whose current content is not preserved
    state = _head_state(tree)
    if state == "born":
        fields = _split_z(_git(tree, "diff", "--name-status", "--no-renames", "-z", "HEAD"))
        changed = {fields[i + 1]: fields[i] for i in range(0, len(fields) - 1, 2)}
    else:
        changed = {p: "A" for p in _split_z(_git(tree, "ls-files", "--cached", "-z")) if p}
    shas = _blob_shas(tree, [p for p, s in changed.items() if s != "D"])
    for path, status in changed.items():
        if status == "D":
            continue
        if path not in shas:
            items.append({"kind": "uncommitted", "ref": path, "detail": "unhashable"})
        elif shas[path] not in reachable:
            items.append({"kind": "uncommitted", "ref": path, "detail": status})

    # untracked, non-ignored files (a nested repository shows up as a directory)
    names = [n for n in _split_z(_git(tree, "ls-files", "--others", "--exclude-standard", "-z")) if n]
    shas = _blob_shas(tree, names)
    for path in names:
        if path not in shas:
            items.append({"kind": "untracked", "ref": path, "detail": "unhashable"})
        elif shas[path] not in reachable:
            size = os.lstat(os.path.join(tree, path)).st_size
            items.append({"kind": "untracked", "ref": path, "detail": str(size)})

    # stash entries
    for line in _git(tree, "stash", "list", "--format=%H\t%gd").decode().splitlines():
        sha, name = line.split("\t")
        if sha not in reachable:
            items.append({"kind": "stash", "ref": name, "detail": sha})

    # commits of the tree itself (stash commits excluded)
    if state == "born" or _git(tree, "for-each-ref", "--count=1").strip():
        log = _git(tree, "log", "--exclude=refs/stash", "--all", "--format=%H\t%s").decode(errors="replace")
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
    sys.stdout.reconfigure(errors="surrogateescape")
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
    except (RuntimeError, OSError, ValueError) as e:
        print(f"error: {e}", file=sys.stderr)
        sys.exit(1)
