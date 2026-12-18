<!-- SPDX-License-Identifier: GPL-2.0-only -->
# First-Run Install in the Control Panel — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A new user downloads `beringia-ui.exe`, opens it, pastes their DSMOS key, presses Install, and ends at a Start button; no terminal, no file paths, no hand-edited `.wslconfig`.

**Architecture:** The panel gains an install flow beside its pages. Pure logic (what the host is, what a key is, which stage comes next) lives in `crates/app/src/install.rs` and `model/install.rs` and is tested on Linux; the Windows side (`backend/install.rs`) runs the stages in one thread and reports each as an `Event::Install` line of the same shape as `beringia setup --json`'s. The same stage runner is reachable without the window (`beringia-ui.exe --install …`), which is how it is tested on a PC whose user is working.

**Tech Stack:** Rust (`crates/app`: egui 0.38, the `windows` crate 0.62, serde), `wsl.exe`, Windows' `curl.exe`; `beringia setup`/`beringia config` in the imported distribution.

**Spec:** the user's request of 2026-12-18 ("the user exp is too difficult, can u give a plan that improve UX") and the plan they approved in the same conversation; today's flow as written in `docs/release.md` "What a release carries", `docs/control-panel.md` "Not yet" (third bullet: r0 install plan B2) and the README's "Is this for me?". Timings: `r0/scratchpad/sdd/2026-12-17-e2e-new-user/result.txt` (setup 33 min on a first install), 1071 s on 2026-12-18 with the toolchain cached (not verified for a first install).

## What is known, and what is not

- Known: the panel already downloads Apple's update package and the KDK, resumable and checked (`crates/app/src/download.rs`, `manifest.rs`); writes the memory reservation after the user agrees (`wslconfig.rs`, `Action::ReserveMemory`); fetches a release's runtime package by WSL kernel (`selfupdate::runtime_asset`); streams `--json` lines (`backend/wsl.rs` `stream_lines`).
- Known (the user's PC, 2026-12-18): `wsl.exe --version` prints the kernel as `6.18.58.1-1` on a line whose label is localized (`内核版本:`); `uname -r` there is `6.18.58.1-microsoft-standard-WSL2`. The package's name carries the `uname -r` form.
- Known: GitHub has no release yet (`gh release list`: empty). The flow must take a package file from disk as well.
- Not verified: that `beringia config set paths.osk_file PATH` works in a distribution before its first `beringia setup` (Task 4, step 1 checks it); the disk a finished install takes (Task 7 measures it; the 100 GB the page asks for until then is an estimate).

## Not in this plan

- The bootstrap stage that builds a system image without one built on this machine (B1, B3), a signed MSI/MSIX, PCs without a discrete GPU (work order item 14), shortening `beringia setup` itself.
- A fingerprint of the key in the repository (user decision pending; the page checks the key's form only).

## Global Constraints

- Nothing of Apple's enters the repository, a release or a CI artifact. The DSMOS key is never written to a log, an `Event`, `prefs.json`, a command line or a test fixture; it reaches WSL on standard input only.
- Every string the page shows is in both `src/i18n/zh.rs` and `src/i18n/en.rs`; colors and sizes only from `src/theme.rs`. A new Chinese character means the font subsets are made again (`crates/app/README.md` "Fonts"; `tests/fonts.rs` fails until then).
- No new crate dependency. Windows-only code sits behind `#[cfg(windows)]`; everything a test asserts on compiles on Linux.
- `.wslconfig` changes only through `wslconfig::apply`, after the page showed the changed lines and the user pressed Install; the old file is kept beside it.
- The distribution's name is `backend::wsl::RUNTIME_DISTRO` (`Beringia`) unless `BERINGIA_WSL_DISTRO` names another.
- Commits: `type(scope): …`, files added by name, no Claude/Anthropic attribution lines. Before a push: `cargo fmt --all --check`, both clippy commands, `cargo test -p beringia-app`, `cargo xtask docs`, `scripts/check-spdx.sh`, `bash scripts/ci/shellcheck.sh`.

## Review Focus

1. The panel is closed, or the PC sleeps, in the middle of a stage: opening it again shows the install page with `Continue`, and the install goes on from the first stage not done (`prefs.json`'s `install_pending`; Task 5's `resumes_from_the_first_stage_not_done`, Task 3's skipping tests).
2. A Windows user name or install folder with spaces or non-ASCII characters (`C:\Users\张 三\…`): import, downloads and the `/mnt/…` paths given to setup still work (Task 1's `wsl_path` cases; Task 6's run in a folder named `Beringia 测试`; as executed, the run's folder was ASCII by the user's word (2026-12-18), so a real install into such a folder is not verified: the unit cases alone cover it).
3. A key pasted with a line end, spaces between groups, or 63 characters: the first two are accepted and stored as 64 characters, the third is refused with the count (Task 1's `key_*` tests).
4. The drive fills while downloading or setting up: the stage fails with the drive and the bytes missing, nothing is left half-written that a retry trusts (Task 3's `a_short_file_is_not_done`; Task 5's failed-stage test).
5. `wsl.exe` is absent, too old to know `--version`, or answers in another language: the page says what to run, and parsing does not depend on a label's words (Task 1's `kernel_of_*` tests with the Chinese and English outputs and an empty one).

---

### Task 1: What the host is, and what a key is (pure logic)

**Files:**
- Create: `crates/app/src/install.rs`
- Modify: `crates/app/src/lib.rs` (`pub mod install;`)
- Test: `crates/app/tests/install.rs`

**Interfaces:**
- Produces:
  - `pub fn kernel_of(wsl_version: &str) -> Option<String>` — from `wsl.exe --version`'s text, the `uname -r` form: the first line whose value (after the last `:` or `：`) matches `N.N.N.N-N` gives `N.N.N.N-microsoft-standard-WSL2`.
  - `pub fn reserved_gib(wslconfig: &str) -> u32` — the sum of the `memmap=SIZE$BASE` reservations on `kernelCommandLine` in GiB, 0 when none.
  - `pub struct Key(String)` with `pub fn parse(text: &str) -> Result<Key, KeyProblem>`, `pub fn expose(&self) -> &str`, and a `Debug` that prints `Key(…)`; `pub enum KeyProblem { Empty, Length(usize), Characters }`. Whitespace anywhere is dropped before the count; 64 printable ASCII characters pass (the rule of `crates/cli/src/install/setup.rs` `key.check`).
  - `pub fn package_kernel(file_name: &str) -> Option<String>` — the kernel in `beringia-runtime-<version>-wsl<kernel>.tar.zst`.
  - `pub const NEED_FREE: u64 = 100 << 30;` and `pub fn enough(free: u64) -> Result<(), u64>` (Err: the bytes missing).

- [ ] **Step 1: Write the failing tests** in `crates/app/tests/install.rs`:

```rust
use beringia_app::install::{kernel_of, package_kernel, reserved_gib, Key, KeyProblem};

const ZH: &str = "WSL 版本: 3.0.5.0\r\n内核版本: 6.18.58.1-1\r\nWSLg 版本: 1.0.79\r\n";
const EN: &str = "WSL version: 2.4.13.0\r\nKernel version: 6.6.87.2-1\r\nWSLg version: 1.0.65\r\n";

#[test]
fn kernel_of_the_chinese_and_english_answers() {
    assert_eq!(kernel_of(ZH).as_deref(), Some("6.18.58.1-microsoft-standard-WSL2"));
    assert_eq!(kernel_of(EN).as_deref(), Some("6.6.87.2-microsoft-standard-WSL2"));
}
#[test]
fn kernel_of_an_old_wsl_is_none() {
    assert_eq!(kernel_of(""), None);
    assert_eq!(kernel_of("Invalid command line option: --version\r\n"), None);
}
#[test]
fn reserved_gib_adds_the_memmaps() {
    let c = "[wsl2]\nmemory=16GB\nkernelCommandLine=memmap=3G$0x20000000 memmap=5G$0x200000000 nopti\n";
    assert_eq!(reserved_gib(c), 8);
    assert_eq!(reserved_gib("[wsl2]\nmemory=16GB\n"), 0);
    assert_eq!(reserved_gib("# kernelCommandLine=memmap=3G$0x20000000\n"), 0);
}
#[test]
fn key_with_spaces_and_a_line_end_is_its_64_characters() {
    let raw = format!("{} {}\r\n", "a".repeat(32), "B".repeat(32));
    assert_eq!(Key::parse(&raw).unwrap().expose().len(), 64);
}
#[test]
fn key_of_63_is_refused_with_its_count() {
    assert_eq!(Key::parse(&"a".repeat(63)).unwrap_err(), KeyProblem::Length(63));
    assert_eq!(Key::parse("  \n").unwrap_err(), KeyProblem::Empty);
    assert_eq!(Key::parse(&"é".repeat(64)).unwrap_err(), KeyProblem::Characters);
}
#[test]
fn key_is_not_in_its_debug_text() {
    let k = Key::parse(&"q".repeat(64)).unwrap();
    assert!(!format!("{k:?}").contains("qqqq"));
}
#[test]
fn package_kernel_reads_the_name() {
    let n = "beringia-runtime-0.1.0-wsl6.18.58.1-microsoft-standard-WSL2.tar.zst";
    assert_eq!(package_kernel(n).as_deref(), Some("6.18.58.1-microsoft-standard-WSL2"));
    assert_eq!(package_kernel("ubuntu.tar.gz"), None);
}
```

- [ ] **Step 2:** Run `cargo test -p beringia-app --test install`. Expected: does not compile (`install` not found).
- [ ] **Step 3:** Implement the items above in `crates/app/src/install.rs`.
- [ ] **Step 4:** Run the same command. Expected: 7 passed.
- [ ] **Step 5:** Commit `feat(app): what the host is and what a key is, for the first-run install`.

### Task 2: The install's state in the model

**Files:**
- Create: `crates/app/src/model/install.rs`
- Modify: `crates/app/src/model/mod.rs` (`Action`, `Model`, `apply`), `crates/app/src/backend/mod.rs` (`Event`)
- Test: `crates/app/tests/model.rs`

**Interfaces:**
- Consumes: `install::Key` (Task 1).
- Produces:
  - `Event::Host { wsl: bool, distro: bool, kernel: Option<String>, reserved_gib: u32, memory_gb: u32 }` (`kind: "host"`).
  - `Event::Install(model::install::Line)` (`kind: "install"`), `Line { stage: String, state: String, progress: f32, message: String }`; states `running`, `done`, `skipped`, `failed` as `beringia setup --json` writes them.
  - `pub const STAGES: [&str; 6] = ["runtime.fetch", "runtime.import", "memory", "key", "downloads", "setup"];` (as executed: the key before the downloads, so a key that cannot be stored is known before 20 GB are fetched)
  - `pub struct Install { pub lines: Vec<Line> }` with `pub fn current(&self) -> Option<&Line>`, `pub fn failed(&self) -> Option<&Line>`, `pub fn finished(&self) -> bool` (`setup` done), `pub fn overall(&self) -> f32` (stage weights 0.03, 0.02, 0.01, 0.34, 0.0, 0.60; a running stage counts by its `progress`).
  - `Model.host: Option<Host>`, `Model.install: Install`, `pub fn needs_install(&self) -> bool` — true when `host` says `distro: false`, or WSL answers and `cli_missing`. The model does not outlive the program: an install begun and not finished is `AppState.install_pending` (Task 5), kept in `prefs.json`.
  - `Action::Install { dir: String, key: Option<Key>, package: Option<String> }` (name `"install"`; `key` None on a retry after the key stage is done), `Action::Uninstall` (name `"uninstall"`).

- [ ] **Step 1: Write the failing tests** in `crates/app/tests/model.rs`: `needs_install_without_a_distribution` (a `host` event with `distro: false` → true; with `distro: true` and a `wsl` event `up: true` → false; `distro: true`, `cli_missing: true` → true); `overall_counts_done_stages_and_the_running_ones_share` (lines: fetch, import, memory done, downloads running 0.5 → `0.06 + 0.17`, within 0.001); `a_failed_line_is_the_install_s_failure` (`failed()` gives the stage and message; `finished()` false); `the_last_setup_line_done_finishes_it`. Events are given as JSON through `FakeBackend::from_json`, as the file's other tests do.
- [ ] **Step 2:** Run `cargo test -p beringia-app --test model`. Expected: the four new tests fail to compile.
- [ ] **Step 3:** Implement. A later line of a stage replaces the stage's earlier line; a `setup` line's `message` keeps setup's own step name (`xnu.build: …`) so the page can show it.
- [ ] **Step 4:** Run `cargo test -p beringia-app`. Expected: all pass (the existing tests included: `Action::name` and the scripts' action names stay exhaustive).
- [ ] **Step 5:** Commit `feat(app): the install's stages in the model`.

### Task 3: The stage runner (Windows), import to downloads

**Files:**
- Create: `crates/app/src/backend/install.rs`
- Modify: `crates/app/src/backend/mod.rs` (`pub mod install;`), `crates/app/src/backend/wsl.rs` (`act`: `Action::Install`/`Uninstall` spawn it; the start-up probe sends `Event::Host`), `crates/app/src/download.rs` (only if `a_short_file_is_not_done` shows a gap)
- Test: `crates/app/tests/install.rs`, `crates/app/tests/download.rs`

**Interfaces:**
- Consumes: Task 1's functions, Task 2's `Line`, `selfupdate::{latest_url, runtime_asset, sum_for, check}`, `download::{Fetch, State}`, `manifest::{macos_update, kdk}`, `wslconfig::apply`, `wsl::wsl_path`.
- Produces:
  - `pub struct Request { pub dir: PathBuf, pub distro: String, pub key: Option<Key>, pub package: Option<PathBuf> }`
  - `pub trait Host` — the things a stage does to the machine, so the order and the failures are tested on Linux: `fn kernel(&self) -> Option<String>; fn has_distro(&self, name: &str) -> bool; fn free(&self, dir: &Path) -> Result<u64, String>; fn fetch_runtime(&self, kernel: &str, to: &Path, progress: &mut dyn FnMut(f32)) -> Result<PathBuf, String>; fn import(&self, name: &str, dir: &Path, package: &Path) -> Result<(), String>; fn reserved_gib(&self) -> u32; fn reserve(&self, gib: u32) -> Result<(), String>; fn download(&self, dir: &Path, progress: &mut dyn FnMut(f32)) -> Result<(PathBuf, PathBuf), String>; fn store_key(&self, distro: &str, key: &Key) -> Result<(), String>; fn has_key(&self, distro: &str) -> bool; fn setup(&self, distro: &str, kdk: &Path, update: &Path, line: &mut dyn FnMut(Line)) -> Result<(), String>;`
  - `pub fn run(req: &Request, host: &dyn Host, emit: &mut dyn FnMut(Line)) -> bool` — the stages in `STAGES` order; a stage whose work is already there emits `skipped` (`runtime.fetch` and `runtime.import` when the distribution exists; `memory` when `reserved_gib() >= 8`; `key` when `has_key`); the first failure emits `failed` with the reason and returns false.
  - `pub struct Windows { … }` implementing `Host` (`#[cfg(windows)]`): `import` is `wsl.exe --import <name> <dir>\wsl <package>`; `fetch_runtime` asks `latest_url()`, takes `runtime_asset` for the kernel, fetches with curl.exe into `<dir>\downloads`, checks it against `SHA256SUMS`; no asset for the kernel is the error ``this release has no runtime for WSL's kernel <kernel>: update WSL (wsl --update) and open Beringia again``; `download` runs the two `Fetch`es one after the other in `<dir>\downloads`; `reserve` is `wslconfig::apply(8)`, then `wsl.exe --shutdown`, then `beringia config set memory.low_gib 3` and `memory.high_gib 5` in the distribution.
  - Messages fixed here: free space — `drive D: has 61 GB free; Beringia needs 100 GB` (the figures real); a package for another kernel — `this package is for WSL's kernel <a>; this PC runs <b>`; no WSL — `WSL is not installed: run "wsl --install" in an administrator terminal, restart Windows, then open Beringia again`.

- [ ] **Step 1: Write the failing tests** in `crates/app/tests/install.rs` with a `struct Scripted` implementing `Host` that records each call's name in a `RefCell<Vec<String>>` and fails where told: `the_stages_run_in_order_on_an_empty_machine` (calls: fetch_runtime, import, reserve, download, store_key, setup; the last line is `setup` `done`; `run` true); `a_machine_with_the_distribution_and_the_reservation_skips_three_stages` (no fetch_runtime, import or reserve call; three `skipped` lines); `a_drive_without_room_fails_before_anything_is_fetched` (free 61 GiB → first line `runtime.fetch` `failed`, message contains `61 GB` and `100 GB`, no other call); `a_package_for_another_kernel_is_refused` (`package` named for `6.6.87.2-…` on a host of `6.18.58.1-…` → `failed`, no import call); `a_failed_download_stops_before_the_key_is_stored`; `a_retry_without_a_key_goes_on_when_the_key_is_there` (`key: None`, `has_key` true → `key` `skipped`, setup called) and `…_fails_when_it_is_not` (message `the key is missing: paste it again`).
- [ ] **Step 2:** In `crates/app/tests/download.rs` add `a_short_file_is_not_done`: a `Fetch` over a file half the item's size with no process polls `Paused { done, total }`, never `Done`.
- [ ] **Step 3:** Run `cargo test -p beringia-app --test install --test download`. Expected: the new tests fail (`backend::install` not found; the download test may pass — then it pins existing behavior, keep it).
- [ ] **Step 4:** Implement `run` and the `Windows` host. In `wsl.rs`: at start and every 60 s (with the doctor) send `Event::Host` from `wsl.exe --version`, `wsl.exe -l -q` (`lists_runtime_distro`, generalized to the panel's distribution name), `.wslconfig` and `host_memory_gb()`; `Action::Install` spawns a thread that calls `run` with the `Windows` host and sends each line as `Event::Install`; when `run` returns true the thread sends a fresh `Event::Host` so the pages take over.
- [ ] **Step 5:** Run `cargo test -p beringia-app`. Expected: all pass. Run the windows-gnu clippy command. Expected: no warnings.
- [ ] **Step 6:** Commit `feat(app): the install's stages run from the panel: runtime, memory, downloads`.

### Task 4: The key and the setup stage

**Files:**
- Modify: `crates/app/src/backend/install.rs` (`Windows::{store_key, has_key, setup}`), `crates/app/src/backend/wsl.rs` (`parse_setup_line`)
- Test: `crates/app/tests/wsl.rs`, `crates/app/tests/fixtures/fake-beringia.sh`

**Interfaces:**
- Consumes: Task 3's `Host` trait.
- Produces: `pub fn parse_setup_line(line: &str) -> Option<Line>` in `wsl.rs` — one line of `beringia setup --json` (`{"step","state","progress","message"}`) as the install's `setup` stage: `state` `running` unless the step is the last of the account's steps and `done` (then `done`) or any step `failed` (then `failed`); `progress` = (steps done + this step's progress) / 10; `message` = `<step>: <message>`. The step order is setup's (`crates/cli/src/install/setup.rs` `COMMON`, then `image.prepare` or `image.warm` as the tenth), repeated here as `pub const SETUP_STEPS: [&str; 9]` since the panel does not link the CLI; `crates/app/tests/wsl.rs` `the_setup_steps_are_setup_s` reads that source file and fails when the two lists differ.
- `store_key`: `wsl.exe -d <distro> -- sh -c 'umask 077; mkdir -p "$HOME/beringia-work/secrets" && cat > "$HOME/beringia-work/secrets/dsmos-osk.txt"'` with the key on standard input, then `beringia config set paths.osk_file <that path>` (the path asked from the distribution with `sh -c 'echo "$HOME"'`). `has_key`: `beringia config show --json` names a file that `test -s` finds.
- `setup`: `beringia setup --json --kdk-file <wsl path> --update-file <wsl path>`, each line through `parse_setup_line`; a line that is not JSON is kept as the last message's tail; exit ≠ 0 without a `failed` line is a failure with stderr's last line.

- [ ] **Step 1: Check the unverified fact.** In a scratch distribution imported from the current package (`D:\wsl\Beringia-release\`; ask the user before importing — they mean to do their own install), run `beringia config set paths.osk_file /home/beringia/x && beringia config show --json`. Expected: exit 0 and the path in the output. If `config set` refuses before setup, give `beringia setup` the path as `BERINGIA_OSK_FILE` through `env` instead (setup's `key.check` then records it, `record_key`) and note the ruling.
- [ ] **Step 2: Write the failing tests** in `crates/app/tests/wsl.rs`: `a_setup_line_is_a_tenth_of_the_setup_stage` (`{"step":"xnu.build","state":"running","progress":0.5,…}` as the 5th step → `progress` 0.45, `message` starts `xnu.build: `); `the_last_step_done_is_the_stage_done` (`image.prepare` `done` → `done`, 1.0); `a_failed_step_is_the_stage_failed_with_its_reason`; `a_line_that_is_not_json_is_none`.
- [ ] **Step 3:** Run `cargo test -p beringia-app --test wsl`. Expected: the four fail to compile.
- [ ] **Step 4:** Implement. Extend `tests/fixtures/fake-beringia.sh` with a `setup` case that prints three such lines, and add `setup_lines_stream_through_the_fixture` using `WslCommand { distro: None, cli: <fixture> }` as the file's other streaming tests do.
- [ ] **Step 5:** Run `cargo test -p beringia-app`. Expected: all pass.
- [ ] **Step 6:** Commit `feat(app): the install stores the key and runs beringia setup`.

### Task 5: The first-run page

**Files:**
- Create: `crates/app/src/ui/install.rs`, `crates/app/tests/scripts/first_run.json`, `crates/app/tests/scripts/first_run_failed.json`
- Modify: `crates/app/src/app.rs` (the page takes the window while `model.needs_install()` or an install runs; `AppState.install_form`), `crates/app/src/ui/mod.rs`, `crates/app/src/i18n/{mod,zh,en}.rs`, `crates/app/src/ui/storage.rs` (`pick_folder` made `pub(crate)`; `pick_file` beside it), `crates/app/src/ui/updates.rs` (an Uninstall row with a confirmation), `crates/app/src/prefs_file.rs` (`install_dir`), `crates/app/assets/fonts/NotoSansSC-*.ttf` (subsets, if a character is new)
- Test: `crates/app/tests/screens.rs`, `crates/app/tests/shots.rs`, `crates/app/tests/fonts.rs` (existing)

**Interfaces:**
- Consumes: `Model::{host, install, needs_install}`, `Action::{Install, Uninstall}`, `install::{Key, KeyProblem, enough, NEED_FREE}`.
- Produces: `pub fn show(ui: &mut Ui, app: &mut App, p: &Palette)` in `ui/install.rs`; `pub struct InstallForm { pub dir: String, pub key: String, pub package: Option<String>, pub agreed: bool }` in `AppState`; `AppState.install_pending: bool`, set when Install is pressed, cleared when the install finishes or the distribution is removed, kept in `prefs.json` with `install_dir`. The page has the window while `model.needs_install() || state.install_pending`.

The page, top to bottom (English copy; the Chinese beside it in `zh.rs`):

1. Title `Install Beringia`; under it `About 20 GB to download and 30 minutes to build. You can keep using the PC.` (as measured: 20 minutes; 100 GB stands, the folder held 94.7 GB)
2. **Where** — the folder (default `%LOCALAPPDATA%\Beringia`, or the drive with the most free space when C: has under 100 GB), `Choose…`, and the line `D: has 281 GB free · Beringia needs about 100 GB` (red, with the bytes missing, when it does not fit).
3. **Your key** — a password-style field with a show/hide eye, the line `64 characters from your own Intel Mac's SMC (OSK0 then OSK1). Beringia cannot ship it.` and a link `How to read it` to `docs/setup/macos-assets.md#the-dsmos-key-beringia_osk_file`. Under the field, as typed: `64 of 64` or the `KeyProblem` in words.
4. **Memory** (only when `host.reserved_gib < 8`) — `Beringia reserves 8 GB of memory for macOS. This changes two lines of your .wslconfig and restarts WSL: other Linux distributions that are running will stop.`, the two changed lines (`wslconfig::changed_lines`), and a checkbox `Change it and restart WSL`.
5. **Install** (enabled when the folder fits, the key parses, and the checkbox is set where it shows); a link `Use a runtime package from a file…` beside it.
6. While running: six rows, one per stage (`Get Beringia's runtime`, `Add it to WSL`, `Reserve memory`, `Store your key`, `Download macOS 26.5.1 from Apple`, `Build macOS for this PC`), each with a tick, a spinner or a cross; the running one shows its message and figures (`7.4 of 19.5 GB`, `xnu.build: …`); one bar for `install.overall()`; `Pause` while downloading.
7. Failed: the stage's row turns red with its message, `Try again` (sends `Action::Install` with `key: None` when the key stage is done) and `Copy details`.
8. Finished: `macOS is ready.` and `Start`, which sends `Action::Start` and shows the overview; a line `The first start opens macOS's own setup: choose a language and make your account.`
9. When `host.wsl` is false: only the no-WSL message of Task 3 (as executed: no `Check again` button; the backend asks the host again every 60 s).

- [ ] **Step 1: Write the failing tests** in `crates/app/tests/screens.rs`, each light and dark as the file's others: `first_run_shows_the_form_not_the_pages` (script `first_run.json`: a `host` event with `distro: false`, `reserved_gib: 8`; the screen has `Install Beringia`, `Your key`, `Install`; it has no `Overview` navigation item); `install_is_disabled_until_the_key_has_64_characters` (type 63 → the `Install` button is disabled and `63 of 64` shows; type one more → enabled; click → `acted()` ends with an `Action::Install` whose `Debug` text does not contain the key); `the_memory_section_shows_only_without_a_reservation`; `a_failed_stage_shows_its_reason_and_try_again` (script `first_run_failed.json`: install lines ending `downloads` `failed` `drive D: has 3 GB free; …`; click `Try again` → `Action::Install` with `key: None`); `resumes_from_the_first_stage_not_done` (an app made anew with `state.install_pending = true` and `install_dir` set, over a script whose `host` says `distro: true` → the page is the install page, its button reads `Continue`, the key field is absent when no key is asked again, and a click sends `Action::Install` with that folder and `key: None`); `the_finished_install_offers_start`.
- [ ] **Step 2:** Run `cargo test -p beringia-app --test screens`. Expected: the six fail (no such labels).
- [ ] **Step 3:** Implement the page with `ui/form.rs`'s sections and rows and `ui/kit.rs`'s measures; the strings in both languages; `prefs.json` keeps `install_dir` and `install_pending` and never the key (`tests/prefs.rs`: `the_install_s_folder_and_pending_flag_round_trip`, written and seen to fail with the others in Step 1).
- [ ] **Step 4:** Run `cargo test -p beringia-app`. Expected: all pass, `tests/fonts.rs` included (make the subsets again if `every_weight_has_the_windows_own_characters` names a character).
- [ ] **Step 5:** Add the page to `tests/shots.rs` (form, running, failed; light and dark) and look at the pictures on Windows (`cargo xtask windows` builds; the shots run on the user's PC through WSL's check tree as the earlier GUI tasks did).
- [ ] **Step 6:** Commit `feat(app): the first-run page: one key, one button`.

### Task 6: The same install without the window

**Files:**
- Modify: `crates/app/src/main.rs` (arguments before the window is made)
- Create: `tests/acceptance/first-run-install.ps1`
- Modify: `tests/README.md`

**Interfaces:**
- Consumes: `backend::install::{run, Request, Windows}`.
- Produces: `beringia-ui.exe --install --dir <folder> --key-file <file> [--package <file>] [--distro <name>]` — runs `run`, writes each `Line` as one JSON line to standard output, exits 0 when it returned true, 1 otherwise, 2 for bad arguments; `--uninstall [--distro <name>]` unregisters after checking nothing runs. No window, no tray.

- [ ] **Step 1: Write the test script** `tests/acceptance/first-run-install.ps1`: parameters `-Exe`, `-Package`, `-KeyFile`, `-Dir` (default a folder named `Beringia 测试` under `-Root`; as executed: `<Root>\<Distro>`, ASCII), `-Distro BeringiaFirstRun`; it refuses when the distribution exists; runs `--install`, keeps the lines with a time stamp each in `<Dir>\install-lines.jsonl`; then checks: exit 0; every stage has a `done` or `skipped` line; `wsl -d <Distro> -- beringia doctor --json` has no failed check; the key file in the distribution is 64 bytes, mode 600, and its text appears in no line of the log; prints one line per check and the minutes each stage took; exits 1 on any failed check.
- [ ] **Step 2:** Run it against a build without the flag (`-Exe` the current `D:\wsl\Beringia-release\beringia-ui.exe`). Expected: FAIL at the first check (the window opens instead of an exit code — give the process 20 s, then end it and report `no --install`).
- [ ] **Step 3:** Implement the arguments in `main.rs`.
- [ ] **Step 4:** Build the package and the program from the branch on the user's PC (`cargo xtask release` in the check tree, as `r0/scratchpad/sdd/2026-12-18-smoke-install/rel.sh` does) and run the script with `-Root D:\wsl`. Expected: every check passes; record the per-stage minutes and the folder's size. One macOS at a time: nothing else booted meanwhile.
- [ ] **Step 5:** Boot it once without the user's pointer: `tests/acceptance/setup-walk.sh` in that distribution, as the renderer-death plan did. Expected: exit 0, an account made, Finder's menu bar read.
- [ ] **Step 6:** Remove the test distribution (`--uninstall --distro BeringiaFirstRun`; confirm with the user before deleting its folder) and commit `test(acceptance): a first-run install without the window`.

### Task 7: The documents

**Files:**
- Modify: `README.md` ("Is this for me?": the one-click sentence; a new first section under "Quick start": *Install from a release* — download `beringia-ui.exe`, open it, paste the key, Install; the source build becomes *Build from source*), `docs/zh-CN/README.md` (the same, in Chinese), `docs/release.md` ("What a release carries" item 1: the panel imports the package itself; `--install` for unattended installs), `docs/control-panel.md` (a section "First run" describing the page's nine parts and what each stage does; the third "Not yet" bullet removed; what remains of B1/B3 stays), `docs/setup/wsl2.md` (the reservation is written by the panel; the manual way kept for source builds), `docs/setup/macos-assets.md` (the key pasted in the panel; where it is stored; that the panel downloads the two Apple files), `docs/usage.md` (uninstall and reinstall), `docs/config.md` (only if a key or default changed), `crates/app/README.md` (the install flow's files), `tests/README.md` (Task 6's script), `docs/superpowers/plans/INDEX.md` (this plan's row → done, with the result), `docs/current-issues.md` (a row for anything Task 6 found and left; none otherwise).
- Outside git: `r0/experiments.tsv` (Task 6's run), `r0/lessons.md` (what the walk taught), `r0/scratchpad/sdd/2026-12-18-smoke-install/Install-Beringia.ps1` noted as replaced.

- [ ] **Step 1:** Replace `install::NEED_FREE` and the page's `100 GB` with what Task 6 measured, rounded up to 10 GB, and the page's `30 minutes` with the measured time rounded up to 5; run `cargo test -p beringia-app` (the tests name the constant, not the figure). Expected: pass.
- [ ] **Step 2:** Write each document above from what the code now does; every status sentence cites the run, commit or file it rests on, or says 未核实.
- [ ] **Step 3:** Run `cargo xtask docs`, `scripts/check-spdx.sh`. Expected: both clean.
- [ ] **Step 4:** Commit `docs: installing from the control panel`.

### Task 8: The user's own walk

- [ ] **Step 1:** Hand the user `beringia-ui.exe` built from the branch and nothing else (set `BERINGIA_RELEASES_URL` aside: until v0.1.0 is published they use `Use a runtime package from a file…` with the package beside it). They install, start, and walk macOS's setup themselves.
- [ ] **Step 2:** Record what they report, word for word, in the ledger; each finding is either fixed with a failing test first or becomes a row in `docs/current-issues.md`.
- [ ] **Step 3:** Merge to `main` (fast-forward), push, and watch `ci` and `build` to green.
