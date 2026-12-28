//! # The instrument API
//!
//! Every sound source in sgtune is a built-in instrument that implements [`Synth`] and is
//! registered through [`Kind`] and [`Info`]. Everything else in the program (the engine, the
//! sound editor, presets, song files, patch graphs, the piano roll) is driven by that
//! registration, so no other file has to be changed when an instrument is added.
//!
//! A step-by-step guide with a complete example is in `docs/INSTRUMENTS.md`.
//!
//! ## The parts
//!
//! | Item | Role |
//! |---|---|
//! | [`Synth`] | The audio-thread interface: parameters in, notes in, stereo audio out |
//! | [`Info`] | Static description: name, parameter table, presets, pads, constructor |
//! | [`Kind`] | The list of instruments; `Kind::info` maps each one to its [`Info`] |
//! | [`Patch`] | A `Kind` with one value per parameter, as stored in a song |
//! | [`Poly`] and [`Voice`] | Optional: polyphony, voice stealing and mono/legato handling |
//! | [`Smooth`](crate::params::Smooth) | Optional: click-free parameter changes |
//!
//! ## Lifecycle
//!
//! 1. The UI thread calls [`Info::make`] with the sample rate. **All allocation is done here.**
//! 2. [`Synth::set_params`] is called once with `jump = true`, still on the UI thread.
//! 3. The instance is moved to the audio thread. From then on, `set_params`, `note_on`,
//!    `note_off` and `render` are called there, never concurrently.
//! 4. When the track is deleted, the instance is moved back to the UI thread and dropped there.
//!
//! ## Real-time rules
//!
//! These apply to every [`Synth`] method, because the audio callback has a hard deadline:
//!
//! - no allocation or deallocation (no `Vec` growth, `Box::new`, `format!`, `String`);
//! - no locks, file access, printing or system calls;
//! - no panics: index with values that are known to be in range;
//! - no unbounded loops.
//!
//! ## Conventions
//!
//! - **Pitch** is a MIDI note number, `0..=127`; 69 is A4 at 440 Hz ([`crate::dsp::pitch_hz`]).
//! - **Velocity** is `0.0..=1.0`.
//! - **Level**: one note at full velocity should peak near 0.3 to 0.5, so that chords have room.
//! - **Blocks** are at most [`MAX_BLOCK`] frames and can be as short as one frame, because the
//!   engine splits blocks at note boundaries. Timing inside the synth must not depend on the
//!   block length. Control-rate work is done with a frame counter; see `subtractive.rs`.
//!
//! The conformance tests at the end of this file are run for every [`Kind`] and check the
//! rules that can be checked from outside: silence at rest, finite output, sane loudness,
//! note release, block-size independence, and valid parameter tables and presets.

pub mod fm4;
pub mod chip;
pub mod phase_distortion;
pub mod acid_bass;
pub mod tonewheel_organ;
pub mod string_machine;
pub mod wavetable;
pub mod wavetable_bank;
pub mod filter_models;
pub mod modal;
pub mod formant;
pub mod granular;
pub mod blown_pipe;
pub mod cymbal;
pub mod drum_kit;
pub mod layered_drum_kit;
mod layered_drum_presets;
#[cfg(test)]
mod example;
pub mod subtractive;
pub mod plucked_string;

use crate::graph::Graph;
use crate::live::Report;
use crate::modulation::{Mods, Shape};
use crate::params::{self, Defs};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The longest slice that is ever passed to [`Synth::render`].
pub const MAX_BLOCK: usize = 64;

/// A sound source on one track.
///
/// See the [module documentation](self) for the lifecycle and the real-time rules.
pub trait Synth: Send {
    /// Receives the complete parameter set, in the order of [`Info::params`].
    ///
    /// `v` always has exactly `Info::params.len()` values, each inside the range of its
    /// definition. The call is made whenever the song is edited, whether or not anything was
    /// changed, so it must be cheap and must not disturb sounding notes. With `jump` set, no
    /// audio has been rendered yet and smoothing should be skipped.
    fn set_params(&mut self, v: &[f32], jump: bool);

    /// Receives the tempo before each block, for parts that follow it. Until the first call, as in
    /// the pictures of the sound, 120 beats per minute are assumed.
    fn set_tempo(&mut self, _bpm: f32) {}

    /// Starts a note at the first frame of the next `render` call.
    ///
    /// The same pitch can be started again without a `note_off` in between; that is a retrigger.
    /// When no voice is free, one has to be stolen. The call can never be refused.
    fn note_on(&mut self, pitch: u8, vel: f32);

    /// Ends a note. Its release tail is still rendered.
    ///
    /// Calls for pitches that are not sounding are allowed and must be ignored. One-shot
    /// instruments such as drums can ignore the method altogether.
    fn note_off(&mut self, pitch: u8);

    /// Writes the next frames, **overwriting** `l` and `r`.
    ///
    /// Both slices have the same length, from 1 to [`MAX_BLOCK`]. Their previous contents are
    /// unspecified, so silence has to be written explicitly.
    fn render(&mut self, l: &mut [f32], r: &mut [f32]);

    /// Writes what is shown in the graphs, such as the course of the envelopes of the latest note
    /// ([`Poly::latest`]). See [`crate::live`]. All values are NaN before the call, which is made
    /// after a block while the instrument is shown.
    fn live(&self, _out: &mut Report) {}
}

/// A drum pad: a fixed pitch with its own name.
pub struct Pad {
    pub pitch: u8,
    pub name: &'static str,
}

/// A factory preset: a name and the parameters that differ from the defaults, keyed by
/// [`ParamDef::id`](crate::params::ParamDef::id) (`"group.name"`, lower case, spaces as `_`).
pub type Preset = (&'static str, &'static [(&'static str, f32)]);

/// The name of a tab and its parameter groups.
pub type Tab = (&'static str, &'static [&'static str]);

/// The static description of an instrument.
pub struct Info {
    /// Shown in the UI and written to song files, so it must never be changed after release.
    ///
    /// The name states the synthesis method and the kind of sound, for example
    /// "KS Plucked String" or "4-Op FM". Invented or poetic names are not used.
    pub name: &'static str,
    /// The parameter table. Consecutive entries with the same `group` are shown as one card.
    /// Entries can be added, removed and reordered freely: song files store them by id.
    pub params: Defs,
    /// Factory presets. The first is used for new tracks; at least one is required.
    pub presets: &'static [Preset],
    /// For drum-type instruments, the pads in roll order from low to high; otherwise empty.
    /// With pads, the piano roll has one row per pad, and scale handling is disabled.
    pub pads: &'static [Pad],
    /// Parts of an instrument with many parameters, of which one is shown at a time, such as
    /// operators; otherwise empty. Each has a name and a list of parameter groups. Groups that are
    /// not in a tab are always shown.
    pub tabs: &'static [Tab],
    /// Connections from sources such as envelopes to the parameters, see [`crate::modulation`].
    pub mods: Option<&'static Mods>,
    /// Drawn curves, each on a tab.
    pub shapes: &'static [Shape],
    /// The pitch at which the piano roll is centred and the patch graphs are drawn.
    pub home: u8,
    /// Drawings with handles, see [`crate::graph`]; can be empty.
    pub graphs: &'static [Graph],
    /// Creates an instance for a sample rate in Hz. This is the only place for allocation.
    pub make: fn(sr: f32) -> Box<dyn Synth>,
}

impl Info {
    /// The pad to which a parameter group belongs, by position. This is the case when the group
    /// is named after a pad, such as "Kick Tone" for the pad "Kick".
    pub fn pad_of(&self, group: &str) -> Option<usize> {
        self.pads.iter().position(|p| group.strip_prefix(p.name).is_some_and(|g| g.starts_with(' ')))
    }

    /// The tab to which a parameter group belongs, by position.
    pub fn tab_of(&self, group: &str) -> Option<usize> {
        self.tabs.iter().position(|t| t.1.contains(&group))
    }

    /// The parameters of a pad, when the instrument has separate ones for each pad.
    pub fn page(&self, pitch: u8) -> Option<std::ops::Range<usize>> {
        self.pad_of(self.params[0].group)?;
        let pad = self.pads.iter().position(|p| p.pitch == pitch).unwrap_or(0);
        let mine = |d: &params::ParamDef| self.pad_of(d.group) == Some(pad);
        let from = self.params.iter().position(mine)?;
        Some(from..from + self.params[from..].iter().take_while(|d| mine(d)).count())
    }

    /// The name of a group without the name of its pad.
    pub fn group_name(&self, group: &'static str) -> &'static str {
        self.pad_of(group).map_or(group, |i| &group[self.pads[i].name.len() + 1..])
    }
}

/// The available instruments.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Subtractive,
    Fm4,
    PluckedString,
    DrumKit,
    Chip,
    PhaseDistortion,
    AcidBass,
    TonewheelOrgan,
    StringMachine,
    Wavetable,
    Modal,
    Formant,
    Granular,
    BlownPipe,
    LayeredDrumKit,
}

impl Kind {
    pub const ALL: [Kind; 15] = [
        Kind::Subtractive,
        Kind::Fm4,
        Kind::PluckedString,
        Kind::DrumKit,
        Kind::Chip,
        Kind::PhaseDistortion,
        Kind::AcidBass,
        Kind::TonewheelOrgan,
        Kind::StringMachine,
        Kind::Wavetable,
        Kind::Modal,
        Kind::Formant,
        Kind::Granular,
        Kind::BlownPipe,
        Kind::LayeredDrumKit,
    ];

    /// All instruments by function, in the order of the menus. Each is in exactly one group.
    pub const GROUPS: &[(&str, &[Kind])] = &[
        ("Synthesizers", &[Kind::Subtractive, Kind::Fm4, Kind::PhaseDistortion, Kind::Wavetable, Kind::Granular, Kind::Chip, Kind::AcidBass]),
        ("Keyboards", &[Kind::TonewheelOrgan, Kind::StringMachine]),
        ("Acoustic & voice", &[Kind::PluckedString, Kind::Modal, Kind::BlownPipe, Kind::Formant]),
        ("Drums", &[Kind::DrumKit, Kind::LayeredDrumKit]),
    ];

    pub fn info(self) -> &'static Info {
        match self {
            Kind::Subtractive => &subtractive::INFO,
            Kind::Fm4 => &fm4::INFO,
            Kind::PluckedString => &plucked_string::INFO,
            Kind::DrumKit => &drum_kit::INFO,
            Kind::Chip => &chip::INFO,
            Kind::PhaseDistortion => &phase_distortion::INFO,
            Kind::AcidBass => &acid_bass::INFO,
            Kind::TonewheelOrgan => &tonewheel_organ::INFO,
            Kind::StringMachine => &string_machine::INFO,
            Kind::Wavetable => &wavetable::INFO,
            Kind::Modal => &modal::INFO,
            Kind::Formant => &formant::INFO,
            Kind::Granular => &granular::INFO,
            Kind::BlownPipe => &blown_pipe::INFO,
            Kind::LayeredDrumKit => &layered_drum_kit::INFO,
        }
    }

    pub fn is_drums(self) -> bool {
        !self.info().pads.is_empty()
    }
}

/// An instrument choice with its parameter values.
#[derive(Clone, Serialize, Deserialize)]
#[serde(try_from = "PatchFile", into = "PatchFile")]
pub struct Patch {
    pub kind: Kind,
    /// One value per entry of [`Info::params`].
    pub values: Vec<f32>,
}

impl Patch {
    /// Preset `i` of `kind`, wrapped around the number of presets.
    pub fn preset(kind: Kind, i: usize) -> (&'static str, Patch) {
        let info = kind.info();
        let (name, changes) = info.presets[i % info.presets.len()];
        let values = params::with_changes(info.params, changes);
        (name, Patch { kind, values })
    }

    /// A new instance with this patch applied. Allocates; not for the audio thread.
    pub fn build(&self, sr: f32) -> Box<dyn Synth> {
        let mut s = (self.kind.info().make)(sr);
        s.set_params(&self.values, true);
        s
    }
}

/// The stored form of a patch, with parameters keyed by id.
#[derive(Clone, Serialize, Deserialize)]
struct PatchFile {
    synth: String,
    params: BTreeMap<String, f32>,
}

impl From<Patch> for PatchFile {
    fn from(p: Patch) -> Self {
        let info = p.kind.info();
        Self { synth: info.name.into(), params: params::to_map(info.params, &p.values) }
    }
}

impl TryFrom<PatchFile> for Patch {
    type Error = String;
    fn try_from(mut f: PatchFile) -> Result<Self, String> {
        let kind = Kind::ALL.into_iter().find(|k| k.info().name == f.synth);
        if kind.is_none() {
            log!(File, "read", name = f.synth, error = "unknown instrument");
        }
        let kind = kind.ok_or_else(|| format!("unknown instrument \"{}\"", f.synth))?;
        if kind == Kind::DrumKit {
            drum_kit::upgrade(&mut f.params);
        }
        if kind == Kind::Fm4 {
            fm4::upgrade(&mut f.params);
        }
        if kind == Kind::Wavetable {
            wavetable::upgrade(&mut f.params);
        }
        Ok(Self { kind, values: params::from_map(kind.info().params, &f.params) })
    }
}

/// One voice of a polyphonic instrument, managed by [`Poly`].
///
/// The rendering of voices is left to the instrument, since the inputs differ. The usual loop
/// is over [`Poly::voices`], skipping those for which `idle` is true.
pub trait Voice {
    /// Starts a note. The voice can still be sounding, either because it was stolen or because
    /// of a mono-mode note change, so envelopes should continue from their current level.
    ///
    /// `legato` is true when a held note is replaced in legato mode; envelopes should then not
    /// be retriggered.
    fn start(&mut self, pitch: u8, vel: f32, legato: bool);
    /// Begins the release phase.
    fn release(&mut self);
    /// True when the voice is silent and can be reused without a click.
    fn idle(&self) -> bool;
}

/// How notes are assigned to voices.
#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Poly,
    /// One voice, retriggered by every note.
    Mono,
    /// One voice; overlapping notes change only the pitch.
    Legato,
}

struct Slot {
    pitch: u8,
    held: bool,
    age: u64,
}

/// A fixed pool of voices with allocation, stealing and mono-mode note memory.
pub struct Poly<V> {
    pub voices: Vec<V>,
    slots: Vec<Slot>,
    clock: u64,
    /// Held keys in mono modes, oldest first. A released key gives way to the previous one.
    stack: [(u8, f32); 16],
    stacked: usize,
    pub mode: Mode,
    /// The number of voices that are used, of those that exist.
    pub limit: usize,
}

impl<V: Voice> Poly<V> {
    pub fn new(n: usize, make: impl Fn(usize) -> V) -> Self {
        Self {
            voices: (0..n).map(make).collect(),
            slots: (0..n).map(|_| Slot { pitch: 0, held: false, age: 0 }).collect(),
            clock: 0,
            stack: [(0, 0.0); 16],
            stacked: 0,
            mode: Mode::Poly,
            limit: n,
        }
    }

    /// The sounding voice with the latest note.
    pub fn latest(&self) -> Option<&V> {
        let sounding = self.voices.iter().zip(&self.slots).filter(|(v, _)| !v.idle());
        sounding.max_by_key(|(_, s)| s.age).map(|(v, _)| v)
    }

    /// Picks, in order: a voice with the same pitch, an idle one, the oldest released one,
    /// the oldest one.
    pub fn note_on(&mut self, pitch: u8, vel: f32) {
        self.clock += 1;
        if self.mode != Mode::Poly {
            let legato = self.mode == Mode::Legato && self.stacked > 0;
            self.unstack(pitch);
            if self.stacked == self.stack.len() {
                self.stack.copy_within(1.., 0);
                self.stacked -= 1;
            }
            self.stack[self.stacked] = (pitch, vel);
            self.stacked += 1;
            self.begin(0, pitch, vel, legato);
            return;
        }
        let i = (0..self.voices.len().min(self.limit.max(1)))
            .min_by_key(|&i| {
                let s = &self.slots[i];
                let rank = match () {
                    _ if s.pitch == pitch && !self.voices[i].idle() => 0,
                    _ if self.voices[i].idle() => 1,
                    _ if !s.held => 2,
                    _ => 3,
                };
                (rank, s.age)
            })
            .unwrap_or(0);
        self.begin(i, pitch, vel, false);
    }

    fn begin(&mut self, i: usize, pitch: u8, vel: f32, legato: bool) {
        self.slots[i] = Slot { pitch, held: true, age: self.clock };
        self.voices[i].start(pitch, vel, legato);
    }

    fn unstack(&mut self, pitch: u8) {
        if let Some(i) = self.stack[..self.stacked].iter().position(|s| s.0 == pitch) {
            self.stack.copy_within(i + 1.., i);
            self.stacked -= 1;
        }
    }

    pub fn note_off(&mut self, pitch: u8) {
        self.unstack(pitch);
        if self.mode != Mode::Poly && self.stacked > 0 {
            let (p, v) = self.stack[self.stacked - 1];
            if self.slots[0].pitch != p {
                self.begin(0, p, v, true);
            }
            return;
        }
        for (s, v) in self.slots.iter_mut().zip(&mut self.voices) {
            if s.held && s.pitch == pitch {
                s.held = false;
                v.release();
            }
        }
    }

    pub fn release_all(&mut self) {
        self.stacked = 0;
        for (s, v) in self.slots.iter_mut().zip(&mut self.voices) {
            s.held = false;
            v.release();
        }
    }
}

/// Renders one note offline: `gate` seconds held, `total` seconds in all. For graphs and tests.
pub fn render_note(patch: &Patch, sr: f32, pitch: u8, gate: f32, total: f32) -> (Vec<f32>, Vec<f32>) {
    let mut s = patch.build(sr);
    let n = (total * sr) as usize;
    let off = (gate * sr) as usize;
    let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
    s.note_on(pitch, 0.8);
    let mut at = 0;
    while at < n {
        if at == off {
            s.note_off(pitch);
        }
        let limit = if at < off { off.min(n) } else { n };
        let end = (at + MAX_BLOCK).min(limit);
        s.render(&mut l[at..end], &mut r[at..end]);
        at = end;
    }
    (l, r)
}

#[cfg(test)]
mod conformance {
    use super::*;

    const SR: f32 = 48000.0;

    /// All instruments, or those with the text of the variable `DEVICE` in their name.
    pub fn kinds() -> impl Iterator<Item = Kind> {
        let want = std::env::var("DEVICE").unwrap_or_default().to_lowercase();
        Kind::ALL.into_iter().filter(move |k| k.info().name.to_lowercase().contains(&want))
    }

    fn peak(x: &[f32]) -> f32 {
        x.iter().fold(0.0, |a, b| a.max(b.abs()))
    }

    fn each_preset(f: impl Fn(&str, &Patch)) {
        for k in kinds() {
            for i in 0..k.info().presets.len() {
                let (name, patch) = Patch::preset(k, i);
                f(&format!("{}/{name}", k.info().name), &patch);
            }
        }
    }

    #[test]
    fn cymbals_ring_on_without_clicks() {
        // The steps between frames right after a repeated soft hit are not larger than before it.
        for (kind, pitch) in [(Kind::DrumKit, 49), (Kind::LayeredDrumKit, 49), (Kind::LayeredDrumKit, 51)] {
            let mut s = Patch::preset(kind, 0).1.build(SR);
            let mut play = |vel: f32, n: usize| {
                let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
                s.note_on(pitch, vel);
                s.render(&mut l, &mut r);
                l
            };
            let a = play(1.0, 9600);
            let b = play(0.05, 9600);
            let step = |x: &[f32]| x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
            let edge = [&a[9590..], &b[..10]].concat();
            assert!(step(&edge) < 1.5 * step(&a[8600..]), "{kind:?} {pitch}: {} {}", step(&edge), step(&a[8600..]));
            let rms = |x: &[f32]| (x.iter().map(|x| x * x).sum::<f32>() / x.len() as f32).sqrt();
            assert!(rms(&b[..480]) > 0.6 * rms(&a[9120..]), "{kind:?} {pitch} stops when it is hit again");
        }
    }

    #[test]
    fn shared_percussion_values_of_older_songs_are_kept() {
        let song = r#"{"synth":"Analog Drum Kit","params":{"perc.decay":0.2,"perc.level":0.3}}"#;
        let p: Patch = serde_json::from_str(song).unwrap();
        let get = |id: &str| params::to_map(p.kind.info().params, &p.values)[id];
        assert!((get("rim.decay") - 0.07).abs() < 1e-5 && (get("bell.decay") - 0.44).abs() < 1e-5);
        assert!((get("shaker.level") - 0.3).abs() < 1e-5);
    }

    #[test]
    fn no_note_is_left_after_a_mode_change() {
        for k in kinds() {
            let Some(m) = k.info().params.iter().position(|d| d.id() == "voice.mode") else { continue };
            let mut p = Patch::preset(k, 0).1;
            p.values[m] = 0.0;
            let mut s = p.build(48000.0);
            let (mut l, mut r) = ([0.0; 64], [0.0; 64]);
            [48, 52, 55].into_iter().for_each(|n| s.note_on(n, 1.0));
            s.render(&mut l, &mut r);
            p.values[m] = 1.0;
            s.set_params(&p.values, false);
            s.note_on(60, 1.0);
            [48, 52, 55, 60].into_iter().for_each(|n| s.note_off(n));
            (0..15000).for_each(|_| s.render(&mut l, &mut r));
            assert!(l.iter().all(|x| x.abs() < 1e-4), "{}", k.info().name);
        }
    }

    #[test]
    fn every_device_is_in_one_group() {
        use crate::{fx::FxKind, midi::MidiKind};
        fn check<K: PartialEq + std::fmt::Debug>(all: &[K], groups: &[(&str, &[K])]) {
            for k in all {
                assert_eq!(groups.iter().flat_map(|g| g.1).filter(|g| *g == k).count(), 1, "{k:?}");
            }
        }
        check(&Kind::ALL, Kind::GROUPS);
        check(&FxKind::ALL, FxKind::GROUPS);
        check(&MidiKind::ALL, MidiKind::GROUPS);
    }

    #[test]
    fn tables_are_valid() {
        for k in kinds() {
            params::check_table(k.info().name, k.info().params, k.info().presets);
            for g in k.info().tabs.iter().flat_map(|t| t.1) {
                assert!(k.info().params.iter().any(|d| d.group == *g), "{}: no group {g}", k.info().name);
            }
        }
    }

    #[test]
    fn graphs_are_valid() {
        for k in kinds() {
            let info = k.info();
            crate::graph::check(info.name, info.params, info.graphs, |g| info.group_name(g));
        }
    }

    #[test]
    fn silent_at_rest() {
        each_preset(|name, p| {
            let mut s = p.build(SR);
            let (mut l, mut r) = ([9.0; 64], [9.0; 64]);
            s.render(&mut l, &mut r);
            assert!(peak(&l) < 1e-4 && peak(&r) < 1e-4, "{name}");
        });
    }

    #[test]
    fn loudness_is_sane_and_notes_end() {
        each_preset(|name, p| {
            let info = p.kind.info();
            let pitches: Vec<u8> =
                if p.kind.is_drums() { info.pads.iter().map(|p| p.pitch).collect() } else { vec![36, info.home, 84] };
            for pitch in pitches {
                let (l, r) = render_note(p, SR, pitch, 0.5, 20.0);
                let top = peak(&l).max(peak(&r));
                assert!(l.iter().chain(&r).all(|x| x.is_finite()), "{name} {pitch}");
                assert!((0.03..1.3).contains(&top), "{name} {pitch}: peak {top}");
                let tail = peak(&l[l.len() - 4800..]);
                assert!(tail < 0.003, "{name} {pitch}: tail {tail}");
            }
        });
    }

    #[test]
    fn extreme_values_stay_finite() {
        for k in kinds() {
            let info = k.info();
            for hi in [false, true] {
                let values = info.params.iter().map(|d| if hi { d.max } else { d.min }).collect();
                let mut s = Patch { kind: k, values }.build(SR);
                let (mut l, mut r) = ([0.0; 64], [0.0; 64]);
                for i in 0..2000u32 {
                    if i % 20 == 0 {
                        s.note_on((i * 7 % 128) as u8, 1.0);
                    }
                    s.render(&mut l, &mut r);
                    assert!(peak(&l) < 60.0 && l.iter().chain(&r).all(|x| x.is_finite()), "{}", info.name);
                }
            }
        }
    }

    #[test]
    fn block_size_has_no_effect() {
        each_preset(|name, p| {
            let run = |size: usize| {
                let mut s = p.build(SR);
                s.note_on(p.kind.info().home, 1.0);
                let (mut l, mut r) = (vec![0.0; 6400], vec![0.0; 6400]);
                for (l, r) in l.chunks_mut(size).zip(r.chunks_mut(size)) {
                    s.render(l, r);
                }
                l
            };
            for (a, b) in run(64).iter().zip(run(7)) {
                assert!((a - b).abs() < 1e-3, "{name}");
            }
        });
    }

    #[test]
    fn stray_note_offs_and_stealing() {
        for k in kinds() {
            let mut s = Patch::preset(k, 0).1.build(SR);
            s.note_off(60);
            for p in 0..127 {
                s.note_on(p, 1.0);
            }
            (0..127).for_each(|p| s.note_off(p));
            let (mut l, mut r) = ([0.0; 64], [0.0; 64]);
            for _ in 0..15000 {
                s.render(&mut l, &mut r);
            }
            assert!(peak(&l) < 0.003, "{:?}", k);
        }
    }

    /// Fundamental frequency from the autocorrelation peak near the expected period.
    fn measured_hz(x: &[f32], want: f32) -> f32 {
        let corr = |lag: usize| -> f32 { x[..8000].iter().zip(&x[lag..]).map(|(a, b)| a * b).sum() };
        let base = SR / want;
        // A lag of several periods gives a finer frequency resolution.
        let k = (2000.0 / base).floor().max(1.0);
        let c = (base * k) as usize;
        let w = (base * 0.4) as usize;
        let best = (c - w..c + w).max_by(|a, b| corr(*a).total_cmp(&corr(*b))).unwrap();
        let (a, b, d) = (corr(best - 1), corr(best), corr(best + 1));
        SR * k / (best as f32 + 0.5 * (a - d) / (a - 2.0 * b + d))
    }

    #[test]
    fn melodic_instruments_are_in_tune() {
        for k in kinds().filter(|k| !k.is_drums()) {
            // Detune is disabled so that a single pitch is present.
            let mut p = Patch { kind: k, values: params::defaults(k.info().params) };
            for (d, v) in k.info().params.iter().zip(&mut p.values) {
                if d.name.contains("etune") || d.name == "Fine" {
                    *v = 0.0;
                }
            }
            for pitch in [40, 57, 69, 81] {
                let (l, _) = render_note(&p, SR, pitch, 1.0, 1.0);
                let want = crate::dsp::pitch_hz(pitch as f32);
                let cents = 1200.0 * (measured_hz(&l[9600..], want) / want).log2();
                assert!(cents.abs() < 6.0, "{:?} {pitch}: {cents} cents", k);
            }
        }
    }
}

#[cfg(test)]
mod levels {
    use super::conformance::kinds;
    use super::*;
    /// Prints the CPU load of eight held notes, and below peak and loudness of each preset: `cargo test levels -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn cost() {
        for k in kinds() {
            for i in 0..k.info().presets.len() {
                let (name, p) = Patch::preset(k, i);
                let mut s = p.build(48000.0);
                let (mut l, mut r) = ([0.0; 64], [0.0; 64]);
                (0..8).for_each(|n| s.note_on(k.info().home + n * 3, 1.0));
                let t = std::time::Instant::now();
                (0..3750).for_each(|_| s.render(&mut l, &mut r));
                println!("{:26} {name:16} {:5.2}% of one core", k.info().name, t.elapsed().as_secs_f32() / 5.0 * 100.0);
            }
        }
    }

    #[test]
    #[ignore]
    fn table() {
        for k in kinds() {
            for i in 0..k.info().presets.len() {
                let (name, p) = Patch::preset(k, i);
                let list: Vec<u8> = if k.is_drums() { k.info().pads.iter().map(|p| p.pitch).collect() } else { vec![36, 48, 60, 72, 84] };
                let cells: Vec<String> = list.iter().map(|&n| {
                    let (l, r) = render_note(&p, 48000.0, n, 1.0, 1.0);
                    let pk = l.iter().chain(&r).fold(0.0f32, |a, b| a.max(b.abs()));
                    let loud = l.chunks(2400).zip(r.chunks(2400)).map(|(l, r)| (l.iter().chain(r).map(|x| x * x).sum::<f32>() / 4800.0).sqrt()).fold(0.0f32, f32::max);
                    format!("{pk:.2}/{loud:.2}")
                }).collect();
                println!("{:26} {name:16} {}", k.info().name, cells.join(" "));
            }
        }
    }
}
