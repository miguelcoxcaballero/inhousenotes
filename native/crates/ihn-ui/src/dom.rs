//! The document: node handles, the tree mutations of the ABI and what they invalidate. Nothing here calls out;
//! [`crate::ui::Ui`] turns the effects (blur of a removed element, mutation records, image loads) into events.
use crate::anim::{AnimId, Anims};
use crate::computed::{BgImage, Computed};
use crate::css::props::{longhands, Name, Prop, Short};
use crate::css::selector::{self, state, Complex};
use crate::css::sheet::{self, Decl, Diagnostic};
use crate::style::{need, Feature, Styler};
use crate::tree::{dirty, Atom, Element, Form, Id, InputType, Kind, Media, Tree, Viewport};
use std::collections::HashMap;
use std::rc::Rc;

/// What a handle of `ihn-app` stands for.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Obj { None, Window, Node(Id), Anim(AnimId) }

/// A change a `MutationObserver` may want.
#[derive(Clone, PartialEq, Debug)]
pub enum Mutation { Attr(Atom), Children, Text }

pub struct Doc {
    pub tree: Tree,
    pub style: Styler,
    pub anims: Anims,
    objs: Vec<Obj>,
    /// Handles per object, oldest first.
    held: crate::hash::Map<Obj, Vec<u32>>,
    /// Connected elements by id attribute.
    ids: crate::hash::Map<Atom, Vec<Id>>,
    queries: HashMap<String, Rc<[Complex]>>,
    /// Kept while any observer exists.
    pub(crate) watching: bool,
    pub(crate) mutations: Vec<(Id, Mutation)>,
    /// `<img>`s whose source was already loaded when it was set.
    pub(crate) loaded: Vec<Id>,
    /// The focused element left the document: it (still allocated) must get its blur event.
    pub(crate) unfocused: Id,
    /// Freed nodes the input state may still name.
    pub(crate) freed: Vec<Id>,
    pub(crate) images_changed: bool,
    pub(crate) problems: Vec<Diagnostic>,
    selects: Vec<Id>,
}

macro_rules! names { ($($n:ident $s:literal)*) => { #[allow(non_snake_case)] #[derive(Clone, Copy)] pub(crate) struct Names { $(pub $n: Atom),* } thread_local!(static N: Names = Names { $($n: Atom::new($s)),* }); } }
names! {
    class "class" id "id" style "style" value "value" checked "checked" src "src" width "width" height "height" placeholder "placeholder" hidden "hidden" open "open" modal "-ihn-modal"
    select "select" option "option" selected "selected" textarea "textarea" input "input" img "img" canvas "canvas" ty "type" disabled "disabled" optgroup "optgroup" inert "inert" checkbox "checkbox"
}
pub(crate) fn n() -> Names { N.with(|n| *n) }

/// `backgroundColor` → `background-color`.
pub fn kebab(name: &str) -> String {
    let mut s = String::with_capacity(name.len() + 4);
    if name.starts_with("webkit") { s.push('-') }
    for c in name.chars() { if c.is_ascii_uppercase() { s.push('-'); s.push(c.to_ascii_lowercase()) } else { s.push(c) } }
    s
}

impl Doc {
    pub fn new(css: &[&str], vp: Viewport, media: Media) -> Doc {
        let mut d = Doc {
            tree: Tree::new(), style: Styler::new(css, vp, media), anims: Anims::default(), objs: vec![Obj::None, Obj::Node(Id::DOCUMENT), Obj::Window, Obj::Node(Id::HTML), Obj::Node(Id::BODY)],
            held: Default::default(), ids: Default::default(), queries: HashMap::new(), watching: false, mutations: vec![], loaded: vec![], unfocused: Id::NONE, freed: vec![], images_changed: false, problems: vec![], selects: vec![],
        };
        for h in 1..5 { d.held.insert(d.objs[h], vec![h as u32]); }
        let html = d.new_element("html", false);
        let body = d.new_element("body", false);
        debug_assert!(html == Id::HTML && body == Id::BODY);
        d.append_quiet(Id::DOCUMENT, html);
        d.append_quiet(html, body);
        d
    }
    /// Fills the empty document with a page.
    pub fn load(&mut self, html: &str) {
        self.parse_into(Id::DOCUMENT, html);
        self.finish_selects();
        self.connect(Id::HTML);
        self.style.need(&mut self.tree, Id::HTML, need::SELF | need::SUBTREE);
    }

    // --- handles --------------------------------------------------------------------------------------------------

    pub fn obj(&self, h: u32) -> Obj { self.objs.get(h as usize).copied().unwrap_or(Obj::None) }
    pub fn node(&self, h: u32) -> Id { if let Obj::Node(id) = self.obj(h) { id } else { Id::NONE } }
    pub fn handles(&self, o: Obj) -> &[u32] { self.held.get(&o).map_or(&[], |v| v) }
    fn drop_handle(&mut self, h: u32) -> Obj {
        let Some(slot) = self.objs.get_mut(h as usize) else { return Obj::None };
        let o = std::mem::replace(slot, Obj::None);
        if o == Obj::None { return o }
        if let Some(v) = self.held.get_mut(&o) { v.retain(|x| *x != h); if v.is_empty() { self.held.remove(&o); } }
        o
    }
    pub fn forget(&mut self, h: u32) { let o = self.drop_handle(h); self.unheld(o) }
    pub fn set(&mut self, h: u32, o: Obj) {
        if h == 0 { return self.unheld(o) }
        let old = self.drop_handle(h);
        if o != Obj::None {
            if self.objs.len() <= h as usize { self.objs.resize(h as usize + 1, Obj::None) }
            self.objs[h as usize] = o;
            self.held.entry(o).or_default().push(h);
        }
        if old != o { self.unheld(old) }
    }
    /// Frees what nothing refers to any more.
    fn unheld(&mut self, o: Obj) {
        match o {
            Obj::Anim(a) if !self.held.contains_key(&o) => self.anims.release(a),
            Obj::Node(id) if !self.held.contains_key(&o) && self.tree[id].live && !self.tree[id].connected => {
                let root = self.tree.ancestors(id).last().unwrap_or(id);
                self.collect(root)
            }
            _ => {}
        }
    }
    fn anyone_holds(&self, id: Id) -> bool { self.held.contains_key(&Obj::Node(id)) || self.tree.children(id).any(|c| self.anyone_holds(c)) }
    /// Frees a detached tree unless a handle points into it.
    fn collect(&mut self, root: Id) {
        if root == Id::DOCUMENT || root == self.unfocused || self.anyone_holds(root) { return }
        self.free(root)
    }
    fn free(&mut self, id: Id) {
        let mut c = self.tree[id].first;
        while c.some() { let next = self.tree[c].next; self.free(c); c = next }
        self.style.detach(&mut self.tree, id, &mut self.anims, true);
        if self.tree.element(id).is_some_and(|e| e.image != 0) { self.images_changed = true }
        self.freed.push(id);
        self.tree.release(id);
    }
    /// Called once the blur event of a removed element is out.
    pub(crate) fn settle_unfocused(&mut self) {
        let id = std::mem::take(&mut self.unfocused);
        if id.some() && self.tree[id].live && !self.tree[id].connected { let root = self.tree.ancestors(id).last().unwrap_or(id); self.collect(root) }
    }

    // --- building (also used by the parser) -------------------------------------------------------------------------

    pub(crate) fn new_element(&mut self, tag: &str, svg: bool) -> Id {
        let tag = Atom::new(tag);
        let n = n();
        let form = (tag == n.input || tag == n.textarea || tag == n.select) && !svg;
        if tag == n.select { self.selects.push(Id(0)) }
        let id = self.tree.alloc(Kind::Element(Box::new(Element {
            tag, svg, id: None, classes: vec![], attrs: vec![], image: 0, canvas: if tag == n.canvas { (300, 150) } else { (0, 0) }, open_modal: false, inline: vec![], before: Id::NONE, after: Id::NONE, backdrop: Id::NONE, placeholder: Id::NONE,
            form: form.then(|| Box::new(Form { ty: InputType::Text, value: String::new(), dirty_value: false, checked: false, dirty_checked: false, selected: -1, sel: (0, 0), at_focus: String::new(), edited: false })),
        })));
        if tag == n.select { *self.selects.last_mut().unwrap() = id }
        id
    }
    /// Sets an attribute of a node that is still being built.
    pub(crate) fn set_attr_quiet(&mut self, id: Id, name: &str, value: &str) { self.store(id, Atom::new(name), Some(value)); }
    pub(crate) fn append_quiet(&mut self, parent: Id, id: Id) { self.link(parent, Id::NONE, id) }
    pub(crate) fn element_done(&mut self, id: Id) {
        let n = n();
        if self.tree.element(id).is_some_and(|e| e.tag == n.textarea) { let t = self.tree.text_content(id); let f = self.form(id).unwrap(); if !f.dirty_value { f.sel = (t.len(), t.len()); f.value = t } }
    }
    fn finish_selects(&mut self) { for s in std::mem::take(&mut self.selects) { if self.tree[s].live && self.tree.element(s).is_some_and(|e| e.tag == n().select) { self.reset_select(s) } } }
    /// The option a `<select>` shows after its options changed.
    fn reset_select(&mut self, id: Id) {
        let options = self.tree.options(id);
        let sel = n().selected;
        let current = self.tree.element(id).and_then(|e| e.form.as_ref()).map(|f| (f.value.clone(), f.selected));
        let keep = current.filter(|c| c.1 >= 0).and_then(|c| options.iter().position(|o| self.option_value(*o) == c.0));
        let i = keep.or_else(|| options.iter().rposition(|o| self.tree.element(*o).is_some_and(|e| e.attr_atom(sel).is_some()))).or(if options.is_empty() { None } else { Some(0) });
        let value = i.map(|i| self.option_value(options[i])).unwrap_or_default();
        let f = self.form(id).unwrap();
        f.selected = i.map_or(-1, |i| i as i32);
        f.value = value;
    }
    pub fn option_value(&self, o: Id) -> String { self.tree.attr(o, "value").map_or_else(|| self.tree.label(o), String::from) }
    pub(crate) fn form(&mut self, id: Id) -> Option<&mut Form> { self.tree.element_mut(id)?.form.as_deref_mut() }

    fn link(&mut self, parent: Id, before: Id, id: Id) {
        let t = &mut self.tree;
        let prev = if before.some() { t[before].prev } else { t[parent].last };
        (t[id].parent, t[id].prev, t[id].next) = (parent, prev, before);
        if prev.some() { t[prev].next = id } else { t[parent].first = id }
        if before.some() { t[before].prev = id } else { t[parent].last = id }
    }
    fn unlink(&mut self, id: Id) {
        let t = &mut self.tree;
        let (parent, prev, next) = (t[id].parent, t[id].prev, t[id].next);
        if prev.some() { t[prev].next = next } else if parent.some() { t[parent].first = next }
        if next.some() { t[next].prev = prev } else if parent.some() { t[parent].last = prev }
        (t[id].parent, t[id].prev, t[id].next) = (Id::NONE, Id::NONE, Id::NONE);
    }
    fn connect(&mut self, id: Id) {
        self.tree[id].connected = true;
        if let Some(a) = self.tree.element(id).and_then(|e| e.id) { self.ids.entry(a).or_default().push(id) }
        let mut c = self.tree[id].first;
        while c.some() { self.connect(c); c = self.tree[c].next }
    }
    fn disconnect(&mut self, id: Id) {
        self.tree[id].connected = false;
        self.tree[id].state = 0;
        self.tree[id].scroll = (0.0, 0.0);
        if let Some(e) = self.tree.element_mut(id) {
            if e.open_modal { e.open_modal = false; self.tree.top_layer.retain(|x| *x != id) }
        }
        if let Some(a) = self.tree.element(id).and_then(|e| e.id) { self.unname(a, id) }
        self.style.containers.remove(&id);
        let mut c = self.tree[id].first;
        while c.some() { self.disconnect(c); c = self.tree[c].next }
    }
    fn unname(&mut self, a: Atom, id: Id) { if let Some(v) = self.ids.get_mut(&a) { v.retain(|x| *x != id); if v.is_empty() { self.ids.remove(&a); } } }

    // --- mutations --------------------------------------------------------------------------------------------------

    fn log(&mut self, id: Id, m: Mutation) { if self.watching && !self.mutations.contains(&(id, m.clone())) { self.mutations.push((id, m)) } }

    /// `parent.insertBefore(id, before)`.
    pub fn insert(&mut self, parent: Id, before: Id, id: Id) {
        if parent.is_none() || id.is_none() || matches!(self.tree[parent].kind, Kind::Text(_)) || self.tree.contains(id, parent) { return }
        let before = if before == id { self.tree[id].next } else { before };
        if before.some() && self.tree[before].parent != parent { return }
        if self.tree[id].parent.some() { self.detach(id, false) }
        self.attach(parent, before, id, id)
    }
    /// Links the detached siblings `first..=last` (already chained) into `parent`.
    fn attach(&mut self, parent: Id, before: Id, first: Id, last: Id) {
        let was_empty = self.tree[parent].first.is_none();
        let mut c = first;
        loop { let next = self.tree[c].next; self.link(parent, before, c); if c == last { break } c = next }
        let connected = self.tree[parent].connected;
        let mut c = first;
        loop {
            if connected { self.connect(c) }
            if self.tree[c].element().is_some() {
                let (prev, next) = (selector::prev_element(&self.tree, c), selector::next_element(&self.tree, c));
                self.style.children_changed(&mut self.tree, parent, prev, next, c, was_empty);
            } else if connected { self.style.need(&mut self.tree, parent, need::CHILD); self.style_text(c, parent) }
            if c == last { break }
            c = self.tree[c].next;
        }
        if was_empty { self.style.invalidate(&mut self.tree, parent, Feature::Empty) }
        self.tree.mark(parent, dirty::CHILDREN);
        self.log(parent, Mutation::Children);
        self.children_of_control(parent);
    }
    /// A text node takes its parent's style at once when the parent has one.
    fn style_text(&mut self, id: Id, parent: Id) {
        let s = self.tree[parent].style.clone();
        self.tree[id].style = s;
        self.tree.mark(id, dirty::LAYOUT);
    }
    fn children_of_control(&mut self, parent: Id) {
        let nm = n();
        let Some(tag) = self.tree.element(parent).map(|e| e.tag) else { return };
        if tag == nm.select || tag == nm.optgroup || tag == nm.option {
            let s = std::iter::once(parent).chain(self.tree.ancestors(parent)).find(|p| self.tree.element(*p).is_some_and(|e| e.tag == nm.select));
            if let Some(s) = s { self.reset_select(s); self.tree.mark(s, dirty::PAINT | dirty::LAYOUT) }
        } else if tag == nm.textarea { self.element_done(parent); self.tree.mark(parent, dirty::PAINT) }
    }
    /// Takes `id` out of its parent. `gone`: free it when no handle needs it.
    fn detach(&mut self, id: Id, gone: bool) {
        let parent = self.tree[id].parent;
        let (prev, next) = (selector::prev_element(&self.tree, id), selector::next_element(&self.tree, id));
        let element = self.tree[id].element().is_some();
        if self.tree[id].connected {
            if self.tree.focus.some() && self.tree.contains(id, self.tree.focus) { self.unfocused = self.tree.focus; self.set_focus(Id::NONE, false) }
            self.disconnect(id);
        }
        self.unlink(id);
        self.style.detach(&mut self.tree, id, &mut self.anims, false);
        if element { self.style.children_changed(&mut self.tree, parent, prev, next, Id::NONE, false) }
        else if self.tree[parent].first.is_none() { self.style.invalidate(&mut self.tree, parent, Feature::Empty) }
        self.tree.mark(parent, dirty::CHILDREN);
        self.log(parent, Mutation::Children);
        self.children_of_control(parent);
        if gone { self.collect(id) }
    }
    pub fn remove(&mut self, id: Id) { if id.some() && self.tree[id].parent.some() && id != Id::HTML { self.detach(id, true) } }
    fn clear(&mut self, id: Id) {
        while self.tree[id].last.some() { let c = self.tree[id].last; self.detach(c, true) }
    }
    /// Parses `html` before `before`; the first inserted element.
    pub fn insert_html(&mut self, parent: Id, before: Id, html: &str) -> Id {
        if parent.is_none() || (before.some() && self.tree[before].parent != parent) { return Id::NONE }
        let holder = self.new_element("template", self.tree.element(parent).is_some_and(|e| e.svg));
        self.parse_into(holder, html);
        self.finish_selects();
        let (first, last) = (self.tree[holder].first, self.tree[holder].last);
        let mut out = first;
        while out.some() && self.tree[out].element().is_none() { out = self.tree[out].next }
        if first.some() { self.attach(parent, before, first, last) }
        (self.tree[holder].first, self.tree[holder].last) = (Id::NONE, Id::NONE);
        self.tree.release(holder);
        out
    }
    pub fn set_html(&mut self, id: Id, html: &str) { if self.tree.element(id).is_some() { self.clear(id); self.insert_html(id, Id::NONE, html); } }
    pub fn set_text(&mut self, id: Id, s: &str) {
        if id.is_none() || id == Id::DOCUMENT { return }
        if let Kind::Text(t) = &self.tree[id].kind { if &**t != s { self.tree[id].kind = Kind::Text(s.into()); self.tree.mark(id, dirty::LAYOUT); self.log(id, Mutation::Text) } return }
        // The usual case: one text node whose text changes.
        let only = self.tree[id].first;
        if only.some() && only == self.tree[id].last && !s.is_empty() && !self.held.contains_key(&Obj::Node(only)) {
            if let Kind::Text(t) = &self.tree[only].kind {
                if &**t != s { self.tree[only].kind = Kind::Text(s.into()); self.tree.mark(only, dirty::LAYOUT); self.children_of_control(id) }
                return self.log(id, Mutation::Children);
            }
        }
        self.clear(id);
        if !s.is_empty() { let t = self.tree.alloc(Kind::Text(s.into())); self.attach(id, Id::NONE, t, t) }
    }

    // --- attributes -------------------------------------------------------------------------------------------------

    /// Stores an attribute and the state derived from it; returns `false` when nothing changed.
    fn store(&mut self, id: Id, name: Atom, value: Option<&str>) -> bool {
        let nm = n();
        let Some(e) = self.tree.element_mut(id) else { return false };
        let at = e.attrs.iter().position(|a| a.0 == name);
        match (at, value) {
            (Some(i), Some(v)) => { if &*e.attrs[i].1 == v { return false } e.attrs[i].1 = v.into() }
            (Some(i), None) => { e.attrs.remove(i); }
            (None, Some(v)) => e.attrs.push((name, v.into())),
            (None, None) => return false,
        }
        if name == nm.class { e.classes = split_classes(value.unwrap_or("")) }
        else if name == nm.id { e.id = value.filter(|v| !v.is_empty()).map(Atom::new) }
        else if name == nm.style { e.inline = value.map_or(vec![], |v| sheet::inline(v).into_iter().map(|d| d.1).collect()) }
        else if name == nm.src && e.tag == nm.img { return { self.source(id, value.unwrap_or("")); true } }
        else if e.tag == nm.canvas && (name == nm.width || name == nm.height) {
            let v = value.and_then(|v| v.trim().parse().ok());
            if name == nm.width { e.canvas.0 = v.unwrap_or(300) } else { e.canvas.1 = v.unwrap_or(150) }
        } else if let Some(f) = &mut e.form {
            if name == nm.ty {
                f.ty = match value.unwrap_or("") { "email" => InputType::Email, "search" => InputType::Search, "password" => InputType::Password, "number" => InputType::Number, "checkbox" => InputType::Checkbox, "radio" => InputType::Radio,
                    "range" => InputType::Range, "file" => InputType::File, "hidden" => InputType::Hidden, "button" | "submit" | "reset" => InputType::Button, _ => InputType::Text };
                if f.ty == InputType::Range && f.value.is_empty() { self.set_value(id, "", false); }
            }
            else if name == nm.checked { if !f.dirty_checked { f.checked = value.is_some() } }
            else if name == nm.value && e.tag == nm.input { if !f.dirty_value { let v = value.unwrap_or("").to_string(); self.set_value(id, &v, false); } }
            else if f.ty == InputType::Range && matches!(name.as_str(), "min" | "max" | "step") {
                let (dirty, now) = (f.dirty_value, f.value.clone());
                let v = e.attr("value").filter(|_| !dirty).map_or(now, String::from);
                self.set_value(id, &v, dirty);
            }
        }
        true
    }
    fn source(&mut self, id: Id, url: &str) {
        let i = if url.is_empty() { 0 } else { self.tree.images.request(url) };
        let e = self.tree.element_mut(id).unwrap();
        let old = std::mem::replace(&mut e.image, i);
        if old != 0 && old != i { self.images_changed = true }
        if i != 0 && self.tree.images.get(i).is_some_and(|x| x.failed) {
            // The source it already has: an error handler that sets its fallback again must not run for ever.
            if old != i { self.tree.images.retry(i) }
            return;
        }
        if i != 0 && self.tree.images.get(i).is_some_and(|x| x.size.is_some()) && !self.loaded.contains(&id) { self.loaded.push(id) }
    }
    /// `setAttribute` / `removeAttribute`.
    pub fn attr(&mut self, id: Id, name: &str, value: Option<&str>) {
        let Some(e) = self.tree.element(id) else { return };
        let name = if e.svg || !name.bytes().any(|c| c.is_ascii_uppercase()) { Atom::new(name) } else { Atom::new(&name.to_ascii_lowercase()) };
        let (nm, svg, tag) = (n(), e.svg, e.tag);
        let (classes, old_id) = (if name == nm.class { e.classes.clone() } else { vec![] }, e.id);
        let checked = e.form.as_ref().map(|f| (f.checked, f.value.is_empty()));
        let old = e.attr_atom(name);
        let (had, same) = (old.is_some(), value.is_some() && value == old);
        if value.is_some() || had { self.log(id, Mutation::Attr(name)) }
        if name == nm.src && tag == nm.img && same { return self.source(id, value.unwrap()) }
        if !self.store(id, name, value) { return }
        let t = &mut self.tree;
        if name == nm.class {
            let now = t.element(id).unwrap().classes.clone();
            for c in classes.iter().filter(|c| !now.contains(c)).chain(now.iter().filter(|c| !classes.contains(c))) { self.style.invalidate(t, id, Feature::Class(*c)) }
        } else if name == nm.id {
            let new = t.element(id).unwrap().id;
            if t[id].connected { if let Some(o) = old_id { self.unname(o, id) } if let Some(a) = new { self.ids.entry(a).or_default().push(id) } }
            for a in [old_id, new].into_iter().flatten() { self.style.invalidate(&mut self.tree, id, Feature::Id(a)) }
        } else if name == nm.style { self.style.need(t, id, need::SELF) }
        else if svg || tag == nm.img { self.style.need(t, id, need::SELF); t.mark(id, dirty::PAINT | dirty::LAYOUT) }
        else if tag == nm.canvas || matches!(name.as_str(), "rows" | "cols" | "size" | "type" | "min" | "max" | "step") { t.mark(id, dirty::PAINT | dirty::LAYOUT) }
        else if name == nm.placeholder { self.style.need(t, id, need::SELF); t.mark(id, dirty::PAINT) }
        else if name == nm.selected { let p = t[id].parent; self.children_of_control(p) }
        self.style.invalidate(&mut self.tree, id, Feature::Attr(name));
        if let (Some(old), Some(f)) = (checked, self.tree.element(id).and_then(|e| e.form.as_ref())) {
            let now = (f.checked, f.value.is_empty());
            if old.0 != now.0 { self.style.invalidate(&mut self.tree, id, Feature::Checked) }
            if old.1 != now.1 { self.style.invalidate(&mut self.tree, id, Feature::Value) }
            if old != now || name == nm.value { self.tree.mark(id, dirty::PAINT) }
        }
        if (name == nm.disabled || name == nm.inert) && value.is_some() && self.tree.focus.some() && self.tree.contains(id, self.tree.focus) { self.style.need(&mut self.tree, id, need::CHILD) }
    }
    pub fn class(&mut self, id: Id, name: &str, on: bool) {
        let Some(e) = self.tree.element_mut(id) else { return };
        let a = Atom::new(name);
        if e.classes.contains(&a) == on { return }
        if on { e.classes.push(a) } else { e.classes.retain(|c| *c != a) }
        let s: Rc<str> = e.classes.iter().map(|c| c.as_str()).collect::<Vec<_>>().join(" ").into();
        let nm = n();
        match e.attrs.iter_mut().find(|x| x.0 == nm.class) { Some(x) => x.1 = s, None => e.attrs.push((nm.class, s)) }
        self.log(id, Mutation::Attr(nm.class));
        self.style.invalidate(&mut self.tree, id, Feature::Class(a));
        self.style.invalidate(&mut self.tree, id, Feature::Attr(nm.class));
    }
    /// `style.setProperty(name, value)`; `value` empty or `None` removes it.
    pub fn inline(&mut self, id: Id, name: &str, value: Option<&str>) {
        let name = if name.contains('-') { name.to_string() } else { kebab(name) };
        let value = value.map(str::trim).filter(|v| !v.is_empty());
        let key = crate::css::props::name(&name);
        if key == Name::Unknown { return self.report(format!("style.{name}"), None) }
        if key == Name::Ignored { return }
        let Some(e) = self.tree.element_mut(id) else { return };
        let at = e.inline.iter().position(|d| d.name == key);
        let covered: &[Prop] = if let Name::Short(s) = key { longhands(s) } else { &[] };
        let covers = |d: &Decl| matches!(d.name, Name::Long(p) if covered.contains(&p));
        match value {
            None => {
                let before = e.inline.len();
                // A longhand of a shorthand set earlier: what is left of the shorthand keeps its other longhands.
                if at.is_none() { if let Name::Long(p) = key { if let Some(i) = e.inline.iter().position(|d| matches!(d.name, Name::Short(s) if longhands(s).contains(&p))) {
                    let text = format!("style.{name} cleared after its shorthand {:?}", e.inline[i].name);
                    return self.report(text, None);
                } } }
                e.inline.retain(|d| d.name != key && !covers(d));
                if e.inline.len() == before { return }
            }
            Some(v) => {
                let Some(d) = sheet::decl(&name, v).filter(|d| d.sub || sheet::valid(d)) else { return self.report(format!("style.{name} = {v}"), None) };
                if let Some(i) = at { if e.inline[i].toks == d.toks && e.inline[i].important == d.important && covered.is_empty() { return } }
                let short = matches!(key, Name::Long(p) if e.inline.iter().skip(at.map_or(0, |i| i + 1)).any(|x| matches!(x.name, Name::Short(s) if longhands(s).contains(&p))));
                match at { Some(i) if covered.is_empty() && !short => e.inline[i] = d, _ => { e.inline.retain(|x| x.name != key && !covers(x)); e.inline.push(d) } }
            }
        }
        let nm = n();
        // Only selectors and observers read the attribute; its text is rebuilt on demand by `inline_text`.
        match e.attrs.iter().position(|a| a.0 == nm.style) { None => e.attrs.push((nm.style, "".into())), Some(i) => if e.inline.is_empty() { e.attrs[i].1 = "".into() } }
        self.log(id, Mutation::Attr(nm.style));
        self.style.need(&mut self.tree, id, need::SELF);
        self.style.invalidate(&mut self.tree, id, Feature::Attr(nm.style));
    }
    /// The `style` attribute as text.
    pub fn inline_text(&self, id: Id) -> String {
        self.tree.element(id).map_or(String::new(), |e| e.inline.iter().map(|d| {
            let name = match d.name { Name::Long(p) => p.css().to_string(), Name::Custom(a) => a.as_str().to_string(), Name::Short(s) => s.css().to_string(), _ => String::new() };
            format!("{name}: {}{};", d.raw.as_deref().map_or_else(|| sheet::text(&d.toks), String::from), if d.important { " !important" } else { "" })
        }).collect::<Vec<_>>().join(" "))
    }
    fn report(&mut self, text: String, reason: Option<&'static str>) { let d = Diagnostic { reason, text }; if !self.problems.contains(&d) { self.problems.push(d) } }

    // --- properties -------------------------------------------------------------------------------------------------

    /// Sanitizes and stores the value of a control; `true` when it changed.
    pub fn set_value(&mut self, id: Id, v: &str, by_user_or_script: bool) -> bool {
        let nm = n();
        let Some(e) = self.tree.element(id) else { return false };
        if e.form.is_none() { return false }
        let ty = e.form.as_ref().unwrap().ty;
        let mut v = v.to_string();
        if e.tag == nm.select {
            let options = self.tree.options(id);
            let i = options.iter().position(|o| self.option_value(*o) == v);
            let f = self.form(id).unwrap();
            let sel = i.map_or(-1, |i| i as i32);
            let changed = f.selected != sel;
            f.selected = sel;
            f.value = if sel < 0 { String::new() } else { v };
            if changed { self.tree.mark(id, dirty::PAINT) }
            return changed;
        }
        if e.tag == nm.input && ty != InputType::Range { v.retain(|c| c != '\n' && c != '\r') }
        if ty == InputType::Number && v.trim().parse::<f64>().is_err() { v.clear() }
        if ty == InputType::Range { v = self.range_value(id, v.trim().parse().ok()) }
        let f = self.form(id).unwrap();
        f.dirty_value |= by_user_or_script;
        if f.value == v { return false }
        let empty = f.value.is_empty() != v.is_empty();
        f.sel = (v.len(), v.len());
        f.value = v;
        self.tree.mark(id, dirty::PAINT);
        if empty { self.style.invalidate(&mut self.tree, id, Feature::Value) }
        true
    }
    /// `min`, `max`, `step` of a range or number input (`step` 0: any).
    pub fn limits(&self, id: Id) -> (f64, f64, f64) {
        let g = |n: &str| self.tree.attr(id, n).and_then(|v| v.trim().parse::<f64>().ok());
        let min = g("min").unwrap_or(0.0);
        let max = g("max").unwrap_or(100.0).max(min);
        (min, max, if self.tree.attr(id, "step") == Some("any") { 0.0 } else { g("step").filter(|s| *s > 0.0).unwrap_or(1.0) })
    }
    fn range_value(&self, id: Id, v: Option<f64>) -> String {
        let (min, max, step) = self.limits(id);
        let v = v.unwrap_or(min + (max - min) / 2.0).clamp(min, max);
        let mut v = if step > 0.0 { min + ((v - min) / step).round() * step } else { v };
        if v > max { v -= step }
        // The shortest text of the stepped value: 0.1 + 0.2 must read 0.3.
        ihn_core::jsfmt::num((v * 1e10).round() / 1e10)
    }
    pub fn set_checked(&mut self, id: Id, on: bool) {
        let nm = n();
        let Some(f) = self.form(id) else { return };
        f.dirty_checked = true;
        if f.checked == on { return }
        f.checked = on;
        let radio = f.ty == InputType::Radio;
        self.tree.mark(id, dirty::PAINT);
        self.style.invalidate(&mut self.tree, id, Feature::Checked);
        if radio && on { for o in self.radio_group(id) { if o != id { self.form(o).unwrap().dirty_checked = true; let f = self.form(o).unwrap(); if std::mem::replace(&mut f.checked, false) { self.tree.mark(o, dirty::PAINT); self.style.invalidate(&mut self.tree, o, Feature::Checked) } } } }
        let _ = nm;
    }
    pub fn radio_group(&self, id: Id) -> Vec<Id> {
        let Some(name) = self.tree.attr(id, "name").filter(|n| !n.is_empty()).map(String::from) else { return vec![id] };
        let owner = |x: Id| self.tree.ancestors(x).find(|p| self.tree.tag(*p) == "form").or_else(|| self.tree.ancestors(x).last());
        let form = owner(id);
        let mut out = vec![];
        let root = self.tree.ancestors(id).last().unwrap_or(id);
        selector::first_match(&self.tree, root, &mut |x| {
            let e = self.tree.element(x).unwrap();
            if e.form.as_ref().is_some_and(|f| f.ty == InputType::Radio) && e.attr("name") == Some(&name) && owner(x) == form { out.push(x) }
            false
        });
        out
    }
    /// `node[name] = value` for everything but `scrollTop`/`scrollLeft`, which need layout.
    pub fn prop(&mut self, id: Id, name: &str, v: &PropValue) {
        let Some(e) = self.tree.element(id) else { return };
        let (tag, form) = (e.tag.as_str(), e.form.is_some());
        let text = match v { PropValue::Str(s) => s.to_string(), PropValue::Num(n) => ihn_core::jsfmt::num(*n), PropValue::Bool(b) => b.to_string() };
        let on = match v { PropValue::Str(s) => !s.is_empty(), PropValue::Num(n) => *n != 0.0 && !n.is_nan(), PropValue::Bool(b) => *b };
        match name {
            "value" if form => { self.set_value(id, &text, true); }
            "value" if matches!(tag, "button" | "option" | "li") => self.attr(id, "value", Some(&text)),
            "checked" if form => self.set_checked(id, on),
            "disabled" | "hidden" | "inert" | "open" | "multiple" | "required" | "autofocus" => self.attr(id, name, on.then_some("")),
            "readOnly" => self.attr(id, "readonly", on.then_some("")),
            "contentEditable" => if text == "inherit" { self.attr(id, "contenteditable", None) } else { self.attr(id, "contenteditable", Some(&text)) },
            "id" | "title" | "alt" | "src" | "decoding" | "type" | "name" | "href" | "download" | "accept" | "placeholder" | "min" | "max" | "step" | "width" | "height" | "loading" | "lang" | "rel" | "target" => self.attr(id, name, Some(&text)),
            "tabIndex" => self.attr(id, "tabindex", Some(&text)),
            "className" => self.attr(id, "class", Some(&text)),
            "textContent" | "innerText" => self.set_text(id, &text),
            "indeterminate" | "draggable" => self.report(format!("{tag}.{name}"), Some("no visible effect in the app")),
            _ => self.report(format!("{tag}.{name} = {text}"), None),
        }
    }

    // --- lookups ----------------------------------------------------------------------------------------------------

    pub fn by_id(&self, name: &str) -> Id {
        let Some(v) = Atom::find(name).and_then(|a| self.ids.get(&a).map(|v| (a, v))) else { return Id::NONE };
        if let [one] = v.1[..] { return one }
        selector::first_match(&self.tree, Id::DOCUMENT, &mut |n| self.tree.element(n).unwrap().id == Some(v.0))
    }
    pub fn query(&mut self, root: Id, sel: &str) -> Id {
        if root.is_none() { return Id::NONE }
        let list = self.selectors(sel);
        selector::query(&self.tree, root, &list)
    }
    /// `querySelectorAll`.
    pub fn query_all(&mut self, root: Id, sel: &str) -> Vec<Id> {
        let (list, mut all) = (self.selectors(sel), vec![]);
        selector::first_match(&self.tree, root, &mut |n| { if list.iter().any(|c| selector::matches(&self.tree, n, c, root)) { all.push(n) } false });
        all
    }
    fn selectors(&mut self, sel: &str) -> Rc<[Complex]> {
        if let Some(l) = self.queries.get(sel) { return l.clone() }
        let mut v = vec![];
        for s in selector::split(sel) { match selector::parse(s) { Ok(s) => if s.pseudo.is_none() { v.push(s.complex) }, Err(_) => self.report(format!("querySelector {sel}"), None) } }
        let l: Rc<[Complex]> = v.into();
        if self.queries.len() > 512 { self.queries.clear() }
        self.queries.insert(sel.to_string(), l.clone());
        l
    }

    // --- states -----------------------------------------------------------------------------------------------------

    /// Sets the interaction bit `bit` on exactly the nodes `on`.
    pub fn set_state(&mut self, bit: u8, old: &[Id], on: &[Id]) {
        for id in old { if !on.contains(id) && self.tree[*id].live && self.tree[*id].state & bit != 0 { self.tree[*id].state &= !bit; self.style.invalidate(&mut self.tree, *id, Feature::State(bit)) } }
        for id in on { if self.tree[*id].state & bit == 0 { self.tree[*id].state |= bit; self.style.invalidate(&mut self.tree, *id, Feature::State(bit)) } }
    }
    pub fn chain(&self, id: Id) -> Vec<Id> { if id.is_none() { vec![] } else { std::iter::once(id).chain(self.tree.ancestors(id)).filter(|x| self.tree[*x].element().is_some()).collect() } }
    /// Puts a dialog into the top layer with its backdrop.
    pub fn show_modal(&mut self, id: Id) {
        self.attr(id, "open", Some(""));
        self.attr(id, n().modal.as_str(), Some(""));
        self.modal(id, true)
    }
    pub fn end_modal(&mut self, id: Id) { self.attr(id, n().modal.as_str(), None); self.modal(id, false) }
    fn modal(&mut self, id: Id, on: bool) {
        let Some(e) = self.tree.element_mut(id) else { return };
        e.open_modal = on;
        self.tree.top_layer.retain(|x| *x != id);
        if on { self.tree.top_layer.push(id) }
        self.tree.mark(id, dirty::STACK | dirty::LAYOUT);
        self.style.need(&mut self.tree, id, need::SELF)
    }
    pub fn set_focus(&mut self, id: Id, visible: bool) {
        let old = std::mem::replace(&mut self.tree.focus, id);
        let one = |x: Id| if x.some() { vec![x] } else { vec![] };
        self.set_state(state::FOCUS, &one(old), &one(id));
        let vis = if visible { one(id) } else { vec![] };
        self.set_state(state::FOCUS_VISIBLE, &[one(old), one(id)].concat(), &vis);
        let (a, b) = (self.chain(old), self.chain(id));
        self.set_state(state::FOCUS_WITHIN, &a, &b);
        for x in [old, id] { if x.some() { self.tree.mark(x, dirty::PAINT) } }
    }

    // --- images -----------------------------------------------------------------------------------------------------

    /// An image arrived (`None`: failed). Returns the `<img>`s showing it.
    pub fn image_loaded(&mut self, id: u32, size: Option<(u32, u32)>) -> Vec<Id> {
        let Some(i) = self.tree.images.get_mut(id) else { return vec![] };
        i.size = size;
        i.failed = size.is_none();
        let url = i.url.clone();
        let mut out = vec![];
        for k in 1..self.tree.len() {
            let x = Id(k as u32);
            let n = &self.tree[x];
            if !n.live { continue }
            if n.element().is_some_and(|e| e.image == id) { out.push(x) }
            else if !(n.connected && uses(&n.style, &url)) { continue }
            self.tree.mark(x, dirty::PAINT)
        }
        out
    }
    /// Ids of images nothing shows any more.
    pub(crate) fn sweep_images(&mut self) -> Vec<u32> {
        if !std::mem::take(&mut self.images_changed) { return vec![] }
        let mut used = crate::hash::Set::default();
        // By place first: the boxes of a list share their style, and with it the text of the address.
        let (mut seen, mut urls) = (crate::hash::Set::default(), vec![]);
        for n in &self.tree.nodes {
            if !n.live { continue }
            if let Some(e) = n.element() { used.insert(e.image); }
            if n.connected { for u in sources(&n.style) { if seen.insert(Rc::as_ptr(u) as *const u8 as usize) { urls.push(u) } } }
        }
        for u in urls { if let Some(i) = self.tree.images.find(u) { used.insert(i); } }
        self.tree.images.sweep(&used)
    }
}
fn sources(c: &Computed) -> impl Iterator<Item = &Rc<str>> { c.bg.iter().map(|l| &l.image).filter_map(|i| if let BgImage::Url(u) = i { Some(u) } else { None }) }
fn uses(c: &Computed, url: &str) -> bool { sources(c).any(|u| &**u == url) }

pub enum PropValue<'a> { Str(&'a str), Num(f64), Bool(bool) }

fn split_classes(s: &str) -> Vec<Atom> {
    let mut v = vec![];
    for c in s.split_ascii_whitespace() { let a = Atom::new(c); if !v.contains(&a) { v.push(a) } }
    v
}
impl Short { pub fn css(self) -> &'static str { crate::css::props::short_name(self) } }
