// SPDX-License-Identifier: GPL-2.0-only
//! The system disk (a VHDX on a Windows drive) and that drive's free space.
#[derive(Clone, Debug, PartialEq)]
pub struct Disk {
    pub path: String,
    pub present: bool,
    pub sparse: bool,
    pub size_bytes: u64,
    pub used_bytes: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HostDisk {
    pub drive: String,
    pub free_bytes: u64,
    pub growth_last_hour: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiskWarning {
    /// less free than twice what the disk grew in the last hour (plan, Review Focus 4)
    Low { drive: String, free_bytes: u64 },
    /// nothing left: macOS's writes fail
    Full { drive: String },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Storage {
    pub disk: Option<Disk>,
    pub host: Option<HostDisk>,
}

impl Storage {
    pub fn host_warning(&self) -> Option<DiskWarning> {
        let h = self.host.as_ref()?;
        if h.free_bytes == 0 {
            return Some(DiskWarning::Full { drive: h.drive.clone() });
        }
        (h.growth_last_hour > 0 && h.free_bytes < 2 * h.growth_last_hour).then(|| DiskWarning::Low {
            drive: h.drive.clone(),
            free_bytes: h.free_bytes,
        })
    }
}
