// SPDX-License-Identifier: GPL-2.0-only
//! Making the user's system disk (r0 plan 2026-12-14-gui-v1, G3): a VHDX in a folder the user chooses (`vhdx` makes
//! it), attached to WSL with `wsl --mount --vhd PATH --bare`, the golden image written onto it by `beringia disk init`
//! as root, and its path kept in the config (`disk.vhdx`). Core Windows VHDX/location/attach helpers live in
//! `beringia_winhost::disk` so both `beringia-ui.exe` and `beringia.exe` share one implementation.
pub use beringia_winhost::disk::{check_location, new_device, Location, Problem};

#[cfg(windows)]
pub use beringia_winhost::disk::{attach, copy_then_remove, detach, location, move_files};

#[cfg(windows)]
pub use win::create_system_disk;

#[cfg(windows)]
mod win {
    use super::{attach, new_device};
    use crate::backend::wsl::WslCommand;
    use crate::vhdx::{self, Kind};
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::Command;

    const NO_WINDOW: u32 = 0x0800_0000;

    fn wsl(c: &WslCommand, root: bool, args: &[&str]) -> Result<String, String> {
        let mut w = Command::new("wsl.exe");
        if let Some(d) = &c.distro {
            w.args(["-d", d]);
        }
        if root {
            w.args(["-u", "root"]);
        }
        let o = w
            .arg("--")
            .args(args)
            .creation_flags(NO_WINDOW)
            .output()
            .map_err(|e| e.to_string())?;
        let out = String::from_utf8_lossy(&o.stdout).into_owned();
        if o.status.success() {
            Ok(out)
        } else {
            Err(format!(
                "{}: {}",
                args.join(" "),
                String::from_utf8_lossy(&o.stderr).trim()
            ))
        }
    }

    /// The whole of making a system disk: the VHDX, attached, the golden image onto it, its path in the config.
    /// `say` gets a line per step (the sheet shows them); `progress` the fixed disk's allocation.
    pub fn create_system_disk(
        c: &WslCommand,
        path: &Path,
        size: u64,
        sparse: bool,
        say: &mut dyn FnMut(String),
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<(), String> {
        let lsblk = ["lsblk", "-J", "-b", "-d", "-o", "NAME,TYPE,SIZE"];
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        say(format!("creating {}", path.display()));
        vhdx::create(path, size, if sparse { Kind::Dynamic } else { Kind::Fixed }, progress)?;
        let before = wsl(c, false, &lsblk)?;
        say("attaching it to WSL".into());
        attach(path)?;
        let after = wsl(c, false, &lsblk)?;
        let dev = new_device(&before, &after, size)?;
        say(format!("writing macOS onto it ({dev})"));
        let size_s = size.to_string();
        wsl(
            c,
            true,
            &[c.cli.as_str(), "disk", "init", dev.as_str(), "--size", size_s.as_str()],
        )?;
        let p = path.to_string_lossy().into_owned();
        wsl(c, false, &[c.cli.as_str(), "config", "set", "disk.vhdx", p.as_str()])?;
        say("done".into());
        Ok(())
    }
}
