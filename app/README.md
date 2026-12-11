# app/: the `beringia` command, in Rust

One program for everything a user does with macOS on WSL2: build the system image from Apple's own update files,
start and stop macOS, manage it. The Windows launcher is built from the same code. It is being written in this
order ([the plan](../docs/superpowers/plans/2026-12-12-image-builder.md)); what is not here yet is still done by
the scripts under `scripts/` and `tools/`.

| Crate | What it is |
|---|---|
| `beringia-formats` | Readers for the formats of Apple's software updates. No Beringia in it, and it never writes. |
| `beringia-image` | The system image: what Apple's manifest says it holds, what a tree holds, the difference. |
| `beringia` | The command. `beringia --version` prints `beringia <version> (<commit>)`; a usage error exits with 2. |

## Build and test

```
app/build.sh                      # $BERINGIA_BUILD/app/release/beringia
cd app && cargo test              # the tests; cargo's own target/ here is ignored by git
cargo fmt --check && cargo clippy --all-targets -- -D warnings      # what CI holds the code to
```

Test data is made by the tests: no file of Apple's, and no piece of one, is in this tree.

## Dependencies

| Crate | Version | License | For |
|---|---|---|---|
| `clap` | 4.6 | MIT OR Apache-2.0 | The command line |
