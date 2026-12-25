//! The companion's look into the person's Google Drive, when they allow it: the model asks for a list of files or for
//! pages of one of them, gets them as text and pictures, and goes on thinking. It can only read: every request here
//! is a `GET` made by [`read`].

use super::talk::{Errand, Turn};
use crate::doc::open::pdf as pdfjs;
use crate::drive::client::{self, Req};
use crate::shell::fx::{self, Response};
use crate::shell::json::Json;
use crate::{App, Host, Io, Mod};
use ihn_core::codec::{b64_encode, Reader};

const FILES: &str = "https://www.googleapis.com/drive/v3/files";
/// Errors that are an answer for the model, not a problem of the connection to Drive.
const ACCEPT: &[i32] = &[400, 403, 404, 410, 413, 416, 429, 500, 502, 503];
/// Pages shown at once, and the longest side of their pictures.
const PAGES: usize = 4;
pub const SIDE: f64 = 1300.0;
/// Characters of a text file, and bytes of a picture.
const TEXT: usize = 24_000;
const PICTURE: f64 = 4e6;
/// Times the model may look something up for one answer.
pub const STEPS: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub key: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Step {
    #[default]
    Idle,
    /// A Drive request: the list, a text file, or the bytes of a PDF or a picture.
    List,
    Text,
    Download,
    /// The PDF: opening it, the size of the page, drawing it.
    Open,
    Measure,
    Draw,
    /// The bytes of a picture.
    Read,
}

#[derive(Default)]
pub struct Files {
    /// What was looked up so far, as the conversation with the model.
    pub turns: Vec<Turn>,
    known: Vec<File>,
    step: Step,
    req: u32,
    file: usize,
    pages: Vec<u32>,
    pictures: Vec<String>,
    /// A blob on its way through [`Step::Open`] or [`Step::Read`].
    blob: u32,
    /// The open PDF: its file, handle and number of pages.
    pdf: Option<(usize, u32, u32)>,
    /// That PDF belongs to the pane beside the notebook.
    lent: bool,
}

impl Files {
    /// With what the pane beside the notebook shows, which needs no second look for it, and the files used before.
    pub fn with(open: Option<(&File, Option<(u32, u32)>)>, before: Vec<File>) -> Files {
        let mut f = Files { known: before, ..Files::default() };
        if let Some((file, pdf)) = open {
            f.known.retain(|k| k.id != file.id);
            f.known.insert(0, file.clone());
            (f.pdf, f.lent) = (pdf.map(|p| (0, p.0, p.1)), pdf.is_some());
        }
        f
    }
    /// A file that a list showed, with its PDF if that is the one open: it is the caller's from now on.
    pub fn take(&mut self, id: &str) -> Option<(File, Option<(u32, u32)>)> {
        let at = self.known.iter().position(|k| k.id == id)?;
        let pdf = self.pdf.filter(|p| p.0 == at && !self.lent).map(|p| (p.1, p.2));
        if pdf.is_some() {
            self.pdf = None;
        }
        Some((self.known[at].clone(), pdf))
    }
}

pub fn kind(mime: &str) -> &'static str {
    match mime {
        "application/pdf" => "PDF",
        "application/vnd.google-apps.document" => "Google document",
        "application/vnd.google-apps.spreadsheet" => "Google spreadsheet",
        "application/vnd.google-apps.presentation" => "Google slides",
        m if m.starts_with("image/") => "picture",
        m if m.starts_with("text/") => "text",
        _ => "cannot be opened here",
    }
}

fn state(app: &mut App) -> Option<&mut Files> { app.st.agent.asking.as_mut().map(|a| &mut a.files) }

/// What it is doing, for the panel.
pub fn doing(f: &Files) -> Option<String> {
    match f.step {
        Step::Idle => None,
        Step::List => Some("Searching Drive…".into()),
        _ => Some(format!("Reading {}…", f.known.get(f.file).map_or("", |k| &k.name))),
    }
}

/// The only kind of request that goes to Drive from here.
pub fn get(url: &str, blob: bool) -> Req { Req { accept: ACCEPT, blob, timeout_ms: 120_000.0, body_idle_ms: 30_000.0, ..Req::get(url) } }

/// Where the content of `k` is: itself, or a Google document as a PDF. `None`: it cannot be opened.
pub fn content_url(k: &File) -> Option<String> {
    let of = format!("{FILES}/{}", fx::url_encode(&k.id));
    let key = if k.key.is_empty() { String::new() } else { format!("&resourceKey={}", fx::url_encode(&k.key)) };
    match kind(&k.mime) {
        "text" | "PDF" | "picture" => Some(format!("{of}?alt=media{key}")),
        what if what.starts_with("Google") => Some(format!("{of}/export?mimeType=application%2Fpdf{key}")),
        _ => None,
    }
}

fn read(app: &mut App, host: &mut dyn Host, url: &str, blob: bool, step: Step) {
    let req = client::request(app, host, Mod::Agent, get(url, blob));
    if let Some(f) = state(app) {
        (f.step, f.req) = (step, req);
    }
}

fn list_url(words: &str) -> String {
    let words = words.trim().replace('\\', "\\\\").replace('\'', "\\'");
    let (q, order) = if words.is_empty() { (String::new(), "&orderBy=modifiedTime desc") } else { (format!(" and (name contains '{words}' or fullText contains '{words}')"), "") };
    let q = format!("trashed=false and mimeType!='application/vnd.google-apps.folder'{q}");
    format!("{FILES}?q={}{order}&pageSize=20&fields=files(id,name,mimeType,modifiedTime,resourceKey)", fx::url_encode(&q))
}

/// Does what the model asked for with `asked`; [`super::think`] follows.
pub fn start(app: &mut App, host: &mut dyn Host, asked: &str, errand: Errand) {
    let Some(f) = state(app) else { return };
    f.turns.push(Turn { asked: asked.trim().chars().take(2000).collect(), ..Turn::default() });
    match errand {
        Errand::Look(_) | Errand::Near(..) => done(app, host, String::new()), // `leaves` does this one
        Errand::Find(words) => {
            let words: String = words.chars().take(200).collect();
            read(app, host, &list_url(&words), false, Step::List);
        }
        Errand::Open(id, pages) => {
            // Only what a list showed: the model does not make up files.
            let Some(at) = f.known.iter().position(|k| k.id == id) else { return done(app, host, "There is no such file in the lists you got. Find it first.".into()) };
            f.file = at;
            f.pages = pages.into_iter().filter(|&p| p > 0).take(PAGES).collect();
            if f.pages.is_empty() {
                f.pages = (1..=PAGES as u32).collect();
            }
            if f.pdf.is_some_and(|p| p.0 == at) {
                return draw(app, host);
            }
            let k = &f.known[at];
            match (kind(&k.mime), content_url(k)) {
                ("text", Some(url)) => read(app, host, &url, false, Step::Text),
                (_, Some(url)) => read(app, host, &url, true, Step::Download),
                _ => done(app, host, "This kind of file cannot be opened here.".into()),
            }
        }
    }
}

/// The answer of this step is complete: the model goes on.
fn done(app: &mut App, host: &mut dyn Host, text: String) {
    let Some(f) = state(app) else { return };
    f.step = Step::Idle;
    let left = STEPS.saturating_sub(f.turns.len());
    let pictures = std::mem::take(&mut f.pictures);
    if let Some(t) = f.turns.last_mut() {
        t.text = if left == 0 { format!("{text}\nYou cannot look up anything else: answer now.") } else { text };
        t.pictures = pictures;
    }
    super::think(app, host);
}

/// The next of the pages asked for, or the end.
fn draw(app: &mut App, host: &mut dyn Host) {
    let req = app.req(Mod::Agent);
    let Some(f) = state(app) else { return };
    let Some((file, pdf, count)) = f.pdf else { return };
    f.pages.retain(|&p| p <= count);
    if let Some(&page) = f.pages.get(f.pictures.len()) {
        (f.step, f.req) = (Step::Measure, req);
        return pdfjs::pages(host.out(), req, pdf, page, 1);
    }
    let name = &f.known[file].name;
    let text = match f.pages.is_empty() {
        true => format!("\"{name}\" has {count} pages; the ones you asked for do not exist."),
        false => format!("\"{name}\", {count} pages in all. The pictures are its pages {}.", f.pages.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")),
    };
    done(app, host, text);
}

/// Takes the results of its own requests.
pub fn io(app: &mut App, host: &mut dyn Host, io: &Io) -> bool {
    let next = app.req(Mod::Agent);
    let Some(f) = state(app).filter(|f| f.step != Step::Idle && f.req == io.req) else { return false };
    let good = if matches!(f.step, Step::List | Step::Text | Step::Download) { (200..300).contains(&io.status) } else { io.status >= 0 };
    if !good {
        let what = match (f.step, io.status) {
            (Step::Open | Step::Measure | Step::Draw | Step::Read, _) => "The file could not be read.",
            (_, 403) => "Drive does not let this file be read.",
            (_, 404) => "The file is not there any more.",
            _ => "Drive did not answer.",
        };
        let blob = std::mem::take(&mut f.blob);
        for obj in [blob, io.obj].into_iter().filter(|&o| o != 0) {
            host.out().obj_release(obj);
        }
        done(app, host, what.into());
        return true;
    }
    match f.step {
        Step::Idle => {}
        Step::List => {
            let json = Json::parse(Response::parse(io.data).text()).unwrap_or(Json::Null);
            let mut lines = String::new();
            for j in json.get("files").map_or(&[][..], |l| l.items()) {
                let k = File { id: j.text("id").into(), name: j.text("name").into(), mime: j.text("mimeType").into(), key: j.text("resourceKey").into() };
                let day: String = j.text("modifiedTime").chars().take(10).collect();
                lines += &format!("\n{} | {} | {} | {day}", k.id, k.name, kind(&k.mime));
                if !f.known.contains(&k) {
                    f.known.push(k);
                }
            }
            done(app, host, if lines.is_empty() { "No files were found.".into() } else { format!("id | name | kind | last change{lines}") });
        }
        Step::Text => {
            let text = Response::parse(io.data).text();
            let text = format!("\"{}\":\n{}{}", f.known[f.file].name, text.chars().take(TEXT).collect::<String>(), if text.chars().nth(TEXT).is_some() { "\n(cut here)" } else { "" });
            done(app, host, text);
        }
        Step::Download if kind(&f.known[f.file].mime) == "picture" => {
            f.pages.clear();
            f.blob = io.obj;
            if Response::parse(io.data).blob_size() > PICTURE {
                host.out().obj_release(std::mem::take(&mut f.blob));
                done(app, host, "The picture is too large.".into());
            } else {
                (f.step, f.req) = (Step::Read, next);
                fx::blob_read(host.out(), next, io.obj, 0.0, -1.0);
            }
        }
        Step::Download => {
            f.blob = io.obj;
            (f.step, f.req) = (Step::Open, next);
            pdfjs::open(host.out(), next, io.obj);
        }
        Step::Open => {
            host.out().obj_release(std::mem::take(&mut f.blob));
            if let Some((_, old, _)) = f.pdf.take().filter(|_| !std::mem::take(&mut f.lent)) {
                pdfjs::close(host.out(), old);
            }
            f.pdf = Some((f.file, io.obj, pdfjs::Opened::parse(io.data).map_or(1, |o| o.pages)));
            draw(app, host);
        }
        Step::Measure => {
            let mut r = Reader::new(io.data);
            let side = r.f64().unwrap_or(0.0).max(r.f64().unwrap_or(0.0));
            let scale = if side > 1.0 { SIDE / side } else { 1.0 };
            if let (Some((_, pdf, _)), Some(&page)) = (f.pdf, f.pages.get(f.pictures.len())) {
                (f.step, f.req) = (Step::Draw, next);
                pdfjs::render(host.out(), next, pdf, page, scale);
            }
        }
        Step::Draw => {
            fx::url_revoke(host.out(), Reader::new(io.data).str().unwrap_or(""));
            f.blob = io.obj;
            (f.step, f.req) = (Step::Read, next);
            fx::blob_read(host.out(), next, io.obj, 0.0, -1.0);
        }
        Step::Read => {
            host.out().obj_release(std::mem::take(&mut f.blob));
            let k = &f.known[f.file];
            let picture = kind(&k.mime) == "picture";
            f.pictures.push(format!("data:{};base64,{}", if picture { &k.mime } else { "image/jpeg" }, b64_encode(io.data, false)));
            if picture {
                let text = format!("The picture \"{}\". For notes on it, it is page 1.", k.name);
                done(app, host, text);
            } else {
                draw(app, host);
            }
        }
    }
    true
}

/// The question is over or called off: stops what is under way and frees what it holds.
pub fn close(app: &mut App, host: &mut dyn Host, f: Files) {
    if matches!(f.step, Step::List | Step::Text | Step::Download) {
        client::abort(app, host, f.req);
    }
    if f.blob != 0 {
        host.out().obj_release(f.blob);
    }
    if let Some((_, pdf, _)) = f.pdf.filter(|_| !f.lent) {
        pdfjs::close(host.out(), pdf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_cannot_leave_their_quotes() {
        let url = list_url(" it's \\ ");
        assert!(url.contains(&fx::url_encode("(name contains 'it\\'s \\\\' or fullText contains 'it\\'s \\\\')")), "{url}");
        assert!(!url.contains("orderBy") && list_url("").contains("&orderBy=modifiedTime desc"));
    }
}
