//! What it knows about the work on each notebook without being told: the files that were open beside it, how often and
//! at which page, and the notes that the model takes for itself. It stays on this device, like `past`, and goes with
//! the connection to the model.

use super::files::File;
use crate::host::LsOp;
use crate::shell::json::Json;
use crate::testapi::json_str;
use crate::Host;

/// `[{d: document, f: [[id, name, mime, key, page, times, last use in ms]…], n: [note…]}…]`, the one used last at the end.
const LS: &str = "inhouse_agent_desk";
const NOTEBOOKS: usize = 60;
const FILES: usize = 8;
const NOTES: usize = 12;
const NOTE: usize = 240;
/// Opened again within this time it is the same use, in milliseconds.
const SAME: f64 = 30.0 * 60_000.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Used {
    pub file: File,
    pub page: u32,
    pub times: u32,
    pub last: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Desk {
    doc: String,
    /// The one used most first.
    pub files: Vec<Used>,
    pub notes: Vec<String>,
}

fn all(host: &mut dyn Host) -> Vec<Desk> {
    let Some(j) = host.ls(LsOp::Get, LS, None).and_then(|s| Json::parse(&s)) else { return Vec::new() };
    let word = |j: Option<&Json>| j.and_then(Json::as_str).unwrap_or("").to_string();
    let n = |j: Option<&Json>| j.and_then(Json::as_f64).unwrap_or(0.0);
    j.items().iter().map(|d| Desk {
        doc: d.text("d").into(),
        files: d.get("f").map(Json::items).unwrap_or_default().iter().map(|f| {
            let f = f.items();
            Used { file: File { id: word(f.first()), name: word(f.get(1)), mime: word(f.get(2)), key: word(f.get(3)) }, page: n(f.get(4)) as u32, times: n(f.get(5)) as u32, last: n(f.get(6)) }
        }).collect(),
        notes: d.get("n").map(Json::items).unwrap_or_default().iter().map(|t| word(Some(t))).collect(),
    }).collect()
}

fn change(host: &mut dyn Host, doc: &str, f: impl FnOnce(&mut Desk)) {
    if doc.is_empty() {
        return;
    }
    let mut every = all(host);
    let mut d = every.iter().position(|d| d.doc == doc).map(|i| every.remove(i)).unwrap_or_default();
    d.doc = doc.into();
    f(&mut d);
    if !d.files.is_empty() || !d.notes.is_empty() {
        every.push(d);
    }
    every.drain(..every.len().saturating_sub(NOTEBOOKS));
    let text: Vec<String> = every.iter().map(|d| {
        let files: Vec<String> = d.files.iter().map(|u| format!("[{},{},{},{},{},{},{:.0}]", json_str(&u.file.id), json_str(&u.file.name), json_str(&u.file.mime), json_str(&u.file.key), u.page, u.times, u.last)).collect();
        let notes: Vec<String> = d.notes.iter().map(|n| json_str(n)).collect();
        format!("{{\"d\":{},\"f\":[{}],\"n\":[{}]}}", json_str(&d.doc), files.join(","), notes.join(","))
    }).collect();
    host.ls(LsOp::Set, LS, Some(&format!("[{}]", text.join(","))));
}

/// Sorts a few of them; a sort of the library for each of these would take 6 KB.
fn order(v: &mut [Used], before: fn(&Used, &Used) -> bool) {
    for i in 1..v.len() {
        let mut k = i;
        while k > 0 && before(&v[k], &v[k - 1]) {
            v.swap(k, k - 1);
            k -= 1;
        }
    }
}

pub fn of(host: &mut dyn Host, doc: &str) -> Desk { all(host).into_iter().find(|d| d.doc == doc).unwrap_or_default() }

/// The files used last beside other notebooks, the latest first.
pub fn elsewhere(host: &mut dyn Host, doc: &str) -> Vec<Used> {
    let every = all(host);
    let here: Vec<&str> = every.iter().filter(|d| d.doc == doc).flat_map(|d| d.files.iter().map(|u| u.file.id.as_str())).collect();
    let mut other: Vec<Used> = every.iter().filter(|d| d.doc != doc).flat_map(|d| d.files.iter().filter(|u| !here.contains(&u.file.id.as_str())).cloned()).collect();
    order(&mut other, |a, b| a.last > b.last);
    let mut seen = Vec::new();
    other.retain(|u| { let new = !seen.contains(&u.file.id); seen.push(u.file.id.clone()); new });
    other.truncate(5);
    other
}

/// `file` is open beside the notebook `doc`, at `page`.
pub fn used(host: &mut dyn Host, doc: &str, file: &File, page: u32) {
    let now = host.time();
    change(host, doc, |d| {
        let mut u = d.files.iter().position(|u| u.file.id == file.id).map(|i| d.files.remove(i)).unwrap_or(Used { file: file.clone(), page, times: 0, last: 0.0 });
        if now - u.last > SAME {
            u.times += 1;
        }
        (u.file, u.page, u.last) = (file.clone(), page.max(1), now);
        // The least used and oldest makes room, never the one that is open now.
        order(&mut d.files, |a, b| (a.times, a.last) > (b.times, b.last));
        d.files.truncate(FILES - 1);
        d.files.push(u);
        order(&mut d.files, |a, b| (a.times, a.last) > (b.times, b.last));
    });
}

/// A note of the model for itself; one that it writes again with the same beginning takes the place of the old one.
pub fn note(host: &mut dyn Host, doc: &str, text: &str) {
    let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(NOTE).collect();
    if text.is_empty() {
        return;
    }
    let start = |t: &str| t.split(':').next().filter(|s| s.len() < t.len()).map(str::to_lowercase);
    change(host, doc, |d| {
        d.notes.retain(|n| *n != text && (start(n).is_none() || start(n) != start(&text)));
        d.notes.push(text);
        d.notes.drain(..d.notes.len().saturating_sub(NOTES));
    });
}

/// Forgets the note `i`.
pub fn drop(host: &mut dyn Host, doc: &str, i: usize) {
    change(host, doc, |d| if i < d.notes.len() { d.notes.remove(i); });
}

/// For the model: the files used here and lately on other notebooks, if it may read Drive, and its notes.
pub fn told(d: &Desk, other: &[Used], drive: bool) -> String {
    let mut t = String::new();
    let mut files = |title: &str, files: &[Used]| if drive && !files.is_empty() {
        t += &format!(" {title}, as id | name | kind | times opened | page they were at; you can open them without a search:");
        for u in files {
            t += &format!("\n{} | {} | {} | {} | {}", u.file.id, u.file.name, super::files::kind(&u.file.mime), u.times, u.page);
        }
        t.push('\n');
    };
    files("Files they work with on this notebook, the most used first", &d.files);
    files("Files they used lately with other notebooks", other);
    if !d.notes.is_empty() {
        t += &format!(" Your own notes about this notebook:\n- {}\n", d.notes.join("\n- "));
    }
    t
}

pub fn forget(host: &mut dyn Host) { host.ls(LsOp::Remove, LS, None); }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::FakeHost;

    fn file(id: &str) -> File { File { id: id.into(), name: format!("\"{id}\".pdf"), mime: "application/pdf".into(), key: String::new() } }

    #[test]
    fn the_files_of_a_notebook_come_back_with_their_page_the_most_used_first() {
        let mut h = FakeHost::default();
        used(&mut h, "", &file("x"), 1);
        assert_eq!(of(&mut h, "a"), Desk::default());
        for (id, page) in [("book", 3), ("book", 14), ("index", 1)] {
            used(&mut h, "a", &file(id), page);
        }
        let at = |h: &mut FakeHost, doc: &str| of(h, doc).files.iter().map(|u| (u.file.id.clone(), u.page, u.times)).collect::<Vec<_>>();
        h.time += SAME + 1.0;
        used(&mut h, "a", &file("book"), 20);
        assert_eq!(at(&mut h, "a"), [("book".into(), 20, 2), ("index".into(), 1, 1)]);
        used(&mut h, "b", &file("other"), 2);
        used(&mut h, "b", &file("book"), 7);
        assert_eq!(elsewhere(&mut h, "a").iter().map(|u| u.file.id.as_str()).collect::<Vec<_>>(), ["other"]);
        // However many come after it, the one they always use stays.
        for i in 0..20 {
            h.time += 1.0;
            used(&mut h, "a", &file(&format!("f{i}")), 1);
        }
        let all = at(&mut h, "a");
        assert_eq!((all.len(), all[0].0.as_str(), all.iter().any(|f| f.0 == "f19")), (FILES, "book", true));
    }

    #[test]
    fn notes_are_kept_short_and_a_newer_one_of_the_same_thing_replaces_the_old() {
        let mut h = FakeHost::default();
        note(&mut h, "a", " ");
        note(&mut h, "a", "Exercise sheet: they are at 12");
        note(&mut h, "a", "He confuses\n sin and cos");
        note(&mut h, "a", "exercise sheet: they are at 15");
        assert_eq!(of(&mut h, "a").notes, ["He confuses sin and cos", "exercise sheet: they are at 15"]);
        drop(&mut h, "a", 0);
        drop(&mut h, "a", 7);
        assert_eq!(of(&mut h, "a").notes.len(), 1);
        for i in 0..30 {
            note(&mut h, "a", &format!("{i} {}", "x".repeat(400)));
        }
        assert_eq!((of(&mut h, "a").notes.len(), of(&mut h, "a").notes[0].len()), (NOTES, NOTE));
        forget(&mut h);
        assert_eq!(of(&mut h, "a"), Desk::default());
    }
}
