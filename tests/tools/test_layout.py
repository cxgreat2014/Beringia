# SPDX-License-Identifier: GPL-2.0-only
"""The repository's layout (docs/adr/0015-rust-first-layout.md): one Cargo workspace at the root, and no current file
that still names a place things moved away from. Dated records (docs/research, the plans, the ADRs) and the patches
(upstream diffs, made by scripts/xnu/export.sh and the like) keep the paths of
their time and are not checked."""
import pathlib
import re
import subprocess
import tomllib
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[2]
RECORDS = re.compile(r"^(docs/research/|docs/superpowers/plans/|docs/adr/|patches/|tests/tools/test_layout\.py:)")


def current_matches(pattern):
    """Lines of tracked, current files that match the extended regex PATTERN, as 'path:line:text'."""
    r = subprocess.run(["git", "-c", "safe.directory=*", "grep", "-n", "-I", "-E", pattern],
                       cwd=ROOT, capture_output=True, text=True)
    return [l for l in r.stdout.splitlines() if not RECORDS.match(l)]


class Layout(unittest.TestCase):
    def test_workspace_at_the_root(self):
        ws = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]
        self.assertIn("crates/*", ws["members"])
        self.assertIn("xtask", ws["members"])
        self.assertFalse((ROOT / "app").exists())

    def test_scripts_find_the_new_binary(self):
        self.assertEqual(current_matches(r"BERINGIA_BUILD/app\b|app/build\.sh|(^|[^A-Za-z0-9_./-])app/(Cargo|beringia|README)"), [])

    def test_no_old_paths(self):
        """Nothing current names a place native code and patches moved away from (the table of ADR 0015)."""
        # not after `{`: a shell expansion such as ${host/_host/} (two-instances.sh) is no path; 01fdf42's move turned it
        # into ${native/linux/host/_host/}, an empty string (fixed in 0c7dc60)
        old = (r"(^|[^A-Za-z0-9_./${-])(host|loader|kexts)/|(ROOT|root)\}?\"?/(host|loader|kexts)\b"
               r"|(^|[^A-Za-z0-9_.-])xnu/(include|patches)|(^|[^A-Za-z0-9_./-])xnu/series"
               r"|gpu/dxg/patches|gpu/cpu-metal/patches|(^|[^A-Za-z0-9_.-])src/bundle\b|(^|[^A-Za-z0-9_./-])xnu/README")
        self.assertEqual(current_matches(old), [])

    def test_native_and_patches_in_place(self):
        for d in ("native/linux/host", "native/linux/loader", "native/macos/kexts", "native/macos/metal-plugin",
                  "native/include/beringia", "patches/xnu", "patches/mesa-dzn", "patches/mesa-lavapipe",
                  "patches/metal2vulkan", "patches/xnulinux"):
            self.assertTrue((ROOT / d).is_dir(), d)
        self.assertTrue((ROOT / "patches/xnu/series").is_file())
        self.assertFalse((ROOT / "xnu").exists())   # its README is patches/xnu/README.md


if __name__ == "__main__":
    unittest.main()
