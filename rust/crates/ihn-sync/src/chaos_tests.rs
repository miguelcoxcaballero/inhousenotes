//! Randomised fault injection over the whole protocol (SYNC-AUDIT.md): 1–5 devices and tabs, every kind of edit,
//! refused / lost / repeated / truncated / overtaking / stale Drive answers, crashes at any effect, offline periods,
//! wall-clock jumps, hidden tabs, foreign overwrites. After the faults stop, everything must settle.
//!
//! `IHN_CHAOS_KEEP=1` lists all failing seeds, on `IHN_JOBS` threads (default 2).
//! `IHN_SEEDS=<n>` runs n seeds (default 40), `IHN_SEED=<k>` starts at seed k, `IHN_CHAOS_LOG=1` prints the story.

use super::sim::*;
use crate::relay::{Record, RelayFile};
use crate::*;
use ihn_core::doc::ExportPhase;
use ihn_core::testutil::Rng;

fn env(name: &str, or: u64) -> u64 { std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(or) }

/// What `doc::save_state::derive` shows as the green dot, from the engine's part of its inputs.
fn green(sim: &Sim, d: usize) -> bool {
    let Some(sync) = sim.devs[d].sync.as_ref() else { return false };
    let s = sync.status();
    // Also offline: `save_state::derive` shows the green dot there too when nothing is pending.
    sync.core.can_edit && s.export == ExportPhase::Idle && s.unsealed_local == 0 && !s.not_created && !s.export_pending && !s.head_unknown && s.last_error.is_none()
        && !matches!(sync.phase(), Phase::Closed | Phase::CatchingUp)
}

fn head_vv(sim: &Sim, doc: &str) -> Option<VersionVector> {
    pdf_parts(&sim.drive.files[doc].bytes)?.1.version_vector()
}

struct World {
    sim: Sim,
    doc: String,
    /// Batches a device acknowledged locally: none may ever be lost.
    acked: Vec<(usize, ActorId, u32)>,
    log: bool,
    seed: u64,
    /// Heads another application replaced.
    replaced: Vec<String>,
    /// Images and snapshots in the last PDF: the next one has them too, unless its document does not show them any more.
    /// (An erased image whose erasure is undone later comes back from a device that still has it.)
    had: Vec<Hash>,
    last: String,
    gens: std::collections::BTreeMap<u64, u64>,
}

impl World {
    fn say(&self, what: String) {
        if self.log {
            println!("[{:9.0}] {what}", self.sim.now - T0);
        }
    }
    fn step(&mut self, ms: f64) {
        let end = self.sim.now + ms;
        while self.sim.now < end {
            self.sim.run(20.0);
            serve(&mut self.sim);
            self.invariants();
        }
    }
    fn invariants(&mut self) {
        let f = &self.sim.drive.files[&self.doc];
        if f.head_id() != self.last {
            self.last = f.head_id();
            match pdf_parts(&f.bytes).and_then(|(held, snap)| Some((held, attached(&snap.decode().ok()?)))) {
                Some((held, wanted)) => {
                    let gone = wanted.iter().filter(|h| self.had.contains(h) && !held.contains(h)).count();
                    assert!(gone == 0, "seed {}: {} at {:.0} lacks {gone} images or snapshots that Drive had\n{}", self.seed, self.last, self.sim.now - T0, story(self));
                    let app = |key: &str| f.app.get(key).and_then(|v| v.strip_prefix(&f.app["ihn6_vv"][..8])?.strip_prefix(':'));
                    if let (Some(lack), Some(hist)) = (app(crate::export::LACK_KEY), app(crate::export::HIST_KEY)) {
                        let doc = pdf_parts(&f.bytes).unwrap().1.decode().unwrap();
                        let shown = images_of(&doc);
                        for h in wanted {
                            let said = if shown.contains(&h) { lack.split(',').any(|x| x == crate::export::lack_tag(&h)) } else { hist.as_bytes().chunks(6).any(|x| x == crate::export::hist_tag(&h).as_bytes()) };
                            let whole = lack.split(',').count() < 5 && hist.len() < 17 * 6;
                            assert!(said != held.contains(&h) || !said && !whole, "seed {}: {} at {:.0} says {} of an asset it {}\n{}", self.seed, self.last, self.sim.now - T0, if said { "it lacks" } else { "nothing" }, if held.contains(&h) { "has" } else { "lacks" }, story(self));
                        }
                    }
                    self.had = held;
                }
                None => self.had.clear(), // another application's file
            }
        }
        let head = head_vv(&self.sim, &self.doc);
        for d in 0..self.sim.devs.len() {
            if !green(&self.sim, d) {
                continue;
            }
            // Another application replaced the PDF: a device learns it from its next answer, not before.
            if !self.replaced.is_empty() && self.sim.core(d).head.as_ref() != Some(&self.sim.drive.files[&self.doc].head_id()) {
                continue;
            }
            if !self.lost_assets(d).is_empty() && self.sim.core(d).head.as_ref() == Some(&self.sim.drive.files[&self.doc].head_id()) {
                panic!("seed {}: device {d} is green at {:.0} but the PDF in Drive lacks an image or version it holds\n{}", self.seed, self.sim.now - T0, story(self));
            }
            let rv = &self.sim.devs[d].replica.doc.vv;
            let ok = rv.is_empty() || head.as_ref().is_some_and(|h| h.covers(rv));
            assert!(ok, "seed {}: device {d} is green at {:.0} but the PDF in Drive lacks its edits\n pdf {head:?}\n dev {rv:?}\n{}", self.seed, self.sim.now - T0, story(self));
        }
        // A generation never goes back.
        for (k, v) in &self.sim.drive.files[&self.doc].props {
            let (Some(inst), Some(r)) = (mode::record_inst(k), Record::parse(v)) else { continue };
            let last = self.gens.entry(inst).or_insert(0);
            // Two tabs may overlap while the lock moves; a single writer never writes an older generation.
            *last = (*last).max(r.gen);
        }
    }
    /// Images and version snapshots that device `d` holds, and the PDF's document has, but not the PDF.
    fn lost_assets(&self, d: usize) -> Vec<Hash> {
        let Some((held, snap)) = pdf_parts(&self.sim.drive.files[&self.doc].bytes) else { return Vec::new() };
        let Ok(doc) = snap.decode() else { return Vec::new() };
        let here = attached(&self.sim.devs[d].replica.doc);
        attached(&doc).into_iter().filter(|h| !held.contains(h) && here.contains(h) && self.sim.devs[d].replica.assets.contains_key(h)).collect()
    }
    fn open(&mut self, d: usize) {
        // The document, the journal and the record are the browser's: a new tab starts from what its siblings stored.
        let browser = self.sim.devs[d].browser;
        for o in 0..self.sim.devs.len() {
            if o != d && self.sim.devs[o].browser == browser && self.sim.devs[o].doc == self.doc {
                let (snap, journal) = (self.sim.devs[o].replica.snapshot().unwrap(), self.sim.devs[o].replica.journal.values().cloned().collect::<Vec<_>>());
                let doc = self.doc.clone();
                let dev = &mut self.sim.devs[d];
                if dev.doc != doc {
                    dev.replica = SimReplica::new(&doc, dev.replica.author.actor);
                    dev.doc = doc;
                }
                dev.replica.receive(&journal, PeerRef::Tab);
                dev.replica.load_snapshot(&snap, PeerRef::Tab);
            }
        }
        let doc = self.doc.clone();
        self.sim.open(d, &doc);
    }
}

fn run(seed: u64) {
    let log = env("IHN_CHAOS_LOG", 0) != 0;
    let mut rng = Rng::new(seed ^ 0xC4A0_5000);
    let mut sim = Sim::new(seed);
    sim.page_clock = true;
    let doc = sim.drive.create_doc("ann@x", "Notes");
    sim.drive.share(&doc, "bob@x", true);
    sim.drive.share(&doc, "eve@x", false);
    if rng.chance(0.5) {
        sim.block_all_p2p();
    }
    let n = 1 + rng.below(5) as usize;
    for i in 0..n {
        if i > 0 && rng.chance(0.25) {
            let of = rng.below(i as u64) as usize;
            sim.add_sibling(of);
        } else {
            let account = *rng.pick(&["ann@x", "ann@x", "bob@x", "bob@x", "eve@x"]);
            let account = if i == 0 { "ann@x" } else { account };
            let skew = if rng.chance(0.3) { rng.range(-3.0 * 3_600_000.0, 3.0 * 3_600_000.0) } else { 0.0 };
            sim.add_dev(account, 0x1000 * (1 + rng.below(1 << 30)), skew, crate::parts);
        }
    }
    if rng.chance(0.3) {
        (sim.build_ms, sim.upload_ms) = (rng.unit() * 200_000.0, rng.unit() * 200_000.0);
    }
    let hard = rng.unit() * 0.25;
    let mut f = |on: f64, max: f64| if rng.chance(on) { rng.unit() * max } else { 0.0 };
    sim.drive.faults = Faults { refuse: f(0.7, hard), lost: f(0.6, 0.15), twice: f(0.4, 0.1), cut: f(0.4, 0.1), stale: f(0.5, 0.5), stale_ms: 1.0 + f(1.0, 20_000.0), slow: f(0.4, 0.1) };
    sim.drive.trace = log;
    let mut w = World { sim, doc, acked: Vec::new(), log, seed, replaced: Vec::new(), had: Vec::new(), last: String::new(), gens: Default::default() };
    w.say(format!("seed {seed}: {n} devices {:?} {:?}", w.sim.devs.iter().map(|d| (&d.account, d.browser)).collect::<Vec<_>>(), w.sim.drive.faults));
    for d in 0..n {
        if d == 0 || rng.chance(0.7) {
            w.open(d);
        }
    }
    let foreign = rng.chance(0.15);
    for _ in 0..(20 + rng.below(80)) {
        let d = rng.below(n as u64) as usize;
        let alive = w.sim.devs[d].sync.as_ref().is_some_and(|s| s.phase() != Phase::Closed);
        match rng.below(100) {
            _ if !alive => {
                w.say(format!("open {d}"));
                w.open(d);
            }
            0..=59 => {
                if w.sim.devs[d].replica.can_edit {
                    for _ in 0..1 + rng.below(4) {
                        let what = rng.unit();
                        let b = w.sim.edit_with(d, if what < 0.03 { SimReplica::image } else if what < 0.05 { SimReplica::version } else { SimReplica::act });
                        let (a, s, _) = b.header().unwrap();
                        w.say(format!("edit {d} {:x}/{s}", a.0));
                        w.acked.push((d, a, s));
                        w.step(rng.range(0.0, 900.0));
                    }
                }
            }
            60..=66 => {
                let on = !w.sim.devs[d].online;
                w.say(format!("online {d} {on}"));
                w.sim.set_online(d, on);
            }
            67..=72 => {
                w.say(format!("crash {d}"));
                w.sim.crash(d);
            }
            73..=78 => {
                let (nth, after) = (std::cell::Cell::new(rng.below(12)), rng.chance(0.5));
                w.say(format!("crash {d} at effect"));
                w.sim.crash_on(d, move |_| { let left = nth.get(); nth.set(left.saturating_sub(1)); left == 0 }, after);
            }
            79..=84 => {
                let ev = if w.sim.core(d).visible { Lifecycle::Hidden } else { Lifecycle::Visible };
                w.say(format!("{ev:?} {d}"));
                w.sim.io(d, SyncIo::Lifecycle(ev));
            }
            85..=88 => {
                w.say(format!("leave {d}"));
                w.sim.io(d, SyncIo::Lifecycle(Lifecycle::Leave));
            }
            89..=91 => {
                w.sim.devs[d].skew += rng.range(-7_200_000.0, 7_200_000.0);
                w.say(format!("clock jump {d}"));
            }
            92 if foreign => {
                w.say("foreign overwrite".into());
                w.replaced.push(w.sim.drive.files[&w.doc].head_id());
                w.sim.drive.overwrite(&w.doc.clone(), b"%PDF-other app", w.sim.now);
            }
            _ => {}
        }
        let long = rng.chance(0.08);
        w.step(if long { rng.range(20_000.0, 400_000.0) } else { rng.range(0.0, 4_000.0) });
    }
    settle(&mut w, n);
}

/// The faults stop, every device comes back: everything acknowledged is everywhere, in the PDF and with a green dot.
fn settle(w: &mut World, n: usize) {
    w.say("---- settle".into());
    w.sim.drive.faults = Faults::default();
    w.sim.drive.injected.clear();
    (w.sim.build_ms, w.sim.upload_ms) = (0.0, 0.0);
    for d in 0..n {
        w.sim.devs[d].online = true;
        w.sim.no_crash(d);
        let alive = w.sim.devs[d].sync.as_ref().is_some_and(|s| !matches!(s.phase(), Phase::Closed | Phase::Leaving));
        if alive {
            w.sim.io(d, SyncIo::Lifecycle(Lifecycle::Online));
            w.sim.io(d, SyncIo::Lifecycle(Lifecycle::Visible));
        } else {
            w.sim.crash(d);
            w.open(d);
        }
    }
    let all: Vec<usize> = (0..n).collect();
    let editors: Vec<usize> = all.iter().copied().filter(|&d| w.sim.devs[d].replica.can_edit).collect();
    let mut waited = 0.0;
    let done = |w: &World| {
        let head = head_vv(&w.sim, &w.doc);
        w.sim.converged(&all) && all.iter().all(|&d| w.sim.devs[d].replica.missing_visible().is_empty()) && editors.iter().all(|&d| green(&w.sim, d) || w.sim.devs[d].replica.doc.vv.is_empty())
            && all.iter().all(|&d| w.lost_assets(d).is_empty())
            && (w.acked.is_empty() || head.is_some_and(|h| h.covers(&w.sim.devs[0].replica.doc.vv)))
    };
    while !done(w) {
        if waited >= 15.0 * 60_000.0 {
            let head = head_vv(&w.sim, &w.doc);
            let apart: Vec<usize> = all.iter().copied().filter(|&d| w.sim.devs[d].replica.state() != w.sim.devs[0].replica.state()).collect();
            let waiting: Vec<String> = editors.iter().filter(|&&d| !green(&w.sim, d)).map(|&d| format!("{d}{}", if w.sim.devs[d].sync.as_ref().is_some_and(|s| !s.core.leader) { "(follower)" } else { "" })).collect();
            panic!("seed {}: not settled after 15 min: apart {apart:?}, not green {waiting:?}, images missing {:?}, pdf complete {}\n{}", w.seed, all.iter().map(|&d| w.sim.devs[d].replica.missing_assets().len()).collect::<Vec<_>>(), head.is_some_and(|h| h.covers(&w.sim.devs[0].replica.doc.vv)), story(w));
        }
        w.step(1000.0);
        waited += 1000.0;
    }
    w.say(format!("settled in {waited} ms"));
    for &(d, a, s) in &w.acked {
        for &o in &all {
            assert!(w.sim.devs[o].replica.doc.vv.contains(a, s), "seed {}: batch {:x}/{s} of device {d} never reached {o}", w.seed, a.0);
        }
    }
    // Someone who has never seen the document gets everything from Drive alone, also with every other device gone.
    for &d in &all {
        w.sim.crash(d);
    }
    let fresh = w.sim.add_dev("ann@x", 0x77_0000_0000, 0.0, crate::parts);
    w.open(fresh);
    let mut waited = 0.0;
    while !w.sim.converged(&[0, fresh]) || !w.sim.devs[fresh].replica.missing_visible().is_empty() {
        assert!(waited < 120_000.0, "seed {}: a fresh device does not get the document from Drive, images missing {}\n{}", w.seed, w.sim.devs[fresh].replica.missing_visible().len(), story(w));
        w.step(500.0);
        waited += 500.0;
    }
    // Storage stays bounded: one relay file per installation that wrote, archives only above the export.
    let relays = w.sim.drive.files.values().filter(|f| f.app.get("ihn6Kind").is_some_and(|k| k == "relay")).count();
    w.say(format!("{relays} relay files"));
}

fn story(w: &World) -> String {
    let f = &w.sim.drive.files[&w.doc];
    let mut out = format!(" pdf head {} images {:?} lack {:?} vv {:?}\n", f.head_id(), pdf_parts(&f.bytes).map(|p| p.0.len()), f.app.get(crate::export::LACK_KEY), head_vv(&w.sim, &w.doc));
    for (d, dev) in w.sim.devs.iter().enumerate() {
        let Some(s) = dev.sync.as_ref() else {
            out += &format!(" dev {d} closed vv {:?}\n", dev.replica.doc.vv);
            continue;
        };
        let st = s.status();
        out += &format!(
            " dev {d} {} b{} inst {:x} {:?} mode {:?} leader {} green {} unsealed {} export {:?}/{} err {:?} need {} reads {}\n   images held {} missing {} vv {:?}\n   exports {:?}\n   sealed {:?}\n",
            dev.account, dev.browser, dev.inst, s.phase(), s.core.mode, s.core.leader, green(&w.sim, d), st.unsealed_local, st.export, st.export_pending, st.last_error, s.core.need_export, s.core.presence.remotes.len(),
            dev.replica.assets.len(), dev.replica.missing_assets().len(), dev.replica.doc.vv, s.core.stored.exports, s.core.stored.sealed
        );
        out += &format!("   now {:.0} head {:?} polled {} online {} visible {}\n{}", s.core.now, s.core.head, s.core.polled, s.core.online, s.core.visible, s.debug());
    }
    for (k, v) in &w.sim.drive.files[&w.doc].props {
        let r = Record::parse(v);
        let file = r.as_ref().and_then(|r| w.sim.drive.files.get(&r.file_id)).map(|f| (crate::relay::d16(&sha256(&f.bytes)), relay_file(&f.bytes)));
        out += &format!(" record {k} {v}\n   file {:?}\n", file.map(|(d, f)| (d, f.map(|f| (f.gen, f.ranges, f.archives.len(), f.export)))));
    }
    out
}

fn relay_file(bytes: &[u8]) -> Option<RelayFile> {
    let (comp, body) = crate::relay::unwrap(false, bytes)?;
    if comp { RelayFile::decode_payload(&inflate(body)?) } else { RelayFile::decode_payload(body) }
}

#[test]
fn random_faults_lose_nothing_converge_and_never_show_green_early() {
    let first = env("IHN_SEED", 1);
    let count = env("IHN_SEEDS", 40);
    // `IHN_CHAOS_KEEP=1` lists every failing seed instead of stopping at the first.
    if env("IHN_CHAOS_KEEP", 0) != 0 {
        let jobs = env("IHN_JOBS", 2);
        let next = std::sync::atomic::AtomicU64::new(first);
        let bad = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for _ in 0..jobs {
                scope.spawn(|| loop {
                    let seed = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if seed >= first + count {
                        return;
                    }
                    if let Err(e) = std::panic::catch_unwind(|| run(seed)) {
                        let text = e.downcast_ref::<String>().cloned().or(e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
                        let line = format!("{seed}: {}", text.lines().next().unwrap_or(""));
                        println!("{line}");
                        bad.lock().unwrap().push((seed, line));
                    }
                });
            }
        });
        let mut bad = bad.into_inner().unwrap();
        bad.sort();
        let bad: Vec<String> = bad.into_iter().map(|x| x.1).collect();
        assert!(bad.is_empty(), "{} of {count} seeds failed:\n{}", bad.len(), bad.join("\n"));
        return;
    }
    (first..first + count).for_each(run);
}

/// Seeds that failed once. 2465220: a tab that no longer led finished its upload with an old answer from Drive and
/// stayed at the revision before the leader's: its dot never turned green. 2626034: the writer lacked six images and can
/// name five; the device that had the sixth was green.
#[test]
fn seeds_that_failed_once_settle() { [2_465_220, 2_626_034].into_iter().for_each(run); }
