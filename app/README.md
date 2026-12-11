# app/: the `beringia` command, in Rust

One program for everything a user does with macOS on WSL2: build the system image from Apple's own update files,
start and stop macOS, manage it. The Windows launcher is built from the same code. It is being written in this
order ([the plan](../docs/superpowers/plans/2026-12-12-image-builder.md)); what is not here yet is still done by
the scripts under `scripts/` and `tools/`.

| Crate | What it is |
|---|---|
| `beringia-formats` | Readers for the formats of Apple's software updates: Image4 payloads (`im4p`), `pbze` streams, Apple Archive (`aar`), the system volume's mtree. No Beringia in it, and it never writes. A length it reads is never trusted: what does not fit the input is an error with its offset. |
| `beringia-image` | The system image: what Apple's manifest says it holds, what a tree holds, the difference. Today: the manifest's records from the file an update carries. |
| `beringia-testdata` | Makes the tests' data: files in those formats with made-up contents. Used by the other crates' tests only. |
| `beringia` | The command. `beringia --version` prints `beringia <version> (<commit>)`; a usage error exits with 2. |

## Commands

```
beringia image manifest list FILE      # Apple's manifest of the system volume: one line per entry, "type inode path"
```

FILE is the manifest as a full update carries it beside the volume's root hash (for 25A353 on Intel,
`090-87660-607.dmg.aea.x86.mtree`): an IM4P around a `pbze` stream around an Apple Archive that holds `mtree.txt`.
The list is what `tools/disk/mtree.py list` prints for the text taken out of it, byte for byte.

## Build and test

```
app/build.sh                      # $BERINGIA_BUILD/app/release/beringia
cd app && cargo test              # the tests; cargo's own target/ here is ignored by git
cargo run --example aar-list < ARCHIVE      # a developer's look at an Apple Archive through the reader
cargo fmt --check && cargo clippy --all-targets -- -D warnings      # what CI holds the code to
```

Test data is made by the tests: no file of Apple's, and no piece of one, is in this tree.

## Dependencies

| Crate | Version | License | For |
|---|---|---|---|
| `clap` | 4.6 | MIT OR Apache-2.0 | The command line |
| `lzfse_rust` | 0.2 | MIT OR Apache-2.0 | LZFSE, in Rust alone: what `pbze` blocks are compressed with |
