//! Automatic history for a dense, checkpointed page. The editor sends the
//! page bytes it already wrote locally. The existing PDF worker decodes,
//! plans and compares both timelines. A forced save never waits for it.

use super::{session, st, who, App, Host, Planned, Record, QUIET_MS, W_CAPTURE};
use crate::abi::tag;
use crate::app::{worker_role::HISTORY, Mod};
use ihn_core::codec::{Reader, Writer};
use ihn_core::history::{plan_auto, Who};
use ihn_core::id::{ActorId, Hash};
use ihn_core::snapshot::{decode, get_id, put_id};
use ihn_core::stamp::VersionVector;

pub(super) const T_PLAN: u32 = tag(Mod::DocVersions, 2);
pub(super) struct Task {
    req: u32,
    vv: VersionVector,
}

/// Read only the newest version and the author's delta chain. The timeline
/// cache may also contain obsolete captures and unrelated restored assets.
pub(super) struct Inputs {
    pub vv: VersionVector,
    pub roots: [Option<Hash>; 3],
}

// Only an automatic capture may be deferred. Keep copying bounded even
// after the user has opened the whole history panel.
pub(super) fn start(app: &mut App, host: &mut dyn Host) -> bool {
    if st(app).task.is_some() { return true; }
    if std::mem::take(&mut st(app).local) { return false; }
    let Some(s) = session::get(app) else { return false };
    let Some(page_size) = s.history_page_size() else { return false };
    let Some(author) = s.author.as_ref() else { return false };
    let actor = author.actor;
    let Some(inputs) = app.st.doc_versions.inputs.as_ref().filter(|i| i.vv == s.doc.vv) else { return false };
    let roots = inputs.roots;
    let req = app.req(Mod::DocVersions);
    let versions = &app.st.doc_versions;
    let Some(cache) = ihn_core::history::capture_assets(&roots, &|h| versions.cached(h), 2 * 1024 * 1024)
        else { return false };

    // One allocation for the checkpoint and all referenced versions. Never
    // assemble a second copy of this message on the input thread.
    let estimate = page_size + cache.iter().map(|(_, b)| b.len() + 36).sum::<usize>();
    let (email, name, photo) = who(app);
    let now = host.time();
    crate::doc::v5open::start_worker(&mut app.st.doc_v5open, host);
    let Some(s) = session::get(app) else { return false };
    crate::doc::v5open::write_post(host.out(), 0, estimate, |w| {
        w.u8(HISTORY);
        w.u32(req);
        w.u64(actor.0);
        w.f64(now);
        for text in [email, name, photo] { w.str(&text); }
        w.u32(cache.len() as u32);
        for (hash, bytes) in cache {
            w.raw(&hash);
            w.bytes(bytes);
        }
        s.write_snapshot(w);
    });
    let vv = s.doc.vv.clone();
    st(app).task = Some(Task { req, vv });
    app.sched.timer(host.out(), T_PLAN, 2000.0);
    true
}

/// Terminate synchronous work before it can compete with the new stroke.
/// A manual export, source reconstruction or import must keep its worker.
pub(crate) fn on_contact(app: &mut App, host: &mut dyn Host) {
    if app.st.doc_versions.task.is_some() && !crate::export::pdf::using_worker(app) {
        crate::doc::v5open::interrupt_worker(app, host);
    }
}

/// A deliberate stop is not a worker failure. Keep the edit dirty and
/// retry in the worker after the last contact, never on the pen thread.
pub(in crate::doc) fn interrupted(app: &mut App, host: &mut dyn Host) {
    if app.st.doc_versions.task.is_some() {
        cancel(app, host);
        app.sched.defer(W_CAPTURE, QUIET_MS, true);
    }
}

pub(super) fn cancel(app: &mut App, host: &mut dyn Host) {
    if st(app).task.take().is_some() { app.sched.clear(host.out(), T_PLAN); }
    st(app).local = false;
}

/// A failed or unresponsive worker gets one local retry after quiet.
pub(super) fn failed(app: &mut App) {
    if st(app).task.take().is_some() {
        st(app).local = true;
        app.sched.defer(W_CAPTURE, QUIET_MS, true);
    }
}

fn read_plan(r: &mut Reader) -> Option<Planned> {
    let replace = match r.u8()? {
        0 => None,
        1 => Some(get_id(r)?),
        _ => return None,
    };
    let record = Record::decode(r.bytes()?)?;
    Some(Planned { replace, record, asset: r.buf.to_vec() })
}

pub(super) fn received(app: &mut App, host: &mut dyn Host, bytes: &[u8]) {
    let mut r = Reader::new(bytes);
    let (Some(HISTORY), Some(req)) = (r.u8(), r.u32()) else { return };
    let Some(task) = app.st.doc_versions.task.as_ref().filter(|t| t.req == req) else { return };
    let current = session::get(app).is_some_and(|s| s.writable() && s.doc.vv == task.vv && !s.batches_pending());
    if !current || app.sched.is_busy() {
        cancel(app, host);
        app.sched.defer(W_CAPTURE, QUIET_MS, true);
        return;
    }
    match r.u8() {
        Some(0) if r.is_empty() => super::cover(app, host),
        Some(1) => {
            let Some(plan) = read_plan(&mut r) else { return failed(app) };
            cancel(app, host);
            super::finish_plan(app, host, plan, true);
        }
        _ => failed(app),
    }
}

fn run(r: &mut Reader, out: &mut Writer) -> Option<()> {
    let actor = ActorId(r.u64()?);
    let ts = r.f64()?;
    let who = Who { email: r.str()?, name: r.str()?, photo: r.str()?, device: &format!("{:016x}", actor.0) };
    let mut cache: Vec<(&Hash, &[u8])> = Vec::new();
    for _ in 0..r.u32()? {
        cache.push((r.take(32)?.try_into().ok()?, r.bytes()?));
    }
    let doc = decode(r.buf).ok()?;
    let assets = |h: &Hash| cache.iter().find(|(k, _)| *k == h).map(|p| p.1);
    if let Some(plan) = plan_auto(&doc, actor, &who, ts, &assets) {
        out.u8(1);
        out.u8(plan.replace.is_some() as u8);
        if let Some(id) = plan.replace { put_id(out, id); }
        out.bytes(&plan.record.encode());
        out.raw(&plan.asset);
    } else {
        out.u8(0);
    }
    Some(())
}

pub(crate) fn worker(host: &mut dyn Host, msg: &[u8]) {
    let mut r = Reader::new(msg);
    let Some(req) = r.u32() else { return };
    let mut out = Writer::default();
    out.u8(HISTORY);
    out.u32(req);
    if run(&mut r, &mut out).is_none() { out.u8(2); }
    crate::doc::v5open::worker_post(host.out(), 0, &out.buf);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ihn_core::doc::{Author, Doc, Tx};
    use ihn_core::id::IdGen;
    use ihn_core::op::{Background, Body, Color, Template, Tool};
    use ihn_core::snapshot::encode_from_checkpoint;
    use ihn_core::v5::sha256::sha256;

    #[test]
    fn history_worker_matches_local_capture_including_coalescing_and_deltas() {
        let actor = ActorId::tab(0x0bad_cafe_0000_0200, 3);
        let mut author = Author::new(IdGen::new(actor, 0), 0);
        let mut doc = Doc::default();
        let mut tx = Tx::new(&doc, &mut author, 1_793_354_400_000);
        let page = tx.page_new(None, Template::Default, (794, 1123), Background::Template);
        doc.apply(&tx.commit());
        let who = Who { email: "ana@example.org", name: "Ana", photo: "", device: &format!("{:016x}", actor.0) };
        let mut cache: Vec<(Hash, Vec<u8>)> = vec![];
        for (i, ts) in [1000.0, 3000.0, 405000.0, 405001.0].into_iter().enumerate() {
            if i < 3 {
                let mut tx = Tx::new(&doc, &mut author, 1_793_354_400_001 + i as u64);
                tx.add_stroke(page, Body::Stroke { tool: Tool::Pen, color: Color::Hex(0x123456),
                    width: 1.5, xy: vec![20., 25., 45., 55. + i as f64], p: Some(vec![0.4, 0.6]) });
                doc.apply(&tx.commit());
            }
            let mut input = Writer::default();
            input.u64(actor.0);
            input.f64(ts);
            for text in [who.email, who.name, who.photo] { input.str(text); }
            input.u32(cache.len() as u32);
            for (hash, asset) in &cache {
                input.raw(hash);
                input.bytes(asset);
            }
            encode_from_checkpoint(&doc, &mut input, None);
            let mut output = Writer::default();
            run(&mut Reader::new(&input.buf), &mut output).unwrap();
            let local = plan_auto(&doc, actor, &who, ts, &|h| cache.iter().find(|e| &e.0 == h).map(|e| e.1.as_slice()));
            let Some(plan) = local else {
                assert_eq!(i, 3);
                assert_eq!(output.buf, [0]);
                continue;
            };
            let mut r = Reader::new(&output.buf);
            assert_eq!(r.u8(), Some(1));
            let result = read_plan(&mut r).unwrap();
            assert_eq!(result.asset, plan.asset);
            assert_eq!(result.record, plan.record);
            assert_eq!(result.replace, plan.replace);
            assert_eq!(result.replace.is_some(), i == 1);
            assert_eq!(result.record.base.is_some(), i == 2);
            let hash = sha256(&plan.asset);
            cache.push((hash, plan.asset));
            let mut tx = Tx::new(&doc, &mut author, 1_793_354_400_010 + i as u64);
            result.commit(hash, &doc, &mut tx);
            doc.apply(&tx.commit());
        }
    }
}
