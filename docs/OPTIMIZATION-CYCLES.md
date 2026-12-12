# Inhouse Notes optimization cycles

For each release, reproduce one user-visible workload on the shipping code, record a baseline, change one bottleneck, and rerun the same workload. Publish verified increments. Keep unfinished targets open across releases.

Evaluate each dimension independently. A passing proxy measurement cannot qualify a different dimension.

| Dimension | Evidence required for excellent |
| --- | --- |
| Pen, pan and zoom | On a named low-end 120 Hz device, trace each gesture for 30 seconds in a dense document. At least 99% of frames meet the 8.33 ms deadline, with no lost input. Report frame delivery and input latency separately. |
| Idle energy | Record Android power and wakeups on the same device, screen brightness and workload before and after. Background work must stop when idle except scheduled sync. |
| Native Android | Exercise opening, editing, saving, restoring after process death and navigating offline through native production entry points. Identify any remaining WebView paths. |
| Cloud durability | Two independent clients converge after overlapping edits, disconnect, reconnect and restart. Green requires the current PDF and sealed strokes. Measure remote visibility latency separately from PDF durability. |
| Correctness and code health | Independent behavioral tests and reproducible builds cover the changed path. Preserve installed data, accessibility and reduced-motion behavior. |

Record device, release, scenario, and raw measurements. Mark missing evidence as unmeasured.
