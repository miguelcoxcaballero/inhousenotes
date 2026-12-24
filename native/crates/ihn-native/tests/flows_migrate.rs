//! The update from the app that was a WebView: the data of 5.x, written by a real Chromium into the profile of that app
//! (tests/profiles.mjs), read by the native engine, merged, and in Drive for another device.
//! Web test: tests/v6/e2e 13-migrate, and internal-store for the reading of the records (docs/native/FLOWS.md).
#![cfg(all(feature = "ui", feature = "testapi"))]

mod driver;

use driver::user::*;
use driver::*;
use ihn_native::engine::Options;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Instant;

const DUMPS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/v6/fixtures/v5/storage/");

fn profiles() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("ihn-profiles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ok = std::process::Command::new("node").arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/profiles.mjs")).arg(&dir).status().unwrap().success();
        assert!(ok, "Chromium wrote no profiles");
        dir
    })
}
fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for f in std::fs::read_dir(from).unwrap().flatten() {
        let (kind, to) = (f.file_type().unwrap(), to.join(f.file_name()));
        if kind.is_dir() {
            copy(&f.path(), &to);
        } else if kind.is_file() {
            std::fs::copy(f.path(), to).unwrap();
        }
    }
}
fn expected(name: &str) -> Value { serde_json::from_slice(&std::fs::read(format!("{DUMPS}{name}.expect.json")).unwrap()).unwrap() }
fn strokes(e: &Value) -> Vec<Value> { e["document"]["pages"].as_array().unwrap().iter().flat_map(|p| p["strokeIds"].as_array().unwrap().clone()).collect() }

/// The phone at its first start after the update, before anything ran.
fn updated(net: &Net, dir: &Dir, name: &str) -> Phone {
    let legacy = dir.0.join("app_webview");
    if !legacy.exists() {
        copy(&profiles().join(name), &legacy);
    }
    Phone::start_with(net, dir, Options { legacy, ..landscape() }, "")
}
fn net_for(name: &str) -> (Net, Value) {
    let e = expected(name);
    let net = Net::new();
    match e["document"]["driveFixture"].as_str() {
        Some(f) => {
            let (id, title) = (e["document"]["id"].as_str().unwrap(), if f == "r0" { "'r0.pdf'" } else { "undefined" });
            net.eval(&format!("lib.addScene(mock, '{f}', {{ id: '{id}', title: {title} }})"));
        }
        None => {
            net.eval("lib.addAccounts(mock)");
        }
    }
    (net, e)
}
fn migrated(p: &mut Phone) -> Value {
    p.until("the app is ready", |p| p.e.is_ready());
    let t = Instant::now();
    p.until("everything of 5.x is taken over and removed", |p| p.state("migrate")["deleted"] == true);
    let s = p.state("migrate");
    eprintln!("removed after {:?}", t.elapsed());
    assert_eq!(s["errors"], json!([]));
    s
}
/// Opens the document from Home and waits until all lines are in it.
fn has(p: &mut Phone, id: &str, ids: &[Value]) {
    p.until("the card", |p| p.is(&card("#drive-recents", id)));
    p.quiet();
    p.click(&card("#drive-recents", id));
    p.opened(id);
    p.until("all lines", |p| p.cmd("migrate.has", json!({ "ids": ids })) == json!([]));
}

fn update(name: &str) {
    let (net, e) = net_for(name);
    let (a, b) = (Dir::new(&format!("up-{name}")), Dir::new(&format!("fresh-{name}")));
    let mut p = updated(&net, &a, name);
    let s = migrated(&mut p);
    // Who was signed in is signed in.
    p.until("Home, signed in", |p| p.state("shell")["view"] == "home" && p.state("auth")["signedIn"] == true);
    let ids = strokes(&e);
    let Some(old) = e["document"]["id"].as_str() else {
        // A folder made without a connection: once in Drive.
        let id = s["folders"][0][1].as_str().unwrap().to_string();
        assert_eq!(s["folders"].as_array().unwrap().len(), 1);
        p.until("the folder is in Drive", |_| net.file(&id, "name") == "Offline folder");
        assert_eq!(net.eval("return [...mock.drive.files.values()].filter(f => f.name === 'Offline folder' && !f.trashed).length"), 1);
        return;
    };
    let id = s["docs"].as_array().unwrap().iter().find(|d| d[0] == old).unwrap_or_else(|| panic!("{old} is not in {s}"))[1].as_str().unwrap().to_string();
    let title = format!("{}.pdf", e["document"]["name"].as_str().unwrap());
    if old.starts_with("local-") {
        assert_ne!(id, old);
        p.until("the document is in Drive", |_| net.file(&id, "name") == *title);
        assert_eq!(net.eval(&format!("return [...mock.drive.files.values()].filter(f => f.name === {title:?} && !f.trashed).length")), 1);
    } else {
        assert_eq!(id, old);
    }
    has(&mut p, &id, &ids);
    // The start after that takes nothing over again.
    p.click("#btn-drive-home");
    p.quiet();
    p.no_errors();
    drop(p);
    let mut p = updated(&net, &a, name);
    has(&mut p, &id, &ids);
    let live = p.state("doc.session")["live"].clone();
    assert_eq!(live, ids.len(), "lines came twice or are missing");
    // And another device gets them out of Drive.
    let mut q = Phone::tablet(&net, &b);
    has(&mut q, &id, &ids);
}

#[test]
fn a_notebook_that_the_background_worker_had_open() { update("background-worker") }
#[test]
fn a_notebook_made_without_a_connection() { update("local-doc") }
#[test]
fn a_folder_made_without_a_connection() { update("local-folder") }
#[test]
fn a_notebook_changed_without_a_connection() { update("offline-dirty") }
#[test]
fn a_notebook_left_before_its_upload() { update("pending-exit") }
#[test]
fn a_notebook_with_a_recovery_copy() { update("recoveries") }
#[test]
fn a_notebook_with_a_copy_in_conflict() { update("recovery-conflict") }
#[test]
fn a_notebook_with_lines_in_the_journal_alone() { update("stroke-ops-pending") }
#[test]
fn a_notebook_with_packed_lines() { update("xor-packed") }

#[test]
fn a_process_killed_in_the_middle_goes_on_at_the_next_start() {
    let (net, e) = net_for("offline-dirty");
    let ids = strokes(&e);
    for step in 0..4 {
        let a = Dir::new(&format!("killed-{step}"));
        let mut p = updated(&net, &a, "offline-dirty");
        match step {
            0 => p.run(5),
            1 => p.until("the app starts", |p| p.e.is_ready()),
            2 => p.until("it began", |p| p.e.is_ready() && { let s = p.state("migrate"); s["busy"] == true || s["docs"] != json!([]) }),
            _ => p.until("it wrote", |p| p.e.is_ready() && p.state("migrate")["docs"] != json!([])),
        }
        drop(p);
        let mut p = updated(&net, &a, "offline-dirty");
        migrated(&mut p);
        has(&mut p, "scene-template", &ids);
        assert_eq!(p.state("doc.session")["live"], ids.len(), "killed at {step}: lines came twice");
    }
}
