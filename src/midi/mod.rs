//! # The MIDI effect API
//!
//! A MIDI effect changes the notes of a track before they are sent to its instrument: an
//! arpeggiator, a chord, an echo of notes. It is one function from a list of notes to another:
//!
//! ```ignore
//! fn apply(notes: &[Note], v: &View, ctx: &Ctx, out: &mut Vec<Note>) {
//!     let semis = v.get("pitch.semitones") as i32;
//!     out.extend(notes.iter().filter_map(|n| n.shifted(semis)));
//! }
//! ```
//!
//! Every effect is registered through [`MidiKind`] and [`MidiInfo`]. As with instruments and
//! audio effects, the rest of the program (chains, editor, graphs, song files) is driven by that
//! registration. A guide is in `docs/MIDI_EFFECTS.md`.
//!
//! ## Where the function is called
//!
//! It is always called on the UI thread, so memory can be allocated and none of the real-time
//! rules of [`crate::synth`] apply. There are three uses, and all of them have the same result:
//!
//! - **Playback and export.** All notes of the track, with the repeats of its clips written out,
//!   pass through the chain when the song is compiled for the engine.
//! - **Playing live.** The held keys are notes with an end that is far away. The chain is applied
//!   to them again after each press and release, and the engine continues with the new result.
//! - **[Realizing](realize).** The result is written to the clips and the effects are removed.
//!
//! ## Rules
//!
//! - **Same input, same output.** There is no state and no random generator. Chance is taken from
//!   [`Ctx::chance`], which depends only on the note.
//! - **No knowledge of the future.** What starts before a time must not depend on notes that
//!   start after it, nor on when a note that is still held will end. A live note could not be
//!   played otherwise. Notes can be delayed but not moved to an earlier time. The *end* of a note
//!   can depend on anything.
//! - **Times are in ticks** from the start of the song, [`PPQ`] per beat, before swing is applied.
//! - The work and the number of notes are bounded: a held key can last for many bars.
//!
//! The rest is done by [`run`]: `notes` is sorted by start and pitch and has no overlaps in a
//! pitch, and `out` can have any order and overlaps.
//!
//! The conformance tests at the end of this file are run for every [`MidiKind`].

pub mod arpeggiator;
pub mod bouncing_balls;
pub mod chance;
pub mod chord;
pub mod echo;
pub mod humanizer;
pub mod length;
pub mod ratchet;
pub mod scale;
pub mod strum;
pub mod transpose;
pub mod velocity;

use crate::graph::{Graph, View};
use crate::music::{Key, Note, PPQ, Song, Track};
use crate::params::{self, Defs};
use crate::synth::Preset;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The most notes that are passed on by an effect. Later ones are left out.
pub const MAX_NOTES: usize = 50_000;

/// Note values for parameters that are times, from long to short, and their lengths in ticks.
/// Used as `choice("Arp", "Rate", RATES, 9)` and [`rate`].
pub const RATES: &[&str] =
    &["1/1", "1/2", "1/4.", "1/4", "1/8.", "1/4T", "1/8", "1/16.", "1/8T", "1/16", "1/16T", "1/32"];
const RATE_TICKS: [i64; 12] = [1920, 960, 720, 480, 360, 320, 240, 180, 160, 120, 80, 60];

/// The length in ticks of the value of a parameter with the choices [`RATES`].
pub fn rate(v: f32) -> i64 {
    RATE_TICKS[(v as usize).min(RATE_TICKS.len() - 1)]
}

/// Song state that is passed to every call.
#[derive(Clone)]
pub struct Ctx {
    pub bpm: f32,
    /// Beats per bar.
    pub beats: u8,
    /// Root and scale of the song, with [`Key::contains`] and [`Key::degree_up`].
    pub key: Key,
    /// The start and end of each clip of the track, for effects that make notes of their own. There
    /// are none while keys are played live.
    pub clips: Vec<(i64, i64)>,
}

impl Ctx {
    /// For notes that are played by hand.
    pub fn live(song: &Song) -> Self {
        Self { bpm: song.bpm, beats: song.beats, key: song.key(), clips: vec![] }
    }

    /// For the notes in the clips of a track.
    pub fn of(song: &Song, track: &Track) -> Self {
        Self::live(song).with_clips(track)
    }

    fn with_clips(self, track: &Track) -> Self {
        Self { clips: track.clips.iter().map(|c| (c.start, c.end())).collect(), ..self }
    }

    /// A time in seconds as ticks.
    pub fn ticks(&self, secs: f32) -> i64 {
        (secs * self.bpm / 60.0 * PPQ as f32).round() as i64
    }

    /// A number from 0 to 1 that seems random but is always the same for the same start, pitch
    /// and `seed`. Different seeds are used for independent decisions about a note.
    pub fn chance(&self, start: i64, pitch: u8, seed: u32) -> f32 {
        let mut x = (start as u64) << 8 ^ pitch as u64 ^ (seed as u64) << 40;
        for _ in 0..2 {
            x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
            x = (x ^ x >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            x = (x ^ x >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
            x ^= x >> 31;
        }
        (x >> 40) as f32 / 16_777_216.0
    }
}

/// The static description of a MIDI effect.
pub struct MidiInfo {
    /// Shown in the UI and written to song files, so it must never be changed after release.
    ///
    /// The name is descriptive, for example "Step Arpeggiator".
    pub name: &'static str,
    /// The parameter table. The conventions are those of
    /// [`synth::Info::params`](crate::synth::Info::params).
    pub params: Defs,
    /// At least one preset. The first is used for new slots.
    pub presets: &'static [Preset],
    /// Drawings with handles, see [`crate::graph`]; can be empty. The notes before and after the
    /// effect are always shown.
    pub graphs: &'static [Graph],
    /// Adds the new notes to `out`, which is empty. Notes that are not added are removed.
    ///
    /// Parameters are read by their id: `v.get("arp.rate")`. See the
    /// [module documentation](self) for the rules.
    pub apply: fn(notes: &[Note], v: &View, ctx: &Ctx, out: &mut Vec<Note>),
}

/// The available MIDI effects.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MidiKind {
    Arpeggiator,
    Chord,
    Strum,
    Echo,
    Ratchet,
    Scale,
    Transpose,
    Velocity,
    Length,
    Humanizer,
    Chance,
    BouncingBalls,
}

impl MidiKind {
    pub const ALL: [MidiKind; 12] = [
        MidiKind::Arpeggiator,
        MidiKind::Chord,
        MidiKind::Strum,
        MidiKind::Echo,
        MidiKind::Ratchet,
        MidiKind::Scale,
        MidiKind::Transpose,
        MidiKind::Velocity,
        MidiKind::Length,
        MidiKind::Humanizer,
        MidiKind::Chance,
        MidiKind::BouncingBalls,
    ];

    /// All MIDI effects by function, in the order of the menus. Each is in exactly one group.
    pub const GROUPS: &[(&str, &[MidiKind])] = &[
        ("Patterns", &[MidiKind::Arpeggiator, MidiKind::Ratchet, MidiKind::Echo, MidiKind::BouncingBalls]),
        ("Chords & pitch", &[MidiKind::Chord, MidiKind::Strum, MidiKind::Scale, MidiKind::Transpose]),
        ("Dynamics & timing", &[MidiKind::Velocity, MidiKind::Length, MidiKind::Humanizer, MidiKind::Chance]),
    ];

    pub fn info(self) -> &'static MidiInfo {
        match self {
            MidiKind::Arpeggiator => &arpeggiator::INFO,
            MidiKind::Chord => &chord::INFO,
            MidiKind::Strum => &strum::INFO,
            MidiKind::Echo => &echo::INFO,
            MidiKind::Ratchet => &ratchet::INFO,
            MidiKind::Scale => &scale::INFO,
            MidiKind::Transpose => &transpose::INFO,
            MidiKind::Velocity => &velocity::INFO,
            MidiKind::Length => &length::INFO,
            MidiKind::Humanizer => &humanizer::INFO,
            MidiKind::Chance => &chance::INFO,
            MidiKind::BouncingBalls => &bouncing_balls::INFO,
        }
    }
}

/// A MIDI effect in the chain of a track, as stored in a song.
#[derive(Clone, Serialize, Deserialize)]
#[serde(try_from = "SlotFile", into = "SlotFile")]
pub struct MidiSlot {
    pub kind: MidiKind,
    pub on: bool,
    /// One value per entry of [`MidiInfo::params`].
    pub values: Vec<f32>,
}

impl MidiSlot {
    /// A slot with preset `i`, wrapped around the number of presets.
    pub fn new(kind: MidiKind, i: usize) -> Self {
        let info = kind.info();
        let changes = info.presets[i % info.presets.len()].1;
        Self { kind, on: true, values: params::with_changes(info.params, changes) }
    }

    /// The notes after this effect, whether or not it is on. `notes` must be [`tidy`].
    pub fn apply(&self, notes: &[Note], ctx: &Ctx) -> Vec<Note> {
        let info = self.kind.info();
        let mut out = Vec::with_capacity(notes.len());
        (info.apply)(notes, &View { defs: info.params, v: &self.values, whole: true }, ctx, &mut out);
        tidy(&mut out);
        out
    }
}

/// The stored form of a slot, with parameters keyed by id.
#[derive(Clone, Serialize, Deserialize)]
struct SlotFile {
    effect: String,
    on: bool,
    params: BTreeMap<String, f32>,
}

impl From<MidiSlot> for SlotFile {
    fn from(s: MidiSlot) -> Self {
        let info = s.kind.info();
        Self { effect: info.name.into(), on: s.on, params: params::to_map(info.params, &s.values) }
    }
}

impl TryFrom<SlotFile> for MidiSlot {
    type Error = String;
    fn try_from(f: SlotFile) -> Result<Self, String> {
        let kind = MidiKind::ALL.into_iter().find(|k| k.info().name == f.effect);
        if kind.is_none() {
            log!(File, "read", name = f.effect, error = "unknown MIDI effect");
        }
        let kind = kind.ok_or_else(|| format!("unknown MIDI effect \"{}\"", f.effect))?;
        Ok(Self { kind, on: f.on, values: params::from_map(kind.info().params, &f.params) })
    }
}

/// Whether anything is changed by a chain.
pub fn active(chain: &[MidiSlot]) -> bool {
    chain.iter().any(|s| s.on)
}

/// Passes notes through all effects of a chain that are on.
pub fn run(chain: &[MidiSlot], mut notes: Vec<Note>, ctx: &Ctx) -> Vec<Note> {
    if active(chain) {
        tidy(&mut notes);
    }
    chain.iter().filter(|s| s.on).fold(notes, |n, s| s.apply(&n, ctx))
}

/// Sorts notes by start and pitch and removes overlaps in a pitch: a note ends where the next one
/// starts, and of several with the same start, the greatest length and velocity are kept.
pub fn tidy(notes: &mut Vec<Note>) {
    notes.retain(|n| n.len > 0 && n.start >= 0 && n.pitch < 128);
    notes.sort_by_key(|n| (n.start, n.pitch));
    notes.dedup_by(|b, a| {
        let same = (a.start, a.pitch) == (b.start, b.pitch);
        if same {
            (a.len, a.vel) = (a.len.max(b.len), a.vel.max(b.vel));
        }
        same
    });
    notes.truncate(MAX_NOTES);
    let mut last = [None; 128];
    for i in 0..notes.len() {
        let (start, pitch) = (notes[i].start, notes[i].pitch as usize);
        notes[i].vel = notes[i].vel.clamp(1, 127);
        if let Some(k) = last[pitch].replace(i) {
            let before: &mut Note = &mut notes[k];
            before.len = before.len.min(start - before.start);
        }
    }
}

/// Writes the result of the first `count` effects of a track to its clips and removes those that
/// are on. Playback stays the same.
///
/// A clip still repeats its pattern where the result does as well; otherwise the repeats are
/// written out. Notes that start after the end of a clip, such as echoes, are placed in the next
/// clip if they are inside of it. In a gap, the clip is extended by whole bars. A note that is
/// longer than its clip is cut there.
pub fn realize(track: &mut Track, count: usize, ctx: &Ctx) {
    let count = count.min(track.midi.len());
    let notes = run(&track.midi[..count], track.notes(), ctx);
    let bar = ctx.beats as i64 * PPQ;
    for i in 0..track.clips.len() {
        let limit = track.next_clip_start(track.clips[i].start, Some(i));
        let c = &mut track.clips[i];
        let from = notes.partition_point(|n| n.start < c.start);
        let own = &notes[from..from + notes[from..].partition_point(|n| n.start < limit)];
        let last = own.last().map_or(0, |n| n.start - c.start);
        let extended = last >= c.span;
        if extended {
            c.span = ((last / bar + 1) * bar).min(limit - c.start);
        }
        let end = c.end();
        let own: Vec<Note> = own.iter().map(|n| Note { len: n.len.min(end - n.start), ..n.clone() }).collect();
        let mut pattern = c.clone();
        pattern.notes = own.iter().filter(|n| n.start < c.start + c.len).map(|n| Note { start: n.start - c.start, ..n.clone() }).collect();
        let mut repeated = pattern.unrolled();
        repeated.sort_by_key(|n| (n.start, n.pitch));
        if extended || repeated != own {
            pattern.len = c.span;
            pattern.notes = own.into_iter().map(|n| Note { start: n.start - c.start, ..n }).collect();
        }
        *c = pattern;
    }
    let mut k = 0;
    track.midi.retain(|s| {
        k += 1;
        k > count || !s.on
    });
}

#[cfg(test)]
mod conformance {
    use super::*;
    use crate::dsp::Rng;
    use crate::music::Clip;

    fn ctx() -> Ctx {
        Ctx { bpm: 120.0, beats: 4, key: Key { root: 9, scale: 0 }, clips: vec![(0, 1920 * 5), (1920 * 6, 1920 * 7)] }
    }

    /// All MIDI effects, or those with the text of the variable `DEVICE` in their name.
    fn kinds() -> impl Iterator<Item = MidiKind> {
        let want = std::env::var("DEVICE").unwrap_or_default().to_lowercase();
        MidiKind::ALL.into_iter().filter(move |k| k.info().name.to_lowercase().contains(&want))
    }

    /// All presets, and some random settings of each effect.
    fn each(f: impl Fn(&str, MidiSlot)) {
        for k in kinds() {
            let info = k.info();
            for (i, p) in info.presets.iter().enumerate() {
                f(&format!("{}/{}", info.name, p.0), MidiSlot::new(k, i));
            }
            let mut r = Rng::new(7);
            for i in 0..30 {
                let values: Vec<f32> = info.params.iter().map(|d| d.denorm(r.uni())).collect();
                f(&format!("{}/random {i} {values:?}", info.name), MidiSlot { kind: k, on: true, values });
            }
        }
    }

    /// Chords, a melody with overlaps, notes off the grid and rests.
    fn phrase() -> Vec<Note> {
        let mut r = Rng::new(11);
        let mut v = vec![];
        for (i, root) in [57u8, 53, 60, 55].into_iter().enumerate() {
            for p in [0, 4, 7] {
                v.push(Note::new(i as i64 * 960, 960, root + p, 90));
            }
        }
        for _ in 0..30 {
            v.push(Note::new(4000 + r.below(6000) as i64, 20 + r.below(700) as i64, 40 + r.below(50) as u8, 1 + r.below(127) as u8));
        }
        tidy(&mut v);
        v
    }

    #[test]
    fn tables_are_valid() {
        for k in kinds() {
            params::check_table(k.info().name, k.info().params, k.info().presets);
            crate::graph::check(k.info().name, k.info().params, k.info().graphs, |g| g);
        }
    }

    #[test]
    fn output_is_bounded_and_repeatable() {
        each(|name, s| {
            let info = s.kind.info();
            assert!(s.apply(&[], &Ctx { clips: vec![], ..ctx() }).is_empty(), "{name}: notes without input");
            let mut raw = vec![];
            (info.apply)(&phrase(), &View { defs: info.params, v: &s.values, whole: true }, &ctx(), &mut raw);
            assert!(raw.iter().all(|n| n.start >= 0 && n.len > 0 && n.pitch < 128 && (1..=127).contains(&n.vel)), "{name}");
            assert!(s.apply(&phrase(), &ctx()) == s.apply(&phrase(), &ctx()), "{name}");
        });
        // A chord that is held for a long time.
        each(|name, s| {
            let held: Vec<_> = [60, 64, 67].map(|p| Note::new(0, 1920 * 32, p, 100)).into();
            assert!(s.apply(&held, &ctx()).len() < 20_000, "{name}");
        });
    }

    #[test]
    fn the_future_is_not_known() {
        each(|name, s| {
            let all = phrase();
            let starts = |n: &[Note], t: i64| {
                let n = s.apply(n, &ctx());
                n.into_iter().filter(|n| n.start < t).map(|n| (n.start, n.pitch, n.vel)).collect::<Vec<_>>()
            };
            let whole = s.apply(&all, &ctx());
            for t in (0..11000).step_by(170) {
                // Later notes have not been played yet, and held ones have no end.
                let now: Vec<_> = all.iter().filter(|n| n.start < t).map(|n| Note { len: if n.end() > t { 30_000 } else { n.len }, ..n.clone() }).collect();
                let want: Vec<_> = whole.iter().filter(|n| n.start < t).map(|n| (n.start, n.pitch, n.vel)).collect();
                assert_eq!(starts(&now, t), want, "{name} at {t}");
            }
        });
    }

    #[test]
    fn realizing_does_not_change_the_notes() {
        each(|name, s| {
            let mut song = Song::starter();
            let t = &mut song.tracks[1];
            // A repeated clip, a neighbour, and one after a gap.
            let mut c = Clip::new(1920, 1920);
            c.span = 1920 * 3;
            c.notes = vec![Note::new(0, 480, 57, 90), Note::new(0, 480, 60, 80), Note::new(960, 240, 64, 100), Note::new(1800, 120, 62, 70)];
            t.clips.push(c.clone());
            t.clips.push(Clip { start: 1920 * 4, span: 1920, ..c.clone() });
            t.clips.push(Clip { start: 1920 * 14, span: 1920, ..c });
            t.midi = vec![s, MidiSlot::new(MidiKind::Transpose, 0)];
            let own = ctx().with_clips(t);
            let before = run(&t.midi, t.notes(), &own);
            realize(t, 1, &own);
            assert_eq!(t.midi.len(), 1, "{name}");
            let mut edges = t.clips.windows(2);
            assert!(edges.all(|w| w[0].end() <= w[1].start), "{name}: clips overlap");
            assert!(t.clips.iter().all(|c| c.notes.iter().all(|n| n.start < c.len && n.end() <= c.len)), "{name}");
            let after = run(&t.midi, t.notes(), &ctx());
            let key = |n: &[Note]| n.iter().map(|n| (n.start, n.pitch, n.vel)).collect::<Vec<_>>();
            assert_eq!(key(&before), key(&after), "{name}");
            // Only the end of a clip can shorten a note.
            for (a, b) in before.iter().zip(&after) {
                assert!(a.len == b.len || t.clips.iter().any(|c| c.end() == b.end()), "{name}: {a:?} {b:?}");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::music::Clip;

    fn go(kind: MidiKind, changes: &[(&str, f32)], notes: &[Note]) -> Vec<(i64, i64, u8, u8)> {
        let ctx = Ctx { bpm: 120.0, beats: 4, key: Key { root: 0, scale: 1 }, clips: vec![] };
        let s = MidiSlot { kind, on: true, values: params::with_changes(kind.info().params, changes) };
        s.apply(notes, &ctx).iter().map(|n| (n.start, n.len, n.pitch, n.vel)).collect()
    }
    fn chord() -> Vec<Note> {
        [60, 64, 67].map(|p| Note::new(0, 480, p, 100)).into()
    }
    fn pitches(v: &[(i64, i64, u8, u8)]) -> Vec<u8> {
        v.iter().map(|n| n.2).collect()
    }

    #[test]
    fn arpeggios() {
        let up = go(MidiKind::Arpeggiator, &[("steps.gate", 0.5)], &chord());
        assert_eq!(up, [(0, 60, 60, 100), (120, 60, 64, 100), (240, 60, 67, 100), (360, 60, 60, 100)]);
        let down = go(MidiKind::Arpeggiator, &[("arp.order", 1.0), ("arp.octaves", 2.0)], &chord());
        assert_eq!(pitches(&down), [79, 76, 72, 67]);
        let both = go(MidiKind::Arpeggiator, &[("arp.order", 2.0), ("arp.rate", 11.0)], &chord());
        assert_eq!(pitches(&both), [60, 64, 67, 64, 60, 64, 67, 64]);
        // The next chord starts from its lowest note.
        let mut two = chord();
        two.extend([62, 65].map(|p| Note::new(480, 240, p, 100)));
        assert_eq!(pitches(&go(MidiKind::Arpeggiator, &[], &two)), [60, 64, 67, 60, 62, 65]);
    }

    #[test]
    fn chords_follow_the_scale() {
        let d = [Note::new(0, 100, 62, 100)];
        assert_eq!(pitches(&go(MidiKind::Chord, &[("notes.2nd", 2.0), ("notes.3rd", 4.0)], &d)), [62, 65, 69]);
        assert_eq!(pitches(&go(MidiKind::Chord, &[("notes.2nd", 4.0), ("notes.3rd", 7.0), ("notes.steps", 1.0)], &d)), [62, 66, 69]);
    }

    #[test]
    fn echoes_get_softer() {
        let e = go(MidiKind::Echo, &[("echo.time", 6.0), ("echo.repeats", 2.0), ("echo.decay", 0.5), ("echo.climb", 1.0)], &[Note::new(0, 60, 60, 100)]);
        assert_eq!(e, [(0, 60, 60, 100), (240, 60, 62, 50), (480, 60, 64, 25)]);
    }

    #[test]
    fn overlaps_are_removed() {
        let mut v = vec![Note::new(100, 50, 60, 90), Note::new(0, 200, 60, 80), Note::new(0, 100, 60, 99), Note::new(0, 0, 62, 1)];
        tidy(&mut v);
        assert_eq!(v, [Note::new(0, 100, 60, 99), Note::new(100, 50, 60, 90)]);
    }

    #[test]
    fn realized_patterns_are_kept_when_possible() {
        let ctx = Ctx { bpm: 120.0, beats: 4, key: Key { root: 0, scale: 1 }, clips: vec![] };
        let mut song = Song::starter();
        let t = &mut song.tracks[1];
        let mut c = Clip::new(0, 1920);
        c.span = 1920 * 4;
        c.notes = chord();
        t.clips.push(c);
        t.midi = vec![MidiSlot::new(MidiKind::Arpeggiator, 0)];
        realize(t, 1, &ctx);
        assert_eq!((t.clips[0].len, t.clips[0].span, t.clips[0].notes.len()), (1920, 1920 * 4, 4));
        // The last echoes are after the end of the clip, which is extended by a bar.
        t.clips[0].notes.push(Note::new(1800, 120, 72, 100));
        t.midi = vec![MidiSlot::new(MidiKind::Echo, 0)];
        realize(t, 1, &ctx);
        assert_eq!((t.clips[0].len, t.clips[0].span), (1920 * 5, 1920 * 5));
        assert!(t.midi.is_empty());
    }
}
