<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Beringia Agent Workflow Rules

See [AGENTS.md](../../AGENTS.md) for the complete engineering, deployment, and closed-loop verification policy. Core rules enforced on every turn:

1. **Never wait idly on `gh` uploads or GitHub Actions CI**: Whenever `gh release create/upload`, `git push`, or a CI workflow runs in the background, immediately proceed with coding, building, and locally testing the next milestone in parallel (using a separate git worktree if a tag/push is still in flight on `main`).
2. **Never invoke `python` or `python3` inside the macOS guest**: Fresh macOS installs do not ship Xcode Command Line Tools, so running `python3` triggers an interactive GUI dialog and hangs indefinitely. Inside macOS, use only POSIX `/bin/sh`, `osascript`, `sqlite3`, `defaults`, `ioreg`, `launchctl`, or Beringia's own static Rust `beringia-agent` binary.
3. **Never hand off unverified runtime binaries (No User-as-QA)**:
   - Always deploy through the unified path (`cargo xtask deploy-local`), preserving `/usr/local/bin/beringia` symlink and verifying SHA-256 parity across Windows, WSL, and `manifest.json`.
   - Always run the real-hardware E2E probes matching the modified subsystem (cold boot from `C:\Program Files\Beringia`, real drag 4-metric visual/cadence probe for `E2E-04`, real DWM pixel translucency probe for `E2E-05`, etc.) **before** notifying the user.
   - Always visually inspect the E2E-generated contact-sheet PNGs via `read_file` whenever display, windowing, rendering, or UI changes are made.
