<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Beringia Agent Workflow Rules

1. **Never wait idly on `gh` uploads or GitHub Actions CI**: Whenever `gh release create/upload`, `git push`, or a CI workflow runs in the background, immediately proceed with coding, building, and locally testing the next milestone in parallel (using a separate git worktree if a tag/push is still in flight on `main`).
2. **Never invoke `python` or `python3` inside the macOS guest**: Fresh macOS installs do not ship Xcode Command Line Tools, so running `python3` triggers an interactive GUI dialog and hangs indefinitely. Inside macOS, use only POSIX `/bin/sh`, `osascript`, `sqlite3`, `defaults`, `ioreg`, `launchctl`, or Beringia's own static Rust `beringia-agent` binary.
