//! Asks The Movie Database (themoviedb.org) what an episode or a movie should be.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use image::RgbaImage;
use serde_json::Value;

use crate::titles::{Claim, plain};

/// The notice TMDB asks every app to show.
pub const NOTICE: &str = "This product uses the TMDB API but is not endorsed or certified by TMDB.";
pub const KEY_PAGE: &str = "https://www.themoviedb.org/settings/api";
/// Official pictures fetched for one episode or movie.
const PICTURES: usize = 5;
/// The same, for each episode of a whole season.
const SEASON_PICTURES: usize = 4;
/// Of a longer season, only the episodes around the expected one are looked at.
const SEASON_EPISODES: usize = 60;
/// How many seasons are looked through for a date.
const DATE_SEASONS: usize = 4;

/// A show or movie whose name fits.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub id: u64,
    pub name: String,
}

pub struct Official {
    /// What was looked up.
    pub asked: Claim,
    /// The same, with the season and the episode if only the date was known.
    pub claim: Claim,
    /// The shows or movies with a name like this, best first, and the one used.
    pub choices: Vec<Choice>,
    pub chosen: u64,
    /// The name of the episode or the movie.
    pub name: String,
    pub overview: String,
    pub minutes: Option<u32>,
    pub date: String,
    pub pictures: Vec<RgbaImage>,
}

impl Official {
    /// Whether they are the same episode or movie, however it was looked up.
    pub fn is_same(&self, other: &Official) -> bool {
        (self.chosen, self.claim.episode, self.claim.until) == (other.chosen, other.claim.episode, other.claim.until)
    }

    /// Together with the next episode in the same file.
    fn and(mut self, next: Official) -> Official {
        self.name = format!("{} / {}", self.name, next.name);
        let stories = [self.overview, next.overview];
        self.overview = stories.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
        self.minutes = self.minutes.zip(next.minutes).map(|(a, b)| a + b);
        self.pictures.extend(next.pictures);
        self
    }

    /// This one alone, to search a file for.
    pub fn part(&self) -> Part {
        Part {
            number: self.claim.episode.map_or(0, |e| e.1),
            name: self.name.clone(),
            overview: self.overview.clone(),
            pictures: self.pictures.clone(),
        }
    }
}

/// One episode of a season, with its pictures.
pub struct Part {
    pub number: u32,
    pub name: String,
    pub overview: String,
    pub pictures: Vec<RgbaImage>,
}

impl Part {
    /// Whether it's put together from other episodes, such as the best bits of a season.
    pub fn is_mixed(&self) -> bool {
        const NAMES: [&str; 6] = ["unseen bits", "best bits", "highlights", "compilation", "outtakes", "clip show"];
        const STORIES: [&str; 5] = ["unseen footage", "unseen bits", "best bits", "compilation of", "highlights from"];
        let has = |text: &str, words: &[&str]| {
            let text = text.to_lowercase();
            words.iter().any(|w| text.contains(w))
        };
        has(&self.name, &NAMES) || has(&self.overview, &STORIES)
    }
}

pub struct Client {
    key: String,
    api: String,
    pictures: String,
    agent: ureq::Agent,
}

impl Client {
    pub fn new(key: &str) -> Self {
        // A stand-in for TMDB, to try the app out without the internet.
        #[cfg(debug_assertions)]
        if let Ok(address) = std::env::var("MOBE_MATCH_TMDB") {
            return Self::with_addresses(key, &address, &address);
        }
        Self::with_addresses(key, "https://api.themoviedb.org/3", "https://image.tmdb.org/t/p")
    }

    fn with_addresses(key: &str, api: &str, pictures: &str) -> Self {
        let agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).build().into();
        Self { key: key.trim().to_owned(), api: api.to_owned(), pictures: pictures.to_owned(), agent }
    }

    /// Looks up what `claim` says. `pick` is one of the earlier choices; without it the best
    /// match is used.
    pub fn look_up(&self, claim: &Claim, pick: Option<Choice>) -> Result<Official, String> {
        if claim.is_empty() {
            return Err("The file's name doesn't say which show or movie it is.".into());
        }
        let series = claim.is_series();
        let kind = if series { "show" } else { "movie" };
        // A number in the name leaves no doubt, if TMDB knows it.
        let tagged = claim.tmdb.map(|id| self.by_number(id, series)).transpose()?.flatten();
        let mut choices = if claim.title.is_empty() { Vec::new() } else { self.search(claim, series)? };
        if let Some(tagged) = tagged {
            choices.retain(|c| c.id != tagged.id);
            choices.insert(0, tagged);
        }
        let chosen = pick.or_else(|| choices.first().cloned()).ok_or_else(|| match claim.tmdb {
            Some(id) if claim.title.is_empty() => format!("TMDB has no {kind} with the number {id}."),
            _ => format!("TMDB has no {kind} called \"{}\".", claim.title),
        })?;
        let mut found = claim.clone();
        if let (None, Some(date)) = (claim.episode, &claim.date) {
            let (season, first, last) = self.on_date(&chosen, date)?;
            (found.episode, found.until) = (Some((season, first)), (last > first).then_some(last));
        }
        let mut official = match found.episode {
            Some((season, first)) => self.episodes(&chosen, season, first, found.until.unwrap_or(first))?,
            None => self.movie(&chosen)?,
        };
        official.claim = found;
        official.asked = claim.clone();
        official.choices = choices;
        Ok(official)
    }

    /// The show or movie with this number.
    fn by_number(&self, id: u64, series: bool) -> Result<Option<Choice>, String> {
        let info = self.get(&format!("/{}/{id}", if series { "tv" } else { "movie" }), &[])?;
        Ok(info.and_then(|i| choice(&i, series)))
    }

    /// The season and the first and last episode that were first shown on a day.
    fn on_date(&self, show: &Choice, date: &str) -> Result<(u32, u32, u32), String> {
        let info = self
            .get(&format!("/tv/{}", show.id), &[])?
            .ok_or_else(|| format!("TMDB has no details about {}.", show.name))?;
        let mut seasons: Vec<(u32, &str)> = info["seasons"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| Some((s["season_number"].as_u64()? as u32, s["air_date"].as_str().unwrap_or_default())))
            .collect();
        // The last season that had started by then goes first, and specials go last. Dates
        // written like this can be compared as text.
        seasons.sort_by(|a, b| {
            let started = |s: &(u32, &str)| !s.1.is_empty() && s.1 <= date;
            (a.0 == 0)
                .cmp(&(b.0 == 0))
                .then(started(b).cmp(&started(a)))
                .then_with(|| if started(a) { b.1.cmp(a.1) } else { a.1.cmp(b.1) })
        });
        for (season, _) in seasons.into_iter().take(DATE_SEASONS) {
            let info = self.get(&format!("/tv/{}/season/{season}", show.id), &[])?.unwrap_or_default();
            let that_day = info["episodes"].as_array().into_iter().flatten().filter(|e| e["air_date"] == date);
            let mut numbers: Vec<u32> = that_day.filter_map(|e| Some(e["episode_number"].as_u64()? as u32)).collect();
            numbers.sort();
            if let (Some(first), Some(last)) = (numbers.first(), numbers.last()) {
                return Ok((season, *first, *last));
            }
        }
        Err(format!("TMDB has no episode of {} from {date}.", show.name))
    }

    fn search(&self, claim: &Claim, series: bool) -> Result<Vec<Choice>, String> {
        let (page, year_name) = if series { ("/search/tv", "first_air_date_year") } else { ("/search/movie", "year") };
        let year = claim.year.map(|y| y.to_string());
        let mut found = Value::Null;
        // The year in a file's name is sometimes wrong, so then without it.
        for year in [year.as_deref(), None] {
            let mut query = vec![("query", claim.title.as_str())];
            query.extend(year.map(|y| (year_name, y)));
            found = self.get(page, &query)?.ok_or("TMDB didn't answer the search.")?;
            if found["results"].as_array().is_some_and(|r| !r.is_empty()) {
                break;
            }
        }
        let results = found["results"].as_array().into_iter().flatten();
        let mut choices: Vec<Choice> = results.take(10).filter_map(|r| choice(r, series)).collect();
        // TMDB sorts by popularity; a show with exactly this name goes first.
        let wanted = plain(&claim.title);
        choices.sort_by_key(|c| plain(c.name.rsplit_once(" (").map_or(c.name.as_str(), |(n, _)| n)) != wanted);
        Ok(choices)
    }

    /// One episode, or all of those in one file taken together.
    fn episodes(&self, show: &Choice, season: u32, first: u32, last: u32) -> Result<Official, String> {
        let pictures = (PICTURES / (last - first + 1) as usize).max(1);
        let mut all: Option<Official> = None;
        for number in first..=last {
            let page = format!("/tv/{}/season/{season}/episode/{number}", show.id);
            let Some(info) = self.get(&page, &[("append_to_response", "images")])? else {
                if all.is_none() {
                    return Err(format!("TMDB has no season {season}, episode {number} of {}.", show.name));
                }
                // TMDB can have a double episode as one.
                break;
            };
            let next = self.official(show, &info, ["name", "air_date", "still_path", "stills"], pictures);
            all = Some(match all {
                None => next,
                Some(before) => before.and(next),
            });
        }
        all.ok_or_else(|| "There is no such episode.".into())
    }

    fn movie(&self, movie: &Choice) -> Result<Official, String> {
        let info = self
            .get(&format!("/movie/{}", movie.id), &[("append_to_response", "images")])?
            .ok_or_else(|| format!("TMDB has no details about {}.", movie.name))?;
        Ok(self.official(movie, &info, ["title", "release_date", "backdrop_path", "backdrops"], PICTURES))
    }

    /// `keys` are what TMDB calls the name, the date, the main picture and the others.
    fn official(&self, chosen: &Choice, info: &Value, keys: [&str; 4], pictures: usize) -> Official {
        let [name, date, main, more] = keys;
        let text = |key: &str| info[key].as_str().unwrap_or_default().to_owned();
        let paths = picture_paths(&info[main], &info["images"][more]);
        Official {
            asked: Claim::default(),
            claim: Claim::default(),
            choices: Vec::new(),
            chosen: chosen.id,
            name: text(name),
            overview: text("overview"),
            minutes: info["runtime"].as_u64().filter(|m| *m > 0).map(|m| m as u32),
            date: text(date),
            // One that can't be fetched is simply not shown.
            pictures: paths.iter().take(pictures).filter_map(|p| self.picture(p)).collect(),
        }
    }

    /// The episodes of a season with their pictures, to find out which one a file is.
    pub fn season(&self, show: u64, season: u32, around: u32, cancel: &AtomicBool) -> Result<Vec<Part>, String> {
        let page = format!("/tv/{show}/season/{season}");
        let info = self.get(&page, &[])?.ok_or_else(|| format!("TMDB has no season {season} of this show."))?;
        let mut list: Vec<(u32, &Value)> = info["episodes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| Some((e["episode_number"].as_u64()? as u32, e)))
            .collect();
        list.sort_by_key(|(number, _)| number.abs_diff(around));
        list.truncate(SEASON_EPISODES);
        list.sort_by_key(|(number, _)| *number);

        let part = |(number, info): (u32, &Value)| {
            // Without the list there is still the main picture.
            let images = self.get(&format!("{page}/episode/{number}/images"), &[]).ok().flatten().unwrap_or_default();
            let paths = picture_paths(&info["still_path"], &images["stills"]);
            let text = |key: &str| info[key].as_str().unwrap_or_default().to_owned();
            Part {
                number,
                name: text("name"),
                overview: text("overview"),
                pictures: paths.iter().take(SEASON_PICTURES).filter_map(|p| self.picture(p)).collect(),
            }
        };
        // A few at a time: one after the other would take long.
        let next = AtomicUsize::new(0);
        let work = || {
            let mut parts = Vec::new();
            while let Some(entry) = list.get(next.fetch_add(1, Ordering::Relaxed)) {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                parts.push(part(*entry));
            }
            parts
        };
        let mut parts: Vec<Part> = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..6).map(|_| scope.spawn(work)).collect();
            workers.into_iter().flat_map(|w| w.join().unwrap_or_default()).collect()
        });
        parts.sort_by_key(|p| p.number);
        Ok(parts)
    }

    fn picture(&self, path: &str) -> Option<RgbaImage> {
        let bytes =
            self.agent.get(format!("{}/w300{path}", self.pictures)).call().ok()?.body_mut().read_to_vec().ok()?;
        Some(image::load_from_memory(&bytes).ok()?.to_rgba8())
    }

    /// `None` when TMDB says there is no such thing.
    fn get(&self, page: &str, query: &[(&str, &str)]) -> Result<Option<Value>, String> {
        let mut request = self.agent.get(format!("{}{page}", self.api)).query_pairs(query.iter().copied());
        // TMDB gives out two: a long "read access token" and a short "API key".
        if self.key.len() > 40 {
            request = request.header("Authorization", format!("Bearer {}", self.key));
        } else {
            request = request.query("api_key", &self.key);
        }
        // The messages never hold the address, which can contain the key.
        match request.call() {
            Ok(mut answer) => {
                answer.body_mut().read_json().map(Some).map_err(|_| "TMDB's answer couldn't be read.".to_owned())
            }
            Err(ureq::Error::StatusCode(401)) => {
                Err("TMDB doesn't accept the key. Check it in the settings (⚙).".into())
            }
            Err(ureq::Error::StatusCode(404)) => Ok(None),
            Err(ureq::Error::StatusCode(429)) => Err("TMDB is busy. Try again in a moment.".into()),
            Err(ureq::Error::StatusCode(code)) => Err(format!("TMDB answered with error {code}.")),
            Err(_) => Err("TMDB can't be reached. Is there an internet connection?".into()),
        }
    }
}

/// A show or movie in TMDB's answer, with its year.
fn choice(info: &Value, series: bool) -> Option<Choice> {
    let (name, date) = if series { ("name", "first_air_date") } else { ("title", "release_date") };
    let year = info[date].as_str().and_then(|d| d.get(..4)).unwrap_or_default();
    let name = info[name].as_str()?;
    let name = if year.is_empty() { name.to_owned() } else { format!("{name} ({year})") };
    Some(Choice { id: info["id"].as_u64()?, name })
}

/// The main picture first, then the others.
fn picture_paths(main: &Value, more: &Value) -> Vec<String> {
    let mut paths: Vec<String> = main.as_str().map(str::to_owned).into_iter().collect();
    for picture in more.as_array().into_iter().flatten() {
        // Pictures with a language have a title drawn on them.
        if picture["iso_639_1"].is_null()
            && let Some(path) = picture["file_path"].as_str()
            && !paths.iter().any(|p| p == path)
        {
            paths.push(path.to_owned());
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    /// Answers like TMDB would, for one made-up show and movie.
    fn server() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                reader.read_line(&mut first).unwrap();
                let mut allowed = first.contains("api_key=short");
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    allowed |= line.to_lowercase().starts_with("authorization: bearer ");
                    if line.trim().is_empty() {
                        break;
                    }
                }
                let page = first.split(' ').nth(1).unwrap();
                let mut png = Vec::new();
                image::RgbaImage::from_pixel(4, 4, image::Rgba([9, 9, 9, 255]))
                    .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                    .unwrap();
                let (status, body) = match page.split('?').next().unwrap() {
                    p if p.starts_with("/w300/") => (200, png),
                    _ if !allowed => (401, b"{}".to_vec()),
                    "/search/tv" if page.contains("first_air_date_year=1999") => (200, br#"{"results":[]}"#.to_vec()),
                    "/search/tv" => (
                        200,
                        br#"{"results":[
                        {"id":7,"name":"The Lamp Aftershow","first_air_date":"2020-01-01"},
                        {"id":8,"name":"The Lamp","first_air_date":"2019-05-01"}]}"#
                            .to_vec(),
                    ),
                    "/tv/8/season/2/episode/5" => (
                        200,
                        br#"{"name":"Switch","overview":"It goes dark.","runtime":44,
                        "air_date":"2020-02-03","still_path":"/a.png","images":{"stills":[
                        {"file_path":"/a.png","iso_639_1":null},{"file_path":"/b.png","iso_639_1":null},
                        {"file_path":"/c.png","iso_639_1":"en"}]}}"#
                            .to_vec(),
                    ),
                    "/tv/8/season/2/episode/6" => (
                        200,
                        br#"{"name":"Fuse","overview":"It blows.","runtime":43,"air_date":"2020-02-03",
                        "still_path":"/d.png","images":{"stills":[]}}"#
                            .to_vec(),
                    ),
                    "/tv/8" => (
                        200,
                        br#"{"id":8,"name":"The Lamp","first_air_date":"2019-05-01","seasons":[
                        {"season_number":0,"air_date":"2019-01-01"},{"season_number":1,"air_date":"2019-05-01"},
                        {"season_number":2,"air_date":"2020-02-03"},{"season_number":3,"air_date":null}]}"#
                            .to_vec(),
                    ),
                    "/tv/8/season/1" => (
                        200,
                        br#"{"episodes":[{"episode_number":9,"name":"Wick","air_date":"2020-02-10"}]}"#.to_vec(),
                    ),
                    "/tv/8/season/2" => (
                        200,
                        br#"{"episodes":[
                        {"episode_number":6,"name":"Fuse","overview":"","still_path":"/d.png","air_date":"2020-02-03"},
                        {"episode_number":5,"air_date":"2020-02-03","name":"Switch","overview":"It goes dark.","still_path":"/a.png"},
                        {"episode_number":7,"name":"Unaired","overview":"","still_path":null}]}"#
                            .to_vec(),
                    ),
                    "/tv/8/season/2/episode/5/images" => (
                        200,
                        br#"{"stills":[{"file_path":"/a.png","iso_639_1":null},
                        {"file_path":"/b.png","iso_639_1":null}]}"#
                            .to_vec(),
                    ),
                    "/search/movie" => {
                        (200, br#"{"results":[{"id":3,"title":"Bulb","release_date":"2010-01-01"}]}"#.to_vec())
                    }
                    "/movie/3" => (
                        200,
                        br#"{"id":3,"title":"Bulb","overview":"","runtime":0,"release_date":"2010-01-01",
                        "backdrop_path":null,"images":{"backdrops":[]}}"#
                            .to_vec(),
                    ),
                    _ => (404, b"{}".to_vec()),
                };
                let head =
                    format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(&body).unwrap();
            }
        });
        address
    }

    #[test]
    fn episodes_movies_and_errors() {
        let address = server();
        let client = |key: &str| Client::with_addresses(key, &address, &address);
        let claim = |title: &str, year, episode| Claim { title: title.into(), year, episode, ..Claim::default() };

        for key in ["short", &"long".repeat(20)] {
            let found = client(key).look_up(&claim("the lamp", None, Some((2, 5))), None).unwrap();
            assert_eq!((found.chosen, found.name.as_str(), found.minutes), (8, "Switch", Some(44)));
            assert_eq!(found.choices[0].name, "The Lamp (2019)");
            assert_eq!(found.pictures.len(), 2);
        }
        // A wrong year doesn't stop it.
        assert_eq!(client("short").look_up(&claim("The Lamp", Some(1999), Some((2, 5))), None).unwrap().chosen, 8);
        let error = |key: &str, claim: Claim| client(key).look_up(&claim, None).err().unwrap();
        assert!(error("short", claim("The Lamp", None, Some((9, 9)))).contains("no season 9"));
        assert!(error("wrong", claim("The Lamp", None, Some((2, 5)))).contains("doesn't accept the key"));

        let movie = client("short").look_up(&claim("Bulb", Some(2010), None), None).unwrap();
        assert_eq!((movie.name.as_str(), movie.minutes, movie.pictures.len()), ("Bulb", None, 0));
    }

    #[test]
    fn episodes_made_of_others() {
        let mixed = |name: &str, overview: &str| {
            Part { number: 1, name: name.into(), overview: overview.into(), pictures: Vec::new() }.is_mixed()
        };
        assert!(mixed("The Unseen Bits (Series 2)", ""));
        assert!(mixed("Episode 9", "Highlights and unseen footage from the show."));
        assert!(!mixed("The Best of Both Worlds", "An unseen enemy attacks."));
        assert!(!mixed("Switch", "It goes dark."));
    }

    #[test]
    fn dates_doubles_and_numbers() {
        let address = server();
        let client = Client::with_addresses("short", &address, &address);
        let look_up = |path: &str| client.look_up(&crate::titles::read(std::path::Path::new(path)), None);

        let both = look_up("The Lamp S02E05-E06.mkv").unwrap();
        assert_eq!((both.name.as_str(), both.minutes, both.pictures.len()), ("Switch / Fuse", Some(87), 3));
        assert_eq!(both.overview, "It goes dark.\nIt blows.");
        // TMDB doesn't have the third.
        assert_eq!(look_up("The Lamp S02E05-E07.mkv").unwrap().minutes, Some(87));

        // Two episodes on one day, and one in the season before.
        let dated = look_up("The Lamp 2020-02-03.mkv").unwrap();
        assert_eq!((dated.claim.episode, dated.claim.until), (Some((2, 5)), Some(6)));
        assert_eq!(dated.asked.episode, None);
        let error = look_up("The Lamp 2020-02-04.mkv").err().unwrap();
        assert_eq!(error, "TMDB has no episode of The Lamp (2019) from 2020-02-04.");
        let show = Choice { id: 8, name: "The Lamp".into() };
        assert_eq!(client.on_date(&show, "2020-02-10"), Ok((1, 9, 9)));

        // The number counts, also when the title would find something else or nothing.
        let tagged = look_up("The Lamp Aftershow {tmdb-8} S02E05.mkv").unwrap();
        assert_eq!((tagged.chosen, tagged.choices.len()), (8, 2));
        assert_eq!(look_up("{tmdb-3}.mkv").unwrap().name, "Bulb");
        assert_eq!(look_up("{tmdb-4}.mkv").err().unwrap(), "TMDB has no movie with the number 4.");
        // A wrong number doesn't stop it.
        assert_eq!(look_up("The Lamp {tmdb-99} S02E05.mkv").unwrap().chosen, 8);
    }

    #[test]
    fn whole_season() {
        let address = server();
        let client = Client::with_addresses("short", &address, &address);
        let parts = client.season(8, 2, 5, &AtomicBool::new(false)).unwrap();
        // In order, also when a list of pictures is missing or an episode has none.
        let found: Vec<_> = parts.iter().map(|p| (p.number, p.name.as_str(), p.pictures.len())).collect();
        assert_eq!(found, [(5, "Switch", 2), (6, "Fuse", 1), (7, "Unaired", 0)]);
        assert!(client.season(8, 9, 1, &AtomicBool::new(false)).is_err());
    }
}
