# crates/: Beringia's Rust crates

The repository is one Cargo workspace ([ADR 0015](../docs/adr/0015-rust-first-layout.md)): the crates here, and
`xtask/` for the build and developer tasks (`cargo xtask build`). What is still in other languages is being moved in
the order of [the migration plan](../docs/superpowers/plans/2026-12-13-rust-migration.md).

## The `beringia` command

One program for everything a user does with macOS on WSL2: build the system image from Apple's own update files,
start and stop macOS, manage it. The Windows launcher is built from the same code. It is being written in this
order ([the plan](../docs/superpowers/plans/2026-12-12-image-builder.md)); what is not here yet is still done by
the scripts under `scripts/` and `tools/`.

| Directory | Crate | What it is |
|---|---|---|
| `formats/` | `beringia-formats` | Readers for the formats of Apple's software updates: Image4 payloads (`im4p`), `pbze` streams, Apple Archive (`aar`), the system volume's mtree. No Beringia in it, and it never writes. A length it reads is never trusted: what does not fit the input is an error with its offset. |
| `image/` | `beringia-image` | The system image: what Apple's manifest says it holds, what a tree holds, the difference: the manifest's records from the file an update carries (`manifest`), and a tree compared with them (`audit`). |
| `testdata/` | `beringia-testdata` | Makes the tests' data: files in those formats with made-up contents. Used by the other crates' tests only. |
| `sound/` | `beringia-sound` | `beringia-sound.exe`, the Windows player of the sound macOS plays: it takes the frames `tools/audio/beringia-audiod` sends over an AF_HYPERV socket and plays them with WASAPI (`tools/audio/README.md`). Its stream reader and jitter buffer build and test on Linux; the rest is Windows only. |
| `cli/` | `beringia` | The command. `beringia --version` prints `beringia <version> (<commit>)`; a usage error exits with 2. |

## Commands

```
beringia image manifest list FILE      # Apple's manifest of the system volume: one line per entry, "type inode path"
beringia image audit --manifest FILE [--json OUT] [--xattrs] [--ignore PATH]... ROOT
                                       # a tree against the manifest: what is missing, extra, different
```

FILE is the manifest as a full update carries it beside the volume's root hash (for 25A353 on Intel,
`090-87660-607.dmg.aea.x86.mtree`): an IM4P around a `pbze` stream around an Apple Archive that holds `mtree.txt`.
The list is what `tools/disk/mtree.py list` prints for the text taken out of it, byte for byte.

`audit` reads ROOT (a system volume mounted read-only, or a staged tree; as root, to see all of it) and changes
nothing. It reports the paths ROOT lacks, the paths the manifest does not have (of a directory only its own path,
with a count of what is below), a path of another type, and hard links that differ: names that are one file on
Apple's volume and several in ROOT, or the other way round. `--xattrs` also compares how many extended attributes each
path has (Linux's own namespaces and the two attributes macOS does not list, a link's target and a compressed file's
header, are not counted). The manifest holds no owners, modes, flags, sizes or contents, so those are not compared.
It prints the counts and where the findings are; `--json` has every finding. Exit 0: ROOT is what the manifest says;
1: it differs; 2: it could not be done. `--ignore var/db` leaves a path out with all below it, in both directions.

## Build and test

```
cargo xtask build --release       # $BERINGIA_BUILD/target/release/beringia (after . scripts/lib/env.sh)
cargo test --workspace            # the tests; cargo's own target/ at the root is ignored by git
cargo run -p beringia-formats --example aar-list < ARCHIVE      # a developer's look at an Apple Archive
cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings      # what CI holds the code to
```

Test data is made by the tests: no file of Apple's, and no piece of one, is in this tree.

## Dependencies

| Crate | Version | License | For |
|---|---|---|---|
| `clap` | 4.6 | MIT OR Apache-2.0 | The command line |
| `lzfse_rust` | 0.2 | MIT OR Apache-2.0 | LZFSE, in Rust alone: what `pbze` blocks are compressed with |
| `serde`, `serde_json` | 1 | MIT OR Apache-2.0 | The audit's findings as JSON |
| `xattr` | 1 | MIT OR Apache-2.0 | Listing a path's extended attributes |
