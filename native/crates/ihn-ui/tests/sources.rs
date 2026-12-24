//! Every literal selector, markup, inline style and keyframe in the sources of `ihn-app`, against this crate: whatever
//! the app can ask for must be understood.
mod app;
use app::{page, vp, PHONE};
use ihn_ui::tree::Id;
use ihn_ui::ui::Media;
use std::path::Path;

/// The string literals of a Rust source with the code before each (up to the previous `;`, `{` or `}`), without comments and tests.
fn literals(src: &str) -> Vec<(String, String)> {
    let src = src.split("#[cfg(test)]\nmod ").next().unwrap();
    let c: Vec<char> = src.chars().collect();
    let (mut i, mut start, mut out) = (0, 0, vec![]);
    while i < c.len() {
        match c[i] {
            '/' if c.get(i + 1) == Some(&'/') => { while i < c.len() && c[i] != '\n' { i += 1 } start = i }
            '\'' if c.get(i + 2) == Some(&'\'') => i += 3,
            '\'' if c.get(i + 1) == Some(&'\\') => { i += 2; while c[i] != '\'' || c[i - 1] == '\\' && c[i - 2] != '\\' { i += 1 } i += 1 }
            '"' => {
                let mut hashes = 0;
                while i > hashes && c[i - 1 - hashes] == '#' { hashes += 1 }
                let raw = i > hashes && c[i - 1 - hashes] == 'r' && !(i > hashes + 1 && (c[i - 2 - hashes].is_alphanumeric() || c[i - 2 - hashes] == '_'));
                let before: String = c[start..i].iter().collect();
                i += 1;
                let mut s = String::new();
                loop {
                    if c[i] == '"' && (!raw || (1..=hashes).all(|k| c.get(i + k) == Some(&'#'))) { i += 1; break }
                    if c[i] == '\\' && !raw {
                        i += 1;
                        match c[i] { 'n' => s.push('\n'), 't' => s.push('\t'), '\n' => { while c[i + 1].is_whitespace() { i += 1 } } 'u' => { while c[i] != '}' { i += 1 } s.push('x') } k => s.push(k) }
                    } else { s.push(c[i]) }
                    i += 1;
                }
                out.push((before, s));
            }
            ';' | '{' | '}' => { i += 1; start = i }
            _ => i += 1,
        }
    }
    out
}
/// `format!` placeholders become a number.
fn filled(s: &str) -> String {
    let (mut out, mut c) = (String::new(), s.chars().peekable());
    while let Some(k) = c.next() {
        if (k == '{' || k == '}') && c.peek() == Some(&k) { out.push(k); c.next(); }
        else if k == '{' { for k in c.by_ref() { if k == '}' { break } } out.push('1') } else { out.push(k) }
    }
    out
}
fn sources(d: &Path, out: &mut Vec<String>) {
    let mut v: Vec<_> = std::fs::read_dir(d).unwrap().map(|e| e.unwrap().path()).collect();
    v.sort();
    for p in v { if p.is_dir() { sources(&p, out) } else if p.extension().is_some_and(|e| e == "rs") && !p.to_string_lossy().contains("test") { out.push(std::fs::read_to_string(p).unwrap()) } }
}

#[test]
fn everything_the_app_writes_is_understood() {
    let mut files = vec![];
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../rust/crates/ihn-app/src"), &mut files);
    let mut ui = page(vp(PHONE), Media::default());
    let host = ui.doc.by_id("drive-home");
    let (mut selectors, mut markup, mut styles, mut n) = (0, 0, 0, 0);
    let mut seen = 0;
    let mut bad = vec![];
    for f in &files {
        let lits = literals(f);
        for (i, (before, s)) in lits.iter().enumerate() {
            n += 1;
            let code = before.trim_end().trim_end_matches("&format!(").trim_end();
            let what = if s.trim_start().starts_with('<') && s.trim_start()[1..].starts_with(|c: char| c.is_ascii_lowercase()) {
                markup += 1;
                ui.doc.insert_html(host, Id::NONE, &if before.contains("format!") { filled(s) } else { s.clone() });
                "markup"
            } else if code.ends_with(',') && code.contains(".query(") && !code[code.rfind(".query(").unwrap()..].contains('"') {
                selectors += 1;
                // A leading placeholder is itself a selector.
                let s = s.strip_prefix('{').and_then(|r| r.split_once('}')).map_or(s.clone(), |r| format!("div{}", r.1));
                ui.doc.query(Id::DOCUMENT, &if before.contains("format!") { filled(&s) } else { s });
                "selector"
            } else if before.contains(".style(") && before.contains("Some(") && i > 0 && before.trim_end().ends_with(['(', '{']) && !s.is_empty() && lits[i - 1].0.contains(".style(") {
                styles += 1;
                let v = if before.contains("format!") { filled(s) } else { s.clone() };
                ui.doc.inline(host, &lits[i - 1].1, Some(&v));
                "style"
            } else { continue };
            let d = ui.diagnostics();
            for d in &d[seen..] { if d.reason.is_none() { bad.push(format!("{what} {s:.200}\n    {}", d.text)) } }
            seen = d.len();
        }
    }
    println!("{n} literals: {selectors} selectors, {markup} pieces of markup, {styles} inline styles");
    assert!(selectors > 30 && markup > 40 && styles > 40);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
