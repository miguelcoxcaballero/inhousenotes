//! The people who have the same document open: a photo each in the header, and a short list of their devices when it
//! is touched. How their devices are linked and whether they are saving is not shown: it asks nothing of anybody.

use super::{L_AVATARS, L_DOC_CLICK, L_DOC_KEY, T_GONE};
use crate::abi::{ety, ret, DomEvent, Node};
use crate::{auth, App, Host, Ui};
use ihn_core::doc::{PeerView, SyncEngine};
use ihn_core::jsfmt;

const NO_PHOTO: &str = "data:image/svg+xml;utf8,<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" fill=\"%23999\"><path d=\"M12 12c2.21 0 4-1.79 4-4s-1.79-4-4-4-4 1.79-4 4 1.79 4 4 4zm0 2c-2.67 0-8 1.34-8 4v2h16v-2c0-2.66-5.33-4-8-4z\"/></svg>";
/// Photos in the header; the others are a number.
const FACES: usize = 3;
/// How long a photo takes to go away, as in the style sheet.
const GONE_MS: f64 = 200.0;

/// Somebody with all their devices.
#[derive(Clone, PartialEq, Debug)]
struct Person {
    key: String,
    name: String,
    photo: String,
    devices: Vec<String>,
}

#[derive(Default)]
pub struct State {
    people: Vec<Person>,
    /// The photos in the header, and those that are going away.
    faces: Vec<(String, Node)>,
    gone: Vec<Node>,
    more: Option<Node>,
    open: bool,
}

impl State {
    pub fn shown_count(&self) -> usize { self.people.len() }
}

pub fn init(app: &mut App, host: &mut dyn Host) {
    if app.cfg.has(crate::abi::mode::HEADLESS) {
        return;
    }
    let out = host.out();
    out.listen(Ui::PRESENCE_AVATARS, "click", L_AVATARS, 0);
    out.listen(Node::DOCUMENT, "click", L_DOC_CLICK, 0);
    out.listen(Node::DOCUMENT, "keydown", L_DOC_KEY, 0);
}

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// Devices of one account are one person, in the order in which they came.
fn people(peers: &[PeerView]) -> Vec<Person> {
    let mut out: Vec<Person> = Vec::new();
    for v in peers {
        let (name, email) = (v.name.trim(), v.email.trim());
        if name.is_empty() && email.is_empty() {
            continue;
        }
        let key = if email.is_empty() { name } else { email }.to_lowercase();
        let device = match v.device_type {
            _ if !v.label.is_empty() => &v.label[..],
            b'm' => "Mobile",
            b't' => "Tablet",
            _ => "PC",
        };
        let i = out.iter().position(|p| p.key == key).unwrap_or_else(|| {
            out.push(Person { key, name: String::new(), photo: String::new(), devices: Vec::new() });
            out.len() - 1
        });
        let p = &mut out[i];
        if p.name.is_empty() || p.name == email {
            p.name = if name.is_empty() { email } else { name }.into();
        }
        if p.photo.is_empty() {
            p.photo = v.photo_url.clone();
        }
        if !p.devices.iter().any(|d| d == device) {
            p.devices.push(device.into());
        }
    }
    out
}

fn photo(p: &Person) -> String { format!("<img src=\"{}\" alt=\"\">", esc(if p.photo.is_empty() { NO_PHOTO } else { &p.photo })) }

/// The engine's present devices; touches only what changed.
pub fn update(app: &mut App, host: &mut dyn Host) {
    let Some(run) = app.st.collab.run.as_ref().filter(|r| !r.leaving) else { return clear(app, host) };
    let people = people(run.sync.peers());
    if app.st.collab.presence.people != people {
        show(app, host, people);
    }
}

fn show(app: &mut App, host: &mut dyn Host, people: Vec<Person>) {
    let st = &mut app.st.collab.presence;
    let out = host.out();
    let old = std::mem::replace(&mut st.people, people);
    let shown = &st.people[..st.people.len().min(FACES)];
    // Who left, or has another photo.
    let stays = |key: &str| shown.iter().any(|p| p.key == key && old.iter().any(|o| o.key == key && (&o.photo, &o.name) == (&p.photo, &p.name)));
    let mut kept = Vec::new();
    let mut going = false;
    for (key, node) in std::mem::take(&mut st.faces) {
        if stays(&key) {
            kept.push((key, node));
        } else {
            out.class(node, "gone", true);
            st.gone.push(node);
            going = true;
        }
    }
    if let Some(n) = st.more.take() {
        out.remove(n);
        out.release(n);
    }
    // From the last to the first, so that each one stands before the one that follows it.
    let mut before = Node::NONE;
    for p in shown.iter().rev() {
        let node = kept.iter().find(|k| k.0 == p.key).map_or_else(|| out.insert_html(Ui::PRESENCE_AVATARS, before, &format!("<span class=\"presence-face\" title=\"{}\">{}</span>", esc(&p.name), photo(p))), |k| k.1);
        st.faces.insert(0, (p.key.clone(), node));
        before = node;
    }
    if st.people.len() > FACES {
        st.more = Some(out.insert_html(Ui::PRESENCE_AVATARS, Node::NONE, &format!("<span class=\"presence-face presence-more\">+{}</span>", st.people.len() - FACES)));
    }
    let names: Vec<&str> = st.people.iter().map(|p| &p.name[..]).collect();
    out.attr(Ui::PRESENCE_AVATARS, "aria-label", (!names.is_empty()).then(|| names.join(", ")).as_deref());
    out.class(Ui::PRESENCE_AVATARS, "hidden", names.is_empty() && !going);
    let (open, none) = (st.open, names.is_empty());
    if going {
        app.sched.timer(host.out(), T_GONE, GONE_MS);
    }
    if none {
        close(app, host);
    } else if open {
        list(app, host);
    }
}

/// The photos that went away are not there any more.
pub fn gone(app: &mut App, host: &mut dyn Host) {
    let st = &mut app.st.collab.presence;
    let out = host.out();
    for n in std::mem::take(&mut st.gone) {
        out.remove(n);
        out.release(n);
    }
    out.class(Ui::PRESENCE_AVATARS, "hidden", st.people.is_empty());
}

/// No engine: nobody.
pub fn clear(app: &mut App, host: &mut dyn Host) {
    if !app.st.collab.presence.people.is_empty() {
        show(app, host, Vec::new());
    }
    if !app.st.collab.presence.gone.is_empty() {
        gone(app, host);
    }
}

fn list(app: &mut App, host: &mut dyn Host) {
    let own = auth::profile(app).map_or(String::new(), |p| p.email.to_lowercase());
    let rows: String = app.st.collab.presence.people.iter().map(|p| {
        let name = if p.key == own { "You" } else { &p.name };
        format!("<div class=\"presence-person\">{}<div><b>{}</b><small>{}</small></div></div>", photo(p), esc(name), esc(&p.devices.join(", ")))
    }).collect();
    host.out().html(Ui::PRESENCE_POPUP, &rows);
}

/// Under the photos, inside the window.
fn position(app: &mut App, host: &mut dyn Host) {
    let margin = 12.0;
    let anchor = host.rect(Ui::PRESENCE_AVATARS);
    let width = host.metric(Ui::PRESENCE_POPUP, crate::host::Metric::OffsetWidth);
    let left = (anchor.x + (anchor.w - width) / 2.0).min(app.cfg.viewport.0 - width - margin).max(margin);
    let out = host.out();
    for (side, at) in [("left", left), ("top", anchor.y + anchor.h + 10.0)] {
        out.style(Ui::PRESENCE_POPUP, side, Some(&format!("{}px", jsfmt::num(ihn_core::jsmath::round(at)))));
    }
}

fn open(app: &mut App, host: &mut dyn Host) {
    list(app, host);
    app.st.collab.presence.open = true;
    host.out().class(Ui::PRESENCE_POPUP, "hidden", false);
    position(app, host);
}

pub fn close(app: &mut App, host: &mut dyn Host) {
    if std::mem::take(&mut app.st.collab.presence.open) {
        host.out().class(Ui::PRESENCE_POPUP, "hidden", true);
    }
}

pub fn dom(app: &mut App, host: &mut dyn Host, e: &DomEvent) -> u32 {
    let open_now = app.st.collab.presence.open;
    match e.listener {
        L_AVATARS => {
            if open_now {
                close(app, host);
            } else if !app.st.collab.presence.people.is_empty() {
                open(app, host);
            }
            return ret::STOP_PROPAGATION;
        }
        // There is nothing to press in it: any touch closes it.
        L_DOC_CLICK if !e.path.contains(Ui::PRESENCE_AVATARS) => close(app, host),
        L_DOC_KEY if e.ty == ety::KEYDOWN && e.key == "Escape" => close(app, host),
        _ => {}
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use ihn_core::doc::PeerLink;

    fn peer(name: &str, email: &str, label: &str, photo: &str) -> PeerView {
        PeerView { inst: 1, name: name.into(), email: email.into(), photo_url: photo.into(), device_type: b't', label: label.into(), link: PeerLink::Relay, presence: None, save_phase: 0 }
    }

    #[test]
    fn devices_of_an_account_are_one_person() {
        let all = people(&[peer("Ana", "ana@x", "iPad", ""), peer("Ben", "ben@x", "", "b.png"), peer(" Ana ", "ANA@x", "Linux PC", "a.png"), peer("", "", "PC", ""), peer("Ana", "ana@x", "iPad", ""), peer("", "cho@x", "", "")]);
        let told: Vec<(&str, &str, String)> = all.iter().map(|p| (&p.name[..], &p.photo[..], p.devices.join(", "))).collect();
        assert_eq!(told, [("Ana", "a.png", "iPad, Linux PC".into()), ("Ben", "b.png", "Tablet".into()), ("cho@x", "", "Tablet".into())]);
        assert!(photo(&all[2]).contains("data:image/svg") && esc("<\"&>") == "&lt;&quot;&amp;&gt;");
    }
}
