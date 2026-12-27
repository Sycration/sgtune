//! Song, settings and recovery file locations.

use crate::music::Song;
use std::path::{Path, PathBuf};
use std::{env, fs, io};

pub const EXT: &str = "sgtune";

pub fn home() -> PathBuf {
    if cfg!(test) {
        // Tests must not touch the files of the user.
        return env::temp_dir().join(format!("sgtune-test-{}", std::process::id()));
    }
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    env::var_os(var).map(PathBuf::from).unwrap_or_else(|| ".".into())
}

pub fn songs_dir() -> PathBuf {
    let music = home().join("Music");
    if music.is_dir() { music.join("sgtune") } else { home().join("sgtune") }
}

fn state_dir() -> PathBuf {
    if cfg!(test) {
        home().join("state")
    } else if cfg!(windows) {
        env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(home).join("sgtune")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Application Support/sgtune")
    } else {
        let dir = env::var_os("XDG_STATE_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
        dir.unwrap_or_else(|| home().join(".local/state")).join("sgtune")
    }
}

/// Written through a temporary file, so an interrupted save cannot damage the old version.
pub fn write(path: &Path, text: &str) -> io::Result<()> {
    let done = replace(path, text);
    match &done {
        Ok(()) => log!(File, "write", path = path.display().to_string(), size = text.len()),
        Err(e) => log!(File, "write", path = path.display().to_string(), error = e.to_string()),
    }
    done
}

fn replace(path: &Path, text: &str) -> io::Result<()> {
    if let Some(d) = path.parent() {
        fs::create_dir_all(d)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path)
}

pub fn load(path: &Path) -> Result<Song, String> {
    let song = fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|s| Song::from_json(&s));
    match &song {
        Ok(s) => log!(File, "read", path = path.display().to_string(), tracks = s.tracks.len()),
        Err(e) => log!(File, "read", path = path.display().to_string(), error = e),
    }
    song
}

/// The folders shown in the file browser: a name and a path.
pub fn places() -> Vec<(String, Option<PathBuf>)> {
    let mut v = vec![("Songs".to_string(), Some(songs_dir())), ("Home".to_string(), Some(home()))];
    for name in ["Desktop", "Documents", "Downloads", "Music"] {
        let p = home().join(name);
        if p.is_dir() {
            v.push((name.into(), Some(p)));
        }
    }
    let named = |p: PathBuf| p.file_name().map(|n| (n.to_string_lossy().to_string(), Some(p.clone())));
    if cfg!(windows) {
        let drives = ('C'..='Z').map(|c| format!("{c}:\\")).filter(|d| Path::new(d).is_dir());
        v.extend(drives.map(|d| (d.clone(), Some(d.into()))));
    } else {
        // Mounted drives.
        let user = env::var("USER").unwrap_or_default();
        let roots = [format!("/run/media/{user}"), format!("/media/{user}"), "/Volumes".into()];
        let dirs = roots.iter().filter(|_| !user.is_empty()).filter_map(|r| fs::read_dir(r).ok());
        v.extend(dirs.flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).filter_map(named));
        v.push(("/".into(), Some("/".into())));
    }
    v
}

const RECENT: usize = 20;

/// Songs that were opened or saved last, newest first, without those that no longer exist.
pub fn recent() -> Vec<PathBuf> {
    let text = fs::read_to_string(state_dir().join("recent")).unwrap_or_default();
    text.lines().map(PathBuf::from).filter(|p| p.is_file()).collect()
}

pub fn add_recent(path: &Path) {
    let Ok(path) = std::path::absolute(path) else { return };
    let mut v = recent();
    v.retain(|p| *p != path);
    v.insert(0, path);
    v.truncate(RECENT);
    let lines: Vec<_> = v.iter().map(|p| p.to_string_lossy()).collect();
    let _ = write(&state_dir().join("recent"), &lines.join("\n"));
}

/// The folder that was last used for a kind of file.
pub fn last_dir(ext: &str) -> Option<PathBuf> {
    let text = fs::read_to_string(state_dir().join(format!("folder-{ext}"))).ok()?;
    Some(PathBuf::from(text)).filter(|p| p.is_dir())
}

pub fn set_last_dir(ext: &str, dir: &Path) {
    let _ = write(&state_dir().join(format!("folder-{ext}")), &dir.to_string_lossy());
}

fn autosave_path() -> PathBuf {
    state_dir().join(format!("unsaved-{}.{EXT}", std::process::id()))
}

pub fn autosave(song: &Song) {
    log!(File, "autosave");
    let _ = write(&autosave_path(), &song.to_json());
}

pub fn clear_autosave() {
    log!(File, "delete", path = autosave_path().display().to_string());
    let _ = fs::remove_file(autosave_path());
}

/// Whether a process with this id exists, so that songs of other open windows are left alone.
#[cfg(unix)]
fn alive(pid: i32) -> bool {
    // Signal 0 is only a check; nothing is delivered.
    unsafe { libc::kill(pid, 0) == 0 }
}
#[cfg(not(unix))]
fn alive(_: i32) -> bool {
    false
}

/// The newest recovery file of a session that did not end normally.
pub fn recovered() -> Option<PathBuf> {
    let dir = fs::read_dir(state_dir()).ok()?.flatten().map(|e| e.path());
    let own = autosave_path();
    let running = |p: &Path| {
        let pid = p.file_stem().and_then(|s| s.to_str()?.strip_prefix("unsaved-")?.parse::<i32>().ok());
        pid.is_some_and(alive)
    };
    dir.filter(|p| p.extension().is_some_and(|e| e == EXT) && *p != own && !running(p))
        .max_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok())
}

pub fn load_theme() -> usize {
    let text = fs::read_to_string(state_dir().join("theme"));
    text.ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0)
}

pub fn save_theme(i: usize) {
    let _ = write(&state_dir().join("theme"), &i.to_string());
}
