// SPDX-License-Identifier: GPL-2.0-or-later
//! The bootstrap frame source: the framebuffer the display pipe also copied a frame into (PRESENT's
//! BGR_DISPLAY_IN_FB), /dev/beringia-fbN (no suffix for instance 0: native/linux/host/fb.c's BH_DEV_NAME), so that
//! the viewer link can still feed the viewer while no GPU image is resolvable. It needs read access to the device;
//! without it only GPU images are published and the viewer keeps reading the framebuffer itself.
//! BERINGIA_VIEWER_LINK_FB=0 turns it off.
//!
//! The framebuffer is a write-back mapping on this side (native/linux/host/fb.c): a mapped reader must flush the lines
//! it is about to read, as read() does, or the publish can copy a stale line. clflush is allowed in user space.
use std::ffi::CString;

#[derive(Default)]
pub struct FbSource {
    tried: bool,
    map: Option<(*const u8, usize)>,
    fd: i32,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
}

fn flush_lines(p: *const u8, len: usize) {
    #[cfg(target_arch = "x86_64")]
    // SAFETY: clflush of lines within a readable mapping, then a fence
    unsafe {
        use std::arch::x86_64::{_mm_clflush, _mm_mfence};
        let mut c = (p as usize) & !63;
        let end = p as usize + len;
        while c < end {
            _mm_clflush(c as *const u8);
            c += 64;
        }
        _mm_mfence();
    }
    #[cfg(not(target_arch = "x86_64"))]
    let _ = (p, len);
}

impl FbSource {
    fn open(&mut self, instance: u32) {
        let off = std::env::var("BERINGIA_VIEWER_LINK_FB")
            .ok()
            .map(|v| v.trim().parse::<i64>().unwrap_or(0) == 0);
        if off == Some(true) {
            return;
        }
        let sfx = if instance > 0 {
            instance.to_string()
        } else {
            String::new()
        };
        let geom = format!("/sys/class/misc/beringia-fb{sfx}/geometry");
        let Ok(g) = std::fs::read_to_string(&geom) else { return };
        let w: Vec<&str> = g.split_whitespace().collect();
        let (Some(width), Some(height), Some(stride)) = (
            w.first().and_then(|s| s.parse().ok()),
            w.get(1).and_then(|s| s.parse().ok()),
            w.get(2).and_then(|s| s.parse().ok()),
        ) else {
            return;
        };
        if w.get(3) != Some(&"xrgb8888") {
            return;
        }
        let path = format!("/dev/beringia-fb{sfx}");
        let c = CString::new(path.as_str()).unwrap_or_default();
        // SAFETY: open and a read-only shared mapping of the device
        unsafe {
            let fd = libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC);
            if fd < 0 {
                eprintln!(
                    "beringia-gpud: viewer link: no {path} ({}): only GPU images are published",
                    std::io::Error::last_os_error()
                );
                return;
            }
            let len = stride as usize * height as usize;
            let p = libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, fd, 0);
            if p == libc::MAP_FAILED {
                eprintln!(
                    "beringia-gpud: viewer link: mmap {path}: {}",
                    std::io::Error::last_os_error()
                );
                libc::close(fd);
                return;
            }
            self.fd = fd;
            self.map = Some((p as *const u8, len));
        }
        (self.width, self.height, self.stride) = (width, height, stride);
        eprintln!("beringia-gpud: viewer link: frames also from {path} ({width}x{height})");
    }

    /// The framebuffer's pixels for a PRESENT that says the pipe copied its frame there (`in_fb`), flushed.
    pub fn frame(&mut self, instance: u32, in_fb: bool) -> Option<&[u8]> {
        if !self.tried {
            self.tried = true;
            self.open(instance);
        }
        let (p, len) = self.map?;
        if !in_fb {
            return None;
        }
        flush_lines(p, len);
        // SAFETY: the read-only mapping of len bytes, alive as long as self
        Some(unsafe { std::slice::from_raw_parts(p, len) })
    }
}

impl Drop for FbSource {
    fn drop(&mut self) {
        if let Some((p, len)) = self.map.take() {
            // SAFETY: this source's mapping and fd
            unsafe {
                libc::munmap(p as *mut libc::c_void, len);
                libc::close(self.fd);
            }
        }
    }
}
