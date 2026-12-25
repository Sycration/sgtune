//! The song model: tracks, clips and notes. All times are in ticks.

use crate::fx::{FxKind, MAX_CHAIN, Slot};
use crate::params::{self, Curve, Defs, Unit, p, pct};
use crate::synth::{Kind, Patch};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const PPQ: i64 = 480;
pub const MAX_TRACKS: usize = 32;
/// Upper bound on song length, about 2000 bars.
pub const MAX_TICK: i64 = PPQ * 4 * 2000;

pub const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

pub const SCALES: &[(&str, &[u8])] = &[
    ("minor", &[0, 2, 3, 5, 7, 8, 10]),
    ("major", &[0, 2, 4, 5, 7, 9, 11]),
    ("dorian", &[0, 2, 3, 5, 7, 9, 10]),
    ("phrygian", &[0, 1, 3, 5, 7, 8, 10]),
    ("lydian", &[0, 2, 4, 6, 7, 9, 11]),
    ("mixolydian", &[0, 2, 4, 5, 7, 9, 10]),
    ("harm. minor", &[0, 2, 3, 5, 7, 8, 11]),
    ("minor penta", &[0, 3, 5, 7, 10]),
    ("major penta", &[0, 2, 4, 7, 9]),
    ("blues", &[0, 3, 5, 6, 7, 10]),
    ("chromatic", &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]),
];

pub fn pitch_name(p: u8) -> String {
    format!("{}{}", NAMES[p as usize % 12], p as i32 / 12 - 1)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    #[serde(rename = "t")]
    pub start: i64,
    #[serde(rename = "d")]
    pub len: i64,
    #[serde(rename = "p")]
    pub pitch: u8,
    #[serde(rename = "v")]
    pub vel: u8,
    #[serde(skip)]
    pub sel: bool,
}

impl Note {
    pub fn new(start: i64, len: i64, pitch: u8, vel: u8) -> Self {
        Self { start, len, pitch, vel, sel: false }
    }
    pub fn end(&self) -> i64 {
        self.start + self.len
    }
}

/// A pattern of `len` ticks, repeated to fill `span` ticks of the timeline.
#[derive(Clone, Serialize, Deserialize)]
pub struct Clip {
    pub start: i64,
    pub span: i64,
    pub len: i64,
    pub notes: Vec<Note>,
}

impl Clip {
    pub fn new(start: i64, len: i64) -> Self {
        Self { start, span: len, len, notes: vec![] }
    }
    pub fn end(&self) -> i64 {
        self.start + self.span
    }
    pub fn has(&self, t: i64) -> bool {
        t >= self.start && t < self.end()
    }
}

pub const MIX: Defs = &[
    p("mix", "Level", -60.0, 6.0, -6.0, Curve::Lin, Unit::Db),
    p("mix", "Pan", -1.0, 1.0, 0.0, Curve::Lin, Unit::Pan),
    p("mix", "Tone", -1.0, 1.0, 0.0, Curve::Lin, Unit::Pct),
    pct("mix", "Duck", 0.0),
    pct("mix", "Delay", 0.0),
    pct("mix", "Reverb", 0.1),
];
pub mod mix {
    pub const LEVEL: usize = 0;
    pub const PAN: usize = 1;
    pub const TONE: usize = 2;
    pub const DUCK: usize = 3;
    pub const DELAY: usize = 4;
    pub const REVERB: usize = 5;
}

pub const MASTER: Defs = &[p("Master", "Level", -60.0, 6.0, 0.0, Curve::Lin, Unit::Db)];

/// The two shared effects that are fed by the strips.
pub const SENDS: [FxKind; 2] = [FxKind::Delay, FxKind::Reverb];

fn default_sends() -> Vec<Slot> {
    SENDS.map(|k| Slot::new(0, k, 0).with("echo.mix", 1.0).with("room.mix", 1.0)).into()
}

macro_rules! map_serde {
    ($m:ident, $defs:expr) => {
        mod $m {
            use super::*;
            pub fn serialize<S: serde::Serializer>(v: &[f32], s: S) -> Result<S::Ok, S::Error> {
                params::to_map($defs, v).serialize(s)
            }
            pub fn deserialize<'d, D: serde::Deserializer<'d>>(d: D) -> Result<Vec<f32>, D::Error> {
                Ok(params::from_map($defs, &BTreeMap::deserialize(d)?))
            }
        }
    };
}
map_serde!(mix_serde, MIX);
map_serde!(master_serde, MASTER);

#[derive(Clone, Serialize, Deserialize)]
pub struct Track {
    #[serde(skip)]
    pub id: u32,
    pub name: String,
    pub color: u8,
    pub patch: Patch,
    #[serde(with = "mix_serde")]
    pub mix: Vec<f32>,
    /// Effects between the instrument and the mixer strip, in order.
    #[serde(default)]
    pub fx: Vec<Slot>,
    pub mute: bool,
    pub solo: bool,
    pub clips: Vec<Clip>,
}

impl Track {
    pub fn clip_at(&self, t: i64) -> Option<usize> {
        self.clips.iter().position(|c| c.has(t))
    }
    /// The start of the first clip after `t`, other than `skip`.
    pub fn next_clip_start(&self, t: i64, skip: Option<usize>) -> i64 {
        let later = self.clips.iter().enumerate().filter(|(i, c)| Some(*i) != skip && c.start >= t);
        later.map(|(_, c)| c.start).min().unwrap_or(MAX_TICK)
    }
    /// Makes room for `[a, b)` by trimming or removing clips other than `skip`.
    pub fn clear_range(&mut self, a: i64, b: i64, skip: Option<usize>) {
        let mut out = Vec::with_capacity(self.clips.len());
        for (i, c) in self.clips.drain(..).enumerate() {
            if Some(i) == skip || c.end() <= a || c.start >= b {
                out.push(c);
                continue;
            }
            if c.start < a {
                let mut left = c.clone();
                left.span = a - c.start;
                out.push(left);
            }
            if c.end() > b {
                out.push(split_right(&c, b));
            }
        }
        out.sort_by_key(|c| c.start);
        self.clips = out;
    }
}

/// The part of `c` from absolute tick `at` onward, with its pattern rotated to match.
pub fn split_right(c: &Clip, at: i64) -> Clip {
    let shift = (at - c.start).rem_euclid(c.len);
    let mut r = c.clone();
    r.span = c.end() - at;
    r.start = at;
    if shift != 0 {
        for n in &mut r.notes {
            n.start = (n.start - shift).rem_euclid(c.len);
            n.len = n.len.min(c.len - n.start).max(1);
        }
    }
    r
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Song {
    pub bpm: f32,
    pub beats: u8,
    pub root: u8,
    pub scale: u8,
    pub swing: f32,
    pub loop_on: bool,
    pub loop_start: i64,
    pub loop_end: i64,
    /// Seed of the chord progression shared by all generated parts.
    pub vibe: u32,
    #[serde(with = "master_serde")]
    pub master: Vec<f32>,
    /// Always two slots, with the kinds in `SENDS`.
    #[serde(default = "default_sends")]
    pub sends: Vec<Slot>,
    /// The master chain, before the level and the limiter.
    #[serde(default)]
    pub fx: Vec<Slot>,
    pub tracks: Vec<Track>,
    #[serde(skip)]
    pub next_id: u32,
}

impl Song {
    pub fn empty() -> Self {
        let mut s = Self {
            bpm: 120.0,
            beats: 4,
            root: 9,
            scale: 0,
            swing: 0.0,
            loop_on: true,
            loop_start: 0,
            loop_end: PPQ * 16,
            vibe: 1,
            master: params::defaults(MASTER),
            sends: default_sends(),
            fx: vec![Slot::new(0, FxKind::Compressor, 1)],
            tracks: vec![],
            next_id: 1,
        };
        s.assign_ids();
        s
    }

    pub fn new_id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id - 1
    }

    pub fn slots_mut(&mut self) -> impl Iterator<Item = &mut Slot> {
        let tracks = self.tracks.iter_mut().flat_map(|t| &mut t.fx);
        self.sends.iter_mut().chain(&mut self.fx).chain(tracks)
    }

    /// Gives an id to every slot without one.
    pub fn assign_ids(&mut self) {
        let mut next = self.next_id;
        for s in self.slots_mut().filter(|s| s.id == 0) {
            s.id = next;
            next += 1;
        }
        self.next_id = next;
    }

    pub fn bar(&self) -> i64 {
        self.beats as i64 * PPQ
    }

    pub fn end(&self) -> i64 {
        self.tracks.iter().flat_map(|t| &t.clips).map(Clip::end).max().unwrap_or(0)
    }

    pub fn in_scale(&self, pitch: u8) -> bool {
        SCALES[self.scale as usize].1.contains(&((pitch + 12 - self.root) % 12))
    }

    /// The pitch `n` scale degrees above `pitch`; an out-of-scale pitch is first moved down.
    pub fn degree_up(&self, pitch: u8, n: i32) -> u8 {
        let deg = SCALES[self.scale as usize].1;
        let rel = pitch as i32 - self.root as i32;
        let (oct, pc) = (rel.div_euclid(12), rel.rem_euclid(12) as u8);
        let i = deg.iter().rposition(|d| *d <= pc).unwrap_or(0) as i32 + n;
        let l = deg.len() as i32;
        let v = self.root as i32 + (oct + i.div_euclid(l)) * 12 + deg[i.rem_euclid(l) as usize] as i32;
        v.clamp(0, 127) as u8
    }

    pub fn add_track(&mut self, kind: Kind, preset: usize) -> usize {
        let used: Vec<u8> = self.tracks.iter().map(|t| t.color).collect();
        let color = (0..8).min_by_key(|c| used.iter().filter(|u| *u == c).count()).unwrap_or(0);
        let (name, patch) = Patch::preset(kind, preset);
        let mut mix = params::defaults(MIX);
        if kind.is_drums() {
            mix[mix::REVERB] = 0.03;
        }
        let id = self.new_id();
        self.tracks.push(Track {
            id,
            name: name.into(),
            color,
            patch,
            mix,
            fx: vec![],
            mute: false,
            solo: false,
            clips: vec![],
        });
        self.tracks.len() - 1
    }

    pub fn starter() -> Self {
        let mut s = Self::empty();
        for (kind, preset) in [(Kind::DrumKit, 0), (Kind::Subtractive, 0), (Kind::Fm4, 0), (Kind::PluckedString, 0)] {
            s.add_track(kind, preset);
        }
        s
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("the song model contains only serializable types")
    }

    /// Parses a file and repairs any value that is out of range.
    pub fn from_json(text: &str) -> Result<Self, String> {
        let mut s: Song = serde_json::from_str(text).map_err(|e| e.to_string())?;
        s.bpm = if s.bpm.is_finite() { s.bpm.clamp(30.0, 300.0) } else { 120.0 };
        s.beats = s.beats.clamp(1, 12);
        s.root %= 12;
        s.scale = s.scale.min(SCALES.len() as u8 - 1);
        s.swing = if s.swing.is_finite() { s.swing.clamp(0.0, 0.7) } else { 0.0 };
        s.loop_start = s.loop_start.clamp(0, MAX_TICK - PPQ);
        s.loop_end = s.loop_end.clamp(s.loop_start + PPQ / 4, MAX_TICK);
        s.tracks.truncate(MAX_TRACKS);
        for (i, t) in s.tracks.iter_mut().enumerate() {
            t.id = i as u32 + 1;
            t.color %= 8;
            t.fx.truncate(MAX_CHAIN);
            t.clips.retain(|c| c.len > 0 && c.span > 0 && c.start >= 0 && c.start < MAX_TICK);
            t.clips.sort_by_key(|c| c.start);
            let mut edge = 0;
            t.clips.retain_mut(|c| {
                c.len = c.len.clamp(PPQ / 8, MAX_TICK);
                c.span = c.span.min(MAX_TICK - c.start);
                c.notes.retain(|n| n.start >= 0 && n.start < c.len && n.len > 0 && n.pitch < 128);
                for n in &mut c.notes {
                    n.vel = n.vel.clamp(1, 127);
                    n.len = n.len.min(c.len);
                }
                let ok = c.start >= edge;
                if ok {
                    edge = c.end();
                }
                ok
            });
        }
        if s.sends.iter().map(|x| x.kind).ne(SENDS) {
            s.sends = default_sends();
        }
        s.fx.truncate(MAX_CHAIN);
        s.next_id = s.tracks.len() as u32 + 1;
        s.assign_ids();
        Ok(s)
    }
}

/// `2.3.1` style position; bars and beats are counted from one.
pub fn show_pos(tick: i64, beats: u8) -> String {
    let bar = beats as i64 * PPQ;
    if tick < 0 {
        return format!("-{}", (-tick + PPQ - 1) / PPQ);
    }
    format!("{}.{}.{}", tick / bar + 1, tick % bar / PPQ + 1, tick % PPQ / (PPQ / 4) + 1)
}

pub const GRIDS: &[(&str, i64)] = &[
    ("1/1", 1920),
    ("1/2", 960),
    ("1/4", 480),
    ("1/8", 240),
    ("1/8T", 160),
    ("1/16", 120),
    ("1/16T", 80),
    ("1/32", 60),
    ("1/64", 30),
];


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn degrees_follow_the_scale() {
        let mut s = Song::empty();
        s.root = 0;
        s.scale = 1;
        assert_eq!(s.degree_up(60, 2), 64);
        assert_eq!(s.degree_up(60, 7), 72);
        assert_eq!(s.degree_up(60, -1), 59);
        assert_eq!(s.degree_up(61, 1), 62);
    }

    #[test]
    fn clear_range_splits_clips() {
        let mut s = Song::starter();
        let t = &mut s.tracks[0];
        let mut c = Clip::new(0, 1920);
        c.span = 7680;
        c.notes.push(Note::new(480, 120, 60, 100));
        t.clips.push(c);
        t.clear_range(1920, 2400, None);
        assert_eq!(t.clips.len(), 2);
        assert_eq!((t.clips[0].start, t.clips[0].span), (0, 1920));
        assert_eq!((t.clips[1].start, t.clips[1].end()), (2400, 7680));
        // The note on beat 2 of each bar is on the first tick of the right part.
        assert_eq!(t.clips[1].notes[0].start, 0);
    }

    #[test]
    fn song_survives_a_file_round_trip() {
        let s = crate::demo::demo();
        let r = Song::from_json(&s.to_json()).unwrap();
        assert_eq!(s.tracks.len(), r.tracks.len());
        for (a, b) in s.tracks.iter().zip(&r.tracks) {
            assert_eq!(a.patch.values, b.patch.values);
            assert_eq!(a.mix, b.mix);
            assert!(a.fx.iter().map(|f| &f.values).eq(b.fx.iter().map(|f| &f.values)));
            assert_eq!(a.clips.len(), b.clips.len());
        }
    }

    #[test]
    fn damaged_files_are_rejected_or_repaired() {
        assert!(Song::from_json("{}").is_err());
        let mut s = Song::starter();
        s.bpm = 9999.0;
        s.loop_end = -5;
        s.tracks[0].clips.push(Clip { start: 0, span: 100, len: 0, notes: vec![] });
        let r = Song::from_json(&s.to_json()).unwrap();
        assert_eq!(r.bpm, 300.0);
        assert!(r.loop_end > r.loop_start);
        assert!(r.tracks[0].clips.is_empty());
    }
}
