//! Reads the show, season and episode (or the movie and its year) from a file's name, the
//! way Plex and download tools write them, and from its folders when the name isn't enough.

use std::path::Path;

/// What a file claims to be.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Claim {
    pub title: String,
    pub year: Option<u32>,
    /// Season and episode. `None` for a movie.
    pub episode: Option<(u32, u32)>,
}

impl Claim {
    pub fn label(&self) -> String {
        match (self.episode, self.year) {
            (Some((s, e)), _) => format!("{} S{s:02}E{e:02}", self.title),
            (None, Some(year)) => format!("{} ({year})", self.title),
            (None, None) => self.title.clone(),
        }
    }
}

/// Words that start the technical part of a name.
const TECHNICAL: &[&str] = &[
    "2160p",
    "1440p",
    "1080p",
    "1080i",
    "720p",
    "576p",
    "540p",
    "480p",
    "4k",
    "uhd",
    "bluray",
    "blu",
    "bdrip",
    "brrip",
    "webrip",
    "web",
    "webdl",
    "hdtv",
    "dvdrip",
    "dvd",
    "hdrip",
    "remux",
    "x264",
    "x265",
    "h264",
    "h265",
    "hevc",
    "avc",
    "av1",
    "xvid",
    "hdr",
    "hdr10",
    "dv",
    "aac",
    "ac3",
    "eac3",
    "dts",
    "ddp5",
    "dd5",
    "10bit",
    "proper",
    "repack",
    "multi",
    "vostfr",
    "amzn",
    "nf",
    "dsnp",
    "hmax",
    "atvp",
    "extended",
    "unrated",
    "remastered",
    "imax",
];

pub fn read(path: &Path) -> Claim {
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let folders: Vec<String> =
        path.ancestors().skip(1).filter_map(|p| Some(p.file_name()?.to_string_lossy().into_owned())).take(2).collect();
    let words = split(&name);

    if let Some((at, season, episode)) = find_episode(&words) {
        let (mut title, mut year) = title_and_year(&words[..at]);
        // "S02E05.mkv" in "Show (2019)\Season 02".
        for folder in &folders {
            if !title.is_empty() {
                break;
            }
            if season_folder(folder).is_none() {
                let words = split(folder);
                let end = find_episode(&words).map_or(words.len(), |(at, ..)| at);
                (title, year) = title_and_year(&words[..end]);
            }
        }
        return Claim { title, year, episode: Some((season, episode)) };
    }
    // "05 - Title.mkv" or "Episode 5.mkv" in "Show\Season 2".
    if let (Some(season), Some(show)) = (folders.first().and_then(|f| season_folder(f)), folders.get(1)) {
        let number = match words.first().map(|w| w.to_lowercase()) {
            Some(w) if w == "episode" || w == "ep" || w == "e" => words.get(1),
            _ => words.first(),
        };
        if let Some(episode) = number.and_then(|w| w.trim_start_matches(['e', 'E']).parse().ok()).filter(|e| *e < 1000)
        {
            let (title, year) = title_and_year(&split(show));
            return Claim { title, year, episode: Some((season, episode)) };
        }
    }
    let (title, year) = title_and_year(&words);
    Claim { title, year, episode: None }
}

/// Splits at spaces, dots, underscores and brackets. Tags in square or curly brackets, such
/// as `[1080p]` or `{tmdb-1234}`, are left out.
fn split(name: &str) -> Vec<String> {
    let mut plain = String::new();
    let mut depth = 0;
    for c in name.chars() {
        match c {
            '[' | '{' => depth += 1,
            ']' | '}' => {
                depth = 0.max(depth - 1);
                plain.push(' ');
            }
            _ if depth > 0 => {}
            '.' | '_' | '(' | ')' => plain.push(' '),
            _ => plain.push(c),
        }
    }
    plain.split_whitespace().map(str::to_owned).collect()
}

/// `S02E05`, `s2e5`, `S02E05E06`, `S02 E05`, `2x05`: where it is, the season and the episode.
fn find_episode(words: &[String]) -> Option<(usize, u32, u32)> {
    for (i, word) in words.iter().enumerate() {
        let w = word.to_lowercase();
        // "Show-S02E05" keeps what's before the dash out of the way.
        let w = w.rsplit('-').find(|p| numbers(p, 's', 'e').is_some()).unwrap_or(&w);
        if let Some((s, e)) = numbers(w, 's', 'e') {
            return Some((i, s, e));
        }
        if let (Some(s), Some(next)) = (after(w, 's'), words.get(i + 1))
            && let Some(e) = after(&next.to_lowercase(), 'e')
        {
            return Some((i, s, e));
        }
        if let Some((s, e)) = w.split_once('x')
            && (1..=2).contains(&s.len())
            && (2..=3).contains(&e.len())
            && let (Ok(s), Ok(e)) = (s.parse(), e.parse())
        {
            return Some((i, s, e));
        }
    }
    None
}

/// `s02e05…` as (2, 5).
fn numbers(word: &str, first: char, second: char) -> Option<(u32, u32)> {
    let rest = word.strip_prefix(first)?;
    let (a, rest) = rest.split_once(second)?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    Some((a.parse().ok()?, digits.parse().ok()?))
}

fn after(word: &str, letter: char) -> Option<u32> {
    word.strip_prefix(letter)?.parse().ok()
}

fn season_folder(name: &str) -> Option<u32> {
    let lower = name.trim().to_lowercase();
    if lower == "specials" {
        return Some(0);
    }
    ["season", "saison", "series", "s"].iter().find_map(|p| lower.strip_prefix(p)?.trim().parse().ok())
}

/// The words before the year or the technical part.
fn title_and_year(words: &[String]) -> (String, Option<u32>) {
    let mut end = words.len();
    let mut year = None;
    for (i, word) in words.iter().enumerate() {
        // Never the first word: "1917" and "2012" are titles.
        if i == 0 {
            continue;
        }
        let w = word.to_lowercase();
        if let Ok(y) = w.parse::<u32>()
            && (1900..2100).contains(&y)
        {
            // The last year counts: "Blade Runner 2049 (2017)".
            year = Some(y);
            end = i;
            continue;
        }
        let first = w.split('-').next().unwrap_or_default();
        if TECHNICAL.contains(&first) || TECHNICAL.contains(&w.as_str()) {
            end = if year.is_some() { end } else { i };
            break;
        }
    }
    let title = words[..end].join(" ");
    (title.trim_matches(|c: char| c == '-' || c == ' ' || c == ',').to_owned(), year)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for (path, title, year, episode) in [
            ("Show.Name.S02E05.1080p.WEB-DL.x264-GRP.mkv", "Show Name", None, Some((2, 5))),
            ("Show Name (2019) - s02e05 - The Title.mkv", "Show Name", Some(2019), Some((2, 5))),
            ("show_name_2x05.avi", "show name", None, Some((2, 5))),
            ("Show Name S01E01E02.mkv", "Show Name", None, Some((1, 1))),
            ("Show Name - S01 E07.mkv", "Show Name", None, Some((1, 7))),
            ("Show Name (2019) {tvdb-1}/Season 02/S02E05.mkv", "Show Name", Some(2019), Some((2, 5))),
            ("Show Name/Season 2/05 - The Title.mkv", "Show Name", None, Some((2, 5))),
            ("Show Name/Season 2/Episode 5.mkv", "Show Name", None, Some((2, 5))),
            ("Show Name/Specials/S00E03.mkv", "Show Name", None, Some((0, 3))),
            ("[GRP] Show Name S03E10 [1080p].mkv", "Show Name", None, Some((3, 10))),
            ("A Movie (2010).mkv", "A Movie", Some(2010), None),
            ("A.Movie.2010.2160p.UHD.BluRay.x265.mkv", "A Movie", Some(2010), None),
            ("Blade Runner 2049 (2017) [1080p].mkv", "Blade Runner 2049", Some(2017), None),
            ("1917 (2019).mkv", "1917", Some(2019), None),
            ("Some Movie 1080p.mkv", "Some Movie", None, None),
            ("24 S01E02 1920x1080.mkv", "24", None, Some((1, 2))),
        ] {
            let claim = read(Path::new(path));
            assert_eq!((claim.title.as_str(), claim.year, claim.episode), (title, year, episode), "{path}");
        }
    }
}
