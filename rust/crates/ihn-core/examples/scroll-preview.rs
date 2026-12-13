//! cargo run --release --manifest-path rust/Cargo.toml -p ihn-core --example scroll-preview
//! Compare the original 40-stroke preview loop with streaming. Excludes canvas rasterization.
use ihn_core::doc::{Author, Doc, Tx};
use ihn_core::id::{ActorId, IdGen};
use ihn_core::op::{Background, Body, Color, Template, Tool};
use ihn_core::render::cmd::Cmds;
use ihn_core::render::page::{Bg, PageView, Staged};
use ihn_core::render::template::Templates;
use ihn_core::render::thumb::ScrollPreview;
use ihn_core::render::{PageItems, PathCache};
use std::time::Instant;

fn view<'a>(items: &'a PageItems<'a>) -> PageView<'a> {
    PageView { w: 794.0, h: 1123.0, bg: Bg::Template(Template::Default), items }
}

fn main() {
    for n in [41, 800, 2400, 9600] {
        let mut doc = Doc::default();
        let mut author = Author::new(IdGen::new(ActorId::tab(0x0bad_cafe_0000_0200, 3), 0), 0);
        let mut tx = Tx::new(&doc, &mut author, 1_793_354_400_000);
        let page = tx.page_new(None, Template::Default, (794, 1123), Background::Template);
        for i in 0..n {
            let y = (i % 1100) as f64;
            let tool = if i % 7 == 0 { Tool::Highlighter } else { Tool::Pen };
            let xy = vec![10.0, y, 35.0, y + 3.0, 72.0, y + 1.0];
            tx.add_stroke(page, Body::Stroke { tool, color: Color::Hex(0x024681), width: 2.0, xy, p: None });
        }
        let batch = tx.commit();
        doc.apply(&batch);
        let render = |stream| {
            let mut c = Cmds::new();
            let mut paths = PathCache::default();
            let mut job = ScrollPreview::begin(&mut c, 794.0, 1123.0);
            let start = Instant::now();
            let items = |base| if base { PageItems::backdrop(&doc, page, &|_| None) } else { PageItems::collect(&doc, page, &|_| None) };

            job.background(&mut c, &mut Templates::new(901, 902), &mut paths, &view(&items(stream)));
            if stream {
                while !job.document_strokes(&mut c, &mut paths, &doc, page, 40) {}
            } else {
                loop {
                    let all = items(false);
                    if job.strokes(&mut c, &mut paths, &view(&all), 40) { break; }
                }
            }
            job.finish(&mut c, 1);
            (start.elapsed().as_micros(), c.take())
        };
        let (old, reference) = render(false);
        let (new, actual) = render(true);
        assert!(reference == actual, "preview commands differ for {n} strokes");
        println!("{n} strokes, {} identical bytes, {old} -> {new} us", actual.len());

        // Model eight 40-stroke chunks per yield. Rebuild the old view on
        // every resume, then compare the entire byte stream with direct reads.
        let staged = |stream| {
            let mut c = Cmds::new();
            let mut paths = PathCache::default();
            let items = || PageItems::collect(&doc, page, &|_| None);
            let mut job = Staged::begin(&mut c, &mut Templates::new(901, 902), (794, 1123), &view(&items()), 1.0);
            let start = Instant::now();
            'slices: loop {
                if stream && job.ink_phase() {
                    for _ in 0..8 {
                        if job.paint_ink(&mut c, &mut paths, &doc, page, 40) { break 'slices; }
                    }
                } else {
                    let all = items();
                    for _ in 0..8 {
                        if job.paint(&mut c, &mut paths, &view(&all), 40) { break 'slices; }
                    }
                }
            }
            job.discard(&mut c);
            (start.elapsed().as_micros(), c.take())
        };
        let (old, reference) = staged(false);
        let (new, actual) = staged(true);
        assert!(reference == actual, "staged commands differ for {n} strokes");
        println!("staged {n} strokes, {} identical bytes, {old} -> {new} us", actual.len());
    }
}
