<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Repository and build layout

Four layers, kept strictly apart. Nothing in the build, run or archive layer is
committed; the repository holds sources and documentation only.

| layer | location | contents |
|---|---|---|
| source | a git worktree such as `~/wt/gpu-main` | tracked sources; no binaries, images, Apple binaries or pseudocode |
| build | `$BERINGIA_BUILD` for this tree, plus the shared `$BERINGIA_WORK/gpu/{remote,dist,dzn}` | build outputs, each artifact directory with a `manifest.json` |
| run | `$BERINGIA_RUNS_DIR/<run id>` and `$BERINGIA_WORK/acceptance/display-*` | `preflight.json`, `preflight.env`, `meta.txt`, console and stage logs |
| archive | `$BERINGIA_WORK/archive/<YYYY-MM-DD>/` | cleanup output; the tool archives, it does not delete |

## Paths in the documents

The documents write a location as the variable that holds it, not as one machine's path: `local.env` and
`beringia env` (`crates/core/src/rules.rs`) give each its value on yours.

| variable | what | default |
|---|---|---|
| `$BERINGIA_ROOT` | this source tree | the tree `scripts/lib/env.sh` is sourced from |
| `$BERINGIA_WORK` | everything downloaded or built, the run queue, evidence | `~/beringia-work` |
| `$BERINGIA_BUILD` | this tree's build root | `$BERINGIA_WORK/build` (the maintainer's `local.env`: `$BERINGIA_WORK/wt/<worktree>/build`) |
| `$BERINGIA_RUNS_DIR` | run directories, `<run id>/` each | `$BERINGIA_WIN_DIR/runs`, else `$BERINGIA_WORK/runs` |
| `$BERINGIA_WIN_DIR` | the Windows-side directory (watchdog marker, console log) | unset; the maintainer's is `C:\Users\<you>\xnu-work` |
| `$BERINGIA_XNU_SRC`, `$LINUX_KDIR`, `$BERINGIA_DROIDVM` | the XNU tree, the WSL kernel tree, macOS-DroidVM | see `crates/core/src/rules.rs` |
| `$BERINGIA_ARCHIVE` | the maintainer's cold-data drive: archived runs (`runs/<id>/`), console logs, evidence | none: nothing builds or runs from it; `cargo xtask runs archive --dest` names it |

`~/wt/<name>` is one of the maintainer's worktrees ([ADR 0012](../adr/0012-trees-branches-and-run-locations.md)).
A record quoted from a run (a `meta.txt`, a command's output) shows the maintainer's paths in the same form.
`cargo xtask docs` (in CI) finds a home directory or the archive drive written out in a current document, and
every relative link or anchor that leads nowhere in any of them.

## Build artifacts and manifests

`crates/artifacts` is the single registry: it names each artifact, its
builder, outputs, source roots, dependencies and the artifacts a gate needs
(`cargo xtask artifacts` lists them; `--gate NAME` gives a gate's in dependency order).
`gpud` depends on `m2v-bridge`; the bridge is built from the pinned metal2vulkan
tree with `patches/metal2vulkan` applied, and `gpud`'s manifest
records the bridge's manifest hash.

Build through `cargo xtask artifacts build`, never by calling a builder directly
for a gate. It builds dependencies first, removes the artifact's old
manifest before its builder runs, and writes a new manifest only when the builder
succeeds and every registered output exists.

Each `manifest.json` (schema 1) records the artifact name, builder argv, build
time, repository commit/dirty/branch, every source and output with its sha256,
and the manifest hash of each dependency. `cargo xtask artifacts check` fails
when a source changed or was added, a dependency was rebuilt, the builder changed,
or an output is missing or changed; the commit is recorded, not compared. `beringia`
runs the same check before the desktop, the warm-up and a gated experiment
(whose preflight, `crates/cli/src/run/preflight.rs`, also checks the boot arguments,
the golden image and the host). Manifests live next to the artifact, never
in the repository.

## Protected paths

Cleanup never moves or deletes these top-level names under `$BERINGIA_WORK`:
`secrets`, `assets`, `deps`, `toolchain`, `kdk`, `src`, `wt`, `gpu`, `build`,
`runq`, `acceptance` and `p1`, and it never touches the repository itself. The protection
check resolves symlinks, so a link named like an experiment does not bypass it.

## Cleanup

`cargo xtask clean --work "$BERINGIA_WORK" --runs "$BERINGIA_RUNS_DIR"` (xtask/src/clean.rs) is a dry-run planner by default. `--apply` archives
old experiment directories (`build144-*`, `build-main-*`, `c0-*`, `c1-*`,
`c2-*`, `cleanup-*`, `e2e-*`) into `archive/<date>/`. Run directories are only
reported as candidates; deleting them requires an explicit `--delete-runs`.

The display acceptance evidence under `$BERINGIA_WORK/acceptance` (before 2026-12-12: `$BERINGIA_WORK/p1`) and the secret store under
`$BERINGIA_WORK/secrets` are permanent.
