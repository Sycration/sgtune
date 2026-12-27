//! The song model: tracks, clips and notes. All times are in ticks.

use crate::fx::{FxKind, MAX_CHAIN, Slot};
use crate::midi::MidiSlot;
use crate::routing::{Bus, MAX_BUSES, Route, default_buses};
use crate::params::{self, Curve, Defs, Unit, p, pct};
use crate::synth::{Kind, Patch};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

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
    /// The same note some semitones higher, or `None` outside of the MIDI range.
    pub fn shifted(&self, semis: i32) -> Option<Self> {
        let pitch = u8::try_from(self.pitch as i32 + semis).ok().filter(|p| *p < 128)?;
        Some(Self { pitch, ..self.clone() })
    }
    /// The same note with its velocity times `x`.
    pub fn scaled(&self, x: f32) -> Self {
        Self { vel: (self.vel as f32 * x).round().clamp(1.0, 127.0) as u8, ..self.clone() }
    }
}

/// A root and a scale, as an index into [`SCALES`].
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Key {
    pub root: u8,
    pub scale: u8,
}

impl Key {
    pub fn contains(&self, pitch: u8) -> bool {
        SCALES[self.scale as usize].1.contains(&((pitch + 12 - self.root) % 12))
    }

    /// The pitch `n` scale degrees above `pitch`, or `None` outside of the MIDI range. An
    /// out-of-scale pitch is first moved down.
    pub fn degree(&self, pitch: u8, n: i32) -> Option<u8> {
        u8::try_from(self.degree_at(pitch, n)).ok().filter(|p| *p < 128)
    }

    fn degree_at(&self, pitch: u8, n: i32) -> i32 {
        let deg = SCALES[self.scale as usize].1;
        let rel = pitch as i32 - self.root as i32;
        let (oct, pc) = (rel.div_euclid(12), rel.rem_euclid(12) as u8);
        let i = deg.iter().rposition(|d| *d <= pc).unwrap_or(0) as i32 + n;
        let l = deg.len() as i32;
        self.root as i32 + (oct + i.div_euclid(l)) * 12 + deg[i.rem_euclid(l) as usize] as i32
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
    /// The notes with all repeats of the pattern, in ticks of the song. They are cut at the end
    /// of the pattern and of the clip.
    pub fn unrolled(&self) -> Vec<Note> {
        let mut out = vec![];
        let mut base = self.start;
        while base < self.end() {
            for n in self.notes.iter().filter(|n| n.start < self.len && base + n.start < self.end()) {
                let start = base + n.start;
                let end = (start + n.len).min(base + self.len).min(self.end());
                out.push(Note { start, len: end - start, sel: false, ..n.clone() });
            }
            base += self.len;
        }
        out
    }
}

pub const MIX: Defs = &[
    p("mix", "Level", -60.0, 6.0, -6.0, Curve::Lin, Unit::Db),
    p("mix", "Pan", -1.0, 1.0, 0.0, Curve::Lin, Unit::Pan),
    p("mix", "Tone", -1.0, 1.0, 0.0, Curve::Lin, Unit::Pct),
    pct("mix", "Duck", 0.0),
];
pub mod mix {
    pub const LEVEL: usize = 0;
    pub const PAN: usize = 1;
    pub const TONE: usize = 2;
    pub const DUCK: usize = 3;
}

pub const MASTER: Defs = &[p("Master", "Level", -60.0, 6.0, 0.0, Curve::Lin, Unit::Db)];

macro_rules! map_serde {
    ($m:ident, $defs:expr) => {
        pub mod $m {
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
    /// Unique among tracks and buses; 0 in old files.
    #[serde(default)]
    pub id: u32,
    pub name: String,
    pub color: u8,
    pub patch: Patch,
    #[serde(with = "mix_serde")]
    pub mix: Vec<f32>,
    /// MIDI effects between the clips and the instrument, in order.
    #[serde(default)]
    pub midi: Vec<MidiSlot>,
    /// Effects between the instrument and the mixer strip, in order.
    #[serde(default)]
    pub fx: Vec<Slot>,
    #[serde(default)]
    pub route: Route,
    pub mute: bool,
    pub solo: bool,
    pub clips: Vec<Clip>,
}

impl Track {
    /// The notes of all clips with their repeats, in ticks of the song, before MIDI effects.
    pub fn notes(&self) -> Vec<Note> {
        self.clips.iter().flat_map(Clip::unrolled).collect()
    }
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
    /// See [`crate::routing`].
    #[serde(default)]
    pub buses: Vec<Bus>,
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
            buses: default_buses([1, 2]),
            fx: vec![Slot::new(0, FxKind::Compressor, 1)],
            tracks: vec![],
            next_id: 3,
        };
        s.assign_ids();
        s
    }

    pub fn new_id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id - 1
    }

    /// The slots of all tracks, all buses and the master.
    pub fn slots_mut(&mut self) -> impl Iterator<Item = &mut Slot> {
        let tracks = self.tracks.iter_mut().flat_map(|t| &mut t.fx);
        tracks.chain(self.buses.iter_mut().flat_map(|b| &mut b.fx)).chain(&mut self.fx)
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

    pub fn key(&self) -> Key {
        Key { root: self.root, scale: self.scale }
    }

    pub fn in_scale(&self, pitch: u8) -> bool {
        self.key().contains(pitch)
    }

    /// The pitch `n` scale degrees above `pitch`; an out-of-scale pitch is first moved down.
    pub fn degree_up(&self, pitch: u8, n: i32) -> u8 {
        self.key().degree_at(pitch, n).clamp(0, 127) as u8
    }

    pub fn add_track(&mut self, kind: Kind, preset: usize) -> usize {
        let used: Vec<u8> = self.tracks.iter().map(|t| t.color).collect();
        let color = (0..8).min_by_key(|c| used.iter().filter(|u| *u == c).count()).unwrap_or(0);
        let (name, patch) = Patch::preset(kind, preset);
        let mix = params::defaults(MIX);
        let mut route = Route::default();
        if let Some(reverb) = self.bus_with(FxKind::Reverb) {
            route.set_level(reverb, if kind.is_drums() { 0.03 } else { 0.1 });
        }
        let id = self.new_id();
        self.tracks.push(Track {
            id,
            name: name.into(),
            color,
            patch,
            mix,
            midi: vec![],
            fx: vec![],
            route,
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

    /// Makes buses of the fixed delay and reverb sends in files from before there were buses.
    fn add_old_sends(&mut self, file: &serde_json::Value) {
        let ids = [self.new_id(), self.new_id()];
        self.buses = default_buses(ids);
        let slots = file.get("sends").and_then(|s| Vec::<Slot>::deserialize(s).ok()).unwrap_or_default();
        for (b, s) in self.buses.iter_mut().zip(slots) {
            if s.kind == b.fx[0].kind {
                // A send was silent while its effect was off.
                b.mute = !s.on;
                b.fx = vec![Slot { on: true, ..s }];
            }
        }
        for (i, t) in self.tracks.iter_mut().enumerate() {
            for (id, name, def) in [(ids[0], "mix.delay", 0.0), (ids[1], "mix.reverb", 0.1)] {
                let v = file["tracks"][i]["mix"].get(name).and_then(|v| v.as_f64()).map_or(def, |v| v as f32);
                t.route.set_level(id, v.clamp(0.0, 1.0));
            }
        }
    }

    /// Parses a file and repairs any value that is out of range.
    pub fn from_json(text: &str) -> Result<Self, String> {
        let file: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let mut s = Song::deserialize(&file).map_err(|e| e.to_string())?;
        s.bpm = if s.bpm.is_finite() { s.bpm.clamp(30.0, 300.0) } else { 120.0 };
        s.beats = s.beats.clamp(1, 12);
        s.root %= 12;
        s.scale = s.scale.min(SCALES.len() as u8 - 1);
        s.swing = if s.swing.is_finite() { s.swing.clamp(0.0, 0.7) } else { 0.0 };
        s.loop_start = s.loop_start.clamp(0, MAX_TICK - PPQ);
        s.loop_end = s.loop_end.clamp(s.loop_start + PPQ / 4, MAX_TICK);
        s.tracks.truncate(MAX_TRACKS);
        for t in &mut s.tracks {
            t.color %= 8;
            t.midi.truncate(MAX_CHAIN);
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
        s.buses.truncate(MAX_BUSES);
        for b in &mut s.buses {
            b.color %= 8;
            b.fx.truncate(MAX_CHAIN);
        }
        s.fx.truncate(MAX_CHAIN);
        // Ids that are missing or used twice are replaced.
        let mut next = s.sources().into_iter().max().unwrap_or(0).min(u32::MAX / 2) + 1;
        let mut seen = HashSet::from([0]);
        for id in s.tracks.iter_mut().map(|t| &mut t.id).chain(s.buses.iter_mut().map(|b| &mut b.id)) {
            if *id > u32::MAX / 2 || !seen.insert(*id) {
                *id = next;
                next += 1;
            }
        }
        s.next_id = next;
        if file.get("buses").is_none() {
            s.add_old_sends(&file);
        }
        s.repair_links();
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
    fn old_sends_become_buses() {
        let mut v = serde_json::to_value(Song::starter()).unwrap();
        v.as_object_mut().unwrap().remove("buses");
        let slot = |k, on| serde_json::to_value(Slot { on, ..Slot::new(0, k, 1) }).unwrap();
        v["sends"] = vec![slot(FxKind::Delay, false), slot(FxKind::Reverb, true)].into();
        for t in v["tracks"].as_array_mut().unwrap() {
            t.as_object_mut().unwrap().remove("route");
            t.as_object_mut().unwrap().remove("id");
        }
        v["tracks"][1]["mix"]["mix.delay"] = 0.5.into();
        v["tracks"][1]["mix"]["mix.reverb"] = 0.25.into();
        let s = Song::from_json(&v.to_string()).unwrap();
        assert_eq!(s.sources().iter().collect::<HashSet<_>>().len(), 6);
        let (delay, reverb) = (s.buses[0].id, s.buses[1].id);
        assert_eq!((s.tracks[1].route.level(delay), s.tracks[1].route.level(reverb)), (0.5, 0.25));
        assert_eq!((s.tracks[2].route.level(delay), s.tracks[2].route.level(reverb)), (0.0, 0.1));
        assert!(s.buses[0].mute && s.buses[0].fx[0].on && !s.buses[1].mute);
        assert_eq!(s.buses[1].fx[0].values, Slot::new(0, FxKind::Reverb, 1).values);
    }

    #[test]
    fn song_survives_a_file_round_trip() {
        let mut s = crate::demo::demo();
        s.tracks[1].midi.push(MidiSlot::new(crate::midi::MidiKind::Echo, 1));
        let bus = s.add_bus();
        (s.tracks[2].route.out, s.tracks[2].fx[0].keys) = (Some(s.buses[bus].id), vec![]);
        let keys = vec![s.tracks[0].id, s.tracks[3].id];
        s.tracks[1].fx.push(Slot { keys: keys.clone(), ..Slot::new(0, FxKind::Compressor, 0) });
        s.assign_ids();
        let r = Song::from_json(&s.to_json()).unwrap();
        assert_eq!(s.sources(), r.sources());
        assert_eq!(s.signals(), r.signals());
        assert_eq!(r.tracks[1].fx.last().unwrap().keys, keys);
        // A file with a single key.
        let mut v = serde_json::to_value(r.tracks[1].fx.last().unwrap()).unwrap();
        v.as_object_mut().unwrap().remove("keys");
        v["key"] = keys[1].into();
        assert_eq!(Slot::deserialize(v).unwrap().keys, keys[1..]);
        assert!(s.buses.iter().zip(&r.buses).all(|(a, b)| a.name == b.name && a.route == b.route && a.mix == b.mix));
        assert_eq!(s.tracks.len(), r.tracks.len());
        for (a, b) in s.tracks.iter().zip(&r.tracks) {
            assert_eq!(a.patch.values, b.patch.values);
            assert_eq!(a.mix, b.mix);
            assert!(a.midi.iter().map(|f| (f.kind, &f.values)).eq(b.midi.iter().map(|f| (f.kind, &f.values))));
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
