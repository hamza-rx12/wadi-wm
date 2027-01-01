# P15 · Virtual output changes and IPC

**Keep the repaint and focus rules.** The extra swaps in [P12](sustained.md)
carry visible state changes. The traces show neither an unexplained swap
nor a safe reason to drop a client buffer. This milestone changes private
instrumentation only. There is no production before/after pair.

## Reproduce

Start with the P14 runtime (`125752f`) plus this revision's fixture trace
fields. Use the [P03 setup](renderer-isolation.md), disposable 1280×720
Sway GLES2 parent, one red Foot client and P12's five alternating split
and single-output changes, 220 ms apart. The output test isolates this
phase from the earlier terminal repaints. Run serially.

```sh
cargo build --release --locked --features nested-fixture --bin wadi-nested
timeout 160s python3 -B scripts/output_trace.py > outputs.jsonl 2> outputs.trace
python3 -B scripts/frames.py outputs.trace
```

Three pairs reverse screenshot order in the middle. CPU sums parent,
host and worker ticks for the uncaptured changes. Observation time is
send to first matching parent screenshot, including capture, across 15
observations per row. Nearest-rank p95 here is the maximum. All matched.
P03 context logs identified Radeon 890M and llvmpipe under the same
Radeon parent. The final detailed trace is separate from timed pairs.

| Mode and renderer | Swaps per five | CPU ms/change | Median / p95 ms |
|---|---|---|---|
| IPC Radeon | 20 / 20 / 20 | 8 / 6 / 4 | 33.9 / 65.1 |
| Embedded Radeon | 10 / 10 / 10 | 4 / 2 / 6 | 32.3 / 35.0 |
| IPC llvmpipe | 17 / 16 / 16 | 66 / 70 / 66 | 36.4 / 69.8 |
| Embedded llvmpipe | 10 / 10 / 10 | 58 / 54 / 58 | 35.6 / 67.8 |

## Follow one split

In the first Radeon IPC trace, times below are relative to trace start.
The private packet enabling tracing precedes the first change.

1. Two output changes dispatched at 345 and 427 µs. A usable-area
   change parks the accepted target and clears focus in
   [Inventory](../crates/engine/src/lib.rs). The host cancels the grab, clears placement
   history and requests a full repaint. It sent a deactivation configure
   at 536 µs. Returning keys to the old target would bypass validation.
2. The first worker reply at 732 µs was obsolete because another
   lifecycle event was pending. The host swapped the new topology
   at 1,059 µs (921,600 changed pixels). Waiting for a worker here could
   leave obsolete output contents visible during a stall.
3. The current reply at 1,079 µs restored focus and changed geometry.
   The second configure at 1,093 µs preceded a swap at 1,656 µs
   (210,450 changed pixels). This used the available buffer at the
   updated placement.
4. Foot acknowledged the two configures and supplied two damaged root
   buffers. The final two swaps occurred at 18,005 and 35,557 µs.
   Each damaged root commit carried a pending frame callback.
   The host services visible surface trees after successful submission.

Across five changes each IPC trace had ten dispatches, five obsolete
replies, five accepted decisions, ten focus transitions, ten configures
and ten root commits with callbacks. Radeon combined one geometry
change with a buffer, giving 19 swaps. Software combined two, giving
18. Both embedded traces applied ten decisions inline with no temporary
focus loss, five configures and five root commits with callbacks.
Geometry shared each full topology swap, then a buffer followed (10 total).
These counts explain timing variation. The trace records pending root
callbacks. The pacing fixture separately checks callback progress.

A future experiment could batch output facts before dispatch. That
alone would not remove the interval before a validated worker reply.
Any change must preserve immediate retirement, safe input routing,
full damage after output loss, client progress during worker stalls
and black fallback while locked. Keep the bounded worker deadline.
