use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Only remove a directory created exclusively for this run.
pub struct Sandbox(pub PathBuf);
impl Sandbox {
    pub fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("ihn-stress-{}-{nonce}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_dir_all(&self.0) {
            eprintln!("Could not clean test data: {e}");
        }
    }
}

pub struct Meta {
    command: String,
    commit: String,
    date: String,
    clean: bool,
}
fn output(cmd: &str, args: &[&str]) -> String {
    let out = Command::new(cmd).args(args).output().unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

impl Meta {
    pub fn new(args: &str) -> Self {
        Self {
            command: format!(
                "cargo run --manifest-path native/stress/Cargo.toml --release --locked -- {args}"
            ),
            commit: output("git", &["rev-parse", "HEAD"]),
            date: output("date", &["-u", "+%FT%TZ"]),
            clean: output("git", &["status", "--porcelain", "--", "native", "rust"]).is_empty(),
        }
    }
    pub fn android(probe: &str) -> Self {
        let mut m = Self::new("");
        m.command = format!("native/stress/android.sh {probe}");
        m
    }
    pub fn official(&self) -> bool {
        self.clean && !cfg!(debug_assertions)
    }
    pub fn report(&self, key: &str, value: Value, scope: &str, details: Value) {
        let entry = json!({key: {
            "value":value, "command":self.command, "commit":self.commit,
            "date":self.date,"scope":scope, "dirty":!self.clean,
            "arch":std::env::consts::ARCH, "details":details
        }});
        println!("{}", serde_json::to_string_pretty(&entry).unwrap());
    }
}

pub fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.
}

pub fn distribution(samples: &[f64]) -> Value {
    let mut v = samples.to_vec();
    assert!(!v.is_empty() && v.iter().all(|n| n.is_finite() && *n >= 0.));
    v.sort_by(f64::total_cmp);
    let at = |pct: usize| v[(v.len() * pct).div_ceil(100) - 1];
    json!({"samples":v.len(),"p50":at(50),"p95":at(95),"p99":at(99),"max":at(100)})
}

pub fn pss_kib() -> u64 {
    let rollup = fs::read_to_string("/proc/self/smaps_rollup").unwrap();
    rollup
        .lines()
        .find_map(|line| line.strip_prefix("Pss:"))
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
fn nearest_rank() {
    let v: Vec<_> = (1..=100).rev().map(f64::from).collect();
    assert_eq!(
        distribution(&v),
        json!({"samples":100,"p50":50.,"p95":95.,"p99":99.,"max":100.})
    );
    assert_eq!(distribution(&v[..1])["p99"], 100.);
}

/// Approximate used and mapped allocator bytes for diagnosis, independent of OS PSS.
/// Never trim caches or change the allocator during the measurements.
#[cfg(target_env = "gnu")]
pub fn allocator() -> Value {
    // SAFETY: mallinfo2 has no arguments and returns a standalone snapshot by value.
    let m = unsafe { libc::mallinfo2() };
    json!({"inUseBytes":m.uordblks+m.hblkhd,"arenaBytes":m.arena,"mmappedBytes":m.hblkhd,"freeInArenaBytes":m.fordblks})
}
#[cfg(not(target_env = "gnu"))]
pub fn allocator() -> Value {
    Value::Null
}

/// Optional Linux diagnostics only. The profile helper loads jemalloc into a
/// separate cycles-settled process. Ordinary stress and Android runs never
/// require it. Keep raw profiles on the host's private temporary directory.
pub fn profile(label: &str) {
    use std::{ffi::CString, ptr};
    let Some(dir) = std::env::var_os("IHN_STRESS_PROFILE") else {
        return;
    };
    let path = std::path::Path::new(&dir).join(format!("{label}.heap"));
    let filename = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
    let mut name = filename.as_ptr();
    type Mallctl = unsafe extern "C" fn(
        *const libc::c_char,
        *mut libc::c_void,
        *mut usize,
        *mut libc::c_void,
        usize,
    ) -> libc::c_int;
    // SAFETY: resolve only the public jemalloc mallctl function in this
    // process. prof.dump takes a pointer to a C string pointer, copied
    // synchronously. Both pointers live until the call has returned.
    let rc = unsafe {
        let symbol = libc::dlsym(libc::RTLD_DEFAULT, c"mallctl".as_ptr());
        assert!(!symbol.is_null(), "profiling requires jemalloc");
        let call = std::mem::transmute::<*mut libc::c_void, Mallctl>(symbol);
        call(
            c"prof.dump".as_ptr(),
            ptr::null_mut(),
            ptr::null_mut(),
            (&raw mut name).cast(),
            std::mem::size_of_val(&name),
        )
    };
    assert_eq!(rc, 0, "could not dump the sampled heap");
}
