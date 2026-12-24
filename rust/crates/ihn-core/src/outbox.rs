//! The library's operation queue as a pure model: what is queued ([`Row`]), what the library shows meanwhile
//! ([`edits`]) and what goes to Drive next ([`next`]). The executor and the storage are `ihn-app::drive::queue`.
//!
//! A row is one change of one item and is never rewritten: a change is durable once its row is stored, a request is
//! done once the rows it covers are deleted, and tabs only add rows. Several rows of the same field are one request
//! (the last one wins). Every request can be repeated: creations carry their final Drive id (or, when the device had
//! none left, a mark that is searched for first), everything else sets an absolute value.

use crate::catalog::{Entry, FOLDER};

/// Ids given on this device when no reserved Drive id was left; replaced once Drive has given one ([`Op::Alias`]).
pub const LOCAL: &str = "local-";

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// A folder, or with `size` a device file whose bytes are stored beside the queue.
    Create { name: String, parent: String, mime: String, size: f64, at: String },
    Name(String),
    Parent(String),
    Star(bool),
    Color(String),
    Bin,
    /// Back from the bin, into these parents.
    Restore(Vec<String>),
    /// The Drive id of a [`LOCAL`] item.
    Alias(String),
}

impl Op {
    /// Rows of one field replace each other.
    fn field(&self) -> u8 {
        match self {
            Op::Create { .. } => 0,
            Op::Name(_) => 1,
            Op::Parent(_) => 2,
            Op::Star(_) => 3,
            Op::Color(_) => 4,
            Op::Bin | Op::Restore(_) => 5,
            Op::Alias(_) => 6,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// Storage key: rows sort in the order they were queued.
    pub key: String,
    pub id: String,
    pub op: Op,
    /// Queued without a connection: the target folder is looked at before anything is put into it.
    pub offline: bool,
}

/// What the queue changes about an item until Drive has it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edit {
    pub create: Option<Entry>,
    pub name: Option<String>,
    pub parent: Option<String>,
    pub starred: Option<bool>,
    pub color: Option<String>,
    pub trashed: Option<bool>,
    /// Already in Drive: only shields the library from listings that are older than the change.
    pub settled: bool,
}

impl Edit {
    pub fn apply(&self, e: &mut Entry) {
        if let Some(name) = &self.name {
            e.name = name.clone();
        }
        if let Some(parent) = &self.parent {
            e.parents = Some(vec![parent.clone()]);
        }
        if let Some(starred) = self.starred {
            e.starred = starred;
        }
        if let Some(color) = &self.color {
            e.folder_color = color.clone();
        }
        if let Some(trashed) = self.trashed {
            e.trashed = trashed;
        }
    }
}

fn alias<'a>(rows: &'a [Row], id: &'a str) -> &'a str {
    if !id.starts_with(LOCAL) {
        return id;
    }
    rows.iter().find_map(|r| match &r.op {
        Op::Alias(real) if r.id == id => Some(real.as_str()),
        _ => None,
    }).unwrap_or(id)
}

/// `rows` with every local id that has its Drive id by now replaced, in queue order.
pub fn resolved(rows: &[Row]) -> Vec<Row> {
    let mut list: Vec<Row> = rows.iter().filter(|r| !matches!(r.op, Op::Alias(_))).cloned().collect();
    crate::sort::by(&mut list, |a, b| a.key.cmp(&b.key));
    for r in &mut list {
        r.id = alias(rows, &r.id).to_string();
        if let Op::Create { parent, .. } | Op::Parent(parent) = &mut r.op {
            *parent = alias(rows, parent).to_string();
        }
    }
    list
}

/// What the library shows on top of Drive's own state, by item id.
pub fn edits(rows: &[Row]) -> Vec<(String, Edit)> {
    let mut out: Vec<(String, Edit)> = Vec::new();
    for r in resolved(rows) {
        let at = match out.iter().position(|e| e.0 == r.id) {
            Some(at) => at,
            None => {
                out.push((r.id.clone(), Edit::default()));
                out.len() - 1
            }
        };
        fold(&mut out[at].1, &r);
    }
    out
}

fn fold(e: &mut Edit, r: &Row) {
    match &r.op {
        Op::Create { name, parent, mime, at, .. } => {
            e.create = Some(Entry {
                id: r.id.clone(), name: name.clone(), mime: mime.clone(), modified: at.clone(), created: at.clone(),
                parents: Some(vec![parent.clone()]), owned_by_me: Some(true), pending: true, ..Entry::default()
            });
        }
        Op::Name(v) => e.name = Some(v.clone()),
        Op::Parent(v) => e.parent = Some(v.clone()),
        Op::Star(v) => e.starred = Some(*v),
        Op::Color(v) => e.color = Some(v.clone()),
        Op::Bin => e.trashed = Some(true),
        Op::Restore(_) => e.trashed = Some(false),
        Op::Alias(_) => {}
    }
}

/// What the executor knows besides the rows.
#[derive(Clone, Debug, Default)]
pub struct Known {
    /// Documents of this device that Drive does not have yet: their own upload creates them, the queue waits.
    pub waiting: Vec<String>,
    /// Folders seen to accept items.
    pub good: Vec<String>,
    /// Folders that are gone, in the bin or closed to this account.
    pub lost: Vec<String>,
    /// Items that may not go where they should, while a folder they may be in waits for the bin.
    pub refused: Vec<String>,
    /// Creations Drive refuses for now (it is full): skipped, with what depends on them, so that the rest goes on.
    pub put_off: Vec<String>,
    /// `(item, its parent)` of the library's folders and of the documents in `waiting` (empty while it is not known completely); needed only while
    /// something goes to the bin or comes back.
    pub tree: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// Is this folder there, and not in the bin?
    Look(String),
    /// `id` starts with [`LOCAL`]: search for the mark first, then create without an id.
    Folder { id: String, name: String, parent: String, color: String },
    Upload { id: String, name: String, parent: String, mime: String, size: f64 },
    Name { id: String, name: String },
    Parent { id: String, folder: String },
    Star { id: String, on: bool },
    Color { id: String, color: String },
    Bin { id: String },
    Restore { id: String, parents: Vec<String> },
    /// Nothing to send: the rows of `done` are over.
    Drop,
}

/// One request and what it settles.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub act: Act,
    pub id: String,
    /// Keys to delete when Drive has it.
    pub done: Vec<String>,
    /// Keys to delete instead when an earlier attempt to create it turns out to have gone through: its answer was
    /// lost, possibly before later changes were queued, so those are sent.
    pub exists: Vec<String>,
    /// What to write into the stored entry.
    pub edit: Edit,
    /// The folder it was meant for is lost: it goes to My Drive, which is worth telling.
    pub fallback: bool,
    /// A move: folders that go to the bin after it (their `Bin` rows). It may be leaving one of them, so they stay
    /// when it cannot leave.
    pub bins: Vec<String>,
}

pub fn is_root(id: &str) -> bool { id.is_empty() || id == "root" }

/// The next request, or `None` when nothing can be done now (empty, or everything waits for documents).
pub fn next(rows: &[Row], known: &Known) -> Option<Step> {
    let list = resolved(rows);
    let creating = |id: &str| list.iter().any(|r| r.id == id && matches!(r.op, Op::Create { .. }));
    let has = |v: &[String], id: &str| v.iter().any(|x| x == id);
    let parent_of = |id: &str| list.iter().rev().filter(|r| r.id == id).find_map(|r| match &r.op {
        Op::Create { parent, .. } | Op::Parent(parent) => Some(parent.as_str()),
        _ => None,
    }).or_else(|| known.tree.iter().find(|t| t.0 == id).map(|t| t.1.as_str()));
    // Another item still goes into this folder, at any depth.
    let expects = |id: &str| list.iter().any(|r| r.id != id && match &r.op {
        Op::Create { parent, .. } | Op::Parent(parent) => {
            let (mut up, mut hops) = (Some(parent.as_str()), 0);
            while let Some(at) = up.filter(|at| *at != id && !is_root(at) && hops < 64) {
                up = parent_of(at);
                hops += 1;
            }
            up == Some(id)
        }
        _ => false,
    });
    // Is this folder, or one around it, on its way into the bin (`true`) or back from it?
    let binning = |id: &str| -> Option<bool> {
        let (mut up, mut hops) = (Some(id), 0);
        while let Some(at) = up.filter(|at| !is_root(at) && hops < 64) {
            if let Some(r) = list.iter().rev().find(|r| r.id == at && r.op.field() == 5) {
                return Some(r.op == Op::Bin);
            }
            up = parent_of(at);
            hops += 1;
        }
        None
    };
    let is_folder = |id: &str| known.tree.is_empty() || creating(id) || known.tree.iter().any(|t| t.0 == id);
    // May this moved item still be in the folder in Drive? A creation can only be where its own rows say (`expects`),
    // a document that waits for its upload where its entry says. Anything else: only its move tells.
    let may_hold = |folder: &str, item: &str| {
        if creating(item) {
            return false;
        }
        let up = |id: &str| known.tree.iter().find(|t| t.0 == id).map(|t| t.1.as_str());
        if !has(&known.waiting, item) || up(item).is_none() {
            return true;
        }
        let (mut at, mut hops) = (up(item), 0);
        while let Some(id) = at.filter(|id| *id != folder && hops < 64) {
            at = up(id);
            hops += 1;
        }
        at == Some(folder)
    };
    // An empty folder made and binned before it was ever sent. A device file is uploaded first: it stays in the bin.
    let cancelled = |id: &str| !id.starts_with(LOCAL) && !expects(id) && list.iter().any(|r| r.id == id && matches!(&r.op, Op::Create { mime, .. } if mime == FOLDER));
    for (i, r) in list.iter().enumerate() {
        let field = r.op.field();
        if has(&known.waiting, &r.id) || list[i + 1..].iter().any(|l| l.id == r.id && l.op.field() == field) {
            continue;
        }
        let same = |keep: &dyn Fn(&Row) -> bool| -> Vec<String> { list.iter().filter(|l| l.id == r.id && keep(l)).map(|l| l.key.clone()).collect() };
        let mut step = Step { act: Act::Drop, id: r.id.clone(), done: same(&|l| l.op.field() == field), exists: Vec::new(), edit: Edit::default(), fallback: false, bins: Vec::new() };
        let created = creating(&r.id);
        if field != 0 && created {
            // Never sent and already in the bin: one request tells whether an earlier attempt went through.
            if r.op == Op::Bin && cancelled(&r.id) {
                step.done = same(&|_| true);
                step.exists = same(&|l| matches!(l.op.field(), 0 | 5));
                step.edit.trashed = Some(true);
                step.act = Act::Bin { id: r.id.clone() };
                return Some(step);
            }
            continue; // its creation comes first
        }
        let id = r.id.clone();
        // The folder an item goes to: `Err` = wait for it, or look at it first.
        let place = |folder: &str, offline: bool| -> Result<(String, bool), Option<Act>> {
            if is_root(folder) {
                Ok(("root".into(), false))
            } else if has(&known.lost, folder) || has(&known.refused, &r.id) {
                Ok(("root".into(), true))
            } else if creating(folder) || binning(folder) == Some(false) {
                Err(None)
            } else if offline && !has(&known.good, folder) && binning(folder).is_none() {
                Err(Some(Act::Look(folder.to_string())))
            } else {
                Ok((folder.to_string(), false))
            }
        };
        match &r.op {
            Op::Create { mime, size, .. } => {
                let mut e = Edit::default();
                list.iter().filter(|l| l.id == r.id).for_each(|l| fold(&mut e, l));
                if e.trashed == Some(true) && cancelled(&r.id) || has(&known.put_off, &r.id) {
                    continue; // answered by its Bin row, or tried again later
                }
                let own = e.create.as_ref().and_then(|c| c.parents.as_ref()?.first().cloned()).unwrap_or_default();
                let mut folder = e.parent.clone().unwrap_or(own);
                let offline = list.iter().any(|l| l.id == r.id && l.offline);
                // Folders created here and then moved into each other: the ring is opened at My Drive.
                let (mut up, mut hops) = (folder.clone(), 0);
                while creating(&up) && hops <= list.len() {
                    if up == r.id {
                        folder = "root".into();
                        break;
                    }
                    hops += 1;
                    up = parent_of(&up).unwrap_or_default().to_string();
                }
                let (parent, fallback) = match place(&folder, offline) {
                    Ok(place) => place,
                    Err(None) => continue,
                    Err(Some(look)) => {
                        step.act = look;
                        return Some(step);
                    }
                };
                let name = e.name.clone().or(e.create.as_ref().map(|c| c.name.clone())).unwrap_or_default();
                let color = e.color.clone().unwrap_or_default();
                // Star and bin are requests of their own; a restore of something never sent is over with it.
                let binned = e.trashed == Some(true);
                step.done = same(&|l| !(matches!(l.op, Op::Star(_)) || binned && l.op.field() == 5));
                step.exists = same(&|l| l.op.field() == 0);
                step.fallback = fallback;
                e.parent = Some(parent.clone());
                (e.starred, e.trashed) = (None, None);
                step.edit = e;
                step.act = if mime == FOLDER { Act::Folder { id, name, parent, color } } else { Act::Upload { id, name, parent, mime: mime.clone(), size: *size } };
            }
            Op::Name(name) => {
                step.edit.name = Some(name.clone());
                step.act = Act::Name { id, name: name.clone() };
            }
            Op::Parent(folder) => {
                step.bins = list.iter().filter(|l| l.id != r.id && l.op == Op::Bin && is_folder(&l.id)).map(|l| l.key.clone()).collect();
                match place(folder, r.offline) {
                    // Without its destination it stays where Drive has it, unless that may be a folder the user has
                    // put in the bin since: then it goes to My Drive.
                    Ok((_, true)) if step.bins.is_empty() => step.fallback = true,
                    Ok((folder, lost)) => {
                        step.fallback = lost;
                        step.edit.parent = Some(folder.clone());
                        step.act = Act::Parent { id, folder };
                    }
                    Err(None) => continue,
                    Err(Some(look)) => step.act = look,
                }
            }
            Op::Star(on) => {
                step.edit.starred = Some(*on);
                step.act = Act::Star { id, on: *on };
            }
            Op::Color(color) => {
                step.edit.color = Some(color.clone());
                step.act = Act::Color { id, color: color.clone() };
            }
            Op::Bin => {
                // What still goes into it belongs into the bin with it. What was moved out may still be in it, at any
                // depth: where a moved item is now is only certain once Drive has the move, so all of them come first.
                if is_folder(&r.id) && (expects(&r.id) || list.iter().any(|l| l.id != r.id && matches!(l.op, Op::Parent(_)) && may_hold(&r.id, &l.id))) {
                    continue;
                }
                step.edit.trashed = Some(true);
                step.act = Act::Bin { id };
            }
            Op::Restore(parents) => {
                step.edit.trashed = Some(false);
                step.act = Act::Restore { id, parents: parents.clone() };
            }
            Op::Alias(_) => {}
        }
        return Some(step);
    }
    None
}

/// Drive's answer to a [`Step`], as far as the queue cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Done,
    /// A creation's id is taken: an earlier attempt went through.
    Exists,
    /// The item (for [`Act::Look`] the folder) is not in Drive any more.
    Missing,
    /// The folder of a creation or a move is gone or closed.
    NoFolder,
    /// This account may not do it.
    Denied,
    /// This creation does not succeed for now, which says nothing about other requests.
    Refused,
    /// Try again: no connection, busy, or anything that is not about this request.
    Later,
}

/// Something the user has to know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    /// Its folder is lost: it was created in My Drive.
    InMyDrive,
    /// Its destination is lost: it was not moved.
    NotMoved,
    Gone,
    Denied,
}

/// What an answer changes: rows to delete, whether [`Step::edit`] is Drive's state now, a message.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    pub delete: Vec<String>,
    pub commit: bool,
    pub note: Option<Note>,
    pub retry: bool,
}

pub fn settle(step: &Step, answer: Answer, known: &mut Known) -> Outcome {
    let over = |note: Option<Note>| Outcome { delete: step.done.clone(), note, ..Outcome::default() };
    let done = Outcome { commit: true, ..over(step.fallback.then_some(Note::InMyDrive)) };
    let retry = Outcome { retry: true, ..Outcome::default() };
    match (&step.act, answer) {
        (Act::Folder { .. } | Act::Upload { .. }, Answer::Refused) => {
            known.put_off.push(step.id.clone());
            Outcome::default()
        }
        (_, Answer::Later | Answer::Refused) => retry,
        (Act::Drop, _) => over(step.fallback.then_some(Note::NotMoved)),
        (Act::Look(folder), a) => {
            if a == Answer::Done { &mut known.good } else { &mut known.lost }.push(folder.clone());
            Outcome::default()
        }
        (Act::Folder { .. } | Act::Upload { .. }, Answer::Exists) | (Act::Bin { .. }, Answer::Done) if !step.exists.is_empty() => Outcome { delete: step.exists.clone(), note: None, ..done },
        (_, Answer::Done | Answer::Exists) => done,
        // A creation is never given up: without its folder it goes to My Drive, and there it is tried again.
        (Act::Folder { parent, .. } | Act::Upload { parent, .. }, _) if is_root(parent) => {
            known.put_off.push(step.id.clone());
            Outcome::default()
        }
        (Act::Parent { folder, .. }, Answer::NoFolder) if is_root(folder) => over(Some(Note::Gone)),
        (Act::Parent { folder, .. }, Answer::Denied) if !step.bins.is_empty() => {
            if is_root(folder) {
                // It cannot leave: the folders stay with it.
                let mut out = over(Some(Note::Denied));
                out.delete.extend(step.bins.iter().cloned());
                return out;
            }
            known.refused.push(step.id.clone());
            Outcome::default()
        }
        (Act::Folder { parent: folder, .. } | Act::Upload { parent: folder, .. }, _) | (Act::Parent { folder, .. }, Answer::NoFolder) => {
            known.lost.push(folder.clone());
            Outcome::default()
        }
        (Act::Bin { .. }, Answer::Missing) => Outcome { commit: true, ..over(None) },
        (_, Answer::Missing | Answer::NoFolder) => over(Some(Note::Gone)),
        (_, Answer::Denied) => over(Some(Note::Denied)),
    }
}

/// Alias rows nobody refers to any more.
pub fn spent_aliases(rows: &[Row]) -> Vec<String> {
    let used = |id: &str| rows.iter().any(|r| match &r.op {
        Op::Alias(_) => false,
        Op::Create { parent, .. } | Op::Parent(parent) => r.id == id || parent == id,
        _ => r.id == id,
    });
    rows.iter().filter(|r| matches!(r.op, Op::Alias(_)) && !used(&r.id)).map(|r| r.key.clone()).collect()
}

#[cfg(test)]
#[path = "outbox_tests.rs"]
mod tests;
