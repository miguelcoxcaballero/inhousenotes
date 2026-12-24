//! Host-only stress probes. Run from the repository root on Linux.
#[cfg(test)]
mod accounts;
#[cfg(test)]
mod device;
mod display;
mod driver;
mod editor;
mod evidence;
#[cfg(test)]
mod fade;
mod fixture;
mod generate;
#[cfg(test)]
mod grant;
mod idle;
mod journal;
mod kill;
mod peer;
mod raster;
#[cfg(test)]
mod recovery;
#[cfg(test)]
mod restart;
mod samples;
#[cfg(test)]
mod selective;
#[cfg(test)]
mod upgrade;
mod writing;

// Use the actual host's ABI encoder. Do not fork the transaction format here.
#[rustfmt::skip]
#[path = "../../crates/ihn-native/src/store/testing.rs"]
mod encoder;

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("__peer") if args.len() == 1 => peer::run(),
        Some("__trace") if args.len() == 1 => raster::trace(),
        Some("__raster") if args.len() == 1 => raster::report(evidence::Meta::android("raster")),
        Some("__samples") if args.len() == 1 => samples::replay(evidence::Meta::android("samples")),
        Some("__seed") if args.len() == 3 => {
            generate::child(args[1].parse().unwrap(), args[2].parse().unwrap())
        }
        Some("idle") if args.len() <= 2 => {
            let seconds = args.get(1).map_or(60, |s| s.parse().unwrap());
            assert!((1..=600).contains(&seconds));
            idle::run(seconds, evidence::Meta::new(&format!("idle {seconds}")));
        }
        Some("write") if args.len() <= 2 => {
            let count = args.get(1).map_or(120, |s| s.parse().unwrap());
            assert!(count > 0);
            writing::run(count, evidence::Meta::new(&format!("write {count}")));
        }
        Some("scroll") if args.len() <= 2 => {
            let pages = args.get(1).map_or(300, |s| s.parse().unwrap());
            assert!((10..=300).contains(&pages));
            editor::scroll(pages, evidence::Meta::new(&format!("scroll {pages}")));
        }
        Some(op @ ("cycles" | "cycles-settled")) if args.len() <= 2 => {
            let count = args.get(1).map_or(100, |s| s.parse().unwrap());
            assert!(count > 0);
            editor::cycles(
                count,
                op == "cycles-settled",
                evidence::Meta::new(&format!("{op} {count}")),
            );
        }
        Some("kill") if args.len() <= 2 => {
            let count = args.get(1).map_or(1000, |s| s.parse().unwrap());
            assert!(count > 0);
            let meta = evidence::Meta::new(&format!("kill {count}"));
            kill::run(count, meta);
        }
        Some("__writer") if args.len() == 2 => kill::writer(args[1].parse().unwrap()),
        _ => {
            eprintln!(
                "Usage: ihn-stress kill [count=1000] | cycles [count=100] | cycles-settled [count=100] | scroll [pages=300] | write [count=120] | idle [seconds=60]"
            );
            std::process::exit(2)
        }
    }
}
