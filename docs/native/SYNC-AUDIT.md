# Audit of saving and synchronisation

What must always hold, what broke it, the test that proves each repair, and what is not proven. The protocol itself is
`docs/v6/SYNC.md`; this file does not repeat it. Everything here was run against the simulator (`ihn-sync/src/sim.rs`)
and the mock Drive (`tests/v6/mock/drive.mjs`). **Nothing here says how the real Google Drive behaves.**

## 1. Invariants

| # | Invariant | Where it is checked |
|---|---|---|
| I1 | An acknowledged edit is on every device and in the PDF in the end, whatever failed meanwhile. | chaos `settle` |
| I2 | Devices with the same batches show the same document, in any order of arrival. | chaos `converged` |
| I3 | A `(actor, seq)` number names one batch for ever. A gap is never described as if it were filled. | B16, B25, B32, B34 |
| I4 | A PDF in Drive is only replaced by one that contains all its strokes, and all its images and version snapshots that the document still shows. Exception: a foreign application overwrote it. | chaos `had`, B24, B38, B39, B41 |
| I5 | **Green** means: every stroke, visible image and version snapshot *that this device holds* is in the PDF that Drive has now. | chaos `green` + `lost_assets`, B1, B13, B29, B40, B43, B44 |
| I5b | What a writer says that its PDF lacks is exactly what it lacks (up to the length of the lists). | chaos, B47 |
| I6 | "Not known" is never green: a head whose contents nobody has read, a list nobody has asked for, a tab whose leader does not know. | B13, B29, B43, B44 |
| I7 | A file that a record in Drive names is not deleted, and a record cannot make a device write or delete another file. | B2, B21, B28 |
| I8 | A failure is retried with backoff; nothing asks Drive in a tight loop. | B7, B8, B19, `bench_requests` |

I5 speaks about what *this device holds*. A device that has not yet received another one's stroke can be green; it
cannot know about that stroke.

### Why version snapshots count for the green dot
A snapshot of the version history travels only inside the PDF. If its device is lost before the PDF has it, that
version is gone, although the dot said that everything was saved. So green promises everything on this device. The cost:
a new version entry can cause one more PDF upload when several devices are open (the device that has the snapshot writes
it if the elected writer does not have it; the others wait 20 s for that), and the dot stays "pending" a few seconds longer.

## 2. State machine of one document

```
edit ─► journal (IndexedDB) ─► peers / other tabs            at once
     └► second copy (localStorage), only while unsent         3 s, between strokes
     └► relay file + record in Drive ("sealed")               seconds; the leading tab of the browser only
     └► PDF: Build ─► Check head ─┬─ same head ──────► Put (If-Match) ─► verified ─► idle
                                  └─ other head ─► Merge ─► Build again
```

One tab per browser and document leads (Web Lock `ihn6-net`); the others learn from it by `Frame::Saved`. One present
device is elected to write the PDF. A device that has an image or snapshot that the PDF lacks writes it itself.

The dot (`doc/save_state.rs::derive`, first match wins): error · writing locally · export phase · relay write ·
receiving · pending · waiting for an image · green. `pending` is any of: strokes not sealed, document not created in
Drive, export due, strokes not covered by the known contents of the head, `export_unsure` (this device holds images or
snapshots and has not read what the head's writer says it lacks), and, in a tab that does not lead, `waits` of its
leader. **The dot is green offline as well if nothing is pending**, so all of this also has to hold without a connection.

What the writer says about its PDF, as `appProperties`:

| Key | Contents | Read by |
|---|---|---|
| `ihn6_vv` | digest of the version vector | 6.0 and later |
| `ihn6_lack` | `<first 8 of ihn6_vv>:` up to 5 missing images | 6.3.0 and later |
| `ihn6_hist` | `<first 8 of ihn6_vv>:` up to 17 missing version snapshots | this version and later |

The prefix makes a list worthless once a writer that does not know the key has replaced the PDF. `Frame::Saved` has one
trailing byte (`waits`), written only when it is true. Older clients ignore both.

## 3. Paths that are redundant or old

| Path | Verdict |
|---|---|
| 5.x live keys and properties (`p_*`, `ihn_live_*`, `ihn_ink_*`, `ihn_lm1_*`) | Only deleted from documents, never written. Keep while 5.x documents exist. |
| 5.x PDFs (`v5open.rs`) | Needed: old documents open through it. |
| `AssetWant` frame, asset lists in the relay file | Never sent or filled any more; still decoded, because published clients may send them. |
| `Record::IdPool` | Built only by the store's self-tests; the pool is written by its `kv` key. Harmless, can go together with those tests. |
| localStorage second copy (`doc/unsent.rs`) | Not a second system: a copy of journal rows for the case that the browser drops its database. Written only while something is unsent. |

There is one model (batches), one local journal and one protocol. Document sync and the library queue (folders, names,
uploads: `drive/queue.rs`) are separate queues; they carry different things.

## 4. Defects

Severity: **A** work lost, or green while it was not in Drive · **B** stuck, or misleading · **C** cost.
Tests named `b<n>_…` are in `ihn-sync/src/audit_tests.rs`; "spec 17" is `tests/v6/e2e/17-sync-audit.spec.mjs`.

| # | Sev. | Defect | Proof |
|---|---|---|---|
| B1 | A | After a download the device recorded its own strokes as contents of the PDF: green over unsent strokes | spec 17 "reopening with strokes written offline…" |
| B2 | A | A reserved file ID that another tab had used: the relay wrote into that document | `b2` |
| B3 | B | A relay file that landed after its record was not read again | `b3` |
| B4 | A | A described revision whose batches never came by the relay was not downloaded | `b4` |
| B5 | B | A document with 30 old installations did not take another | `b5` |
| B6 | A | An image did not reach open devices, and their PDFs dropped it | `b6`, spec 17 |
| B7, B19 | C | Refused requests were repeated in a tight loop | `b7`, `b19` |
| B8 | B | A rate limit counted as a lost permission, one 404 as a deleted document | `b8` |
| B9, B20 | B | A second tab never turned green; a hidden leading tab kept the lock | `b9`, spec 17 "both tabs…" |
| B10 | A | A late request of a dead tab replaced newer relay bytes | `b10` |
| B11 | C | The daily file change followed the page clock | `b11` |
| B12 | B | A failed download looked like a running merge | `b12` |
| B13 | A | Green over a file that another application had written | `b13` |
| B14 | B | An overtaken poll brought the old head back | `b14` |
| B15 | A | The seal jumped over a gap | `b15` |
| B16, B25 | A/B | A full disk: numbers issued twice; a lost number kept the relay writing | `b25`, `ihn-app` session tests |
| B17 | A | A power cut could undo the last checkpoint and the appends before it (the default durability of IndexedDB). The checkpoint after a pause is now flushed. | `a_checkpoint_is_flushed_to_the_disk…` (that it is asked for; no power was cut) |
| B18 | C | A lost answer to an upload makes the device download its own PDF. Not repaired. | — |
| B21 | A | A forged record got files deleted or overwritten | `b21` |
| B22, B23 | B | A red dot or "receiving" that never ended | `b22`, `b23` |
| B24 | A | An export replaced strokes whose description was known but not they themselves | `b24` |
| B26 | A | A damaged page chunk: the rest was exported as the whole document | spec 17 "a page chunk that is…" |
| B27 | B | A goodbye that was never sent went out when the tab came back | `b27` |
| B28 | A | The relay file named by the record was swept | `b28` |
| B29 | A | Old contents from a lagging replica recorded as the new revision | `b29` |
| B30, B31 | B | Strokes of a sibling tab, or only in the PDF, counted as unsent for ever | `b30`, `b31` |
| B32 | A | A PDF with batches above a gap was replaced by one without them | `b32` |
| B33, B42 | B | A reader stayed with the older of two revisions | `b33`, `b42` (seed 1945388) |
| B34, B36 | B | Tabs not green over a gap or after handing over | `b34`, `b36` (seed 1516873) |
| B35 | B | Leaving beside a dead device did not write the PDF | `b35` (2) |
| B37 | B | The card of a document that was left stayed at "Waiting to upload" | spec 17 "the card of a document…" (2) |
| B38, B39 | A | A PDF built without an image or snapshot replaced one that had it | `b38`, `b39` |
| B40 | A | Green while a version snapshot was only on this device | `b40`, spec 17 "the version history…" |
| B41 | A | Beside an older writer, an image looked for in vain a few times was given up and then overwritten | `b41` |
| B43 | A | Reopened without a connection: green on strokes alone, images and snapshots not checked | `b43` (seed 2001702) |
| B44 | A | A leading tab that did not know the contents of the head told the others that nothing was missing | `b44` (seed 2064772) |
| B45 | B | The late answer to an upload of a tab that had handed over put the old revision back, there and on other devices; the tab stayed unsaved | `b45` (seed 2107724) |
| B46 | A | A revision read while an image was erased here counted as read after the erasure was undone; the next PDF went out without the image | `b46` (seed 2152026) |
| B47 | A | The list of missing images was made before the PDF was encoded and could name one that the PDF has; the next writer dropped it. If images change meanwhile, the PDF is now built again | `b47` (seed 2110235) |
| B48 | A | The description of a PDF has room for five missing images. A device that had a sixth took it for saved and showed the dot. With a full list, a device now writes its images once itself | `b48` (seed 2626034) |
| B49 | B | A tab that stopped leading finished its upload with an older answer from Drive and stayed at the revision before the leader's: its dot never turned green (nothing was lost) | `seeds_that_failed_once_settle` (seed 2465220) |
| — | A | The browser drops its database with unsent edits in it | spec 17 "edits made offline survive…" |

`b38`–`b48` were also run without their repair; each fails then.

## 5. Evidence

`ihn-sync/src/chaos_tests.rs`: 1–5 devices and tabs; strokes, erasures, undo, page moves, images, versions; refused, lost, doubled, cut
and slow answers; lagging replicas; slow builds and uploads (up to 200 s, 30 % of the seeds); crashes at any effect; clock jumps of ±2 h;
long offline periods; foreign overwrites. After every 20 ms of virtual time I4 and I5 are checked for every device.

    IHN_SEED=<first> IHN_SEEDS=<count> cargo test --release --manifest-path rust/Cargo.toml -p ihn-sync chaos_tests::random

`.github/workflows/sync-chaos.yml` runs 96,000 new seeds for each push to `work/s1`.

| Commit | Seeds | Result |
|---|---|---|
| 91db0a93, 76ea2f58, e4ae79c7 | 96,000 each | clean, but without slow builds, version snapshots and I4 for images |
| 0284e2f9 | 96,000 | one failure: B42 |
| abbabbe8 | 96,000, all of the above | 20–37 failures in each of 8 × 12,000: B43, B44 and two errors of the check (next paragraph) |
| 100e3627 | 5 × 12,000 complete; 3 × 12,000 stopped by the time limit | 5 failures: B45, B46, B47 |
| 34a4f805 | 16 × 6,000 | 1 failure: B49 |
| 847f47a8 | 16 × 6,000 | 1 failure: B48, also in the versions published before |
| f44d7cce | 96,000 (seeds 2200000 to 2295999), 16 × 6,000, all complete | clean |
| d107f9e4 | 96,000, 16 × 6,000, all complete (run 51733225994), after B48 and B49 | clean |

Three errors were in the simulator or the check. A PDF being built when a document was left reached the next session (the app
retires it: `export::upload::stop`). Two demands of the check were wrong. An erased image is not in the next PDF; when the erasure is undone
later, the PDF lacks it until a device that has it writes. So each PDF is compared with the one before it, not with all
earlier ones. And a device that only reads loads snapshots of old versions on demand, so a fresh device must show every
visible image, not hold every snapshot (that the PDF has them is checked for every device that holds one). The check
still finds what it was extended for: with the `blind` line of `head_answer` taken out, seeds 3100093, 3100095, 3100224
and at least five more below 3100614 fail.

Browser: specs 01–03, 06–13, 16–18 and the internal ones on GitHub (`sync-e2e.yml`), with the mock Drive.

## 6. Measurements

    cargo test --release --manifest-path rust/Cargo.toml -p ihn-sync bench -- --ignored --nocapture --test-threads=1

Delays and requests come from the simulator's latency model, not from a network. Times are of a shared x86 machine, not a
phone. The same command gave times about 2–3 times as long on the same machine under load.

| | P50 | P95 | P99 |
|---|---|---|---|
| Stroke on the other device, relay | 1.30 s | 2.79 s | 20.3 s |
| Stroke on the other device, peer link | 20 ms | 2.79 s | 20.3 s |
| Stroke in the PDF in Drive | 2.98 s | 3.19 s | 3.65 s |
| Commit a stroke, 100,000 strokes, without IndexedDB | 2.1 µs | 4.4 µs | 5.9 µs |
| Merge one remote stroke, 10,000 / 100,000 strokes | 3.2 / 7.7 µs | 4.6 / 9.5 µs | 6.3 / 11.1 µs |
| Merge into an empty document, 10,000 / 100,000 | 21 / 302 ms | 26 / 354 ms | 28 / 358 ms |
| Merge again, nothing new, 10,000 / 100,000 | 13 / 184 ms | 16 / 210 ms | 17 / 211 ms |
| Encode the snapshot, 10,000 / 100,000 | 6 / 92 ms | 7 / 99 ms | 8 / 100 ms |

Requests to Drive: an idle hour 69 for a visible device, 0 for a hidden one, 138 for two visible ones; 20 edits in 10 s
and the minute after 11 (one device) or 41 (two). A stroke of 40 points is 724 bytes as a batch, 689 in the snapshot.

The slow tail with a peer link (P95 and P99 as without one) means that some strokes do not go through the link, or the
link does not stand when they are written. That has not been examined.

## 7. Known limits

- **Beside a writer of 6.3.0 or older** nobody says which snapshots its PDF lacks. A device that holds one and restarts can be
  green although the PDF does not have it. It ends when all devices are updated.
- **Reopened offline**, a document with images or versions shows "Offline", not green, until Drive has been asked, also
  if everything was in Drive. What a PDF lacks is not stored locally. Storing it would bring the green dot back.
- More than 5 missing images or 17 missing snapshots are listed only in part.
- A dead device that was elected to write the PDF delays it by up to 90 s.
- If Drive refuses the bytes of an exact revision (403), the current contents are read, a limited number of times.
- Two tabs can overwrite each other's line in the index of the second copy; the next look (at most 10 s) repairs it.
- The second copy is limited to about 2 million characters. What is above that is only in IndexedDB.
- With the browser closed nothing is sent until the next visit: the service worker registers no background sync. (On Android the
  headless page sends what is due.)

## 8. Not proven

- The real Drive: how long listings and replicas lag, rate limits, how `If-Match` behaves under load.
- A real power cut, and a real phone that kills the app.
- The delay of a local commit *with* IndexedDB, and the cost of building the PDF of a large document.
- A comparison of §6 with the version before this work: it was not measured.
- 300 pages with 100,000 strokes through the whole browser path; only merge and encoding were measured at that size.
- The change of accounts, and a lost permission during an upload, in the random runs (only single tests).
