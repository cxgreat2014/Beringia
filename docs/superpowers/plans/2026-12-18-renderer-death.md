# A Renderer's Death: Reproduce It, Fix Its Cause, Name It in the Start's Error — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** gpud's serving process no longer dies when metal2vulkan resets a command pool that holds a recording command buffer, and when a renderer does die, `beringia start`'s error says so.

**Architecture:** A C test program drives the bridge in its own process on dozen (as `bench-local` does) through the sequence the core dump shows: a command buffer abandoned while recording, then new command buffers that take its pool back. With that test failing, dozen's `dzn_cmd_buffer_reset` is patched (`patches/mesa-dzn/0004`). Separately, a pure function reads gpud's log for a serving process's death, and a failed start appends it to its error.

**Tech Stack:** C (Mesa dozen, the xm2v bridge API), Rust (`crates/cli`, `xtask`), bash test scripts; Ubuntu-24.04 on the user's PC with `/dev/dxg` (NVIDIA GeForce RTX 3060 Ti).

**Spec:** `docs/current-issues.md`, the row "gpud's serving process sometimes dies inside NVIDIA's D3D12 driver; the application it served cannot draw again, and Setup Assistant then crashes". Evidence: `E:\beringia-archive\evidence\gpud-crash-20261218\` (`gpud-6593.core`, `gdb-bt.txt`, `dis-reset.txt`).

## What is known, and what is not

- Known (the core dump): the fault is in `ID3D12GraphicsCommandList1_Close`, called by `dzn_cmd_buffer_reset` (`src/microsoft/vulkan/dzn_cmd_buffer.c`, the `if (cmdbuf->vk.state == MESA_VK_COMMAND_BUFFER_STATE_RECORDING && cmdbuf->vk.level == VK_COMMAND_BUFFER_LEVEL_PRIMARY)` block), under `vk_common_ResetCommandPool`, under metal2vulkan's `Spares::take` (`crates/metal2vulkan-runtime/src/spares.rs`: `if pool.recording { reset_command_pool }`). metal2vulkan's module docs say when a spare pool holds a recording command buffer: one "dropped unsubmitted (an encoder never ended, a recording an error cut short)", or one that "completed with a recording it left unused". Resetting such a pool is legal Vulkan.
- Known (the source): that function releases the command buffer's internal buffers (`dzn_cmd_buffer_drop_internal_bufs`, from `patches/mesa-dzn/0001`) and resets its descriptor heap pools **before** it closes the list that still refers to them.
- Not known: which of the list's references the driver follows in `Close` (its own internal buffers, or objects the application destroyed since). Task 1 decides it.

## Not in this plan

- **Opening a new ring for an application whose renderer died.** The client's handles are ids of objects that lived in the dead process (`gpu/dzn/remote-client/src/client.c`: one connection, `xr_dead` for good). A new connection would serve new objects only; every texture, pipeline and layer the application already holds would stay dead, and the plugin's one `MTLDevice` would need its handle swapped under running code. That is a design of its own and is not needed if the death does not happen. It stays in the issue row.
- metal2vulkan is not changed: what it does is legal.

## Global Constraints

- Work on a branch `tmp/renderer-death` cut from `main`; merge fast-forward, push `main`, delete the branch.
- Commit messages `type(scope): …`, author as configured; **no Claude/Anthropic co-author or "generated with" line**. `git add` by file name.
- Changes to Mesa live only in `patches/mesa-dzn/NNNN-*.patch` (applied by `gpu/dxg/scripts/build-dzn.sh`, `apply_patches "$src" mesa-dzn`); no upstream tree, build output, core dump or log is committed.
- The dozen tests run only in `Ubuntu-24.04` on the user's PC, in the check tree `/home/solar/wt/check` (never `/home/solar/wt/gpu-main`), with `BERINGIA_WORK`'s dozen (`$BERINGIA_WORK/gpu/dzn`) and `cargo xtask gpud`'s output.
- State lines in docs cite a run id, commit or file:line, else say 未核实.
- One macOS at a time; boots are combined into Task 4's single session.
- Before merging: `cargo fmt --all --check`; `cargo clippy --workspace --all-targets --locked --exclude beringia-app --exclude beringia-viewer -- -D warnings`; `cargo test -p beringia -p xtask`; `cargo xtask docs` (0 findings).

## Review Focus

1. **A secondary command buffer in the recording state is reset** → it has no D3D12 list of its own; the reset must not touch `cmdbuf->cmdlist` for it (the `level == PRIMARY` condition stays on every new line). Covered by Task 2 Step 5's regression runs (metal2vulkan's suite on dozen uses secondaries).
2. **The reset's new D3D12 call fails** (only if Task 2 takes the second fix) → the command buffer records its error (`vk_command_buffer_set_error`) and the next `vkBeginCommandBuffer` returns it; no null list is used. Task 2 Step 3 pins it in the patch text.
3. **gpud's log is missing or unreadable when a start fails** → the start's error is what it is today, nothing added. Task 3 test `no_log_adds_nothing`.
4. **Several serving processes died in one run** → the error names the last one and says how many. Task 3 test `several_deaths_name_the_last_and_count`.
5. **A serving process that exited because its client closed the ring** (`exited (0)` lines, and rings closed with `closing`) → not a death; nothing is added. Task 3 test `a_clean_exit_is_not_a_death`.

---

### Task 1: The abandoned-recording test on dozen

**Files:**
- Create: `crates/gpud-loopclient/tests/c/abandon.c`
- Create: `crates/gpud/scripts/test-abandon.sh`
- Modify: `xtask/src/gpud.rs` (the programs table: add `abandon-local` beside `bench-local`, same link settings, source `@tests/abandon.c`)

**Interfaces:**
- Produces: the program `$BERINGIA_GPUD_OUT/abandon-local LOADER ICD METALLIB VARIANT [ROUNDS]`; on success its last line is `abandon: VARIANT ROUNDS rounds ok` and it exits 0. The script `crates/gpud/scripts/test-abandon.sh` prints one line per variant, `abandon: VARIANT ok` or `abandon: VARIANT died of signal N in round R`, and exits 1 if any died.

- [ ] **Step 1: Write `abandon.c`**

Device, queue, library, pipeline, target texture and the pass with its draw are `bgr10.c`'s (its lines 93–110 make the pass and the draw; reuse its `CK` macro). `ROUNDS` defaults to 200. One round:

1. Make a command buffer and a render encoder on it, and record the draw 4 times. Then, by `VARIANT`:
   - `unended`: release the encoder's command buffer with `xm2v_command_buffer_release` without `xm2v_render_encoder_end` and without commit.
   - `uncommitted`: `xm2v_render_encoder_end`, then release without commit.
   - `freed`: as `unended`, and then release the target texture and the vertex buffer the draw used, and make new ones for the next step.
2. Make 8 command buffers one after another, each with the pass and one draw, each committed and waited for (`xm2v_command_buffer_wait_until_completed(cb, 0)`) and released. These take the spare pools back; the abandoned one is among them.
3. Print `abandon: round R` (line-buffered: `setvbuf(stdout, 0, _IOLBF, 0)` at the start).

- [ ] **Step 2: Write `test-abandon.sh`**

Prologue and prerequisites as `test-alloc-churn.sh` lines 13–26 (no strace). For each of `unended uncommitted freed`: run `"$out/abandon-local" "$loader" "$dzn/dzn_icd.json" "$metallib" $v ${ROUNDS:-200} > "$results/abandon-$v.log" 2>&1`; take the exit status; a status above 128 is a signal (`N = status - 128`), `R` is the last `abandon: round` line's number.

- [ ] **Step 3: Build and run it on the PC, against dozen as it is now**

Run (Ubuntu-24.04, user `solar`, in `/home/solar/wt/check` on this branch): `cargo xtask gpud && crates/gpud/scripts/test-abandon.sh`
Expected: at least one line `abandon: VARIANT died of signal 11 in round R`, and `dmesg | tail` shows `segfault … in libnvwgf2umx.so` for `abandon-local`. Write the three result lines into the commit message.

**If no variant dies in 200 rounds:** run once more with `ROUNDS=2000`. If still none dies, the sequence is not the cause as modelled: commit the test (it then guards a legal sequence), **skip Task 2**, add to the issue row "the abandoned-recording sequence does not fault in 2,000 rounds of each variant (`test-abandon.sh`, commit)", and go to Task 3.

- [ ] **Step 4: Commit**

```bash
git add crates/gpud-loopclient/tests/c/abandon.c crates/gpud/scripts/test-abandon.sh xtask/src/gpud.rs
git commit -m "test(gpud): a command buffer abandoned while recording, then its pool taken back"
```

### Task 2: dozen resets a recording command buffer safely

**Files:**
- Create: `patches/mesa-dzn/0004-dzn-close-a-recording-list-before-its-buffers-go.patch`
- Modify: `gpu/dxg/README.md` (one paragraph under the patches it lists: what 0004 is for, with Task 1's failing result and this task's passing one)

**Interfaces:**
- Consumes: `crates/gpud/scripts/test-abandon.sh` (Task 1), failing.
- Produces: `$BERINGIA_WORK/gpu/dzn/install/lib/libvulkan_dzn.so` with the patch; the script exits 0.

- [ ] **Step 1: Make the patch, first form**

In `dzn_cmd_buffer_reset`, move the block

```c
   if (cmdbuf->vk.state == MESA_VK_COMMAND_BUFFER_STATE_RECORDING &&
       cmdbuf->vk.level == VK_COMMAND_BUFFER_LEVEL_PRIMARY)
      ID3D12GraphicsCommandList1_Close(cmdbuf->cmdlist);
```

to the top of the function, before `memset(&cmdbuf->state, …)` and before `dzn_cmd_buffer_drop_internal_bufs(cmdbuf)`: the list is closed while everything it refers to of the command buffer's own is still alive. Write it as a patch over the tree with 0001–0003 applied, in the series' format (`git format-patch` style, subject `dzn: close a recording list before its buffers go`).

- [ ] **Step 2: Build and run**

Run: `gpu/dxg/scripts/build-dzn.sh && crates/gpud/scripts/test-abandon.sh`
Expected: three `ok` lines, exit 0. If so, go to Step 4.

- [ ] **Step 3: Only if Step 2 still shows a death — the second form**

Replace the patch (new file name `0004-dzn-a-recording-list-is-replaced-not-closed.patch`, same number): in `dzn_cmd_buffer_reset`, for a recording primary, do not call `Close`; release the list and make a new closed one the way `dzn_cmd_buffer_create` does (`ID3D12Device4_CreateCommandList1(device->dev, 0, type, D3D12_COMMAND_LIST_FLAG_NONE, &IID_ID3D12GraphicsCommandList1, (void **)&cmdbuf->cmdlist)`, with that function's `type`), still before the internal buffers are dropped. If the creation fails, set `cmdbuf->cmdlist = NULL` and `vk_command_buffer_set_error(&cmdbuf->vk, VK_ERROR_OUT_OF_HOST_MEMORY)`; `dzn_BeginCommandBuffer` must return that error instead of calling `Reset` on a null list (add the check there in the same patch).
Run Step 2's command again. Expected: three `ok` lines. If a variant still dies, stop: the fault is not in the reset's order or its `Close`; write the result into the issue row and leave dozen unpatched.

- [ ] **Step 4: Confirm the test catches the fault**

Run: `gpu/dxg/scripts/build-dzn.sh` with the patch file moved away, then the test (Expected: the death of Task 1 again), then put the patch back, rebuild, test (Expected: three `ok`). This is the patch's RED→GREEN on one day's driver.

- [ ] **Step 5: Regressions on dozen**

Run: `crates/gpud/scripts/test-alloc-churn.sh && crates/gpud/scripts/test-loopback.sh && gpu/dxg/scripts/test-m2v.sh`
Expected: `alloc-churn: as expected`; test-loopback's and test-m2v's own pass lines, with test-m2v's failure count no higher than the README's last recorded count for dozen (`gpu/dxg/README.md`).

- [ ] **Step 6: Commit**

```bash
git add patches/mesa-dzn/0004-*.patch gpu/dxg/README.md
git commit -m "fix(dzn): a recording command buffer is reset without faulting the D3D12 driver"
```

### Task 3: A failed start names a renderer's death

**Files:**
- Modify: `crates/cli/src/desktop/desktop.rs` (new `pub fn renderer_deaths`, `pub fn with_renderer_death`; used where a failed phase line becomes the start's error, after `phases_log` is read)
- Test: `crates/cli/src/desktop/desktop.rs` unit tests (the module's existing `#[cfg(test)]` block)

**Interfaces:**
- Produces:
  - `pub fn renderer_deaths(gpud_log: &str) -> Vec<String>` — one entry per line of the form `beringia-gpud: ring {id}: process {pid} died of signal {n}; the ring is dead` (written by `crates/gpud/src/supervisor.rs:712`), each entry `ring {id}: process {pid} died of signal {n}`. Lines with `exited (` are not deaths.
  - `pub fn with_renderer_death(error: &str, gpud_log: &Path) -> String` — `error` unchanged when the file cannot be read or holds no death; else `"{error}; before that a renderer died ({last}{more}; {path}): the application it drew for could not draw again"`, where `{more}` is empty for one death and `", {n} in all"` for more.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_death_is_read_from_gpuds_log() {
    let log = "x\nberingia-gpud: ring 7: process 6593 died of signal 11; the ring is dead\ny\n";
    assert_eq!(renderer_deaths(log), ["ring 7: process 6593 died of signal 11"]);
}
#[test]
fn a_clean_exit_is_not_a_death() {
    let log = "beringia-gpud: ring 2: process 9 exited (0); the ring is dead\nberingia-gpud: ring 2 closed\n";
    assert!(renderer_deaths(log).is_empty());
}
#[test]
fn several_deaths_name_the_last_and_count() {
    let d = std::env::temp_dir().join(format!("beringia-deaths-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let p = d.join("gpud-desktop.log");
    std::fs::write(&p, "beringia-gpud: ring 3: process 5 died of signal 6; the ring is dead\n\
        beringia-gpud: ring 7: process 8 died of signal 11; the ring is dead\n").unwrap();
    let e = with_renderer_death("login failed: XNU halted", &p);
    assert!(e.starts_with("login failed: XNU halted; before that a renderer died (ring 7: process 8 died of signal 11, 2 in all; "), "{e}");
}
#[test]
fn no_log_adds_nothing() {
    assert_eq!(with_renderer_death("login failed", Path::new("/nonexistent/gpud.log")), "login failed");
}
```

- [ ] **Step 2: Run them and see them fail**

Run: `cargo test -p beringia --bin beringia desktop::` — Expected: compile error, `renderer_deaths` not found.

- [ ] **Step 3: Implement the two functions and call `with_renderer_death(&error, &log_dir.join("gpud-desktop.log"))` on the error a failed phase produces** (the path the watcher's `failed` line takes to the start's JSON and text error; not on prep or preflight errors, which precede gpud).

- [ ] **Step 4: Run the tests**

Run: `cargo test -p beringia` — Expected: all pass, the four new ones among them.

- [ ] **Step 5: Commit**

```bash
git add crates/cli/src/desktop/desktop.rs
git commit -m "feat(start): a failed start names the renderer that died before it"
```

### Task 4: One boot session, docs, merge

**Files:**
- Modify: `docs/current-issues.md` (the row named under Spec), `docs/superpowers/plans/INDEX.md` (this plan's row), `r0/experiments.tsv` (one row, not in git)

- [ ] **Step 1: Checks** — the four commands of Global Constraints. Expected: clean, 0 findings.

- [ ] **Step 2: Boot check (one session, a new test distribution)**

Make a package from the branch (`rel2.sh`'s steps: `prep-self.sh`, `cargo xtask release`) and install it in a new distribution under `D:\wsl\` as session S did (`r0/scratchpad/sdd/2026-12-17-self-setup/e2e/s.sh`, its unpack and setup part). Then three times: `beringia disk reset --yes`, `beringia start --json`, and the walk `e2e/sa-auto.ps1 -DoneFile … -Transfer mac` (the path of the crash). After each: `grep -c 'died of signal' ~/beringia-work/desktop/<newest>/gpud-desktop.log`.
Expected, each of the three: the walk ends with the desktop phase; the count is 0; no crash report. Three clean walks do not prove a 1-in-5 fault gone (chance of three clean walks with it present: about half); Task 2's test is the proof, this is the check that the patched dozen draws the real screens. Remove the distribution afterwards (ask the user first: deletions are confirmed per item).

- [ ] **Step 3: The issue row**

If Task 2 was done: rewrite the row to what remains — the title becomes "An application whose renderer died cannot draw again", the cause of 2026-12-18's death and its fix move into one sentence with the commit and `test-abandon.sh`'s before/after lines; the open part is the missing reconnect. If Task 2 was skipped or stopped: keep the row, add Task 1's result.

- [ ] **Step 4: Commit, merge, push**

```bash
git add docs/current-issues.md docs/superpowers/plans/INDEX.md docs/superpowers/plans/2026-12-18-renderer-death.md
git commit -m "docs: the renderer's death of 2026-12-18, its cause and what is left"
```

Then fast-forward `main`, `git push origin main`, wait for the `ci` and `build` workflows to be green, delete `tmp/renderer-death`.
