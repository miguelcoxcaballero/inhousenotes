//! The JSON of `animate` ops (keyframes and options). Anything malformed reads as null.
#[derive(Clone, Debug, PartialEq)]
pub enum Json { Null, Bool(bool), Num(f64), Str(String), List(Vec<Json>), Map(Vec<(String, Json)>) }
impl Json {
    pub fn parse(s: &str) -> Json { let mut p = P { b: s.as_bytes(), i: 0 }; p.value().unwrap_or(Json::Null) }
    pub fn get(&self, k: &str) -> &Json { if let Json::Map(m) = self { m.iter().find(|e| e.0 == k).map_or(&Json::Null, |e| &e.1) } else { &Json::Null } }
    pub fn num(&self) -> Option<f64> { if let Json::Num(n) = self { Some(*n) } else { None } }
    pub fn str(&self) -> Option<&str> { if let Json::Str(s) = self { Some(s) } else { None } }
}
struct P<'a> { b: &'a [u8], i: usize }
impl P<'_> {
    fn ws(&mut self) { while self.b.get(self.i).is_some_and(|c| c.is_ascii_whitespace()) { self.i += 1 } }
    fn eat(&mut self, c: u8) -> bool { self.ws(); let ok = self.b.get(self.i) == Some(&c); if ok { self.i += 1 } ok }
    fn value(&mut self) -> Option<Json> {
        self.ws();
        Some(match *self.b.get(self.i)? {
            b'{' => {
                self.i += 1;
                let mut m = vec![];
                if !self.eat(b'}') { loop { self.ws(); let k = self.string()?; if !self.eat(b':') { return None } m.push((k, self.value()?)); if self.eat(b'}') { break } if !self.eat(b',') { return None } } }
                Json::Map(m)
            }
            b'[' => {
                self.i += 1;
                let mut v = vec![];
                if !self.eat(b']') { loop { v.push(self.value()?); if self.eat(b']') { break } if !self.eat(b',') { return None } } }
                Json::List(v)
            }
            b'"' => Json::Str(self.string()?),
            b't' => { self.i += 4; Json::Bool(true) } b'f' => { self.i += 5; Json::Bool(false) } b'n' => { self.i += 4; Json::Null }
            _ => { let s = self.i; while self.b.get(self.i).is_some_and(|c| c.is_ascii_digit() || b"+-.eE".contains(c)) { self.i += 1 } Json::Num(std::str::from_utf8(&self.b[s..self.i]).ok()?.parse().ok()?) }
        })
    }
    fn string(&mut self) -> Option<String> {
        if self.b.get(self.i) != Some(&b'"') { return None }
        self.i += 1;
        let mut out = vec![];
        loop {
            match *self.b.get(self.i)? {
                b'"' => { self.i += 1; return String::from_utf8(out).ok() }
                b'\\' => {
                    let c = *self.b.get(self.i + 1)?;
                    self.i += 2;
                    match c {
                        b'n' => out.push(b'\n'), b't' => out.push(b'\t'), b'r' => out.push(b'\r'), b'b' => out.push(8), b'f' => out.push(12),
                        b'u' => { let v = u32::from_str_radix(std::str::from_utf8(self.b.get(self.i..self.i + 4)?).ok()?, 16).ok()?; self.i += 4; let mut t = [0; 4]; out.extend_from_slice(char::from_u32(v).unwrap_or('\u{fffd}').encode_utf8(&mut t).as_bytes()) }
                        c => out.push(c),
                    }
                }
                c => { out.push(c); self.i += 1 }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keyframes() {
        let j = Json::parse(r#"[{"offset":0.5,"transform":"rotateY(\"1\")","n":[1e2,-3.5]},{"opacity":0,"x":null,"y":true}]"#);
        let Json::List(l) = &j else { panic!() };
        assert_eq!(l[0].get("offset").num(), Some(0.5));
        assert_eq!(l[0].get("transform").str(), Some("rotateY(\"1\")"));
        assert_eq!(l[0].get("n"), &Json::List(vec![Json::Num(100.0), Json::Num(-3.5)]));
        assert_eq!(l[1].get("y"), &Json::Bool(true));
        assert_eq!(Json::parse("[{"), Json::Null);
    }
}
