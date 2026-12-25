//! Runs the engine over files, for tests/v6/pdf/corpus.py: `corpus OUT_DIR FILE…` prints a line per file (JSON) and
//! writes `OUT_DIR/<n>.pdf` with a copy of its pages (at most 40, or `PAGES`), every one with a mark as ink, and `<n>.src.pdf`
//! with the source rebuilt from that copy. With what pdflib-copy.mjs wrote before, also `<n>.new.pdf`, the copy placed as
//! the web export does, and `<n>.oldnew.pdf`, the source rebuilt from pdf-lib's copy `<n>.old.pdf`.
use ihn_pdf::*;
use std::time::Instant;

const CALL: &str = "q /IHN6Ink Do Q";

fn info() -> Info<'static> {
    Info { title: "t", subject: "", creator: "", producer: "ihn-pdf", time: 0.0, keywords: Keywords::Text("") }
}

fn json(s: &str) -> String {
    let mut out = String::from("\"");
    for u in s.encode_utf16() {
        out += &format!("\\u{u:04x}");
    }
    out + "\""
}

fn uses(slots: usize) -> Vec<Use> { (0..slots).map(|i| Use { slot: i, page: i, inked: true }).collect() }

fn copied(pdf: &mut Pdf, slots: usize, placement: Placement) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    let mut b = Builder::new(&mut out, slots);
    b.states(&[("GSn", 1.0, "Normal")]);
    b.copy(pdf, &uses(slots), None)?;
    let form = Form { content: "/GSn gs 1 0 0 rg 0 0 3 3 re f", packed: None, size: (100.0, 100.0), images: &[] };
    (0..slots).for_each(|i| assert!(b.ink(i, CALL, "IHN6Ink", &form, placement, None).is_ok()));
    b.finish(&info());
    Ok(out)
}

fn rebuilt(export: &[u8], slots: usize) -> Result<Vec<u8>, Error> {
    let (mut export, mut out) = (export, Vec::new());
    let mut exported = Pdf::open(&mut export)?;
    let mut b = Builder::new(&mut out, slots);
    b.copy(&mut exported, &uses(slots), Some(StripInk { call: CALL, name: "IHN6Ink" }))?;
    b.finish(&info());
    Ok(out)
}

fn run(data: &[u8], name: &str) -> Result<String, Error> {
    let t = Instant::now();
    let mut src = data;
    let mut pdf = Pdf::open(&mut src)?;
    let open = t.elapsed().as_secs_f64() * 1000.0;
    let n = pdf.page_count();
    let mut sizes = String::new();
    for i in 0..n.min(40) {
        let (w, h) = pdf.page_info(i)?.size();
        sizes += &format!("{}[{w},{h}]", if i > 0 { "," } else { "" });
    }
    let mut files = Vec::new();
    for a in pdf.attachments()? {
        let (mut real, mut sum) = (0, 1);
        pdf.attachment_to(&a, &mut |d| {
            real += d.len();
            sum = flate::adler32(sum, d);
            true
        })?;
        files.push(format!("[{},{},{real},{sum}]", json(&a.name), pdf.attachment_size(&a)?));
    }
    let (title, keywords) = (pdf.info("Title")?, pdf.info("Keywords")?);
    let mut images = 0;
    let mut unread = 0;
    for i in 0..n.min(10) {
        for r in pdf.images(i)? {
            images += 1;
            unread += pdf.image(r.id).is_err() as u32;
        }
    }
    let t = Instant::now();
    let slots = n.min(std::env::var("PAGES").ok().and_then(|v| v.parse().ok()).unwrap_or(40));
    let out = copied(&mut pdf, slots, Placement::Visible)?;
    let copy = t.elapsed().as_secs_f64() * 1000.0;
    std::fs::write(format!("{name}.pdf"), &out).unwrap();
    std::fs::write(format!("{name}.src.pdf"), rebuilt(&out, slots)?).unwrap();
    if let Ok(old) = std::fs::read(format!("{name}.old.pdf")) {
        std::fs::write(format!("{name}.new.pdf"), copied(&mut pdf, slots, Placement::Media)?).unwrap();
        std::fs::write(format!("{name}.oldnew.pdf"), rebuilt(&old, slots)?).unwrap();
    }
    Ok(format!(
        "\"pages\":{n},\"sizes\":[{sizes}],\"files\":[{}],\"title\":{},\"keywords\":{},\"rebuilt\":{},\"encrypted\":{},\"images\":{images},\"unread\":{unread},\"openMs\":{open:.2},\"copyMs\":{copy:.2},\"in\":{},\"out\":{}",
        files.join(","),
        json(&title.unwrap_or_default()),
        json(&keywords.unwrap_or_default()),
        pdf.was_rebuilt(),
        pdf.is_encrypted(),
        data.len(),
        out.len()
    ))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    for (i, path) in args[1..].iter().enumerate() {
        let data = std::fs::read(path).unwrap();
        let name = format!("{}/{i}", args[0]);
        match run(&data, &name) {
            Ok(s) => println!("{{\"file\":{path:?},\"n\":{i},{s}}}"),
            Err(e) => println!("{{\"file\":{path:?},\"n\":{i},\"error\":\"{e:?}\"}}"),
        }
    }
}
