// SPDX-License-Identifier: GPL-2.0-or-later
//! A ring's serving process's measurements (G0's frame budgets, [`crate::budget`]), printed every 10 s with
//! XM2V_STATS in the C gpud's order, which tools read: the display registrations' (register_total, register_readback),
//! the fused display readbacks' (fused_total, fused_readback and the FUSED ACK counts), the uploads' (upload_total,
//! upload_copy), the plain readbacks, the waits, the ring writes, the serving loop's busy periods, the commits and
//! uploads in line, and the UPLOAD ACK counts.
use crate::budget::Budget;
use std::sync::atomic::{AtomicU64, Ordering};

pub static REGISTER_TOTAL: Budget = Budget::new();
pub static REGISTER_READBACK: Budget = Budget::new();
pub static FUSED_TOTAL: Budget = Budget::new();
pub static FUSED_READBACK: Budget = Budget::new();
pub static UPLOAD_TOTAL: Budget = Budget::new();
pub static UPLOAD_COPY: Budget = Budget::new();
pub static READBACK: Budget = Budget::new();
pub static WAIT_COMPLETED: Budget = Budget::new();
pub static RING_WRITE: Budget = Budget::new();
pub static LOOP_BUSY: Budget = Budget::new();
pub static COMMIT: Budget = Budget::new();
pub static UPLOAD: Budget = Budget::new();
pub static FUSED_ACK_OK: AtomicU64 = AtomicU64::new(0);
pub static FUSED_ACK_FAIL: AtomicU64 = AtomicU64::new(0);
pub static UPLOAD_ACK_OK: AtomicU64 = AtomicU64::new(0);
pub static UPLOAD_ACK_FAIL: AtomicU64 = AtomicU64::new(0);

/// The lines of one report, in order (each budget starts a new window).
pub fn report() -> Vec<String> {
    let l = |a: &AtomicU64| a.load(Ordering::Relaxed);
    vec![
        REGISTER_TOTAL.report("register_total"),
        REGISTER_READBACK.report("register_readback"),
        FUSED_TOTAL.report("fused_total"),
        FUSED_READBACK.report("fused_readback"),
        format!("FUSED ack_ok={} ack_fail={}", l(&FUSED_ACK_OK), l(&FUSED_ACK_FAIL)),
        UPLOAD_TOTAL.report("upload_total"),
        UPLOAD_COPY.report("upload_copy"),
        READBACK.report("readback"),
        WAIT_COMPLETED.report("wait_completed"),
        RING_WRITE.report("ring_write"),
        LOOP_BUSY.report("loop_busy"),
        COMMIT.report("commit"),
        UPLOAD.report("upload"),
        format!("UPLOAD ack_ok={} ack_fail={}", l(&UPLOAD_ACK_OK), l(&UPLOAD_ACK_FAIL)),
    ]
}
