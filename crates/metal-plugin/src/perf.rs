// SPDX-License-Identifier: GPL-2.0-or-later
//! Lock-free double-buffered latency histograms (`XCM PERF`), buffer counters, and NoCopy counters.
//! Pure Rust logic, unit-tested on Linux.
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

pub const PERF_BINS: usize = 16;
pub const PERF_KINDS: usize = 14;

#[repr(usize)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PerfKind {
    WaitAsync = 0,
    WaitExplicit = 1,
    WriterWait = 2,
    WriterSame = 3,
    SurfaceShared = 4,
    SurfaceNew = 5,
    GetBytes = 6,
    DisplayFused = 7,
    DisplayUpload = 8,
    FlushIosurfaces = 9,
    HopSend = 10,
    HopAnswer = 11,
    HopBody = 12,
    HopWake = 13,
}

pub const PERF_NAMES: [&str; PERF_KINDS] = [
    "wait_async",
    "wait_explicit",
    "writer_wait",
    "writer_same",
    "surface_shared",
    "surface_new",
    "get_bytes",
    "display_fused",
    "display_upload",
    "flush_iosurfaces",
    "hop_send",
    "hop_answer",
    "hop_body",
    "hop_wake",
];

pub const PERF_EDGES: [u64; PERF_BINS] = [
    10_000,
    25_000,
    50_000,
    100_000,
    250_000,
    500_000,
    1_000_000,
    2_000_000,
    4_000_000,
    6_940_000,
    10_000_000,
    16_670_000,
    33_333_000,
    50_000_000,
    100_000_000,
    u64::MAX,
];

pub struct PerfMetric {
    pub count: AtomicU64,
    pub total: AtomicU64,
    pub max: AtomicU64,
    pub bins: [AtomicU64; PERF_BINS],
}

impl PerfMetric {
    #[allow(clippy::declare_interior_mutable_const)]
    const ZERO_U64: AtomicU64 = AtomicU64::new(0);

    pub const fn new() -> Self {
        Self {
            count: AtomicU64::new(0),
            total: AtomicU64::new(0),
            max: AtomicU64::new(0),
            bins: [Self::ZERO_U64; PERF_BINS],
        }
    }

    pub fn clear(&self) {
        self.count.store(0, Ordering::Relaxed);
        self.total.store(0, Ordering::Relaxed);
        self.max.store(0, Ordering::Relaxed);
        for b in &self.bins {
            b.store(0, Ordering::Relaxed);
        }
    }
}

impl Default for PerfMetric {
    fn default() -> Self {
        Self::new()
    }
}

pub fn atomic_max(slot: &AtomicU64, val: u64) {
    let mut cur = slot.load(Ordering::Relaxed);
    while val > cur {
        match slot.compare_exchange_weak(cur, val, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(c) => cur = c,
        }
    }
}

#[allow(clippy::declare_interior_mutable_const)]
const EMPTY_METRIC: PerfMetric = PerfMetric::new();
#[allow(clippy::declare_interior_mutable_const)]
const EMPTY_BANK: [PerfMetric; PERF_KINDS] = [EMPTY_METRIC; PERF_KINDS];

pub static PERF_BANKS: [[PerfMetric; PERF_KINDS]; 2] = [EMPTY_BANK; 2];
pub static PERF_ACTIVE: AtomicU32 = AtomicU32::new(0);
pub static PERF_LAST_LOG_NS: AtomicU64 = AtomicU64::new(0);

pub static BUF_NEW: [AtomicU64; 4] = [
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
];
pub static BUF_NEW_BYTES: [AtomicU64; 4] = [
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
];
pub static BUF_MODIFIED: AtomicU64 = AtomicU64::new(0);
pub static BUF_MODIFIED_BYTES: AtomicU64 = AtomicU64::new(0);

pub static NOCOPY_ALIASED: AtomicU64 = AtomicU64::new(0);
pub static NOCOPY_FALLBACK_NO_DEALLOC: AtomicU64 = AtomicU64::new(0);
pub static NOCOPY_FALLBACK_UNALIGNED: AtomicU64 = AtomicU64::new(0);
pub static NOCOPY_FALLBACK_READ_ONLY: AtomicU64 = AtomicU64::new(0);
pub static NOCOPY_FALLBACK_REMAP_ERR: AtomicU64 = AtomicU64::new(0);
pub static NOCOPY_COMMIT_SYNC_COPIES: AtomicU64 = AtomicU64::new(0);
pub static NOCOPY_COMMIT_SYNC_BYTES: AtomicU64 = AtomicU64::new(0);
pub static NOCOPY_MAX_ALIASED_LEN: AtomicU64 = AtomicU64::new(0);
pub static NOCOPY_MAX_NO_DEALLOC_LEN: AtomicU64 = AtomicU64::new(0);
pub static NOCOPY_LAST_LOG_NS: AtomicU64 = AtomicU64::new(0);

/// Format one `XCM PERF` snapshot line for a metric bucket.
pub fn format_perf_line(kind: usize, m: &PerfMetric) -> Option<String> {
    let count = m.count.load(Ordering::Relaxed);
    let total = m.total.load(Ordering::Relaxed);
    let max = m.max.load(Ordering::Relaxed);
    let mut bins = [0u64; PERF_BINS];
    let mut bin_total = 0u64;
    for (i, b) in m.bins.iter().enumerate() {
        bins[i] = b.load(Ordering::Relaxed);
        bin_total += bins[i];
    }
    if count == 0 || bin_total == 0 {
        return None;
    }
    let pct = |wanted: u64| -> String {
        let target = (bin_total * wanted).div_ceil(100);
        let mut seen = 0u64;
        let mut idx = 0usize;
        while idx + 1 < PERF_BINS {
            seen += bins[idx];
            if seen >= target {
                break;
            }
            idx += 1;
        }
        if idx + 1 == PERF_BINS {
            ">100.000".to_string()
        } else {
            format!("<={:.3}", PERF_EDGES[idx] as f64 / 1e6)
        }
    };
    Some(format!(
        "XCM PERF {} n={} mean={:.3} ms p50{} p95{} p99{} max={:.3} ms bins={},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
        PERF_NAMES[kind],
        count,
        total as f64 / count as f64 / 1e6,
        pct(50),
        pct(95),
        pct(99),
        max as f64 / 1e6,
        bins[0],
        bins[1],
        bins[2],
        bins[3],
        bins[4],
        bins[5],
        bins[6],
        bins[7],
        bins[8],
        bins[9],
        bins[10],
        bins[11],
        bins[12],
        bins[13],
        bins[14],
        bins[15],
    ))
}

/// Record a sample into the active bank. Returns formatted lines when a 15s rotation fires.
pub fn record_sample(kind: PerfKind, ns: u64, now_ns: u64) -> Option<Vec<String>> {
    if ns == 0 {
        return None;
    }
    let active = PERF_ACTIVE.load(Ordering::Relaxed) as usize;
    let m = &PERF_BANKS[active][kind as usize];
    m.count.fetch_add(1, Ordering::Relaxed);
    m.total.fetch_add(ns, Ordering::Relaxed);
    atomic_max(&m.max, ns);
    let mut bin = 0usize;
    while bin + 1 < PERF_BINS && ns > PERF_EDGES[bin] {
        bin += 1;
    }
    m.bins[bin].fetch_add(1, Ordering::Relaxed);

    let prev = PERF_LAST_LOG_NS.load(Ordering::Relaxed);
    if prev != 0 && now_ns.saturating_sub(prev) < 15_000_000_000 {
        return None;
    }
    if PERF_LAST_LOG_NS
        .compare_exchange(prev, now_ns, Ordering::Relaxed, Ordering::Relaxed)
        .is_err()
    {
        return None;
    }
    let next = active ^ 1;
    for s in &PERF_BANKS[next] {
        s.clear();
    }
    PERF_ACTIVE.store(next as u32, Ordering::Release);
    let old = next ^ 1;
    let mut out = Vec::new();
    for (k, s) in PERF_BANKS[old].iter().enumerate() {
        if let Some(line) = format_perf_line(k, s) {
            out.push(line);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perf_histogram_percentiles() {
        let m = PerfMetric::new();
        m.count.store(10, Ordering::Relaxed);
        m.total.store(5_000_000, Ordering::Relaxed);
        m.max.store(1_500_000, Ordering::Relaxed);
        m.bins[5].store(9, Ordering::Relaxed); // <= 0.500 ms
        m.bins[7].store(1, Ordering::Relaxed); // <= 2.000 ms
        let line = format_perf_line(PerfKind::GetBytes as usize, &m).unwrap();
        assert!(line.contains("XCM PERF get_bytes n=10 mean=0.500 ms"));
        assert!(line.contains("p50<=0.500"));
        assert!(line.contains("p95<=2.000"));
    }
}
