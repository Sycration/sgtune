//! Application state and the effect of every command.

use crate::actions::{Act, BINDS, Bind, Pane};
use crate::browse::{Browser, Btn, Job, Out};
use crate::audio::{self, Audio};
use crate::demo::{self, Idea};
use crate::engine::{Cmd, Known, Plan};
use crate::files;
use crate::graph::{self, Graph, Handle};
use crate::fx::{FxKind, MAX_CHAIN, Slot};
use crate::music::*;
use crate::params::{Defs, ParamDef, with_changes, expanded};
use crate::synth::{Kind, Patch, Preset};
use crate::ui::theme::THEMES;
use ratatui::layout::Rect;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// A list of effects: the chain of a track, given by index, the two sends, or the master chain.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Chain {
    Track(usize),
    Sends,
    Master,
}

/// What the sound pane shows: an instrument, or an effect by its position in a chain.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Device {
    Synth(usize),
    Fx(Chain, usize),
}

/// A parameter anywhere in the song. Tracks are given by index.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Ref {
    Fx(Chain, usize, usize),
    Patch(usize, usize),
    Mix(usize, usize),
    Master(usize),
}

#[derive(Clone)]
pub enum Pick {
    Act(Act),
    Add(Kind),
    Change(Kind),
    Preset(usize),
    AddFx(FxKind),
    SwapFx(FxKind),
    /// The sound of a pad in a preset.
    PadSound(usize, u8),
    Scale(u8),
    Root(u8),
    Beats(u8),
    Theme(usize),
    Idea(Idea),
    SaveThen(Next),
    DropThen(Next),
    Cancel,
}

/// What follows after the question about unsaved changes.
#[derive(Clone)]
pub enum Next {
    Quit,
    New,
    Demo,
    Load(PathBuf),
}

pub struct Item {
    pub label: String,
    pub detail: String,
    pub pick: Pick,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Ask {
    Rename,
    Tempo,
    Swing,
    Value(Ref),
}

pub enum Modal {
    None,
    Help(u16),
    List { title: String, items: Vec<Item>, query: String, sel: usize },
    Text { title: String, text: String, ask: Ask, fresh: bool },
    Files(Box<Browser>),
}

/// Mouse targets, collected while drawing.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit {
    Act(Act),
    Pane(Pane),
    SongRuler,
    SongLane,
    Header(usize),
    /// The button that opens the menu of a track.
    TrackMenu(usize),
    Mute(usize),
    Solo(usize),
    RollRuler,
    RollKeys,
    RollGrid,
    RollVel,
    Param(Ref, Rect, bool),
    Pad(u8),
    /// A graph with handles. The nearest one in `App::handles` is dragged.
    Graph(Rect),
    /// A device in the sound pane, by position.
    Device(usize),
    /// A device of the master, opened from the mixer.
    MasterDevice(usize),
    Item(usize),
    /// A row, a place, a part of the path and a button of the file browser.
    Entry(usize),
    Place(usize),
    Crumb(usize),
    File(Btn),
    Outside,
    Block,
}

/// A handle on the screen: its graph, its cell and the parameters that it changes.
#[derive(Clone)]
pub struct HandleAt {
    pub area: Rect,
    pub at: (u16, u16),
    pub x: Option<Ref>,
    pub y: Option<Ref>,
    pub handle: &'static Handle,
    pub device: Device,
    /// The parameters of its graph.
    pub params: Range<usize>,
    /// Whether the graph is that of the whole device.
    pub whole: bool,
}

pub enum Drag {
    None,
    /// A handle, the positions of its parameters and its own position at the start, and the cell
    /// of the pointer.
    Handle { h: HandleAt, from: (f32, f32), start: (f32, f32), at: (u16, u16) },
    Param { r: Ref, from: f32, at: (u16, u16), rect: Rect, vertical: bool },
    Notes { grab: (i64, usize), orig: Vec<Note>, moved: bool, was_new: bool },
    Size { grab: i64, orig: Vec<Note> },
    Vel,
    Marquee { from: (i64, usize) },
    Erase,
    Clip { track: usize, idx: usize, grab: i64, orig: Vec<Vec<Clip>>, moved: bool },
    ClipEnd { track: usize, idx: usize, orig: Vec<Clip> },
    /// The dragged track or effect is always the selected one.
    /// `column` is set in the song pane, where the tracks are below each other.
    Track { column: bool, moved: bool },
    /// `at` is the column of the press or of the last change of the order.
    Device { at: u16, moved: bool },
    LoopRange { from: i64, moved: bool },
    Scrub,
    Keys(u8),
}

#[derive(Default, Clone, Copy)]
pub struct View {
    pub area: Rect,
    /// First visible tick and ticks per cell.
    pub at: i64,
    pub tpc: i64,
}

impl View {
    pub fn tick(&self, x: u16) -> i64 {
        self.at + (x as i64 - self.area.x as i64) * self.tpc
    }
    /// Column of a tick relative to the area, which can be outside of it.
    pub fn col(&self, t: i64) -> i64 {
        (t - self.at).div_euclid(self.tpc.max(1))
    }
    pub fn follow(&mut self, t: i64) {
        let w = self.area.width as i64 * self.tpc;
        if w > 0 && (t < self.at || t >= self.at + w) {
            // The new page begins a little before the position, on a round tick.
            self.at = ((t - w / 8).max(0) / PPQ) * PPQ;
        }
    }
    pub fn keep_visible(&mut self, a: i64, b: i64) {
        let w = self.area.width as i64 * self.tpc;
        if w <= 0 {
            return;
        }
        if b > self.at + w {
            self.at = b - w;
        }
        if a < self.at {
            self.at = a;
        }
        self.at = self.at.max(0) / self.tpc * self.tpc;
    }
}

pub const ZOOMS: [i64; 13] = [5, 10, 15, 30, 40, 60, 80, 120, 160, 240, 480, 960, 1920];

fn zoom_step(tpc: i64, dir: i32) -> i64 {
    let i = ZOOMS.iter().position(|z| *z >= tpc).unwrap_or(ZOOMS.len() - 1) as i32 - dir;
    ZOOMS[i.clamp(0, ZOOMS.len() as i32 - 1) as usize]
}

pub const STAMPS: [(&str, &[i32]); 6] = [
    ("note", &[0]),
    ("triad", &[0, 2, 4]),
    ("seventh", &[0, 2, 4, 6]),
    ("sus4", &[0, 3, 4]),
    ("fifth", &[0, 4]),
    ("octave", &[0, 7]),
];

pub struct Roll {
    pub view: View,
    /// Cursor position in ticks from the clip start, and pitch.
    pub at: i64,
    pub pitch: u8,
    /// Index of the top row in `rows()`.
    pub top: usize,
    pub grid: usize,
    pub stamp: usize,
    pub fold: bool,
    pub half: bool,
    /// Screen lines per row; more than one when few rows fill a large pane.
    pub tall: u16,
    pub ghosts: bool,
    pub anchor: Option<(i64, usize)>,
    /// Length and velocity of the last edited note; used for new ones.
    pub len: i64,
    pub vel: u8,
    /// The clip for which the view was last fitted.
    seen: Option<(u32, i64)>,
}

pub struct Held {
    pub key: char,
    pub pitch: u8,
    track: u32,
    last: Instant,
    start: Option<f64>,
}

pub struct App {
    pub song: Song,
    pub path: Option<PathBuf>,
    pub dirty: bool,
    undo: Vec<Song>,
    redo: Vec<Song>,
    tag: (String, Instant),
    pub audio: Audio,
    opts: audio::Options,
    known: Known,
    stale: bool,
    pub focus: Pane,
    pub lower: Pane,
    pub zoom: bool,
    pub track: usize,
    pub cur: i64,
    pub view: View,
    pub view_fit: bool,
    pub top: usize,
    pub row_h: u16,
    pub roll: Roll,
    pub param: usize,
    /// The selected device in the sound pane, as an index into `devices()`.
    pub device: usize,
    pub mix_row: usize,
    /// Whether the mixer cursor is on the master section.
    pub on_master: bool,
    pub master_row: usize,
    pub keys: bool,
    pub octave: i32,
    pub held: Vec<Held>,
    /// Whether key releases are reported by the terminal.
    pub releases: bool,
    pending: Vec<(u32, i64, Note)>,
    pub rec: bool,
    pub click: bool,
    pub from: i64,
    /// Where playback was started, including the count-in.
    lead: f64,
    pub modal: Modal,
    pub toast: Option<(String, Instant, bool)>,
    pub hits: Vec<(Rect, Hit)>,
    pub drag: Drag,
    pub last_click: Option<(Instant, u16, u16)>,
    pub peaks: Vec<f32>,
    pub theme: usize,
    /// The last chosen preset, for stepping on from an edited sound.
    preset_at: usize,
    clip_buf: Option<Clip>,
    note_buf: Vec<Note>,
    idea: Option<Idea>,
    seed: u32,
    taps: Vec<Instant>,
    export: Option<(Arc<AtomicU32>, JoinHandle<Result<f32, String>>, PathBuf)>,
    autosaved: Instant,
    retry: Instant,
    after_save: Option<Next>,
    exported: Option<PathBuf>,
    pub handles: Vec<HandleAt>,
    pad_copy: Option<(Kind, Vec<f32>)>,
    pub quit: bool,
}

impl App {
    pub fn new(song: Song, path: Option<PathBuf>, opts: audio::Options) -> Self {
        let audio = audio::open(&opts);
        let now = Instant::now();
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.subsec_nanos() ^ d.as_secs() as u32);
        let mut app = Self {
            song,
            path,
            dirty: false,
            undo: vec![],
            redo: vec![],
            tag: (String::new(), now),
            opts,
            known: Known::default(),
            stale: true,
            focus: Pane::Song,
            lower: Pane::Roll,
            zoom: false,
            track: 0,
            cur: 0,
            view: View { tpc: 240, ..View::default() },
            view_fit: true,
            top: 0,
            row_h: 2,
            roll: Roll {
                view: View { tpc: 30, ..View::default() },
                at: 0,
                pitch: 60,
                top: 0,
                grid: 5,
                stamp: 0,
                fold: false,
                half: false,
                tall: 1,
                ghosts: true,
                anchor: None,
                len: PPQ / 4,
                vel: 100,
                seen: None,
            },
            param: 0,
            device: 0,
            mix_row: 0,
            on_master: false,
            master_row: 0,
            keys: false,
            octave: 0,
            held: vec![],
            releases: cfg!(windows),
            pending: vec![],
            rec: false,
            click: false,
            from: 0,
            lead: 0.0,
            modal: Modal::None,
            toast: None,
            hits: vec![],
            drag: Drag::None,
            last_click: None,
            peaks: vec![0.0; MAX_TRACKS + 2],
            theme: files::load_theme().min(THEMES.len() - 1),
            preset_at: 0,
            clip_buf: None,
            note_buf: vec![],
            idea: None,
            seed,
            taps: vec![],
            export: None,
            autosaved: now,
            retry: now,
            after_save: None,
            exported: None,
            handles: vec![],
            pad_copy: None,
            quit: false,
            audio,
        };
        if let Some(p) = app.audio.problem.clone() {
            app.warn(format!("No sound: {p}"));
        }
        app.cur = app.first_clip();
        app.center();
        app
    }

    fn first_clip(&self) -> i64 {
        self.tr().and_then(|t| t.clips.first()).map_or(0, |c| c.start)
    }

    pub fn say(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), Instant::now(), false));
    }
    pub fn warn(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), Instant::now(), true));
    }

    // ---- Song access ----

    pub fn tr(&self) -> Option<&Track> {
        self.song.tracks.get(self.track)
    }
    pub fn clip_idx(&self) -> Option<usize> {
        self.tr()?.clip_at(self.cur)
    }
    pub fn clip(&self) -> Option<&Clip> {
        Some(&self.tr()?.clips[self.clip_idx()?])
    }
    fn clip_mut(&mut self) -> Option<&mut Clip> {
        let i = self.clip_idx()?;
        Some(&mut self.song.tracks[self.track].clips[i])
    }
    pub fn grid(&self) -> i64 {
        GRIDS[self.roll.grid].1
    }
    pub fn drums(&self) -> bool {
        self.tr().is_some_and(|t| t.patch.kind.is_drums())
    }

    /// Pitches of the piano-roll rows, from top to bottom.
    pub fn rows(&self) -> Vec<u8> {
        match self.tr() {
            Some(t) if t.patch.kind.is_drums() => {
                t.patch.kind.info().pads.iter().rev().map(|p| p.pitch).collect()
            }
            _ if self.roll.fold => (0..128).rev().filter(|p| self.song.in_scale(*p)).collect(),
            _ => (0..128).rev().collect(),
        }
    }
    pub fn row_of(rows: &[u8], pitch: u8) -> usize {
        (0..rows.len()).min_by_key(|i| (rows[*i] as i32 - pitch as i32).abs()).unwrap_or(0)
    }

    pub fn stamp_pitches(&self, pitch: u8) -> Vec<u8> {
        if self.drums() {
            return vec![pitch];
        }
        let mut v: Vec<u8> = STAMPS[self.roll.stamp]
            .1
            .iter()
            .map(|n| if *n == 0 { pitch } else { self.song.degree_up(pitch, *n) })
            .collect();
        v.dedup();
        v
    }

    // ---- Undo ----

    /// Records an undo step. Edits with the same tag in quick succession share one step.
    pub fn mark(&mut self, tag: &str) {
        let same = !tag.is_empty() && self.tag.0 == tag && self.tag.1.elapsed() < Duration::from_millis(900);
        if !same {
            self.undo.push(self.song.clone());
            if self.undo.len() > 300 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.tag = (tag.into(), Instant::now());
        self.dirty = true;
        self.stale = true;
    }

    fn swap_state(&mut self, back: bool) {
        let (a, b) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        let Some(mut s) = a.pop() else { return };
        // The loop switch is not an edit and is kept as it is.
        s.loop_on = self.song.loop_on;
        s.next_id = self.song.next_id;
        b.push(std::mem::replace(&mut self.song, s));
        self.tag.0.clear();
        self.dirty = true;
        self.stale = true;
        self.clamp();
    }

    fn clamp(&mut self) {
        self.track = self.track.min(self.song.tracks.len().saturating_sub(1));
        self.device = self.device.min(self.devices().len().saturating_sub(1));
        let n = self.current().map_or(0, |d| self.device_info(d).0.len());
        self.param = self.param.min(n.saturating_sub(1));
        self.roll.at = self.roll.at.clamp(0, MAX_TICK);
    }

    // ---- Audio ----

    fn send(&mut self, c: Cmd) {
        let _ = self.audio.link.cmds.push(c);
    }

    pub fn playing(&self) -> bool {
        self.audio.link.shared.playing.load(Relaxed)
    }

    /// The position that is being heard, which is later than the one being rendered.
    pub fn heard(&self) -> f64 {
        let s = &self.audio.link.shared;
        let pos = s.pos();
        if !s.playing.load(Relaxed) {
            return pos;
        }
        let late = s.latency_us.load(Relaxed) as f64 / 1e6 * self.song.bpm as f64 / 60.0 * PPQ as f64;
        let p = pos - late;
        let (a, b) = (self.song.loop_start as f64, self.song.loop_end as f64);
        // Just after a jump, the end of the loop is still being heard.
        if s.wrapped.load(Relaxed) && p < a && pos >= a { (p + b - a).max(a) } else { p.max(self.lead) }
    }

    pub fn sync(&mut self) {
        self.audio.link.collect();
        if self.audio.link.shared.lost.load(Relaxed) && self.retry.elapsed() > Duration::from_secs(1) {
            self.reopen();
        }
        // Room is left in the queue for notes and transport commands.
        if self.stale && self.audio.link.cmds.slots() > 128 {
            let plan = Plan::new(&self.song, &self.known, self.audio.sr, self.click || self.rec);
            self.known = Plan::known(&self.song);
            self.send(Cmd::Plan(plan));
            self.stale = false;
        }
    }

    fn reopen(&mut self) {
        self.retry = Instant::now();
        self.audio = audio::open(&self.opts);
        self.known = Known::default();
        self.stale = true;
        match self.audio.problem.clone() {
            // The attempt is repeated until a device is available again.
            Some(_) => {
                self.audio.link.shared.lost.store(true, Relaxed);
                self.warn("Audio device lost");
            }
            None => self.say(format!("Audio: {}", self.audio.name)),
        }
    }

    pub fn play_from(&mut self, at: i64, count_in: bool) {
        self.sync();
        self.from = at;
        let lead = if count_in { self.song.bar() } else { 0 };
        self.lead = (at - lead) as f64;
        self.audio.link.shared.wrapped.store(false, Relaxed);
        self.send(Cmd::Play(self.lead));
        // Set at once, so that a second key press in the same frame is handled correctly.
        self.audio.link.shared.playing.store(true, Relaxed);
    }

    pub fn stop(&mut self) {
        self.finish_held();
        self.flush_pending(true);
        self.send(Cmd::Stop);
        self.send(Cmd::Seek(self.from as f64));
        self.audio.link.shared.playing.store(false, Relaxed);
    }

    pub fn seek(&mut self, at: i64) {
        self.from = at.max(0);
        self.lead = self.from as f64;
        self.send(Cmd::Seek(self.from as f64));
    }

    pub fn preview(&mut self, pitch: u8, vel: u8) {
        if self.playing() {
            return;
        }
        self.sync();
        let Some(track) = self.tr().map(|t| t.id) else { return };
        let frames = (self.audio.sr * 0.22) as u32;
        self.send(Cmd::NoteOn { track, pitch, vel: vel as f32 / 127.0, frames });
    }

    // ---- Playing on the computer keyboard ----

    pub fn key_pitch(&self, c: char) -> Option<u8> {
        if self.drums() {
            let pads = self.tr()?.patch.kind.info().pads;
            let i = "asdfghjkl;'wetyuop".find(c)?;
            return pads.get(i).map(|p| p.pitch);
        }
        let semi = "awsedftgyhujkolp;'".find(c)? as i32;
        let base = self.tr()?.patch.kind.info().home as i32 / 12 * 12 + self.octave * 12;
        u8::try_from(base + semi).ok().filter(|p| *p < 128)
    }

    pub fn key_down(&mut self, c: char) {
        let Some(pitch) = self.key_pitch(c) else { return };
        if let Some(h) = self.held.iter_mut().find(|h| h.key == c) {
            // A repeated press; the note is kept alive.
            h.last = Instant::now();
            return;
        }
        let Some(track) = self.tr().map(|t| t.id) else { return };
        self.sync();
        let vel = self.roll.vel;
        self.send(Cmd::NoteOn { track, pitch, vel: vel as f32 / 127.0, frames: 0 });
        let playing = self.playing();
        let start = (self.rec && playing).then(|| self.heard());
        self.held.push(Held { key: c, pitch, track, last: Instant::now(), start });
        self.roll.pitch = pitch;
        self.reveal();
        if self.rec && !playing {
            self.step_note(pitch, vel);
        }
    }

    fn step_note(&mut self, pitch: u8, vel: u8) {
        let g = self.grid();
        self.mark("");
        self.insert(self.roll.at, g, &[pitch], vel);
        // Without key releases every note is a step of its own; otherwise chords can be held.
        if !self.releases {
            self.step_on();
        }
    }

    fn step_on(&mut self) {
        self.roll.at += self.grid();
        self.reveal();
    }

    pub fn key_up(&mut self, c: char) {
        let Some(i) = self.held.iter().position(|h| h.key == c) else { return };
        let h = self.held.remove(i);
        self.send(Cmd::NoteOff { track: h.track, pitch: h.pitch });
        if let Some(start) = h.start {
            let mut end = self.heard();
            if end < start {
                end += (self.song.loop_end - self.song.loop_start) as f64;
            }
            let g = self.grid();
            let at = (start.max(0.0) / g as f64).round() as i64 * g;
            let len = (((end - start) / g as f64).round() as i64).max(1) * g;
            self.pending.push((h.track, at, Note::new(at, len, h.pitch, self.roll.vel)));
        } else if self.rec && !self.playing() && self.releases && self.held.is_empty() {
            self.step_on();
        }
    }

    pub fn finish_held(&mut self) {
        for k in self.held.iter().map(|h| h.key).collect::<Vec<_>>() {
            self.key_up(k);
        }
    }

    /// Recorded notes are inserted after the playhead has passed them, so that a note rounded
    /// to a later step is not played twice.
    fn flush_pending(&mut self, all: bool) {
        let pos = self.audio.link.shared.pos();
        let g = self.grid() as f64;
        let ready = |at: i64| all || pos > at as f64 + 1.0 || pos < at as f64 - g * 2.0;
        let (now, later): (Vec<_>, Vec<_>) = self.pending.drain(..).partition(|p| ready(p.1));
        self.pending = later;
        for (id, mut at, note) in now {
            let Some(t) = self.song.tracks.iter().position(|t| t.id == id) else { continue };
            if self.song.loop_on && at >= self.song.loop_end {
                at = self.song.loop_start;
            }
            self.mark("record");
            let bar = self.song.bar();
            let track = &mut self.song.tracks[t];
            let i = track.clip_at(at).unwrap_or_else(|| {
                // A take that runs on past a clip extends it; otherwise a new clip is made.
                let start = at / bar * bar;
                let span = bar.min(track.next_clip_start(start, None) - start);
                if let Some(i) = track.clips.iter().position(|c| c.end() == start && c.span == c.len) {
                    track.clips[i].len += span;
                    track.clips[i].span += span;
                    return i;
                }
                let start = track.clips.iter().map(Clip::end).filter(|e| *e <= at).max().unwrap_or(0).max(start);
                track.clips.push(Clip::new(start, (at / bar * bar + bar).min(track.next_clip_start(at, None)) - start));
                track.clips.sort_by_key(|c| c.start);
                track.clip_at(at).unwrap_or(0)
            });
            let c = &mut track.clips[i];
            let local = (at - c.start).rem_euclid(c.len);
            let len = note.len.min(c.len - local).max(1);
            place(&mut c.notes, Note::new(local, len, note.pitch, note.vel));
        }
    }

    // ---- Per-frame work ----

    pub fn tick(&mut self) {
        if !self.releases {
            let old: Vec<char> = self
                .held
                .iter()
                .filter(|h| h.last.elapsed() > Duration::from_millis(260))
                .map(|h| h.key)
                .collect();
            old.into_iter().for_each(|k| self.key_up(k));
        }
        if !self.pending.is_empty() {
            self.flush_pending(false);
        }
        self.sync();
        let shared = self.audio.link.shared.clone();
        for (i, p) in self.peaks.iter_mut().enumerate() {
            *p = shared.take_peak(i).max(*p * 0.86);
        }
        if self.toast.as_ref().is_some_and(|t| t.1.elapsed() > Duration::from_millis(if t.2 { 6000 } else { 2500 })) {
            self.toast = None;
        }
        if self.export.as_ref().is_some_and(|e| e.1.is_finished()) {
            let (_, h, path) = self.export.take().unwrap();
            match h.join() {
                Ok(Ok(_)) => self.say(format!("Exported {}", path.display())),
                Ok(Err(e)) => self.warn(format!("Export failed: {e}")),
                Err(_) => self.warn("Export failed"),
            }
        }
        if self.dirty && self.autosaved.elapsed() > Duration::from_secs(20) {
            self.autosaved = Instant::now();
            files::autosave(&self.song);
        }
        if self.playing() {
            let p = self.heard() as i64;
            self.view.follow(p.max(0));
            if let Some(c) = self.clip().filter(|c| c.has(p) && self.roll.anchor.is_none()) {
                let t = (p - c.start) % c.len;
                if matches!(self.drag, Drag::None) {
                    self.roll.view.follow(t);
                }
            }
        }
    }

    pub fn export_progress(&self) -> Option<u32> {
        self.export.as_ref().map(|e| e.0.load(Relaxed))
    }

    // ---- View ----

    fn center(&mut self) {
        let home = self.tr().map_or(60, |t| t.patch.kind.info().home);
        let mid = self.clip().filter(|c| !c.notes.is_empty() && !self.drums()).map(|c| {
            let lo = c.notes.iter().map(|n| n.pitch as u32).min().unwrap_or(60);
            let hi = c.notes.iter().map(|n| n.pitch as u32).max().unwrap_or(60);
            (lo + hi).div_ceil(2) as u8
        });
        let rows = self.rows();
        let row = Self::row_of(&rows, mid.unwrap_or(home));
        self.roll.pitch = rows[row];
        self.roll.top = row.saturating_sub(self.roll_height() / 2);
    }

    /// Visible rows of the piano roll.
    pub fn roll_height(&self) -> usize {
        let h = self.roll.view.area.height as usize;
        (if self.roll.half { h * 2 } else { h / self.roll.tall as usize }).max(8)
    }

    /// Fits the roll to a clip when it is shown for the first time.
    pub fn visit_clip(&mut self) {
        let key = self.tr().map(|t| (t.id, self.clip().map_or(-1, |c| c.start)));
        if key != self.roll.seen && self.roll.view.area.width > 0 {
            self.roll.seen = key;
            self.roll.at = 0;
            self.roll.anchor = None;
            self.fit_roll();
            self.center();
        }
    }

    fn fit_roll(&mut self) {
        let len = self.clip().map_or(self.song.bar(), |c| c.len);
        let w = self.roll.view.area.width.max(1) as i64;
        let max = self.grid().min(120);
        let fit = ZOOMS.iter().copied().find(|z| len <= z * w).unwrap_or(120);
        self.roll.view.tpc = fit.clamp(ZOOMS[0], max.max(15));
        self.roll.view.at = 0;
    }

    pub fn fit_song(&mut self) {
        let w = self.view.area.width.max(1) as i64;
        let len = self.song.end().max(self.song.bar() * 16) + self.song.bar();
        self.view.tpc = ZOOMS.iter().copied().find(|z| len <= z * w).unwrap_or(1920);
        self.view.at = 0;
    }

    /// Scrolls so that the cursors are visible.
    pub fn reveal(&mut self) {
        let g = self.grid();
        let at = self.roll.at;
        self.roll.view.keep_visible(at, at + g);
        let row = Self::row_of(&self.rows(), self.roll.pitch);
        let h = self.roll_height();
        self.roll.top = self.roll.top.min(row).max((row + 1).saturating_sub(h));
        let (c, bar) = (self.cur, self.song.bar());
        self.view.keep_visible(c, c + bar);
    }

    // ---- Parameters ----

    pub fn chain(&self, c: Chain) -> &Vec<Slot> {
        match c {
            Chain::Track(t) => &self.song.tracks[t].fx,
            Chain::Sends => &self.song.sends,
            Chain::Master => &self.song.fx,
        }
    }
    fn chain_mut(&mut self, c: Chain) -> &mut Vec<Slot> {
        match c {
            Chain::Track(t) => &mut self.song.tracks[t].fx,
            Chain::Sends => &mut self.song.sends,
            Chain::Master => &mut self.song.fx,
        }
    }

    /// The devices of the current track, or of the master, in signal order.
    pub fn devices(&self) -> Vec<Device> {
        let list = |c: Chain| (0..self.chain(c).len()).map(move |i| Device::Fx(c, i));
        if self.on_master {
            list(Chain::Sends).chain(list(Chain::Master)).collect()
        } else if self.tr().is_some() {
            std::iter::once(Device::Synth(self.track)).chain(list(Chain::Track(self.track))).collect()
        } else {
            vec![]
        }
    }
    pub fn current(&self) -> Option<Device> {
        self.devices().get(self.device).copied()
    }

    /// Parameters, presets, name and current values of a device.
    pub fn device_info(&self, d: Device) -> (Defs, &'static [Preset], &'static str, &Vec<f32>) {
        match d {
            Device::Synth(t) => {
                let p = &self.song.tracks[t].patch;
                let i = p.kind.info();
                (i.params, i.presets, i.name, &p.values)
            }
            Device::Fx(c, k) => {
                let s = &self.chain(c)[k];
                let i = s.kind.info();
                (i.params, i.presets, i.name, &s.values)
            }
        }
    }
    pub fn device_graphs(&self, d: Device) -> &'static [Graph] {
        match d {
            Device::Synth(t) => self.song.tracks[t].patch.kind.info().graphs,
            Device::Fx(c, k) => self.chain(c)[k].kind.info().graphs,
        }
    }
    /// The values of the parameters of a graph.
    pub fn with_view<T>(&self, h: &HandleAt, f: impl FnOnce(&graph::View) -> T) -> T {
        let (defs, _, _, values) = self.device_info(h.device);
        f(&graph::View { defs: &defs[h.params.clone()], v: &values[h.params.clone()], whole: h.whole })
    }
    pub fn device_ref(d: Device, param: usize) -> Ref {
        match d {
            Device::Synth(t) => Ref::Patch(t, param),
            Device::Fx(c, k) => Ref::Fx(c, k, param),
        }
    }
    pub fn open_device(&mut self, i: usize) {
        self.device = i.min(self.devices().len().saturating_sub(1));
        self.param = 0;
    }

    pub fn def(&self, r: Ref) -> &'static ParamDef {
        match r {
            Ref::Fx(c, k, i) => &self.chain(c)[k].kind.info().params[i],
            Ref::Patch(t, i) => &self.song.tracks[t].patch.kind.info().params[i],
            Ref::Mix(_, i) => &MIX[i],
            Ref::Master(i) => &MASTER[i],
        }
    }
    pub fn get(&self, r: Ref) -> f32 {
        match r {
            Ref::Fx(c, k, i) => self.chain(c)[k].values[i],
            Ref::Patch(t, i) => self.song.tracks[t].patch.values[i],
            Ref::Mix(t, i) => self.song.tracks[t].mix[i],
            Ref::Master(i) => self.song.master[i],
        }
    }
    pub fn set(&mut self, r: Ref, v: f32) {
        let v = self.def(r).clamp(v);
        if v == self.get(r) {
            return;
        }
        self.mark(&format!("{r:?}"));
        self.assign(r, v);
    }

    /// Sets two parameters in one undo step.
    pub fn set_both(&mut self, x: Option<(Ref, f32)>, y: Option<(Ref, f32)>) {
        let new = [x, y].into_iter().flatten().map(|(r, v)| (r, self.def(r).clamp(v)));
        let new: Vec<_> = new.filter(|(r, v)| self.get(*r) != *v).collect();
        if !new.is_empty() {
            self.mark(&format!("{:?} {:?}", x.map(|x| x.0), y.map(|y| y.0)));
            new.into_iter().for_each(|(r, v)| self.assign(r, v));
        }
    }

    fn assign(&mut self, r: Ref, v: f32) {
        match r {
            Ref::Fx(c, k, i) => self.chain_mut(c)[k].values[i] = v,
            Ref::Patch(t, i) => self.song.tracks[t].patch.values[i] = v,
            Ref::Mix(t, i) => self.song.tracks[t].mix[i] = v,
            Ref::Master(i) => self.song.master[i] = v,
        }
    }
    pub fn focused(&self) -> Option<Ref> {
        match self.focus {
            Pane::Sound => self.current().map(|d| Self::device_ref(d, self.param)),
            Pane::Mix if self.on_master => Some(Ref::Master(self.master_row)),
            Pane::Mix => self.tr().map(|_| Ref::Mix(self.track, self.mix_row)),
            _ => None,
        }
    }
    pub fn point_at(&mut self, r: Ref) {
        match r {
            Ref::Fx(_, _, i) | Ref::Patch(_, i) => self.param = i,
            Ref::Mix(t, i) => (self.track, self.mix_row, self.on_master) = (t, i, false),
            Ref::Master(i) => (self.master_row, self.on_master) = (i, true),
        }
    }

    /// The parameters of the selected pad, for a synth in which each pad has its own.
    pub fn pad_page(&self) -> Option<std::ops::Range<usize>> {
        match self.current()? {
            Device::Synth(t) => self.song.tracks[t].patch.kind.info().page(self.roll.pitch),
            Device::Fx(..) => None,
        }
    }

    /// The parameters that are shown: all of them, or those of the selected pad and of the kit.
    pub fn shown_params(&self) -> Vec<usize> {
        let Some(d) = self.current() else { return vec![] };
        let n = self.device_info(d).0.len();
        let (Device::Synth(t), Some(page)) = (d, self.pad_page()) else { return (0..n).collect() };
        let info = self.song.tracks[t].patch.kind.info();
        page.chain((0..n).filter(|i| info.pad_of(info.params[*i].group).is_none())).collect()
    }

    /// Moves the parameter cursor to the same parameter of the pad that is selected now.
    pub fn align_param(&mut self) {
        let Some(page) = self.pad_page() else { return };
        if !page.contains(&self.param) && !self.shown_params().contains(&self.param) {
            self.param = page.start + self.param % page.len();
        }
    }

    fn step_pad(&mut self, d: i32) {
        let Some(pads) = self.tr().filter(|_| !self.on_master).map(|t| t.patch.kind.info().pads) else { return };
        if pads.is_empty() {
            return;
        }
        let n = pads.len() as i32;
        let now = pads.iter().position(|p| p.pitch == self.roll.pitch).map_or(0, |i| i as i32 + d);
        self.roll.pitch = pads[now.rem_euclid(n) as usize].pitch;
        self.preview(self.roll.pitch, 110);
    }

    /// Replaces the sound of the selected pad. Its choke group and pan belong to the kit.
    fn set_pad(&mut self, values: &[f32]) {
        let (Some(page), Some(Device::Synth(t))) = (self.pad_page(), self.current()) else { return };
        self.mark("");
        let patch = &mut self.song.tracks[t].patch;
        for (i, v) in page.zip(values) {
            if !matches!(patch.kind.info().params[i].name, "Choke" | "Pan") {
                patch.values[i] = *v;
            }
        }
        self.preview(self.roll.pitch, 110);
    }

    fn pad_sounds(&mut self) {
        let (Some(_), Some(Device::Synth(t))) = (self.pad_page(), self.current()) else { return };
        let info = self.song.tracks[t].patch.kind.info();
        let mut pads: Vec<_> = info.pads.iter().collect();
        // Sounds for the same pad are listed first.
        pads.sort_by_key(|p| p.pitch != self.roll.pitch);
        let items = pads.into_iter().flat_map(|p| {
            info.presets.iter().enumerate().map(move |(i, kit)| Item {
                label: format!("{} {}", p.name, kit.0),
                detail: String::new(),
                pick: Pick::PadSound(i, p.pitch),
            })
        });
        self.list("Pad sound", items.collect(), 0);
    }

    /// The index of the preset that matches a device exactly, if any.
    pub fn preset_of(&self, d: Device) -> Option<usize> {
        let (defs, presets, _, values) = self.device_info(d);
        // The balance of a send is fixed at 100% and differs from that of the preset.
        let send = matches!(d, Device::Fx(Chain::Sends, _));
        let same = |i: usize, a: f32, b: f32| a == b || send && defs[i].name == "Mix";
        expanded(defs, presets).iter().position(|v| (0..defs.len()).all(|i| same(i, v[i], values[i])))
    }

    /// Puts an instrument with one of its presets on the current track.
    fn set_instrument(&mut self, kind: Kind, i: usize) {
        if self.tr().is_none() {
            return;
        }
        self.mark("preset");
        let (name, patch) = Patch::preset(kind, i);
        let t = &mut self.song.tracks[self.track];
        // The track name follows the preset until the track is renamed.
        if Kind::ALL.iter().any(|k| k.info().presets.iter().any(|p| p.0 == t.name)) {
            t.name = name.into();
        }
        let drums = t.patch.kind.is_drums() != kind.is_drums();
        t.patch = patch;
        self.clamp();
        if drums {
            self.center();
        }
        self.audition();
    }

    fn set_preset(&mut self, i: usize) {
        match self.current() {
            Some(Device::Synth(t)) => self.set_instrument(self.song.tracks[t].patch.kind, i),
            Some(Device::Fx(c, k)) => {
                self.mark("preset");
                let slot = &mut self.chain_mut(c)[k];
                let info = slot.kind.info();
                slot.values = with_changes(info.params, info.presets[i % info.presets.len()].1);
                if c == Chain::Sends {
                    // A send has no dry part.
                    *slot = slot.clone().with("echo.mix", 1.0).with("room.mix", 1.0);
                }
            }
            None => return,
        }
        self.preset_at = i;
    }

    fn step_preset(&mut self, dir: i32) {
        let Some(d) = self.current() else { return };
        let n = self.device_info(d).1.len() as i32;
        let now = self.preset_of(d).unwrap_or(self.preset_at) as i32;
        self.set_preset((now + dir).rem_euclid(n) as usize);
    }

    pub fn audition(&mut self) {
        let home = match self.tr() {
            // The selected pad, when it is one of this kit.
            Some(t) if t.patch.kind.info().pads.iter().any(|p| p.pitch == self.roll.pitch) => self.roll.pitch,
            Some(t) => t.patch.kind.info().home,
            None => 60,
        };
        self.preview(home, 100);
    }

    // ---- Notes ----

    /// Adds notes at a clip-relative tick. A clip is made or extended when needed.
    fn insert(&mut self, at: i64, len: i64, pitches: &[u8], vel: u8) {
        if self.tr().is_none() {
            return;
        }
        let bar = self.song.bar();
        let i = match self.clip_idx() {
            Some(i) => i,
            None => {
                let t = &mut self.song.tracks[self.track];
                let start = self.cur / bar * bar;
                let start = t.clips.iter().map(Clip::end).filter(|e| *e <= self.cur).max().unwrap_or(0).max(start);
                let room = t.next_clip_start(start, None) - start;
                t.clips.push(Clip::new(start, bar.min(room)));
                t.clips.sort_by_key(|c| c.start);
                let i = t.clip_at(start).unwrap_or(0);
                self.roll.seen = Some((t.id, start));
                self.cur = start;
                i
            }
        };
        let t = &mut self.song.tracks[self.track];
        let limit = t.next_clip_start(t.clips[i].start, Some(i));
        let c = &mut t.clips[i];
        if at >= c.len {
            let want = (at / bar + 1) * bar;
            let single = c.span == c.len;
            c.len = want;
            if single || c.span < c.len {
                c.span = c.len.min(limit - c.start);
            }
        }
        if at >= c.len {
            return;
        }
        for p in pitches {
            place(&mut c.notes, Note::new(at, len.min(c.len - at), *p, vel));
        }
    }

    pub fn note_at(&self, at: i64, pitch: u8) -> Option<usize> {
        let c = self.clip()?;
        c.notes.iter().rposition(|n| n.pitch == pitch && n.start <= at && at < n.end())
    }

    pub fn add_note(&mut self, at: i64, pitch: u8) {
        self.mark("");
        let (len, vel) = (self.roll.len, self.roll.vel);
        let pitches = self.stamp_pitches(pitch);
        self.insert(at, len, &pitches, vel);
        pitches.iter().for_each(|p| self.preview(*p, vel));
    }

    /// Applies `f` to the selected notes, or to those under the cursor when none is selected.
    fn with_notes(&mut self, tag: &str, f: impl Fn(&mut Note, i64)) -> bool {
        let (at, g, pitch) = (self.roll.at, self.grid(), self.roll.pitch);
        let range = self.range_rows();
        let rows = self.rows();
        let Some(c) = self.clip() else { return false };
        let any = c.notes.iter().any(|n| n.sel);
        let chosen: Vec<bool> = c
            .notes
            .iter()
            .map(|n| match range {
                Some((a, b, hi, lo)) => {
                    let r = Self::row_of(&rows, n.pitch);
                    n.end() > a && n.start < b && r >= hi && r <= lo
                }
                None if any => n.sel,
                None => n.pitch == pitch && n.start < at + g && n.end() > at,
            })
            .collect();
        if !chosen.contains(&true) {
            return false;
        }
        self.mark(tag);
        if let Some(c) = self.clip_mut() {
            let len = c.len;
            c.notes.iter_mut().zip(chosen).filter(|(_, s)| *s).for_each(|(n, _)| f(n, len));
        }
        true
    }

    /// The keyboard range selection: ticks and rows, both ordered.
    pub fn range_rows(&self) -> Option<(i64, i64, usize, usize)> {
        let (t, r) = self.roll.anchor?;
        let row = Self::row_of(&self.rows(), self.roll.pitch);
        Some((t.min(self.roll.at), t.max(self.roll.at) + self.grid(), r.min(row), r.max(row)))
    }

    fn take_notes(&mut self, remove: bool) {
        let marked = self.with_notes("", |n, _| n.sel = true);
        if !marked {
            return;
        }
        // Selecting is not an edit; the undo step is only kept for a removal.
        let c = self.clip_mut().expect("notes were selected in this clip");
        let mut v: Vec<Note> = c.notes.iter().filter(|n| n.sel).cloned().collect();
        if remove {
            c.notes.retain(|n| !n.sel);
        } else {
            self.undo.pop();
        }
        let g = self.grid();
        let first = v.iter().map(|n| n.start).min().unwrap_or(0) / g * g;
        v.iter_mut().for_each(|n| n.start -= first);
        self.note_buf = v;
        self.roll.anchor = None;
    }

    fn move_notes(&mut self, dt: i64, dp: i32) {
        let rows = self.rows();
        let had = self.clip().is_some_and(|c| c.notes.iter().any(|n| n.sel)) || self.roll.anchor.is_some();
        let done = self.with_notes("move", |n, len| {
            n.start = (n.start + dt).clamp(0, len - 1);
            n.len = n.len.min(len - n.start);
            if dp != 0 {
                let r = Self::row_of(&rows, n.pitch) as i32 - dp;
                n.pitch = rows[r.clamp(0, rows.len() as i32 - 1) as usize];
            }
        });
        if done {
            let row = Self::row_of(&rows, self.roll.pitch) as i32 - dp;
            self.roll.pitch = rows[row.clamp(0, rows.len() as i32 - 1) as usize];
            self.roll.at = (self.roll.at + dt).max(0);
            if let Some((t, r)) = &mut self.roll.anchor {
                *t = (*t + dt).max(0);
                *r = (*r as i32 - dp).clamp(0, rows.len() as i32 - 1) as usize;
            }
            if dp != 0 && !had {
                self.preview(self.roll.pitch, self.roll.vel);
            }
            self.reveal();
        }
    }

    pub fn clear_sel(&mut self) {
        self.roll.anchor = None;
        for t in &mut self.song.tracks {
            t.clips.iter_mut().flat_map(|c| &mut c.notes).for_each(|n| n.sel = false);
        }
    }

    pub fn fill(&mut self, idea: Idea) {
        if self.tr().is_none() {
            return;
        }
        self.idea = Some(idea);
        self.seed = self.seed.wrapping_mul(0x9E37_79B1).wrapping_add(77);
        self.mark("");
        let bar = self.song.bar();
        if self.clip().is_none() {
            let t = &mut self.song.tracks[self.track];
            let start = self.cur / bar * bar;
            let start = t.clips.iter().map(Clip::end).filter(|e| *e <= self.cur).max().unwrap_or(0).max(start);
            let room = t.next_clip_start(start, None) - start;
            t.clips.push(Clip::new(start, (bar * 4).min(room)));
            t.clips.sort_by_key(|c| c.start);
            self.cur = start;
        }
        let Some((start, len)) = self.clip().map(|c| (c.start, c.len)) else { return };
        let notes = demo::generate(&self.song, idea, len, start / bar, self.seed);
        if let Some(c) = self.clip_mut() {
            c.notes = notes;
        }
        self.roll.seen = None;
    }

    // ---- Clips ----

    fn put_clip(&mut self, mut c: Clip, track: usize, at: i64) {
        c.start = at.clamp(0, MAX_TICK - c.span);
        let t = &mut self.song.tracks[track];
        t.clear_range(c.start, c.end(), None);
        t.clips.push(c);
        t.clips.sort_by_key(|c| c.start);
    }

    fn move_clip(&mut self, dt: i64, down: i32) {
        let Some(i) = self.clip_idx() else { return };
        let to = self.track as i32 + down;
        if to < 0 || to as usize >= self.song.tracks.len() {
            return;
        }
        let start = self.song.tracks[self.track].clips[i].start;
        if start + dt < 0 {
            return;
        }
        self.mark("clip");
        let c = self.song.tracks[self.track].clips.remove(i);
        self.cur += dt;
        self.track = to as usize;
        self.put_clip(c, to as usize, start + dt);
        self.reveal();
    }

    // ---- Lists and prompts ----

    /// Moves the selected track to another position. The undo step is made by the caller.
    pub fn move_track(&mut self, to: usize) {
        let t = self.song.tracks.remove(self.track);
        self.song.tracks.insert(to, t);
        self.track = to;
    }

    /// Whether the selected effect can be moved to this position in `devices()`.
    pub fn can_move_fx(&self, to: usize) -> bool {
        match (self.current(), self.devices().get(to)) {
            (Some(Device::Fx(a, _)), Some(Device::Fx(b, _))) => a == *b && a != Chain::Sends && to != self.device,
            _ => false,
        }
    }

    /// Moves the selected effect. The undo step is made by the caller.
    pub fn move_fx(&mut self, to: usize) {
        let (Some(Device::Fx(c, a)), Some(Device::Fx(_, b))) = (self.current(), self.devices().get(to).copied()) else {
            return;
        };
        let chain = self.chain_mut(c);
        let slot = chain.remove(a);
        chain.insert(b, slot);
        self.device = to;
    }

    /// A list of commands with their keys.
    fn menu(&mut self, title: &str, acts: &[Act]) {
        // Some commands have another name in each pane.
        let find = |a: &Act| {
            let mut all = BINDS.iter().filter(|b| b.act == *a);
            all.clone().find(|b| b.pane == Some(self.focus)).or_else(|| all.next())
        };
        let items = acts.iter().filter_map(find);
        let effect = matches!(self.current(), Some(Device::Fx(..)));
        let swap = if effect { "Swap effect" } else { "Swap instrument" };
        let label = |b: &Bind| if b.act == Act::Instrument { swap } else { b.name };
        let items = items.map(|b| Item { label: label(b).into(), detail: b.keys.join("  "), pick: Pick::Act(b.act) });
        self.list(title, items.collect(), 0);
    }

    pub fn track_menu(&mut self) {
        let Some(name) = self.tr().map(|t| t.name.clone()) else { return };
        // The instrument is meant, also when an effect is selected in the sound pane.
        self.device = 0;
        use Act::*;
        self.menu(&name, &[Instrument, Presets, TrackUp, TrackDown, Rename, Color, DupTrack, DelTrack]);
    }

    fn device_menu(&mut self, d: Device) {
        use Act::*;
        let name = self.device_info(d).2;
        match d {
            Device::Synth(_) if self.pad_page().is_some() => {
                self.menu(name, &[Instrument, Presets, PadSound, Copy, Paste, Mutate, AddFx]);
            }
            Device::Synth(_) => self.menu(name, &[Instrument, Presets, Mutate, AddFx]),
            Device::Fx(Chain::Sends, _) => self.menu(name, &[Presets, Bypass, Mutate]),
            Device::Fx(..) => self.menu(name, &[Instrument, Presets, Bypass, FxEarlier, FxLater, Mutate, AddFx, DelFx]),
        }
    }

    pub fn list(&mut self, title: &str, items: Vec<Item>, sel: usize) {
        self.finish_held();
        self.modal = Modal::List { title: title.into(), items, query: String::new(), sel };
    }

    fn ask(&mut self, title: &str, text: String, ask: Ask) {
        self.finish_held();
        self.modal = Modal::Text { title: title.into(), text, ask, fresh: true };
    }

    /// The items that match the query, best first, as indices.
    pub fn matches(items: &[Item], query: &str) -> Vec<usize> {
        let q = query.to_lowercase();
        let mut v: Vec<(i32, usize)> = items
            .iter()
            .enumerate()
            .filter_map(|(i, it)| fuzzy(&it.label.to_lowercase(), &q).map(|s| (s, i)))
            .collect();
        v.sort();
        v.into_iter().map(|x| x.1).collect()
    }

    /// Runs `next`, after a question if there are unsaved changes.
    fn guard(&mut self, next: Next) {
        if !self.dirty {
            return self.proceed(next);
        }
        let item = |label: &str, pick| Item { label: label.into(), detail: String::new(), pick };
        self.list(
            "Unsaved changes",
            vec![
                item("Save", Pick::SaveThen(next.clone())),
                item("Discard", Pick::DropThen(next)),
                item("Cancel", Pick::Cancel),
            ],
            0,
        );
    }

    fn proceed(&mut self, next: Next) {
        match next {
            Next::Quit => self.quit = true,
            Next::New => self.replace(Song::starter(), None),
            Next::Demo => self.replace(demo::demo(), None),
            Next::Load(p) => {
                if self.open(&p) {
                    files::add_recent(&p);
                }
            }
        }
    }

    // ---- Files ----

    fn browse(&mut self, job: Job) {
        self.finish_held();
        let folder = |p: &PathBuf| p.parent().filter(|d| !d.as_os_str().is_empty()).map(Path::to_path_buf);
        let song = self.path.as_ref().and_then(folder);
        let own = if job == Job::Export { self.exported.clone() } else { self.path.clone() };
        let last = files::last_dir(job.ext());
        let dir = if job == Job::Export { own.as_ref().and_then(folder).or(last).or(song) } else { song.or(last) };
        let stem = |p: &PathBuf| p.file_stem().map(|s| s.to_string_lossy().to_string());
        let name = match job {
            Job::Open => String::new(),
            Job::Save => self.path.as_ref().and_then(stem).unwrap_or_default(),
            Job::Export => self.path.as_ref().and_then(stem).unwrap_or("song".into()),
        };
        self.modal = Modal::Files(Box::new(Browser::new(job, dir.unwrap_or_else(files::songs_dir), own, name)));
    }

    /// Applies a result of the file browser.
    pub fn browsed(&mut self, out: Out) {
        match out {
            Out::Stay => {}
            Out::Close => self.close(),
            Out::Take(path) => {
                let Modal::Files(mut b) = std::mem::replace(&mut self.modal, Modal::None) else { return };
                let done = match b.job {
                    Job::Open => {
                        self.guard(Next::Load(path.clone()));
                        Ok(())
                    }
                    Job::Save => self.save_to(path.clone()),
                    Job::Export => self.export_to(path.clone()),
                };
                match done {
                    Ok(()) => {
                        if let Some(d) = path.parent() {
                            files::set_last_dir(b.job.ext(), d);
                        }
                    }
                    // The browser stays open, so another place can be chosen.
                    Err(e) => {
                        b.error = Some(e);
                        self.modal = Modal::Files(b);
                    }
                }
            }
        }
    }

    /// Closes any list or prompt. An action that was to follow a save is dropped.
    pub fn close(&mut self) {
        self.modal = Modal::None;
        self.after_save = None;
    }

    fn export_to(&mut self, path: PathBuf) -> Result<(), String> {
        if self.song.end() == 0 {
            return Err("the song is empty".into());
        }
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        self.exported = Some(path.clone());
        let progress = Arc::new(AtomicU32::new(0));
        let (song, file, p) = (self.song.clone(), path.clone(), progress.clone());
        let h = std::thread::spawn(move || crate::wav::export(&song, &file, &p));
        self.export = Some((progress, h, path));
        Ok(())
    }

    pub fn replace(&mut self, song: Song, path: Option<PathBuf>) {
        if self.playing() {
            self.stop();
        }
        self.song = song;
        self.path = path;
        self.dirty = false;
        self.stale = true;
        // Track ids start again from one, so all channels have to be rebuilt.
        self.known = Known::default();
        self.undo.clear();
        self.redo.clear();
        self.track = 0;
        self.cur = self.first_clip();
        self.top = 0;
        self.param = 0;
        self.device = 0;
        self.on_master = false;
        self.view_fit = true;
        self.roll.seen = None;
        self.seek(0);
        files::clear_autosave();
    }

    pub fn open(&mut self, path: &Path) -> bool {
        match files::load(path) {
            Ok(s) => {
                self.replace(s, Some(path.into()));
                true
            }
            Err(e) => {
                self.warn(format!("Could not open {}: {e}", path.display()));
                false
            }
        }
    }

    fn save_to(&mut self, path: PathBuf) -> Result<(), String> {
        files::write(&path, &self.song.to_json()).map_err(|e| e.to_string())?;
        self.say(format!("Saved {}", path.display()));
        files::add_recent(&path);
        self.path = Some(path);
        self.dirty = false;
        files::clear_autosave();
        if let Some(n) = self.after_save.take() {
            self.proceed(n);
        }
        Ok(())
    }

    pub fn pick(&mut self, p: Pick) {
        self.modal = Modal::None;
        match p {
            Pick::Act(a) => self.act(a),
            Pick::Add(k) => {
                self.mark("");
                self.track = self.song.add_track(k, 0);
                self.on_master = false;
                self.roll.seen = None;
                self.audition();
            }
            // The settings are kept when the same device is chosen again.
            Pick::Change(k) if self.tr().is_some_and(|t| t.patch.kind == k) => {}
            Pick::Change(k) => self.set_instrument(k, 0),
            Pick::PadSound(i, pitch) => {
                let Some(info) = self.tr().map(|t| t.patch.kind.info()) else { return };
                let Some(from) = info.page(pitch) else { return };
                let values = expanded(info.params, info.presets)[i][from].to_vec();
                self.set_pad(&values);
            }
            Pick::SwapFx(kind) => {
                let Some(Device::Fx(c, k)) = self.current() else { return };
                if c == Chain::Sends || self.chain(c)[k].kind == kind {
                    return;
                }
                self.mark("");
                let new = Slot::new(self.song.new_id(), kind, 0);
                let slot = &mut self.chain_mut(c)[k];
                let on = slot.on;
                *slot = new;
                slot.on = on;
                self.param = 0;
            }
            Pick::Preset(i) => self.set_preset(i),
            Pick::AddFx(kind) => {
                let chain = if self.on_master { Chain::Master } else { Chain::Track(self.track) };
                self.mark("");
                let slot = Slot::new(self.song.new_id(), kind, 0);
                // The new effect is placed after the selected device.
                let at = match self.current() {
                    Some(Device::Fx(c, k)) if c == chain => k + 1,
                    Some(Device::Synth(_)) => 0,
                    _ => self.chain(chain).len(),
                };
                self.chain_mut(chain).insert(at, slot);
                let i = self.devices().iter().position(|d| *d == Device::Fx(chain, at));
                self.open_device(i.unwrap_or(0));
            }
            Pick::Scale(s) => {
                self.mark("");
                self.song.scale = s;
            }
            Pick::Root(r) => {
                self.mark("");
                self.song.root = r;
            }
            Pick::Beats(b) => {
                self.mark("");
                self.song.beats = b;
            }
            Pick::Theme(i) => {
                self.theme = i;
                files::save_theme(i);
            }
            Pick::Idea(i) => self.fill(i),
            Pick::SaveThen(n) => {
                self.after_save = Some(n);
                self.act(Act::Save);
            }
            Pick::DropThen(n) => {
                files::clear_autosave();
                self.dirty = false;
                self.proceed(n);
            }
            Pick::Cancel => {}
        }
    }

    pub fn answer(&mut self, ask: Ask, text: &str) {
        self.modal = Modal::None;
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        match ask {
            Ask::Rename => {
                self.mark("");
                if let Some(t) = self.song.tracks.get_mut(self.track) {
                    t.name = text.chars().take(24).collect();
                }
            }
            Ask::Tempo => match text.parse::<f32>() {
                Ok(v) if v.is_finite() => self.set_tempo(v),
                _ => self.warn("Not a number"),
            },
            Ask::Swing => match text.trim_end_matches('%').trim().parse::<f32>() {
                Ok(v) if v.is_finite() => {
                    self.mark("");
                    self.song.swing = (v / 100.0).clamp(0.0, 0.7);
                }
                _ => self.warn("Not a number"),
            },
            Ask::Value(r) => match self.def(r).parse(text) {
                Some(v) => self.set(r, v),
                None => self.warn("Not a value"),
            },
        }
    }

    pub fn set_tempo(&mut self, v: f32) {
        self.mark("tempo");
        self.song.bpm = (v.clamp(30.0, 300.0) * 10.0).round() / 10.0;
    }

    /// True for the second of two quick clicks on the same cell.
    pub fn double_click(&mut self, x: u16, y: u16) -> bool {
        let hit = self.last_click.is_some_and(|c| c.0.elapsed() < Duration::from_millis(350) && (c.1, c.2) == (x, y));
        self.last_click = (!hit).then(|| (Instant::now(), x, y));
        hit
    }

    pub fn resend(&mut self) {
        self.stale = true;
    }

    // ---- Commands ----

    pub fn act(&mut self, a: Act) {
        let bar = self.song.bar();
        match a {
            Act::Play if self.playing() => self.stop(),
            Act::Play => self.play_from(self.from, self.rec),
            Act::PlayHere => {
                let at = if self.focus == Pane::Roll {
                    self.clip().map_or(self.cur, |c| c.start + self.roll.at.min(c.len - 1))
                } else {
                    self.cur
                };
                self.play_from(at, false);
            }
            Act::Home => self.seek(0),
            Act::Rec => {
                self.rec = !self.rec;
                self.keys |= self.rec;
                self.stale = true;
            }
            Act::Loop => {
                self.song.loop_on = !self.song.loop_on;
                self.stale = true;
                self.sync();
                if self.playing() {
                    // The engine decides at a seek whether the loop applies.
                    let p = self.audio.link.shared.pos();
                    if p < self.song.loop_end as f64 {
                        self.lead = p;
                        self.send(Cmd::Seek(p));
                    }
                }
            }
            Act::LoopHere => {
                let (a, b) = self.clip().map_or((self.cur / bar * bar, self.cur / bar * bar + bar), |c| (c.start, c.end()));
                self.mark("");
                (self.song.loop_start, self.song.loop_end, self.song.loop_on) = (a, b, true);
                if !self.playing() {
                    self.seek(a);
                }
            }
            Act::Click => {
                self.click = !self.click;
                self.stale = true;
            }
            Act::Tap => {
                let now = Instant::now();
                if self.taps.last().is_some_and(|t| t.elapsed() > Duration::from_secs(2)) {
                    self.taps.clear();
                }
                self.taps.push(now);
                if self.taps.len() > 8 {
                    self.taps.remove(0);
                }
                if self.taps.len() >= 3 {
                    let span = (now - self.taps[0]).as_secs_f32() / (self.taps.len() - 1) as f32;
                    self.set_tempo((60.0 / span).round());
                }
            }
            Act::Tempo => self.ask("Tempo", format!("{}", self.song.bpm), Ask::Tempo),
            Act::Swing => self.ask("Swing %", format!("{:.0}", self.song.swing * 100.0), Ask::Swing),
            Act::Panic => {
                self.held.clear();
                if self.playing() {
                    self.stop();
                }
                // New channels are built, which also ends every tail.
                self.known = Known::default();
                self.stale = true;
            }
            Act::Undo => self.swap_state(true),
            Act::Redo => self.swap_state(false),
            Act::Save => match self.path.clone() {
                Some(p) => {
                    if let Err(e) = self.save_to(p) {
                        self.after_save = None;
                        self.warn(format!("Could not save: {e}"));
                    }
                }
                None => self.browse(Job::Save),
            },
            Act::SaveAs => self.browse(Job::Save),
            Act::Open => self.browse(Job::Open),
            Act::New => self.guard(Next::New),
            Act::Demo => self.guard(Next::Demo),
            Act::Quit => self.guard(Next::Quit),
            Act::Recover => match files::recovered() {
                Some(p) => {
                    if self.dirty {
                        return self.warn("The current song has unsaved changes");
                    }
                    self.open(&p);
                    if self.path.take().is_some() {
                        self.dirty = true;
                        files::autosave(&self.song);
                        let _ = std::fs::remove_file(p);
                    }
                }
                None => self.say("Nothing to recover"),
            },
            Act::Export if self.export.is_some() => {}
            Act::Export => self.browse(Job::Export),
            Act::Scale => {
                let items = SCALES.iter().enumerate().map(|(i, s)| Item {
                    label: s.0.into(),
                    detail: s.1.iter().map(|d| NAMES[(d + self.song.root) as usize % 12]).collect::<Vec<_>>().join(" "),
                    pick: Pick::Scale(i as u8),
                });
                self.list("Scale", items.collect(), self.song.scale as usize);
            }
            Act::Root => {
                let items = NAMES.iter().enumerate().map(|(i, n)| Item {
                    label: n.to_string(),
                    detail: String::new(),
                    pick: Pick::Root(i as u8),
                });
                self.list("Key", items.collect(), self.song.root as usize);
            }
            Act::Meter => {
                let items = (2..=7).map(|n| Item { label: format!("{n}/4"), detail: String::new(), pick: Pick::Beats(n) });
                self.list("Beats per bar", items.collect(), (self.song.beats as usize).clamp(2, 7) - 2);
            }
            Act::Vibe => {
                self.mark("");
                self.seed = self.seed.wrapping_mul(0x9E37_79B1).wrapping_add(13);
                self.song.vibe = self.seed;
                let deg = SCALES[self.song.scale as usize].1;
                let names: Vec<_> = (0..4)
                    .map(|b| NAMES[(self.song.root + deg[demo::chord_degree(&self.song, b) as usize]) as usize % 12])
                    .collect();
                self.say(names.join("  "));
            }
            Act::Palette => {
                let items = BINDS
                    .iter()
                    .filter(|b| b.act != Act::Palette && b.pane.is_none_or(|p| p == self.focus))
                    .map(|b| Item { label: b.name.into(), detail: b.keys.join("  "), pick: Pick::Act(b.act) });
                self.list("", items.collect(), 0);
            }
            Act::Theme => {
                let items = THEMES.iter().enumerate().map(|(i, t)| Item {
                    label: t.name.into(),
                    detail: String::new(),
                    pick: Pick::Theme(i),
                });
                self.list("Theme", items.collect(), self.theme);
            }
            Act::Help => {
                self.finish_held();
                self.modal = Modal::Help(0);
            }
            Act::Goto(p) => {
                self.focus = p;
                if p != Pane::Song {
                    self.lower = p;
                }
                if matches!(p, Pane::Song | Pane::Roll) {
                    self.on_master = false;
                }
                self.clamp();
            }
            Act::NextPane => self.focus = if self.focus == Pane::Song { self.lower } else { Pane::Song },
            Act::Zoom => self.zoom = !self.zoom,
            Act::Keys => {
                self.finish_held();
                self.keys = !self.keys;
            }
            Act::ZoomIn | Act::ZoomOut => {
                let d = if a == Act::ZoomIn { 1 } else { -1 };
                let (v, at) = if self.focus == Pane::Roll { (&mut self.roll.view, self.roll.at) } else { (&mut self.view, self.cur) };
                // The cursor stays in its column.
                let col = v.col(at).clamp(0, v.area.width as i64);
                v.tpc = zoom_step(v.tpc, d);
                v.at = (at - col * v.tpc).max(0) / v.tpc * v.tpc;
            }
            Act::Fit if self.focus == Pane::Roll => {
                self.fit_roll();
                self.center();
            }
            Act::Fit => self.fit_song(),
            Act::PrevTrack => self.select_track(self.track as i32 - 1),
            Act::NextTrack => self.select_track(self.track as i32 + 1),
            Act::Menu => match self.current() {
                Some(d) if self.focus == Pane::Sound => self.device_menu(d),
                _ if self.on_master => {}
                _ => self.track_menu(),
            },
            Act::Instrument if self.focus == Pane::Sound && matches!(self.current(), Some(Device::Fx(..))) => {
                let Some(Device::Fx(c, k)) = self.current() else { return };
                if c == Chain::Sends {
                    return self.say("The two sends are fixed");
                }
                let kind = self.chain(c)[k].kind;
                let sel = FxKind::ALL.iter().position(|k| *k == kind).unwrap_or(0);
                self.list("Effect", fx_items(Pick::SwapFx), sel);
            }
            Act::AddTrack | Act::Instrument => {
                if a == Act::AddTrack && self.song.tracks.len() >= MAX_TRACKS {
                    return self.warn(format!("{MAX_TRACKS} tracks at most"));
                }
                if a == Act::Instrument && self.tr().is_none() {
                    return;
                }
                let items = Kind::ALL.iter().map(|k| Item {
                    label: k.info().name.into(),
                    detail: k.info().about.into(),
                    pick: if a == Act::AddTrack { Pick::Add(*k) } else { Pick::Change(*k) },
                });
                let now = self.tr().filter(|_| a == Act::Instrument).map(|t| t.patch.kind);
                let sel = Kind::ALL.iter().position(|k| Some(*k) == now).unwrap_or(0);
                self.list(if a == Act::AddTrack { "Add track" } else { "Instrument" }, items.collect(), sel);
            }
            Act::Presets => {
                if self.focus != Pane::Sound {
                    self.on_master = false;
                    self.device = 0;
                }
                let Some(d) = self.current() else { return };
                let sel = self.preset_of(d).unwrap_or(0);
                let items = self.device_info(d).1.iter().enumerate().map(|(i, p)| Item {
                    label: p.0.into(),
                    detail: String::new(),
                    pick: Pick::Preset(i),
                });
                self.list("Preset", items.collect(), sel);
            }
            Act::Ideas => {
                if self.tr().is_none() {
                    return;
                }
                let set = if self.drums() { Idea::DRUMS } else { Idea::TONAL };
                let items = set.iter().map(|i| Item { label: i.name().into(), detail: String::new(), pick: Pick::Idea(*i) });
                self.list("Idea", items.collect(), 0);
            }
            Act::Again => {
                let set = if self.drums() { Idea::DRUMS } else { Idea::TONAL };
                match self.idea.filter(|i| set.contains(i)) {
                    Some(i) => self.fill(i),
                    None => self.act(Act::Ideas),
                }
            }
            // Without tracks, only the master section can be edited.
            _ if self.song.tracks.is_empty() => {
                use Act::{Down, Enter, Less, More, MuchLess, MuchMore, Reset, Up};
                if self.focus == Pane::Sound && self.on_master {
                    self.act_params(a);
                } else if self.focus == Pane::Mix {
                    self.on_master = true;
                    if matches!(a, Up | Down | Less | More | MuchLess | MuchMore | Reset | Enter) {
                        self.act_params(a);
                    }
                }
            }
            Act::Mute | Act::Solo => {
                if self.on_master && self.focus == Pane::Mix {
                    return;
                }
                self.mark("");
                if let Some(t) = self.song.tracks.get_mut(self.track) {
                    let flag = if a == Act::Mute { &mut t.mute } else { &mut t.solo };
                    *flag = !*flag;
                }
            }
            Act::DupTrack => {
                if self.song.tracks.len() >= MAX_TRACKS {
                    return self.warn(format!("{MAX_TRACKS} tracks at most"));
                }
                self.mark("");
                let mut t = self.song.tracks[self.track].clone();
                t.id = self.song.new_id();
                t.fx.iter_mut().for_each(|f| f.id = 0);
                self.track += 1;
                self.song.tracks.insert(self.track, t);
                self.song.assign_ids();
            }
            Act::DelTrack => {
                self.mark("");
                let t = self.song.tracks.remove(self.track);
                self.say(format!("Deleted {}", t.name));
                self.clamp();
            }
            Act::TrackUp | Act::TrackDown => {
                let to = self.track as i32 + if a == Act::TrackUp { -1 } else { 1 };
                if to >= 0 && (to as usize) < self.song.tracks.len() {
                    self.mark("");
                    self.move_track(to as usize);
                }
            }
            Act::Rename => self.ask("Rename", self.song.tracks[self.track].name.clone(), Ask::Rename),
            Act::Color => {
                self.mark("color");
                let t = &mut self.song.tracks[self.track];
                t.color = (t.color + 1) % 8;
            }
            _ => match self.focus {
                Pane::Song => self.act_song(a, bar),
                Pane::Roll => self.act_roll(a, bar),
                Pane::Sound | Pane::Mix => self.act_params(a),
            },
        }
    }

    pub fn select_track(&mut self, i: i32) {
        let n = self.song.tracks.len() as i32;
        if n == 0 {
            return;
        }
        self.finish_held();
        if self.on_master {
            self.device = 0;
        }
        self.track = i.clamp(0, n - 1) as usize;
        self.on_master = false;
        self.clamp();
    }

    fn act_song(&mut self, a: Act, bar: i64) {
        let here = self.cur / bar * bar;
        match a {
            Act::Up => self.select_track(self.track as i32 - 1),
            Act::Down => self.select_track(self.track as i32 + 1),
            Act::Left => self.cur = if self.cur > here { here } else { (here - bar).max(0) },
            Act::Right => self.cur = (here + bar).min(MAX_TICK - bar),
            Act::First => self.cur = 0,
            Act::Last => self.cur = (self.song.end() - bar).max(0),
            Act::FarLeft | Act::FarRight => {
                let t = &self.song.tracks[self.track];
                let edges = t.clips.iter().flat_map(|c| [c.start, c.end()]);
                self.cur = if a == Act::FarLeft {
                    edges.filter(|e| *e < self.cur).max().unwrap_or(0)
                } else {
                    edges.filter(|e| *e > self.cur).min().unwrap_or(self.cur)
                };
            }
            Act::Enter => {
                if self.clip().is_none() {
                    self.mark("");
                    let t = &mut self.song.tracks[self.track];
                    let start = t.clips.iter().map(Clip::end).filter(|e| *e <= self.cur).max().unwrap_or(0).max(here);
                    let room = t.next_clip_start(start, None) - start;
                    t.clips.push(Clip::new(start, (bar * 2).min(room)));
                    t.clips.sort_by_key(|c| c.start);
                    self.cur = start;
                }
                self.act(Act::Goto(Pane::Roll));
            }
            Act::Delete | Act::Cut => {
                if let Some(i) = self.clip_idx() {
                    self.mark("");
                    self.clip_buf = Some(self.song.tracks[self.track].clips.remove(i));
                }
            }
            Act::Copy => {
                if let Some(c) = self.clip().cloned() {
                    self.clip_buf = Some(c);
                    self.say("Copied");
                }
            }
            Act::Paste => {
                if let Some(c) = self.clip_buf.clone() {
                    self.mark("");
                    let end = here + c.span;
                    self.put_clip(c, self.track, here);
                    self.cur = end;
                }
            }
            Act::Duplicate => {
                if let Some(c) = self.clip().cloned() {
                    self.mark("");
                    let at = c.end();
                    self.put_clip(c, self.track, at);
                    self.cur = at;
                }
            }
            Act::MoveLeft => self.move_clip(-bar, 0),
            Act::MoveRight => self.move_clip(bar, 0),
            Act::MoveUp => self.move_clip(0, -1),
            Act::MoveDown => self.move_clip(0, 1),
            Act::Shorter | Act::Longer => {
                let Some(i) = self.clip_idx() else { return };
                self.mark("span");
                let t = &mut self.song.tracks[self.track];
                let limit = t.next_clip_start(t.clips[i].start, Some(i));
                let c = &mut t.clips[i];
                let end = c.end();
                let new = if a == Act::Longer { (end / bar + 1) * bar } else { (end + bar - 1) / bar * bar - bar };
                c.span = (new.min(limit) - c.start).max(bar.min(c.span));
                self.cur = self.cur.min(c.end() - 1).max(c.start);
            }
            Act::Split => {
                let Some(i) = self.clip_idx() else { return };
                let cur = self.cur;
                let t = &self.song.tracks[self.track];
                if t.clips[i].start == cur {
                    return self.say("The cursor is at the clip start");
                }
                self.mark("");
                let t = &mut self.song.tracks[self.track];
                let right = split_right(&t.clips[i], cur);
                t.clips[i].span = cur - t.clips[i].start;
                t.clips.insert(i + 1, right);
            }
            _ => {}
        }
        self.reveal();
    }

    fn act_roll(&mut self, a: Act, bar: i64) {
        let g = self.grid();
        let rows = self.rows();
        let row = Self::row_of(&rows, self.roll.pitch) as i32;
        let go = |app: &mut Self, to: i32| {
            let to = to.clamp(0, rows.len() as i32 - 1) as usize;
            if rows[to] != app.roll.pitch {
                app.roll.pitch = rows[to];
                app.preview(rows[to], app.roll.vel);
            }
        };
        match a {
            Act::Up => go(self, row - 1),
            Act::Down => go(self, row + 1),
            Act::FarUp | Act::FarDown => {
                let up = a == Act::FarUp;
                if self.drums() {
                    go(self, row + if up { -4 } else { 4 });
                } else {
                    let p = (self.roll.pitch as i32 + if up { 12 } else { -12 }).clamp(0, 127);
                    go(self, Self::row_of(&rows, p as u8) as i32);
                }
            }
            Act::Left => self.roll.at = ((self.roll.at - 1).div_euclid(g) * g).max(0),
            Act::Right => self.roll.at = (self.roll.at / g + 1) * g,
            Act::FarLeft => self.roll.at = ((self.roll.at - 1).div_euclid(PPQ) * PPQ).max(0),
            Act::FarRight => self.roll.at = (self.roll.at / PPQ + 1) * PPQ,
            Act::First => self.roll.at = 0,
            Act::Last => self.roll.at = self.clip().map_or(0, |c| (c.len - g).max(0)),
            Act::Enter => {
                let p = self.roll.pitch;
                match self.note_at(self.roll.at, p) {
                    Some(i) => {
                        self.mark("");
                        if let Some(c) = self.clip_mut() {
                            c.notes.remove(i);
                        }
                    }
                    None => self.add_note(self.roll.at, p),
                }
            }
            Act::Delete => {
                self.with_notes("", |n, _| n.len = 0);
                if let Some(c) = self.clip_mut() {
                    c.notes.retain(|n| n.len > 0);
                }
                self.roll.anchor = None;
            }
            Act::Copy => self.take_notes(false),
            Act::Cut => self.take_notes(true),
            Act::Paste => {
                let v = self.note_buf.clone();
                if v.is_empty() {
                    return;
                }
                self.mark("");
                self.clear_sel();
                let at = self.roll.at;
                for n in &v {
                    self.insert(at + n.start, n.len, &[n.pitch], n.vel);
                }
                let end = v.iter().map(Note::end).max().unwrap_or(0);
                self.roll.at = at + (end + g - 1) / g * g;
            }
            Act::Duplicate => {
                let range = self.roll.anchor.is_some();
                let span = self.range_rows();
                self.take_notes(false);
                let v = self.note_buf.clone();
                let Some(c) = self.clip().filter(|_| !v.is_empty()) else { return };
                let first = c.notes.iter().filter(|n| n.sel).map(|n| n.start).min().unwrap_or(0) / g * g;
                let end = v.iter().map(Note::end).max().unwrap_or(0);
                // A range is repeated at its own length, so that rests at its end are kept.
                let (from, step) = match span {
                    Some((a, b, _, _)) if range => (first, b - a),
                    _ => (first, (end + g - 1) / g * g),
                };
                self.mark("");
                self.clear_sel();
                for n in &v {
                    self.insert(from + step + n.start, n.len, &[n.pitch], n.vel);
                    let at = from + step + n.start;
                    if let Some(c) = self.clip_mut() {
                        c.notes.iter_mut().filter(|m| m.start == at && m.pitch == n.pitch).for_each(|m| m.sel = true);
                    }
                }
                self.roll.at = from + step;
            }
            Act::MoveUp => self.move_notes(0, 1),
            Act::MoveDown => self.move_notes(0, -1),
            Act::MoveLeft => self.move_notes(-g, 0),
            Act::MoveRight => self.move_notes(g, 0),
            Act::Shorter | Act::Longer => {
                let d = if a == Act::Longer { g } else { -g };
                let size = |n: i64| if n + d > 0 { n + d } else { n };
                if !self.with_notes("len", |n, len| n.len = size(n.len).min(len - n.start)) {
                    self.roll.len = size(self.roll.len).min(PPQ * 16);
                } else if let Some(i) = self.note_at(self.roll.at, self.roll.pitch) {
                    self.roll.len = self.clip().map_or(g, |c| c.notes[i].len);
                }
            }
            Act::Softer | Act::Louder => {
                let d = if a == Act::Louder { 6 } else { -6 };
                let f = |v: u8| (v as i32 + d).clamp(1, 127) as u8;
                if !self.with_notes("vel", |n, _| n.vel = f(n.vel)) {
                    self.roll.vel = f(self.roll.vel);
                }
            }
            Act::GridUp | Act::GridDown => {
                let i = self.roll.grid as i32 + if a == Act::GridDown { 1 } else { -1 };
                self.roll.grid = i.clamp(0, GRIDS.len() as i32 - 1) as usize;
                let g = self.grid();
                self.roll.at = self.roll.at / g * g;
                self.roll.len = g;
            }
            Act::Stamp => self.roll.stamp = (self.roll.stamp + 1) % STAMPS.len(),
            Act::Fold | Act::Half => {
                if a == Act::Fold {
                    self.roll.fold = !self.roll.fold;
                } else {
                    self.roll.half = !self.roll.half;
                }
                let rows = self.rows();
                let row = Self::row_of(&rows, self.roll.pitch);
                self.roll.pitch = rows[row];
                self.roll.top = row.saturating_sub(self.roll_height() / 2);
                self.roll.anchor = None;
            }
            Act::Ghosts => self.roll.ghosts = !self.roll.ghosts,
            Act::Range => {
                let here = (self.roll.at, row as usize);
                self.roll.anchor = if self.roll.anchor.is_some() { None } else { Some(here) };
            }
            Act::All => {
                if let Some(c) = self.clip_mut() {
                    c.notes.iter_mut().for_each(|n| n.sel = true);
                }
            }
            Act::Back => {
                if self.roll.anchor.is_some() || self.clip().is_some_and(|c| c.notes.iter().any(|n| n.sel)) {
                    self.clear_sel();
                } else {
                    self.focus = Pane::Song;
                }
            }
            Act::Quantize => {
                let any = self.clip().is_some_and(|c| c.notes.iter().any(|n| n.sel)) || self.roll.anchor.is_some();
                if !any {
                    self.act(Act::All);
                }
                self.with_notes("", |n, len| {
                    n.start = ((n.start + g / 2) / g * g).min(len - 1).max(0);
                    n.len = n.len.min(len - n.start);
                });
                if !any {
                    self.clear_sel();
                }
            }
            Act::PatShorter | Act::PatLonger | Act::PatDouble => {
                let Some(i) = self.clip_idx() else { return };
                self.mark("pattern");
                let t = &mut self.song.tracks[self.track];
                let limit = t.next_clip_start(t.clips[i].start, Some(i)) - t.clips[i].start;
                let c = &mut t.clips[i];
                let single = c.span == c.len;
                let old = c.len;
                c.len = match a {
                    Act::PatShorter => (c.len - bar).max(bar.min(c.len)),
                    Act::PatLonger => c.len + bar,
                    _ => c.len * 2,
                }
                .min(PPQ * 4 * 64);
                if a == Act::PatDouble && c.len == old * 2 {
                    let copy: Vec<Note> = c.notes.iter().map(|n| Note { start: n.start + old, ..n.clone() }).collect();
                    c.notes.extend(copy);
                }
                // Hidden notes past the end are kept, so that shortening can be reverted.
                if single {
                    c.span = c.len.min(limit);
                }
                self.fit_roll();
            }
            _ => {}
        }
        if !matches!(a, Act::PatShorter | Act::PatLonger | Act::PatDouble) {
            self.reveal();
        }
    }

    fn act_params(&mut self, a: Act) {
        let sound = self.focus == Pane::Sound;
        let step = |i: usize, d: i32, n: usize| (i as i32 + d).clamp(0, n as i32 - 1) as usize;
        match a {
            Act::Up | Act::Down => {
                let d = if a == Act::Up { -1 } else { 1 };
                if sound {
                    let shown = self.shown_params();
                    let now = shown.iter().position(|i| *i == self.param).unwrap_or(0);
                    if !shown.is_empty() {
                        self.param = shown[step(now, d, shown.len())];
                    }
                } else if self.on_master {
                    self.master_row = step(self.master_row, d, MASTER.len());
                } else {
                    self.mix_row = step(self.mix_row, d, MIX.len());
                }
            }
            Act::PrevPad => self.step_pad(-1),
            Act::NextPad => self.step_pad(1),
            Act::PadSound => self.pad_sounds(),
            Act::Copy => {
                let (Some(page), Some(Device::Synth(t))) = (self.pad_page(), self.current()) else { return };
                let patch = &self.song.tracks[t].patch;
                self.pad_copy = Some((patch.kind, patch.values[page].to_vec()));
                self.say("Copied the pad");
            }
            Act::Paste => {
                let kind = self.tr().map(|t| t.patch.kind);
                if let Some((_, v)) = self.pad_copy.clone().filter(|c| Some(c.0) == kind) {
                    self.set_pad(&v);
                }
            }
            Act::PrevDevice => self.open_device(self.device.saturating_sub(1)),
            Act::NextDevice => self.open_device(self.device + 1),
            Act::AddFx => {
                let chain = if self.on_master { Chain::Master } else { Chain::Track(self.track) };
                if self.chain(chain).len() >= MAX_CHAIN {
                    return self.warn(format!("{MAX_CHAIN} effects at most"));
                }
                self.list("Add effect", fx_items(Pick::AddFx), 0);
            }
            Act::DelFx | Act::FxEarlier | Act::FxLater | Act::Bypass => {
                let Some(Device::Fx(c, k)) = self.current() else { return };
                if a == Act::Bypass {
                    self.mark("");
                    let s = &mut self.chain_mut(c)[k];
                    s.on = !s.on;
                } else if c == Chain::Sends {
                    self.say("The two sends are fixed");
                } else if a == Act::DelFx {
                    self.mark("");
                    self.chain_mut(c).remove(k);
                    self.open_device(self.device);
                } else {
                    let to = if a == Act::FxLater { k + 1 } else { k.wrapping_sub(1) };
                    if to < self.chain(c).len() {
                        self.mark("");
                        self.move_fx(if to > k { self.device + 1 } else { self.device - 1 });
                    }
                }
            }
            Act::FarUp | Act::FarDown => {
                let Some(d) = self.current() else { return };
                let defs = self.device_info(d).0;
                let shown = self.shown_params();
                let now = shown.iter().position(|i| *i == self.param).unwrap_or(0);
                let group = |i: usize| defs[shown[i]].group;
                let to = if a == Act::FarDown {
                    (now..shown.len()).find(|i| group(*i) != group(now)).unwrap_or(now)
                } else {
                    let before = (0..now).rev().find(|i| group(*i) != group(now));
                    before.map_or(0, |b| (0..=b).rev().take_while(|i| group(*i) == group(b)).last().unwrap_or(0))
                };
                self.param = shown[to];
            }
            Act::Left if self.on_master => {
                self.on_master = self.song.tracks.is_empty();
                self.device = 0;
                self.track = self.song.tracks.len().saturating_sub(1);
            }
            Act::Left => self.select_track(self.track as i32 - 1),
            Act::Right if self.track + 1 >= self.song.tracks.len() => (self.on_master, self.device) = (true, 0),
            Act::Right => self.select_track(self.track as i32 + 1),
            Act::PrevPreset => self.step_preset(-1),
            Act::NextPreset => self.step_preset(1),
            Act::Mutate => {
                let Some(d) = self.current() else { return };
                self.seed = self.seed.wrapping_mul(0x9E37_79B1).wrapping_add(5);
                let (defs, presets, ..) = self.device_info(d);
                let values = demo::mutate(defs, presets, self.seed);
                if let Some(page) = self.pad_page() {
                    // Only the selected pad is changed.
                    let new = values[page].to_vec();
                    return self.set_pad(&new);
                }
                self.mark("");
                match d {
                    Device::Synth(t) => self.song.tracks[t].patch.values = values,
                    Device::Fx(c, k) => self.chain_mut(c)[k].values = values,
                }
                self.audition();
            }
            _ => {
                let Some(r) = self.focused() else { return };
                let (d, v) = (self.def(r), self.get(r));
                match a {
                    Act::Less => self.set(r, d.nudge(v, -1.0, 100.0)),
                    Act::More => self.set(r, d.nudge(v, 1.0, 100.0)),
                    Act::MuchLess => self.set(r, d.nudge(v, -10.0, 100.0)),
                    Act::MuchMore => self.set(r, d.nudge(v, 10.0, 100.0)),
                    Act::Reset => self.set(r, d.def),
                    Act::Enter => self.ask(d.name, d.show(v), Ask::Value(r)),
                    _ => {}
                }
            }
        }
    }
}

/// Adds a note. One that starts at the same time with the same pitch is replaced, and one
/// that is still sounding is cut. The new note ends at the latest where the next one starts.
pub fn place(notes: &mut Vec<Note>, mut n: Note) {
    let next = notes.iter().filter(|m| m.pitch == n.pitch && m.start > n.start).map(|m| m.start).min();
    n.len = n.len.min(next.map_or(n.len, |s| s - n.start));
    notes.retain(|m| !(m.pitch == n.pitch && m.start == n.start));
    for m in notes.iter_mut().filter(|m| m.pitch == n.pitch && m.start < n.start && m.end() > n.start) {
        m.len = n.start - m.start;
    }
    notes.push(n);
    notes.sort_by_key(|n| (n.start, n.pitch));
}

/// All effects, for a list.
fn fx_items(pick: fn(FxKind) -> Pick) -> Vec<Item> {
    let item = |k: &FxKind| Item { label: k.info().name.into(), detail: k.info().about.into(), pick: pick(*k) };
    FxKind::ALL.iter().map(item).collect()
}

/// Subsequence match. A lower score is better.
pub fn fuzzy(text: &str, q: &str) -> Option<i32> {
    if let Some(i) = text.find(q) {
        return Some(i as i32);
    }
    let mut score = 100;
    let mut rest = text.char_indices();
    let mut last = 0;
    for c in q.chars() {
        let (i, _) = rest.find(|(_, t)| *t == c)?;
        score += (i - last) as i32;
        last = i;
    }
    Some(score)
}
