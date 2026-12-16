# patches/xnu/

Changes to Apple's XNU, as patches against **`xnu-12377.121.6`** (commit `ac9718fb1af618d5ce8678d0dc6e8a58f252216f`,
the macOS 26.5 kernel; 26.5.1 / 25F80 runs xnu-12377.121.6~2), applied in the order of [`series`](series) by `beringia xnu prepare` (`crates/cli/src/install/xnu.rs`; `scripts/xnu/prepare.sh` until 2026-12-15).

| Directory | What |
|---|---|
| `patches/build/` | Building XNU on a Linux host with upstream LLVM (no runtime effect) |
| `patches/hosted/` | The BERINGIA hosted machine glue: each patch one topic, all guarded by `beringia_hosted()` |
| `include/beringia/` | The ABI shared with `beringia_xnu.ko` (MIT), copied into `EXTERNAL_HEADERS/beringia/` |

Workflow:

```sh
beringia xnu prepare            # pristine tag + series on branch "beringia" in $BERINGIA_XNU_SRC
# edit, commit in $BERINGIA_XNU_SRC (one topic per commit; subject "build: ..." for build-only changes)
beringia xnu export             # regenerate patches/ and series from those commits
beringia xnu prepare --check    # the series applies to the pristine tag
```

Patches are APSL-2.0 (modifications of APSL code).
