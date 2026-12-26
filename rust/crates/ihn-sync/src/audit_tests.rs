//! One small scenario per defect of SYNC-AUDIT.md §4 (`B<n>` = its number there). Each failed before its fix.

use super::sim::*;
use crate::relay::{d16, record_key as rec_key, Record, RelayFile};
use crate::*;
use ihn_core::doc::ExportPhase;
use ihn_core::testutil::Rng;

const ANN: &str = "ann@x";
const BOB: &str = "bob@x";

fn go(sim: &mut Sim, ms: f64) {
    let end = sim.now + ms;
    while sim.now < end {
        sim.run(10f64.min(end - sim.now));
        serve(sim);
    }
}
fn until(sim: &mut Sim, max: f64, mut done: impl FnMut(&mut Sim) -> bool) -> bool {
    let end = sim.now + max;
    while !done(sim) {
        if sim.now >= end {
            return false;
        }
        go(sim, 10.0);
    }
    true
}
fn has(sim: &Sim, d: usize, b: &EncodedBatch) -> bool { b.header().is_some_and(|(a, s, _)| sim.devs[d].replica.doc.vv.contains(a, s)) }
fn green(sim: &Sim, d: usize) -> bool {
    let s = sim.devs[d].sync.as_ref().unwrap().status();
    s.export == ExportPhase::Idle && s.unsealed_local == 0 && !s.export_pending && !s.head_unknown && s.last_error.is_none()
}
/// `ANN` (device 0) and, with `two`, `BOB` (device 1), relay only, real page clocks.
fn world(seed: u64, two: bool) -> (Sim, String) {
    let mut sim = Sim::new(seed);
    sim.page_clock = true;
    sim.block_all_p2p();
    let doc = sim.drive.create_doc(ANN, "Notes");
    sim.drive.share(&doc, BOB, true);
    sim.add_dev(ANN, 0x1000, 0.0, crate::parts);
    if two {
        sim.add_dev(BOB, 0x2000, 0.0, crate::parts);
    }
    (sim, doc)
}
fn relay_of(sim: &Sim, doc: &str, inst: u64) -> (Record, Option<RelayFile>, bool) {
    let rec = Record::parse(&sim.drive.files[doc].props[&rec_key(inst)]).unwrap();
    let bytes = sim.drive.files.get(&rec.file_id).map(|f| f.bytes.clone()).unwrap_or_default();
    let file = crate::relay::unwrap(false, &bytes).and_then(|(comp, body)| RelayFile::decode_payload(&if comp { inflate(body).unwrap() } else { body.to_vec() }));
    let matches = d16(&sha256(&bytes)) == rec.d16;
    (rec, file, matches)
}

/// B9: a second tab of the browser never polls; it learns from the first that its edits and the PDF are saved.
#[test]
fn b9_every_tab_of_a_browser_turns_green() {
    let (mut sim, doc) = world(1, false);
    let tab = sim.add_sibling(0);
    sim.open(0, &doc);
    go(&mut sim, 1000.0);
    sim.open(tab, &doc);
    go(&mut sim, 1000.0);
    let b = sim.edit(tab);
    assert!(!green(&sim, tab), "nothing is saved yet");
    assert!(until(&mut sim, 60_000.0, |s| green(s, 0)));
    assert!(pdf_parts(&sim.drive.files[&doc].bytes).unwrap().1.version_vector().unwrap().contains(b.header().unwrap().0, 1));
    assert!(until(&mut sim, 1_000.0, |s| green(s, tab)), "the writing tab still looks unsaved");
}

/// B3: the record can reach Drive long before its file. The reader keeps trying.
#[test]
fn b3_a_relay_file_that_lands_late_is_still_read() {
    let (mut sim, doc) = world(2, true);
    sim.open(0, &doc);
    sim.open(1, &doc);
    sim.edit(0);
    sim.edit(1);
    assert!(until(&mut sim, 60_000.0, |s| s.converged(&[0, 1])));
    go(&mut sim, 5_000.0);
    // Updates and creates fail for a while; the record write succeeds.
    sim.drive.inject(|r| matches!(r, HttpReq::Update { .. } | HttpReq::Create { .. }), 500, "backendError", 6);
    let b = sim.edit(0);
    // The writer dies as soon as its file has landed, so no later record announces it again.
    assert!(until(&mut sim, 120_000.0, |s| s.drive.injected.is_empty()));
    assert!(until(&mut sim, 60_000.0, |s| relay_of(s, &doc, 0x1000).2));
    sim.crash(0);
    assert!(until(&mut sim, 120_000.0, |s| has(s, 1, &b)), "the reader gave up on the record");
}

/// B8: a rate limit is not a lost permission, and one 404 is not a deleted document.
#[test]
fn b8_a_rate_limit_or_one_404_neither_demotes_nor_closes() {
    let (mut sim, doc) = world(3, false);
    sim.open(0, &doc);
    go(&mut sim, 2_000.0);
    for (status, body) in [(403, "userRateLimitExceeded"), (404, "notFound")] {
        sim.drive.inject(|r| matches!(r, HttpReq::Meta { .. }), status, body, 1);
        assert!(until(&mut sim, 40_000.0, |s| s.drive.injected.is_empty()));
        go(&mut sim, 500.0);
        assert!(sim.core(0).can_edit && sim.phase(0) != Phase::Closed, "{status} {:?}", sim.phase(0));
        go(&mut sim, 10_000.0);
    }
    let b = sim.edit(0);
    assert!(until(&mut sim, 60_000.0, |s| green(s, 0)) && has(&sim, 0, &b));
    // A document that is really gone still closes, and quickly.
    sim.drive.files.remove(&doc);
    assert!(until(&mut sim, 30_000.0, |s| s.phase(0) == Phase::Closed));
}

/// B7: a refused upload is retried with backoff, and says so.
#[test]
fn b7_a_refused_upload_backs_off() {
    let (mut sim, doc) = world(4, false);
    sim.open(0, &doc);
    go(&mut sim, 1_000.0);
    sim.drive.inject(|r| matches!(r, HttpReq::Put { .. }), 403, "storageQuotaExceeded", 1_000_000);
    sim.edit(0);
    let t = sim.now - T0;
    go(&mut sim, 600_000.0);
    let puts = sim.drive.count(0, "put", t, f64::MAX);
    assert!((2..=12).contains(&puts), "{puts} uploads in 10 minutes");
    assert!(!green(&sim, 0));
    sim.drive.injected.clear();
    assert!(until(&mut sim, 400_000.0, |s| green(s, 0)));
}

/// B19: neither the sync folder nor the reserved ids are asked for in a tight loop.
#[test]
fn b19_a_refused_folder_or_id_request_backs_off() {
    let (mut sim, doc) = world(5, false);
    sim.drive.inject(|r| matches!(r, HttpReq::SyncFolder | HttpReq::GenerateIds { .. }), 403, "insufficientPermissions", 1_000_000);
    sim.open(0, &doc);
    sim.edit(0);
    go(&mut sim, 60_000.0);
    let n = sim.drive.count(0, "folder", 0.0, f64::MAX) + sim.drive.count(0, "ids", 0.0, f64::MAX);
    assert!(n <= 20, "{n} requests in a minute");
}

/// B5: a document with 30 old installations still takes the 31st.
#[test]
fn b5_old_records_make_room_for_a_new_installation() {
    let mut sim = Sim::new(6);
    sim.page_clock = true;
    sim.block_all_p2p();
    let doc = sim.drive.create_doc(ANN, "Notes");
    for i in 0..30 {
        let d = sim.add_dev(ANN, 0x10_0000 + i * 0x1000, 0.0, crate::parts);
        sim.open(d, &doc);
        go(&mut sim, 1_000.0);
        sim.edit(d);
        assert!(until(&mut sim, 120_000.0, |s| green(s, d)), "installation {i}");
        sim.io(d, SyncIo::Lifecycle(Lifecycle::Leave));
        go(&mut sim, 3_000.0);
        sim.crash(d);
    }
    let d = sim.add_dev(ANN, 0x99_0000, 0.0, crate::parts);
    sim.open(d, &doc);
    go(&mut sim, 5_000.0);
    sim.edit(d);
    assert!(until(&mut sim, 120_000.0, |s| green(s, d)), "{:?}", sim.sync(d).status());
    assert_eq!(sim.devs[d].replica.doc.items.len(), 31);
    assert!(sim.drive.files[&doc].props.len() <= PROP_KEYS);
}

/// B11: the relay file changes once a day by the calendar, also when the page has just loaded.
#[test]
fn b11_epochs_follow_the_calendar_not_the_page_clock() {
    let (mut sim, doc) = world(7, false);
    sim.open(0, &doc);
    sim.edit(0);
    assert!(until(&mut sim, 60_000.0, |s| green(s, 0)));
    let (first, file, _) = relay_of(&sim, &doc, 0x1000);
    assert!(file.unwrap().written_at as f64 > T0 - 1.0, "the file is dated by the wall clock");
    sim.crash(0);
    sim.run(26.0 * 3_600_000.0);
    sim.open(0, &doc);
    sim.edit(0);
    assert!(until(&mut sim, 60_000.0, |s| green(s, 0)));
    let (second, _, _) = relay_of(&sim, &doc, 0x1000);
    assert_ne!(first.file_id, second.file_id);
    go(&mut sim, 30_000.0);
    assert!(!sim.drive.files.contains_key(&first.file_id), "the old epoch is removed");
}

/// B12: a download that failed leaves no job on the indicator.
#[test]
fn b12_a_failed_download_is_not_shown_as_a_running_merge() {
    let (mut sim, doc) = world(8, true);
    sim.open(0, &doc);
    sim.edit(0);
    assert!(until(&mut sim, 60_000.0, |s| green(s, 0)));
    sim.crash(0);
    sim.drive.files.get_mut(&doc).unwrap().props.clear(); // only the PDF is left
    sim.drive.inject(|r| matches!(r, HttpReq::Pdf { .. }), 500, "backendError", 1_000);
    sim.open(1, &doc);
    assert!(until(&mut sim, 60_000.0, |s| s.drive.count(1, "media", 0.0, f64::MAX) > 2));
    assert!(until(&mut sim, 1_500.0, |s| s.sync(1).status().export == ExportPhase::Idle), "{:?}", sim.sync(1).status());
    assert!(sim.sync(1).status().head_unknown);
}

/// B13: the PDF was replaced by another application: not saved, although an older revision had everything.
#[test]
fn b13_a_foreign_revision_is_not_green() {
    let (mut sim, doc) = world(9, false);
    sim.open(0, &doc);
    sim.edit(0);
    assert!(until(&mut sim, 60_000.0, |s| green(s, 0)));
    sim.drive.overwrite(&doc, b"%PDF-other", sim.now);
    assert!(until(&mut sim, 70_000.0, |s| s.core(0).head_unknown()));
    assert!(!green(&sim, 0), "the revision in Drive has none of our edits");
    // Reopened without a connection in that state: still not green.
    sim.crash(0);
    sim.devs[0].online = false;
    sim.open(0, &doc);
    go(&mut sim, 1_000.0);
    assert!(!green(&sim, 0));
    sim.set_online(0, true);
    assert!(until(&mut sim, 90_000.0, |s| green(s, 0)));
    assert!(pdf_parts(&sim.drive.files[&doc].bytes).is_some());
}

/// B14: a poll that left before our upload and arrives after it does not bring the old head back.
#[test]
fn b14_an_overtaken_poll_changes_nothing() {
    let (mut sim, doc) = world(10, false);
    sim.open(0, &doc);
    let old = {
        go(&mut sim, 1_000.0);
        sim.core(0).meta.clone().unwrap()
    };
    sim.edit(0);
    assert!(until(&mut sim, 60_000.0, |s| green(s, 0)));
    let puts = sim.drive.count(0, "put", 0.0, f64::MAX);
    // Every answer for a while is the one from before the upload.
    let core = &mut sim.sync(0).core;
    let head = core.head.clone();
    assert_ne!(head.as_deref(), Some(old.0.head.as_str()));
    core.poll = Some(u32::MAX);
    core.owners.insert(u32::MAX, SELF);
    sim.io(0, SyncIo::Http { id: u32::MAX, status: 200, etag: old.1.clone(), body: old.0.encode() });
    assert_eq!(sim.core(0).head, head);
    assert!(green(&sim, 0));
    go(&mut sim, 60_000.0);
    assert_eq!(sim.drive.count(0, "put", 0.0, f64::MAX), puts, "uploaded again for an old answer");
}

/// B15: a tab's second batch arrives before its first: the seal must not jump the gap.
#[test]
fn b15_the_seal_stops_at_a_gap() {
    let (mut sim, doc) = world(11, true);
    sim.open(0, &doc);
    sim.open(1, &doc);
    sim.edit(0);
    assert!(until(&mut sim, 60_000.0, |s| green(s, 0)));
    let mut other = SimReplica::new(&doc, ActorId::tab(0x1000, 7));
    other.load_snapshot(&sim.devs[0].replica.snapshot().unwrap(), PeerRef::Tab);
    let mut rng = Rng::new(1);
    let (one, two) = (other.edit(sim.now as u64, &mut rng), other.edit(sim.now as u64, &mut rng));
    sim.io(0, SyncIo::Tab(Frame::Batches(vec![two]).encode()));
    go(&mut sim, 20_000.0);
    assert_eq!(sim.core(0).stored.sealed.get(&other.author.actor), None);
    sim.io(0, SyncIo::Tab(Frame::Batches(vec![one.clone()]).encode()));
    assert!(until(&mut sim, 60_000.0, |s| s.core(0).stored.sealed.get(&other.author.actor) == Some(&2)));
    let (_, file, _) = relay_of(&sim, &doc, 0x1000);
    let relayed = file.unwrap().batches.contains(&one);
    assert!(relayed || sim.drive.count(0, "put", 0.0, f64::MAX) > 1, "the first batch went nowhere");
}

/// B4: the head is described, its batches never arrive by the relay (a crash lost the request for them).
#[test]
fn b4_a_described_revision_with_unknown_batches_is_downloaded() {
    let (mut sim, doc) = world(12, true);
    sim.open(0, &doc);
    let b = sim.edit(0);
    assert!(until(&mut sim, 60_000.0, |s| green(s, 0)));
    let vv = sim.devs[0].replica.doc.vv.clone();
    sim.crash(0);
    let (rec, _, _) = relay_of(&sim, &doc, 0x1000);
    // What device 1 had persisted when it died: the relay file counted as applied, the head described.
    let head = sim.drive.files[&doc].head_id();
    sim.devs[1].stored.apply(&SyncRecord::KnownExport { head, vv });
    sim.devs[1].stored.apply(&SyncRecord::RelayApplied { inst: 0x1000, gen: rec.gen, d16: rec.d16 });
    sim.open(1, &doc);
    assert!(until(&mut sim, 60_000.0, |s| has(s, 1, &b)), "the gap stays forever");
}

/// B21: a record naming any file of ours (every editor can write it) must not get that file deleted or written.
#[test]
fn b21_a_forged_record_cannot_delete_or_overwrite_files() {
    let (mut sim, doc) = world(13, true);
    let precious = sim.drive.create_doc(ANN, "Thesis");
    let before = sim.drive.files[&precious].bytes.clone();
    sim.open(0, &doc);
    sim.edit(0);
    assert!(until(&mut sim, 60_000.0, |s| green(s, 0)));
    for file_id in [precious.clone(), doc.clone()] {
        let forged = Record { gen: 1 << 40, nonce: 1, file_id, d16: d16(&[1; 32]), flags: String::new() };
        sim.drive.files.get_mut(&doc).unwrap().props.insert(rec_key(0x1000), forged.value());
        go(&mut sim, 30_000.0);
        sim.edit(0);
        go(&mut sim, 60_000.0);
        sim.edit(0);
        go(&mut sim, 60_000.0);
    }
    assert_eq!(sim.drive.files.get(&precious).map(|f| f.bytes.clone()), Some(before));
    assert!(sim.drive.files.contains_key(&doc) && pdf_parts(&sim.drive.files[&doc].bytes).is_some());
    assert!(green(&sim, 0));
}

/// B2: a reserved id that another tab has used for a document: the relay must not write into that document.
#[test]
fn b2_a_taken_id_is_never_written() {
    let (mut sim, doc) = world(14, false);
    // The next generated id already names a document.
    let probe = String::from_utf8(sim.drive.request(9, ANN, &HttpReq::GenerateIds { count: 1 }, T0).2).unwrap();
    let n: u64 = probe.trim_start_matches("gen").parse().unwrap();
    let taken: Vec<String> = (n + 1..n + 3).map(|i| format!("gen{i:0>28}")).collect();
    for id in &taken {
        let mut f = sim.drive.files[&doc].clone();
        f.bytes = b"%PDF-mine".to_vec();
        sim.drive.files.insert(id.clone(), f);
    }
    sim.open(0, &doc);
    sim.edit(0);
    assert!(until(&mut sim, 120_000.0, |s| green(s, 0)));
    for id in &taken {
        assert_eq!(sim.drive.files[id].bytes, b"%PDF-mine");
    }
}

/// B10: a request of a tab that died arrives after its successor has written: the newer file stays.
#[test]
fn b10_a_late_write_of_a_dead_tab_does_not_replace_newer_bytes() {
    for seed in 0..10 {
        let (mut sim, doc) = world(100 + seed, true);
        sim.open(0, &doc);
        sim.edit(0);
        assert!(until(&mut sim, 60_000.0, |s| green(s, 0)));
        // The next file upload is stuck in the network for 20 s; the tab dies meanwhile.
        sim.latency_scale = 60.0;
        sim.edit(0);
        sim.crash_on(0, |e| matches!(e, SyncEffect::Http { req: HttpReq::Update { .. } | HttpReq::Create { .. }, .. }), true);
        assert!(until(&mut sim, 60_000.0, |s| s.devs[0].sync.is_none()));
        sim.latency_scale = 1.0;
        sim.open(0, &doc);
        go(&mut sim, 2_000.0);
        let b = sim.edit(0);
        assert!(until(&mut sim, 60_000.0, |s| s.sync(0).status().unsealed_local == 0));
        sim.crash(0);
        go(&mut sim, 60_000.0);
        assert!(relay_of(&sim, &doc, 0x1000).2, "seed {seed}: the record names bytes that are no longer there");
        sim.open(1, &doc);
        assert!(until(&mut sim, 60_000.0, |s| has(s, 1, &b)), "seed {seed}");
    }
}

/// B6: an image added on one device appears on the other, and no PDF written there drops it.
#[test]
fn b6_images_reach_open_devices_and_are_never_dropped_from_the_pdf() {
    for (seed, author) in [(1, 0), (2, 1), (3, 0), (4, 1)] {
        let (mut sim, doc) = world(200 + seed, true);
        sim.open(0, &doc);
        sim.open(1, &doc);
        sim.edit(0);
        sim.edit(1);
        assert!(until(&mut sim, 60_000.0, |s| green(s, 0) && green(s, 1)));
        sim.edit_with(author, SimReplica::image);
        // The other device keeps writing: it is the one that would export without the image.
        for _ in 0..6 {
            go(&mut sim, 1_500.0);
            sim.edit(1 - author);
        }
        let mut seen = false;
        assert!(until(&mut sim, 90_000.0, |s| {
            let held = pdf_parts(&s.drive.files[&doc].bytes).map_or(0, |p| p.0.len());
            assert!(!(seen && held == 0), "the image was removed from the PDF");
            seen |= held > 0;
            s.devs[1 - author].replica.missing_assets().is_empty() && s.converged(&[0, 1]) && green(s, 0) && green(s, 1)
        }), "seed {seed}: missing {}", sim.devs[1 - author].replica.missing_assets().len());
        assert!(seen);
    }
}

/// B22: a red dot from a failed upload goes away when another device's PDF has everything.
#[test]
fn b22_a_failure_another_device_made_up_for_is_not_an_error() {
    let (mut sim, doc) = world(15, true);
    sim.open(0, &doc);
    sim.open(1, &doc);
    sim.edit(0);
    sim.edit(1);
    assert!(until(&mut sim, 60_000.0, |s| green(s, 0) && green(s, 1)));
    sim.edit(0);
    sim.drive.inject(|r| matches!(r, HttpReq::Put { .. }), 500, "backendError", 4);
    assert!(until(&mut sim, 60_000.0, |s| matches!(s.sync(0).status().export, ExportPhase::Failed { .. })));
    // Device 1 delivers instead.
    let vv = sim.devs[0].replica.doc.vv.clone();
    sim.drive.injected.clear();
    let (bytes, now) = (pdf_of(&sim.devs[0].replica), sim.now);
    sim.drive.overwrite(&doc, &bytes, now);
    let head = sim.drive.files[&doc].head_id();
    let core = &mut sim.sync(0).core;
    core.persist(SyncRecord::KnownExport { head: head.clone(), vv });
    core.see_head(&head);
    sim.tick(0);
    assert!(green(&sim, 0), "{:?}", sim.sync(0).status());
}

/// B23: the connection comes back while another tab leads: this tab is not "receiving changes" forever.
#[test]
fn b23_a_follower_does_not_catch_up_forever() {
    let (mut sim, doc) = world(16, false);
    let tab = sim.add_sibling(0);
    sim.open(0, &doc);
    go(&mut sim, 1_000.0);
    sim.open(tab, &doc);
    go(&mut sim, 1_000.0);
    // The first tab leaves, the second leads and polls; then the first one is back as a follower.
    sim.crash(0);
    go(&mut sim, 3_000.0);
    sim.open(0, &doc);
    go(&mut sim, 1_000.0);
    sim.io(tab, SyncIo::Lifecycle(Lifecycle::Hidden));
    go(&mut sim, 70_000.0); // suspended: the other tab takes over
    sim.io(tab, SyncIo::Lifecycle(Lifecycle::Visible));
    for d in [0, tab] {
        sim.set_online(d, false);
    }
    go(&mut sim, 1_000.0);
    for d in [0, tab] {
        sim.set_online(d, true);
    }
    go(&mut sim, 30_000.0);
    assert!(sim.phase(tab) != Phase::CatchingUp && sim.phase(0) != Phase::CatchingUp);
}

/// Back online: the first upload leaves at once, not after the backoff the offline period built up.
#[test]
fn reconnecting_does_not_wait_for_an_old_backoff() {
    let (mut sim, doc) = world(17, false);
    sim.open(0, &doc);
    sim.edit(0);
    assert!(until(&mut sim, 60_000.0, |s| green(s, 0)));
    sim.drive.inject(|_| true, 503, "backendError", 1_000_000);
    sim.edit(0);
    go(&mut sim, 600_000.0);
    sim.drive.injected.clear();
    sim.set_online(0, false);
    go(&mut sim, 100.0);
    sim.set_online(0, true);
    let t = sim.now;
    assert!(until(&mut sim, 60_000.0, |s| s.sync(0).status().unsealed_local == 0));
    assert!(sim.now - t < 3_000.0, "strokes after {} ms", sim.now - t);
    assert!(until(&mut sim, 60_000.0, |s| green(s, 0)));
    assert!(sim.now - t < 8_000.0, "PDF after {} ms", sim.now - t);
}

/// B24: the relay describes a PDF whose strokes have not arrived. Our export must not replace it without them.
#[test]
fn b24_an_export_never_replaces_strokes_it_does_not_have() {
    let (mut sim, doc) = world(18, true);
    sim.open(0, &doc);
    sim.open(1, &doc);
    sim.edit(0);
    sim.edit(1);
    assert!(until(&mut sim, 60_000.0, |s| s.converged(&[0, 1]) && green(s, 0) && green(s, 1)));
    sim.crash(1);
    let b = sim.edit(0);
    assert!(until(&mut sim, 60_000.0, |s| green(s, 0)));
    let (vv, head) = (sim.devs[0].replica.doc.vv.clone(), sim.drive.files[&doc].head_id());
    sim.crash(0);
    // Device 1 knows what that revision holds, but reading the relay file fails.
    sim.devs[1].stored.apply(&SyncRecord::KnownExport { head, vv });
    sim.drive.inject(|r| matches!(r, HttpReq::Media { .. }), 500, "backendError", 1_000);
    sim.open(1, &doc);
    sim.edit(1);
    assert!(until(&mut sim, 240_000.0, |s| {
        let now = pdf_parts(&s.drive.files[&doc].bytes).unwrap().1.version_vector().unwrap();
        assert!(now.contains(b.header().unwrap().0, 2), "the PDF lost the other device's strokes");
        green(s, 1)
    }), "{:?}", sim.sync(1).status());
}

/// B27: hidden for a minute without a connection, then visible again. The goodbye that was never sent must not be
/// sent now: it told the others we had left and stopped our relay file for the rest of the session.
#[test]
fn b27_a_goodbye_that_was_not_sent_dies_when_the_tab_is_visible_again() {
    for offline in [true, false] {
        let (mut sim, doc) = world(19, true);
        sim.block_all_p2p();
        sim.open(0, &doc);
        sim.open(1, &doc);
        sim.edit(0);
        assert!(until(&mut sim, 60_000.0, |s| green(s, 0) && s.converged(&[0, 1])));
        sim.io(0, SyncIo::Lifecycle(Lifecycle::Hidden));
        go(&mut sim, 30_000.0);
        if offline {
            sim.set_online(0, false);
        }
        // Without `offline`: visible again while the goodbye is being written.
        let suspended = |s: &mut Sim| s.phase(0) == Phase::Suspended;
        assert!(offline || until(&mut sim, 60_000.0, suspended));
        go(&mut sim, if offline { 60_000.0 } else { 100.0 });
        sim.set_online(0, true);
        sim.io(0, SyncIo::Lifecycle(Lifecycle::Visible));
        go(&mut sim, 5_000.0);
        for _ in 0..3 {
            sim.edit(0);
            assert!(until(&mut sim, 60_000.0, |s| s.sync(0).status().unsealed_local == 0), "offline {offline}: the strokes stay out of the relay");
        }
        let flags = Record::parse(&sim.drive.files[&doc].props[&record_key(sim.devs[0].inst)]).unwrap().flags;
        assert!(!flags.contains('l'), "offline {offline}: {flags}");
        assert!(until(&mut sim, 60_000.0, |s| s.converged(&[0, 1]) && green(s, 0)));
    }
}

/// B29: Drive does not know the new revision yet, and its lagging replica would serve the old content instead. What the
/// old one holds must not be taken for what the new one holds: the dot would be green over somebody else's file.
#[test]
fn b29_old_content_is_not_recorded_as_a_new_revision() {
    let (mut sim, doc) = world(21, false);
    sim.open(0, &doc);
    sim.edit(0);
    assert!(until(&mut sim, 60_000.0, |s| green(s, 0)));
    let old = sim.drive.files[&doc].bytes.clone();
    sim.drive.overwrite(&doc, b"%PDF-other app", sim.now);
    let head = sim.drive.files[&doc].head_id();
    sim.drive.inject(|r| matches!(r, HttpReq::Pdf { rev, .. } if !rev.is_empty()), 404, "revisionNotFound", 2);
    let body: &'static [u8] = Box::leak(old.into_boxed_slice());
    sim.drive.lagging = Some(body);
    for _ in 0..200 {
        go(&mut sim, 500.0);
        let now = &sim.drive.files[&doc];
        assert!(now.head_id() != head || !green(&sim, 0) || sim.core(0).head.as_ref() != Some(&head), "green over a file without our strokes");
        if now.head_id() != head {
            break;
        }
    }
    assert_ne!(sim.drive.files[&doc].head_id(), head, "our strokes are written again");
    assert!(until(&mut sim, 60_000.0, |s| green(s, 0)));
}

/// B28: a new relay file is planned while the list of old files is on its way: the file our record in Drive still
/// names must stay until the record names the new one.
#[test]
fn b28_the_file_a_record_names_is_never_swept() {
    let (mut sim, doc) = world(20, false);
    sim.page_clock = true;
    sim.open(0, &doc);
    let key = rec_key(sim.devs[0].inst);
    sim.edit(0);
    assert!(until(&mut sim, 60_000.0, |s| s.sync(0).status().unsealed_local == 0));
    for day in 0..40 {
        // The next day's file is planned around the time of the sweep, and the record cannot be written for a while.
        go(&mut sim, 6_000.0 + day as f64 * 100.0);
        sim.devs[0].skew += 86_400_000.0;
        sim.drive.inject(|r| matches!(r, HttpReq::Props { .. }), 503, "backendError", 3);
        sim.edit(0);
        for i in 0.. {
            go(&mut sim, 50.0);
            let file = Record::parse(&sim.drive.files[&doc].props[&key]).unwrap().file_id;
            assert!(sim.drive.files.contains_key(&file), "day {day}: the record names a deleted file");
            if sim.sync(0).status().unsealed_local == 0 {
                break;
            }
            assert!(i < 2_000);
        }
    }
    go(&mut sim, 30_000.0);
    let relays = sim.drive.files.values().filter(|f| f.app.get("ihn6Kind").is_some_and(|k| k == "relay")).count();
    assert_eq!(relays, 1, "old files stay");
}

/// B30: what a sibling tab writes after our last relay write is relayed too (its batches do not pass `local_batch`).
#[test]
fn b30_a_later_edit_of_a_sibling_tab_is_sealed() {
    let (mut sim, doc) = world(22, false);
    let tab = sim.add_sibling(0);
    sim.open(0, &doc);
    sim.open(tab, &doc);
    sim.edit(0);
    assert!(until(&mut sim, 60_000.0, |s| green(s, 0) && s.sync(0).status().unsealed_local == 0));
    go(&mut sim, 60_000.0);
    // A finished PDF would write the relay file by itself.
    sim.drive.inject(|r| matches!(r, HttpReq::Put { .. }), 503, "backendError", 1_000_000);
    for _ in 0..3 {
        sim.edit(tab);
        assert!(until(&mut sim, 60_000.0, |s| s.converged(&[0, tab]) && s.sync(0).status().unsealed_local == 0), "the sibling's strokes stay out of the relay");
        go(&mut sim, 60_000.0);
    }
}

/// B31: the relay state is lost and the journal no longer has the batches the PDF covers: they are in Drive, so they
/// do not count as unsealed for ever, and the relay file is not written again and again.
#[test]
fn b31_batches_only_the_pdf_has_are_sealed() {
    let (mut sim, doc) = world(23, false);
    sim.open(0, &doc);
    for _ in 0..4 {
        sim.edit(0);
    }
    assert!(until(&mut sim, 60_000.0, |s| green(s, 0) && s.sync(0).status().unsealed_local == 0));
    sim.crash(0);
    sim.devs[0].replica.journal.clear();
    sim.devs[0].stored.sealed.clear();
    sim.open(0, &doc);
    assert!(until(&mut sim, 60_000.0, |s| green(s, 0)));
    let t = sim.now - T0;
    go(&mut sim, 600_000.0);
    assert_eq!(sim.drive.log.iter().filter(|l| l.at >= t && matches!(l.kind, "update" | "create" | "props")).count(), 0, "the relay file is written for nothing");
}

/// B25: a number of this installation is gone for good (its row was lost, or its tab died before a sibling had it).
/// What follows it is relayed once, not for as long as the document is open. (In company the file is refreshed every
/// half minute anyway. Found by review R2.)
#[test]
fn b25_a_lost_number_does_not_keep_the_relay_writing() {
    for two in [false, true] {
        let (mut sim, doc) = world(11, true);
        sim.open(0, &doc);
        if two {
            sim.open(1, &doc);
        }
        sim.edit(0);
        assert!(until(&mut sim, 60_000.0, |s| green(s, 0)));
        let mut other = SimReplica::new(&doc, ActorId::tab(0x1000, 7));
        other.load_snapshot(&sim.devs[0].replica.snapshot().unwrap(), PeerRef::Tab);
        let mut rng = Rng::new(1);
        let (_lost, kept) = (other.edit(sim.now as u64, &mut rng), other.edit(sim.now as u64, &mut rng));
        sim.io(0, SyncIo::Tab(Frame::Batches(vec![kept]).encode()));
        go(&mut sim, 120_000.0);
        let at = sim.now - T0;
        go(&mut sim, 600_000.0);
        let writes: usize = ["update", "create", "put"].iter().map(|k| sim.drive.count(0, k, at, f64::MAX)).sum();
        assert!(green(&sim, 0) && writes <= 20, "two {two}: {writes} writes in 10 quiet minutes");
        assert!(!two || sim.converged(&[0, 1]));
    }
}

/// B33: a reader gets the content of a lagging replica for the newest revision. It is read again: readers have no other
/// way to notice that strokes are missing.
#[test]
fn b33_a_reader_is_not_left_with_an_older_revision() {
    for first in [false, true] {
        let (mut sim, doc) = world(25, false);
        let original: &'static [u8] = Box::leak(sim.drive.files[&doc].bytes.clone().into_boxed_slice());
        sim.drive.share(&doc, "eve@x", false);
        let eve = sim.add_dev("eve@x", 0x9000, 0.0, crate::parts);
        sim.open(0, &doc);
        sim.edit(0);
        assert!(until(&mut sim, 60_000.0, |s| green(s, 0)));
        let old: &'static [u8] = Box::leak(sim.drive.files[&doc].bytes.clone().into_boxed_slice());
        sim.edit(0);
        assert!(until(&mut sim, 60_000.0, |s| green(s, 0)));
        // The writer's relay file is gone, only the PDF is left.
        sim.crash(0);
        sim.drive.files.get_mut(&doc).unwrap().props.clear();
        sim.drive.lagging = Some(if first { original } else { old });
        sim.open(eve, &doc);
        go(&mut sim, 5_000.0);
        sim.drive.lagging = None;
        assert!(until(&mut sim, 120_000.0, |s| s.converged(&[0, eve])), "the reader keeps the old state for ever");
    }
}

/// B32: the PDF has batches above a gap, which a description on the wire cannot say. Nobody may replace it believing to
/// have everything.
#[test]
fn b32_a_revision_with_a_gap_is_read_before_it_is_replaced() {
    let (mut sim, doc) = world(26, true);
    sim.block_all_p2p();
    sim.open(0, &doc);
    sim.open(1, &doc);
    sim.edit(1);
    assert!(until(&mut sim, 60_000.0, |s| s.converged(&[0, 1]) && green(s, 0) && green(s, 1)));
    sim.crash(1);
    // Device 0 has the third batch of device 1 but not its second (which waits on that device).
    let batches: Vec<EncodedBatch> = (0..2).map(|_| { let mut rng = Rng::new(3); sim.devs[1].replica.edit(T0 as u64 + 90_000, &mut rng) }).collect();
    sim.devs[0].replica.receive(&batches[1..], PeerRef::Relay(9));
    let actor = batches[1].header().unwrap().0;
    sim.edit(0);
    assert!(until(&mut sim, 60_000.0, |s| green(s, 0)));
    let holds = |s: &Sim| pdf_parts(&s.drive.files[&doc].bytes).unwrap().1.version_vector().unwrap();
    assert!(holds(&sim).contains(actor, 3) && !holds(&sim).contains(actor, 2));
    // Another device has neither and writes while device 0 is there to describe that revision.
    let other = sim.add_dev("bob@x", 0x7000, 0.0, crate::parts);
    sim.open(other, &doc);
    sim.edit(other);
    assert!(until(&mut sim, 120_000.0, |s| {
        assert!(holds(s).contains(actor, 3), "the PDF lost a stroke");
        green(s, other)
    }));
}

/// B34 (review R2): a gap in a browser with two tabs. Both turn green.
#[test]
fn b34_a_gap_leaves_every_tab_green() {
    let (mut sim, doc) = world(31, false);
    let tab = sim.add_sibling(0);
    sim.open(0, &doc);
    go(&mut sim, 1000.0);
    sim.open(tab, &doc);
    sim.edit(0);
    assert!(until(&mut sim, 60_000.0, |s| green(s, 0) && green(s, tab)));
    let mut other = SimReplica::new(&doc, ActorId::tab(0x1000, 7));
    other.load_snapshot(&sim.devs[0].replica.snapshot().unwrap(), PeerRef::Tab);
    let mut rng = Rng::new(1);
    let (_lost, kept) = (other.edit(sim.now as u64, &mut rng), other.edit(sim.now as u64, &mut rng));
    for d in [0, tab] {
        sim.io(d, SyncIo::Tab(Frame::Batches(vec![kept.clone()]).encode()));
    }
    go(&mut sim, 120_000.0);
    sim.edit(tab);
    go(&mut sim, 120_000.0);
    assert!(green(&sim, 0), "leader");
    assert!(green(&sim, tab), "sibling");
}

/// B35 (review N3): the other device died a moment ago, so its record still counts as present. Leaving then has to write
/// the PDF: nobody else will.
#[test]
fn b35_leaving_beside_a_dead_device_writes_the_pdf() {
    let (mut sim, doc) = world(35, true);
    sim.open(0, &doc);
    sim.edit(0);
    assert!(until(&mut sim, 60_000.0, |s| green(s, 0)));
    sim.crash(0);
    sim.open(1, &doc);
    go(&mut sim, 8_000.0);
    assert!(sim.sync(1).core.mode == Mode::Company, "the test needs the dead device to count as present");
    sim.edit(1);
    go(&mut sim, 300.0);
    sim.io(1, SyncIo::Lifecycle(Lifecycle::Leave));
    go(&mut sim, 30_000.0);
    let vv = pdf_parts(&sim.drive.files[&doc].bytes).unwrap().1.version_vector().unwrap();
    assert!(vv.covers(sim.devs[1].replica.version_vector()), "Drive's PDF stays old");
}

/// Beside a device that is connected, leaving costs no upload of its own.
#[test]
fn b35_leaving_beside_a_connected_device_leaves_the_pdf_to_it() {
    let (mut sim, doc) = world(36, true);
    sim.allow_p2p();
    sim.open(0, &doc);
    sim.open(1, &doc);
    sim.edit(0);
    assert!(until(&mut sim, 60_000.0, |s| s.converged(&[0, 1]) && green(s, 0) && green(s, 1)));
    assert!(until(&mut sim, 60_000.0, |s| !s.sync(1).core.open_peers().is_empty()));
    let at = sim.now - T0;
    sim.edit(1);
    go(&mut sim, 1_000.0);
    sim.io(1, SyncIo::Lifecycle(Lifecycle::Leave));
    let holds = |s: &Sim| pdf_parts(&s.drive.files[&doc].bytes).unwrap().1.version_vector().unwrap();
    assert!(until(&mut sim, 60_000.0, |s| holds(s).covers(s.devs[1].replica.version_vector())));
    assert_eq!(sim.drive.count(1, "put", at, f64::MAX), 0);
}

/// B36: a tab hands the connection over while its relay write is on the way. The late answer must not undo what the tab
/// that took over has told it since (chaos seed 1516873: that tab stayed unsaved for ever).
#[test]
fn b36_a_late_relay_answer_does_not_unsave_a_follower() {
    for seed in 0..12 {
        let (mut sim, doc) = world(400 + seed, false);
        let tab = sim.add_sibling(0);
        sim.open(0, &doc);
        go(&mut sim, 1_000.0);
        sim.open(tab, &doc);
        sim.edit(0);
        assert!(until(&mut sim, 60_000.0, |s| green(s, 0) && green(s, tab)));
        sim.edit(0);
        sim.drive.faults.slow = 1.0;
        go(&mut sim, 2_500.0);
        sim.drive.faults.slow = 0.0;
        sim.io(0, SyncIo::Locks(LockEvent::Net { held: false }));
        sim.io(tab, SyncIo::Locks(LockEvent::Net { held: true }));
        sim.edit(0);
        sim.edit(tab);
        go(&mut sim, 60_000.0);
        assert!(until(&mut sim, 60_000.0, |s| green(s, tab)));
        assert!(green(&sim, 0), "seed {seed}: the tab that handed over looks unsaved");
    }
}

/// B38: device 1 builds a PDF while it still lacks device 0's new image; device 0's PDF with the image lands
/// before device 1 looks at the head. Device 1 must not replace it by its own one without the image.
#[test]
fn b38_a_pdf_without_an_image_does_not_replace_one_that_has_it() {
    a_newer_pdf_with(SimReplica::image);
}
/// B39: the same with the snapshot of a version.
#[test]
fn b39_a_pdf_without_a_snapshot_does_not_replace_one_that_has_it() {
    a_newer_pdf_with(SimReplica::version);
}
fn a_newer_pdf_with(what: fn(&mut SimReplica, u64, &mut Rng) -> EncodedBatch) {
    for leaves in [false, true] {
        let (mut sim, doc) = world(63, true);
        if !leaves {
            sim.allow_p2p();
        }
        sim.open(0, &doc);
        sim.open(1, &doc);
        sim.edit(0);
        assert!(until(&mut sim, 90_000.0, |s| s.converged(&[0, 1]) && green(s, 0) && green(s, 1)));
        go(&mut sim, 5_000.0);
        // The image; its PDF is slow (a large document on a slow line).
        let b = {
            let wall = sim.now as u64;
            let mut rng = Rng::new(9);
            let b = what(&mut sim.devs[0].replica, wall, &mut rng);
            sim.devs[0].sync.as_mut().unwrap().local_batch(&b);
            sim.tick(0);
            b
        };
        let image = attached(&sim.devs[0].replica.doc)[0];
        let (mut one, mut zero, mut left) = (None, None, false);
        let mut released = false;
        let mut end = sim.now + 400_000.0;
        let has = |s: &Sim| pdf_parts(&s.drive.files[&doc].bytes).unwrap().0.contains(&image);
        while sim.now < end {
            sim.run(10.0);
            for (d, slot) in [(0, &mut zero), (1, &mut one)] {
                let dev = &mut sim.devs[d];
                let Some(sync) = dev.sync.as_mut() else { continue };
                if released { continue }
                if let Some(job) = sync.core.export.build.take() {
                    *slot = Some((job, pdf_of(&dev.replica), dev.replica.doc.vv.clone()));
                }
            }
            serve(&mut sim);
            if released { continue }
            if !left && sim.devs[1].replica.doc.vv.contains(b.header().unwrap().0, b.header().unwrap().1) {
                left = true;
                sim.edit(1);
                if leaves {
                    sim.io(1, SyncIo::Lifecycle(Lifecycle::Leave));
                }
            }
            // Device 0's build is ready once device 1 has started its own.
            if one.is_some() {
                if let Some((job, pdf, vv)) = zero.take() {
                    sim.devs[0].sync.as_mut().unwrap().core.export.built = Some((job, Some((crate::PdfFile::Bytes(pdf), vv))));
                    sim.tick(0);
                }
            }
            if has(&sim) && one.is_some() {
                let head = sim.drive.files[&doc].head_id();
                if sim.devs[1].sync.as_ref().unwrap().core.known(&head).is_some() {
                    let (job, pdf, vv) = one.take().unwrap();
                    assert!(sim.devs[1].replica.missing_attached().contains(&image));
                    sim.io(0, SyncIo::Lifecycle(Lifecycle::Leave));
                    sim.devs[1].sync.as_mut().unwrap().core.export.built = Some((job, Some((crate::PdfFile::Bytes(pdf), vv))));
                    sim.tick(1);
                    released = true;
                    end = sim.now + 200_000.0;
                }
            }
        }
        let lost = released && !has(&sim);
        sim.open(0, &doc);
        go(&mut sim, 120_000.0);
        assert!(!lost, "leaves {leaves}: the image is not in Drive any more");
    }
}

fn pdf_has(sim: &Sim, doc: &str, h: &Hash) -> bool { pdf_parts(&sim.drive.files[doc].bytes).is_some_and(|p| p.0.contains(h)) }
fn puts(sim: &Sim) -> usize { sim.drive.log.iter().filter(|l| l.kind == "put" && l.status == 200).count() }

/// B40: the snapshot of a version travels only in the PDF, and the device that has it need not be the one that writes
/// the PDF. It brings it there, and is not green before; the other device's PDF without it is not the last word.
#[test]
fn b40_the_snapshot_of_a_version_reaches_the_pdf() {
    for (keeper, silent, reopened) in [(0, false, false), (1, false, false), (0, true, false), (1, true, false), (0, false, true), (1, false, true)] {
        let (mut sim, doc) = world(41, true);
        sim.drive.silent = silent.then_some(1 - keeper);
        sim.open(0, &doc);
        sim.open(1, &doc);
        sim.edit(0);
        sim.edit(1);
        assert!(until(&mut sim, 120_000.0, |s| s.converged(&[0, 1]) && green(s, 0) && green(s, 1)));
        let before = puts(&sim);
        sim.edit_with(keeper, SimReplica::version);
        let snapshot = attached(&sim.devs[keeper].replica.doc)[0];
        if reopened {
            // The other device writes a PDF without it meanwhile.
            assert!(until(&mut sim, 60_000.0, |s| s.converged(&[0, 1])));
            sim.crash(keeper);
            sim.edit(1 - keeper);
            assert!(until(&mut sim, 200_000.0, |s| green(s, 1 - keeper)));
            assert!(!pdf_has(&sim, &doc, &snapshot));
            sim.open(keeper, &doc);
            go(&mut sim, 1_500.0);
        }
        assert!(until(&mut sim, 200_000.0, |s| {
            assert!(!green(s, keeper) || pdf_has(s, &doc, &snapshot), "keeper {keeper}, silent {silent}: green without the snapshot in Drive");
            green(s, 0) && green(s, 1) && pdf_has(s, &doc, &snapshot)
        }), "keeper {keeper}, silent {silent}: the snapshot is not in Drive");
        // Both go on writing: it stays.
        for d in [0, 1, 0, 1] {
            sim.edit(d);
            go(&mut sim, 40_000.0);
            assert!(pdf_has(&sim, &doc, &snapshot));
        }
        assert!(puts(&sim) - before <= 10, "{} uploads", puts(&sim) - before);
    }
}

/// B41: an older writer does not say what its PDFs lack. Several came without the image, the next one has it. It is
/// read before it is replaced, however often the image was looked for in vain.
#[test]
fn b41_a_pdf_of_an_older_writer_is_read_before_it_is_replaced() {
    let (mut sim, doc) = world(43, true);
    sim.drive.silent = Some(0);
    sim.open(0, &doc);
    sim.open(1, &doc);
    sim.edit(0);
    assert!(until(&mut sim, 120_000.0, |s| s.converged(&[0, 1]) && green(s, 0) && green(s, 1)));
    sim.edit_with(0, SimReplica::image);
    let image = attached(&sim.devs[0].replica.doc)[0];
    sim.devs[0].replica.assets.clear(); // it cannot be read right now
    for _ in 0..6 {
        sim.edit(0);
        go(&mut sim, 200_000.0);
    }
    assert!(!pdf_has(&sim, &doc, &image) && !sim.devs[1].replica.missing_visible().is_empty());
    let reads = |s: &Sim| s.drive.log.iter().filter(|l| l.kind == "media" && l.dev == 1).count();
    sim.devs[0].replica.assets.insert(image, 1);
    sim.edit(0);
    let before = reads(&sim);
    assert!(until(&mut sim, 400_000.0, |s| pdf_has(s, &doc, &image)));
    let head = sim.drive.files[&doc].head_id();
    assert!(until(&mut sim, 20_000.0, |s| s.core(1).head.as_ref() == Some(&head) && s.core(1).known(&head).is_some()), "described by its writer");
    sim.crash(0);
    sim.edit(1);
    go(&mut sim, 400_000.0);
    assert!(green(&sim, 1) && pdf_has(&sim, &doc, &image), "the only copy of the image was replaced; reads {}", reads(&sim) - before);
}

/// B42 (seed 1945388): two revisions of the same document state, only the newer one has the image. A reader asks for
/// it and a lagging replica answers with the older one: the version vector does not tell them apart.
#[test]
fn b42_a_reader_gets_the_image_of_the_newer_of_two_equal_revisions() {
    let (mut sim, doc) = world(44, true);
    sim.drive.share(&doc, "eve@x", false);
    let eve = sim.add_dev("eve@x", 0x9000, 0.0, crate::parts);
    sim.open(0, &doc);
    sim.open(1, &doc);
    sim.edit(0);
    assert!(until(&mut sim, 120_000.0, |s| s.converged(&[0, 1]) && green(s, 0) && green(s, 1)));
    let b = sim.edit_with(0, SimReplica::image);
    let image = sim.devs[0].replica.images()[0];
    assert!(until(&mut sim, 60_000.0, |s| has(s, 1, &b)));
    sim.crash(0);
    let vv = |s: &Sim| pdf_parts(&s.drive.files[&doc].bytes).unwrap().1.version_vector().unwrap();
    assert!(!pdf_has(&sim, &doc, &image));
    assert!(until(&mut sim, 300_000.0, |s| vv(s).covers(&s.devs[1].replica.doc.vv)));
    let old: &'static [u8] = Box::leak(sim.drive.files[&doc].bytes.clone().into_boxed_slice());
    sim.open(0, &doc);
    assert!(until(&mut sim, 200_000.0, |s| pdf_has(s, &doc, &image)));
    go(&mut sim, 5_000.0);
    sim.drive.lagging = Some(old);
    sim.open(eve, &doc);
    go(&mut sim, 12_000.0);
    sim.drive.lagging = None;
    assert!(until(&mut sim, 120_000.0, |s| s.converged(&[0, eve]) && s.devs[eve].replica.missing_visible().is_empty()), "the reader never sees the image");
}

/// B43 (seed 2001702): the document is reopened without a connection. Another tab of the browser had learnt that the PDF
/// has all strokes, nobody here has read what its writer says about images and snapshots. The dot is green offline too
/// when nothing is pending (`save_state::derive`), so "not asked yet" must count as pending.
#[test]
fn b43_reopened_offline_is_not_green_on_strokes_alone() {
    let (mut sim, doc) = world(45, true);
    sim.open(0, &doc);
    sim.open(1, &doc);
    sim.edit(0);
    assert!(until(&mut sim, 120_000.0, |s| s.converged(&[0, 1]) && green(s, 0) && green(s, 1)));
    sim.edit_with(0, SimReplica::version);
    let snapshot = attached(&sim.devs[0].replica.doc)[0];
    assert!(until(&mut sim, 60_000.0, |s| s.converged(&[0, 1])));
    sim.crash(0);
    let vv = |s: &Sim| pdf_parts(&s.drive.files[&doc].bytes).unwrap().1.version_vector().unwrap();
    assert!(until(&mut sim, 300_000.0, |s| vv(s).covers(&s.devs[1].replica.doc.vv)));
    assert!(!pdf_has(&sim, &doc, &snapshot));
    let (head, vv) = (sim.drive.files[&doc].head_id(), vv(&sim));
    let dev = &mut sim.devs[0];
    dev.stored.apply(&SyncRecord::KnownExport { head, vv });
    dev.stored.apply(&SyncRecord::Flags { relay_pending: None, export_pending: Some(false), created: None });
    dev.online = false;
    sim.open(0, &doc);
    for _ in 0..300 {
        go(&mut sim, 100.0);
        assert!(!green(&sim, 0), "green offline, the snapshot is only here");
    }
    sim.set_online(0, true);
    assert!(until(&mut sim, 200_000.0, |s| {
        assert!(!green(s, 0) || pdf_has(s, &doc, &snapshot));
        green(s, 0)
    }));
}

/// B44 (seed 2064772): the leading tab knows a new head but not its contents, the other tab knows the contents. The
/// leader's "I do not know" is not "nothing is missing".
#[test]
fn b44_a_leader_that_does_not_know_the_head_makes_no_tab_green() {
    let (mut sim, doc) = world(46, false);
    let tab = sim.add_sibling(0);
    sim.open(0, &doc);
    go(&mut sim, 1_000.0);
    sim.open(tab, &doc);
    sim.edit_with(0, SimReplica::version);
    let snapshot = attached(&sim.devs[0].replica.doc)[0];
    assert!(until(&mut sim, 120_000.0, |s| s.converged(&[0, tab]) && green(s, 0) && green(s, tab) && pdf_has(s, &doc, &snapshot)));
    // Another device replaces the PDF by one without the snapshot.
    let held = std::mem::take(&mut sim.devs[0].replica.assets);
    let (bytes, now, vv) = (pdf_of(&sim.devs[0].replica), sim.now, sim.devs[0].replica.doc.vv.clone());
    sim.devs[0].replica.assets = held;
    sim.drive.overwrite(&doc, &bytes, now);
    let app = &mut sim.drive.files.get_mut(&doc).unwrap().app;
    let said = format!("{}:{}", &app["ihn6_vv"][..8], crate::export::hist_tag(&snapshot));
    app.insert(crate::export::HIST_KEY.into(), said);
    let head = sim.drive.files[&doc].head_id();
    let core = &mut sim.sync(tab).core;
    core.persist(SyncRecord::KnownExport { head: head.clone(), vv });
    core.see_head(&head);
    sim.sync(0).core.see_head(&head);
    sim.tick(tab);
    sim.tick(0);
    assert!(until(&mut sim, 300_000.0, |s| {
        assert!(!green(s, tab) || pdf_has(s, &doc, &snapshot), "green, the snapshot is not in Drive");
        green(s, 0) && green(s, tab) && pdf_has(s, &doc, &snapshot)
    }));
}

/// B45 (seed 2107724): a tab uploads, is hidden and hands over; the other tab writes the next PDF. Then the answer to the
/// first upload arrives. The revision it names is not the current one any more: the tab stayed unsaved for ever.
#[test]
fn b45_a_late_answer_to_an_upload_does_not_bring_its_revision_back() {
    for seed in 0..24 {
        let (mut sim, doc) = world(4700 + seed, false);
        let tab = sim.add_sibling(0);
        sim.open(0, &doc);
        go(&mut sim, 1_000.0);
        sim.open(tab, &doc);
        sim.edit(0);
        assert!(until(&mut sim, 60_000.0, |s| green(s, 0) && green(s, tab)));
        let first = sim.drive.files[&doc].head_id();
        sim.edit(0);
        sim.upload_ms = 40_000.0;
        let mut own = first.clone();
        assert!(until(&mut sim, 200_000.0, |s| { own = s.drive.files[&doc].head_id(); own != first }));
        sim.upload_ms = 0.0;
        sim.io(0, SyncIo::Locks(LockEvent::Net { held: false }));
        sim.io(tab, SyncIo::Locks(LockEvent::Net { held: true }));
        sim.edit(tab);
        assert!(until(&mut sim, 30_000.0, |s| s.drive.files[&doc].head_id() != own && green(s, tab)), "the other tab writes the next one");
        let head = sim.drive.files[&doc].head_id();
        go(&mut sim, 200_000.0);
        assert_eq!(sim.core(0).head.as_ref(), Some(&head), "seed {seed}");
        assert!(green(&sim, 0) && green(&sim, tab), "seed {seed}: {:?}", sim.sync(0).status());
    }
}

/// B46 (seed 2152026): the head is read while an image of it is erased here, so the image is not kept. The erasure is
/// undone before the next PDF is written. "Read already" is not "nothing left in it".
#[test]
fn b46_an_image_shown_again_after_the_head_was_read_is_fetched_before_the_head_is_replaced() {
    let (mut sim, doc) = world(48, true);
    sim.open(0, &doc);
    sim.open(1, &doc);
    sim.edit(0);
    sim.edit_with(0, SimReplica::image);
    let image = sim.devs[0].replica.images()[0];
    assert!(until(&mut sim, 200_000.0, |s| s.converged(&[0, 1]) && green(s, 0) && green(s, 1) && pdf_has(s, &doc, &image)));
    sim.crash(0);
    sim.devs[1].replica.assets.clear();
    sim.edit_with(1, SimReplica::hide_images);
    let reads = |s: &Sim| s.drive.log.iter().filter(|l| l.kind == "media" && l.dev == 1).count();
    let before = reads(&sim);
    sim.sync(1).core.need_export = true;
    sim.tick(1);
    assert!(until(&mut sim, 5_000.0, |s| reads(s) > before && !s.core(1).need_export), "the head is read");
    assert!(sim.devs[1].replica.assets.is_empty() && pdf_has(&sim, &doc, &image));
    sim.edit_with(1, SimReplica::show_images);
    let puts_before = puts(&sim);
    assert!(until(&mut sim, 400_000.0, |s| {
        assert!(pdf_has(s, &doc, &image), "the only copy in Drive was replaced");
        puts(s) > puts_before && green(s, 1)
    }));
    assert!(sim.devs[1].replica.missing_visible().is_empty());
}

/// B47 (seed 2110235): an image is shown again between the request for a PDF and its encoding. The PDF has it, the list
/// made with the request says that it does not, and the next writer believes the list.
#[test]
fn b47_the_writer_never_lists_an_image_that_its_pdf_has() {
    let (mut sim, doc) = world(49, false);
    sim.open(0, &doc);
    sim.edit(0);
    sim.edit_with(0, SimReplica::image);
    let image = sim.devs[0].replica.images()[0];
    assert!(until(&mut sim, 200_000.0, |s| green(s, 0) && pdf_has(s, &doc, &image)));
    let first = sim.drive.files[&doc].head_id();
    sim.edit_with(0, SimReplica::hide_images);
    let mut raced = false;
    let end = sim.now + 400_000.0;
    while sim.now < end && sim.drive.files[&doc].head_id() == first {
        sim.run(10.0);
        if !raced && sim.core(0).export.build.is_some() {
            raced = true;
            sim.edit_with(0, SimReplica::show_images);
        }
        serve(&mut sim); // encodes it
    }
    let app = &sim.drive.files[&doc].app;
    assert!(raced && pdf_has(&sim, &doc, &image));
    assert!(!app[crate::export::LACK_KEY].contains(&crate::export::lack_tag(&image)), "{app:?}");
}

/// B48 (seed 2626034): the writer of the PDF lacked six images. The list in its description has room for five, and the
/// device that has the sixth believed that it is in Drive.
#[test]
fn b48_a_full_list_of_missing_images_does_not_make_a_dot_green() {
    let (mut sim, doc) = world(50, false);
    sim.open(0, &doc);
    sim.edit(0);
    (0..6).for_each(|_| drop(sim.edit_with(0, SimReplica::image)));
    let images = sim.devs[0].replica.images();
    assert_eq!(images.len(), 6);
    assert!(until(&mut sim, 200_000.0, |s| green(s, 0) && images.iter().all(|i| pdf_has(s, &doc, i))));
    sim.crash(0);
    let held = std::mem::take(&mut sim.devs[0].replica.assets);
    let (bytes, now, vv) = (pdf_of(&sim.devs[0].replica), sim.now, sim.devs[0].replica.doc.vv.clone());
    sim.devs[0].replica.assets = held;
    sim.devs[0].replica.assets.retain(|h, _| *h == images[5]);
    sim.drive.overwrite(&doc, &bytes, now);
    let app = &mut sim.drive.files.get_mut(&doc).unwrap().app;
    let said = format!("{}:{}", &app["ihn6_vv"][..8], images[..5].iter().map(crate::export::lack_tag).collect::<Vec<_>>().join(","));
    app.insert(crate::export::LACK_KEY.into(), said);
    let head = sim.drive.files[&doc].head_id();
    sim.devs[0].stored.apply(&SyncRecord::KnownExport { head, vv });
    sim.open(0, &doc);
    assert!(until(&mut sim, 300_000.0, |s| {
        assert!(!green(s, 0) || pdf_has(s, &doc, &images[5]), "green, the sixth image is only here");
        green(s, 0) && pdf_has(s, &doc, &images[5])
    }));
    // Once is enough, although the list stays full.
    let written = puts(&sim);
    go(&mut sim, 300_000.0);
    assert!(green(&sim, 0) && puts(&sim) == written);
}

fn meta(r: &HttpReq) -> bool { matches!(r, HttpReq::Meta { .. }) }

/// A document that was read here, then written to elsewhere; the writer is gone. → (writer, reader, its last batch).
fn left_behind() -> (Sim, String, EncodedBatch) {
    let (mut sim, doc) = world(2, true);
    sim.open(1, &doc);
    go(&mut sim, 3_000.0);
    sim.io(1, SyncIo::Lifecycle(Lifecycle::Leave));
    assert!(until(&mut sim, 60_000.0, |s| s.phase(1) == Phase::Closed));
    sim.open(0, &doc);
    let b = sim.edit(0);
    assert!(until(&mut sim, 120_000.0, |s| green(s, 0)));
    sim.io(0, SyncIo::Lifecycle(Lifecycle::Leave));
    assert!(until(&mut sim, 60_000.0, |s| s.phase(0) == Phase::Closed));
    (sim, doc, b)
}

/// Whatever goes wrong with the first questions to Drive, an old copy is replaced within seconds. (Until 6.25.3 one
/// lost answer meant 20 s, two of them 50 s.)
#[test]
fn an_old_copy_never_waits_for_a_slow_round() {
    for fails in 0..=3 {
        let (mut sim, doc, b) = left_behind();
        if fails > 0 {
            sim.drive.inject(meta, 503, "backendError", fails);
        }
        sim.open(1, &doc);
        assert!(until(&mut sim, 12_000.0, |s| has(s, 1, &b)), "{fails} lost answers");
    }
}

/// Only the PDF has the strokes (the writer's relay file cannot be read): it is fetched almost at once.
#[test]
fn an_old_copy_does_not_wait_for_a_relay_file_that_never_comes() {
    let (mut sim, doc, b) = left_behind();
    sim.drive.inject(|r| matches!(r, HttpReq::Media { .. }), 500, "backendError", 50);
    sim.open(1, &doc);
    assert!(until(&mut sim, 5_000.0, |s| has(s, 1, &b)));
}

/// The window gets the focus again on a document that was only being read: not after the idle minute.
#[test]
fn looking_at_a_document_again_asks_drive_at_once() {
    let (mut sim, doc) = world(1, false);
    sim.open(0, &doc);
    go(&mut sim, 700_000.0);
    for _ in 0..3 {
        go(&mut sim, 7_000.0);
        let t = sim.now - T0;
        for _ in 0..5 {
            sim.io(0, SyncIo::Lifecycle(Lifecycle::Look));
            go(&mut sim, 100.0);
        }
        assert_eq!(sim.drive.count(0, "meta", t, f64::MAX), 1, "once, however often the focus changes");
    }
}
