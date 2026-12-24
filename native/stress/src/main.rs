//! Host-only stress probes. Run from the repository root on Linux.
mod driver;
mod editor;
mod evidence;
mod generate;
mod journal;
mod kill;

// Use the actual host's ABI encoder. Do not fork the transaction format here.
#[rustfmt::skip]
#[path = "../../crates/ihn-native/src/store/testing.rs"]
mod encoder;

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("__seed") if args.len() == 3 => {
            generate::child(args[1].parse().unwrap(), args[2].parse().unwrap())
        }
        Some("scroll") if args.len() == 1 => editor::scroll(evidence::Meta::new("scroll")),
        Some("cycles") if args.len() <= 2 => {
            let count = args.get(1).map_or(100, |s| s.parse().unwrap());
            assert!(count > 0);
            editor::cycles(count, evidence::Meta::new(&format!("cycles {count}")));
        }
        Some("kill") if args.len() <= 2 => {
            let count = args.get(1).map_or(1000, |s| s.parse().unwrap());
            assert!(count > 0);
            let meta = evidence::Meta::new(&format!("kill {count}"));
            kill::run(count, meta);
        }
        Some("__writer") if args.len() == 2 => kill::writer(args[1].parse().unwrap()),
        _ => {
            eprintln!("Usage: ihn-stress kill [count=1000] | cycles [count=100] | scroll");
            std::process::exit(2)
        }
    }
}
