// SPDX-License-Identifier: GPL-2.0-only
//! The checks of the machine: `beringia doctor` (with the kernel's symbol versions, kcrc.rs) and `beringia report`, the
//! diagnostic archive. Moved from tools/beringia/doctor.py, kcrc.py and report.py, migration step 5.
pub mod doctor;
pub mod kcrc;
pub mod report;
