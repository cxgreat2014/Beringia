# Testing and real-run gates

## Test layers

| level | command | what it proves |
|---|---|---|
| L0 local | `python3 -I tests/gpu/route-c-e2e.py --out DIR` from Windows | the stage suites and their protocols; no guest and no boot |
| L1 guest smoke | `scripts/run/experiment.sh` with a gate | the loader and boot path reach the desktop |
| L2 P2/P3 | the acceptance runbooks | capture over viewer-link v2 and the Windows presenter |
| L3 soak | the acceptance soak procedure | the same paths hold for a long run without restarts |

The local runner refuses `--out` inside the repository. The presenter stage
needs Windows; a WSL-only run reports that stage as FAIL by design.

## Gates

| gate | artifacts (`--gate`) | boot variant | golden |
|---|---|---|---|
| `p1` | `macos`, `gpud` | the default bring-up | recorded in the run |
| `p1-gpu` | `macos`, `cpu-bundle`, `remote-client`, `gpud` | `beringia_pci=1 beringia_accel=1 beringia_metal=2 beringia_present=2` | `system.container.img` (`scripts/lib/env.sh`) |
| `p2` | `macos`, `gpud`, `winview` | the acceptance P2 variant | recorded in the run |
| `p3` | `macos`, `gpud`, `remote-client`, `winview` | the acceptance P3 variant | recorded in the run |
| `soak` | `macos`, `gpud`, `remote-client`, `winview` | the acceptance soak variant | recorded in the run |

Gate artifacts are checked before the disk copy. `gpud` depends on `m2v-bridge` (the
metal2vulkan bridge it loads), so every gate that includes `gpud` also checks the bridge's
manifest and rebuilds it first. A gate may only claim a result
from a run whose `meta.txt` carries the preflight provenance.

## Before a gate

```bash
. scripts/lib/env.sh
export BERINGIA_GATE=p1-gpu
scripts/build/artifacts.sh --gate p1-gpu
python3 -I tools/build/check_artifacts.py --gate p1-gpu
# then the runbook's experiment.sh command
```

`scripts/run/experiment.sh` runs `tests/gates/preflight.py` when
`BERINGIA_GATE` is set. The preflight checks the gate's artifacts, the required
boot tokens and the golden image; it refuses an unknown gate before any module
loads or disk is copied. On success it writes `preflight.json` and
`preflight.env`, and `meta.txt` carries the commit, dirty flag, every artifact
manifest hash, the golden sha256 and the boot args.

`--skip-build` on the local runner performs the same artifact checks for the
`gpud` binary and its own winview directory; it no longer consumes them
unchecked. The summary records the commit, dirty flag and the sha256 of the
binaries the stages used.

## After a real P1 run

A real P1 run is `scripts/run/p1/run-p1.sh`, run as root with no arguments (the `P1_*`
variables in its header pick the variant). It leaves one evidence directory per run under
`$BERINGIA_WORK/p1/evidence-*`.

The gate is `p1-gpu` unless `P1_GATE` says otherwise; `P1_GATE=` (set and empty) boots with
no gate, which is how the boot UI runs go. That replaces the gate-off copy of the entry
(`tcc-observe-run.sh`) that older plans regenerate with `sed`, e.g.
`docs/superpowers/plans/2026-12-06-boot-ui-window-state.md:68` and
`docs/superpowers/plans/2026-12-06-display-association-verification.md:89`: that recipe is
obsolete.
Judge the newest one with the rates parser and the P1 checker:

```bash
ev=$(ls -dt "$BERINGIA_WORK"/p1/evidence-* | head -1)
python3 -I tools/debug/rates.py "$ev"
python3 -I tests/gpu/p1_check.py --evidence "$ev"
```

`rates.py` prints the probe A/B rates, seed changes per second, guest presents
per second and the basis it was measured over, viewer fps and gpud
`display_process`; a missing file leaves its fields `missing` and the command
still exits 0. `p1_check.py` prints `PASS` (exit 0) or `PENDING` with one reason
per line (exit 2), and reports a missing or truncated log as a reason instead of
raising. Its verdict includes the tccd-restart and window-hide rules, not only
the rate: `tccd-restart.log` must be present and record a successful kickstart,
and `redwindow.log` (when present) must show the `hidden` event. Only a `PASS`
may change the P1 gate row in
`docs/research/2026-12-05-route-c-v1-acceptance.md`.

## When an artifact is stale

Run the checker first: `python3 -I tools/build/check_artifacts.py --gate NAME`.
Every `STALE` line names the artifact whose source, dependency, commit or output
changed. Rebuild through `scripts/build/artifacts.sh` — never rerun a gate on an
artifact the checker rejected, and never rebuild a dependent without its
dependency.
