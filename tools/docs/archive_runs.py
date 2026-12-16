#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Move old runs out of the runs directory by the retention rule (ADR 0012 D6), never a protected one.

The rule keeps, and every other run directory is moved to --dest:
  baseline   the run docs/baseline.md of the repository names as the current milestone, in the line
             "**Run `<id>` is the current milestone.**"; always kept, with or without --include-cited. If the
             file is missing, or names no such run id or more than one, nothing is planned or changed (exit 2)
  newest     the --keep newest runs (by run id, which is the run's start time; default 10)
  protected  every run that a doc of the repository cites and that is in the runs dir: the output of
             check_evidence.py --protect-list over all the docs, i.e. every *.md and *.html file in the
             repository's working tree (tracked, or untracked and not ignored); not with --include-cited
  extra      the ids given with --protect
  in use     a run whose directory holds a file named armed (armed.* does not count), that a runq job in
             running/ or pending/ names in its cwd= or cmd=, or whose id is at or after the start of a running
             job (started=, else submitted=, else the job file's mtime), as that job may have made it

Without --apply it prints the plan and changes nothing. With --apply it moves the runs one at a time, oldest
first: copy to <dest>/.<id>.archive-tmp (each file's sha256 taken as it is read), compare the copy with the
source (the same paths, types, file sizes and link targets, and the source unchanged meanwhile), hash every
copied file again and compare, rename the copy to <dest>/<id>, then delete the source. Each moved id gets the
line "<id> <dest>/<id>（移动于 <date>[，<note>]）" in docs/runs-archived.txt (the list check_evidence.py
reads), with <dest> written as $BERINGIA_ARCHIVE/... when it is under the directory that variable names, so the
list does not hold one machine's paths (docs/development/layout.md): a line already there for the id is replaced,
never repeated. The first failure stops the moves; the
runs moved before it stay recorded.

With --include-cited a run that the docs cite is no longer kept for that reason alone: it moves unless it is
the baseline, one of the newest, an extra or in use. Its citations stay valid, because check_evidence.py accepts
an id that docs/runs-archived.txt lists, and every move writes that line (ADR 0012 D6; the disk-relief brief's
second step).

With run ids as arguments only those are moved, and only if the rule would move them: an id the rule keeps
is refused (exit 1) and nothing is changed.

--dest is made if it is missing, but never its parent, the archive root: a missing root is a drive not plugged in
or a typo, and nothing is planned or changed (exit 2). A --dest under /mnt/<x>/ must also be on that drive:
/mnt/<x> must be a mount point. Without its drive /mnt/e is a plain, empty directory of WSL's own disk, and runs
"archived" there would stay in the distribution's virtual disk on C:.

Exit status: 0 done (or the plan printed), 1 refused, 2 usage or I/O error before any change, 3 a failure once
moving has begun: a move failed, the next run did not fit in --dest, the runq queue could not be read, or the
archive list could not be written (each run moved before it is recorded, or else named on stderr with its line).
"""
import argparse
import hashlib
import importlib.util
import os
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import check_evidence  # noqa: E402

_cas_spec = importlib.util.spec_from_file_location(
    "logarchive_cas", Path(__file__).resolve().parents[1] / "archive" / "logarchive_cas.py")
logarchive_cas = importlib.util.module_from_spec(_cas_spec)
_cas_spec.loader.exec_module(logarchive_cas)

DOC_SUFFIXES = ("*.md", "*.html")
BASELINE_DOC = "docs/baseline.md"
BASELINE_RE = re.compile(r"\*\*Run `(20\d{6}-\d{6})` is the current milestone\.\*\*", re.ASCII)
# the queue r0/runq.sh keeps: RUNQ_DIR, else $BERINGIA_WORK/runq (BERINGIA_WORK's default ~/beringia-work, scripts/lib/env.sh)
DEFAULT_RUNQ = os.environ.get("RUNQ_DIR") or os.path.join(
    os.environ.get("BERINGIA_WORK") or os.path.expanduser("~/beringia-work"), "runq")
RESERVE = 1 << 30  # bytes left free in --dest after each copy
MOUNT_ROOT = "/mnt"  # WSL mounts Windows drive X: at /mnt/x
CHUNK = 8 << 20


class Refused(Exception):
    pass


class UsageError(Exception):
    pass


class MoveError(Exception):
    def __init__(self, msg, moved=False):
        super().__init__(msg)
        self.moved = moved  # the verified copy is in place: the run counts as moved


def doc_files(repo):
    """Every *.md and *.html file in the repository's working tree, tracked or untracked and not ignored."""
    r = subprocess.run(check_evidence.GIT + ["-C", repo, "ls-files", "-z", "--cached", "--others",
                                             "--exclude-standard", "--", *DOC_SUFFIXES],
                       capture_output=True, text=True)
    if r.returncode != 0:
        raise RuntimeError(f"git ls-files failed in {repo}: {r.stderr.strip()}")
    names = sorted(set(n for n in r.stdout.split("\0") if n))
    return [p for p in (os.path.join(repo, n) for n in names) if os.path.isfile(p)]


def baseline_run(repo):
    """The run id docs/baseline.md names as the current milestone. Raises UsageError unless it names exactly one:
    the baseline is always kept, so without it nothing may be planned (fail closed)."""
    path = os.path.join(repo, BASELINE_DOC)
    try:
        with open(path, encoding="utf-8") as f:
            ids = sorted(set(BASELINE_RE.findall(f.read())))
    except FileNotFoundError:
        raise UsageError(f"{path} not found: the baseline run is always kept, so nothing is planned without it")
    if len(ids) != 1:
        raise UsageError(f"{path} names {'no' if not ids else 'more than one'} baseline run ({' '.join(ids) or '-'}) "
                         f"in a line \"**Run `<id>` is the current milestone.**\"; the baseline is always kept, "
                         f"so nothing is planned without exactly one")
    return ids[0]


def protect_list(repo, runs_dir):
    """(ids, number of docs): the runs that the docs cite and that are in the runs dir (check_evidence.py)."""
    files = doc_files(repo)
    results = check_evidence.scan(files, [runs_dir], repo)
    return check_evidence.protected_runs(results, [runs_dir]), len(files)


def list_runs(runs_dir):
    """(run ids, other names) of the entries of the runs dir; a run is a directory named by a run id."""
    runs, others = [], []
    for name in sorted(os.listdir(runs_dir)):
        path = os.path.join(runs_dir, name)
        if check_evidence.RUN_RE.fullmatch(name) and os.path.isdir(path) and not os.path.islink(path):
            runs.append(name)
        else:
            others.append(name)
    return runs, others


def _run_id_at(seconds):
    """The run id a run started at this time would get (run ids are local time)."""
    return time.strftime("%Y%m%d-%H%M%S", time.localtime(seconds))


def _jobs(runq_dir):
    """(job id, cwd, cmd, since) of every job in runq's running/ and pending/. since is, for a running job, the
    run id of the moment it started (started=, else submitted=, else its file's mtime: never later), else None."""
    running = os.path.join(runq_dir, "running")
    if not os.path.isdir(running):
        raise UsageError(f"no runq queue at {runq_dir} (no running/); give --runq DIR")
    jobs = []
    for state in ("running", "pending"):
        d = os.path.join(runq_dir, state)
        if not os.path.isdir(d):
            continue
        for name in sorted(os.listdir(d)):
            if name.startswith(".") or name.endswith(".tmp"):
                continue
            path = os.path.join(d, name)
            fields = {}
            try:
                with open(path, encoding="utf-8", errors="replace") as f:
                    for line in f:
                        k, sep, v = line.rstrip("\n").partition("=")
                        if sep and k not in fields:
                            fields[k] = v
                since = None
                if state == "running":
                    t = next((int(fields[k]) for k in ("started", "submitted") if fields.get(k, "").isdigit()),
                             None)
                    since = _run_id_at(os.stat(path).st_mtime if t is None else t)
            except FileNotFoundError:  # it just moved on (pending -> running -> done)
                continue
            jobs.append((name, fields.get("cwd", ""), fields.get("cmd", ""), since))
    return jobs


def in_use(runs_dir, run_id, jobs):
    """Why the run is in use, or None."""
    if os.path.lexists(os.path.join(runs_dir, run_id, "armed")):
        return "in use (armed)"
    for name, cwd, cmd, since in jobs:
        if run_id in cwd or run_id in cmd:
            return f"in use (runq job {name})"
        if since is not None and run_id >= since:  # the job may have made it, armed or not
            return f"in use (made since runq job {name} started at {since})"
    return None


def plan(runs, keep, baseline, protected, extra, runs_dir, jobs, include_cited=False):
    """{run id: list of reasons to keep it}; an empty list means move. The baseline is always kept. With
    include_cited, being in protected (cited by the docs) is no reason to keep a run."""
    newest = set(runs[-keep:]) if keep else set()
    reasons = {}
    for rid in runs:
        why = []
        if rid == baseline:
            why.append("baseline")
        if rid in newest:
            why.append("newest")
        if rid in protected and not include_cited:
            why.append("protected")
        if rid in extra:
            why.append("extra")
        use = in_use(runs_dir, rid, jobs)
        if use:
            why.append(use)
        reasons[rid] = why
    return reasons


def _entries(top):
    """(relative path, kind, path) of everything under top, a directory before what it holds."""
    stack = [""]
    while stack:
        rel = stack.pop()
        with os.scandir(os.path.join(top, rel) if rel else top) as it:
            items = sorted(it, key=lambda e: e.name)
        for e in items:
            r = os.path.join(rel, e.name) if rel else e.name
            if e.is_symlink():
                yield r, "l", e.path
            elif e.is_dir(follow_symlinks=False):
                yield r, "d", e.path
                stack.append(r)
            elif e.is_file(follow_symlinks=False):
                yield r, "f", e.path
            else:
                raise MoveError(f"{e.path}: not a file, directory or symlink")


def manifest(top):
    """{relative path: ("d",) | ("l", target) | ("f", size)} of everything under top."""
    m = {}
    for rel, kind, path in _entries(top):
        if kind == "d":
            m[rel] = ("d",)
        elif kind == "l":
            m[rel] = ("l", os.readlink(path))
        else:
            m[rel] = ("f", os.lstat(path).st_size)
    return m


def _totals(m):
    sizes = [v[1] for v in m.values() if v[0] == "f"]
    return len(sizes), sum(sizes)


def _sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while True:
            b = f.read(CHUNK)
            if not b:
                return h.hexdigest()
            h.update(b)


def _copy_file(src, dst):
    """Copy one file (data and times); return the sha256 of the data read from src."""
    h = hashlib.sha256()
    with open(src, "rb") as fi, open(dst, "xb") as fo:
        while True:
            b = fi.read(CHUNK)
            if not b:
                break
            h.update(b)
            fo.write(b)
    shutil.copystat(src, dst)
    return h.hexdigest()


def _copy_tree(src, dst):
    """Copy src to the new directory dst; return {relative path: sha256} of the files."""
    os.mkdir(dst)
    digests, dirs = {}, []
    for rel, kind, path in _entries(src):
        out = os.path.join(dst, rel)
        if kind == "d":
            os.mkdir(out)
            dirs.append((path, out))
        elif kind == "l":
            os.symlink(os.readlink(path), out)
        else:
            digests[rel] = _copy_file(path, out)
    for s, d in reversed(dirs):
        shutil.copystat(s, d)
    shutil.copystat(src, dst)
    return digests


def shown_path(path):
    """path as docs/runs-archived.txt writes it: $BERINGIA_ARCHIVE/<rest> when it is under $BERINGIA_ARCHIVE."""
    archive = os.environ.get("BERINGIA_ARCHIVE", "")
    if not archive:
        return path
    root, real = os.path.realpath(archive), os.path.realpath(path)
    if real != root and os.path.commonpath([root, real]) == root:
        return "$BERINGIA_ARCHIVE/" + os.path.relpath(real, root)
    return path


def check_dest(dest):
    """Raises UsageError unless the archive root (--dest's parent) exists and, for a --dest under MOUNT_ROOT/<x>/,
    MOUNT_ROOT/<x> is a mount point (its drive is there)."""
    root = os.path.dirname(dest)
    if not os.path.isdir(root):
        raise UsageError(f"the archive root {root} does not exist (is its drive plugged in?); nothing is made there: "
                         f"make it by hand if it is meant to be new")
    rel = os.path.relpath(os.path.realpath(dest), os.path.realpath(MOUNT_ROOT))
    if rel != "." and not rel.startswith(".." + os.sep) and rel != "..":
        drive = os.path.join(MOUNT_ROOT, rel.split(os.sep)[0])
        if not os.path.ismount(drive):
            raise UsageError(f"{drive} is not a mount point: its drive is not there, and {dest} would be a directory "
                             f"of WSL's own disk; plug the drive in (wsl: sudo mount -t drvfs X: {drive})")


def _free_bytes(path):
    while not os.path.exists(path):
        path = os.path.dirname(path)
    return shutil.disk_usage(path).free


def move_run(runs_dir, dest, run_id):
    """Copy, verify and delete one run; return (files, bytes). Raises MoveError."""
    if Path(dest).name != "runs":
        raise MoveError(f"--dest must be a runs directory, not {dest}")
    src = os.path.join(runs_dir, run_id)
    final = os.path.join(dest, run_id)
    tmp = os.path.join(dest, f".{run_id}.archive-tmp")
    if os.path.lexists(final):
        raise MoveError(f"{final} exists already")
    if os.path.lexists(tmp):
        print(f"removing the unfinished copy {tmp} of an earlier attempt")
        shutil.rmtree(tmp)
    before = manifest(src)
    files, size = _totals(before)
    src_store = logarchive_cas.store_for_runs_root(Path(runs_dir))
    dst_store = logarchive_cas.store_for_runs_root(Path(dest))
    try:
        mirror_bytes = logarchive_cas.refs_missing_bytes(Path(runs_dir) / run_id, src_store, dst_store)
    except (OSError, ValueError) as e:
        raise MoveError(f"{run_id}: refs cannot be mirrored: {e}") from e
    free = _free_bytes(dest)
    if free < size + mirror_bytes + RESERVE:
        raise MoveError(f"not enough space in {dest} for {run_id}: {size + mirror_bytes} bytes needed, "
                        f"{free} free (keeping {RESERVE} free)")
    try:
        logarchive_cas.mirror_refs(Path(runs_dir) / run_id, src_store, dst_store)
    except (OSError, ValueError) as e:
        raise MoveError(f"{run_id}: refs cannot be mirrored: {e}") from e
    try:
        digests = _copy_tree(src, tmp)
        if manifest(tmp) != before:
            raise MoveError(f"the copy of {run_id} differs from the source (paths, types, sizes or links)")
        if manifest(src) != before:
            raise MoveError(f"{run_id} changed during the copy")
        for rel, digest in digests.items():
            if _sha256(os.path.join(tmp, rel)) != digest:
                raise MoveError(f"{run_id}/{rel}: the copy's sha256 differs from the source's")
        os.rename(tmp, final)
    except BaseException as e:
        shutil.rmtree(tmp, ignore_errors=True)
        if isinstance(e, OSError):
            raise MoveError(f"copying {run_id}: {e}") from e
        raise
    try:
        shutil.rmtree(src)
    except OSError as e:
        raise MoveError(f"{run_id} is copied and verified at {final}, but deleting {src} failed: {e}",
                        moved=True) from e
    return files, size


def record(list_path, run_id, line):
    """Put line into the archive list as the one line of run_id: replace the first, drop the others."""
    try:
        with open(list_path, encoding="utf-8") as f:
            lines = f.read().split("\n")
    except FileNotFoundError:
        lines = [""]
    if lines[-1] != "":
        lines.append("")
    out, done = [], False
    for ln in lines[:-1]:
        s = ln.strip()
        m = None if s.startswith("#") else check_evidence.ARCHIVED_ENTRY_RE.match(s)
        if m and m.group(1) == run_id:
            if not done:
                out.append(line)
                done = True
            continue
        out.append(ln)
    if not done:
        out.append(line)
    tmp = list_path + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        f.write("\n".join(out) + "\n")
    if os.path.exists(list_path):
        shutil.copymode(list_path, tmp)
    os.replace(tmp, list_path)


def _head(repo):
    r = subprocess.run(check_evidence.GIT + ["-C", repo, "rev-parse", "--short", "HEAD"],
                       capture_output=True, text=True)
    return r.stdout.strip() or "?"


def run(args):
    runs_dir = os.path.abspath(args.runs)
    dest = os.path.abspath(args.dest)
    if not os.path.isdir(runs_dir):
        raise UsageError(f"runs dir not found: {runs_dir}")
    if args.keep < 0:
        raise UsageError("--keep must be 0 or more")
    real_runs, real_dest = os.path.realpath(runs_dir), os.path.realpath(dest)
    if os.path.commonpath([real_runs, real_dest]) in (real_runs, real_dest):
        raise UsageError("--dest and --runs must not hold each other")
    check_dest(dest)
    repo = check_evidence.repo_root(args.repo or os.getcwd())
    list_path = os.path.join(repo, check_evidence.ARCHIVED_LIST)
    baseline = baseline_run(repo)
    jobs = _jobs(args.runq)
    runs, others = list_runs(runs_dir)
    protected, ndocs = protect_list(repo, runs_dir)
    extra = set(args.protect)
    reasons = plan(runs, args.keep, baseline, set(protected), extra, runs_dir, jobs, args.include_cited)
    if args.ids:
        unknown = [i for i in args.ids if i not in reasons]
        if unknown:
            raise UsageError(f"not a run in {runs_dir}: {' '.join(unknown)}")
        kept = [f"{i} ({', '.join(reasons[i])})" for i in args.ids if reasons[i]]
        if kept:
            raise Refused("refusing to move runs that the rule keeps: " + "; ".join(kept))
        todo = sorted(set(args.ids))
    else:
        todo = [rid for rid in runs if not reasons[rid]]
    for rid in todo:
        if os.path.lexists(os.path.join(dest, rid)):
            raise UsageError(f"{os.path.join(dest, rid)} exists already; resolve it by hand")
    sizes = {rid: _totals(manifest(os.path.join(runs_dir, rid))) for rid in todo}

    date = time.strftime("%Y-%m-%d")
    print(f"archive_runs: {'moving' if args.apply else 'dry run (nothing is changed; --apply moves)'}")
    print(f"runs: {runs_dir} ({len(runs)} runs)")
    print(f"dest: {dest} ({_free_bytes(dest)} bytes free)")
    print(f"docs: {ndocs} files in {repo} at {_head(repo)}")
    print(f"protect list: {len(protected)} ids: {' '.join(protected)}"
          + (" (--include-cited: they move too, unless kept for another reason)" if args.include_cited else ""))
    print(f"baseline: {baseline} ({BASELINE_DOC}; always kept)")
    print(f"extra protected: {' '.join(sorted(extra)) or '-'}")
    print(f"newest kept: {args.keep}")
    print(f"runq: {args.runq} ({len(jobs)} jobs running or pending: {' '.join(j[0] for j in jobs) or '-'})")
    print()
    for rid in runs:
        if rid in sizes:
            cited = ", cited" if rid in protected else ""
            print(f"move {rid}  {sizes[rid][0]} files, {sizes[rid][1]} bytes{cited}")
        else:
            print(f"keep {rid}  {', '.join(reasons[rid]) or 'not named'}")
    for name in others:
        print(f"skip {name}  not a run directory")
    total = sum(s[1] for s in sizes.values())
    print(f"total: {len(runs)} runs; keep {len(runs) - len(todo)}, move {len(todo)} ({total} bytes)")
    if not args.apply:
        return 0

    if not os.path.isdir(dest):
        os.mkdir(dest)  # only --dest: its parent, the archive root, exists (check_dest)
    note = f"，{args.note}" if args.note else ""
    moved, moved_bytes = 0, 0

    def failed(msg):  # after the first change: exit 3, never 2
        print(f"moved {moved} runs, {moved_bytes} bytes before the failure")
        print(f"error: {msg}", file=sys.stderr)
        return 3

    def recorded(rid, final, line):
        """Write the archive-list line; on failure, a message naming the run and where it went."""
        try:
            record(list_path, rid, line)
            return None
        except OSError as e:
            return (f"{rid} is moved to {final}, but writing {list_path} failed ({e}); "
                    f"add this line to it by hand: {line}")

    for rid in todo:
        final = os.path.join(dest, rid)
        line = f"{rid} {shown_path(final)}（移动于 {date}{note}）"
        try:
            use = in_use(runs_dir, rid, _jobs(args.runq))
        except (OSError, UsageError) as e:
            return failed(f"reading the runq queue before moving {rid}: {e}")
        if use:
            print(f"skipped {rid}: {use} now")
            continue
        try:
            files, size = move_run(runs_dir, dest, rid)
        except (MoveError, OSError) as e:
            if not getattr(e, "moved", False):
                return failed(f"{rid}: {e}")
            moved += 1
            return failed(f"{e}; " + (recorded(rid, final, line) or f"{rid} is recorded in {list_path}"))
        moved += 1
        moved_bytes += size
        err = recorded(rid, final, line)
        print(f"moved {rid} -> {final}: {files} files, {size} bytes, sha256 verified"
              + (" (NOT recorded)" if err else ""))
        sys.stdout.flush()
        if err:
            return failed(err)
    print(f"moved {moved} runs, {moved_bytes} bytes; recorded in {list_path}")
    return 0


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--runs", required=True, metavar="DIR", help="the runs directory (<DIR>/<run-id>)")
    ap.add_argument("--dest", required=True, metavar="DIR", help="where the moved runs go (<DIR>/<run-id>)")
    ap.add_argument("--keep", type=int, default=10, metavar="N", help="keep the N newest runs (default 10)")
    ap.add_argument("--protect", action="append", default=[], metavar="ID",
                    help="keep this run as well; may be given more than once (the baseline is always kept)")
    ap.add_argument("--include-cited", action="store_true",
                    help="move the runs the docs cite as well (not the baseline, the newest, the extras or one "
                         "in use); the archive list keeps their citations valid")
    ap.add_argument("--runq", default=DEFAULT_RUNQ, metavar="DIR",
                    help=f"the runq queue whose running/ and pending/ jobs are checked (default {DEFAULT_RUNQ})")
    ap.add_argument("--repo", metavar="DIR", help="the repository whose docs are read (default: the one holding the cwd)")
    ap.add_argument("--note", default="", help="added to each archive-list line after the date (e.g. 'Task 10')")
    ap.add_argument("--apply", action="store_true", help="move the runs (default: print the plan only)")
    ap.add_argument("ids", nargs="*", metavar="ID", help="move only these runs (each must be one the rule moves)")
    args = ap.parse_intermixed_args(argv)
    try:
        return run(args)
    except Refused as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
    except (UsageError, MoveError, OSError, RuntimeError, ValueError) as e:
        print(f"error: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
