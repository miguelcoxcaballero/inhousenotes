# Review of the 6.3.0 release candidate (2026-12-24)

**Verdict: do not block 6.3.0, provided a4aeb882 (finding 1) is in it.** Reviewed: 95a89315 against c0e81cc9 (6.2.137).
Commits after 95a89315 are not reviewed, except as noted under "Not checked".

"Confirmed" = seen in a test. "By reading" = no test.

| # | Severity | Finding | State |
|---|---|---|---|
| 1 | Medium: data loss, rare | A PDF built without an image replaces a newer one that has it | Confirmed; fixed in a4aeb882 |
| 2 | Medium | Version snapshots of the device that does not write the PDF are not in Drive while it is green | Confirmed; open; also in 6.2.137 |
| 3 | Medium | The race of finding 1, for version snapshots | By reading; open in a4aeb882 |
| 4 | Medium: data use, battery | Home sends a refused PDF again and again while Drive is full | Confirmed; open; new in 6.3.0 |
| 5 | Medium, transitional | A PDF by 6.2.137 without an image is not noticed by a 6.3.0 device that has the image | By reading |
| 6 | Low | After three PDFs without an image, a fourth that has it can be replaced unread | By reading |

## 1. A PDF without an image replaces one that has it
- User action: A adds an image to a large document on a slow line. B has it open and gets the change, not the image.
  After `LACK_WAIT` (120 s) B builds a PDF without it. A's PDF lands during that build, and A closes the document.
- Damage: B's PDF replaces A's. The image is gone from the current PDF in Drive, and B is green. A puts it back when it
  opens the document again; until then Drive has it only in the older revision.
- Where: `ihn-sync/src/export.rs`, `head_answer`: "covered" compares version vectors, which do not mention the bytes.
- Evidence: simulator test, now `a_pdf_without_an_image_does_not_replace_one_that_has_it` in `audit_tests.rs`.
  6.2.137 has the same rule.
- The fix (`blind`), by reading: it holds for a list cut at `LACK_LISTED`, for an image that becomes missing during the
  build, and for a head that arrives between the check and the PUT (If-Match, 412, checked again). Its loop is bounded.

## 2. Version snapshots that are not in Drive while the device is green
- User action: two devices have a document open. The one that does not write the PDF records versions, for example by
  restoring an old one.
- Damage: its newest snapshots, `pre-restore` included, are only on that device. Other devices list the entries and
  cannot restore them. If the browser data is deleted, that content is lost. Current pages are not affected.
- Where: snapshots travel only in the PDF; `assets_added` counts images only and `lack` lists visible images only.
- Evidence: `zz-r3.spec.mjs`, tests "mixed" and "second", in all four pairs of 6.2.137 and 6.3.0.
- It heals when that device writes a PDF later.
- Fix: a device whose snapshots are missing from Drive has something to upload.

## 3. The same race for version snapshots
`lack` is filled from `missing_visible()`. A head with a new snapshot that lands during the build is still replaced.
Use a separate flag for `missing_attached()`: putting snapshots into `lack` would push images off a list of 5.

## 4. Uploads without end from Home while Drive is full
- User action: Drive is full; the user writes and goes back to Home, which stays open.
- Measured on 95a89315: 19 PDF uploads refused with 403 `storageQuotaExceeded` in 5 minutes, at 1, 3, 5, 9, 18, 36, 71,
  101, 103, 107, 115, 130, 166, 223, 226, 230, 239, 256 and 292 s. Each sends the whole file.
- Where: `export/headless.rs`. Each attempt opens the document for up to 90 s with a new engine, whose backoff starts
  again at 2 s. The pause between attempts grows to 10 minutes. By calculation that leaves about 30 uploads an hour.
- New in 6.3.0, by reading: `again` came with 16093e4c; 6.2.137 has no such retry from Home. Not measured there.
- The document is not lost and stays pending. Not measured: a hidden page.
- Fix: after `storageQuotaExceeded`, one attempt for each opening from Home, and a longer pause.

## 5. An image missing from a PDF written by 6.2.137
6.2.137 writes no `ihn6_lack`. A 6.3.0 device that has the image cannot see that the new PDF lacks it and stays green.
It ends when the last 6.2.137 device has updated.

## 6. `ABSENT_MAX` with a writer that sends no list
After 3 PDFs that cover the strokes but lack the image, `wanted` stops looking. A 4th by 6.2.137 that has it is the base
of the next build and is replaced without being read.

## Mixed versions in the browser
6.2.137 (c0e81cc9) beside 95a89315, both directions, and each release beside itself; mock Drive, relay only.
- "mixed": strokes on both, an image, a manual version, undo, rename, a second image, a new page.
- "second" (not with 6.2.137 on both sides): pen eraser while the other writes, page order, one device alone, restore of
  the original version.
- Result: both devices and Drive's PDF, opened by each release, had the same document snapshot after each shared step.
  The image was there. The only difference was finding 2.
- The "mixed" cases fail on purpose in some pairs: they assert that all snapshots are in Drive.

## Withdrawn
I reported that a writer removes snapshots that Drive already had. That is not shown. An autosave that is coalesced keeps
its ID and gets a new snapshot; I had compared IDs only. For 6.2.137 as the writer it is unproven, not refuted.

## Checked by reading, no blocker found
Parked rows of another account, pruning, the headless scan, the `Saved` frame, bounded re-reads of a revision, the hash
check of images before an automatic export.

## Not checked
- The Android app 1.0.29, and P2P between two versions (the browser tests used the relay only).
- Commits after 95a89315, except the `head_answer` fix and a quick reading of a4947018, 3043d3c5, fdaaf79f, b4f4bb95.
- In `ihn-pdf`: crypt, object, filter, flate, write.
- By reading, not tested: two tabs with different accounts that write between the two transactions of the account change;
  a downgrade to 6.2.137 with parked rows.
- Real Google Drive.
