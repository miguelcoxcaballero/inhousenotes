//! Measures `hand::style` with real letters (UJIpenchars2): how much of a writer stays in what is written with their letter.
use ihn_core::hand::own::{self, Hand, Line, Look};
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

/// Height of an x as `compose` draws it.
fn hand_size(own: &BTreeMap<char, Vec<Strokes>>) -> f64 {
    let mut v: Vec<f64> = "aceosnmu".chars().filter_map(|c| own.get(&c)).flatten().map(|s| { let y = || s.iter().flat_map(|q| q.chunks_exact(2).map(|p| p[1])); (y().fold(f64::MIN, f64::max) - y().fold(f64::MAX, f64::min)) * 0.02 }).collect();
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// Is the writer known by what is written with their letter, and can it be read? `raw`: with their letters as they are.
fn main() {
    let all = load(&std::env::args().nth(1).unwrap());
    let some: usize = std::env::args().nth(2).and_then(|n| n.parse().ok()).unwrap_or(24);
    let people: Vec<_> = all.iter().step_by((all.len() / some).max(1)).take(some).collect();
    let dir = std::env::args().nth(3).unwrap();
    let hands: Vec<Hand> = std::thread::scope(|s| {
        let jobs: Vec<_> = people.iter().map(|(who, own)| { let dir = &dir; s.spawn(move || {
            let file = format!("{dir}/{who}.txt");
            if let Some(h) = std::fs::read_to_string(&file).ok().and_then(|t| Hand::parse(&t)) { return h; }
            let input: Vec<(Line, String)> = TEXTS.iter().enumerate().map(|(i, t)| (compose(own, t, dir.ends_with('j'), i).0, t.to_string())).collect();
            let h = own::learn(&input);
            std::fs::write(file, h.text()).unwrap();
            h
        }) }).collect();
        jobs.into_iter().map(|j| j.join().unwrap()).collect()
    });
    // With a file name: some people's own writing, and under it the same text with their letter.
    if let Some(file) = std::env::args().nth(4) {
        use std::fmt::Write;
        let from: usize = std::env::args().nth(5).and_then(|n| n.parse().ok()).unwrap_or(0);
        let mut svg = String::from("<svg xmlns='http://www.w3.org/2000/svg' width='1500' height='2960' viewBox='0 0 750 1480'><rect width='750' height='1480' fill='white'/>");
        for (i, ((_, own), hand)) in people.iter().zip(&hands).skip(from).take(5).enumerate() {
            let mut draw = |xy: &[f64], dx: f64, dy: f64, color: &str| {
                let mut d = String::new();
                for (i, p) in xy.chunks_exact(2).enumerate() { let _ = write!(d, "{}{:.1} {:.1}", if i == 0 { "M" } else { "L" }, p[0] + dx, p[1] + dy); }
                let _ = write!(svg, "<path d='{d}' fill='none' stroke='{color}' stroke-width='1.1' stroke-linecap='round' stroke-linejoin='round'/>");
            };
            let y = i as f64 * 290.0;
            let texts = ["Calcula la derivada de la función en el punto", "mayor que la potencial, según el gráfico.", "Queda 6890 N, hay zumo de kiwi y whisky"];
            for (j, t) in texts.iter().enumerate() { for s in &compose(own, t, dir.ends_with('j'), i).0.strokes { draw(s, -20.0, y + j as f64 * 36.0 - 78.0, "#113"); } }
            ihn_core::hand::wear(Some(Hand::parse(&hand.text()).unwrap()));
            let w = ihn_core::hand::write_on(&(texts.join("\n") + "\nLa energía del bloque es $E = \\frac{mv^2}{2}$ porque fue muy rápido"), hand_size(own), 740.0, 5, 36.0);
            for s in &w.strokes { draw(&s.xy, 14.0, y + 128.0, "#25c"); }
            ihn_core::hand::wear(None);
        }
        std::fs::write(file, svg + "</svg>").unwrap();
        return;
    }
    let start = std::time::Instant::now();
    hands.iter().for_each(|h| { h.styled(); });
    println!("{:.1} ms to style a hand", start.elapsed().as_secs_f64() * 1000.0 / hands.len() as f64);
    let set = "abcdefghijlmnopqrstuvxyz0123456789";
    let inks = |h: &Hand| -> BTreeMap<char, Vec<Look>> { set.chars().map(|c| (c, h.looks(c))).collect() };
    let raw: Vec<_> = hands.iter().map(inks).collect();
    for (name, made) in [("raw", hands.iter().map(inks).collect::<Vec<_>>()), ("styled", hands.iter().map(|h| inks(&h.styled())).collect())] {
        let (mut first, mut rank, mut own_d, mut other_d, mut read, mut letters) = (0, 0, 0.0, 0.0, 0, 0);
        let mut bad: BTreeMap<char, u32> = BTreeMap::new();
        for (i, m) in made.iter().enumerate() {
            // Only letters that they have, for a fair comparison.
            let d = |o: &BTreeMap<char, Vec<Look>>| { let v: Vec<f64> = set.chars().filter(|c| !raw[i][c].is_empty() && !m[c].is_empty() && !o[c].is_empty()).map(|c| m[&c].iter().map(|a| o[&c].iter().map(|b| a.unlike(b)).fold(f64::MAX, f64::min)).sum::<f64>() / m[&c].len() as f64).collect(); v.iter().sum::<f64>() / v.len() as f64 };
            let ds: Vec<f64> = raw.iter().map(d).collect();
            let place = ds.iter().filter(|x| **x < ds[i]).count();
            first += (place == 0) as u32;
            rank += place;
            own_d += ds[i];
            other_d += (ds.iter().sum::<f64>() - ds[i]) / (ds.len() - 1) as f64;
            // Read with the letters of the others: the three nearest of each character.
            for c in set.chars().filter(|c| !raw[i][c].is_empty()) {
                for a in &m[&c] {
                    let near = |o: char| { let mut v: Vec<f64> = raw.iter().enumerate().filter(|(j, _)| *j != i).flat_map(|(_, r)| r[&o].iter().map(|b| a.unlike(b))).collect(); v.sort_by(f64::total_cmp); v.iter().take(3).sum::<f64>() / 3.0 };
                    let best = set.chars().map(|o| (o, near(o))).min_by(|p, q| p.1.total_cmp(&q.1)).unwrap().0;
                    let same = best == c || ["0o", "1l", "2z", "5s", "9gq", "uv"].iter().any(|g| g.contains(best) && g.contains(c));
                    read += same as u32;
                    letters += 1;
                    if !same { *bad.entry(c).or_default() += 1; }
                }
            }
        }
        let n = made.len() as f64;
        println!("{name}: writer known {first}/{} mean place {:.2}; distance to own {:.3}, to others {:.3}; read {:.1}% of {letters} {bad:?}", made.len(), 1.0 + rank as f64 / n, own_d / n, other_d / n, 100.0 * read as f64 / letters as f64);
    }
}

