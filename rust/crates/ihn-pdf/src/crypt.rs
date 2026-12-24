//! The standard security handler for files that open without a password (ISO 32000-2 §7.6): RC4 40–128, AES-128 and
//! AES-256. Such files are common (printing or copying restricted) and pdf.js shows them, so their pages must be
//! copied decrypted. A file that needs a password is [`Error::Encrypted`].

use crate::object::{Dict, Obj, Ref};
use crate::Error;

pub fn md5(data: &[u8]) -> [u8; 16] {
    // K[i] = floor(2^32 · |sin(i + 1)|)
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122,
        0xfd987193, 0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6,
        0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60,
        0xbebfbc70, 0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039,
        0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1, 0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
    ];
    const S: [[u32; 4]; 4] = [[7, 12, 17, 22], [5, 9, 14, 20], [4, 11, 16, 23], [6, 10, 15, 21]];
    let mut h = [0x67452301u32, 0xefcdab89, 0x98badcfe, 0x10325476];
    let mut msg = data.to_vec();
    msg.push(0x80);
    msg.resize((data.len() + 9).next_multiple_of(64), 0);
    let end = msg.len() - 8;
    msg[end..].copy_from_slice(&(data.len() as u64 * 8).to_le_bytes());
    for c in msg.chunks_exact(64) {
        let w = |i: usize| u32::from_le_bytes([c[i * 4], c[i * 4 + 1], c[i * 4 + 2], c[i * 4 + 3]]);
        let [mut a, mut b, mut cc, mut d] = h;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => (b & cc | !b & d, i),
                1 => (d & b | !d & cc, (5 * i + 1) % 16),
                2 => (b ^ cc ^ d, (3 * i + 5) % 16),
                _ => (cc ^ (b | !d), 7 * i % 16),
            };
            let x = a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(w(g));
            (a, d, cc, b) = (d, cc, b, b.wrapping_add(x.rotate_left(S[i / 16][i % 4])));
        }
        for (h, v) in h.iter_mut().zip([a, b, cc, d]) {
            *h = h.wrapping_add(v);
        }
    }
    let mut out = [0; 16];
    out.chunks_exact_mut(4).zip(h).for_each(|(o, v)| o.copy_from_slice(&v.to_le_bytes()));
    out
}

/// Cube roots of the first 80 primes, 64 fractional bits; SHA-256 uses the upper halves of the first 64.
const K512: [u64; 80] = [
    0x428a2f98d728ae22, 0x7137449123ef65cd, 0xb5c0fbcfec4d3b2f, 0xe9b5dba58189dbbc, 0x3956c25bf348b538,
    0x59f111f1b605d019, 0x923f82a4af194f9b, 0xab1c5ed5da6d8118, 0xd807aa98a3030242, 0x12835b0145706fbe,
    0x243185be4ee4b28c, 0x550c7dc3d5ffb4e2, 0x72be5d74f27b896f, 0x80deb1fe3b1696b1, 0x9bdc06a725c71235,
    0xc19bf174cf692694, 0xe49b69c19ef14ad2, 0xefbe4786384f25e3, 0x0fc19dc68b8cd5b5, 0x240ca1cc77ac9c65,
    0x2de92c6f592b0275, 0x4a7484aa6ea6e483, 0x5cb0a9dcbd41fbd4, 0x76f988da831153b5, 0x983e5152ee66dfab,
    0xa831c66d2db43210, 0xb00327c898fb213f, 0xbf597fc7beef0ee4, 0xc6e00bf33da88fc2, 0xd5a79147930aa725,
    0x06ca6351e003826f, 0x142929670a0e6e70, 0x27b70a8546d22ffc, 0x2e1b21385c26c926, 0x4d2c6dfc5ac42aed,
    0x53380d139d95b3df, 0x650a73548baf63de, 0x766a0abb3c77b2a8, 0x81c2c92e47edaee6, 0x92722c851482353b,
    0xa2bfe8a14cf10364, 0xa81a664bbc423001, 0xc24b8b70d0f89791, 0xc76c51a30654be30, 0xd192e819d6ef5218,
    0xd69906245565a910, 0xf40e35855771202a, 0x106aa07032bbd1b8, 0x19a4c116b8d2d0c8, 0x1e376c085141ab53,
    0x2748774cdf8eeb99, 0x34b0bcb5e19b48a8, 0x391c0cb3c5c95a63, 0x4ed8aa4ae3418acb, 0x5b9cca4f7763e373,
    0x682e6ff3d6b2b8a3, 0x748f82ee5defb2fc, 0x78a5636f43172f60, 0x84c87814a1f0ab72, 0x8cc702081a6439ec,
    0x90befffa23631e28, 0xa4506cebde82bde9, 0xbef9a3f7b2c67915, 0xc67178f2e372532b, 0xca273eceea26619c,
    0xd186b8c721c0c207, 0xeada7dd6cde0eb1e, 0xf57d4f7fee6ed178, 0x06f067aa72176fba, 0x0a637dc5a2c898a6,
    0x113f9804bef90dae, 0x1b710b35131c471b, 0x28db77f523047d84, 0x32caab7b40c72493, 0x3c9ebe0a15c9bebc,
    0x431d67c49c100d4c, 0x4cc5d4becb3e42b6, 0x597f299cfc657e2a, 0x5fcb6fab3ad6faec, 0x6c44198c4a475817,
];

fn sha256(data: &[u8]) -> Vec<u8> {
    let mut h = [0x6a09e667u32, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut msg = data.to_vec();
    msg.push(0x80);
    msg.resize((data.len() + 9).next_multiple_of(64), 0);
    let end = msg.len() - 8;
    msg[end..].copy_from_slice(&(data.len() as u64 * 8).to_be_bytes());
    for c in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (w, b) in w.iter_mut().zip(c.chunks_exact(4)) {
            *w = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        }
        for i in 16..64 {
            let (a, b) = (w[i - 15], w[i - 2]);
            w[i] = w[i - 16]
                .wrapping_add(a.rotate_right(7) ^ a.rotate_right(18) ^ a >> 3)
                .wrapping_add(w[i - 7])
                .wrapping_add(b.rotate_right(17) ^ b.rotate_right(19) ^ b >> 10);
        }
        let mut s = h;
        for i in 0..64 {
            let t1 = s[7]
                .wrapping_add(s[4].rotate_right(6) ^ s[4].rotate_right(11) ^ s[4].rotate_right(25))
                .wrapping_add(s[4] & s[5] ^ !s[4] & s[6])
                .wrapping_add((K512[i] >> 32) as u32)
                .wrapping_add(w[i]);
            let t2 = (s[0].rotate_right(2) ^ s[0].rotate_right(13) ^ s[0].rotate_right(22)).wrapping_add(s[0] & s[1] ^ s[0] & s[2] ^ s[1] & s[2]);
            s = [t1.wrapping_add(t2), s[0], s[1], s[2], s[3].wrapping_add(t1), s[4], s[5], s[6]];
        }
        h.iter_mut().zip(s).for_each(|(h, v)| *h = h.wrapping_add(v));
    }
    h.iter().flat_map(|v| v.to_be_bytes()).collect()
}

/// SHA-512, or SHA-384 with `short`.
fn sha512(data: &[u8], short: bool) -> Vec<u8> {
    let mut h: [u64; 8] = if short {
        [0xcbbb9d5dc1059ed8, 0x629a292a367cd507, 0x9159015a3070dd17, 0x152fecd8f70e5939, 0x67332667ffc00b31, 0x8eb44a8768581511, 0xdb0c2e0d64f98fa7, 0x47b5481dbefa4fa4]
    } else {
        [0x6a09e667f3bcc908, 0xbb67ae8584caa73b, 0x3c6ef372fe94f82b, 0xa54ff53a5f1d36f1, 0x510e527fade682d1, 0x9b05688c2b3e6c1f, 0x1f83d9abfb41bd6b, 0x5be0cd19137e2179]
    };
    let mut msg = data.to_vec();
    msg.push(0x80);
    msg.resize((data.len() + 17).next_multiple_of(128), 0);
    let end = msg.len() - 8;
    msg[end..].copy_from_slice(&(data.len() as u64 * 8).to_be_bytes());
    for c in msg.chunks_exact(128) {
        let mut w = [0u64; 80];
        for (w, b) in w.iter_mut().zip(c.chunks_exact(8)) {
            *w = b.iter().fold(0, |v, b| v << 8 | *b as u64);
        }
        for i in 16..80 {
            let (a, b) = (w[i - 15], w[i - 2]);
            w[i] = w[i - 16]
                .wrapping_add(a.rotate_right(1) ^ a.rotate_right(8) ^ a >> 7)
                .wrapping_add(w[i - 7])
                .wrapping_add(b.rotate_right(19) ^ b.rotate_right(61) ^ b >> 6);
        }
        let mut s = h;
        for i in 0..80 {
            let t1 = s[7]
                .wrapping_add(s[4].rotate_right(14) ^ s[4].rotate_right(18) ^ s[4].rotate_right(41))
                .wrapping_add(s[4] & s[5] ^ !s[4] & s[6])
                .wrapping_add(K512[i])
                .wrapping_add(w[i]);
            let t2 = (s[0].rotate_right(28) ^ s[0].rotate_right(34) ^ s[0].rotate_right(39)).wrapping_add(s[0] & s[1] ^ s[0] & s[2] ^ s[1] & s[2]);
            s = [t1.wrapping_add(t2), s[0], s[1], s[2], s[3].wrapping_add(t1), s[4], s[5], s[6]];
        }
        h.iter_mut().zip(s).for_each(|(h, v)| *h = h.wrapping_add(v));
    }
    h.iter().take(if short { 6 } else { 8 }).flat_map(|v| v.to_be_bytes()).collect()
}

pub struct Rc4 {
    s: [u8; 256],
    i: u8,
    j: u8,
}

impl Rc4 {
    pub fn new(key: &[u8]) -> Rc4 {
        let mut s = [0u8; 256];
        s.iter_mut().enumerate().for_each(|(i, v)| *v = i as u8);
        let mut j = 0u8;
        for i in 0..256 {
            j = j.wrapping_add(s[i]).wrapping_add(if key.is_empty() { 0 } else { key[i % key.len()] });
            s.swap(i, j as usize);
        }
        Rc4 { s, i: 0, j: 0 }
    }
    pub fn apply(&mut self, data: &mut [u8]) {
        for b in data {
            self.i = self.i.wrapping_add(1);
            self.j = self.j.wrapping_add(self.s[self.i as usize]);
            self.s.swap(self.i as usize, self.j as usize);
            *b ^= self.s[self.s[self.i as usize].wrapping_add(self.s[self.j as usize]) as usize];
        }
    }
}

fn double(a: u8) -> u8 { a << 1 ^ if a & 0x80 != 0 { 0x1b } else { 0 } }

pub struct Aes {
    sbox: [u8; 256],
    inv: [u8; 256],
    /// Multiples 9, 11, 13 and 14 of every byte (InvMixColumns).
    mul: [[u8; 4]; 256],
    keys: Vec<[u8; 16]>,
}

impl Aes {
    /// `key` of 16 or 32 bytes.
    fn new(key: &[u8]) -> Aes {
        let (mut sbox, mut inv) = ([0u8; 256], [0u8; 256]);
        // p runs through the powers of 3, q through their inverses.
        let (mut p, mut q) = (1u8, 1u8);
        loop {
            p ^= double(p);
            q ^= q << 1;
            q ^= q << 2;
            q ^= q << 4;
            if q & 0x80 != 0 {
                q ^= 0x09;
            }
            sbox[p as usize] = 0x63 ^ q ^ q.rotate_left(1) ^ q.rotate_left(2) ^ q.rotate_left(3) ^ q.rotate_left(4);
            if p == 1 {
                break;
            }
        }
        sbox[0] = 0x63;
        for i in 0..256 {
            inv[sbox[i] as usize] = i as u8;
        }
        let mut mul = [[0u8; 4]; 256];
        for (x, m) in mul.iter_mut().enumerate() {
            let x = x as u8;
            let (x2, x4, x8) = (double(x), double(double(x)), double(double(double(x))));
            *m = [x8 ^ x, x8 ^ x2 ^ x, x8 ^ x4 ^ x, x8 ^ x4 ^ x2];
        }
        let n = key.len() / 4;
        let mut w: Vec<[u8; 4]> = key.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect();
        let mut rcon = 1u8;
        for i in n..4 * (n + 7) {
            let mut t = w[i - 1];
            if i % n == 0 {
                t = [sbox[t[1] as usize] ^ rcon, sbox[t[2] as usize], sbox[t[3] as usize], sbox[t[0] as usize]];
                rcon = double(rcon);
            } else if n > 6 && i % n == 4 {
                t = t.map(|b| sbox[b as usize]);
            }
            let prev = w[i - n];
            w.push([prev[0] ^ t[0], prev[1] ^ t[1], prev[2] ^ t[2], prev[3] ^ t[3]]);
        }
        let keys = w
            .chunks_exact(4)
            .map(|c| {
                let mut k = [0; 16];
                k.iter_mut().enumerate().for_each(|(i, b)| *b = c[i / 4][i % 4]);
                k
            })
            .collect();
        Aes { sbox, inv, mul, keys }
    }

    fn xor(s: &mut [u8; 16], k: &[u8; 16]) { s.iter_mut().zip(k).for_each(|(a, b)| *a ^= b) }

    fn decrypt(&self, s: &mut [u8; 16]) {
        let last = self.keys.len() - 1;
        Aes::xor(s, &self.keys[last]);
        for r in (0..last).rev() {
            let t = *s;
            for (i, b) in s.iter_mut().enumerate() {
                // InvShiftRows: row `i % 4` moves right by its number.
                *b = self.inv[t[(i + 16 - 4 * (i % 4)) % 16] as usize];
            }
            Aes::xor(s, &self.keys[r]);
            if r > 0 {
                for c in s.chunks_exact_mut(4) {
                    let m = [self.mul[c[0] as usize], self.mul[c[1] as usize], self.mul[c[2] as usize], self.mul[c[3] as usize]];
                    for (i, b) in c.iter_mut().enumerate() {
                        *b = m[i][3] ^ m[(i + 1) % 4][1] ^ m[(i + 2) % 4][2] ^ m[(i + 3) % 4][0];
                    }
                }
            }
        }
    }

    fn encrypt(&self, s: &mut [u8; 16]) {
        let last = self.keys.len() - 1;
        Aes::xor(s, &self.keys[0]);
        for r in 1..=last {
            let t = *s;
            for (i, b) in s.iter_mut().enumerate() {
                *b = self.sbox[t[(i + 4 * (i % 4)) % 16] as usize];
            }
            if r < last {
                for c in s.chunks_exact_mut(4) {
                    let (o, all) = ([c[0], c[1], c[2], c[3]], c[0] ^ c[1] ^ c[2] ^ c[3]);
                    for (i, b) in c.iter_mut().enumerate() {
                        *b ^= all ^ double(o[i] ^ o[(i + 1) % 4]);
                    }
                }
            }
            Aes::xor(s, &self.keys[r]);
        }
    }

    fn cbc_decrypt(&self, iv: &mut [u8; 16], data: &mut [u8]) {
        for c in data.chunks_exact_mut(16) {
            let mut s = [0; 16];
            s.copy_from_slice(c);
            let next = s;
            self.decrypt(&mut s);
            Aes::xor(&mut s, iv);
            c.copy_from_slice(&s);
            *iv = next;
        }
    }

    fn cbc_encrypt(&self, mut iv: [u8; 16], data: &mut [u8]) {
        for c in data.chunks_exact_mut(16) {
            c.iter().zip(&mut iv).for_each(|(c, s)| *s ^= c);
            self.encrypt(&mut iv);
            c.copy_from_slice(&iv);
        }
    }
}

/// ISO 32000-2 algorithm 2.B (revision 6) with an empty password; `salt` is what follows the password.
fn hash_r6(salt: &[u8]) -> Vec<u8> {
    let mut k = sha256(salt);
    for round in 0.. {
        let mut e = k.repeat(64);
        let mut iv = [0; 16];
        iv.copy_from_slice(&k[16..32]);
        Aes::new(&k[..16]).cbc_encrypt(iv, &mut e);
        k = match e[..16].iter().map(|b| *b as u32).sum::<u32>() % 3 {
            0 => sha256(&e),
            m => sha512(&e, m == 1),
        };
        if round >= 63 && e[e.len() - 1] as u32 <= round - 31 {
            break;
        }
    }
    k.truncate(32);
    k
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Method {
    None,
    Rc4,
    Aes128,
    Aes256,
}

pub struct Crypt {
    key: Vec<u8>,
    strings: Method,
    streams: Method,
    metadata: bool,
    /// The `/Encrypt` dictionary's own object: its strings are not encrypted.
    pub own: u32,
}

const PAD: [u8; 32] = [
    0x28, 0xbf, 0x4e, 0x5e, 0x4e, 0x75, 0x8a, 0x41, 0x64, 0x00, 0x4e, 0x56, 0xff, 0xfa, 0x01, 0x08, 0x2e, 0x2e, 0x00, 0xb6, 0xd0, 0x68, 0x3e, 0x80, 0x2f, 0x0c, 0xa9, 0xfe, 0x64, 0x53, 0x69, 0x7a,
];

impl Crypt {
    /// `e`: the `/Encrypt` dictionary with its values resolved; `id`: the first file identifier.
    pub fn new(e: &Dict, id: &[u8], own: u32) -> Result<Crypt, Error> {
        let bad = Error::Encrypted;
        let int = |k: &str| e.get(k).as_int();
        let bytes = |k: &str, n: usize| e.get(k).as_str().filter(|s| s.len() >= n).map(|s| &s[..n]).ok_or(bad);
        let (v, r) = (int("V").unwrap_or(0), int("R").unwrap_or(0));
        if !e.get("Filter").is_name("Standard") || !(1..=5).contains(&v) || v == 3 || !(2..=6).contains(&r) {
            return Err(bad);
        }
        let metadata = *e.get("EncryptMetadata") != Obj::Bool(false);
        let method = |which: &str| {
            let name = e.get(which).as_name().unwrap_or(b"Identity");
            let filter = e.get("CF").as_dict().and_then(|cf| cf.0.iter().find(|f| f.0 == name)).and_then(|f| f.1.as_dict());
            match filter.and_then(|f| f.get("CFM").as_name()) {
                Some(b"V2") => Method::Rc4,
                Some(b"AESV2") => Method::Aes128,
                Some(b"AESV3") => Method::Aes256,
                _ => Method::None,
            }
        };
        let (strings, streams) = if v < 4 { (Method::Rc4, Method::Rc4) } else { (method("StrF"), method("StmF")) };
        if v == 5 {
            let (u, ue) = (bytes("U", 48)?, bytes("UE", 32)?);
            let hash = |salt: &[u8]| if r == 6 { hash_r6(salt) } else { sha256(salt) };
            if hash(&u[32..40]) != u[..32] {
                return Err(bad);
            }
            let mut key = ue.to_vec();
            Aes::new(&hash(&u[40..48])).cbc_decrypt(&mut [0; 16], &mut key);
            return Ok(Crypt { key, strings, streams, metadata, own });
        }
        // 40 bits, `/Length` bits, or 128 with crypt filters.
        let n = match v {
            1 => 5,
            4 => 16,
            _ => (int("Length").unwrap_or(40) / 8).clamp(5, 16) as usize,
        };
        let (o, u) = (bytes("O", 32)?, bytes("U", if r == 2 { 32 } else { 16 })?);
        let mut m = [&PAD[..], o, &(int("P").unwrap_or(0) as u32).to_le_bytes(), id].concat();
        if r >= 4 && !metadata {
            m.extend_from_slice(&[0xff; 4]);
        }
        let mut key = md5(&m);
        if r >= 3 {
            for _ in 0..50 {
                key = md5(&key[..n]);
            }
        }
        let key = key[..n].to_vec();
        let mut check = if r == 2 { PAD.to_vec() } else { md5(&[&PAD[..], id].concat()).to_vec() };
        for i in 0..if r == 2 { 1 } else { 20 } {
            Rc4::new(&key.iter().map(|k| k ^ i).collect::<Vec<_>>()).apply(&mut check);
        }
        if check != u {
            return Err(bad);
        }
        Ok(Crypt { key, strings, streams, metadata, own })
    }

    fn object_key(&self, r: Ref, m: Method) -> Vec<u8> {
        if m == Method::Aes256 {
            return self.key.clone();
        }
        let mut k = self.key.clone();
        k.extend_from_slice(&r.num.to_le_bytes()[..3]);
        k.extend_from_slice(&r.gen.to_le_bytes());
        if m == Method::Aes128 {
            k.extend_from_slice(b"sAlT");
        }
        md5(&k)[..(self.key.len() + 5).min(16)].to_vec()
    }

    /// Decrypts every string of `o`, the object `r`.
    pub fn strings(&self, r: Ref, o: &mut Obj) {
        if self.strings != Method::None && r.num != self.own {
            self.walk(&self.object_key(r, self.strings), o);
        }
    }

    fn walk(&self, key: &[u8], o: &mut Obj) {
        match o {
            Obj::Str(s) => {
                if self.strings == Method::Rc4 {
                    Rc4::new(key).apply(s);
                } else {
                    let mut c = Cipher::aes(key);
                    let mut out = Vec::new();
                    c.update(s, &mut out);
                    c.finish(&mut out);
                    *s = out;
                }
            }
            Obj::Array(a) => a.iter_mut().for_each(|v| self.walk(key, v)),
            Obj::Dict(d) => d.0.iter_mut().for_each(|e| self.walk(key, &mut e.1)),
            _ => {}
        }
    }

    /// The cipher of the stream `r`; `None` when it is stored in the clear.
    pub fn stream(&self, r: Ref, dict: &Dict) -> Option<Cipher> {
        let first = |k: &str| match dict.get(k) {
            Obj::Array(a) => a.first().cloned().unwrap_or_default(),
            o => o.clone(),
        };
        // An own `/Crypt` filter without a name (or Identity) means not encrypted.
        let identity = first("Filter").is_name("Crypt") && first("DecodeParms").as_dict().is_none_or(|p| matches!(p.get("Name").as_name(), None | Some(b"Identity")));
        if self.streams == Method::None || identity || dict.get("Type").is_name("XRef") || !self.metadata && dict.get("Type").is_name("Metadata") {
            return None;
        }
        let key = self.object_key(r, self.streams);
        Some(if self.streams == Method::Rc4 { Cipher::Rc4(Box::new(Rc4::new(&key))) } else { Cipher::aes(&key) })
    }
}

/// A stream decryptor fed piece by piece.
pub enum Cipher {
    Rc4(Box<Rc4>),
    Aes { aes: Box<Aes>, iv: Option<[u8; 16]>, held: Vec<u8> },
}

impl Cipher {
    fn aes(key: &[u8]) -> Cipher { Cipher::Aes { aes: Box::new(Aes::new(key)), iv: None, held: Vec::new() } }

    /// Decrypts `data`, appending to `out` everything that cannot be padding.
    pub fn update(&mut self, data: &[u8], out: &mut Vec<u8>) {
        let from = out.len();
        match self {
            Cipher::Rc4(c) => {
                out.extend_from_slice(data);
                c.apply(&mut out[from..]);
            }
            Cipher::Aes { aes, iv, held } => {
                held.extend_from_slice(data);
                if iv.is_none() {
                    if held.len() < 16 {
                        return;
                    }
                    let mut v = [0; 16];
                    v.copy_from_slice(&held[..16]);
                    held.drain(..16);
                    *iv = Some(v);
                }
                // The last block stays until the end: it carries the padding.
                let n = held.len().saturating_sub(1) / 16 * 16;
                out.extend_from_slice(&held[..n]);
                held.drain(..n);
                if let Some(iv) = iv {
                    aes.cbc_decrypt(iv, &mut out[from..]);
                }
            }
        }
    }

    pub fn finish(self, out: &mut Vec<u8>) {
        if let Cipher::Aes { aes, iv: Some(mut iv), mut held } = self {
            if held.len() == 16 {
                aes.cbc_decrypt(&mut iv, &mut held);
                let pad = held[15] as usize;
                let valid = (1..=16).contains(&pad) && held[16 - pad..].iter().all(|b| *b as usize == pad);
                out.extend_from_slice(&held[..if valid { 16 - pad } else { 16 }]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(d: &[u8]) -> String { d.iter().map(|b| format!("{b:02x}")).collect() }

    #[test]
    fn known_answers() {
        assert_eq!(hex(&md5(b"")), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex(&md5(b"abc")), "900150983cd24fb0d6963f7d28e17f72");
        // python3: hashlib.md5(b"a" * n)
        assert_eq!(hex(&md5(&[b'a'; 55])), "ef1772b6dff9a122358552954ad0df65");
        assert_eq!(hex(&md5(&[b'a'; 56])), "3b0c8ac703f828b04c6c197006d17218");
        assert_eq!(hex(&md5(&[b'a'; 64])), "014842d480b571495a4a0363793f7367");
        assert_eq!(hex(&sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(hex(&sha512(b"abc", true)), "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7");
        assert_eq!(&hex(&sha512(b"abc", false))[..32], "ddaf35a193617abacc417349ae204131");
        let mut d = *b"Plaintext";
        Rc4::new(b"Key").apply(&mut d);
        assert_eq!(hex(&d), "bbf316e8d940af0ad3");
        // FIPS 197, appendix C.1 and C.3.
        for (n, want) in [(16u8, "69c4e0d86a7b0430d8cdb78070b4c55a"), (32, "8ea2b7ca516745bfeafc49904b496089")] {
            let aes = Aes::new(&(0..n).collect::<Vec<_>>());
            let plain: [u8; 16] = std::array::from_fn(|i| (i * 17) as u8);
            let mut s = plain;
            aes.encrypt(&mut s);
            assert_eq!(hex(&s), want);
            aes.decrypt(&mut s);
            assert_eq!(s, plain);
        }
    }

    #[test]
    fn a_cipher_gives_the_same_bytes_in_any_split() {
        let key = [7u8; 16];
        for n in [0usize, 1, 15, 16, 17, 100] {
            let plain: Vec<u8> = (0..n as u8).collect();
            let pad = 16 - n % 16;
            let mut enc = plain.clone();
            enc.resize(n + pad, pad as u8);
            Aes::new(&key).cbc_encrypt([3; 16], &mut enc);
            let enc = [vec![3; 16], enc].concat();
            for step in [1, 7, 16, 1000] {
                let (mut c, mut out) = (Cipher::aes(&key), Vec::new());
                enc.chunks(step).for_each(|p| c.update(p, &mut out));
                c.finish(&mut out);
                assert_eq!(out, plain, "{n} by {step}");
            }
        }
    }
}
