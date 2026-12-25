//! Compares the pictures of two files, to tell whether they are the same episode when the
//! sound can't, because one copy is dubbed in another language.
//!
//! A shot lasts a few seconds, so frames of the same episode look alike when they are less
//! than a second or so apart. From a few places in A, frames close together are looked for
//! among frames farther apart in B. A pair that looks alike says how far apart the two files
//! start. Whether that's true shows at other places all over the file: another episode can
//! have the same room or the same titles, but not at the same moments again and again.

use crate::picture::Look;
use crate::sound::{Link, SPEEDS};

/// From this score on, two frames can be from the same shot. That's lower than for an official
/// picture, because the frames are rarely of the very same moment, and many must agree.
const ALIKE: f32 = 0.8;
/// How much more a frame must look like the one it's checked against than like frames from
/// elsewhere in the file, which can be of the same room.
const MARGIN: f32 = 0.02;
/// Frames from the same place in the file, in seconds.
const NEAR: f64 = 12.0;
/// How many pairs are checked for every place.
const TRIES: usize = 4;
/// Where in A to look for B, in the order it's done. The start and the end are left out:
/// opening and closing titles are the same in every episode.
const PLACES: [f64; 6] = [0.5, 0.3, 0.7, 0.4, 0.6, 0.2];
/// Where to check how far apart the files are.
const CHECKS: [f64; 12] = [0.13, 0.2, 0.27, 0.34, 0.41, 0.48, 0.55, 0.62, 0.69, 0.76, 0.83, 0.9];
/// How many of the checks must agree.
const ENOUGH: usize = 6;
/// How many must agree within a second to be sure how far apart the files are.
const CLOSE: usize = 5;
/// Seconds between the frames from A, and how many of them make up for one step in B.
const FINE: f64 = 0.8;
const FRAMES: usize = 15;
/// How far from the expected place a frame is looked for.
const REACH: f64 = 90.0;
/// How far apart frames are looked for in a check, in steps. A copy can have short pauses for
/// advertisements that the other doesn't have.
const NEARBY: [&[f64]; 3] = [&[0.0], &[-0.4, 0.4, -0.8, 0.8], &[-1.5, 1.5, -2.5, 2.5, -4.0, 4.0]];
/// The shortest file that can be compared, in seconds.
const SHORTEST: f64 = 60.0;

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Same(Link),
    /// B has no frames like those of A.
    Different,
    /// With the reason.
    Unsure(&'static str),
}

/// A frame, and the moment it was taken.
pub struct Frame {
    pub time: f64,
    pub look: Look,
}

/// Frames from A and from B.
pub type Frames = [Vec<Frame>; 2];

/// Two moments that look alike.
struct Pair {
    score: f32,
    a: f64,
    b: f64,
}

/// Compares two files with these lengths. `rates` are the speeds B can have next to A, and
/// `read` gets the frames at these times in A and in B.
pub fn compare(
    lengths: [f64; 2],
    rates: &[f64],
    mut read: impl FnMut([Vec<f64>; 2]) -> Result<Frames, String>,
) -> Result<Verdict, String> {
    let [length_a, length_b] = lengths;
    if length_a.min(length_b) < SHORTEST {
        return Ok(Verdict::Unsure("a file is too short to compare the pictures"));
    }
    let checks = read([CHECKS.map(|c| c * length_a).to_vec(), Vec::new()])?;
    let [checks, _] = checks;
    let checks: Vec<Frame> = checks.into_iter().filter(|f| !f.look.is_plain()).collect();

    // Most copies start at the same moment, give or take a second.
    let mut tried: Vec<Link> = Vec::new();
    let mut most = 0;
    // The same video, but the checks don't agree well on how far apart. Something better may come.
    let mut loose: Vec<Found> = Vec::new();
    for rate in rates {
        let link = Link { offset: 0.0, rate: *rate };
        tried.push(link);
        let agreed = check(link, &checks, length_b, &mut read)?;
        if agreed.len() >= ENOUGH {
            let found = settle(agreed, *rate, &checks, length_b, &mut read)?;
            if found.sure() {
                return refine(found, &checks, length_b, &mut read).map(Verdict::Same);
            }
            loose.push(found);
        }
    }

    let reach = REACH + (length_b - length_a).abs().min(120.0);
    let mut seen = 0;
    for place in PLACES {
        let middle = place * length_a;
        let from_a = (0..FRAMES).map(|i| middle + (i as f64 - (FRAMES - 1) as f64 / 2.0) * FINE).collect();
        let step = FINE * FRAMES as f64;
        let widest = rates.iter().map(|r| (r - 1.0).abs() * middle).fold(0.0, f64::max);
        let count = ((reach + widest) / step).ceil() as i32;
        let from_b = (-count..=count).map(|i| middle + i as f64 * step).filter(|t| (0.0..length_b).contains(t));
        let [a, b] = read([from_a, from_b.collect()])?;
        seen += a.iter().any(|f| !f.look.is_plain()) as usize;
        let mut pairs: Vec<Pair> = a
            .iter()
            .flat_map(|a| b.iter().map(|b| Pair { score: a.look.likeness(&b.look), a: a.time, b: b.time }))
            .filter(|p| p.score >= ALIKE)
            .collect();
        pairs.sort_by(|x, y| y.score.total_cmp(&x.score));
        // Pairs next to each other say the same.
        let mut chosen: Vec<f64> = Vec::new();
        for pair in pairs {
            let apart = pair.b - pair.a;
            if chosen.len() >= TRIES || chosen.iter().any(|c| (c - apart).abs() < 0.6) {
                continue;
            }
            chosen.push(apart);
            for rate in rates {
                let link = Link { offset: pair.b - pair.a * rate, rate: *rate };
                if tried.iter().any(|t| t.rate == *rate && (t.offset - link.offset).abs() < 0.6) {
                    continue;
                }
                tried.push(link);
                let agreed = check(link, &checks, length_b, &mut read)?;
                if agreed.len() >= ENOUGH {
                    let found = settle(agreed, *rate, &checks, length_b, &mut read)?;
                    if found.sure() {
                        return refine(found, &checks, length_b, &mut read).map(Verdict::Same);
                    }
                    loose.push(found);
                    continue;
                }
                most = most.max(agreed.len());
            }
        }
    }
    if let Some(found) = loose.into_iter().max_by_key(|f| f.used.len()) {
        return refine(found, &checks, length_b, &mut read).map(Verdict::Same);
    }
    // In a talk show, every episode has the same few views.
    let twin = |c: &Frame| checks.iter().any(|o| o.time != c.time && o.look.likeness(&c.look) > 0.95);
    let distinct = checks.iter().filter(|c| !twin(c)).count();
    Ok(if checks.len() < ENOUGH || seen < 4 {
        Verdict::Unsure("the pictures are too dark or too plain to compare")
    } else if distinct < ENOUGH {
        Verdict::Unsure("the scenes in it look too much alike")
    } else if most > 2 {
        Verdict::Unsure("only some of the pictures match")
    } else {
        Verdict::Different
    })
}

/// The checks that agreed: which ones, and the time in B.
type Agreed = Vec<(usize, f64)>;

/// Looks at other places whether B is this far from A.
fn check(
    link: Link,
    checks: &[Frame],
    length_b: f64,
    read: &mut impl FnMut([Vec<f64>; 2]) -> Result<Frames, String>,
) -> Result<Agreed, String> {
    let mut best: Vec<Option<Pair>> = checks.iter().map(|_| None).collect();
    // How much each frame looks like others, from elsewhere in B.
    let mut other = vec![0.0f32; checks.len()];
    for (round, steps) in NEARBY.iter().enumerate() {
        let agreed = (0..checks.len()).filter(|i| agrees(&best[*i], other[*i])).count();
        // Looking farther is only worth it when something was found.
        if agreed >= ENOUGH || agreed < round {
            break;
        }
        let mut owners = Vec::new();
        let mut times = Vec::new();
        for (i, frame) in checks.iter().enumerate().filter(|(i, _)| !agrees(&best[*i], other[*i])) {
            for step in *steps {
                let time = link.to_b(frame.time) + step;
                if (0.0..length_b).contains(&time) {
                    owners.push(i);
                    times.push(time);
                }
            }
        }
        let [_, frames] = read([Vec::new(), times])?;
        for (i, check) in checks.iter().enumerate() {
            let far = frames.iter().filter(|f| (f.time - link.to_b(check.time)).abs() > NEAR);
            other[i] = far.map(|f| check.look.likeness(&f.look)).fold(other[i], f32::max);
        }
        for (i, frame) in owners.into_iter().zip(frames) {
            let score = checks[i].look.likeness(&frame.look);
            if best[i].as_ref().is_none_or(|b| score > b.score) {
                best[i] = Some(Pair { score, a: checks[i].time, b: frame.time });
            }
        }
    }
    let agreed = best.iter().enumerate().filter(|(i, b)| agrees(b, other[*i]));
    Ok(agreed.filter_map(|(i, b)| b.as_ref().map(|b| (i, b.b))).collect())
}

fn agrees(best: &Option<Pair>, other: f32) -> bool {
    best.as_ref().is_some_and(|b| b.score >= ALIKE && b.score > other + MARGIN)
}

/// How far apart the files are, and the checks that agree with it.
struct Found {
    link: Link,
    used: Vec<usize>,
}

impl Found {
    fn new(link: Link, agreed: &Agreed, checks: &[Frame]) -> Self {
        Self { link, used: near(agreed, link, checks).map(|(i, _)| *i).collect() }
    }

    fn sure(&self) -> bool {
        self.used.len() >= CLOSE
    }
}

/// Chooses the speed and the offset that go best with the checks, which agreed at speed `rate`.
fn settle(
    agreed: Agreed,
    rate: f64,
    checks: &[Frame],
    length_b: f64,
    read: &mut impl FnMut([Vec<f64>; 2]) -> Result<Frames, String>,
) -> Result<Found, String> {
    let found = usual(&agreed, &[rate], checks);
    // At another speed the files drift apart slowly, so that some checks agree with the wrong one.
    let other = usual(&agreed, &SPEEDS, checks);
    if other.used.len() > found.used.len() {
        let again = check(other.link, checks, length_b, read)?;
        if again.len() >= agreed.len() {
            return Ok(usual(&again, &[other.link.rate], checks));
        }
    }
    Ok(found)
}

/// Finds out more exactly how far apart the files are: where the frames look most alike.
fn refine(
    found: Found,
    checks: &[Frame],
    length_b: f64,
    read: &mut impl FnMut([Vec<f64>; 2]) -> Result<Frames, String>,
) -> Result<Link, String> {
    let Link { mut offset, rate } = found.link;
    // A few are enough, and quicker.
    let used: Vec<&Frame> = found.used.iter().take(4).map(|i| &checks[*i]).collect();
    for (step, count) in [(0.25, 6), (0.06, 4)] {
        let offsets: Vec<f64> = (-count..=count).map(|i| offset + i as f64 * step).collect();
        let times = used.iter().flat_map(|f| offsets.iter().map(|o| f.time * rate + o));
        let [_, frames] = read([Vec::new(), times.map(|t| t.clamp(0.0, length_b)).collect()])?;
        let scores = frames.chunks(offsets.len()).zip(&used);
        let scores: Vec<Vec<f32>> =
            scores.map(|(row, a)| row.iter().map(|b| a.look.likeness(&b.look)).collect()).collect();
        let sum = |i: usize| scores.iter().map(|row| row[i]).sum::<f32>();
        let best = (0..offsets.len()).max_by(|x, y| sum(*x).total_cmp(&sum(*y)));
        offset = best.map_or(offset, |i| offsets[i]);
    }
    Ok(Link { offset, rate })
}

/// The checks that agree with this within a second.
fn near<'a>(agreed: &'a Agreed, link: Link, checks: &'a [Frame]) -> impl Iterator<Item = &'a (usize, f64)> {
    agreed.iter().filter(move |(i, b)| (link.to_b(checks[*i].time) - b).abs() < 1.0)
}

/// The speed and the offset that most of the checks agree on; the first speed in case of a tie.
fn usual(agreed: &Agreed, rates: &[f64], checks: &[Frame]) -> Found {
    let links = rates
        .iter()
        .rev()
        .flat_map(|rate| agreed.iter().map(move |(i, b)| Link { offset: b - checks[*i].time * rate, rate: *rate }));
    let link = links.max_by_key(|l| near(agreed, *l, checks).count()).unwrap_or_default();
    Found::new(link, agreed, checks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    /// A film of shots of 2 to 6 seconds, in which things move slowly. Another `seed` is
    /// another film.
    fn film(seed: u64, time: f64) -> Frame {
        let random = |n: u64| {
            let x = (n ^ seed.wrapping_mul(0x9e37_79b9_7f4a_7c15)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            ((x ^ (x >> 31)).wrapping_mul(0x94d0_49bb_1331_11eb) >> 40) as f64 / (1u64 << 24) as f64
        };
        let (mut shot, mut start) = (0, 0.0);
        while start + 2.0 + 4.0 * random(shot * 50) < time {
            start += 2.0 + 4.0 * random(shot * 50);
            shot += 1;
        }
        let blobs: Vec<[f64; 4]> = (0..7)
            .map(|i| {
                let r = |k: u64| random(shot * 50 + 1 + i * 5 + k);
                let moved = (time - start) * 0.03 * (r(3) - 0.5);
                [r(0) + moved, r(1), 0.02 + 0.05 * r(2), 200.0 * r(4)]
            })
            .collect();
        let image = RgbaImage::from_fn(64, 36, |x, y| {
            let (x, y) = (x as f64 / 64.0, y as f64 / 36.0);
            let light = |b: &[f64; 4]| b[3] * (-((x - b[0]).powi(2) + (y - b[1]).powi(2)) / b[2]).exp();
            let value = (30.0 + blobs.iter().map(light).sum::<f64>()).min(255.0) as u8;
            Rgba([value, value, value, 255])
        });
        Frame { time, look: Look::new(&image) }
    }

    fn verdict(lengths: [f64; 2], rates: &[f64], a: impl Fn(f64) -> Frame, b: impl Fn(f64) -> Frame) -> Verdict {
        let at = |frame: Frame, time| Frame { time, ..frame };
        compare(lengths, rates, |[x, y]| {
            Ok([x.into_iter().map(|t| at(a(t), t)).collect(), y.into_iter().map(|t| at(b(t), t)).collect()])
        })
        .unwrap()
    }

    fn assert_link(verdict: Verdict, offset: f64, rate: f64) {
        let Verdict::Same(link) = verdict else { panic!("{verdict:?}") };
        assert!((link.offset - offset).abs() < 0.3 && link.rate == rate, "{link:?}");
    }

    #[test]
    fn the_same_film() {
        let a = |t| film(1, t);
        assert_link(verdict([900.0, 900.0], &[1.0], a, a), 0.0, 1.0);
        // B starts later, or A does.
        assert_link(verdict([900.0, 947.0], &[1.0], a, |t| film(1, (t - 47.0).max(0.0))), 47.0, 1.0);
        assert_link(verdict([900.0, 880.0], &[1.0], a, |t| film(1, t + 20.0)), -20.0, 1.0);
    }

    #[test]
    fn faster_copy() {
        let rate = SPEEDS[1];
        let b = |t: f64| film(1, (t - 10.0).max(0.0) / rate);
        assert_link(verdict([900.0, 900.0 * rate + 10.0], &[1.0, rate], |t| film(1, t), b), 10.0, rate);
    }

    #[test]
    fn different_films() {
        assert_eq!(verdict([900.0, 900.0], &[1.0], |t| film(1, t), |t| film(2, t)), Verdict::Different);
        // With the same opening titles.
        let b = |t| film(if t < 80.0 { 1 } else { 2 }, t);
        assert_eq!(verdict([900.0, 900.0], &[1.0], |t| film(1, t), b), Verdict::Different);
    }

    #[test]
    fn nothing_to_go_by() {
        let black = |time| Frame { time, look: Look::new(&RgbaImage::new(64, 36)) };
        assert!(matches!(verdict([900.0, 900.0], &[1.0], black, black), Verdict::Unsure(_)));
        assert!(matches!(verdict([30.0, 30.0], &[1.0], black, black), Verdict::Unsure(_)));
        // The same view all the time, and the start of another shot now and then.
        let studio = |seed: u64| move |t: f64| film(if t % 300.0 < 20.0 { seed } else { 9 }, 1.0);
        assert!(matches!(verdict([900.0, 900.0], &[1.0], studio(1), studio(2)), Verdict::Unsure(_)));
    }

    #[test]
    fn stops_when_the_files_are_closed() {
        assert!(compare([900.0, 900.0], &[1.0], |_| Err("closed".into())).is_err());
    }
}
