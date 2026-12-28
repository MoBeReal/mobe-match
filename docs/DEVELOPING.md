# Developing MoBe Match

- `cargo run --release` builds and starts the app. It needs `libmpv-2.dll` in the project folder: `get-mpv.ps1` downloads it. Close the app first, or Windows won't let the program be replaced.
- `cargo test` runs the tests.
- `mobe-match.exe "A.mkv" "B.mkv"` opens two files, or two folders.

## How matching works

* **The sound.** Short pieces of A are looked up in B. This works across formats, volumes and
  resolutions, and also tells how many seconds later one copy starts, so the slider keeps
  them together. It needs the same language in both files. See `src/sound.rs`.
* **The pictures.** When the sound isn't the same, frames of A are looked up in B. That way two
  copies in different languages are recognized as the same video, and lined up too. Another
  resolution, black bars, a logo or a cut-off edge don't matter much. It takes a few hundred
  frames, so half a minute or more, and longer over a slow network. Shows where every episode
  has the same few views, such as talk shows, may get "can't tell". See `src/compare.rs`.
* **The lengths.** They are shown in orange when they are far apart or far from the official one.
* **Snapshots.** Six moments of each file, taken at the same places. Click one to go there.
* **The official episode.** The show, season and episode are read from each file's name and
  folders and looked up on [TMDB](https://www.themoviedb.org), which gives the title, the
  story, the length and pictures. Besides `S02E05` and `2x05` it understands:
  * a double episode, such as `S02E05-E06`, `S02E05-06` or `2x05-2x06`: both are looked up and
    their lengths added;
  * a show named by date, such as `Show 2026-12-24` or `Show 24.12.2026` (the day first, like
    Plex): the episode that was first shown on that day;
  * a TMDB number, such as `{tmdb-1234}` or `[tmdbid-1234]`, in the name of the file or of the
    show's or movie's folder: exactly that show or movie, whatever the title.

  If the two names say different things, **A** and **B** switch
  between them. ◀ ▶ go through the episodes, and **Change** looks up something else, also a
  double episode (`5-6`) or a date.
* **Which episode a file really is.** **Is it the right one?** works with one file or two. It
  goes through each file for frames that look like the official pictures of the whole season,
  and says "A looks right" or, for example, "A looks like S02E07, not S02E05". First only the
  keyframes, and unless that finds the expected episode, a frame every two seconds or so, which can take minutes
  for a big file on the network. See `src/identify.rs`.

  When A and B are the same video, what is found in one counts for both: as soon as one is
  recognized, the other is only looked at around the same moment, which takes seconds. An
  episode with the best bits of a season has pictures that are in other episodes too, so
  finding those doesn't count against the name.

  The answer is a strong hint, not proof. The app says "can't tell" when no picture is found,
  because some official pictures aren't in the episode at all, and "may be" when pictures of
  several episodes are found or only at the start or the end, where recaps and previews are.
  The best frame is shown next to the official picture, so you can judge.

### Two folders

* Only episodes that are in both folders are opened. The others are counted as "skipped"; put
  the mouse on that to see which ones.
* Folders inside the two are searched too, up to three deep. Samples are left out.
* The show's title may be written differently. It only counts when a folder has several shows.
* A double episode is paired with each of its halves, and an episode that a folder has twice
  comes up twice.
* Another file dropped on one side takes the place of that one, and **Next** goes on from there.

## Code

* `src/app.rs` is what the app does and `src/app/view.rs` is what the window shows.
* `src/app/comparison.rs` is everything about two files that are compared, and `src/app/season.rs`
  is the screen with all episodes of one or two folders.
* `src/mpv.rs` is the bridge to the mpv engine: the players, the still pictures and the sound.
* `src/sound.rs` compares the sound of the two files and `src/compare.rs` their pictures.
* `src/picture.rs` tells how much two pictures look alike.
* `src/identify.rs` decides which episode a file is from the pictures found in it.
* `src/folders.rs` finds the episodes of a folder and pairs those of two.
* `src/titles.rs` reads the names and `src/tmdb.rs` asks TMDB.
* `src/update.rs` looks for new versions and installs them.
* `src/theme.rs` and `src/widgets.rs` are the look, shared with MoBe Twins and MoBe Bookmarks.
* `assets/draw_icon.py` draws the icon (`pip install cairocffi`, then
  `python assets/draw_icon.py assets`).
* `src/system.rs` is what the app asks of Windows itself.

## Releases

Set the version in `Cargo.toml`, run `cargo build` and commit. When that reaches `main`, GitHub makes the release, and the app updates itself to it. Only `mobe-match.exe` is replaced, not the mpv engine.
