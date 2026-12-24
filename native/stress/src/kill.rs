//! Kill only our own subprocess, while it holds SQLite's WAL writer lock.
//! A requested kill that misses the save is verified too, but never counts towards the target.
use crate::evidence::{distribution, ms, pss_kib, Meta, Sandbox};
use crate::journal::{job, open, submit};
use ihn_app::abi::Io;
use ihn_app::store::{DocRecord, Reply, Tx, Value};
use ihn_core::doc::{Author, Doc, Tx as Edit};
use ihn_core::id::{ActorId, IdGen};
use ihn_core::op::{Background, Body, Color, Template, Tool};
use ihn_core::snapshot::encode_batch;
use ihn_native::blob::Blob;
use ihn_native::store::TxJob;
use serde_json::json;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const ACTOR: u64 = 0x50100;
const DOC: &str = "synthetic";
const MIME: &str = "application/octet-stream";
const SMALL: usize = 180_000; // external, not inline
const LARGE: usize = 2_000_000;

fn batches(seed: usize) -> [Vec<u8>; 3] {
    let mut doc = Doc::default();
    let mut a = Author::new(IdGen::new(ActorId(ACTOR), 0), 0);
    std::array::from_fn(|i| {
        let page = doc.order().first().copied();
        let mut edit = Edit::new(&doc, &mut a, 1_700_000_000_000 + i as u64);
        if let Some(page) = page {
            let y = (seed % 900 + 20 * i) as f64;
            edit.add_stroke(
                page,
                Body::Stroke {
                    tool: Tool::Pen,
                    color: Color::parse("#124081"),
                    width: 2.,
                    xy: vec![10., y, 22., y + 8., 31., y - 2., 35., y],
                    p: None,
                },
            );
        } else {
            edit.page_new(None, Template::Default, (794, 1123), Background::Template);
        }
        let batch = edit.commit();
        assert_eq!(batch.seq, (i + 1) as u32);
        let bytes = encode_batch(&batch).0;
        doc.apply_owned(batch);
        bytes
    })
}

fn payload(seed: usize, seq: u8) -> Vec<u8> {
    let size = if seq == 2 { SMALL } else { LARGE };
    vec![(seed as u8).wrapping_add(seq); size]
}

fn save(seed: usize, seq: u8, batches: &[Vec<u8>; 3]) -> TxJob {
    let mut t = Tx::new();
    t.strict = true;
    if seq == 2 {
        let d = DocRecord {
            account: "test".into(),
            name: DOC.into(),
            ..Default::default()
        };
        t.doc_put(DOC, &d);
        t.ops_append(DOC, ACTOR, 1, &batches[0]);
    }
    t.ops_append(DOC, ACTOR, seq.into(), &batches[seq as usize - 1]);
    let bytes = payload(seed, seq);
    t.asset_put(&[seq; 32], 1, MIME, bytes.len() as f64);
    t.asset_ref(&[seq; 32], 1, false);
    job(t, vec![Blob::mem(bytes, MIME)])
}

pub fn writer(seed: usize) {
    // Refuse to open any existing data, even if this internal command is invoked by hand.
    let dir = Path::new("new-writer");
    fs::create_dir(dir).unwrap();
    let s = open(dir);
    let b = batches(seed);
    let start = Instant::now();
    submit(&s, save(seed, 2, &b));
    let ns = start.elapsed().as_nanos();
    let pss = pss_kib();
    let pending = save(seed, 3, &b);
    // This line is the only acknowledgement. Nothing else can be writing behind it.
    println!("{ns} {pss}");
    std::io::stdout().flush().unwrap();
    let mut token = [0];
    std::io::stdin().read_exact(&mut token).unwrap();
    assert_eq!(token, [1]);
    submit(&s, pending);
    // A missed kill must not turn into a graceful shutdown.
    let _ = std::io::stdin().read(&mut token);
}

fn verify(dir: &Path, seed: usize) -> bool {
    let s = open(dir);
    let mut t = Tx::new();
    t.doc_get(DOC);
    t.ops_scan(DOC);
    t.asset_get(&[2; 32]);
    t.asset_get(&[3; 32]);
    let data = submit(&s, job(t, vec![]));
    let io = Io {
        req: 0,
        status: 0,
        obj: 0,
        data: &data.data,
    };
    let mut r = Reply::new(&io);
    let d = r.doc().expect("lost acknowledged document");
    assert_eq!(d.name, DOC);
    let ops = r.ops();
    assert!((2..=3).contains(&ops.len()), "lost acknowledged edit");
    assert_eq!(
        d.seq.iter().collect::<Vec<_>>(),
        vec![(ACTOR, &(ops.len() as u32))]
    );
    for (i, want) in batches(seed).iter().take(ops.len()).enumerate() {
        assert_eq!(
            ops[i],
            (ACTOR, (i + 1) as u32, want.as_slice()),
            "changed journal at attempt {seed}"
        );
    }
    assert_eq!(data.blobs.len(), ops.len() - 1);
    for seq in 2..=3 {
        let row = r.value();
        if seq > ops.len() {
            assert_eq!(row, Value::Undef, "torn asset");
        } else {
            let expected = payload(seed, seq as u8);
            assert_eq!(row.get("refs").as_f64(), Some(1.));
            assert_eq!(row.get("size").as_f64(), Some(expected.len() as f64));
            assert!(matches!(row.get("blob"), Value::Blob { .. }));
            assert!(
                data.blobs[seq - 2].1.read().unwrap() == expected,
                "damaged asset at attempt {seed}"
            );
        }
    }
    assert!(r.reader().is_empty());
    assert_eq!(
        fs::read_dir(dir.join("files/ihn/blobs")).unwrap().count(),
        ops.len() - 1,
        "orphan after recovery"
    );
    ops.len() == 3
}

// WAL_WRITE_LOCK is the first of the 8 lock bytes after two 48-byte WAL index headers and
// 24 bytes of checkpoint state. This only asks the kernel who holds it. Never take the lock.
pub(crate) fn owns_lock(shm: &File, pid: libc::pid_t) -> bool {
    // SAFETY: flock consists of integer fields. F_GETLK fills that struct synchronously.
    unsafe {
        let mut lock: libc::flock = std::mem::zeroed();
        lock.l_type = libc::F_WRLCK as _;
        lock.l_whence = libc::SEEK_SET as _;
        lock.l_start = 120;
        lock.l_len = 1;
        assert_eq!(libc::fcntl(shm.as_raw_fd(), libc::F_GETLK, &mut lock), 0);
        lock.l_type == libc::F_WRLCK as i16 && lock.l_pid == pid
    }
}

struct Victim(Child);
impl Drop for Victim {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn interrupt(v: &mut Victim, shm: &File, seed: usize) -> bool {
    let pid = v.0.id() as libc::pid_t;
    let start = Instant::now();
    v.0.stdin.as_mut().unwrap().write_all(&[1]).unwrap();
    let mut hit = false;
    while start.elapsed() < Duration::from_millis(100) {
        if owns_lock(shm, pid) {
            // Vary the point of interruption, including writes to the external blob.
            let delay = Duration::from_micros([0, 10, 40, 100, 180, 300][seed % 6]);
            let now = Instant::now();
            while now.elapsed() < delay {
                std::hint::spin_loop();
            }
            // SAFETY: pid is our positive, live, unreaped child. waitpid only writes its status.
            unsafe {
                let mut status = 0;
                assert_eq!(libc::kill(pid, libc::SIGSTOP), 0);
                assert_eq!(libc::waitpid(pid, &mut status, libc::WUNTRACED), pid);
                assert!(libc::WIFSTOPPED(status));
            }
            hit = owns_lock(shm, pid);
            break;
        }
        std::thread::yield_now();
    }
    v.0.kill().unwrap();
    assert_eq!(v.0.wait().unwrap().signal(), Some(libc::SIGKILL));
    hit
}

pub fn run(target: usize, meta: Meta) {
    let exe = std::env::current_exe().unwrap();
    let mut commit = Vec::new();
    let mut restart = Vec::new();
    let mut memory = Vec::new();
    let mut attempts = 0;
    let mut complete = 0;
    while commit.len() < target {
        attempts += 1;
        assert!(
            attempts <= 2 * target + 10,
            "could not confirm WAL lock during enough saves"
        );
        let dir = Sandbox::new();
        let root = dir.0.join("new-writer");
        let mut v = Victim(
            Command::new(&exe)
                .current_dir(&dir.0)
                .arg("__writer")
                .arg(attempts.to_string())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut ack = String::new();
        BufReader::new(v.0.stdout.take().unwrap())
            .read_line(&mut ack)
            .unwrap();
        let (ns, kib) = ack
            .trim()
            .split_once(' ')
            .expect("writer exited before the ack");
        let shm = File::open(root.join("files/ihn/store.db-shm")).unwrap();
        let hit = interrupt(&mut v, &shm, attempts);
        drop(shm);
        let t = Instant::now();
        let saved = verify(&root, attempts);
        if hit {
            commit.push(ns.parse::<f64>().unwrap() / 1e6);
            memory.push(kib.parse::<f64>().unwrap());
            restart.push(ms(t.elapsed()));
            complete += usize::from(saved);
        }
    }
    let key = if target >= 1000 && meta.official() {
        "native.killLosses"
    } else {
        "stress.killLosses"
    };
    meta.report(key,json!(0),
        "Linux host, production native SQLite WAL. A strict transaction acknowledges a new page, stroke and external asset. SIGKILL during the next strict save. Cold store reopen after every attempt. Not a power-loss test.",
        json!({"attempts":attempts,"confirmedWriterKills":target,"acknowledgedStrokesVerified":target,
            "wholeInFlightSaves":complete,"abortedInFlightSaves":target-complete,
            "strictTxMs":distribution(&commit),"reopenAndVerifyMs":distribution(&restart),
            "writerPssKiB":distribution(&memory)}));
}
