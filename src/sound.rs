//! Compares the soundtracks of two files, to tell whether they are the same episode and how
//! far apart they start.
//!
//! Short pieces of A are looked up in B. A piece is described by one 32-bit number per 12 ms,
//! whose bits say how the loudness of neighbouring notes changes over time (the method of
//! Haitsma and Kalker, 2002). That stays nearly the same when the sound was compressed
//! differently, made louder or mixed down, while two different recordings differ in about
//! half of the bits.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rustfft::{FftPlanner, num_complex::Complex};

use crate::mpv::{self, Lib, Track};

pub const RATE: f64 = 8000.0;
const WINDOW: usize = 2048;
const HOP: usize = 96;
const BANDS: usize = 33;
/// Below this share of different bits, two pieces are the same recording.
const SAME: f64 = 0.33;
const PIECE: f64 = 15.0;
/// How far from the expected place a piece is looked for.
const REACH: f64 = 90.0;

/// Why the sound can't tell when the copies are dubbed.
pub const OTHER_LANGUAGE: &str = "the soundtracks are in different languages";

/// The time in B for a time in A is `a * rate + offset`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Link {
    pub offset: f64,
    pub rate: f64,
}

impl Default for Link {
    fn default() -> Self {
        Self { offset: 0.0, rate: 1.0 }
    }
}

impl Link {
    pub fn to_b(self, a: f64) -> f64 {
        a * self.rate + self.offset
    }
    pub fn to_a(self, b: f64) -> f64 {
        (b - self.offset) / self.rate
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// Pieces from different places are in both, in the same order.
    Same(Link),
    Different,
    /// The sound doesn't match, but the files don't say whether the language is the same.
    ProbablyDifferent,
    /// With the reason.
    Unsure(&'static str),
}

/// One file's side of the comparison.
#[derive(Clone)]
pub struct Source {
    pub path: PathBuf,
    pub duration: f64,
    pub tracks: Vec<Track>,
}

/// Two- and three-letter codes for the same language, for the most usual ones.
pub fn language(code: &str) -> &str {
    let code = code.split(['-', '_']).next().unwrap_or_default();
    match code {
        "eng" => "en",
        "fre" | "fra" => "fr",
        "spa" => "es",
        "ger" | "deu" => "de",
        "ita" => "it",
        "por" => "pt",
        "jpn" => "ja",
        "kor" => "ko",
        "chi" | "zho" => "zh",
        "rus" => "ru",
        "ara" => "ar",
        "dut" | "nld" => "nl",
        "und" | "mis" | "zxx" => "",
        other => other,
    }
}

pub fn language_name(code: &str) -> String {
    match language(code) {
        "en" => "English",
        "fr" => "French",
        "es" => "Spanish",
        "de" => "German",
        "it" => "Italian",
        "pt" => "Portuguese",
        "ja" => "Japanese",
        "ko" => "Korean",
        "zh" => "Chinese",
        "ru" => "Russian",
        "ar" => "Arabic",
        "nl" => "Dutch",
        other => other,
    }
    .to_owned()
}

/// The two tracks to compare, and whether they are known to be in the same language.
fn pair<'a>(a: &'a [Track], b: &'a [Track]) -> Result<(&'a Track, &'a Track, bool), Verdict> {
    let sound = |t: &'a [Track]| t.iter().filter(|t| t.kind == "audio").collect::<Vec<_>>();
    let (a, b) = (sound(a), sound(b));
    let (Some(first_a), Some(first_b)) = (a.first(), b.first()) else {
        return Err(Verdict::Unsure("one of the files has no sound"));
    };
    for x in &a {
        if let Some(y) = b.iter().find(|y| !language(&x.lang).is_empty() && language(&x.lang) == language(&y.lang)) {
            return Ok((x, y, true));
        }
    }
    let unknown = |t: &[&Track]| t.iter().any(|t| language(&t.lang).is_empty());
    if unknown(&a) || unknown(&b) { Ok((first_a, first_b, false)) } else { Err(Verdict::Unsure(OTHER_LANGUAGE)) }
}

pub fn compare(lib: &Arc<Lib>, a: &Source, b: &Source, cancel: &AtomicBool) -> Result<Verdict, String> {
    let (track_a, track_b, same_language) = match pair(&a.tracks, &b.tracks) {
        Ok(found) => found,
        Err(verdict) => return Ok(verdict),
    };
    let read_a = |from, length| mpv::read_sound(lib, &a.path, track_a.id, from, length, cancel);
    let read_b = |from, length| mpv::read_sound(lib, &b.path, track_b.id, from, length, cancel);
    let verdict = decide(a.duration, b.duration, &rates(a.duration, b.duration, 0.012), read_a, read_b, cancel)?;
    Ok(match verdict {
        Verdict::Different if !same_language => Verdict::ProbablyDifferent,
        verdict => verdict,
    })
}

const FILM: f64 = 24000.0 / 1001.0 / 25.0;
/// The speeds a copy can have. European ones often run 4% faster (25 frames a second instead
/// of 23.976).
pub const SPEEDS: [f64; 3] = [1.0, FILM, 1.0 / FILM];

/// The speeds B can have next to A when their lengths differ by no more than this share.
pub fn rates(length_a: f64, length_b: f64, slack: f64) -> Vec<f64> {
    let ratio = length_b / length_a;
    SPEEDS.into_iter().filter(|r| *r == 1.0 || (ratio / r - 1.0).abs() < slack).collect()
}

type Samples = Result<Vec<f32>, String>;

fn decide(
    length_a: f64,
    length_b: f64,
    rates: &[f64],
    read_a: impl Fn(f64, f64) -> Samples,
    read_b: impl Fn(f64, f64) -> Samples,
    cancel: &AtomicBool,
) -> Result<Verdict, String> {
    let piece = PIECE.min(length_a / 4.0);
    if piece < 4.0 {
        return Ok(Verdict::Unsure("a file is too short to compare the sound"));
    }
    // Not the start or the end: opening and closing music is the same in every episode.
    // One match alone can be the theme song too, so most of the pieces must match.
    let places = [0.5, 0.3, 0.7, 0.18, 0.84];
    let mut found: Vec<Link> = Vec::new();
    let (mut missing, mut silent) = (0, 0);
    for place in places {
        if cancel.load(Ordering::Relaxed) {
            return Err("canceled".into());
        }
        let at = place * length_a;
        let samples = read_a(at, piece)?;
        if quiet(&samples) {
            silent += 1;
            continue;
        }
        let mut hit = None;
        // First where the last piece says it should be, which reads much less of B.
        if let Some(link) = found.last() {
            hit = look_up(&samples, at, link.to_b(at), 4.0, link.rate, length_b, &read_b)?;
        }
        if hit.is_none() {
            // Both files as long: the same place. Otherwise the start may differ by all of it.
            let reach = REACH + (length_b - length_a).abs().min(120.0);
            for rate in rates {
                hit = look_up(&samples, at, at * rate, reach, *rate, length_b, &read_b)?;
                if hit.is_some() {
                    break;
                }
            }
        }
        match hit {
            Some(link) => found.push(link),
            None => missing += 1,
        }
        if found.len() >= 3 || missing >= 3 {
            break;
        }
    }
    Ok(match (found.len(), missing) {
        (n, _) if n >= 3 => Verdict::Same(best(&found)),
        (0 | 1, m) if m >= 3 => Verdict::Different,
        // Mostly silent, or a short file.
        (n, 0) if n >= 2 => Verdict::Same(best(&found)),
        _ if silent >= 3 => Verdict::Unsure("there is too little sound to compare"),
        _ => Verdict::Unsure("only parts of the sound match"),
    })
}

/// The offset most of the pieces agree on: the one with the most others within a second.
fn best(found: &[Link]) -> Link {
    let near = |l: &Link| found.iter().filter(|o| (o.offset - l.offset).abs() < 1.0).count();
    // The first one in case of a tie, which is the piece in the middle.
    *found.iter().rev().max_by_key(|l| near(l)).expect("there is one")
}

fn quiet(samples: &[f32]) -> bool {
    let power = samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32;
    power.sqrt() < 0.0008
}

/// Looks for a piece of A within `reach` seconds of `expected` in B.
fn look_up(
    piece: &[f32],
    at: f64,
    expected: f64,
    reach: f64,
    rate: f64,
    length_b: f64,
    read_b: &impl Fn(f64, f64) -> Samples,
) -> Result<Option<Link>, String> {
    let seconds = piece.len() as f64 / RATE * rate;
    let from = (expected - reach).max(0.0);
    let to = (expected + seconds + reach).min(length_b);
    if to - from < seconds {
        return Ok(None);
    }
    let mut there = read_b(from, to - from)?;
    if rate != 1.0 {
        there = resample(&there, rate);
    }
    let (needle, hay) = (fingerprint(piece), fingerprint(&there));
    let Some((index, share)) = search(&needle, &hay) else { return Ok(None) };
    let b = from + index as f64 * HOP as f64 / RATE * rate;
    Ok((share < SAME).then_some(Link { offset: b - at * rate, rate }))
}

/// Changes the speed, and the pitch with it, back to A's.
fn resample(samples: &[f32], rate: f64) -> Vec<f32> {
    let count = (samples.len() as f64 / rate) as usize;
    (0..count.saturating_sub(1))
        .map(|i| {
            let x = i as f64 * rate;
            let (k, t) = (x as usize, x.fract() as f32);
            let next = samples.get(k + 1).copied().unwrap_or(0.0);
            samples.get(k).copied().unwrap_or(0.0) * (1.0 - t) + next * t
        })
        .collect()
}

fn fingerprint(samples: &[f32]) -> Vec<u32> {
    let fft = FftPlanner::new().plan_fft_forward(WINDOW);
    let window: Vec<f32> =
        (0..WINDOW).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / WINDOW as f32).cos()).collect();
    // Bands from 300 to 2000 Hz, each a fixed interval above the last.
    let edges: Vec<usize> = (0..=BANDS)
        .map(|i| (300.0 * (2000.0f64 / 300.0).powf(i as f64 / BANDS as f64) / RATE * WINDOW as f64) as usize)
        .collect();
    let mut before: Option<[f32; BANDS]> = None;
    let mut prints = Vec::new();
    let mut buffer = vec![Complex::default(); WINDOW];
    for start in (0..(samples.len() + 1).saturating_sub(WINDOW)).step_by(HOP) {
        for (b, (s, w)) in buffer.iter_mut().zip(samples[start..].iter().zip(&window)) {
            *b = Complex::new(s * w, 0.0);
        }
        fft.process(&mut buffer);
        let mut bands = [0.0f32; BANDS];
        for (i, band) in bands.iter_mut().enumerate() {
            *band = buffer[edges[i]..edges[i + 1].max(edges[i] + 1)].iter().map(|c| c.norm_sqr()).sum();
        }
        if let Some(before) = before {
            let bit = |m: usize| (bands[m] - bands[m + 1] - (before[m] - before[m + 1]) > 0.0) as u32;
            prints.push((0..BANDS - 1).fold(0, |print, m| print << 1 | bit(m)));
        }
        before = Some(bands);
    }
    prints
}

/// Where `needle` fits best, and the share of bits that differ there.
fn search(needle: &[u32], hay: &[u32]) -> Option<(usize, f64)> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    (0..=hay.len() - needle.len())
        .map(|i| (i, needle.iter().zip(&hay[i..]).map(|(a, b)| (a ^ b).count_ones()).sum::<u32>()))
        .min_by_key(|(_, bits)| *bits)
        .map(|(i, bits)| (i, bits as f64 / (needle.len() * 32) as f64))
}

pub fn source(path: &Path, duration: f64, tracks: &[Track]) -> Source {
    Source { path: path.to_owned(), duration, tracks: tracks.to_vec() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Something like speech and music: notes that change several times a second.
    fn recording(seed: u32, seconds: f64) -> Vec<f32> {
        let mut state = seed;
        let mut random = move || {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            (state >> 8) as f32 / (1 << 24) as f32
        };
        let mut samples = Vec::new();
        while (samples.len() as f64) < seconds * RATE {
            let notes: Vec<(f32, f32)> = (0..5).map(|_| (250.0 + 2000.0 * random(), random())).collect();
            let length = 600 + (random() * 2400.0) as usize;
            for i in 0..length {
                let t = i as f32 / RATE as f32;
                let fade = (i.min(length - i) as f32 / 200.0).min(1.0);
                let sum: f32 = notes.iter().map(|(f, v)| v * (std::f32::consts::TAU * f * t).sin()).sum();
                samples.push(sum * 0.1 * fade + 0.004 * (random() - 0.5));
            }
        }
        samples
    }

    fn reader(samples: Vec<f32>) -> impl Fn(f64, f64) -> Samples {
        move |from, length| {
            let start = ((from * RATE) as usize).min(samples.len());
            let end = (((from + length) * RATE) as usize).min(samples.len());
            Ok(samples[start..end].to_vec())
        }
    }

    fn verdict(a: &[f32], b: &[f32], rates: &[f64]) -> Verdict {
        let length = |s: &[f32]| s.len() as f64 / RATE;
        decide(length(a), length(b), rates, reader(a.to_vec()), reader(b.to_vec()), &AtomicBool::new(false)).unwrap()
    }

    #[test]
    fn same_recording_that_starts_later() {
        let a = recording(1, 400.0);
        // 12.5 s of something else first, quieter, with noise.
        let mut b = recording(9, 12.5);
        b.truncate((12.5 * RATE) as usize);
        let noise = recording(7, 400.0);
        b.extend(a.iter().zip(&noise).map(|(s, n)| s * 0.4 + n * 0.02));
        let Verdict::Same(link) = verdict(&a, &b, &[1.0]) else { panic!("not recognized") };
        assert!((link.offset - 12.5).abs() < 0.03, "{link:?}");
        // The other way round, B starts earlier.
        let Verdict::Same(link) = verdict(&b, &a, &[1.0]) else { panic!("not recognized") };
        assert!((link.offset + 12.5).abs() < 0.03, "{link:?}");
    }

    #[test]
    fn different_recordings_and_shared_theme_song() {
        let (a, mut b) = (recording(1, 400.0), recording(2, 400.0));
        assert_eq!(verdict(&a, &b, &[1.0]), Verdict::Different);
        // The same music right where one of the pieces is taken isn't enough.
        let theme = (0.18 * 400.0 * RATE) as usize..(0.24 * 400.0 * RATE) as usize;
        b[theme.clone()].copy_from_slice(&a[theme]);
        assert_eq!(verdict(&a, &b, &[1.0]), Verdict::Different);
    }

    #[test]
    fn faster_copy() {
        let film = 24000.0 / 1001.0 / 25.0;
        let a = recording(3, 400.0);
        let b = resample(&a, 1.0 / film);
        let Verdict::Same(link) = verdict(&a, &b, &[1.0, film]) else { panic!("not recognized") };
        assert_eq!(link.rate, film);
        assert!((link.to_b(200.0) - 200.0 * film).abs() < 0.05, "{link:?}");
    }

    #[test]
    fn silence() {
        let a = vec![0.0; (400.0 * RATE) as usize];
        assert!(matches!(verdict(&a, &a, &[1.0]), Verdict::Unsure(_)));
    }

    #[test]
    fn languages() {
        let track = |lang: &str, id| Track { id, kind: "audio".into(), lang: lang.into(), ..Track::default() };
        let (a, b) = ([track("fre", 1), track("eng", 2)], [track("en", 1)]);
        let (x, y, known) = pair(&a, &b).ok().unwrap();
        assert_eq!((x.id, y.id, known), (2, 1, true));
        assert!(pair(&a[..1], &b).is_err());
        assert!(pair(&[], &b).is_err());
        assert!(!pair(&[track("und", 1)], &b).ok().unwrap().2);
    }
}
