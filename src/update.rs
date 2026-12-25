//! Keeps the app up to date: looks for a newer version on GitHub, downloads it and puts it
//! in the place of the running program. The new version is used from the next start.
//!
//! Only the program itself is replaced, not the mpv engine next to it. Windows doesn't allow
//! a running program to be overwritten, but it does allow it to be renamed, so the old
//! version gets another name and is removed at the next start.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eframe::egui;
use serde_json::Value;
use sha2::{Digest, Sha256};

const LATEST: &str = "https://api.github.com/repos/MoBeReal/mobe-match/releases/latest";
/// Updates come from here and nowhere else.
const DOWNLOADS: &str = "https://github.com/MoBeReal/mobe-match/releases/download/";
/// The program in a release. `.github/workflows/build.yml` uses the same name.
const FILE_NAME: &str = "mobe-match.exe";
/// Far more than the program needs.
const MAX_BYTES: u64 = 200 << 20;

/// Held while the program's file is being replaced.
static REPLACING: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    Idle,
    Checking,
    Newest,
    Downloading(String),
    /// This version is in place, for the next start.
    Ready(String),
    Failed(String),
}

/// A newer version than this one.
#[derive(Debug, PartialEq)]
struct Release {
    version: String,
    address: String,
    /// SHA-256, in hexadecimal.
    checksum: String,
}

pub struct Updater {
    program: PathBuf,
    state: Arc<Mutex<State>>,
}

impl Updater {
    /// `program` is where the running program is. It has to be asked for before an update,
    /// which renames that file.
    pub fn new(program: PathBuf) -> Self {
        Self { program, state: Arc::default() }
    }

    pub fn program(&self) -> &Path {
        &self.program
    }

    pub fn state(&self) -> State {
        lock(&self.state).clone()
    }

    /// Looks for a newer version and installs it, in the background.
    pub fn start(&self, ctx: &egui::Context) {
        {
            let mut state = lock(&self.state);
            if matches!(*state, State::Checking | State::Downloading(_) | State::Ready(_)) {
                return;
            }
            *state = State::Checking;
        }
        let (program, state, ctx) = (self.program.clone(), self.state.clone(), ctx.clone());
        std::thread::spawn(move || {
            let tell = |new: State| {
                *lock(&state) = new;
                ctx.request_repaint();
            };
            tell(update(&program, &tell).unwrap_or_else(State::Failed));
        });
    }

    /// Removes the version that was replaced the last time. It may still be closing.
    pub fn clean_up(&self) {
        let program = self.program.clone();
        std::thread::spawn(move || {
            for _ in 0..10 {
                if remove_old(&program) {
                    break;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        });
    }
}

fn update(program: &Path, tell: &dyn Fn(State)) -> Result<State, String> {
    #[allow(unused_mut)]
    let (mut latest, mut downloads) = (LATEST.to_owned(), DOWNLOADS.to_owned());
    // A stand-in for GitHub, to try updating out.
    #[cfg(debug_assertions)]
    if let Ok(address) = std::env::var("MOBE_MATCH_UPDATES") {
        (latest, downloads) = (format!("{address}/latest"), format!("{address}/download/"));
    }

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_global(Some(Duration::from_secs(15 * 60)))
        .user_agent("mobe-match")
        .build()
        .into();
    let info: Value = match agent.get(&latest).header("Accept", "application/vnd.github+json").call() {
        Ok(mut answer) => answer.body_mut().read_json().map_err(|_| "GitHub's answer can't be read.")?,
        Err(ureq::Error::StatusCode(404)) => return Err("No published version was found.".into()),
        Err(ureq::Error::StatusCode(403 | 429)) => return Err("GitHub is busy. Try again in an hour.".into()),
        Err(e) => return Err(format!("Looking for a new version didn't work: {e}")),
    };
    let Some(release) = newer(&info, env!("CARGO_PKG_VERSION"), &downloads)? else { return Ok(State::Newest) };

    tell(State::Downloading(release.version.clone()));
    let bytes = agent
        .get(&release.address)
        .call()
        .and_then(|mut answer| answer.body_mut().with_config().limit(MAX_BYTES).read_to_vec())
        .map_err(|e| format!("Downloading version {} didn't work: {e}", release.version))?;
    let checksum: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    if !checksum.eq_ignore_ascii_case(&release.checksum) {
        return Err("The new version was damaged on the way, so it wasn't installed.".into());
    }
    replace(program, &bytes).map_err(|e| format!("The new version can't be put in the app's folder: {e}"))?;
    Ok(State::Ready(release.version))
}

/// Reads GitHub's answer. `None` if the latest version isn't newer than `current`.
fn newer(info: &Value, current: &str, downloads: &str) -> Result<Option<Release>, String> {
    let tag = info["tag_name"].as_str().unwrap_or_default();
    let version = tag.strip_prefix('v').unwrap_or(tag);
    let latest = numbers(version).ok_or("The latest version on GitHub has no version number.")?;
    if numbers(current).is_some_and(|current| latest <= current) {
        return Ok(None);
    }
    let file = info["assets"].as_array().into_iter().flatten().find(|a| a["name"] == FILE_NAME);
    let file = file.ok_or_else(|| format!("Version {version} has no {FILE_NAME} to download."))?;
    let address = file["browser_download_url"].as_str().filter(|a| a.starts_with(downloads));
    let checksum = file["digest"].as_str().and_then(|d| d.strip_prefix("sha256:"));
    let (Some(address), Some(checksum)) = (address, checksum) else {
        return Err(format!("Version {version} can't be checked, so it wasn't installed."));
    };
    Ok(Some(Release { version: version.to_owned(), address: address.to_owned(), checksum: checksum.to_owned() }))
}

fn numbers(version: &str) -> Option<[u32; 3]> {
    let parts: Vec<u32> = version.split('.').map(|n| n.parse().ok()).collect::<Option<_>>()?;
    parts.try_into().ok()
}

/// The program's path with something added to the name.
fn beside(program: &Path, what: &str) -> PathBuf {
    let mut name = OsString::from(program);
    name.push(format!(".{what}-{}", std::process::id()));
    name.into()
}

/// Puts a new program in the place of the running one. If that fails, the old one stays.
fn replace(program: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let _replacing = lock(&REPLACING);
    let (new, old) = (beside(program, "new"), beside(program, "old"));
    let result = (|| {
        std::fs::write(&new, bytes)?;
        std::fs::set_permissions(&new, std::fs::metadata(program)?.permissions())?;
        std::fs::rename(program, &old)?;
        std::fs::rename(&new, program).inspect_err(|_| {
            let _ = std::fs::rename(&old, program);
        })
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    result
}

/// Removes what `replace` left behind. False if something is still in use.
fn remove_old(program: &Path) -> bool {
    let (Some(folder), Some(name)) = (program.parent(), program.file_name()) else { return true };
    let start = format!("{}.old-", name.to_string_lossy());
    let Ok(files) = std::fs::read_dir(folder) else { return true };
    let mut done = true;
    for file in files.flatten() {
        let name = file.file_name();
        let number = name.to_string_lossy().strip_prefix(&start).map(str::to_owned);
        if number.is_some_and(|n| n.parse::<u32>().is_ok()) {
            done &= std::fs::remove_file(file.path()).is_ok();
        }
    }
    done
}

/// What to start once the app has closed, if anything.
#[derive(Clone, Default)]
pub struct Restart(Arc<Mutex<Option<Start>>>);

struct Start {
    program: PathBuf,
    files: Vec<PathBuf>,
}

impl Restart {
    pub fn ask(&self, program: &Path, files: Vec<PathBuf>) {
        *lock(&self.0) = Some(Start { program: program.to_owned(), files });
    }
}

/// The last thing the app does: waits until the program's file is in place, so that closing
/// the window can't leave the folder without one, and starts it if that was asked.
pub fn finish(restart: &Restart) {
    let _replacing = lock(&REPLACING);
    if let Some(Start { program, files }) = lock(&restart.0).take() {
        let _ = Command::new(program).args(files).spawn();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(tag: &str, address: &str, digest: Value) -> Value {
        let other = serde_json::json!({ "name": "MoBeMatch-windows-x64.zip" });
        let file = serde_json::json!({ "name": FILE_NAME, "browser_download_url": address, "digest": digest });
        serde_json::json!({ "tag_name": tag, "assets": [other, file] })
    }

    #[test]
    fn only_newer_versions() {
        let address = format!("{DOWNLOADS}v0.10.0/{FILE_NAME}");
        let info = answer("v0.10.0", &address, "sha256:ab12".into());
        let release = newer(&info, "0.9.3", DOWNLOADS).unwrap().unwrap();
        assert_eq!(release, Release { version: "0.10.0".into(), address, checksum: "ab12".into() });
        assert_eq!(newer(&info, "0.10.0", DOWNLOADS), Ok(None));
        assert_eq!(newer(&info, "1.0.0", DOWNLOADS), Ok(None));
        assert!(newer(&answer("nightly", "", Value::Null), "0.1.0", DOWNLOADS).is_err());
    }

    #[test]
    fn nothing_that_cannot_be_trusted() {
        let address = format!("{DOWNLOADS}v2.0.0/{FILE_NAME}");
        assert!(newer(&answer("v2.0.0", &address, Value::Null), "0.1.0", DOWNLOADS).is_err());
        let elsewhere = answer("v2.0.0", "https://example.com/mobe-match.exe", "sha256:ab12".into());
        assert!(newer(&elsewhere, "0.1.0", DOWNLOADS).is_err());
        assert!(newer(&serde_json::json!({ "tag_name": "v2.0.0", "assets": [] }), "0.1.0", DOWNLOADS).is_err());
    }

    /// With a program that is running, which is what makes this hard on Windows.
    #[test]
    fn replaces_a_running_program() {
        let folder = std::env::temp_dir().join(format!("mobe-match-update-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let program = folder.join(FILE_NAME);
        let (source, args): (PathBuf, &[&str]) = if cfg!(windows) {
            (Path::new(&std::env::var_os("SystemRoot").unwrap()).join("System32/ping.exe"), &["-n", "60", "127.0.0.1"])
        } else {
            ("/bin/sleep".into(), &["60"])
        };
        std::fs::copy(source, &program).unwrap();
        let mut running = Command::new(&program).args(args).stdout(std::process::Stdio::null()).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(running.try_wait().unwrap().is_none(), "the stand-in program should be running");

        let replaced = replace(&program, b"new version");
        let content = std::fs::read(&program);
        running.kill().unwrap();
        running.wait().unwrap();
        replaced.unwrap();
        assert_eq!(content.unwrap(), b"new version");

        // Someone's own files are left alone.
        std::fs::write(folder.join("mobe-match.exe.old-copy"), b"mine").unwrap();
        assert!((0..20).any(|_| {
            std::thread::sleep(Duration::from_millis(100));
            remove_old(&program)
        }));
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
