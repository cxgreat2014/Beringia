// SPDX-License-Identifier: GPL-2.0-only
//! The system disk's file, a VHDX, through virtdisk.dll as the signed-in user (no administrator: r0 plan
//! 2026-12-14-gui-v1, G0.1–G0.2): create it sparse (dynamic) or fixed, read its size and kind, grow it, make a
//! differencing child (a snapshot), merge a child back into its parent, compact a sparse one. Attaching it to WSL is
//! `wsl --mount --vhd PATH --bare` (G3.2). Long operations run overlapped and report progress.
//!
//! Shared between the GUI (`beringia-ui.exe`) and the unified CLI (`beringia.exe win-disk ...`) so every user system
//! disk uses Windows `.vhdx` consistently.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// all of its size allocated when made
    Fixed,
    /// sparse: grows as macOS writes
    Dynamic,
    /// a snapshot's child of another VHDX
    Differencing,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Fixed => "fixed",
            Kind::Dynamic => "dynamic",
            Kind::Differencing => "differencing",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    pub kind: Kind,
    /// the size macOS sees
    pub virtual_size: u64,
    /// the bytes the file takes
    pub physical_size: u64,
}

#[cfg(windows)]
pub use win::*;

#[cfg(windows)]
mod win {
    use super::{Info, Kind};
    use std::path::Path;
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::{CloseHandle, ERROR_IO_PENDING, ERROR_SUCCESS, HANDLE, WIN32_ERROR};
    use windows::Win32::Storage::Vhd::*;
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    use windows::Win32::System::IO::OVERLAPPED;

    struct Owned(HANDLE);
    impl Drop for Owned {
        fn drop(&mut self) {
            if !self.0.is_invalid() && !self.0 .0.is_null() {
                // SAFETY: a handle this module opened
                let _ = unsafe { CloseHandle(self.0) };
            }
        }
    }

    fn vhdx() -> VIRTUAL_STORAGE_TYPE {
        VIRTUAL_STORAGE_TYPE {
            DeviceId: VIRTUAL_STORAGE_TYPE_DEVICE_VHDX,
            VendorId: VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT,
        }
    }

    fn check(rc: WIN32_ERROR, what: &str, path: &Path) -> Result<(), String> {
        if rc == ERROR_SUCCESS {
            return Ok(());
        }
        let msg = windows::core::Error::from(rc.to_hresult()).message();
        Err(format!("{what} {}: {} ({})", path.display(), msg.trim(), rc.0))
    }

    fn open(path: &Path) -> Result<Owned, String> {
        let t = vhdx();
        let p = OPEN_VIRTUAL_DISK_PARAMETERS {
            Version: OPEN_VIRTUAL_DISK_VERSION_2,
            ..Default::default()
        };
        let mut h = HANDLE::default();
        // SAFETY: valid parameters; the handle is owned below
        let rc = unsafe {
            OpenVirtualDisk(
                &t,
                &HSTRING::from(path.as_os_str()),
                VIRTUAL_DISK_ACCESS_NONE,
                OPEN_VIRTUAL_DISK_FLAG_NONE,
                Some(&p),
                &mut h,
            )
        };
        check(rc, "open", path)?;
        Ok(Owned(h))
    }

    /// An overlapped operation `start` began on `disk` (its return code `rc`): waits for it, telling `progress`.
    fn finish(
        disk: &Owned,
        ov: &OVERLAPPED,
        rc: WIN32_ERROR,
        what: &str,
        path: &Path,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<(), String> {
        if rc != ERROR_IO_PENDING {
            return check(rc, what, path);
        }
        loop {
            // SAFETY: the event of `ov`
            unsafe { WaitForSingleObject(ov.hEvent, 200) };
            let mut p = VIRTUAL_DISK_PROGRESS::default();
            // SAFETY: the operation's handle and OVERLAPPED
            check(
                unsafe { GetVirtualDiskOperationProgress(disk.0, ov, &mut p) },
                what,
                path,
            )?;
            progress(p.CurrentValue, p.CompletionValue);
            match WIN32_ERROR(p.OperationStatus) {
                ERROR_IO_PENDING => continue,
                rc => return check(rc, what, path),
            }
        }
    }

    fn overlapped() -> Result<(OVERLAPPED, Owned), String> {
        // SAFETY: a manual-reset event, unnamed
        let ev = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.map_err(|e| e.to_string())?;
        Ok((
            OVERLAPPED {
                hEvent: ev,
                ..Default::default()
            },
            Owned(ev),
        ))
    }

    /// A new VHDX of `size` bytes (a multiple of 1 MiB); Fixed allocates all of it (minutes for large sizes).
    pub fn create(path: &Path, size: u64, kind: Kind, progress: &mut dyn FnMut(u64, u64)) -> Result<(), String> {
        let flags = match kind {
            Kind::Fixed => CREATE_VIRTUAL_DISK_FLAG_FULL_PHYSICAL_ALLOCATION,
            Kind::Dynamic => CREATE_VIRTUAL_DISK_FLAG_NONE,
            Kind::Differencing => return Err("a differencing disk is made with create_child".into()),
        };
        let mut p = CREATE_VIRTUAL_DISK_PARAMETERS {
            Version: CREATE_VIRTUAL_DISK_VERSION_2,
            ..Default::default()
        };
        p.Anonymous.Version2.MaximumSize = size;
        create_with(path, &p, flags, progress)
    }

    /// A differencing child of `parent` at `child`: macOS writes go to the child; the parent stays as it was.
    pub fn create_child(child: &Path, parent: &Path) -> Result<(), String> {
        let parent_w = HSTRING::from(parent.as_os_str());
        let mut p = CREATE_VIRTUAL_DISK_PARAMETERS {
            Version: CREATE_VIRTUAL_DISK_VERSION_2,
            ..Default::default()
        };
        p.Anonymous.Version2.ParentPath = PCWSTR(parent_w.as_ptr());
        p.Anonymous.Version2.ParentVirtualStorageType = vhdx();
        create_with(child, &p, CREATE_VIRTUAL_DISK_FLAG_NONE, &mut |_, _| {})
    }

    fn create_with(
        path: &Path,
        p: &CREATE_VIRTUAL_DISK_PARAMETERS,
        flags: CREATE_VIRTUAL_DISK_FLAG,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<(), String> {
        let t = vhdx();
        let (ov, _ev) = overlapped()?;
        let mut h = HANDLE::default();
        // SAFETY: valid parameters (version 2 wants access mask 0); `ov` lives until the operation ends
        let rc = unsafe {
            CreateVirtualDisk(
                &t,
                &HSTRING::from(path.as_os_str()),
                VIRTUAL_DISK_ACCESS_NONE,
                None,
                flags,
                0,
                p,
                Some(&ov),
                &mut h,
            )
        };
        let disk = Owned(h);
        finish(&disk, &ov, rc, "create", path, progress)
    }

    pub fn info(path: &Path) -> Result<Info, String> {
        let disk = open(path)?;
        let get = |version: GET_VIRTUAL_DISK_INFO_VERSION| -> Result<GET_VIRTUAL_DISK_INFO, String> {
            let mut i = GET_VIRTUAL_DISK_INFO {
                Version: version,
                ..Default::default()
            };
            let mut size = std::mem::size_of::<GET_VIRTUAL_DISK_INFO>() as u32;
            // SAFETY: a buffer of `size` bytes
            check(
                unsafe { GetVirtualDiskInformation(disk.0, &mut size, &mut i, None) },
                "read",
                path,
            )?;
            Ok(i)
        };
        // SAFETY: the union member the version asked for
        let s = unsafe { get(GET_VIRTUAL_DISK_INFO_SIZE)?.Anonymous.Size };
        let sub = unsafe { get(GET_VIRTUAL_DISK_INFO_PROVIDER_SUBTYPE)?.Anonymous.ProviderSubtype };
        let kind = match sub {
            2 => Kind::Fixed,
            3 => Kind::Dynamic,
            4 => Kind::Differencing,
            n => return Err(format!("{}: unknown VHDX subtype {n}", path.display())),
        };
        Ok(Info {
            kind,
            virtual_size: s.VirtualSize,
            physical_size: s.PhysicalSize,
        })
    }

    /// Grows the disk to `new_size` (the APFS container is grown inside macOS afterwards).
    pub fn resize(path: &Path, new_size: u64) -> Result<(), String> {
        let disk = open(path)?;
        let mut p = RESIZE_VIRTUAL_DISK_PARAMETERS {
            Version: RESIZE_VIRTUAL_DISK_VERSION_1,
            ..Default::default()
        };
        p.Anonymous.Version1.NewSize = new_size;
        // SAFETY: valid parameters
        check(
            unsafe { ResizeVirtualDisk(disk.0, RESIZE_VIRTUAL_DISK_FLAG_NONE, &p, None) },
            "resize",
            path,
        )
    }

    /// Gives back the blocks no longer in use (a sparse disk, detached, after macOS's TRIM).
    pub fn compact(path: &Path, progress: &mut dyn FnMut(u64, u64)) -> Result<(), String> {
        let disk = open(path)?;
        let (ov, _ev) = overlapped()?;
        let p = COMPACT_VIRTUAL_DISK_PARAMETERS {
            Version: COMPACT_VIRTUAL_DISK_VERSION_1,
            ..Default::default()
        };
        // SAFETY: valid parameters; `ov` lives until the operation ends
        let rc = unsafe { CompactVirtualDisk(disk.0, COMPACT_VIRTUAL_DISK_FLAG_NONE, Some(&p), Some(&ov)) };
        finish(&disk, &ov, rc, "compact", path, progress)
    }

    /// Writes a differencing child's changes into its parent (the child stays, now empty of meaning: delete it).
    pub fn merge_into_parent(child: &Path) -> Result<(), String> {
        merge(child, 1, 2)
    }

    /// From the chain whose leaf is `leaf`: the file `source` levels up (1: the leaf) merged into the one `target`
    /// levels up; the files between them and below are re-linked to the target (the merged file can then go).
    pub fn merge(leaf: &Path, source: u32, target: u32) -> Result<(), String> {
        let disk = open(leaf)?;
        let mut p = MERGE_VIRTUAL_DISK_PARAMETERS {
            Version: MERGE_VIRTUAL_DISK_VERSION_2,
            ..Default::default()
        };
        p.Anonymous.Version2.MergeSourceDepth = source;
        p.Anonymous.Version2.MergeTargetDepth = target;
        // SAFETY: valid parameters
        check(
            unsafe { MergeVirtualDisk(disk.0, MERGE_VIRTUAL_DISK_FLAG_NONE, &p, None) },
            "merge",
            leaf,
        )
    }
}
