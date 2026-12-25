//! Decides which episode a file is, from the official pictures that were found in it.

use std::cmp::Ordering;

/// From this score on, a frame shows the same moment as the official picture.
pub const FOUND: f32 = 0.93;
/// Enough at the moment where another copy of the same video shows the picture.
pub const ALIKE: f32 = 0.8;
/// Saying that a file is another episode than its name says takes a clearer match.
const CLEAR: f32 = 0.95;
/// How much more there must be for one episode than for any other. The same view of a house
/// or a room can be in many episodes.
const MARGIN: f32 = 0.03;
/// Places closer together than this, in seconds, are one place.
const NEAR: f64 = 5.0;

/// A moment in the file, and how much it looks like a picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub score: f32,
    pub time: f64,
}

/// The best few places for every picture.
#[derive(Clone, Default)]
pub struct Scores {
    places: Vec<Vec<Place>>,
}

impl Scores {
    pub fn add(&mut self, picture: usize, score: f32, time: f64) {
        if self.places.len() <= picture {
            self.places.resize_with(picture + 1, Vec::new);
        }
        let places = &mut self.places[picture];
        match places.iter_mut().find(|p| (p.time - time).abs() < NEAR) {
            Some(near) if near.score < score => *near = Place { score, time },
            Some(_) => {}
            None => places.push(Place { score, time }),
        }
        places.sort_by(|a, b| b.score.total_cmp(&a.score));
        places.truncate(4);
    }

    /// Takes in what was found in another copy of the same video. `time` turns a time in that
    /// copy into one in this file.
    pub fn add_all(&mut self, other: &Scores, time: impl Fn(f64) -> f64) {
        for (picture, places) in other.places.iter().enumerate() {
            places.iter().for_each(|p| self.add(picture, p.score, time(p.time)));
        }
    }

    fn of(&self, picture: usize) -> &[Place] {
        self.places.get(picture).map_or(&[], Vec::as_slice)
    }
}

/// What is known before the search.
pub struct Question<'a> {
    /// The episode each picture is from, as an index in `expected`.
    pub pictures: &'a [usize],
    /// For each episode, whether the file should be it.
    pub expected: &'a [bool],
    /// For each episode, whether it's put together from other ones, such as the best bits of a
    /// season. Its pictures can be in those too.
    pub mixed: &'a [bool],
    pub duration: f64,
    /// Episodes can start with scenes from earlier ones and end with scenes from the next.
    pub recaps: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    /// It's what it should be.
    Right,
    /// It's this other episode.
    Other(usize),
    /// It can be any of these.
    Maybe(Vec<usize>),
    /// None of the pictures are in it, which doesn't prove anything.
    Unknown,
}

impl Question<'_> {
    /// Where recaps and previews are.
    fn at_edge(&self, time: f64) -> bool {
        self.recaps
            && (time < (self.duration * 0.12).min(240.0) || time > self.duration - (self.duration * 0.06).min(120.0))
    }

    /// Whether one place shows more than another. A place in a recap proves less.
    pub fn compare(&self, a: &Place, b: &Place) -> Ordering {
        let proves = |p: &Place| p.score >= FOUND && !self.at_edge(p.time);
        proves(a).cmp(&proves(b)).then(a.score.total_cmp(&b.score))
    }

    pub fn answer(&self, scores: &Scores) -> Answer {
        // For each episode: the best score, how much there is in all, and whether it was
        // found at the start or the end.
        let mut best = vec![0.0f32; self.expected.len()];
        let mut weight = vec![0.0f32; self.expected.len()];
        let mut edge = vec![false; self.expected.len()];
        for (picture, episode) in self.pictures.iter().enumerate() {
            let places = scores.of(picture);
            let inside = places.iter().filter(|p| !self.at_edge(p.time)).map(|p| p.score).fold(0.0, f32::max);
            best[*episode] = best[*episode].max(inside);
            weight[*episode] += (inside - 0.9).max(0.0);
            edge[*episode] |= places.iter().any(|p| p.score >= FOUND && self.at_edge(p.time));
        }
        let mut found: Vec<usize> = (0..best.len()).filter(|e| best[*e] >= FOUND).collect();
        // Next to an episode of its own, one with bits of others proves nothing.
        let counts = |e: usize| self.expected[e] || !self.mixed[e];
        if found.iter().any(|e| counts(*e)) {
            found.retain(|e| counts(*e));
        }
        found.sort_by(|a, b| weight[*b].total_cmp(&weight[*a]));
        let Some(first) = found.first().copied() else {
            let maybe: Vec<usize> = (0..edge.len()).filter(|e| edge[*e]).collect();
            return if maybe.is_empty() { Answer::Unknown } else { Answer::Maybe(maybe) };
        };
        // A file can hold more than one of the expected episodes, so those aren't rivals.
        let rival = (0..weight.len())
            .filter(|e| *e != first && counts(*e) && !(self.expected[*e] && self.expected[first]))
            .map(|e| weight[e])
            .fold(0.0, f32::max);
        let ahead = weight[first] - rival >= MARGIN - 1e-4;
        if self.expected[first] && (ahead || found.iter().all(|e| self.expected[*e])) {
            Answer::Right
        } else if self.mixed[first] || (0..self.mixed.len()).any(|e| self.mixed[e] && self.expected[e]) {
            // The bits can be from the expected episode, or the expected one has bits of this one.
            found.extend((0..self.expected.len()).filter(|e| self.expected[*e] && best[*e] < FOUND));
            Answer::Maybe(found)
        } else if ahead && best[first] >= CLEAR {
            Answer::Other(first)
        } else {
            Answer::Maybe(found)
        }
    }

    /// The places worth a closer look: the best few for the expected episode and for the others.
    pub fn best_places(&self, scores: &Scores) -> Vec<f64> {
        let mut times: Vec<f64> = Vec::new();
        for wanted in [true, false] {
            let pictures = self.pictures.iter().enumerate().filter(|(_, e)| self.expected[**e] == wanted);
            let mut places: Vec<Place> = pictures.flat_map(|(p, _)| scores.of(p)).copied().collect();
            places.sort_by(|a, b| b.score.total_cmp(&a.score));
            let mut count = 0;
            for place in places {
                if count < 4 && times.iter().all(|t| (t - place.time).abs() >= NEAR) {
                    times.push(place.time);
                    count += 1;
                }
            }
        }
        times
    }

    /// The picture and the place that show best why the answer is what it is.
    pub fn evidence(&self, scores: &Scores, answer: &Answer) -> Option<(usize, Place)> {
        let counts = |episode: usize| match answer {
            Answer::Right => self.expected[episode],
            Answer::Other(e) => *e == episode,
            Answer::Maybe(list) => list.contains(&episode),
            // How close the expected episode came.
            Answer::Unknown => self.expected[episode],
        };
        let best = |counts: &dyn Fn(usize) -> bool| {
            let pictures = self.pictures.iter().enumerate().filter(|(_, e)| counts(**e));
            let places = pictures.flat_map(|(p, _)| scores.of(p).iter().map(move |place| (p, *place)));
            places.max_by(|a, b| self.compare(&a.1, &b.1))
        };
        best(&counts).or_else(|| best(&|_| true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three episodes with two pictures each, of which the second one is expected.
    const PICTURES: [usize; 6] = [0, 0, 1, 1, 2, 2];
    const EXPECTED: [bool; 3] = [false, true, false];

    fn question() -> Question<'static> {
        Question { pictures: &PICTURES, expected: &EXPECTED, mixed: &[false; 3], duration: 2400.0, recaps: true }
    }

    fn scores(list: &[(usize, f32, f64)]) -> Scores {
        let mut scores = Scores::default();
        list.iter().for_each(|(picture, score, time)| scores.add(*picture, *score, *time));
        scores
    }

    fn answer(list: &[(usize, f32, f64)]) -> Answer {
        question().answer(&scores(list))
    }

    #[test]
    fn right_other_and_unknown() {
        assert_eq!(answer(&[(2, 0.97, 900.0), (4, 0.80, 700.0)]), Answer::Right);
        assert_eq!(answer(&[(2, 0.80, 900.0), (4, 0.98, 700.0)]), Answer::Other(2));
        assert_eq!(answer(&[(2, 0.80, 900.0), (4, 0.85, 700.0)]), Answer::Unknown);
        assert_eq!(question().answer(&Scores::default()), Answer::Unknown);
        // Enough for the expected episode, but not to say that the name is wrong.
        assert_eq!(answer(&[(2, 0.935, 900.0)]), Answer::Right);
        assert_eq!(answer(&[(4, 0.935, 900.0)]), Answer::Maybe(vec![2]));
    }

    #[test]
    fn the_same_view_in_two_episodes() {
        assert_eq!(answer(&[(2, 0.97, 900.0), (4, 0.97, 700.0)]), Answer::Maybe(vec![1, 2]));
        // The second picture settles it.
        assert_eq!(answer(&[(2, 0.97, 900.0), (4, 0.97, 700.0), (5, 0.96, 1500.0)]), Answer::Other(2));
        assert_eq!(answer(&[(2, 0.99, 900.0), (4, 0.94, 700.0)]), Answer::Right);
    }

    #[test]
    fn recaps_and_previews_dont_count() {
        // "Previously on" shows the episode before.
        assert_eq!(answer(&[(2, 0.99, 40.0), (4, 0.97, 900.0)]), Answer::Other(2));
        assert_eq!(answer(&[(2, 0.99, 40.0)]), Answer::Maybe(vec![1]));
        assert_eq!(answer(&[(4, 0.99, 2380.0), (2, 0.96, 900.0)]), Answer::Right);
        // Movies have none.
        let movie = Question { pictures: &[0], expected: &[true], mixed: &[false], duration: 6000.0, recaps: false };
        assert_eq!(movie.answer(&scores(&[(0, 0.96, 10.0)])), Answer::Right);
    }

    #[test]
    fn double_episode() {
        let question = Question { expected: &[false, true, true], ..question() };
        assert_eq!(question.answer(&scores(&[(2, 0.97, 900.0), (4, 0.97, 1700.0)])), Answer::Right);
    }

    #[test]
    fn episodes_with_bits_of_others() {
        // The third episode is the best bits of the season.
        let bits = Question { mixed: &[false, false, true], ..question() };
        let both = scores(&[(2, 0.96, 900.0), (4, 0.99, 700.0), (5, 0.99, 1500.0)]);
        assert_eq!(question().answer(&both), Answer::Other(2));
        assert_eq!(bits.answer(&both), Answer::Right);
        // On its own it doesn't say that the name is wrong.
        assert_eq!(bits.answer(&scores(&[(4, 0.99, 700.0)])), Answer::Maybe(vec![2, 1]));
        assert_eq!(bits.answer(&scores(&[(0, 0.99, 500.0), (4, 0.99, 700.0)])), Answer::Other(0));
        // When the file should be the best bits, it can have pictures of any episode.
        let named = Question { expected: &[false, false, true], ..bits };
        assert_eq!(named.answer(&scores(&[(4, 0.99, 700.0)])), Answer::Right);
        assert_eq!(named.answer(&scores(&[(0, 0.99, 500.0)])), Answer::Maybe(vec![0, 2]));
    }

    #[test]
    fn two_copies_of_one_video() {
        let mut a = scores(&[(4, 0.97, 1500.0), (2, 0.80, 900.0)]);
        let b = scores(&[(2, 0.99, 910.0)]);
        assert_eq!(question().answer(&a), Answer::Other(2));
        a.add_all(&b, |time| time - 10.0);
        assert_eq!(a.of(2), [Place { score: 0.99, time: 900.0 }]);
        assert_eq!(question().answer(&a), Answer::Maybe(vec![1, 2]));
    }

    #[test]
    fn places_and_evidence() {
        let mut list = scores(&[(2, 0.5, 100.0), (2, 0.6, 103.0), (4, 0.98, 700.0), (0, 0.7, 702.0)]);
        assert_eq!(list.of(2), [Place { score: 0.6, time: 103.0 }]);
        assert_eq!(question().best_places(&list), [103.0, 700.0]);
        let found = question().answer(&list);
        assert_eq!(question().evidence(&list, &found), Some((4, Place { score: 0.98, time: 700.0 })));
        // The place in the recap is a better match, but proves less.
        list.add(4, 0.99, 20.0);
        assert_eq!(question().evidence(&list, &found).unwrap().1.time, 700.0);
        assert_eq!(question().evidence(&Scores::default(), &Answer::Unknown), None);
    }
}
