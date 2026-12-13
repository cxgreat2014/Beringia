// SPDX-License-Identifier: GPL-2.0-or-later
//! Frame-budget evidence (G0): a histogram per measured step, recorded with one lock and a bin update per operation,
//! reported (and reset) every 10 s as one line, so a live 144 Hz stream never writes a log line per frame. The last bin
//! is >100 ms, not a fake maximum. The line is the C gpud's, which tools read:
//!
//! `BUDGET <name> n=<n> mean=<ms> ms p50<=<ms> ms p95<=<ms> ms p99<=<ms> ms max=<ms> ms bins=<b0>,...,<b16>`
//! (`BUDGET <name> n=0` when nothing was recorded).
use std::sync::Mutex;

pub const BINS: usize = 17;
const EDGES_NS: [u64; BINS - 1] = [
    50_000,
    100_000,
    200_000,
    350_000,
    500_000,
    750_000,
    1_000_000,
    1_500_000,
    2_000_000,
    3_000_000,
    4_000_000,
    6_944_000,
    10_000_000,
    20_000_000,
    50_000_000,
    100_000_000,
];

#[derive(Default, Clone, Copy)]
struct Inner {
    n: u64,
    sum_ns: u64,
    max_ns: u64,
    bins: [u64; BINS],
}

#[derive(Default)]
pub struct Budget(Mutex<Inner>);

impl Budget {
    pub const fn new() -> Budget {
        Budget(Mutex::new(Inner {
            n: 0,
            sum_ns: 0,
            max_ns: 0,
            bins: [0; BINS],
        }))
    }

    pub fn record(&self, ns: u64) {
        let mut m = self.0.lock().unwrap();
        let i = EDGES_NS.iter().position(|&e| ns <= e).unwrap_or(BINS - 1);
        m.n += 1;
        m.sum_ns += ns;
        m.bins[i] += 1;
        m.max_ns = m.max_ns.max(ns);
    }

    /// The line for the time since the last report, which starts a new one.
    pub fn report(&self, name: &str) -> String {
        let s = std::mem::take(&mut *self.0.lock().unwrap());
        if s.n == 0 {
            return format!("BUDGET {name} n=0");
        }
        let pct = |pct: u64| -> String {
            let want = (s.n * pct).div_ceil(100);
            let mut seen = 0;
            for (i, &b) in s.bins.iter().enumerate() {
                seen += b;
                if seen >= want {
                    return if i + 1 == BINS {
                        ">100.000".into()
                    } else {
                        format!("<={:.3}", EDGES_NS[i] as f64 / 1e6)
                    };
                }
            }
            "=n/a".into()
        };
        let bins: Vec<String> = s.bins.iter().map(|b| b.to_string()).collect();
        format!(
            "BUDGET {name} n={} mean={:.3} ms p50{} ms p95{} ms p99{} ms max={:.3} ms bins={}",
            s.n,
            s.sum_ns as f64 / s.n as f64 / 1e6,
            pct(50),
            pct(95),
            pct(99),
            s.max_ns as f64 / 1e6,
            bins.join(",")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_budget_says_n_0() {
        assert_eq!(Budget::new().report("readback"), "BUDGET readback n=0");
    }

    #[test]
    fn the_line_as_the_c_gpud_printed_it() {
        let b = Budget::new();
        for ns in [40_000, 60_000, 60_000, 3_500_000, 200_000_000] {
            b.record(ns);
        }
        assert_eq!(
            b.report("commit"),
            "BUDGET commit n=5 mean=40.732 ms p50<=0.100 ms p95>100.000 ms p99>100.000 ms max=200.000 ms \
             bins=1,2,0,0,0,0,0,0,0,0,1,0,0,0,0,0,1"
        );
        assert_eq!(
            b.report("commit"),
            "BUDGET commit n=0",
            "a report starts the next window"
        );
    }
}
