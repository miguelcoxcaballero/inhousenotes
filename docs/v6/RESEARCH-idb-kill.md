# Chromium can drop a whole IndexedDB when it is killed during a write (2026-12-24)

- Seen first in `tests/scorers/kill-web.mjs`: 2 of about 4,200 browser kills lost every stroke that was only on the device
  (75 and 179). The database had a new `inst`, and its log said `Creating DB … since it was missing`. localStorage survived.
- `tests/research/idb-kill.mjs` has no code of the app: one page that writes one store. GitHub run 51489652694, 8 of 10 jobs
  read: 26 losses in 8,779 kills. `upgradeneeded` says `dataLoss: "total"`, "database was corrupt: checksum mismatch".
- `durability: "strict"` does not help (13 of 4,411 against 13 of 4,368 relaxed). A cut tail alone is recovered (tried by hand).
- So every web app on Chromium has this. Strokes that are already in Drive come back; strokes written offline do not.
- 6.12.2: what an earlier session stored and Drive lacks is copied to `localStorage` 0.1 s after the document opens, whoever
  its author was. Before, a browser killed within 3 s of every start (seed 8: 17 kills in 25 s) never had a copy, and a session
  that went on as another actor after a kill did not copy the batches of the one before.
