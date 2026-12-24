use super::*;
use crate::testutil::Rng;
use std::collections::BTreeMap;

fn row(n: u32, id: &str, op: Op) -> Row { Row { key: format!("{n:06}"), id: id.into(), op, offline: false } }
fn folder(name: &str, parent: &str) -> Op { Op::Create { name: name.into(), parent: parent.into(), mime: FOLDER.into(), size: 0.0, at: "2026-12-24T00:00:00.000Z".into() } }

#[test]
fn changes_of_one_field_are_one_request() {
    let rows = [row(1, "a", Op::Name("x".into())), row(2, "a", Op::Star(true)), row(3, "a", Op::Name("y".into())), row(4, "a", Op::Star(false))];
    let step = next(&rows, &Known::default()).unwrap();
    assert_eq!((step.act, step.done), (Act::Name { id: "a".into(), name: "y".into() }, vec!["000001".to_string(), "000003".into()]));
    let edit = &edits(&rows)[0].1;
    assert_eq!((edit.name.as_deref(), edit.starred), (Some("y"), Some(false)));
}

#[test]
fn a_creation_carries_its_later_name_colour_and_place() {
    let rows = [row(1, "p", folder("P", "root")), row(2, "a", folder("A", "root")), row(3, "a", Op::Name("B".into())), row(4, "a", Op::Parent("p".into())), row(5, "a", Op::Color("#fff".into())), row(6, "a", Op::Star(true))];
    let step = next(&rows, &Known::default()).unwrap();
    assert_eq!(step.act, Act::Folder { id: "p".into(), name: "P".into(), parent: "root".into(), color: String::new() });
    let step = next(&rows[1..], &Known::default()).unwrap();
    assert_eq!(step.act, Act::Folder { id: "a".into(), name: "B".into(), parent: "p".into(), color: "#fff".into() });
    assert_eq!(step.done.len(), 4);
    assert_eq!(step.exists, ["000002"]);
}

#[test]
fn created_then_binned_is_one_request_unless_something_goes_into_it() {
    let rows = vec![row(1, "a", folder("A", "root")), row(2, "a", Op::Name("B".into())), row(3, "a", Op::Bin)];
    let step = next(&rows, &Known::default()).unwrap();
    assert_eq!((&step.act, step.done.len()), (&Act::Bin { id: "a".into() }, 3));
    let out = settle(&step, Answer::Missing, &mut Known::default());
    assert_eq!((out.delete.len(), out.note), (3, None));
    // A document of this device waits for its upload: the folder is made, and binned with the document in it.
    let mut rows = rows;
    rows.insert(2, Row { key: "000002b".into(), ..row(0, "doc", Op::Parent("a".into())) });
    let known = Known { waiting: vec!["doc".into()], ..Known::default() };
    let step = next(&rows, &known).unwrap();
    assert!(matches!(step.act, Act::Folder { .. }));
    rows.retain(|r| !step.done.contains(&r.key));
    assert_eq!(rows.len(), 2);
    assert_eq!(next(&rows, &known), None);
    assert!(matches!(next(&rows, &Known::default()).unwrap().act, Act::Parent { .. }));
}

#[test]
fn a_restore_before_anything_was_sent_leaves_nothing_behind() {
    let rows = [row(1, "a", folder("A", "root")), row(2, "a", Op::Bin), row(3, "a", Op::Restore(vec![]))];
    let step = next(&rows, &Known::default()).unwrap();
    assert!(matches!(step.act, Act::Folder { .. }));
    assert_eq!(step.done.len(), 3);
}

#[test]
fn a_lost_folder_sends_creations_to_my_drive_and_cancels_moves() {
    let rows = [Row { offline: true, ..row(1, "a", folder("A", "gone")) }, Row { offline: true, ..row(2, "f", Op::Parent("gone".into())) }];
    let mut known = Known::default();
    let step = next(&rows, &known).unwrap();
    assert_eq!(step.act, Act::Look("gone".into()));
    settle(&step, Answer::Missing, &mut known);
    let step = next(&rows, &known).unwrap();
    assert!(matches!(&step.act, Act::Folder { parent, .. } if parent == "root"));
    assert_eq!(settle(&step, Answer::Done, &mut known).note, Some(Note::InMyDrive));
    let step = next(&rows[1..], &known).unwrap();
    assert_eq!((&step.act, settle(&step, Answer::Done, &mut known).note), (&Act::Drop, Some(Note::NotMoved)));
}

#[test]
fn local_ids_are_replaced_once_drive_gave_one() {
    let rows = [row(1, "local-1", Op::Alias("real".into())), row(2, "b", folder("B", "local-1")), row(3, "local-1", Op::Star(true))];
    assert_eq!(next(&rows, &Known::default()).unwrap().act, Act::Folder { id: "b".into(), name: "B".into(), parent: "real".into(), color: String::new() });
    assert_eq!(next(&rows[..1].iter().chain(&rows[2..]).cloned().collect::<Vec<_>>(), &Known::default()).unwrap().act, Act::Star { id: "real".into(), on: true });
    assert!(spent_aliases(&rows).is_empty());
    assert_eq!(spent_aliases(&rows[..1]), ["000001"]);
}

// ---- random runs against a model of Drive -----------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
struct File {
    name: String,
    parent: String,
    starred: bool,
    color: String,
    trashed: bool,
    folder: bool,
    readonly: bool,
    mark: String,
    /// Creation attempts that made it (must stay 1).
    made: u32,
    /// Somebody else moved it where it is; put it in the bin.
    moved: bool,
    binned: bool,
}

#[derive(Clone, Default)]
struct Drive {
    files: BTreeMap<String, File>,
    ids: u32,
    requests: u32,
}

impl Drive {
    fn trashed(&self, id: &str) -> bool {
        let (mut at, mut hops) = (id.to_string(), 0);
        while let Some(f) = self.files.get(&at).filter(|_| hops < 50) {
            if f.trashed {
                return true;
            }
            at = f.parent.clone();
            hops += 1;
        }
        false
    }
    fn inside(&self, id: &str, folder: &str) -> bool {
        let (mut at, mut hops) = (folder.to_string(), 0);
        while hops < 50 {
            if at == id {
                return true;
            }
            let Some(f) = self.files.get(&at) else { return false };
            at = f.parent.clone();
            hops += 1;
        }
        true
    }
    fn create(&mut self, id: &str, name: &str, parent: &str, color: &str, folder: bool) -> (Answer, String) {
        let local = id.starts_with(LOCAL);
        if local {
            if let Some((real, _)) = self.files.iter().find(|f| f.1.mark == id) {
                return (Answer::Exists, real.clone());
            }
        } else if let Some(f) = self.files.get_mut(id) {
            f.made += 0;
            return (Answer::Exists, id.into());
        }
        match self.files.get(parent) {
            _ if is_root(parent) => {}
            None => return (Answer::NoFolder, String::new()),
            Some(p) if p.readonly => return (Answer::Denied, String::new()),
            Some(_) => {}
        }
        self.ids += 1;
        let real = if local { format!("drive-{}", self.ids) } else { id.to_string() };
        let mark = if local { id.to_string() } else { String::new() };
        self.files.insert(real.clone(), File { name: name.into(), parent: parent.into(), color: color.into(), folder, mark, made: 1, ..File::default() });
        (Answer::Done, real)
    }
    fn run(&mut self, act: &Act) -> (Answer, String) {
        self.requests += 1;
        let none = String::new();
        let id = match act {
            Act::Drop => return (Answer::Done, none),
            Act::Look(id) => return (if self.files.contains_key(id) && !self.trashed(id) && !self.files[id].readonly { Answer::Done } else { Answer::Missing }, none),
            Act::Folder { id, name, parent, color } => return self.create(id, name, parent, color, true),
            Act::Upload { id, name, parent, .. } => return self.create(id, name, parent, "", false),
            Act::Name { id, .. } | Act::Parent { id, .. } | Act::Star { id, .. } | Act::Color { id, .. } | Act::Bin { id } | Act::Restore { id, .. } => id,
        };
        assert!(!id.starts_with(LOCAL), "a local id left the device");
        if !self.files.contains_key(id) {
            return (Answer::Missing, none);
        }
        if self.files[id].readonly && !matches!(act, Act::Star { .. }) {
            return (Answer::Denied, none);
        }
        if let Act::Parent { folder, .. } = act {
            match self.files.get(folder) {
                _ if is_root(folder) => {}
                None => return (Answer::NoFolder, none),
                Some(f) if f.readonly => return (Answer::Denied, none),
                Some(_) if self.inside(id, folder) => return (Answer::Denied, none),
                Some(_) => {}
            }
        }
        let f = self.files.get_mut(id).unwrap();
        match act {
            Act::Name { name, .. } => f.name = name.clone(),
            Act::Parent { folder, .. } => (f.parent, f.moved) = (folder.clone(), false),
            Act::Star { on, .. } => f.starred = *on,
            Act::Color { color, .. } => f.color = color.clone(),
            Act::Bin { .. } => (f.trashed, f.binned) = (true, false),
            Act::Restore { .. } => f.trashed = false,
            _ => unreachable!(),
        }
        (Answer::Done, none)
    }
}

/// One device: its stored rows survive a crash, what the executor learned does not.
#[derive(Default)]
struct Device {
    rows: Vec<Row>,
    known: Known,
    n: u32,
    /// What the user made of every item, by the id it was given here.
    want: BTreeMap<String, File>,
    /// Documents created here that their own upload has not brought to Drive yet.
    docs: Vec<String>,
    /// Those created with a connection, directly in a folder.
    made_in: BTreeMap<String, String>,
    notes: u32,
    trace: bool,
    seed: u64,
    lost_uploads: bool,
    /// The folder the last request put in the bin.
    last_bin: Option<String>,
}

fn seen(d: &Device, id: &str) -> String { alias(&d.rows, id).to_string() }

impl Device {
    fn push(&mut self, rng: &mut Rng, id: &str, op: Op) {
        self.n += 1;
        if self.trace { println!("+ {} {id} {op:?}", self.n); }
        self.rows.push(Row { key: format!("{:06}", self.n), id: id.into(), op, offline: rng.chance(0.7) });
    }
    fn inside(&self, id: &str, folder: &str) -> bool {
        // (A refused move can leave a ring until the next one is refused too.)
        let (mut at, mut hops) = (folder.to_string(), 0);
        while let Some(f) = self.want.get(&at).filter(|_| hops < 50) {
            if at == id {
                return true;
            }
            at = f.parent.clone();
            hops += 1;
        }
        false
    }
    fn binned(&self, id: &str) -> bool {
        let (mut at, mut hops) = (id.to_string(), 0);
        while let Some(f) = self.want.get(&at).filter(|_| hops < 50) {
            if f.trashed {
                return true;
            }
            at = f.parent.clone();
            hops += 1;
        }
        false
    }
    /// The Bin offers what Drive has and what is still queued, not a folder that was never sent.
    fn user(&mut self, rng: &mut Rng, drive: &mut Drive) {
        let folders: Vec<String> = self.want.iter().filter(|(id, f)| f.folder && !self.binned(id)).map(|f| f.0.clone()).chain(["root".to_string()]).collect();
        let shown: Vec<String> = self.want.keys().filter(|id| !self.binned(id)).cloned().collect();
        let name = format!("n{}", self.n);
        let what = rng.below(9);
        if what < 3 || shown.is_empty() {
            let parent = rng.pick(&folders).clone();
            let id = if rng.chance(0.2) { format!("{LOCAL}{}", self.n) } else { format!("id-{}", self.n) };
            if what == 2 {
                // A document: its own upload creates it in My Drive, the queue moves it.
                self.n += 1; // (it may have no row)
                let id = format!("doc-{}", self.n);
                self.docs.push(id.clone());
                self.want.insert(id.clone(), File { name, parent: parent.clone(), made: 1, ..File::default() });
                if parent != "root" {
                    if drive.files.contains_key(&parent) && rng.chance(0.5) {
                        // Its upload may have gone through already without this device knowing.
                        if rng.chance(0.5) && self.lost_uploads {
                            drive.files.insert(id.clone(), File { name: self.want[&id].name.clone(), parent: parent.clone(), made: 1, ..File::default() });
                        }
                        self.made_in.insert(id, parent);
                    } else {
                        self.push(rng, &id, Op::Parent(parent));
                    }
                }
                return;
            }
            self.want.insert(id.clone(), File { name: name.clone(), parent: parent.clone(), folder: what == 0, made: 1, ..File::default() });
            let (mime, size) = if what == 0 { (FOLDER, 0.0) } else { ("application/pdf", 9.0) };
            return self.push(rng, &id, Op::Create { name, parent, mime: mime.into(), size, at: String::new() });
        }
        let id = rng.pick(&shown).clone();
        let binned: Vec<String> = self.want.iter().filter(|(id, f)| f.trashed && (drive.files.contains_key(&seen(self, id)) || self.docs.contains(id) || self.rows.iter().any(|r| r.id == **id && matches!(r.op, Op::Create { .. })))).map(|f| f.0.clone()).collect();
        let op = match what {
            3 => Op::Name(name.clone()),
            4 => {
                let to = rng.pick(&folders).clone();
                if self.inside(&id, &to) {
                    return;
                }
                Op::Parent(to)
            }
            5 => Op::Star(rng.chance(0.6)),
            6 if self.want[&id].folder => Op::Color(format!("#{}", self.n)),
            6 => return,
            7 => Op::Bin,
            _ if binned.is_empty() => return,
            _ => {
                let id = rng.pick(&binned).clone();
                self.want.get_mut(&id).unwrap().trashed = false;
                return self.push(rng, &id, Op::Restore(Vec::new()));
            }
        };
        let f = self.want.get_mut(&id).unwrap();
        match &op {
            Op::Name(v) => f.name = v.clone(),
            Op::Parent(v) => f.parent = v.clone(),
            Op::Star(v) => f.starred = *v,
            Op::Color(v) => f.color = v.clone(),
            _ => f.trashed = true,
        }
        self.push(rng, &id, op);
    }
    /// One request, interrupted anywhere: before it is sent, before its answer, before the answer is stored.
    fn step(&mut self, rng: &mut Rng, drive: &mut Drive, trouble: bool) -> bool {
        self.known.waiting = self.docs.clone();
        self.known.tree = drive.files.iter().filter(|f| f.1.folder).map(|(id, f)| (id.clone(), f.parent.clone())).collect();
        self.known.tree.extend(self.docs.iter().map(|id| (id.clone(), self.made_in.get(id).cloned().unwrap_or("root".into()))));
        let Some(step) = next(&self.rows, &self.known) else {
            // The time of what was refused has come.
            return !std::mem::take(&mut self.known.put_off).is_empty();
        };
        let crash = if trouble { rng.below(12) } else { 99 };
        if crash == 0 {
            self.known = Known::default();
            return true;
        }
        let (answer, real) = drive.run(&step.act);
        if let (Act::Bin { id }, Answer::Done) = (&step.act, answer) {
            self.last_bin = Some(id.clone());
        }
        if crash == 1 || crash == 2 {
            if crash == 1 {
                self.known = Known::default();
            }
            return true; // applied, and the answer never arrived
        }
        // Refused, or applied although the answer says otherwise (a PUT that timed out at its end).
        let creation = matches!(step.act, Act::Folder { .. } | Act::Upload { .. });
        let answer = if crash == 3 { Answer::Later } else if creation && crash < 6 { Answer::Refused } else { answer };
        let out = settle(&step, answer, &mut self.known);
        let before: Vec<(String, bool)> = self.rows.iter().map(|r| (r.key.clone(), r.op == Op::Bin)).collect();
        let bins: BTreeMap<String, String> = self.rows.iter().map(|r| (r.key.clone(), seen(self, &r.id))).collect();
        // The rows and the alias are written in one transaction.
        self.rows.retain(|r| !out.delete.contains(&r.key));
        if out.commit && step.id.starts_with(LOCAL) {
            self.n += 1;
            self.rows.push(Row { key: format!("{:06}", self.n), id: step.id.clone(), op: Op::Alias(real), offline: false });
        }
        if self.trace { println!("{step:?} {answer:?} {out:?}"); }
        self.notes += out.note.is_some() as u32;
        // The user is told, and the library shows where Drive has it.
        if let Some(note) = out.note {
            let id = self.want.keys().find(|w| seen(self, w) == seen(self, &step.id)).cloned().unwrap();
            let real = drive.files.get(&seen(self, &id)).map(|f| f.parent.clone());
            let shown = |p: &String| self.want.keys().find(|w| seen(self, w) == *p).cloned().unwrap_or(p.clone());
            let parent = if note == Note::InMyDrive { Some("root".to_string()) } else { real.as_ref().map(shown) };
            let was = self.binned(&id);
            if let (Some(parent), true) = (parent, matches!(step.act, Act::Parent { .. } | Act::Drop | Act::Folder { .. } | Act::Upload { .. })) {
                self.want.get_mut(&id).unwrap().parent = parent;
                // Where it stays must not be on its way into the bin.
                let mut at = seen(self, &id);
                while let Some(f) = drive.files.get(&at).filter(|_| !was) {
                    let bin = self.rows.iter().rev().find(|r| seen(self, &r.id) == at && r.op.field() == 5).is_some_and(|r| r.op == Op::Bin);
                    assert!(!bin || at == seen(self, &id), "seed {}: {id} was left in {at}: {step:?}", self.seed);
                    if f.moved {
                        break;
                    }
                    at = f.parent.clone();
                }
            }
            if let (Act::Restore { .. }, Some(f)) = (&step.act, drive.files.get(&seen(self, &id))) {
                self.want.get_mut(&id).unwrap().trashed = f.trashed; // refused: it is listed in the bin again
            }
            for key in &out.delete {
                if let Some((bin, _)) = before.iter().find(|r| r.0 == *key && r.1) {
                    let bin = bins[bin].clone();
                    if let Some(w) = self.want.keys().find(|w| seen(self, w) == bin).cloned() {
                        self.want.get_mut(&w).unwrap().trashed = drive.files.get(&bin).is_none_or(|f| f.trashed);
                    }
                }
            }
        }
        true
    }
    /// Nothing the user did not delete is in a folder that this device put in the bin.
    /// Checked for every folder the moment it goes there, and for all of them once the queue is empty.
    fn check(&mut self, drive: &Drive, seed: u64) {
        let bin = self.last_bin.take();
        if bin.is_none() && !self.rows.iter().all(|r| matches!(r.op, Op::Alias(_))) {
            return;
        }
        for id in self.want.keys().filter(|id| !self.binned(id)) {
            let mut at = seen(self, id);
            while let Some(f) = drive.files.get(&at) {
                // (The user put it back already: that is on its way.)
                let returning = self.rows.iter().any(|r| seen(self, &r.id) == at && matches!(r.op, Op::Restore(_)));
                let other = bin.as_ref().is_some_and(|b| *b != at);
                assert!(!f.trashed || f.binned || returning || other, "seed {seed}: {id} is in the bin with {at}: {:?}", self.rows);
                if f.moved || f.trashed {
                    break; // what others did
                }
                at = f.parent.clone();
            }
        }
    }
    fn upload(&mut self, rng: &mut Rng, drive: &mut Drive) {
        if !self.docs.is_empty() {
            let id = self.docs.remove(rng.below(self.docs.len() as u64) as usize);
            let name = self.want[&id].name.clone();
            // (Its folder may be gone: then the upload makes it in My Drive.)
            let parent = self.made_in.get(&id).filter(|p| drive.files.contains_key(*p)).cloned().unwrap_or("root".into());
            drive.files.entry(id).or_insert(File { name, parent, made: 1, ..File::default() });
        }
    }
    fn drain(&mut self, rng: &mut Rng, drive: &mut Drive) {
        let mut left = 4000;
        while !self.docs.is_empty() || !self.rows.iter().all(|r| matches!(r.op, Op::Alias(_))) {
            if !self.step(rng, drive, left > 2000) {
                assert!(!self.docs.is_empty(), "stuck: {:?}", self.rows);
                self.upload(rng, drive);
            }
            left -= 1;
            assert!(left > 0, "never ends: {:?}", self.rows);
        }
    }
}

#[test]
fn every_change_reaches_drive_once_whatever_is_interrupted() {
    for seed in 0..6000 {
        let mut rng = Rng::new(seed);
        let (mut drive, mut dev) = (Drive::default(), Device { trace: std::env::var("OUTBOX_SEED").is_ok_and(|s| s == seed.to_string()), ..Device::default() });
        for _ in 0..rng.below(30) + 2 {
            match rng.below(4) {
                0 => { dev.step(&mut rng, &mut drive, true); }
                1 if rng.chance(0.3) => dev.upload(&mut rng, &mut drive),
                _ => dev.user(&mut rng, &mut drive),
            }
        }
        // What the library shows while things are queued is what the user made.
        for (id, e) in edits(&dev.rows) {
            let want = dev.want.iter().find(|(w, _)| seen(&dev, w) == id).unwrap().1;
            assert!(e.name.is_none_or(|n| n == want.name) && e.parent.is_none_or(|p| p == seen(&dev, &want.parent)), "seed {seed}");
            assert!(e.starred.is_none_or(|s| s == want.starred) && e.trashed.is_none_or(|t| t == want.trashed), "seed {seed}");
        }
        dev.drain(&mut rng, &mut drive);
        assert_eq!(dev.notes, 0, "seed {seed}");
        for (id, want) in &dev.want {
            let real = seen(&dev, id);
            let Some(got) = drive.files.get(&real) else {
                assert!(dev.binned(id), "seed {seed}: {id} is not in Drive");
                continue;
            };
            if want.trashed && !got.trashed || !want.trashed {
                let want = File { parent: seen(&dev, &want.parent), mark: got.mark.clone(), ..want.clone() };
                // Inside a binned folder that was never sent there is nothing left to compare.
                assert_eq!(*got, want, "seed {seed}: {id}");
            }
        }
        assert!(drive.files.len() <= dev.want.len(), "seed {seed}: duplicates");
    }
}

#[test]
fn nothing_is_lost_while_others_change_the_same_items() {
    for seed in 0..6000 {
        let mut rng = Rng::new(seed ^ 0xabcd);
        let (mut drive, mut dev) = (Drive::default(), Device::default());
        for n in 0..4 {
            let f = File { name: format!("s{n}"), parent: "root".into(), folder: n < 3, made: 1, ..File::default() };
            drive.files.insert(format!("shared-{n}"), f.clone());
            dev.want.insert(format!("shared-{n}"), f);
        }
        let mut deleted: Vec<String> = Vec::new();
        let mut remote = |rng: &mut Rng, drive: &mut Drive| {
            let ids: Vec<String> = drive.files.keys().cloned().collect();
            let id = rng.pick(&ids).clone();
            match rng.below(5) {
                0 => {
                    drive.files.remove(&id);
                    deleted.push(id);
                }
                1 => {
                    let f = drive.files.get_mut(&id).unwrap();
                    (f.trashed, f.binned) = (!f.trashed, !f.trashed);
                }
                2 => drive.files.get_mut(&id).unwrap().readonly ^= true,
                3 => drive.files.get_mut(&id).unwrap().name = "remote".into(),
                _ => {
                    let to = rng.pick(&ids).clone();
                    if drive.files[&to].folder && !drive.inside(&id, &to) {
                        let f = drive.files.get_mut(&id).unwrap();
                        (f.parent, f.moved) = (to, true);
                    }
                }
            }
        };
        for _ in 0..rng.below(30) + 4 {
            match rng.below(6) {
                0 => { dev.step(&mut rng, &mut drive, true); }
                1 if !drive.files.is_empty() => remote(&mut rng, &mut drive),
                2 if rng.chance(0.3) => dev.upload(&mut rng, &mut drive),
                _ => dev.user(&mut rng, &mut drive),
            }
        }
        dev.drain(&mut rng, &mut drive);
        for (id, want) in &dev.want {
            let real = seen(&dev, id);
            if deleted.contains(&real) || want.trashed {
                continue;
            }
            let got = drive.files.get(&real);
            assert!(got.is_some() || dev.binned(id), "seed {seed}: {id} was lost");
            assert!(got.is_none_or(|f| f.made == 1), "seed {seed}");
        }
        assert!(drive.files.len() <= dev.want.len(), "seed {seed}: duplicates");
    }
}

#[test]
fn a_bin_does_not_wait_for_what_cannot_be_in_the_folder() {
    let rows = [row(1, "x", folder("X", "root")), row(2, "x", Op::Parent("g".into())), row(3, "doc", Op::Parent("g".into())), row(4, "f", Op::Bin)];
    let at = |parent: &str| Known {
        put_off: vec!["x".into()], waiting: vec!["doc".into()], good: vec!["g".into()],
        tree: [("f", "root"), ("g", "root"), ("s", "f"), ("doc", parent)].map(|t| (t.0.to_string(), t.1.to_string())).to_vec(), ..Known::default()
    };
    assert_eq!(next(&rows, &at("root")).unwrap().act, Act::Bin { id: "f".into() });
    assert_eq!(next(&rows, &at("s")), None, "its upload may have gone through in there");
}

#[test]
fn what_the_user_moved_out_of_a_binned_folder_never_goes_with_it() {
    for seed in 0..std::env::var("OUTBOX_BIN_SEEDS").ok().and_then(|n| n.parse().ok()).unwrap_or(8_000u64) {
        let mut rng = Rng::new(seed ^ 0x51ab);
        let (mut drive, mut dev) = (Drive::default(), Device { seed, lost_uploads: true, trace: std::env::var("OUTBOX_BIN_SEED").is_ok_and(|s| s == seed.to_string()), ..Device::default() });
        // Six folders, nested at random, with six documents in them.
        for n in 0..12 {
            let parent = if n == 0 || rng.chance(0.2) { "root".to_string() } else { format!("s{}", rng.below(n.min(6))) };
            let f = File { name: format!("s{n}"), parent, folder: n < 6, made: 1, ..File::default() };
            drive.files.insert(format!("s{n:}"), f.clone());
            dev.want.insert(format!("s{n:}"), f);
        }
        let (mut online, mut notes) = (rng.chance(0.3), 0);
        for _ in 0..rng.below(40) + 6 {
            if rng.chance(0.1) {
                online = !online;
            }
            let shown: Vec<String> = dev.want.keys().filter(|id| !dev.binned(id)).cloned().collect();
            match rng.below(10) {
                0..=3 if !shown.is_empty() => {
                    let id = rng.pick(&shown).clone();
                    let to = shown.iter().filter(|f| dev.want[*f].folder && !dev.inside(&id, f)).cloned().chain(["root".to_string()]).collect::<Vec<_>>();
                    let to = rng.pick(&to).clone();
                    dev.want.get_mut(&id).unwrap().parent = to.clone();
                    dev.push(&mut rng, &id, Op::Parent(to));
                }
                4 | 5 => {
                    let folders: Vec<&String> = shown.iter().filter(|f| dev.want[*f].folder).collect();
                    if !folders.is_empty() {
                        let id = (*rng.pick(&folders)).clone();
                        dev.want.get_mut(&id).unwrap().trashed = true;
                        dev.push(&mut rng, &id, Op::Bin);
                    }
                }
                6 if rng.chance(0.6) => dev.user(&mut rng, &mut drive),
                7 => {
                    // Another device deletes, bins or locks something.
                    let ids: Vec<String> = drive.files.keys().cloned().collect();
                    let id = rng.pick(&ids).clone();
                    let f = drive.files.get_mut(&id).unwrap();
                    match rng.below(4) {
                        0 | 1 => { drive.files.remove(&id); }
                        2 => (f.trashed, f.binned) = (true, true),
                        _ => f.readonly ^= true,
                    }
                    if dev.trace { println!("elsewhere {id}: {:?}", drive.files.get(&id)); }
                }
                _ if online => { dev.step(&mut rng, &mut drive, true); }
                _ => {}
            }
            if rng.chance(0.1) {
                dev.upload(&mut rng, &mut drive);
            }
            dev.check(&drive, seed);
            if drive.files.is_empty() {
                break;
            }
        }
        while !dev.rows.iter().all(|r| matches!(r.op, Op::Alias(_))) {
            if !dev.step(&mut rng, &mut drive, notes < 500) {
                assert!(!dev.docs.is_empty(), "stuck: seed {seed} {:?}", dev.rows);
                dev.upload(&mut rng, &mut drive);
            }
            notes += 1;
            assert!(notes < 2000, "never ends: seed {seed} {:?}", dev.rows);
            dev.check(&drive, seed);
        }
    }
}

#[test]
fn two_tabs_running_the_same_queue_do_not_create_twice() {
    for seed in 0..2000 {
        let mut rng = Rng::new(seed + 77);
        let (mut drive, mut dev) = (Drive::default(), Device::default());
        for _ in 0..8 {
            dev.user(&mut rng, &mut drive);
        }
        // Without locks both tabs send the first request; the rows are deleted twice, which changes nothing.
        dev.known.waiting = dev.docs.clone();
        if let Some(step) = next(&dev.rows, &dev.known) {
            if !step.id.starts_with(LOCAL) {
                drive.run(&step.act);
            }
        }
        dev.drain(&mut rng, &mut drive);
        assert!(drive.files.len() <= dev.want.len() && drive.files.values().all(|f| f.made == 1), "seed {seed}");
    }
}
