// SPDX-License-Identifier: GPL-2.0-only
//! The runs and the evidence the docs cite (moved from tools/docs/check_evidence.py, tools/docs/archive_runs.py and
//! tools/archive/logarchive_cas.py, migration step 9a):
//!
//! - [`logarchive`]: a run's unified-log archive kept by content (`beringia debug logarchive store|assemble`), and
//!   its store mirrored when the run moves;
//! - [`evidence`]: the run ids, commits, paths and plans the docs cite, and whether each exists
//!   (`cargo xtask docs evidence`);
//! - [`archive`]: old runs moved out of the runs directory by the retention rule, never a cited or a protected one
//!   (`cargo xtask runs archive`);
//! - [`py`]: what those Python tools got from Python itself (beringia's Darwin tools use its `copystat` too).
pub mod archive;
pub mod evidence;
pub mod logarchive;
pub mod py;
