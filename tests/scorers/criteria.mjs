// The ten scorers (docs/native/PLAN.md). Fixed on 2026-12-23, before any result existed: a criterion may be made
// stricter or split, never relaxed to pass. Weights of a category add up to 100.
//
// `limit` compares a number from the evidence file: [op, value]; `true` = the evidence must be exactly true. `partial`
// gives proportional credit between the limit and `zero` (the value that scores 0). `device: true` needs a named
// physical device: emulator or JVM numbers never satisfy it.
const c = (id, weight, title, evidence, limit, extra = {}) => ({ id, weight, title, evidence, limit, ...extra });

export const CATEGORIES = [
  { id: 1, name: 'Android 100 % native', criteria: [
    c('no-webview-dex', 25, 'No android.webkit / androidx.webkit reference in any dex of the release APK', 'apk.webviewRefs', ['=', 0]),
    c('no-capacitor', 10, 'No Capacitor or Cordova class, plugin or config in the APK', 'apk.capacitorRefs', ['=', 0]),
    c('no-js', 10, 'No JavaScript, wasm or JS engine in the APK', 'apk.scriptFiles', ['=', 0]),
    c('functions', 30, 'Share of the web e2e behaviours that pass on the native app', 'native.e2ePassRate', ['>=', 1], { partial: true, zero: 0.5 }),
    c('import', 15, 'Installed WebView data imported byte for byte from real profiles', 'native.importExact', true),
    c('published', 10, 'The published channel-A APK is the native app', 'apk.publishedNative', true),
  ] },
  { id: 2, name: 'Shared architecture and parity', criteria: [
    c('shared-logic', 25, 'Share of non-presentation code (lines) used by both platforms', 'arch.sharedLogicShare', ['>=', 0.9], { partial: true, zero: 0.5 }),
    c('one-markup', 15, 'Both platforms read the same markup and stylesheets', 'arch.singleMarkup', true),
    c('box-parity', 25, 'Native boxes within 0.5 px of Chromium over all recorded states', 'parity.boxes', ['>=', 0.995], { partial: true, zero: 0.9 }),
    c('pixel-parity', 25, 'States whose native screenshot differs from Chromium in < 1 % of pixels (ΔE > 5)', 'parity.pixelStates', ['>=', 1], { partial: true, zero: 0.5 }),
    c('web-parity', 10, 'Web pixel parity suite: failures', 'web.parityFailures', ['=', 0]),
  ] },
  { id: 3, name: '120 FPS', criteria: [
    c('hw-120', 40, '≥ 99 % of frames within 8.33 ms on a named 120 Hz phone: scroll, zoom, pen, transitions', 'device.frames120', ['>=', 0.99], { device: true }),
    c('cpu-frame', 25, 'P99 UI-thread work per frame (ms) on the CI emulator across scroll, pan, zoom, pen on a dense page', 'native.uiP99', ['<=', 8.33], { partial: true, zero: 25 }),
    c('web-desktop', 15, 'Web desktop: share of frames within 8.33 ms of main-thread work, no throttle', 'web.desktopFrames', ['>=', 0.99], { partial: true, zero: 0.9 }),
    c('web-mobile', 10, 'Web mobile (4× CPU slowdown): share of frames within 16.7 ms of main-thread work', 'web.mobileFrames', ['>=', 0.99], { partial: true, zero: 0.9 }),
    c('stress', 10, '100,000 strokes / 300 pages: no frame over 50 ms while scrolling', 'native.stressWorst', ['<=', 50], { partial: true, zero: 200 }),
  ] },
  { id: 4, name: 'Pen latency and accuracy', criteria: [
    c('hw-latency', 40, 'Pen-to-photon latency (ms) on a named device with a stylus, high-speed camera or equivalent', 'device.penLatency', ['<=', 9], { device: true, partial: true, zero: 40 }),
    c('cpu-latency', 20, 'P95 input event → ink submitted to the front buffer (ms) in process', 'native.penSubmitP95', ['<=', 2], { partial: true, zero: 8 }),
    c('no-loss', 15, 'Samples lost or invented between MotionEvent and stored stroke over ≥ 1,000,000 samples', 'native.penSampleErrors', ['=', 0]),
    c('live-equals-final', 15, 'Largest pixel difference between live and committed ink', 'native.liveFinalDelta', ['<=', 2], { partial: true, zero: 40 }),
    c('no-prediction', 10, 'No predicted point is ever drawn (code and test)', 'native.noPrediction', true),
  ] },
  { id: 5, name: 'Multi-device sync and Drive saving', criteria: [
    c('converge', 25, 'Simulated multi-device histories that converge without loss (≥ 10,000 seeds with faults)', 'sync.simFailures', ['=', 0]),
    c('green', 20, 'Histories where green shows before both strokes and PDF are confirmed', 'sync.falseGreen', ['=', 0]),
    c('live', 15, 'P95 stroke visible on the second device over P2P (ms), local network', 'sync.p2pP95', ['<=', 100], { partial: true, zero: 1000 }),
    c('relay', 15, 'P95 stroke visible through Drive only (s), with a mock that has Drive-like latency', 'sync.relayP95', ['<=', 5], { partial: true, zero: 20 }),
    c('real-drive', 15, 'Two real clients and a real Google account converge', 'device.realDrive', true, { device: true }),
    c('cross', 10, 'Native ↔ web: a document edited on both converges and both PDFs open', 'sync.nativeWeb', true),
  ] },
  { id: 6, name: 'Local persistence, integrity, offline', criteria: [
    c('kill', 30, 'Acknowledged edits lost over ≥ 1,000 process kills during saves (native store)', 'native.killLosses', ['=', 0]),
    c('kill-web', 15, 'The same on the web store', 'web.killLosses', ['=', 0]),
    c('commit', 15, 'P95 lift → durable (ms), native', 'native.commitP95', ['<=', 20], { partial: true, zero: 100 }),
    c('offline-all', 25, 'Offline: create, open, edit, organise documents and folders, previews, restart, then sync', 'offline.flows', ['>=', 1], { partial: true, zero: 0.5 }),
    c('compat', 15, 'Every historical fixture (5.x, 6.x) opens unchanged', 'compat.fixtures', ['>=', 1]),
  ] },
  { id: 7, name: 'Energy and memory', criteria: [
    c('hw-power', 35, 'Measured power while writing, reading and idle on a named device, no regression', 'device.power', true, { device: true }),
    c('idle-wakeups', 20, 'Timers, frames and wakeups in 60 s of idle, native', 'native.idleWakeups', ['<=', 1], { partial: true, zero: 60 }),
    c('idle-web', 10, 'The same on the web', 'web.idleWakeups', ['<=', 2], { partial: true, zero: 60 }),
    c('ram', 20, 'PSS with a dense 20-page document open (MB), native', 'native.pssMb', ['<=', 150], { partial: true, zero: 400 }),
    c('leak', 15, 'Memory growth after 100 open/close cycles (%)', 'native.leakPct', ['<=', 5], { partial: true, zero: 50 }),
  ] },
  { id: 8, name: 'Design and motion', criteria: [
    c('identity', 25, 'Independent visual review of every screen, light and dark, phone/tablet/desktop: defects', 'review.visualDefects', ['=', 0], { partial: true, zero: 20 }),
    c('motion', 25, 'Animations that drop no frame of work over budget and match the web timing', 'native.motion', ['>=', 1], { partial: true, zero: 0.5 }),
    c('a11y', 20, 'Controls reachable and named by the screen reader, both platforms', 'a11y.named', ['>=', 1], { partial: true, zero: 0.5 }),
    c('touch', 15, 'Interactive targets of at least 40 px on touch screens', 'a11y.targets', ['>=', 1], { partial: true, zero: 0.7 }),
    c('no-flash', 15, 'No flash or layout jump from launch to Home and Home to document (frame diffs)', 'review.flashes', ['=', 0]),
  ] },
  { id: 9, name: 'Code quality and stability', criteria: [
    c('tests', 25, 'All suites green on the released commit (cargo, native, JVM, browser)', 'ci.green', true),
    c('clippy', 10, 'Warnings: rustc + clippy + Kotlin', 'quality.warnings', ['=', 0], { partial: true, zero: 50 }),
    c('dead', 15, 'Unreferenced or duplicated modules found by the review', 'review.deadCode', ['=', 0], { partial: true, zero: 20 }),
    c('monkey', 20, 'Crashes or ANRs in ≥ 100,000 random events on the emulator', 'native.monkeyCrashes', ['=', 0]),
    c('critical', 20, 'Known critical bugs open', 'review.critical', ['=', 0]),
    c('repro', 10, 'Reproducible builds, both platforms', 'ci.reproducible', true),
  ] },
  { id: '10a', name: 'Mobile web', criteria: [
    c('home', 20, 'Home interactive (ms), 4× slowdown, warm shell', 'web.mobileHome', ['<=', 1000], { partial: true, zero: 4000 }),
    c('first', 15, 'First visit on 1.6 Mbps / 150 ms (s)', 'web.slowFirst', ['<=', 5], { partial: true, zero: 15 }),
    c('open', 20, 'Open a dense 20-page document (ms), 4× slowdown', 'web.mobileOpen', ['<=', 1500], { partial: true, zero: 8000 }),
    c('pen', 25, 'P95 main-thread work per pen move (ms), 4× slowdown, dense page', 'web.mobilePenP95', ['<=', 8.33], { partial: true, zero: 33 }),
    c('memory', 20, 'Memory with the dense document (MB, JS + wasm + buffers)', 'web.memoryMb', ['<=', 40], { partial: true, zero: 150 }),
  ] },
  { id: '10b', name: 'Desktop web', criteria: [
    c('home', 20, 'Home interactive (ms), warm shell', 'web.desktopHome', ['<=', 300], { partial: true, zero: 1500 }),
    c('open', 25, 'Open a dense 20-page document (ms)', 'web.desktopOpen', ['<=', 500], { partial: true, zero: 3000 }),
    c('pen', 25, 'P95 main-thread work per pen move (ms), dense page', 'web.desktopPenP95', ['<=', 4], { partial: true, zero: 16 }),
    c('zoom', 15, 'P95 frame work while zooming and scrolling (ms), dense page', 'web.desktopZoomP95', ['<=', 8.33], { partial: true, zero: 33 }),
    c('resize', 15, 'Responsive states from 320 to 2560 px without overlap or overflow', 'web.responsive', ['>=', 1], { partial: true, zero: 0.7 }),
  ] },
];
