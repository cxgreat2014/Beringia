<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 0012 — Which trees and branches are current, and where builds and runs live

Status: accepted (2026-12-07; decisions D1, D5, D6, D7 of the project consolidation, taken by the user as recommended)

## Context

By 2026-12-06 the project's code was spread over about 24 git trees: the Windows checkout, `/home/solar/wt/gpu12`
(`work-gpu12`, which holds the `.git` shared by the other worktrees), `/home/solar/wt/gpu-main` (`work-144hz`),
`/home/solar/wt/main-integrate` (`main`), and many experiment trees under `/home/solar/beringia-work/wt/`. The old
`CLAUDE.md` of the Windows checkout still named `/home/solar/wt/gpu12` as "the only source and build tree" and
`r0/scratchpad/gpu12-agent/t13-job.sh` as the entry for GPU trials. Neither matches how work is done now. The
milestone run it protects (`20261204-051045`) is no longer on disk (`ls /mnt/c/Users/solar/xnu-work/runs` on
2026-12-07 shows 94 run directories, from `20261204-070157` to `20261206-145440`).

Before anything was decided, every tree's unique content was rescued into `refs/heads/rescue/<tree>-20261206/*`
(33 rescue branches in gpu12's `.git`, checked 2026-12-07), and a verified backup was written to
`D:\beringia-backup-20261206\`. Nothing is deleted by this ADR; each deletion or move is confirmed one by one.

## Decision

### D1 — The tree and the branches

- **Daily editing and runs**: `/home/solar/wt/gpu-main`, branch `main` since 2026-12-07 (the user moved development
  off `work-144hz`: every landing goes to `main`, which is fast-forward-pushed to GitHub; `work-144hz` is retired
  and `/home/solar/wt/main-integrate` is a detached HEAD). Until then it was `work-144hz`.
- **`main`** is the integration branch, checked out in the `/home/solar/wt/main-integrate` worktree.
- **`/home/solar/wt/gpu12` stays where it is**: it holds the `.git` of gpu-main and main-integrate, so moving or
  deleting it breaks both. Its branch `work-gpu12` is **frozen** and gets the tag `archive/work-gpu12-20261204`
  (the tag is made by the consolidation's branch task; on 2026-12-07 `git tag -l` shows none yet).
- Not chosen: a fresh clean worktree with gpu12 turned into a bare repository. It would be tidier, but it moves the
  `.git` that two live worktrees depend on, for no gain in daily work.
- Related, executed later and recorded here in one line each: **D2** work-gpu12's unique commits are ported one by
  one from a `git cherry`/patch-id table, with no wholesale merge; **D3** `work-144hz` is rebased onto `main` to
  absorb `c8882aa`, a push of `backup/work-144hz` needs the user's explicit OK, and nothing is merged into `main`
  (superseded 2026-12-07: `main` was fast-forwarded to `work-144hz` and is now the daily branch)
  until the three problem plans (wedge, black screen, VAIL) are done; **D4** the 20 old trees are deleted on
  2026-12-07, each once its re-inventory is 0 and its bundle is verified (which tree, which backup:
  `docs/research/2026-12-07-cleanup-record.md` §1).

### The build root

The build root is `$BERINGIA_WORK/wt/<worktree>/build`, set by `local.env` (git-ignored, in the tree):
`local.env:8` `BERINGIA_WORK=/home/solar/beringia-work`, `local.env:28`
`BERINGIA_BUILD=/home/solar/beringia-work/wt/gpu-main/build`. `scripts/lib/env.sh:10` sources `local.env`;
`scripts/lib/env.sh:40` is the default when `local.env` sets nothing, `BERINGIA_BUILD=$BERINGIA_WORK/build`. So
`/home/solar/beringia-work/build` is the fallback, not the current root. Build output stays out of git.

### D5 — The Windows checkout

After its unique content was rescued, the Windows checkout (`C:\Users\solar\Desktop\ws\Beringia`) is a **read-only
archive**: no edits, builds or runs from it. It remains the working directory of Claude Code sessions, so its
untracked `CLAUDE.md` stays there and is rewritten to follow this ADR. `r0/` (the run queue `r0/runq.sh`,
`r0/sync-wt.sh`, `r0/scratchpad/gpu12-agent/`, `r0/scratchpad/ghidra-dump/`) also stays in place: they are referenced.
- Not chosen: switching the checkout to `main` and syncing it regularly. That keeps a second editable tree, which is
  what the consolidation removes.

### D6 — Runs: where, and how many are kept

- Runs stay on `/mnt/c/Users/solar/xnu-work/runs/<id>/` (`local.env:31` `BERINGIA_RUNS_DIR`). Moving them to ext4 is
  a separate item.
- Runs that a document cites go on a **protection list**; the others move to `E:\beringia-archive\runs\`
  (`/mnt/e/beringia-archive/runs/`; the archive was `D:\beringia-archive\` until 2026-12-07, when it moved to E:
  with the rest of the old data on D:, `docs/research/2026-12-07-cleanup-record.md` §6).
- The new baseline run exists (`docs/baseline.md`), so the retention rule is **the newest 10 runs plus the
  protection list plus the baseline**. Runs are moved, not deleted, by `tools/docs/archive_runs.py`: it computes
  the protection list from the docs itself, refuses to move a protected run, and lists each moved id in
  `docs/runs-archived.txt`. The first move was on 2026-12-07 (what moved and how:
  `docs/research/2026-12-07-cleanup-record.md` §2).
- Under disk pressure (C: or D: below 50 GiB; the disk-relief brief, r0\diskwatch\agent-brief.md in the Windows
  checkout) the cited runs may move as well, never the newest 10 or the baseline: `archive_runs.py --include-cited`.
  Their citations stay valid, because every moved id gets its line in `docs/runs-archived.txt`, which
  `tools/docs/check_evidence.py` reads. The first such move, 53 runs from C: to `E:\beringia-archive\runs\`, was on
  2026-12-07 (`docs/research/2026-12-07-cleanup-record.md` §5).
- Not chosen: the old rule "keep 3 runs plus a milestone". Its milestone no longer exists, and 3 runs are too few
  to compare a regression against.
- `p1` runs: `bash scripts/run/p1/run-p1.sh`, in git since the consolidation plan's Task 9 (2026-12-07). Before
  that the entry was `/home/solar/beringia-work/p1/run-p1.sh`, outside git; that path is kept as a one-line exec
  forwarder to the copy in `/home/solar/wt/gpu-main` (written once the entry is on work-144hz), so that queued jobs
  keep working.

### D7 — Who owns which status document

- `README.md`: the outward overview.
- `ROADMAP.md`: milestones and goals, with 144 Hz and its measured state added.
- `docs/current-issues.md`: open problems only, each with evidence (run id, commit, file:line); an entry with no
  evidence says "not verified".
- `docs/superpowers/plans/INDEX.md`: the ledger of plans (created 2026-12-07 by the consolidation plan's Task 8).
- The Chinese worklog of 12-04..06 moves to `docs/research/2026-12-04-06-worklog.md`.
- The Windows `plan.md` rewrite is merged into `docs/plan.md`.
- Not chosen: one new docs/status.md as the single source of status. Status of different kinds (goal, open issue,
  plan) changes at different rates and needs different evidence; one file would mix them.

## Consequences

- Searches, edits and builds go to `/home/solar/wt/gpu-main` and `/home/solar/beringia-work`; a session that finds
  itself in the Windows checkout reads, and edits only `CLAUDE.md` and `r0/`.
- Commits are local only. Nothing is pushed without the user's explicit agreement, backup branches included, and a
  pushed branch's history is not rewritten.
- `CLAUDE.md` is rewritten from the old rescue copy (`rescue/windows-20261206/wip:CLAUDE.md`); the layers
  (source / build / run / archive), the `r0/` layout and the decompilation query rule stay.
- Consequence of keeping runs on `/mnt/c`: every run still pays drvfs speed, and full-tree `grep`/`du` there stays
  forbidden.

## Risks

- A `local.env` that is git-ignored is not in a backup of the repository; a new worktree needs its own, or the
  build lands in the fallback `$BERINGIA_WORK/build`.
- `/home/solar/beringia-work/runs` also exists (356 entries, oldest `20261129-000123`) and is not the runs location
  above; what it holds is not verified here and no rule above applies to it.
