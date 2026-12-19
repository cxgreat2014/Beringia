<!-- SPDX-License-Identifier: GPL-2.0-only -->
# A carried window that does not shake or flash while dragged: one clock for the list and the picture

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** In the borderless and windows modes, a macOS window outside the desktop window keeps its picture whole
inside its Windows window while it is dragged; and the desktop window's Mac title bar is checked by use.

**Architecture:** Today the presenter cuts every frame of display 2 where the agent's *latest* window list says a
window is; the list and the frame come by two roads with no common time, so either can be ahead. This plan stamps
both with the machine's time-stamp counter (the agent when it reads the windows, beringia-gpud when the frame's mark
arrives), carries the frame's stamp to the presenter, and has the presenter cut each frame with the list that was
true when that frame was composed. Task 1 measures first, with the stamps only logged; the fix (Tasks 2 to 4) is
built only if the measurement says pairing closes the gap.

**Tech Stack:** Rust (crates `displays`, `displays-agent`, `gpud`, `relay`, `wire`, `windows`), C headers
`native/include/beringia/{link2,vail2}.h`, no change to the Metal plugin or to `xnu_m2v.h`.

> 2026-12-19, in execution: this line did not hold. The measurement of Task 1 found the stale frame in the Metal
> plugin, which was fixed there, and the gate's second outcome moved the frame's stamp into the plugin
> (`xm2v_texture_display2_frame` has a fourth argument). The result is in
> `docs/research/2026-12-18-drag-shake.md`.

**Spec:** `docs/research/2026-12-18-drag-shake.md` (what was measured, what was tried and not kept) and the open row
in `docs/current-issues.md` ("A window outside the desktop window shakes and flashes while it is dragged").

## Global Constraints

- Three fixes without a known cause were already tried (`take-b3`, `-b5`, `-b7`). No presenter change before Task 1's
  gate has an answer written into the research note.
- Boots are on the PC's test install `BeringiaFirstRun` through the `computer` MCP, one macOS at a time; one boot
  answers as many of the plan's questions as it can. The tests never use the user's keyboard, pointer or focus.
- macOS programs are built in the check tree `/home/solar/wt/check` (`cargo xtask macos`); never touch
  `/home/solar/wt/gpu-main`.
- `BGR_LINK2_VERSION` and `VAIL2_VERSION` move together (4 to 5); gpud, the relay and beringia-windows of one build
  only. The bindings in `crates/wire/src/generated.rs` are regenerated where libclang is (the check tree), not on
  the VM.
- Commits: `type(scope): …`, author Weiyi Feng, no co-author lines, `git add` by file name, work on `tmp/drag-clock`,
  fast-forward into main after the checks (fmt, SPDX, shellcheck, clippy for both targets, tests, `cargo xtask docs`).
- Evidence stays on the PC under `r0/scratchpad/sdd/2026-12-18-drag-clock/`; a line in `r0/experiments.tsv` per
  experiment; `docs/current-issues.md` keeps the row until Task 5's numbers are in.

## Review Focus

- A frame older than every kept list, or newer than the newest list by more than the wait: the piece must show the
  last whole picture, never a cut one, and never stop for longer than 100 ms (Task 3's tests).
- Stamps of 0 (an older agent, a frame that is not display 2's): the presenter behaves exactly as today (Task 3).
- The stamp counter running at another rate than the agent says, or stepping back after a WSL sleep: the pairing
  turns itself off and says so once in the log (Task 3).
- A window that is resized while it moves, and two windows moving at once: each is paired by the same list
  (Task 5's take).
- Display 1's menus (`windows1`, the desktop surface): not paired by this plan; they must not get worse (Task 5).

---

### Task 1: The stamps, logged only: is pairing enough? (the gate)

**Files:**
- Modify: `crates/displays/src/proto.rs` (the `windows` block's time; the `clock` line)
- Modify: `crates/displays-agent/src/{logic.rs,mac.rs,server.rs}` (read the counter at each list)
- Modify: `native/include/beringia/link2.h`, `native/include/beringia/vail2.h`, `crates/wire/src/generated.rs`
- Modify: `crates/gpud/src/supervisor.rs`, `crates/gpud/src/display/link2.rs`
- Modify: `crates/relay/src/section.rs`
- Modify: `crates/windows/src/vail.rs`, `crates/windows/src/app.rs` (log only)
- Create: `r0/scratchpad/sdd/2026-12-18-drag-clock/{drag.sh,pair.py}` (on the PC, not in git)

**Interfaces (produced, used by Tasks 2 to 4):**
- `proto`: `Msg::Windows { seq: u64, time: u64, list: Vec<Win> }`; the line is `windows SEQ N TIME`; a line without
  the fourth word reads as `time: 0`. `Msg::Clock { hz: u64 }`, line `clock HZ`, sent once after `display`.
- agent: `Platform::ticks(&self) -> u64` (`_rdtsc` on macOS) and `Platform::tick_hz(&self) -> u64` (sysctl
  `machdep.tsc.frequency`); the stamp is taken immediately before `CGWindowListCopyWindowInfo`.
- gpud: `Supervisor::display2_frame` reads `_rdtsc()` when the mark arrives and passes it as
  `Link2::publish_display2(pixels, width, height, stride, time: u64)`, which puts it in
  `capture_frame_meta::display_time`.
- wire: `struct bgr_link2_surface` gets `uint64_t time;` after `epoch` (96 bytes), `struct vail2_surface` uses
  `reserved[0]` as `uint64_t time;` (still 128 bytes); both versions 5; the relay copies it under the seqlock.
- windows: `vail::Snapshot::time: u64`.

- [ ] **Step 1: Failing tests.** `proto`: `a_windows_block_carries_the_time_it_was_read_at` (`windows 7 1 123` round
  trip, `time == 123`), `a_windows_block_without_a_time_reads_as_zero`, `the_clock_line_round_trips`. gpud
  (`crates/gpud/tests/link2.rs`): `display_2s_frame_carries_its_time` (publish with `time = 99`, the surface record
  reads 99). relay (`section.rs` tests): `a_surface_s_time_reaches_the_section`. windows (`vail.rs` tests):
  `a_snapshot_has_the_frame_s_time`. Run each; expected: fail to compile or fail on the new field.
- [ ] **Step 2: Implement** the interfaces above; regenerate the bindings in the check tree (`cargo xtask bindings`).
  Run the six tests: PASS. Run the workspace's tests: only the three libclang tests fail on the VM.
- [ ] **Step 3: The log.** beringia-windows with `BERINGIA_PAIR_LOG=<file>` writes one line per display-2 frame
  (`f FRAME TIME`) and per list (`l SEQ TIME` and each window's `wid x y w h`). No other behaviour changes.
- [ ] **Step 4: The drag without the user's pointer.** `drag.sh` sends the agent's own `pointer X Y BUTTONS` lines
  through `beringia-displays-agent --ctl` at 120 a second: press on Calculator's title bar on display 2, 300 points
  right and back twice at 600 points a second, release. If a second `--ctl` client's `pointer` is not acted on
  (未核实), the script falls back to the `move` of `run2.sh s15` and the note says so.
- [ ] **Step 5: One boot, borderless.** Take `take-c1`: `cap.ps1` pictures every 70 ms plus the pair log. In the
  guest, once: counter rate against `mach_absolute_time` over 1 s (must agree within 0.1 %).
- [ ] **Step 6: `pair.py`.** For every captured picture of the 288x510 Calculator, find the place the window really
  has in the frame (the measure of `measure.py`), and the list whose place matches; print the histogram of
  (frame's time − that list's time) in ms, and the count of frames whose place no list within 100 ms has.
- [ ] **Step 7: The gate, written into `docs/research/2026-12-18-drag-shake.md`.**
  - *Pairing works*: 90 % of the frames match a list within one band of at most 12 ms width (the delay `D`, its
    middle; the band is the jitter). Go on with Task 2 using that `D`.
  - *Band wider than 12 ms*: the stamp at gpud is too late or too loose. Move the frame's stamp into the Metal
    plugin (`noteDisplay2Frame`, a fourth argument of `xm2v_texture_display2_frame`) and repeat Steps 5 to 7 once.
  - *Frames at places no list has, more than 5 %*: pairing cannot close it. Stop; the note gets the numbers and the
    plan ends with the two alternatives in "If the gate fails" below for the user to choose.
- [ ] **Step 8: Commit** `feat(displays,gpud,relay,windows): one time on the window list and on display 2's frame`.

### Task 2: The list that was true for a frame

**Files:**
- Create: `crates/windows/src/pairing.rs` (platform-independent; `pub mod pairing;` in `lib.rs`)

**Interfaces:**
- Consumes: `Win` (`crates/windows/src/borderless.rs`), stamps in counter ticks.
- Produces:
  `pub struct Pairing { … }`, `Pairing::new(delay: Duration, wait: Duration) -> Pairing` (`delay` = Task 1's `D`,
  `wait` = 100 ms), `fn clock(&mut self, hz: u64)`, `fn list(&mut self, time: u64, wins: Vec<Win>)` (keeps 1 s of
  lists), `fn frame(&mut self, time: u64) -> Choice`, `pub enum Choice { Use(&[Win]), Hold, Latest }`:
  `Use`: the newest list read at or before `time − delay`, when a newer one exists or the windows have not moved for
  `wait`; `Hold`: the lists have not reached `time − delay` yet (keep the frame, show nothing new);
  `Latest`: no clock, a stamp of 0, a counter that ran back, or held for longer than `wait` (today's behaviour).

- [ ] **Step 1: Failing tests** in `pairing.rs`: `a_frame_takes_the_list_read_before_it_was_composed`,
  `a_frame_ahead_of_the_lists_is_held`, `a_held_frame_is_shown_after_the_wait_with_the_latest_list`,
  `without_a_clock_or_a_stamp_the_latest_list_is_used`, `a_counter_that_runs_back_turns_pairing_off`,
  `still_windows_never_hold_a_frame`. Run: FAIL (no module).
- [ ] **Step 2: Implement `Pairing`.** Run: PASS.
- [ ] **Step 3: Commit** `feat(windows): the list a frame is cut with is the one read when it was composed`.

### Task 3: The presenter cuts and places by the paired list

**Files:**
- Modify: `crates/windows/src/app.rs` (display 2's frame at `app.rs:847`, `pieces(...)` at `app.rs:564`; the lists
  from `Link`), `crates/windows/src/pieces.rs` (`Pieces::show` takes the paired list's pieces; a held frame is kept
  in its slot and acknowledged when shown or replaced)
- Test: `crates/windows/tests/surfaces.rs`

**Interfaces:** Consumes `Pairing` (Task 2), `Snapshot::time`, `Msg::Windows::time`, `Msg::Clock`.

- [ ] **Step 1: Failing test** `a_moving_window_s_piece_is_cut_where_its_frame_has_it`: a stand-in agent and section
  with a window drawn at x = 100, 140, 180 in frames stamped 10, 20, 30 ms and lists stamped 2 ms before each, the
  lists delivered one frame late; every presented piece's first column is the window's first column. Second test
  `a_frame_without_its_list_is_not_shown_cut`: the list for the third frame never comes; the piece shows frame 2's
  picture until `wait`, then frame 3 with the latest list. Run: FAIL (pieces cut by the latest list).
- [ ] **Step 2: Implement.** `src` and `dst` of every piece of one frame come from the same paired list (the Windows
  window moves and the picture changes in the same present). Hit-testing and input keep using the latest list.
  The 5 s log line gains `paired N held N late N`.
- [ ] **Step 3:** both tests PASS; `crates/windows` tests and windows-target clippy clean.
- [ ] **Step 4: Commit** `fix(windows): a dragged window's picture stays whole: each frame is cut with its own list`.

### Task 4: The desktop window's title bar, by use

**Files:**
- Modify: `crates/windows/examples/poke.rs` (`bar close|minimize|zoom|drag DX DY|top DY`: posts the non-client
  messages the hit test would get at that part of the bar, no real pointer)
- Test: `crates/windows/src/chrome.rs` (the points `poke` uses come from `chrome::hit`'s own geometry)

- [ ] **Step 1: Failing test** `the_parts_poke_aims_at_hit_what_they_are_named` (a point for each of close,
  minimize, zoom, bar, top edge at 96, 144 and 192 dpi returns that `Hit`). Run: FAIL (no `chrome::point_of`).
- [ ] **Step 2: Implement** `chrome::point_of(part: Hit, width: i32, dpi: u32) -> (i32, i32)` and the `poke bar`
  commands. Run: PASS.
- [ ] **Step 3: Commit** `test(windows): poke reaches the desktop window's title bar`.

### Task 5: One boot for all of it

- [ ] **Step 1:** Build the three programs and the agent from the branch; install them on `BeringiaFirstRun`
  (`i2.sh`, `i3.sh`), originals kept beside as `.pre-clock`.
- [ ] **Step 2: Borderless boot.** `drag.sh` twice (600 and 1500 points a second) with `cap.ps1` at 70 ms, and a
  screen recording of the piece's own window at 60 a second (`take-c2`). A second window moved at the same time; one
  resized by its corner. Expected, from `measure.py`: at most 1 moved picture in 50 with the Calculator more than
  2 px off in its window (today 25 to 39 of about 50), none cut by more than 4 px; `held` under 5 % of the frames;
  the rate on testufo within 2 frames a second of `take-ufo2` (44 to 48).
- [ ] **Step 3: Same boot, title bar.** `poke bar zoom` (window fills the work area, picture letterboxed, bar on
  top), again (restored to the size before), `poke bar drag 200 100` (moved by that), `poke bar top -80` (80 px
  taller), `poke bar minimize` then restore, `poke bar close` (macOS shut down in order, the window gone:
  the check of GitHub issue #1 as well). A capture after each.
- [ ] **Step 4: Windows mode boot** (the mode differs, so a second start): one drag take, and display 1's menus
  opened and closed: not worse than `take-w1`.
- [ ] **Step 5: Records.** The numbers into `docs/research/2026-12-18-drag-shake.md`; the row out of
  `docs/current-issues.md` only if Step 2's numbers hold, otherwise rewritten with what is left;
  `docs/usage/display.md` if anything a user sees changed; `r0/experiments.tsv`; this plan's row in `INDEX.md`.
- [ ] **Step 6:** The pre-push checks, fast-forward into main, CI watched, `tmp/drag-clock` deleted in both clones.
- [ ] **Step 7:** Ask the user to drag a window by hand once (the one thing a script cannot stand in for), and
  whether a fresh install package should be built from the new main.

## If the gate fails (Task 1, third outcome)

Not built by this plan; the user chooses:

- **A. One surface per window** (the capture road that already carries `window_x`/`window_y` with every frame,
  `capture_frame_meta`): the picture can never be cut, only late. Costs a capture stream per window and Screen
  Recording permission in the guest.
- **B. Do not chase the drag**: while a window moves, its Windows window grows to a margin around the window and
  shows the frame as it is (wallpaper keyed out), and snaps back when it rests. No cut edge; a soft border while
  moving.

## Not in this plan

Mixed-DPI monitors for the title bar (no second monitor on the test PC: 未核实 stays in the README); display 1's
menus pairing; issue rows other than the drag shake.
