# MoBe Match

A Windows app that puts two video files side by side to see whether they are the same episode or movie, and which one is right. Made for sorting out wrongly named files in a Plex library. It only reads your files: it never changes, moves or deletes them.

![Two copies of an episode side by side in MoBe Match, with the verdict "Same video"](https://raw.githubusercontent.com/MoBeReal/mobe-match/main/docs/screenshot.png)

## Download

Get the latest `MoBeMatch-…-windows-x64.zip` from [Releases](https://github.com/MoBeReal/mobe-match/releases), unzip it and run `mobe-match.exe`. Keep `libmpv-2.dll` next to it. Windows may warn about an unknown publisher the first time, because the program isn't digitally signed: choose **More info**, then **Run anyway**.

## How to use it

- **Two files:** drop them on the window, or one on each side. They can have any format, resolution or length, and can be on the network.
- **Two folders:** drop a folder on each side for a season you have twice. Episodes are paired by the number or date in their names. **All episodes** shows the whole season on one screen.
- **One folder:** drop it and click **Check only this folder**. Each file gets a row that says whether it's the episode in its name. This needs a [TMDB key](#the-tmdb-key).

**Reset** (or Esc) closes the files, so that they can be moved or replaced.

## What it finds out

- **Same video or not**, by sound, and by pictures when the languages differ. It lines the two up, so they play together.
- **Which episode a file really is:** **Is it the right one?** looks for the official pictures of the season in the file, and says for example "A looks like S02E07, not S02E05". This can take minutes over a network.
- **The official title, story, length and pictures** from TMDB, read from names such as `S02E05`, `2x05`, `S02E05-E06`, `Show 2026-12-24` or `{tmdb-1234}`. **Change** looks up something else.

The answers are strong hints, not proof. "Can't tell" doesn't mean that a name is wrong: some official pictures aren't in the episode at all.

## Controls

| Input | Action |
|---|---|
| Slider, mouse wheel | Move both videos |
| ← → | 5 seconds (1 with Shift) |
| ↑ ↓ | 1 minute forward or back |
| Page Up, Page Down | 5 minutes back or forward |
| , . | One frame |
| Click a video, or Space | Play or pause both |
| Shift + wheel over a video, or **Move B** | Move one video against the other; **Align** lines them up again |
| **Sound** A, B, Off | Which one you hear |
| **Subtitles**, or S | Subtitles on or off. You can also drop a subtitle file on a video |
| N, P | Next or previous episode of two folders |

## The TMDB key

TMDB is free for personal use but asks for a key. Make an account on [themoviedb.org](https://www.themoviedb.org), ask for one under Settings → API, and paste the "API Read Access Token" or the "API Key" in the app's settings (⚙).

This product uses the TMDB API but is not endorsed or certified by TMDB.

## Updates

When the app starts, it downloads a newer version from GitHub in the background and checks it. Click **Update** to restart with it, or it's used the next time. The settings (⚙) can turn this off.

## Your data

Settings are in `%APPDATA%\MoBe Match\data\app.ron`, with the TMDB key unencrypted. TMDB gets the key and the title, year, TMDB number, season and episode, never your files.

## Build

Install [Rust](https://rustup.rs). Once, right-click `get-mpv.ps1` and choose **Run with PowerShell** to download the video engine. Then:

```
cargo run --release
```

See [DEVELOPING.md](https://github.com/MoBeReal/mobe-match/blob/main/docs/DEVELOPING.md) for how matching works, the code and releases.

## License

[MIT](https://github.com/MoBeReal/mobe-match/blob/main/LICENSE). The mpv engine is a separate file under the LGPL, from [mpv-winbuild](https://github.com/zhongfly/mpv-winbuild).
