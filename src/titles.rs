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
    /// The last episode in a file that holds more than one: 2 for `S01E01E02`.
    pub until: Option<u32>,
    /// The day it was first shown, as `2026-12-24`, for shows that are named by date.
    pub date: Option<String>,
    /// The number of the show or movie on TMDB, from a tag such as `{tmdb-1234}`.
    pub tmdb: Option<u64>,
}

impl Claim {
    /// Whether it says nothing about which show or movie it is.
    pub fn is_empty(&self) -> bool {
        self.title.is_empty() && self.tmdb.is_none()
    }

    /// Whether it's an episode of a show, not a movie.
    pub fn is_series(&self) -> bool {
        self.episode.is_some() || self.date.is_some()
    }

    /// `S02E05`, `S02E05-E06`, or the date. `None` for a movie.
    pub fn code(&self) -> Option<String> {
        let Some((season, episode)) = self.episode else { return self.date.clone() };
        let until = self.until.map(|u| format!("-E{u:02}")).unwrap_or_default();
        Some(format!("S{season:02}E{episode:02}{until}"))
    }

    /// Whether the name says that this episode is in the file.
    pub fn holds(&self, number: u32) -> bool {
        self.episode.is_some_and(|(_, first)| (first..=self.until.unwrap_or(first)).contains(&number))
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
    let (name, tag) = take_tag(&path.file_stem().unwrap_or_default().to_string_lossy());
    let folders: Vec<Folder> = path
        .ancestors()
        .skip(1)
        .filter_map(|p| Some(Folder::read(&p.file_name()?.to_string_lossy())))
        .take(3)
        .collect();
    let mut claim = read_name(&split(&name), &folders[..folders.len().min(2)]);
    claim.tmdb = tag.or_else(|| {
        // A movie is right inside its folder, and an episode can be in one for its season. In
        // a folder of something else, the file's own name counts.
        let near = if claim.is_series() { folders.len() } else { folders.len().min(1) };
        let same_year = |f: &Folder| f.year.is_none() || claim.year.is_none() || f.year == claim.year;
        folders[..near]
            .iter()
            .find(|f| f.tmdb.is_some() && plain(&f.title) == plain(&claim.title) && same_year(f))?
            .tmdb
    });
    claim
}

/// What a folder's name says.
struct Folder {
    /// Set if it's the folder of a season.
    season: Option<u32>,
    title: String,
    year: Option<u32>,
    tmdb: Option<u64>,
}

impl Folder {
    fn read(name: &str) -> Self {
        let (name, tmdb) = take_tag(name);
        let words = split(&name);
        let end = find_episode(&words).map(|e| e.at).or(find_date(&words).map(|d| d.0)).unwrap_or(words.len());
        let (title, year) = title_and_year(&words[..end]);
        Self { season: season_folder(&name), title, year, tmdb }
    }
}

fn read_name(words: &[String], folders: &[Folder]) -> Claim {
    // "S02E05.mkv" in "Show (2019)\Season 02".
    let show = |before: &[String]| {
        let (title, year) = title_and_year(before);
        let folder = folders.iter().find(|f| f.season.is_none() && !f.title.is_empty());
        folder.filter(|_| title.is_empty()).map_or((title, year), |f| (f.title.clone(), f.year))
    };
    if let Some(Numbers { at, season, episode, until }) = find_episode(words) {
        let (title, year) = show(&words[..at]);
        return Claim { title, year, episode: Some((season, episode)), until, ..Claim::default() };
    }
    if let Some((at, date)) = find_date(words) {
        let (title, year) = show(&words[..at]);
        return Claim { title, year, date: Some(date), ..Claim::default() };
    }
    // "05 - Title.mkv" or "Episode 5.mkv" in "Show\Season 2".
    if let [Folder { season: Some(season), .. }, show, ..] = folders {
        let number = match words.first().map(|w| w.to_lowercase()) {
            Some(w) if w == "episode" || w == "ep" || w == "e" => words.get(1),
            _ => words.first(),
        };
        if let Some(episode) = number.and_then(|w| w.trim_start_matches(['e', 'E']).parse().ok()).filter(|e| *e < 1000)
        {
            let (title, year) = (show.title.clone(), show.year);
            return Claim { title, year, episode: Some((*season, episode)), ..Claim::default() };
        }
    }
    let (title, year) = title_and_year(words);
    Claim { title, year, ..Claim::default() }
}

/// Only the letters and digits, to compare titles that are written differently.
pub fn plain(title: &str) -> String {
    title.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Takes a tag such as `{tmdb-1234}`, `[tmdbid-1234]` or `tmdb=1234` out of a name.
fn take_tag(name: &str) -> (String, Option<u64>) {
    // Only ASCII letters change, so the places stay the same.
    let lower = name.to_ascii_lowercase();
    for (at, _) in lower.match_indices("tmdb") {
        if lower[..at].ends_with(char::is_alphanumeric) {
            continue;
        }
        let rest = &lower[at + 4..];
        let rest = rest.strip_prefix("id").unwrap_or(rest);
        let rest = rest.strip_prefix(['-', '=', ':', '_', ' ']).unwrap_or(rest);
        let (number, rest) = rest.split_at(digits(rest));
        if let Ok(number) = number.parse()
            && !rest.starts_with(char::is_alphanumeric)
        {
            return (format!("{} {}", &name[..at], &name[name.len() - rest.len()..]), Some(number));
        }
    }
    (name.to_owned(), None)
}

/// Splits at spaces, dots, underscores and brackets. Tags in square or curly brackets, such
/// as `[1080p]` or `{tvdb-1234}`, are left out.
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
            '–' | '—' => plain.push('-'),
            _ => plain.push(c),
        }
    }
    plain.split_whitespace().map(str::to_owned).collect()
}

/// The season and the episodes in a name.
struct Numbers {
    /// Which word they start in.
    at: usize,
    season: u32,
    episode: u32,
    until: Option<u32>,
}

/// `S02E05`, `s2e5`, `S02 E05` or `2x05`, and the episodes after it, such as `S02E05-E06`.
fn find_episode(words: &[String]) -> Option<Numbers> {
    for at in 0..words.len() {
        let text = words[at..].join(" ").to_lowercase();
        // "Show-S02E05" keeps what's before the dash out of the way.
        let dashes = words[at].to_lowercase().match_indices('-').map(|(i, _)| i + 1).collect::<Vec<_>>();
        for start in [0].into_iter().chain(dashes) {
            if let Some((season, episode, rest)) = first_episode(&text[start..]) {
                return Some(Numbers { at, season, episode, until: last_episode(rest, season, episode) });
            }
        }
    }
    None
}

/// The season and the episode that `text` starts with, and what comes after them.
fn first_episode(text: &str) -> Option<(u32, u32, &str)> {
    if let Some(rest) = text.strip_prefix('s') {
        let (season, rest) = number(rest)?;
        let (episode, rest) = number(rest.trim_start().strip_prefix('e')?)?;
        return Some((season, episode, rest));
    }
    let (season, rest) = text.split_once('x')?;
    let (count, length) = (digits(rest), season.len());
    // Not "1920x1080".
    if !(1..=2).contains(&length) || !(2..=3).contains(&count) || !ends(&rest[count..]) {
        return None;
    }
    Some((season.parse().ok()?, rest[..count].parse().ok()?, &rest[count..]))
}

/// The last episode, from what comes after the first: `E06`, `-E06`, `-06`, `-S02E06`,
/// ` & E06` or, after `2x05`, `-2x06`.
fn last_episode(mut rest: &str, season: u32, first: u32) -> Option<u32> {
    let mut last = first;
    loop {
        let spaced = rest.trim_start();
        let joined = spaced.trim_start_matches(['-', '+', '&']);
        let next = joined.trim_start();
        // A number without a letter only right after a dash: "S02E05 - 24 Hours" is a title.
        let bare = rest.len() == spaced.len() && spaced.len() == joined.len() + 1 && joined.len() == next.len();
        let found = match first_episode(next) {
            Some((s, episode, after)) if s == season => Some((episode, after)),
            Some(_) => None,
            None if bare => number(next.strip_prefix('e').unwrap_or(next)),
            None => next.strip_prefix('e').and_then(number),
        };
        match found {
            // Not the start of something else, such as "-1080p".
            Some((episode, after))
                if (ends(after) || after.starts_with('e')) && episode > last && episode <= first + 10 =>
            {
                (last, rest) = (episode, after);
            }
            _ => return (last > first).then_some(last),
        }
    }
}

/// How many digits it starts with.
fn digits(text: &str) -> usize {
    text.bytes().take_while(u8::is_ascii_digit).count()
}

/// The number it starts with, and the rest.
fn number(text: &str) -> Option<(u32, &str)> {
    let (number, rest) = text.split_at(digits(text));
    Some((number.parse().ok()?, rest))
}

/// Whether a number that has `rest` after it stands on its own.
fn ends(rest: &str) -> bool {
    rest.is_empty() || rest.starts_with([' ', '-', '+', '&'])
}

/// The day in a name such as `2026-12-24`, `2026.12.24`, `24-12-2026` or `20261224`, and which
/// word it starts in.
fn find_date(words: &[String]) -> Option<(usize, String)> {
    for (at, word) in words.iter().enumerate() {
        let parts: Vec<&str> = word.split('-').collect();
        if let Some(date) = parts.windows(3).find_map(|p| day([p[0], p[1], p[2]])) {
            return Some((at, date));
        }
        if word.len() == 8
            && digits(word) == 8
            && let Some(date) = day([&word[..4], &word[4..6], &word[6..]])
        {
            return Some((at, date));
        }
        // Loose numbers can be something else, such as "2010 5.1", so they have to be complete.
        if let [a, b, c, ..] = &words[at..]
            && b.len() == 2
            && a.len() + c.len() == 6
            && let Some(date) = day([a, b, c])
        {
            return Some((at, date));
        }
    }
    None
}

/// Year, month and day, or the other way around, as `2026-12-24`.
fn day(parts: [&str; 3]) -> Option<String> {
    if !parts.iter().all(|p| !p.is_empty() && digits(p) == p.len()) {
        return None;
    }
    let [a, b, c] = parts.map(|p| p.parse::<u32>().unwrap_or(u32::MAX));
    let valid = |year: u32, month: u32, day: u32| {
        let days = match month {
            2 => 29,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
        ((1930..2100).contains(&year) && (1..=12).contains(&month) && (1..=days).contains(&day))
            .then(|| format!("{year}-{month:02}-{day:02}"))
    };
    match parts.map(str::len) {
        [4, 1..=2, 1..=2] => valid(a, b, c),
        // The day first, like Plex. The month first only when it can't be anything else.
        [1..=2, 1..=2, 4] => valid(c, b, a).or_else(|| valid(c, a, b)),
        _ => None,
    }
}

/// What someone typed as the episode: `5`, `5-6`, or a date. The episode, the last one and the date.
pub fn typed(text: &str) -> (Option<u32>, Option<u32>, Option<String>) {
    if let Some((_, date)) = find_date(&split(text)) {
        return (None, None, Some(date));
    }
    let Some((first, rest)) = number(text.trim().trim_start_matches(['e', 'E'])) else { return (None, None, None) };
    (Some(first), last_episode(&rest.to_lowercase(), 0, first), None)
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
            ("Show Name – s02e17-e18 – Info.mkv", "Show Name", None, Some((2, 17))),
        ] {
            let claim = read(Path::new(path));
            assert_eq!((claim.title.as_str(), claim.year, claim.episode), (title, year, episode), "{path}");
        }
    }

    #[test]
    fn more_than_one_episode() {
        for (name, until) in [
            ("Show S01E01E02.mkv", Some(2)),
            ("Show.S01E01-E03.1080p.mkv", Some(3)),
            ("Show S01E01-02.mkv", Some(2)),
            ("Show s01e01e02e03.mkv", Some(3)),
            ("Show-S01E01-E02.mkv", Some(2)),
            ("Show S01E01.mkv", None),
            ("Show S01E01-1080p.mkv", None),
            ("Show S01E05-GRP.mkv", None),
            ("Show S01E05-extended.mkv", None),
            ("Show S01E05-2.mkv", None),
            ("Show 1x05.mkv", None),
            ("Show S02E05-S02E06.mkv", Some(6)),
            ("Show S02E05 - E06 - Title.mkv", Some(6)),
            ("Show.S02E05.E06.720p.mkv", Some(6)),
            ("Show S02E05+E06.mkv", Some(6)),
            ("Show S02E05 & E06.mkv", Some(6)),
            ("Show S02 E05-E06.mkv", Some(6)),
            ("Show 2x05-06.mkv", Some(6)),
            ("Show 2x05-2x06.mkv", Some(6)),
            ("Show S02E05 - 06 Hours.mkv", None),
            ("Show S02E05-S03E06.mkv", None),
            ("Show S02E05-10bit.mkv", None),
            ("Show S02E05 Extras.mkv", None),
        ] {
            assert_eq!(read(Path::new(name)).until, until, "{name}");
        }
        let claim = read(Path::new("Show S01E01E02.mkv"));
        assert_eq!([1, 2, 3].map(|n| claim.holds(n)), [true, true, false]);
        assert_eq!(claim.code().unwrap(), "S01E01-E02");
        let claim = read(Path::new("Show S02E05-S02E06.mkv"));
        assert_eq!((claim.title.as_str(), claim.episode), ("Show", Some((2, 5))));
    }

    #[test]
    fn dates() {
        for (path, title, year, date) in [
            ("Show Name - 2026-12-24 - Guest.mkv", "Show Name", None, Some("2026-12-24")),
            ("Show Name – 15-11-2011 – Info.mkv", "Show Name", None, Some("2011-11-15")),
            ("Show.Name.2026.12.24.Some.Guest.1080p.WEB.h264-GRP.mkv", "Show Name", None, Some("2026-12-24")),
            ("Show Name (2015) 2026 02 03.mkv", "Show Name", Some(2015), Some("2026-02-03")),
            ("Show Name 12-24-2026.mkv", "Show Name", None, Some("2026-12-24")),
            ("show_name_20261224.mkv", "show name", None, Some("2026-12-24")),
            ("Show Name (2015)/Season 2026/2026-12-24.mkv", "Show Name", Some(2015), Some("2026-12-24")),
            ("A Movie 2010 5.1 1080p.mkv", "A Movie", Some(2010), None),
            ("A Movie (2010) 1080p.mkv", "A Movie", Some(2010), None),
            ("Show 2026-13-40.mkv", "Show 2026-13-40", None, None),
        ] {
            let claim = read(Path::new(path));
            assert_eq!((claim.title.as_str(), claim.year, claim.date.as_deref()), (title, year, date), "{path}");
            assert_eq!(claim.episode, None, "{path}");
        }
        // With both, the numbers count.
        let claim = read(Path::new("Show S02E05 2026-12-24.mkv"));
        assert_eq!((claim.episode, claim.date), (Some((2, 5)), None));
    }

    #[test]
    fn tmdb_numbers() {
        for (path, title, tmdb) in [
            ("A Movie (2010) {tmdb-55}.mkv", "A Movie", Some(55)),
            ("A Movie (2010) [tmdbid-55].mkv", "A Movie", Some(55)),
            ("A Movie (2010) (tmdb=55).mkv", "A Movie", Some(55)),
            ("A.Movie.2010.tmdb-55.1080p.mkv", "A Movie", Some(55)),
            ("{tmdb-55}.mkv", "", Some(55)),
            ("A Movie (2010) {tmdb-55}/A.Movie.2010.1080p.mkv", "A Movie", Some(55)),
            ("A Movie (2010) {tmdb-55}/A.Movie.1995.mkv", "A Movie", None),
            ("A Movie (2010) {tmdb-55}/Another Movie (2010).mkv", "Another Movie", None),
            ("The Show (2019) {tmdb-8}/Season 02/S02E05.mkv", "The Show", Some(8)),
            ("The Show {tmdb-8}/Season 02/the.show.s02e05/the.show.s02e05.mkv", "the show", Some(8)),
            ("The Show {tmdb-8}/Season 02/05 - Title.mkv", "The Show", Some(8)),
            ("The Show {tmdb-8}/The Show 2026-12-24.mkv", "The Show", Some(8)),
            ("The Show {tmdb-8}/Season 02/Other S02E05.mkv", "Other", None),
            ("The Show {tvdb-8}/Season 02/The Show S02E05.mkv", "The Show", None),
        ] {
            let claim = read(Path::new(path));
            assert_eq!((claim.title.as_str(), claim.tmdb), (title, tmdb), "{path}");
        }
    }

    #[test]
    fn typed_episodes() {
        assert_eq!(typed(" 5 "), (Some(5), None, None));
        assert_eq!(typed("5-6"), (Some(5), Some(6), None));
        assert_eq!(typed("E05-E06"), (Some(5), Some(6), None));
        assert_eq!(typed("2026-12-24"), (None, None, Some("2026-12-24".into())));
        assert_eq!(typed(""), (None, None, None));
    }
}
