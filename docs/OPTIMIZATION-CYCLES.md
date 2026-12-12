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

## Measurements through 6.2.45

| Workload | Result | Scope |
| --- | --- | --- |
| 240 pans at constant scale, Chromium 156 | 240 → 0 viewport width reads and 240 → 0 zoom-label writes, with 150% shown after zoom | `tests/v6/perf/zoom-controls.mjs`, 6.2.30 |
| Cold Home, seven signed-in runs per version, Chromium 156 and local Drive mock | 34 → 27 resource requests on the first run, median first card 458 → 456 ms | `tests/v6/perf/bench.mjs --app v6 --only boot --runs 7`, 6.2.32 → 6.2.33. Timing difference within noise. |
| First-party JS including worker and test API | 143,889 → 92,795 bytes before compression | `npm run build`, 6.2.32 → 6.2.35 |
| Six positions delivered in one pen update | Curve absent on 6.2.33, present on 6.2.34 | Chromium synthetic input and bitmap check in `04d-pen-pressure.spec.mjs` |
| Two isolated edits with an idle pause between saves, solo Rust simulator, seed 54 | First seal 5,510 → 2,010 ms, first PDF 10,900 → 3,370 ms. Second seal 5,550 → 590 ms, second PDF 60,620 → 6,810 ms | `lone_short_edits_reach_both_drive_copies_promptly`, 6.2.34 → 6.2.35. Includes simulated Drive latency. |
| Dense document, native release build, Xeon Platinum 8573C | 21,000-stroke snapshot encode 58.39 → 47.91 ms, single page 68.00 → 24.17 ms, snapshot decode and index 27.92 → 29.23 ms. 20,000-operation batch encode and decode 49.53 → 34.02 ms | Nine alternating runs per revision of `cargo test --manifest-path rust/Cargo.toml --release -p ihn-core perf_probe -- --ignored --nocapture`, 6.2.35 → 6.2.36, medians. |
| Dense page with 2,400 strokes, headless Chromium 156 at 4× CPU slowdown | Repaint CPU 3,114 → 64 ms. Pinch worst frame 7,166 → 5,266 ms. Pen worst frame 67 → 150 ms, scroll 333 → 183 ms, wheel zoom 17 → 83 ms. | One paired run of `tests/v6/perf/bench.mjs --app v6 --overlay build --only pen,scroll,zoom,pinch --throttle 4`, 6.2.36 → 6.2.37. The JPEG removal is tested independently. The 60 Hz simulation still stalls and frame extremes vary. |
| Same dense interaction run at 1× pixel density, Chromium 156 at 4× CPU slowdown | At 300% zoom, A4 backing 4,367 × 6,177 → 2,382 × 3,369. Pinch worst frame 5,266 → 1,417 ms. Scroll 183 → 150 ms, wheel zoom 83 → 17 ms, pen 150 → 117 ms. | 6.2.37 → 6.2.38. One run per revision. The device-density tests cover both 1× and 2× displays. Peak frame time remains far above budget. |
| Android PDF export bridge, Java 21 with a 16 MiB heap | 400 consecutive writes of 180,000 bytes, 72 MB total. No final publication on a write failure or an unconfirmed MediaStore update. A previous local copy survived cancellation. | `tests/test_android_pdf_export.py`, 6.2.39. Simulated storage plus SDK compilation. The Android writer ships with the next requested APK. |
| 24 folder transitions per version, 390 × 824 touch viewport, Chromium 156 at 4× CPU slowdown | Click to first animation callback 25.05 → 24.00 ms. Median of each transition's worst interval 55.7 → 43.0 ms. Count of intermediate intervals above 25 ms rose from 28 to 34. | Two runs each of `tests/v6/perf/folder-motion.mjs <overlay> 4`, 6.2.39 → 6.2.40. Measures main-thread animation callbacks, not display refresh. Mobile and desktop frame inspections also cover nesting and closing. |
| Opening a cached folder with 241 PDFs, 390 × 824, Chromium 156 at 4× CPU slowdown | Median callbacks during opening 4 → 28, worst interval 542 → 145 ms. Returning from a nested folder 287 → 142 ms. Opening date formats 528 → 45. | Three rounds of `tests/v6/perf/folder-motion.mjs <overlay> 4 240`, 6.2.40 → 6.2.41, separate instrumented pass for dates. Previously the remote refresh truncated the list to 100. The 260-file regression checks pagination, a repeated token and opening the last file. |
| Same cached folder, 24 transitions per version | Median worst interval 115.55 → 83.10 ms overall, 159.85 → 123.65 ms on open and 119.15 → 83.85 ms on return. Total intermediate intervals over 25 ms declined from 44 to 39. | Two alternating runs of `tests/v6/perf/folder-motion.mjs <overlay> 4 240`, 6.2.41 → 6.2.42. Separate checks cover first-screen content during zoom and returning to a scrolled child among 81 subfolders. |
| Two adjacent pages with 800 extra strokes each, Chromium 156 at 1280 × 1600, device scale 2 | On 6.2.42 both active canvases still reported undrawn after 10 s. On 6.2.43 both completed and had dark ink before and after a zoom in three consecutive runs. | `internal-editor-view.spec.mjs`, adjacent dense pages. The check reads canvas pixels as well as renderer status. |
| Android outbox handoff | No native schedule call after editing in 6.2.43. In 6.2.44 a pending editor or offline Home sends one request per background transition. An idle Home sends none. The worker's report must explicitly confirm an empty queue. | `10-exit-upload.spec.mjs` uses Chromium, a simulated native channel and a Drive mock. Java compiled against Android, WorkManager 2.10.1 and WebKit 1.12.1. `tests/android/InhouseSyncReportTest.java` checks malformed and failed reports. Removing the periodic job requires a future APK. |
| Two editors initially alone, no WebRTC, writing 700 ms apart | Worst time until both replicas matched after the second edit 17.46 → 2.79 s across 16 paired simulator seeds. Additional 160 runs on 6.2.45 gave median 2.54 s, P95 2.65 s. Solo seed 54 retained 2.01/0.59 s to seal and 3.37/6.81 s to confirm the PDF. | `simultaneous_writers_discover_a_peer_on_their_first_save` with seeds 55–70, then `IHN_SEED` offsets 16 through 160 in steps of 16. Simulated Drive. An idle reader still waits for the scheduled poll. |

Physical Android frame delivery, pen latency, energy, native-only editing and production Drive latency remain unmeasured.
