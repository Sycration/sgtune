//! The file browser for opening and saving songs and for audio exports.
//!
//! This part holds the state and the keys; it is drawn by `ui/browse.rs`. Files are only read
//! here. A chosen path is returned as [`Out::Take`], and the action itself is done by the app.

use crate::app::fuzzy;
use crate::files::{self, EXT};
use crate::music::{SCALES, Song};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::cmp::Reverse;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Job {
    Open,
    Save,
    Export,
}

impl Job {
    pub fn ext(self) -> &'static str {
        if self == Job::Export { "wav" } else { EXT }
    }
    pub fn verb(self) -> &'static str {
        ["Open", "Save", "Export"][self as usize]
    }
}

pub enum Out {
    Stay,
    Close,
    Take(PathBuf),
}

/// Buttons of the browser.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Btn {
    Ok,
    Cancel,
    NewFolder,
    Sort,
}

pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub dir: bool,
    pub size: u64,
    pub time: Option<SystemTime>,
}

pub struct Browser {
    pub job: Job,
    /// The open folder, or `None` for the list of recent songs.
    pub dir: Option<PathBuf>,
    pub entries: Vec<Entry>,
    /// The selected row of `shown()`. When saving, `None` means that the name is being typed.
    pub sel: Option<usize>,
    /// The first visible row, updated while drawing.
    pub top: usize,
    pub rows: usize,
    /// The filter when opening, otherwise the file name. A path can also be typed.
    pub text: String,
    /// The whole text is replaced by the next typed character.
    pub fresh: bool,
    /// The suggested file name, which is restored after a typed folder was entered.
    keep: String,
    /// The name of a folder that is being created.
    pub folder: Option<String>,
    /// An existing file for which replacement has to be confirmed.
    pub replace: Option<PathBuf>,
    /// The file that belongs to the song and is replaced without a question.
    own: Option<PathBuf>,
    pub error: Option<String>,
    pub by_name: bool,
    hidden: bool,
    pub places: Vec<(String, Option<PathBuf>)>,
    /// A summary of the selected song.
    info: Option<(PathBuf, String)>,
}

/// Keys of the browser, for the key overview.
pub const KEYS: &[(&str, &str)] = &[
    ("enter", "Open or save"),
    ("left right", "Leave or enter a folder"),
    ("tab", "Next place"),
    ("ctrl+n", "New folder"),
    ("ctrl+t", "Sort by date or name"),
    ("ctrl+h", "Hidden files"),
    ("/ ~", "Type a path"),
];

/// An absolute path without `.` and `..`.
fn clean(p: &Path) -> PathBuf {
    let p = std::path::absolute(p).unwrap_or_else(|_| p.into());
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

fn is_path(s: &str) -> bool {
    s == ".." || s.starts_with('~') || s.contains(std::path::is_separator)
}

pub fn size(n: u64) -> String {
    match n {
        0..1000 => format!("{n} B"),
        1000..1_000_000 => format!("{} KB", n / 1000),
        _ => format!("{:.1} MB", n as f64 / 1e6),
    }
}

pub fn age(t: SystemTime) -> String {
    let s = t.elapsed().map_or(0, |d| d.as_secs());
    match s {
        0..60 => "now".into(),
        60..3600 => format!("{} min", s / 60),
        3600..86400 => format!("{} h", s / 3600),
        86400..1_209_600 => format!("{} d", s / 86400),
        1_209_600..31_536_000 => format!("{} wk", s / 604_800),
        _ => format!("{} yr", s / 31_536_000),
    }
}

fn describe(s: &Song) -> String {
    let secs = s.end() as f32 / crate::music::PPQ as f32 * 60.0 / s.bpm;
    let key = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"][s.root as usize % 12];
    format!(
        "{} bpm  {key} {}  {} tracks  {}:{:02}",
        s.bpm,
        SCALES[s.scale as usize].0,
        s.tracks.len(),
        secs as u32 / 60,
        secs as u32 % 60
    )
}

impl Browser {
    /// `own` is the current file of the song or the last export, `name` the suggested name.
    pub fn new(job: Job, dir: PathBuf, own: Option<PathBuf>, name: String) -> Self {
        let mut b = Self {
            job,
            dir: None,
            entries: vec![],
            sel: None,
            top: 0,
            rows: 10,
            fresh: !name.is_empty(),
            keep: name.clone(),
            text: name,
            folder: None,
            replace: None,
            own: own.map(|p| clean(&p)),
            error: None,
            by_name: false,
            hidden: false,
            places: files::places(),
            info: None,
        };
        if job == Job::Open && !files::recent().is_empty() {
            b.places.insert(0, ("Recent".into(), None));
        }
        b.go(Some(dir));
        b
    }

    /// Opens a folder, or the recent songs.
    pub fn go(&mut self, dir: Option<PathBuf>) {
        log!(File, "browse", job = self.job, dir = dir.as_ref().map(|d| d.display().to_string()));
        let from = self.dir.take();
        self.dir = dir.map(|d| clean(&d));
        self.error = None;
        self.replace = None;
        if self.job == Job::Open {
            self.text.clear();
        }
        self.read();
        self.top = 0;
        // After a folder was left, it is selected in the list of its parent.
        let back = from.and_then(|f| self.shown().iter().position(|i| self.entries[*i].path == f));
        self.sel = back.or(if self.job == Job::Open { self.first() } else { None });
    }

    /// The first file, or the first entry when there are no files.
    fn first(&self) -> Option<usize> {
        let shown = self.shown();
        shown.iter().position(|i| !self.entries[*i].dir).or((!shown.is_empty()).then_some(0))
    }

    fn read(&mut self) {
        let entry = |path: PathBuf| {
            let m = std::fs::metadata(&path).ok()?;
            let name = path.file_name()?.to_string_lossy().to_string();
            Some(Entry { name, dir: m.is_dir(), size: m.len(), time: m.modified().ok(), path })
        };
        let Some(dir) = &self.dir else {
            self.entries = files::recent().into_iter().filter_map(entry).collect();
            return;
        };
        self.entries = match std::fs::read_dir(dir) {
            Ok(d) => d.flatten().filter_map(|e| entry(e.path())).collect(),
            // The songs folder is made by the first save.
            Err(_) if *dir == files::songs_dir() => vec![],
            Err(e) => {
                log!(File, "read", path = dir.display().to_string(), error = e.to_string());
                self.error = Some(e.to_string());
                vec![]
            }
        };
        let (hidden, ext) = (self.hidden, self.job.ext());
        self.entries.retain(|e| {
            let fits = e.path.extension().is_some_and(|x| x.eq_ignore_ascii_case(ext));
            (hidden || !e.name.starts_with('.')) && (e.dir || fits)
        });
        self.sort();
    }

    fn sort(&mut self) {
        self.entries.sort_by_cached_key(|e| (!e.dir, e.name.to_lowercase()));
        if !self.by_name {
            let files = self.entries.partition_point(|e| e.dir);
            self.entries[files..].sort_by_key(|e| Reverse(e.time));
        }
    }

    /// The visible entries as indices, best match first when a filter is typed.
    pub fn shown(&self) -> Vec<usize> {
        if self.job != Job::Open || self.text.is_empty() || is_path(&self.text) {
            return (0..self.entries.len()).collect();
        }
        let q = self.text.to_lowercase();
        let score = |i: usize| fuzzy(&self.entries[i].name.to_lowercase(), &q).map(|s| (s, i));
        let mut v: Vec<_> = (0..self.entries.len()).filter_map(score).collect();
        v.sort();
        v.into_iter().map(|x| x.1).collect()
    }

    pub fn selected(&self) -> Option<&Entry> {
        self.shown().get(self.sel?).map(|i| &self.entries[*i])
    }

    /// The parts of the open folder with their paths, for the line above the list.
    pub fn crumbs(&self) -> Vec<(String, PathBuf)> {
        let Some(dir) = &self.dir else { return vec![] };
        let home = files::home();
        let mut v: Vec<_> = dir
            .ancestors()
            .take_while(|p| p.parent().is_none() || !home.starts_with(p) || **p == *home)
            .map(|p| {
                let name = p.file_name().map(|n| n.to_string_lossy().to_string());
                let root = || p.display().to_string();
                (if p == home { "~".into() } else { name.unwrap_or_else(root) }, p.to_path_buf())
            })
            .collect();
        if dir.starts_with(&home) {
            v.retain(|(_, p)| p.starts_with(&home));
        }
        v.reverse();
        v
    }

    /// The summary of the selected song. A file is only read again when the selection changes.
    pub fn info(&mut self) -> Option<String> {
        if self.job == Job::Export {
            return None;
        }
        let e = self.selected().filter(|e| !e.dir && e.size < 20_000_000)?;
        let path = e.path.clone();
        if self.info.as_ref().is_none_or(|i| i.0 != path) {
            let s = files::load(&path).map_or("not a readable song".into(), |s| describe(&s));
            self.info = Some((path, s));
        }
        self.info.as_ref().map(|i| i.1.clone())
    }

    pub fn select(&mut self, row: usize) {
        let n = self.shown().len();
        self.sel = (n > 0).then(|| row.min(n - 1));
        // When saving, the name of a selected file is taken over.
        if self.job != Job::Open
            && let Some(e) = self.selected().filter(|e| !e.dir)
        {
            self.text = e.path.file_stem().unwrap_or_default().to_string_lossy().into();
            self.fresh = true;
        }
    }

    pub fn step(&mut self, by: i32) {
        let n = self.shown().len() as i32;
        match self.sel {
            // Above the first row the name field is reached again.
            Some(0) if by < 0 && self.job != Job::Open => self.sel = None,
            None if by < 0 => {}
            None => self.select(0),
            Some(s) => self.select((s as i32 + by).clamp(0, (n - 1).max(0)) as usize),
        }
    }

    fn typed(&self) -> PathBuf {
        let t = self.text.trim().trim_matches(['"', '\'']);
        let base = self.dir.clone().unwrap_or_else(files::songs_dir);
        clean(&match t.strip_prefix('~') {
            Some(rest) => files::home().join(rest.trim_start_matches(std::path::is_separator)),
            None => base.join(t),
        })
    }

    pub fn accept(&mut self) -> Out {
        self.error = None;
        if let Some(name) = self.folder.take() {
            self.make(name.trim());
            return Out::Stay;
        }
        if let Some(p) = self.replace.take() {
            log!(File, "choose", job = self.job, path = p.display().to_string());
            return Out::Take(p);
        }
        if let Some(e) = self.selected().filter(|e| e.dir || self.job == Job::Open) {
            let (path, dir) = (e.path.clone(), e.dir);
            if !is_path(&self.text) || self.job != Job::Open {
                return if dir {
                    self.go(Some(path));
                    Out::Stay
                } else {
                    log!(File, "choose", job = self.job, path = path.display().to_string());
                    Out::Take(path)
                };
            }
        }
        if self.text.trim().is_empty() {
            return Out::Stay;
        }
        let mut path = self.typed();
        if is_path(&self.text) && path.is_dir() {
            self.enter(path);
            return Out::Stay;
        }
        if self.job == Job::Open {
            if path.is_file() {
                log!(File, "choose", job = self.job, path = path.display().to_string());
                return Out::Take(path);
            }
            log!(File, "choose", job = self.job, path = path.display().to_string(), error = "not found");
            self.error = Some("not found".into());
            return Out::Stay;
        }
        let ext = self.job.ext();
        if path.extension().is_none_or(|e| !e.eq_ignore_ascii_case(ext)) {
            let mut s = path.into_os_string();
            s.push(".");
            s.push(ext);
            path = s.into();
        }
        if path.is_dir() {
            log!(File, "choose", job = self.job, path = path.display().to_string(), error = "a folder has this name");
            self.error = Some("a folder has this name".into());
            return Out::Stay;
        }
        if path.exists() && self.own.as_ref() != Some(&path) {
            log!(File, "replace", path = path.display().to_string());
            self.replace = Some(path);
            return Out::Stay;
        }
        log!(File, "choose", job = self.job, path = path.display().to_string());
        Out::Take(path)
    }

    /// Opens a folder that was typed and restores the suggested name.
    fn enter(&mut self, dir: PathBuf) {
        self.go(Some(dir));
        self.text = if self.job == Job::Open { String::new() } else { self.keep.clone() };
        self.fresh = !self.text.is_empty();
    }

    fn make(&mut self, name: &str) {
        log!(File, "new folder", name = name, dir = self.dir.as_ref().map(|d| d.display().to_string()));
        let Some(dir) = self.dir.clone().filter(|_| !name.is_empty()) else { return };
        if is_path(name) {
            log!(File, "new folder", name = name, error = "not a folder name");
            self.error = Some("not a folder name".into());
            return;
        }
        let path = dir.join(name);
        // The songs folder itself may not exist yet.
        let made = std::fs::create_dir_all(&dir).and_then(|_| std::fs::create_dir(&path));
        match made {
            Ok(()) => self.go(Some(path)),
            Err(e) => {
                log!(File, "new folder", name = name, error = e.to_string());
                self.error = Some(e.to_string())
            }
        }
    }

    pub fn up(&mut self) {
        if let Some(p) = self.dir.as_ref().and_then(|d| d.parent()) {
            self.go(Some(p.into()));
        }
    }

    pub fn press(&mut self, b: Btn) -> Out {
        match b {
            Btn::Ok => return self.accept(),
            Btn::Cancel if self.replace.take().is_some() || self.folder.take().is_some() => {}
            Btn::Cancel => return Out::Close,
            Btn::NewFolder => {
                self.replace = None;
                if self.dir.is_some() {
                    self.folder = Some(String::new());
                }
            }
            Btn::Sort => {
                let path = self.selected().map(|e| e.path.clone());
                self.by_name = !self.by_name;
                self.read();
                self.sel = path.and_then(|p| self.shown().iter().position(|i| self.entries[*i].path == p));
            }
        }
        Out::Stay
    }

    pub fn place(&mut self, i: usize) {
        if let Some((_, p)) = self.places.get(i) {
            self.folder = None;
            self.go(p.clone());
        }
    }

    pub fn insert(&mut self, s: &str) {
        self.error = None;
        self.replace = None;
        let s = s.chars().filter(|c| !c.is_control());
        if let Some(f) = &mut self.folder {
            return f.extend(s);
        }
        if std::mem::take(&mut self.fresh) {
            self.text.clear();
        }
        self.text.extend(s);
        // A folder is entered as soon as its name is complete.
        if self.text.ends_with(std::path::is_separator) && self.typed().is_dir() {
            return self.enter(self.typed());
        }
        self.top = 0;
        self.sel = if self.job == Job::Open && !self.shown().is_empty() { Some(0) } else { None };
    }

    pub fn key(&mut self, k: KeyEvent) -> Out {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        // A question about replacing a file is ended by any key except enter.
        if self.replace.is_some() && k.code != KeyCode::Enter {
            self.replace = None;
            return Out::Stay;
        }
        if self.folder.is_some() && !matches!(k.code, KeyCode::Enter | KeyCode::Esc | KeyCode::Backspace | KeyCode::Char(_)) {
            return Out::Stay;
        }
        let page = self.rows.saturating_sub(1).max(1) as i32;
        match k.code {
            KeyCode::Esc => return self.press(Btn::Cancel),
            KeyCode::Enter => return self.accept(),
            KeyCode::Up if alt => self.up(),
            KeyCode::Up => self.step(-1),
            KeyCode::Down => self.step(1),
            KeyCode::PageUp => self.step(-page),
            KeyCode::PageDown => self.step(page),
            KeyCode::Home => self.select(0),
            KeyCode::End if self.sel.is_some() => self.select(usize::MAX),
            KeyCode::Left if self.sel.is_some() || self.text.is_empty() => self.up(),
            KeyCode::Right if self.sel.is_some() => {
                if let Some(p) = self.selected().filter(|e| e.dir).map(|e| e.path.clone()) {
                    self.go(Some(p));
                }
            }
            KeyCode::Left | KeyCode::Right | KeyCode::End => self.fresh = false,
            KeyCode::Tab | KeyCode::BackTab => {
                let n = self.places.len();
                let at = self.places.iter().position(|p| p.1 == self.dir);
                let next = match at {
                    Some(i) if k.code == KeyCode::BackTab => (i + n - 1) % n,
                    Some(i) => (i + 1) % n,
                    None => 0,
                };
                self.place(next);
            }
            KeyCode::Backspace => {
                self.error = None;
                if let Some(f) = &mut self.folder {
                    f.pop();
                } else if self.text.is_empty() {
                    self.up();
                } else {
                    if std::mem::take(&mut self.fresh) {
                        self.text.clear();
                    }
                    self.text.pop();
                    self.sel = if self.job == Job::Open { self.first() } else { None };
                }
            }
            KeyCode::Char('q') if ctrl => return Out::Close,
            KeyCode::Char('n') if ctrl => return self.press(Btn::NewFolder),
            KeyCode::Char('t') if ctrl => return self.press(Btn::Sort),
            KeyCode::Char('h') if ctrl => {
                self.hidden = !self.hidden;
                self.go(self.dir.clone());
            }
            KeyCode::Char('u') if ctrl => self.text.clear(),
            KeyCode::Char(c) if !ctrl && !alt => self.insert(c.encode_utf8(&mut [0; 4])),
            _ => {}
        }
        Out::Stay
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder with two songs, a WAV file and a subfolder.
    fn folder(name: &str) -> PathBuf {
        let d = files::home().join(format!("browse-{name}"));
        std::fs::create_dir_all(d.join("Sub")).unwrap();
        for f in ["alpha.sgtune", "beta.sgtune", "mix.wav", "notes.txt", ".secret.sgtune"] {
            std::fs::write(d.join(f), Song::starter().to_json()).unwrap();
        }
        clean(&d)
    }
    fn names(b: &Browser) -> Vec<&str> {
        b.shown().iter().map(|i| b.entries[*i].name.as_str()).collect()
    }
    fn tap(b: &mut Browser, c: KeyCode) -> Out {
        b.key(KeyEvent::new(c, KeyModifiers::NONE))
    }

    #[test]
    fn files_are_filtered_and_opened() {
        let d = folder("open");
        let mut b = Browser::new(Job::Open, d.clone(), None, String::new());
        b.press(Btn::Sort);
        assert_eq!(names(&b), ["Sub", "alpha.sgtune", "beta.sgtune"]);
        b.insert("bet");
        assert_eq!(names(&b), ["beta.sgtune"]);
        assert!(b.info().unwrap().contains("bpm"));
        assert!(matches!(tap(&mut b, KeyCode::Enter), Out::Take(p) if p == d.join("beta.sgtune")));
        // The folder that was left is selected in its parent.
        b.go(Some(d.join("Sub")));
        tap(&mut b, KeyCode::Left);
        assert_eq!((b.dir.as_ref(), b.selected().unwrap().name.as_str()), (Some(&d), "Sub"));
        tap(&mut b, KeyCode::Right);
        assert_eq!(b.dir, Some(d.join("Sub")));
        b.insert("../");
        assert_eq!(b.dir, Some(d.clone()));
    }

    #[test]
    fn replacing_a_file_is_confirmed_unless_it_is_the_own_one() {
        let d = folder("save");
        let own = Some(d.join("alpha.sgtune"));
        let mut b = Browser::new(Job::Save, d.clone(), own, "alpha".into());
        assert!(matches!(tap(&mut b, KeyCode::Enter), Out::Take(_)));
        b.insert("beta");
        assert_eq!(b.text, "beta");
        assert!(matches!(tap(&mut b, KeyCode::Enter), Out::Stay));
        assert!(b.replace.is_some());
        tap(&mut b, KeyCode::Esc);
        assert!(b.replace.is_none());
        tap(&mut b, KeyCode::Enter);
        assert!(matches!(tap(&mut b, KeyCode::Enter), Out::Take(p) if p == d.join("beta.sgtune")));
    }

    #[test]
    fn folders_are_made_and_the_name_is_kept() {
        let d = folder("make");
        let mut b = Browser::new(Job::Export, d.clone(), None, "take 1".into());
        assert_eq!(names(&b), ["Sub", "mix.wav"]);
        b.press(Btn::NewFolder);
        b.insert("Mixes");
        tap(&mut b, KeyCode::Enter);
        assert_eq!((b.dir.clone(), b.text.as_str()), (Some(d.join("Mixes")), "take 1"));
        assert!(matches!(tap(&mut b, KeyCode::Enter), Out::Take(p) if p == d.join("Mixes/take 1.wav")));
        b.press(Btn::NewFolder);
        b.insert("../x");
        tap(&mut b, KeyCode::Enter);
        assert!(b.error.is_some());
    }
}
