//! Measures `hand::own` with real letters (UJIpenchars2): lines of text put together from the letters of one writer,
//! and how many of the letters that it finds are the right ones, cut where they begin and end.
use ihn_core::hand::own::{self, Line};
use std::collections::BTreeMap;
type Strokes = Vec<Vec<f64>>;

fn load(path: &str) -> BTreeMap<String, BTreeMap<char, Vec<Strokes>>> {
    let text = std::fs::read_to_string(path).unwrap();
    let mut out: BTreeMap<String, BTreeMap<char, Vec<Strokes>>> = BTreeMap::new();
    let mut now: Option<(String, char)> = None;
    for l in text.lines() {
        let l = l.trim();
        if let Some(r) = l.strip_prefix("WORD ") {
            let (c, who) = r.split_once(' ').unwrap();
            let who = who.rsplit_once('-').unwrap().0.to_string();
            let c = c.chars().next().unwrap();
            out.entry(who.clone()).or_default().entry(c).or_default().push(Vec::new());
            now = Some((who, c));
        } else if let Some(r) = l.strip_prefix("POINTS ") {
            let v: Vec<f64> = r.split_once('#').unwrap().1.split_whitespace().map(|n| n.parse().unwrap()).collect();
            let (w, c) = now.as_ref().unwrap();
            out.get_mut(w).unwrap().get_mut(c).unwrap().last_mut().unwrap().push(v);
        }
    }
    out
}

const TEXTS: [&str; 14] = [
    "Calcula la derivada de la función", "en el punto x igual a 3 y explica", "el resultado que has obtenido",
    "Un objeto cae desde 20 metros de altura", "¿Cuánto tiempo tarda en llegar al suelo?", "La energía cinética del bloque es",
    "mayor que la potencial, según el gráfico", "Los vectores son linealmente dependientes", "Ejercicio 15: halla el área del triángulo",
    "pequeño, fuerza, joven, whisky, kilo", "Solución: hay que sustituir z por 47", "Primero dibujamos las fuerzas y luego", "sumamos los valores. Queda 6890 N", "El año que viene quizá zumo de kiwi",
];

/// The letters of `who` one after the other. `joined`: letters that end at the right run into the next one.
fn compose(own: &BTreeMap<char, Vec<Strokes>>, text: &str, joined: bool, seed: usize) -> (Line, Vec<(char, f64, f64)>) {
    let k = 0.02; // 100 units to the millimetre; about 9 page units for an x
    let (mut x, mut line, mut truth) = (40.0, Line::default(), Vec::new());
    let mut open: Option<usize> = None;
    let body: Vec<f64> = "aceosnm".chars().filter_map(|c| own.get(&c)).flatten().flat_map(|s| s.iter().flat_map(|q| q.chunks_exact(2).map(|p| p[1]))).collect();
    let _ = body;
    for (i, c) in text.chars().enumerate() {
        let Some(set) = own.get(&c) else { x += 9.0; open = None; continue };
        let s = &set[(i * 7 + seed) % set.len()];
        let l = s.iter().flat_map(|q| q.chunks_exact(2).map(|p| p[0])).fold(f64::MAX, f64::min);
        let w = s.iter().flat_map(|q| q.chunks_exact(2).map(|p| p[0])).fold(f64::MIN, f64::max) - l;
        truth.push((c, x, x + w * k));
        for (n, q) in s.iter().enumerate() {
            let pts: Vec<f64> = q.chunks_exact(2).flat_map(|p| [x + (p[0] - l) * k, 100.0 + p[1] * k + 0.004 * x]).collect();
            let start = (pts[0], pts[1]);
            if let Some(o) = open.filter(|_| n == 0 && joined) {
                let s: &mut Vec<f64> = &mut line.strokes[o];
                let e = (s[s.len() - 2], s[s.len() - 1]);
                if start.0 > e.0 && start.0 - e.0 < 9.0 && (start.1 - e.1).abs() < 9.0 {
                    s.extend_from_slice(&pts);
                    open = None;
                    continue;
                }
            }
            line.strokes.push(pts);
        }
        // It ends at its right side: a next letter could be joined to it.
        open = s.first().filter(|q| s.len() == 1 && q[q.len() - 2] > l + w * 0.8).map(|_| line.strokes.len() - 1);
        x += w * k + 2.2 + ((i * 13 + seed) % 5) as f64 * 0.35;
    }
    (line, truth)
}

fn main() {
    let all = load(&std::env::args().nth(1).unwrap());
    let some: usize = std::env::args().nth(2).and_then(|n| n.parse().ok()).unwrap_or(12);
    for joined in [false, true] {
        let (mut good, mut bad, mut kept, mut wrong, mut letters, mut t) = (0, 0, 0, 0, 0, 0u128);
        let mut confused: BTreeMap<(char, char), u32> = BTreeMap::new();
        for (who, own) in all.iter().step_by((all.len() / some).max(1)).take(some) {
            let lines: Vec<_> = TEXTS.iter().enumerate().map(|(i, t)| compose(own, t, joined, i)).collect();
            let input: Vec<(Line, String)> = lines.iter().zip(TEXTS).map(|(l, t)| (l.0.clone(), t.to_string())).collect();
            let start = std::time::Instant::now();
            let (hand, report) = own::learn_with(&input);
            t += start.elapsed().as_millis();
            let (mut g, mut b, mut k, mut w) = (0, 0, 0, 0);
            for (line, c, from, to, used) in report {
                // The same letter where it really is.
                let mid = (from + to) / 2.0;
                let truth = lines[line].1.iter().filter(|t| t.0 == c).map(|t| ((t.1 + t.2) / 2.0 - mid).abs() + ((t.2 - t.1) - (to - from)).abs() * 0.5).fold(f64::MAX, f64::min);
                let ok = truth < 3.0;
                if ok { g += 1 } else { b += 1 }
                if used { if ok { k += 1 } else { w += 1; let near = lines[line].1.iter().min_by(|p, q| ((p.1 + p.2) / 2.0 - mid).abs().total_cmp(&((q.1 + q.2) / 2.0 - mid).abs())).unwrap().0; *confused.entry((c, near)).or_default() += 1; } }
            }
            println!("{who} joined {joined}: laid {g} right {b} wrong; kept {k} right {w} wrong; {} characters, slant {:.2}", hand.letters().count(), hand.lean());
            if let Some(dir) = std::env::args().nth(3) {
                use std::fmt::Write;
                let hand = own::Hand::parse(&hand.text()).unwrap();
                ihn_core::hand::wear(Some(hand));
                let mut svg = String::from("<svg xmlns='http://www.w3.org/2000/svg' width='1500' height='560' viewBox='0 0 750 280'><rect width='750' height='280' fill='white'/>");
                let mut draw = |xy: &[f64], dx: f64, dy: f64, w: f64| {
                    let mut d = String::new();
                    for (i, p) in xy.chunks_exact(2).enumerate() { let _ = write!(d, "{}{:.1} {:.1}", if i == 0 { "M" } else { "L" }, p[0] + dx, p[1] + dy); }
                    let _ = write!(svg, "<path d='{d}' fill='none' stroke='#113' stroke-width='{w}' stroke-linecap='round' stroke-linejoin='round'/>");
                };
                for (i, l) in lines.iter().take(4).enumerate() { for s in &l.0.strokes { draw(s, -20.0, i as f64 * 30.0 - 72.0 - 10.0, 1.1); } }
                let w = ihn_core::hand::write("Calcula la derivada de la función en el punto x igual a 3 y explica el resultado.\nLa velocidad del objeto cuando llega al suelo es de 35 metros por segundo, porque la energía se conserva.\n¿Quieres que siga con el 12? Queda $x = \\frac{3a + 1}{2}$ y ya está hecho", 9.0, 700.0, 5);
                for s in &w.strokes { draw(&s.xy, 20.0, 150.0, 1.1); }
                svg += "</svg>";
                std::fs::write(format!("{dir}/{who}-{joined}.svg"), svg).unwrap();
                ihn_core::hand::wear(None);
            }
            good += g; bad += b; kept += k; wrong += w; letters += hand.letters().count();
        }
        println!("== joined {joined}: laid right {:.1}%, kept right {:.1}% of {}, {:.1} characters each, {} ms each", 100.0 * good as f64 / (good + bad) as f64, 100.0 * kept as f64 / (kept + wrong) as f64, kept + wrong, letters as f64 / some as f64, t / some as u128);
        let mut c: Vec<_> = confused.into_iter().collect();
        c.sort_by(|a, b| b.1.cmp(&a.1));
        println!("{:?}", c.iter().take(14).collect::<Vec<_>>());
    }
}
