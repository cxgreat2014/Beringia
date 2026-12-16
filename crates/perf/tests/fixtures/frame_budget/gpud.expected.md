# Beringia frame-budget report

## Display clock anchors

Rates cover intervals between sampled anchors. They count display seq messages, not proof of changed pixels. `recv-guest` is clock offset plus transport delay, not absolute latency.

| ring | anchors | sampled s | display seq/s | shown | unknown | dropped | bad | seq gaps | repeats | out-of-order | process p50 ms | p95 ms | p99 ms |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 1 | 12 | 11.000 | 60.000 | 660 | 0 | 0 | 0 | 220 | 0 | 0 | 1.061 | 1.361 | 1.361 |
| 2 | 4 | 9.000 | 30.000 | 270 | 0 | 0 | 0 | 90 | 0 | 0 | 0.881 | 0.971 | 0.971 |

## Operation budgets

gpud bin edges (ms): 0.05, 0.1, 0.2, 0.35, 0.5, 0.75, 1, 1.5, 2, 3, 4, 6.944, 10, 20, 50, 100, inf.
guest XCM bin edges (ms): 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1, 2, 4, 6.94, 10, 16.67, 33.333, 50, 100, inf.

| metric | windows | n | mean ms | p50 ms | p95 ms | p99 ms | max ms | percentile basis |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| display_process | 3 | 141 | 2.232 | <=0.500 | >100.000 | >100.000 | 9.667 | whole-run bin upper bounds |
| readback | 0 | 0 | n/a | n/a | n/a | n/a | n/a | worst reported window; no whole-run percentile without bins |
| register_total | 3 | 51 | 8.027 | <=0.500 | >100.000 | >100.000 | 20.500 | whole-run bin upper bounds |
