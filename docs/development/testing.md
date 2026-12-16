<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Testing and real-run gates

## Test layers

| level | command | what it proves |
|---|---|---|
| L0 local | `python3 -I tests/gpu/route-c-e2e.py --out DIR` from Windows | the stage suites and their protocols; no guest and no boot |
| L1 guest smoke | `beringia experiment` with a gate | the loader and boot path reach the desktop |
| L2 capture-agent/capture-presenter | the acceptance runbooks | capture over viewer-link v2 and the Windows presenter |
| L3 soak | the acceptance soak procedure | the same paths hold for a long run without restarts |

The local runner refuses `--out` inside the repository. The presenter stage
needs Windows; a WSL-only run reports that stage as FAIL by design.

## Gates

| gate | artifacts (`cargo xtask artifacts --gate NAME`) | boot variant | golden |
|---|---|---|---|
| `capture-probe` | `macos`, `gpud` | the default bring-up | recorded in the run |
| `display-acceptance` | `macos`, `cpu-bundle`, `remote-client`, `gpud`, `windows` | `beringia_pci=1 beringia_accel=1 beringia_metal=2 beringia_present=2` | `system.warm.img` (`BERINGIA_GOLDEN`'s default; another name is refused) |
| `capture-agent` | `macos`, `gpud`, `windows` | the acceptance capture-agent variant | recorded in the run |
| `capture-presenter` | `macos`, `gpud`, `remote-client`, `windows` | the acceptance capture-presenter variant | recorded in the run |
| `capture-soak` | `macos`, `gpud`, `remote-client`, `windows` | the acceptance soak variant | recorded in the run |

Gate artifacts are checked before the disk copy. `gpud` depends on `m2v-bridge` (the
metal2vulkan bridge it loads), and `remote-client` on `cpu-bundle`, so a gate also checks
each dependency's manifest and `cargo xtask artifacts build` builds it first. A gate may only claim a result
from a run whose `meta.txt` carries the preflight provenance.

## Before a gate

```bash
. scripts/lib/env.sh
export BERINGIA_GATE=display-acceptance
cargo xtask artifacts build --gate display-acceptance
cargo xtask artifacts check --gate display-acceptance
# then the runbook's beringia experiment command
```

`beringia experiment` runs the preflight (`crates/cli/src/run/preflight.rs`) when
`BERINGIA_GATE` is set. The preflight checks the gate's artifacts, the required
boot tokens, the golden image and the host (another instance's modules loaded or
a `beringia-gpud` still running refuse the boot; a load average above 4 warns, and
refuses with `BERINGIA_GATE_STRICT_HOST=1`); it refuses an unknown gate before any module
loads or disk is copied. On success it writes `preflight.json` and
`preflight.env`, and `meta.txt` carries the commit, dirty flag, every artifact
manifest hash, the golden sha256 and the boot args.

`--skip-build` on the local runner performs the same artifact checks for
`gpud` and the Windows side (`cargo xtask artifacts check --need gpud`, `--need windows`);
it never consumes them unchecked. The summary records the commit, dirty flag and the
sha256 of the binaries the stages used (`cargo xtask artifacts provenance`).

## The display acceptance test

The acceptance test of the display path a customer uses (WindowServer on the remote Metal device, the display
ring, the desktop's Windows window): it boots the desktop, runs the capture probe on a test window in two phases and records the
frame rates, the presents and the permission checks.

Until 2026-12-12 this test was called "P1": its entry was run-p1.sh under scripts/run, its gate p1-gpu, its
switches P1_*, its checker p1_check.py under tests/gpu, and the gates of the capture route were p1, p2, p3 and
soak (now `capture-probe`, `capture-agent`, `capture-presenter`, `capture-soak`). Research records and finished
plans from before keep the old names (`docs/paths-moved.txt` says where each file went); evidence from before stays
in `$BERINGIA_WORK/p1/evidence-<time>/`.


A real display acceptance run is `tests/acceptance/display-acceptance.sh`, run as root with no arguments (the `ACCEPT_*`
variables in its header pick the variant). It leaves one evidence directory per run under
`$BERINGIA_WORK/acceptance/display-*`.

The gate is `display-acceptance` unless `ACCEPT_GATE` says otherwise; `ACCEPT_GATE=` (set and empty) boots with
no gate, which is how the boot UI runs go. That replaces the gate-off copy of the entry
(`tcc-observe-run.sh`) that older plans regenerate with `sed`, e.g.
`docs/superpowers/plans/2026-12-06-boot-ui-window-state.md:68` and
`docs/superpowers/plans/2026-12-06-display-association-verification.md:89`: that recipe is
obsolete.
Judge the newest one with the rates parser and the display acceptance checker:

```bash
ev=$(ls -dt "$BERINGIA_WORK"/acceptance/display-* | head -1)
beringia perf rates "$ev"
beringia check display-check --evidence "$ev"
```

`beringia perf rates` prints the probe A/B rates, seed changes per second, guest presents
per second and the basis it was measured over, viewer fps and gpud
`display_process`; a missing file leaves its fields `missing` and the command
still exits 0. `beringia check display-check` prints `PASS` (exit 0) or `PENDING` with one reason
per line (exit 2), and reports a missing or truncated log as a reason instead of
raising. Its verdict includes the tccd-restart and window-hide rules, not only
the rate: `tccd-restart.log` must be present and record a successful kickstart,
and `redwindow.log` (when present) must show the `hidden` event. Only a `PASS`
may change the capture-probe gate row in
`docs/research/2026-12-05-route-c-v1-acceptance.md`.

## When an artifact is stale

Run the checker first: `cargo xtask artifacts check --gate NAME`.
Every `STALE` line names the artifact whose source, dependency, builder or output
changed. The commit an artifact was built at is recorded, not compared: a commit
that changes none of its sources (documentation) leaves it current. Rebuild through `cargo xtask artifacts build` (the `fix:` line names the command) — never rerun a gate on an
artifact the checker rejected, and never rebuild a dependent without its
dependency.
