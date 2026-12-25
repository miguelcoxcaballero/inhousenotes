//! What the microphone hears, cut into what they say: silence never leaves the device, and what they said goes to
//! the model as a small recording (16 kHz, one channel). Nobody has to say which language it is.

/// Samples of one step, 32 ms.
const STEP: usize = 512;
/// Steps kept from before the first word, of silence that end it, of it that stay at the end, and of voice that it has at least.
const BEFORE: usize = 14;
const PAUSE: usize = 27;
const AFTER: usize = 8;
const LEAST: usize = 5;
/// The longest recording: half a minute.
const MOST: usize = 940;
/// The quietest step of the last four seconds is the noise of the room: speech always has pauses.
const ROOM: usize = 125;
/// Loudness (mean square) that is silence in any room, and the most that the room counts for before it is known.
const SILENT: f64 = 3.0e-5;
const UNKNOWN: f64 = 6.0e-6;

#[derive(Debug, PartialEq)]
pub enum Heard {
    /// They begin to speak.
    Begins,
    /// They have finished: the recording, or nothing if it was only a noise.
    Ends(Option<Vec<i16>>),
}

#[derive(Default)]
pub struct Ear {
    /// Samples of the step that is not complete, and those kept.
    rest: Vec<i16>,
    kept: Vec<i16>,
    room: Vec<f64>,
    at: usize,
    run: usize,
    voiced: usize,
    quiet: usize,
    talking: bool,
    /// How loud the last step was, from 0 to 1.
    pub level: Option<f64>,
}

impl Ear {
    pub fn feed(&mut self, samples: impl Iterator<Item = i16>) -> Vec<Heard> {
        let mut out = Vec::new();
        for s in samples {
            self.rest.push(s);
            if self.rest.len() == STEP {
                self.step(&mut out);
            }
        }
        out
    }

    fn step(&mut self, out: &mut Vec<Heard>) {
        let power = self.rest.iter().map(|s| (*s as f64 / 32768.0) * (*s as f64 / 32768.0)).sum::<f64>() / STEP as f64;
        self.level = Some(((power.sqrt().sqrt() - 0.1) / 0.36).clamp(0.0, 1.0));
        self.kept.append(&mut self.rest);
        if self.room.len() < ROOM { self.room.push(power) } else { self.room[self.at % ROOM] = power }
        self.at += 1;
        let least = self.room.iter().copied().fold(f64::MAX, f64::min);
        let room = if self.room.len() < ROOM { least.min(UNKNOWN) } else { least };
        let loud = power > SILENT.max(room * 8.0);
        if !self.talking {
            self.run = if loud { self.run + 1 } else { self.run.saturating_sub(1) };
            if self.run >= 3 {
                (self.talking, self.voiced, self.quiet) = (true, self.run, 0);
                out.push(Heard::Begins);
            } else if self.kept.len() > BEFORE * STEP {
                self.kept.drain(..STEP);
            }
            return;
        }
        if loud {
            self.voiced += 1;
            self.quiet = 0;
        } else {
            self.quiet += 1;
        }
        if self.quiet >= PAUSE || self.kept.len() >= MOST * STEP {
            out.push(Heard::Ends(self.end()));
        }
    }

    /// The microphone closes: what they have said so far.
    pub fn end(&mut self) -> Option<Vec<i16>> {
        let mut kept = std::mem::take(&mut self.kept);
        kept.truncate(kept.len() - self.quiet.saturating_sub(AFTER).min(kept.len() / STEP) * STEP);
        let some = std::mem::take(&mut self.talking) && self.voiced >= LEAST;
        (self.run, self.voiced, self.quiet) = (0, 0, 0);
        some.then_some(kept)
    }
}

/// A WAV file in base64.
pub fn wav(samples: &[i16]) -> String {
    let n = samples.len() as u32 * 2;
    let mut b = Vec::with_capacity(44 + n as usize);
    b.extend(b"RIFF");
    b.extend((36 + n).to_le_bytes());
    b.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    b.extend(16_000u32.to_le_bytes());
    b.extend(32_000u32.to_le_bytes());
    b.extend(b"\x02\0\x10\0data");
    b.extend(n.to_le_bytes());
    samples.iter().for_each(|s| b.extend(s.to_le_bytes()));
    const SET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(b.len() / 3 * 4 + 4);
    for c in b.chunks(3) {
        let v = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { SET[(v >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `ms` of a tone of this loudness over the noise of a room.
    fn sound(ms: usize, loud: i32, noise: i32) -> Vec<i16> {
        (0..ms * 16).map(|i| ((if i / 40 % 2 == 0 { loud } else { -loud }) + (i as i32 * 7919 % 13 - 6) * noise / 6) as i16).collect()
    }
    fn all(ear: &mut Ear, parts: &[Vec<i16>]) -> Vec<Heard> { parts.iter().flat_map(|p| ear.feed(p.iter().copied())).collect() }

    #[test]
    fn it_keeps_what_they_say_and_not_the_silence() {
        let mut ear = Ear::default();
        assert_eq!(all(&mut ear, &[sound(3000, 0, 30)]), []);
        let got = all(&mut ear, &[sound(700, 3000, 30), sound(500, 0, 30), sound(600, 3000, 30), sound(1200, 0, 30)]);
        let [Heard::Begins, Heard::Ends(Some(clip))] = &got[..] else { panic!("{}", got.len()) };
        let ms = clip.len() / 16;
        assert!((2100..2600).contains(&ms), "{ms}"); // both halves, a little before and after
        // A knock is nothing. A short word is something, also when the microphone is turned off at once.
        assert_eq!(all(&mut ear, &[sound(110, 9000, 30), sound(1500, 0, 30)]), [Heard::Begins, Heard::Ends(None)]);
        assert_eq!(all(&mut ear, &[sound(260, 3000, 30)]).len(), 1);
        assert!(ear.end().is_some());
        assert_eq!(ear.end(), None);
    }

    #[test]
    fn a_fan_is_not_speech_for_long_and_does_not_hide_it() {
        let mut ear = Ear::default();
        all(&mut ear, &[sound(6000, 0, 900)]);
        assert_eq!(all(&mut ear, &[sound(5000, 0, 900)]), []);
        assert_eq!(all(&mut ear, &[sound(800, 6000, 900), sound(1200, 0, 900)]).len(), 2);
    }

    #[test]
    fn a_recording_is_a_wav_file() {
        let t = wav(&[0, 1, -1]);
        assert!(t.starts_with("UklGRioAAABXQVZFZm10IBAAAAABAAEAgD4AAAB9AAACABAAZGF0YQYAAAA"), "{t}");
        assert_eq!(t.len(), 68);
        assert!(t.ends_with("//8=") || t.ends_with("AAABAP//"), "{t}");
    }
}
