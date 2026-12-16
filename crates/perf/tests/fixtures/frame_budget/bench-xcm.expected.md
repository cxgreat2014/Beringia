# Beringia frame-budget report

## Display clock anchors

Rates cover intervals between sampled anchors. They count display seq messages, not proof of changed pixels. `recv-guest` is clock offset plus transport delay, not absolute latency.

| ring | anchors | sampled s | display seq/s | shown | unknown | dropped | bad | seq gaps | repeats | out-of-order | process p50 ms | p95 ms | p99 ms |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| n/a | 0 | 0 | n/a | 0 | 0 | 0 | 0 | 0 | 0 | 0 | n/a | n/a | n/a |

## Operation budgets

gpud bin edges (ms): 0.05, 0.1, 0.2, 0.35, 0.5, 0.75, 1, 1.5, 2, 3, 4, 6.944, 10, 20, 50, 100, inf.
guest XCM bin edges (ms): 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1, 2, 4, 6.94, 10, 16.67, 33.333, 50, 100, inf.

| metric | windows | n | mean ms | p50 ms | p95 ms | p99 ms | max ms | percentile basis |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| guest_buffers | 1 | 16 | 0.500 | <=0.250 | >100.000 | >100.000 | 120.000 | whole-run bin upper bounds |
| guest_commit | 2 | 10 | 1.900 | <=2.000 | >100.000 | n/a | 4.000 | worst reported window; no whole-run percentile without bins |
| wait_completed | 2 | 12 | 1.875 | <=1.000 | <=4.000 | >100.000 | 150.000 | worst reported window; no whole-run percentile without bins |

## bench.c measurements

| source | metric | n | median ms | p95 ms | p99 ms |
|---|---|---:|---:|---:|---:|
| bench-xcm.log | roundtrip | 1000 | 0.812 | 1.210 | 2.002 |
| bench-xcm.log | submit | 10 | 0.001 | 0.002 | 0.003 |
