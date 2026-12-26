# MoBe Match

A small Windows app, written in Rust, that puts two video files side by side to see whether
they are the same episode or movie, and which one is right. Made for sorting out wrongly
named downloads in a Plex library.

The two files can have any format, resolution and length. The app only reads them: it never
changes, moves or deletes a file.

## Download

Get the zip from the [latest release](https://github.com/MoBeReal/mobe-match/releases/latest),
unpack it anywhere, and start `mobe-match.exe`. Keep `libmpv-2.dll` next to it.

## Updates

When the app starts, it looks on GitHub for a newer version, downloads it in the background,
checks its checksum and puts it in the place of the old program. Then **Update** appears at the
top: click it to restart with the new version and the same files, or leave it, and the new
version is used the next time. The settings (⚙) can turn this off or check right away.

Only `mobe-match.exe` is replaced, also when you built it yourself. The mpv engine isn't
updated.

## Build and run (Windows)

1. Once: right-click `get-mpv.ps1` and choose **Run with PowerShell**. It downloads the mpv
   video engine, `libmpv-2.dll`, into this folder.
2. ```
   cargo run --release
   ```

The program is written to `target\release\mobe-match.exe`. To use it somewhere else, copy
`libmpv-2.dll` next to it. `mobe-match.exe "A.mkv" "B.mkv"` opens two files right away, or
two folders. A single folder is [checked by itself](#a-single-folder).

Close the app before you build it again, or Windows won't let the program be replaced.

## How to use it

Drop two files on the window at once, or one on each side. Files on the network work too.
Drop a file on a side that's in use to replace it. **Reset** (or Esc) closes both files, so
that they can be moved or replaced, and starts again.

To go through a season that you have twice, drop two folders instead, or click **Choose a
folder** on both sides. See [Two folders](#two-folders). For a season that you have only once, see
[A single folder](#a-single-folder).

| | |
|---|---|
| Slider, mouse wheel, arrow keys | Move both videos |
| Shift + wheel over a video, or **Move B** | Move one video against the other, if they start at different moments |
| **Align** | Line them up again, the way the app found |
| Click a video, or Space | Play or pause both |
| **Sound** A, B, Off | Which one you hear |
| **Subtitles**, or S | Subtitles on or off. The list under each video chooses which ones |
| Pin | Whether the window stays on top of other windows |

| Key | |
|---|---|
| ← → | 5 seconds (1 with Shift) |
| ↑ ↓ | 1 minute forward or back |
| Page Up, Page Down | 5 minutes back or forward |
| , . | One frame |
| N, P | The next or the previous episode of two folders |

Subtitles come from the video itself or from files next to it with the same name, also with
a language: `Name.srt`, `Name.en.srt`. Files in a `Subs` or `Subtitles` folder next to the
video are found too. A subtitle file can also be dropped on a video.

## Two folders

With a folder on each side, the app pairs the videos by the episode in their names, such as
`S01E01` or a date, and opens the first pair. **Previous** and **Next** go through the
episodes, and the list between them goes straight to one.

* Only episodes that are in both folders are opened. The others are counted as "skipped"; put
  the mouse on that to see which ones.
* Folders inside the two are searched too, up to three deep. Samples are left out.
* The show's title may be written differently. It only counts when a folder has several shows.
* A double episode is paired with each of its halves, and an episode that a folder has twice
  comes up twice.
* Another file dropped on one side takes the place of that one, and **Next** goes on from there.

### All episodes on one screen

**All episodes**, at the top, shows the whole season at once: a row for each episode, with the
pictures of A and B, the snapshots, what the checks found and the official picture next to each
other. The colour at the left of a row tells what came out. **One by one** goes back.

* The app goes through the episodes by itself, two at a time and first the ones you can see. It
  closes the files of a row when it's done with them. The line at the top counts what came out.
* Click a snapshot to see that moment large. Click a large picture to play both videos in the
  row, with the slider and its buttons under it. **Close videos** (or Esc) ends that.
* **Are they the right ones?** looks for the official pictures in all files, one episode after
  the other. **Right one?** does it for one row.
* **Open** shows an episode by itself. What was found out about it is kept.
* The window gets wider for this, and has a size of its own that is remembered. Make it as large
  as you like: the pictures grow with it.

## A single folder

For a season without a second copy: drop its folder, or click **Choose a folder**, and then click
**Check only this folder**. Each file is searched for the official pictures of the season, and gets
a row that says whether it is the episode in its name. A file named `S02E05` that holds another
episode gets, for example, "It looks like S02E07, not S02E05".

* It needs a [TMDB key](#the-tmdb-key), because the official pictures are all there is to go by.
* It begins by itself, two files at a time, and can take minutes for each episode on the network.
  You can go on using the app. **Stop** ends it and **Check the rest** goes on.
* "Can't tell" doesn't mean that the name is wrong: some official pictures aren't in the episode.
* Click a picture to play the video in its row. **Open** shows the episode by itself.
* Files whose names don't say which episode they are, such as extras, are counted as "skipped".
* Drop another folder on the right half to compare the two after all.

## What the app finds out by itself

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

## The TMDB key

TMDB is free for personal use but asks for a key. Make an account on themoviedb.org, ask for
an API key under Settings → API, and paste the "API Read Access Token" (or the shorter "API
Key") in the app's settings (⚙). It is kept in the app's settings file,
`%APPDATA%\MoBe Match\data\app.ron`, unencrypted, and is only sent to TMDB. Only the title,
year, TMDB number, season and episode are sent along, never the files.

This product uses the TMDB API but is not endorsed or certified by TMDB.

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

`cargo test` runs the tests. `.github/workflows/build.yml` builds and tests the app on
Windows for every push. To publish a new version, raise `version` in `Cargo.toml`: when that
reaches `main`, the release is made, and the app updates itself to it.

## License

MIT, see [LICENSE](LICENSE). The mpv engine is a separate file under the LGPL, from
[mpv-winbuild](https://github.com/zhongfly/mpv-winbuild).
