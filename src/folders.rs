//! Finds the episodes that are in both of two folders, such as two copies of a season. The
//! folders are only read.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

use crate::titles::{self, Claim};

/// How many folders deep videos are looked for: a show, its seasons, and a folder per episode.
const DEPTH: usize = 3;

/// The same episode in both folders.
#[derive(Clone, Debug, PartialEq)]
pub struct Pair {
    pub files: [PathBuf; 2],
    /// `S02E05`, or the date. `S02E05 (2)` when a folder has the episode twice.
    pub label: String,
}

/// What two folders have in common.
#[derive(Debug, Default, PartialEq)]
pub struct Matches {
    /// In the order of the episodes.
    pub pairs: Vec<Pair>,
    /// The videos in each folder that have no partner in the other one.
    pub alone: [Vec<PathBuf>; 2],
}

struct Video {
    path: PathBuf,
    claim: Claim,
    /// The title without spaces and capitals.
    title: String,
}

/// Whether the file's name ends in one of these.
pub fn is_kind(path: &Path, kinds: &[&str]) -> bool {
    path.extension().is_some_and(|e| kinds.contains(&e.to_string_lossy().to_lowercase().as_str()))
}

/// Reads both folders and pairs their videos. `kinds` are the file types that count.
pub fn compare(folders: &[PathBuf; 2], kinds: &[&str]) -> Result<Matches, String> {
    let read = |folder: &PathBuf| {
        let mut found = Vec::new();
        list(folder, kinds, DEPTH, &mut found)
            .map_err(|e| format!("The folder \"{}\" can't be read: {e}", name(folder)))?;
        Ok::<_, String>(found)
    };
    Ok(pair([read(&folders[0])?, read(&folders[1])?]))
}

/// The last part of a path, or all of it for a drive such as `D:\`.
pub fn name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

fn list(folder: &Path, kinds: &[&str], depth: usize, found: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        if name(&path).starts_with('.') || is_sample(&path) {
            continue;
        }
        let kind = entry.file_type()?;
        // A link can point to either.
        if kind.is_dir() || (kind.is_symlink() && path.is_dir()) {
            if depth > 0 {
                match list(&path, kinds, depth - 1, found) {
                    // Windows keeps some folders to itself, such as "System Volume Information".
                    Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {}
                    result => result?,
                }
            }
        } else if is_kind(&path, kinds) {
            found.push(path);
        }
    }
    Ok(())
}

/// Downloads often come with a short sample that has the episode's name too: `Sample` or
/// `show.s01e01-sample.mkv`.
fn is_sample(path: &Path) -> bool {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
    stem == "sample" || [".sample", "-sample", "_sample"].iter().any(|end| stem.ends_with(end))
}

fn pair(files: [Vec<PathBuf>; 2]) -> Matches {
    let sides = files.map(|files| {
        let mut videos: Vec<Video> = files
            .into_iter()
            .map(|path| {
                let claim = titles::read(&path);
                Video { title: titles::plain(&claim.title), claim, path }
            })
            .collect();
        videos.sort_by(|a, b| order(a).cmp(&order(b)));
        videos
    });
    let shows = sides.each_ref().map(|side| side.iter().map(|v| v.title.as_str()).collect::<HashSet<_>>());
    let mixed = sides.iter().any(|side| is_mixed(side));
    // Titles are often written differently, such as with "The" or "US", so they only matter
    // when a folder has several shows.
    let same_show = |a: &Video, b: &Video| {
        !mixed || a.title == b.title || !(shows[1].contains(a.title.as_str()) || shows[0].contains(b.title.as_str()))
    };
    let mut paired = [HashSet::new(), HashSet::new()];
    let mut pairs = Vec::new();
    let mut times = HashMap::new();
    // All of them, also when a folder has an episode twice.
    for (i, a) in sides[0].iter().enumerate() {
        for (j, b) in sides[1].iter().enumerate() {
            if a.path != b.path && same_episode(&a.claim, &b.claim) && same_show(a, b) {
                paired[0].insert(i);
                paired[1].insert(j);
                let code = a.claim.code().unwrap_or_default();
                let time = times.entry(code.clone()).or_insert(0);
                *time += 1;
                let label = if *time == 1 { code } else { format!("{code} ({time})") };
                pairs.push(Pair { files: [a.path.clone(), b.path.clone()], label });
            }
        }
    }
    let alone = [0, 1].map(|side| {
        let left = sides[side].iter().enumerate().filter(|(i, _)| !paired[side].contains(i));
        left.map(|(_, v)| v.path.clone()).collect()
    });
    Matches { pairs, alone }
}

fn order(video: &Video) -> impl Ord + '_ {
    let claim = &video.claim;
    (claim.episode, &claim.date, claim.until, &video.path)
}

/// A double episode also goes with either of its halves.
fn same_episode(a: &Claim, b: &Claim) -> bool {
    match (a.episode, b.episode) {
        (Some((s, first)), Some((t, other))) => {
            s == t && first <= b.until.unwrap_or(other) && other <= a.until.unwrap_or(first)
        }
        (None, None) => a.date.is_some() && a.date == b.date,
        _ => false,
    }
}

/// Whether an episode number is there for more than one show. The videos are in order.
fn is_mixed(videos: &[Video]) -> bool {
    videos.windows(2).any(|v| v[0].title != v[1].title && same_episode(&v[0].claim, &v[1].claim))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matched(a: &[&str], b: &[&str]) -> (Vec<String>, [usize; 2]) {
        let paths = |folder: &str, names: &[&str]| names.iter().map(|n| Path::new(folder).join(n)).collect();
        let matches = pair([paths("a", a), paths("b", b)]);
        let text = |p: &Pair| {
            let [a, b] = p.files.each_ref().map(|f| name(f));
            format!("{}: {a} + {b}", p.label)
        };
        (matches.pairs.iter().map(text).collect(), matches.alone.map(|a| a.len()))
    }

    #[test]
    fn only_episodes_in_both() {
        let (pairs, alone) = matched(
            &["Show S01E10.mkv", "Show S01E02.mkv", "Show S01E03.mkv", "Trailer.mkv"],
            &["show.us.1x02.720p.avi", "show.us.s01e10.720p.mp4", "show.us.s01e04.720p.mkv"],
        );
        assert_eq!(
            pairs,
            ["S01E02: Show S01E02.mkv + show.us.1x02.720p.avi", "S01E10: Show S01E10.mkv + show.us.s01e10.720p.mp4"]
        );
        assert_eq!(alone, [2, 1]);
    }

    #[test]
    fn doubles_copies_and_dates() {
        let (pairs, _) = matched(&["Show S01E01-E02.mkv"], &["Show S01E01.mkv", "Show S01E02.mkv", "Show S01E03.mkv"]);
        assert_eq!(pairs.len(), 2);
        let (pairs, _) = matched(&["Show S01E01 720p.mkv", "Show S01E01 1080p.mkv"], &["Show S01E01.mkv"]);
        assert_eq!(
            pairs,
            ["S01E01: Show S01E01 1080p.mkv + Show S01E01.mkv", "S01E01 (2): Show S01E01 720p.mkv + Show S01E01.mkv"]
        );
        let (pairs, _) = matched(&["Show 2026-12-24.mkv"], &["Show.24.12.2026.mkv", "Show.2026.12.23.mkv"]);
        assert_eq!(pairs, ["2026-12-24: Show 2026-12-24.mkv + Show.24.12.2026.mkv"]);
        // Movies and unclear names say nothing about an episode.
        assert_eq!(matched(&["abc.mkv", "A Movie (2010).mkv"], &["abc.mkv"]).0.len(), 0);
    }

    #[test]
    fn folders_with_several_shows() {
        let (pairs, alone) = matched(
            &["One S01E01.mkv", "Two S01E01.mkv", "Three S01E02.mkv"],
            &["One S01E01.avi", "Two S01E01.avi", "One S01E02.avi"],
        );
        assert_eq!(pairs, ["S01E01: One S01E01.mkv + One S01E01.avi", "S01E01 (2): Two S01E01.mkv + Two S01E01.avi"]);
        assert_eq!(alone, [1, 1]);
    }

    #[test]
    fn reads_folders() {
        let root = std::env::temp_dir().join(format!("mobe-match-folders-{}", std::process::id()));
        let folders = ["a", "b"].map(|f| root.join(f));
        for file in [
            "a/Show S01E01.mkv",
            "a/Show S01E01.srt",
            "a/.Show S01E02.mkv",
            "b/Show.S01E01.720p/show.s01e01.mkv",
            "b/Show.S01E01.720p/show.s01e01-sample.mkv",
            "b/Show.S01E01.720p/Sample/show.s01e01.mkv",
            "b/Season 1/02 - Title.mkv",
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        let matches = compare(&folders, &["mkv"]);
        let missing = compare(&[folders[0].clone(), root.join("c")], &["mkv"]);
        std::fs::remove_dir_all(&root).unwrap();
        let matches = matches.unwrap();
        assert_eq!(matches.pairs.len(), 1);
        assert_eq!(matches.pairs[0].files[1], folders[1].join("Show.S01E01.720p").join("show.s01e01.mkv"));
        assert_eq!(matches.alone, [vec![], vec![folders[1].join("Season 1").join("02 - Title.mkv")]]);
        assert!(missing.unwrap_err().starts_with("The folder \"c\" can't be read"));
    }
}
