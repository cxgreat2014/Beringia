// SPDX-License-Identifier: GPL-2.0-only
//! The VAIL v2 section, mapped read-only on Windows. beringia-relay's file in WSLg's DAX mount is the section
//! \Sessions\<n>\BaseNamedObjects\WSL\<VM>\wslg\<name>; a name without a backslash at its head is read in this
//! session's BaseNamedObjects (what the tests' stand-in for the relay makes with CreateFileMapping), a name that starts
//! with one is a whole NT path. NtOpenSection, because the WSL path's directories are below BaseNamedObjects, where
//! OpenFileMapping's names do not reach.
use crate::vail::View;
use std::ffi::c_void;
use windows::core::{s, w};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Memory::{
    MapViewOfFile, UnmapViewOfFile, VirtualQuery, FILE_MAP_READ, MEMORY_BASIC_INFORMATION, MEMORY_MAPPED_VIEW_ADDRESS,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::GetCurrentProcessId;

const SECTION_MAP_READ: u32 = 0x0004;
const OBJ_CASE_INSENSITIVE: u32 = 0x40;

#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *mut u16,
}

#[repr(C)]
struct ObjectAttributes {
    length: u32,
    root_directory: HANDLE,
    object_name: *mut UnicodeString,
    attributes: u32,
    security_descriptor: *mut c_void,
    security_quality_of_service: *mut c_void,
}

type NtOpenSection = unsafe extern "system" fn(*mut HANDLE, u32, *mut ObjectAttributes) -> i32;

/// The object name of instance section `name` of VM `vm`, as beringia-relay's READY line prints it (path=).
pub fn object_name(vm: &str, name: &str) -> String {
    format!("WSL\\{}\\wslg\\{name}", vm.trim_matches(|c| c == '{' || c == '}'))
}

pub struct Section {
    handle: HANDLE,
    base: *const u8,
    view: View,
}

impl Section {
    /// Opens and maps `name` read-only and checks its header ([`View::new`]).
    pub fn open(name: &str) -> Result<Section, String> {
        let mut path = name.to_string();
        if !path.starts_with('\\') {
            let mut session = 0u32;
            // SAFETY: the session of this process
            if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) }.is_err() {
                return Err("ProcessIdToSessionId failed".into());
            }
            path = if session != 0 {
                format!("\\Sessions\\{session}\\BaseNamedObjects\\{path}")
            } else {
                format!("\\BaseNamedObjects\\{path}")
            };
        }
        let mut wide: Vec<u16> = path.encode_utf16().collect();
        if wide.len() > 0x7ff0 {
            return Err("the section's name is too long".into());
        }
        let mut us = UnicodeString {
            length: (wide.len() * 2) as u16,
            maximum_length: (wide.len() * 2) as u16,
            buffer: wide.as_mut_ptr(),
        };
        let mut oa = ObjectAttributes {
            length: std::mem::size_of::<ObjectAttributes>() as u32,
            root_directory: HANDLE::default(),
            object_name: &mut us,
            attributes: OBJ_CASE_INSENSITIVE,
            security_descriptor: std::ptr::null_mut(),
            security_quality_of_service: std::ptr::null_mut(),
        };
        // SAFETY: ntdll's NtOpenSection (in every process) on the attributes above, then a read-only view of it
        unsafe {
            let ntdll = GetModuleHandleW(w!("ntdll.dll")).map_err(|e| format!("ntdll: {e}"))?;
            let f = GetProcAddress(ntdll, s!("NtOpenSection")).ok_or("ntdll has no NtOpenSection")?;
            let open: NtOpenSection = std::mem::transmute(f);
            let mut handle = HANDLE::default();
            let status = open(&mut handle, SECTION_MAP_READ, &mut oa);
            if status < 0 {
                return Err(format!("NtOpenSection {path}: {:#x}", status as u32));
            }
            let view = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, 0);
            if view.Value.is_null() {
                let e = windows::core::Error::from_thread();
                let _ = CloseHandle(handle);
                return Err(format!("MapViewOfFile {path}: {e}"));
            }
            let mut info = MEMORY_BASIC_INFORMATION::default();
            let fail = |why: String| {
                let _ = UnmapViewOfFile(view);
                let _ = CloseHandle(handle);
                Err(why)
            };
            if VirtualQuery(
                Some(view.Value),
                &mut info,
                std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
            ) == 0
            {
                return fail(format!("VirtualQuery {path}"));
            }
            let base = view.Value as *const u8;
            match View::new(base, info.RegionSize) {
                Ok(view) => Ok(Section { handle, base, view }),
                Err(e) => fail(format!("{path}: {e}")),
            }
        }
    }

    pub fn view(&self) -> &View {
        &self.view
    }
}

impl Drop for Section {
    fn drop(&mut self) {
        // SAFETY: this section's view and handle
        unsafe {
            let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.base as *mut c_void,
            });
            let _ = CloseHandle(self.handle);
        }
    }
}
