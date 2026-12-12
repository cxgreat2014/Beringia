# Repository and build layout

Four layers, kept strictly apart. Nothing in the build, run or archive layer is
committed; the repository holds sources and documentation only.

| layer | location | contents |
|---|---|---|
| source | a git worktree such as `/home/solar/wt/gpu-main` | tracked sources; no binaries, images, Apple binaries or pseudocode |
| build | `$BERINGIA_BUILD` for this tree, plus the shared `$BERINGIA_WORK/gpu/{remote,dist,dzn}` | build outputs, each artifact directory with a `manifest.json` |
| run | `$BERINGIA_RUNS_DIR/<run id>` and `$BERINGIA_WORK/acceptance/display-*` | `preflight.json`, `preflight.env`, `meta.txt`, console and stage logs |
| archive | `$BERINGIA_WORK/archive/<YYYY-MM-DD>/` | cleanup output; the tool archives, it does not delete |

## Build artifacts and manifests

`tools/build/artifacts.py` is the single registry: it names each artifact, its
builder, outputs, source roots, dependencies and the artifacts a gate needs.
`gpud` depends on `m2v-bridge`; the bridge is built from the pinned metal2vulkan
tree with `gpu/cpu-metal/patches/metal2vulkan` applied, and `gpud`'s manifest
records the bridge's manifest hash.

Build through `scripts/build/artifacts.sh`, never by calling a builder directly
for a gate. The entrypoint builds dependencies first, removes the artifact's old
manifest before its builder runs, and writes a new manifest only when the builder
succeeds and every registered output exists.

Each `manifest.json` (schema 1) records the artifact name, builder argv, build
time, repository commit/dirty/branch, every source and output with its sha256,
and the manifest hash of each dependency. `tools/build/check_artifacts.py` fails
when a source changed or was added, the commit moved, a dependency was rebuilt,
or an output is missing or changed. Manifests live next to the artifact, never
in the repository.

## Protected paths

Cleanup never moves or deletes these top-level names under `$BERINGIA_WORK`:
`secrets`, `assets`, `deps`, `toolchain`, `kdk`, `src`, `wt`, `gpu`, `build`,
`runq`, `acceptance` and `p1`, and it never touches the repository itself. The protection
check resolves symlinks, so a link named like an experiment does not bypass it.

## Cleanup

`tools/worktree/clean.py` is a dry-run planner by default. `--apply` archives
old experiment directories (`build144-*`, `build-main-*`, `c0-*`, `c1-*`,
`c2-*`, `cleanup-*`, `e2e-*`) into `archive/<date>/`. Run directories are only
reported as candidates; deleting them requires an explicit `--delete-runs`.

The display acceptance evidence under `$BERINGIA_WORK/acceptance` (before 2026-12-12: `$BERINGIA_WORK/p1`) and the secret store under
`$BERINGIA_WORK/secrets` are permanent.
