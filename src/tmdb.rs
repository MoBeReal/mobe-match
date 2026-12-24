//! Asks The Movie Database (themoviedb.org) what an episode or a movie should be.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use image::RgbaImage;
use serde_json::Value;

use crate::titles::Claim;

/// The notice TMDB asks every app to show.
pub const NOTICE: &str = "This product uses the TMDB API but is not endorsed or certified by TMDB.";
pub const KEY_PAGE: &str = "https://www.themoviedb.org/settings/api";
/// Official pictures fetched for one episode or movie.
const PICTURES: usize = 5;
/// The same, for each episode of a whole season.
const SEASON_PICTURES: usize = 4;
/// Of a longer season, only the episodes around the expected one are looked at.
const SEASON_EPISODES: usize = 60;

/// A show or movie whose name fits.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub id: u64,
    pub name: String,
}

pub struct Official {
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
        if claim.title.is_empty() {
            return Err("The file's name doesn't say which show or movie it is.".into());
        }
        let series = claim.episode.is_some();
        let choices = self.search(claim, series)?;
        let chosen = pick.or_else(|| choices.first().cloned()).ok_or_else(|| {
            format!("TMDB has no {} called \"{}\".", if series { "show" } else { "movie" }, claim.title)
        })?;
        let mut official = match claim.episode {
            Some((season, episode)) => self.episode(&chosen, season, episode)?,
            None => self.movie(&chosen)?,
        };
        official.claim = claim.clone();
        official.choices = choices;
        Ok(official)
    }

    fn search(&self, claim: &Claim, series: bool) -> Result<Vec<Choice>, String> {
        let (page, year_name, name, date) = if series {
            ("/search/tv", "first_air_date_year", "name", "first_air_date")
        } else {
            ("/search/movie", "year", "title", "release_date")
        };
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
        let results = found["results"].as_array().cloned().unwrap_or_default();
        let mut choices: Vec<Choice> = results
            .iter()
            .take(10)
            .filter_map(|r| {
                let year = r[date].as_str().and_then(|d| d.get(..4)).unwrap_or_default();
                let name = r[name].as_str()?;
                let name = if year.is_empty() { name.to_owned() } else { format!("{name} ({year})") };
                Some(Choice { id: r["id"].as_u64()?, name })
            })
            .collect();
        // TMDB sorts by popularity; a show with exactly this name goes first.
        let plain =
            |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
        let wanted = plain(&claim.title);
        choices.sort_by_key(|c| plain(c.name.rsplit_once(" (").map_or(c.name.as_str(), |(n, _)| n)) != wanted);
        Ok(choices)
    }

    fn episode(&self, show: &Choice, season: u32, episode: u32) -> Result<Official, String> {
        let page = format!("/tv/{}/season/{season}/episode/{episode}", show.id);
        let info = self
            .get(&page, &[("append_to_response", "images")])?
            .ok_or_else(|| format!("TMDB has no season {season}, episode {episode} of {}.", show.name))?;
        Ok(self.official(show, &info, "name", "air_date", "still_path", "stills"))
    }

    fn movie(&self, movie: &Choice) -> Result<Official, String> {
        let info = self
            .get(&format!("/movie/{}", movie.id), &[("append_to_response", "images")])?
            .ok_or_else(|| format!("TMDB has no details about {}.", movie.name))?;
        Ok(self.official(movie, &info, "title", "release_date", "backdrop_path", "backdrops"))
    }

    fn official(&self, chosen: &Choice, info: &Value, name: &str, date: &str, main: &str, more: &str) -> Official {
        let text = |key: &str| info[key].as_str().unwrap_or_default().to_owned();
        let paths = picture_paths(&info[main], &info["images"][more]);
        Official {
            claim: Claim::default(),
            choices: Vec::new(),
            chosen: chosen.id,
            name: text(name),
            overview: text("overview"),
            minutes: info["runtime"].as_u64().filter(|m| *m > 0).map(|m| m as u32),
            date: text(date),
            // One that can't be fetched is simply not shown.
            pictures: paths.iter().take(PICTURES).filter_map(|p| self.picture(p)).collect(),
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
                    "/tv/8/season/2" => (
                        200,
                        br#"{"episodes":[
                        {"episode_number":6,"name":"Fuse","overview":"","still_path":"/d.png"},
                        {"episode_number":5,"name":"Switch","overview":"It goes dark.","still_path":"/a.png"},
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
                        br#"{"title":"Bulb","overview":"","runtime":0,"release_date":"2010-01-01",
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
        let claim = |title: &str, year, episode| Claim { title: title.into(), year, episode, until: None };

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
