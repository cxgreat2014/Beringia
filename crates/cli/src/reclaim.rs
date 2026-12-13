// SPDX-License-Identifier: GPL-2.0-only
//! `beringia disk reclaim`: gives the disk below an APFS container back the blocks its space manager records as free
//! (beringia_formats::apfs), while nothing uses the container. macOS's APFS does not unmap what it frees on Beringia's
//! disk (docs/control-panel.md); with this before a compaction, the VHDX gets back what macOS deleted.
//! A block device: BLKDISCARD per run, at least its discard granularity; an image file: holes punched.
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::path::Path;

use beringia_formats::apfs::{free_space, FreeSpace};

pub struct Reclaimed {
    pub space: FreeSpace,
    pub bytes: u64,
    pub runs: usize,
    pub skipped: usize,
}

/// Why a disk must not be touched now, or None: a Beringia run is going (its disk may be this one).
pub fn refusal(modules: &str) -> Option<String> {
    modules
        .lines()
        .filter_map(|l| l.split(' ').next()?.strip_prefix("beringia_xnu"))
        .any(|n| n.bytes().all(|b| b.is_ascii_digit()))
        .then(|| "a macOS run is going (beringia_xnu is loaded): shut it down first".into())
}

pub fn reclaim(path: &Path, dry_run: bool) -> Result<Reclaimed, String> {
    // O_EXCL on a block device: refused while it is mounted or held exclusively
    let mut f: File = OpenOptions::new()
        .read(true)
        .write(!dry_run)
        .custom_flags(libc::O_EXCL)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let block_device = f.metadata().map_err(|e| e.to_string())?.file_type().is_block_device();
    if block_device {
        if let Some(why) = refusal(&std::fs::read_to_string("/proc/modules").unwrap_or_default()) {
            return Err(why);
        }
    }
    let space = free_space(&mut f).map_err(|e| format!("{}: {e}", path.display()))?;
    let bs = space.block_size as u64;
    let granularity = if block_device {
        discard_granularity(path).max(bs)
    } else {
        bs
    };
    let (mut bytes, mut runs, mut skipped) = (0u64, 0usize, 0usize);
    for &(start, count) in &space.runs {
        // whole granules only: the device rounds a discard to them anyway
        let (a, b) = (start * bs, (start + count) * bs);
        let (a, b) = (a.div_ceil(granularity) * granularity, b / granularity * granularity);
        if b <= a {
            skipped += 1;
            continue;
        }
        if !dry_run {
            discard(&f, block_device, a, b - a)
                .map_err(|e| format!("{}: discarding {a}+{}: {e}", path.display(), b - a))?;
        }
        bytes += b - a;
        runs += 1;
    }
    Ok(Reclaimed {
        space,
        bytes,
        runs,
        skipped,
    })
}

fn discard_granularity(path: &Path) -> u64 {
    let name = std::fs::canonicalize(path)
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default();
    std::fs::read_to_string(format!("/sys/class/block/{name}/queue/discard_granularity"))
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .filter(|&g: &u64| g > 0)
        .unwrap_or(4096)
}

fn discard(f: &File, block_device: bool, offset: u64, len: u64) -> std::io::Result<()> {
    let fd = f.as_raw_fd();
    // SAFETY: fd is open for writing; BLKDISCARD reads two u64 (include/uapi/linux/fs.h: _IO(0x12, 119))
    let rc = unsafe {
        if block_device {
            let range: [u64; 2] = [offset, len];
            libc::ioctl(fd, 0x1277, range.as_ptr())
        } else {
            libc::fallocate(
                fd,
                libc::FALLOC_FL_PUNCH_HOLE | libc::FALLOC_FL_KEEP_SIZE,
                offset as i64,
                len as i64,
            )
        }
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn not_while_macos_runs() {
        assert!(
            super::refusal("beringia_xnu 1234 0 - Live 0x0\nberingia_host 99 1 beringia_xnu, Live 0x0\n").is_some()
        );
        assert!(super::refusal("beringia_xnu1 1234 0 - Live 0x0\n").is_some());
        assert!(super::refusal("beringia_xnu12 1234 0 - Live 0x0\n").is_some());
        assert!(super::refusal("beringia_host 99 0 - Live 0x0\nfuse 1 0 - Live 0x0\n").is_none());
        assert!(super::refusal("beringia_xnux 1 0 - Live 0x0\n").is_none());
    }
}
