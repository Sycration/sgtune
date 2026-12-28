//! # The effect API
//!
//! Every effect implements [`Effect`] and is registered through [`FxKind`] and [`FxInfo`]. As
//! with instruments, the rest of the program (chains, editor, graphs, song files) is driven by
//! that registration. A guide is in `docs/EFFECTS.md`.
//!
//! ## Where effects are used
//!
//! An effect is always placed in a [`Slot`]. There are three kinds of places:
//!
//! - the **chain of a track**, after the instrument and before the mixer strip;
//! - the **chain of a bus**, which receives the signals of tracks and other buses. An effect that
//!   is shared by means of sends, such as a reverb, has its `Mix` at 100%;
//! - the **master chain**, which is followed by the master level and the fixed [`limiter`].
//!
//! ## Key inputs
//!
//! An effect with [`FxInfo::keyed`] can be controlled by the signals of other tracks and buses, as
//! in sidechain compression. The connection is made by the user and is described in
//! [`crate::routing`]. The effect only has to read its control signal with [`Ctx::key`], by which
//! the own input is returned while nothing is connected. An effect that uses the key as a second
//! signal, such as the carrier of a ring modulator, can test [`Ctx::side`] instead.
//!
//! ## Lifecycle
//!
//! 1. The UI thread calls [`FxInfo::make`] with the sample rate. **All allocation is done here.**
//! 2. [`Effect::set_params`] is called once with `jump = true`, still on the UI thread.
//! 3. The instance is moved to the audio thread, where `set_params`, `process` and `reset` are
//!    called. It stays the same instance when the slot is moved, also to another position.
//! 4. After the slot is removed, the instance is moved back to the UI thread and dropped there.
//!
//! Bypass is handled by the engine, with a short crossfade. A bypassed effect is not processed.
//!
//! ## Rules
//!
//! The real-time rules are those of [`crate::synth`]: no allocation, locks, system calls, panics
//! or unbounded loops in any [`Effect`] method. In addition:
//!
//! - **Silence in, silence out.** Without input, the output must decay to silence.
//! - **No added latency.** The dry part must not be delayed, as there is no compensation.
//! - **Tempo** is read from [`Ctx`] in each call and can change at any time.
//! - **Blocks** are 1 to [`MAX_BLOCK`](crate::synth::MAX_BLOCK) frames, and the result must not
//!   depend on their length. [`Control`] handles this for parameter updates.
//! - An effect with a dry/wet balance names that parameter `Mix`. At 0 the input is unchanged.
//!
//! The conformance tests at the end of this file are run for every [`FxKind`].

pub mod chorus;
pub mod compressor;
pub mod crusher;
pub mod delay;
pub mod detector;
pub mod drive;
pub mod eq;
pub mod parametric_eq;
pub mod peak_limiter;
pub mod room_reverb;
pub mod scope;
pub mod spectrum;
pub mod vocoder;
pub mod limiter;
pub mod reverb;
pub mod tremolo;
pub mod ring_mod;
pub mod stereo_width;
pub mod gate;
pub mod sweep_filter;
pub mod phaser;
pub mod flanger;
pub mod multiband;
pub mod tape_echo;
pub mod pitch_shifter;
pub mod shimmer;

use crate::graph::Graph;
use crate::live::Report;
use crate::params::{self, Defs, Smooth};
use crate::synth::Preset;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The most effects in one chain.
pub const MAX_CHAIN: usize = 8;
/// The most values of [`FxInfo::reductions`].
pub const MAX_REDUCTIONS: usize = 3;

/// Song state that is passed to every [`Effect::process`] call.
#[derive(Clone, Copy)]
pub struct Ctx<'a> {
    pub bpm: f32,
    /// The left and right signal of the key input, with the length of the block, if one is
    /// connected; the sum if there are several. It is only set for effects with [`FxInfo::keyed`]. See [`Ctx::key`].
    pub side: Option<(&'a [f32], &'a [f32])>,
}

impl Ctx<'_> {
    pub const fn new(bpm: f32) -> Self {
        Self { bpm, side: None }
    }

    /// The signal by which the effect is controlled in frame `i` of the block: that of the key
    /// input, or `own`, the input of the effect, if nothing is connected.
    #[inline]
    pub fn key(&self, i: usize, own: (f32, f32)) -> (f32, f32) {
        self.side.map_or(own, |(l, r)| (l[i], r[i]))
    }
}

/// A stereo processor in a chain. See the [module documentation](self) for the rules.
pub trait Effect: Send {
    /// Receives the complete parameter set, in the order of [`FxInfo::params`].
    ///
    /// Every value is inside its range. The call is made after each edit of the song, whether or
    /// not anything was changed. With `jump` set, no audio has been processed yet and smoothing
    /// should be skipped.
    fn set_params(&mut self, v: &[f32], jump: bool);

    /// Replaces the contents of `l` and `r` with the processed signal.
    ///
    /// The slices have equal lengths, from 1 to [`MAX_BLOCK`](crate::synth::MAX_BLOCK).
    fn process(&mut self, l: &mut [f32], r: &mut [f32], ctx: &Ctx);

    /// Clears all signal memory: delay lines, filter states and envelopes.
    ///
    /// The call is made on the audio thread after a bypass, so that an old tail is not heard when
    /// the effect is switched on again. Parameters are kept.
    fn reset(&mut self);

    /// Writes what is shown in the graphs, such as the phase of an LFO. See [`crate::live`].
    ///
    /// The first [`FxInfo::reductions`] values are the present gain reductions in dB, from 0 up.
    /// The other positions are free. The call is made after a block while the effect is shown.
    fn live(&self, _out: &mut Report) {}
}

/// The static description of an effect.
pub struct FxInfo {
    /// Shown in the UI and written to song files, so it must never be changed after release.
    ///
    /// The name is descriptive, for example "Ping-Pong Delay" or "3-Band EQ".
    pub name: &'static str,
    /// Whether the effect has a key input (sidechain), read with [`Ctx::key`].
    pub keyed: bool,
    /// The number of gain reductions, one per band, that are reported by [`Effect::live`]. With
    /// at least one, meters are shown beside the parameters.
    pub reductions: usize,
    /// The parameter table. The conventions are those of
    /// [`synth::Info::params`](crate::synth::Info::params).
    pub params: Defs,
    /// At least one preset. The first is used for new slots.
    pub presets: &'static [Preset],
    /// Drawings with handles, see [`crate::graph`]; can be empty.
    pub graphs: &'static [Graph],
    /// Creates an instance for a sample rate in Hz. This is the only place for allocation.
    pub make: fn(sr: f32) -> Box<dyn Effect>,
}

/// The available effects.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FxKind {
    Eq,
    ParametricEq,
    Compressor,
    PeakLimiter,
    Drive,
    Crusher,
    Chorus,
    Delay,
    Reverb,
    Tremolo,
    RingMod,
    Vocoder,
    StereoWidth,
    Gate,
    SweepFilter,
    Phaser,
    Flanger,
    Multiband,
    TapeEcho,
    PitchShifter,
    Shimmer,
    RoomReverb,
    Scope,
    Spectrum,
}

impl FxKind {
    pub const ALL: [FxKind; 24] = [
        FxKind::Eq,
        FxKind::ParametricEq,
        FxKind::Compressor,
        FxKind::PeakLimiter,
        FxKind::Drive,
        FxKind::Crusher,
        FxKind::Chorus,
        FxKind::Delay,
        FxKind::Reverb,
        FxKind::Tremolo,
        FxKind::RingMod,
        FxKind::Vocoder,
        FxKind::StereoWidth,
        FxKind::Gate,
        FxKind::SweepFilter,
        FxKind::Phaser,
        FxKind::Flanger,
        FxKind::Multiband,
        FxKind::TapeEcho,
        FxKind::PitchShifter,
        FxKind::Shimmer,
        FxKind::RoomReverb,
        FxKind::Scope,
        FxKind::Spectrum,
    ];

    /// All effects by function, in the order of the menus. Each is in exactly one group.
    pub const GROUPS: &[(&str, &[FxKind])] = &[
        ("Dynamics", &[FxKind::Compressor, FxKind::Multiband, FxKind::PeakLimiter, FxKind::Gate]),
        ("EQ & filter", &[FxKind::Eq, FxKind::ParametricEq, FxKind::SweepFilter]),
        ("Distortion", &[FxKind::Drive, FxKind::Crusher]),
        ("Modulation", &[FxKind::Chorus, FxKind::Flanger, FxKind::Phaser, FxKind::Tremolo, FxKind::RingMod]),
        ("Delay", &[FxKind::Delay, FxKind::TapeEcho]),
        ("Reverb", &[FxKind::Reverb, FxKind::RoomReverb, FxKind::Shimmer]),
        ("Pitch & voice", &[FxKind::PitchShifter, FxKind::Vocoder]),
        ("Stereo", &[FxKind::StereoWidth]),
        ("Analysis", &[FxKind::Scope, FxKind::Spectrum]),
    ];

    pub fn info(self) -> &'static FxInfo {
        match self {
            FxKind::Eq => &eq::INFO,
            FxKind::ParametricEq => &parametric_eq::INFO,
            FxKind::PeakLimiter => &peak_limiter::INFO,
            FxKind::Compressor => &compressor::INFO,
            FxKind::Drive => &drive::INFO,
            FxKind::Crusher => &crusher::INFO,
            FxKind::Chorus => &chorus::INFO,
            FxKind::Delay => &delay::INFO,
            FxKind::Reverb => &reverb::INFO,
            FxKind::Tremolo => &tremolo::INFO,
            FxKind::Vocoder => &vocoder::INFO,
            FxKind::RingMod => &ring_mod::INFO,
            FxKind::StereoWidth => &stereo_width::INFO,
            FxKind::Gate => &gate::INFO,
            FxKind::SweepFilter => &sweep_filter::INFO,
            FxKind::Phaser => &phaser::INFO,
            FxKind::Flanger => &flanger::INFO,
            FxKind::Multiband => &multiband::INFO,
            FxKind::TapeEcho => &tape_echo::INFO,
            FxKind::PitchShifter => &pitch_shifter::INFO,
            FxKind::Shimmer => &shimmer::INFO,
            FxKind::RoomReverb => &room_reverb::INFO,
            FxKind::Scope => &scope::INFO,
            FxKind::Spectrum => &spectrum::INFO,
        }
    }
}

/// An effect in a chain, as stored in a song.
#[derive(Clone, Serialize, Deserialize)]
#[serde(try_from = "SlotFile", into = "SlotFile")]
pub struct Slot {
    /// Links the slot to its instance on the audio thread. Unique in a song; 0 is unassigned.
    pub id: u32,
    pub kind: FxKind,
    pub on: bool,
    /// The tracks and buses that are connected to the key input. See [`crate::routing`].
    pub keys: Vec<u32>,
    /// One value per entry of [`FxInfo::params`].
    pub values: Vec<f32>,
}

impl Slot {
    /// A slot with preset `i`, wrapped around the number of presets.
    pub fn new(id: u32, kind: FxKind, i: usize) -> Self {
        let info = kind.info();
        let changes = info.presets[i % info.presets.len()].1;
        Self { id, kind, on: true, keys: vec![], values: params::with_changes(info.params, changes) }
    }

    /// The same slot with one parameter set, by id. Unknown ids are ignored.
    pub fn with(mut self, id: &str, v: f32) -> Self {
        let defs = self.kind.info().params;
        if let Some(i) = defs.iter().position(|d| d.id() == id) {
            self.values[i] = defs[i].clamp(v);
        }
        self
    }

    /// A new instance with these parameters. Allocates; not for the audio thread.
    pub fn build(&self, sr: f32) -> Box<dyn Effect> {
        let mut e = (self.kind.info().make)(sr);
        e.set_params(&self.values, true);
        e
    }
}

/// The stored form of a slot, with parameters keyed by id.
#[derive(Clone, Serialize, Deserialize)]
struct SlotFile {
    effect: String,
    on: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    keys: Vec<u32>,
    /// Only in files from when there was one key per effect.
    #[serde(default, skip_serializing)]
    key: Option<u32>,
    params: BTreeMap<String, f32>,
}

impl From<Slot> for SlotFile {
    fn from(s: Slot) -> Self {
        let info = s.kind.info();
        Self { effect: info.name.into(), on: s.on, keys: s.keys, key: None, params: params::to_map(info.params, &s.values) }
    }
}

impl TryFrom<SlotFile> for Slot {
    type Error = String;
    fn try_from(f: SlotFile) -> Result<Self, String> {
        let kind = FxKind::ALL.into_iter().find(|k| k.info().name == f.effect);
        if kind.is_none() {
            log!(File, "read", name = f.effect, error = "unknown effect");
        }
        let kind = kind.ok_or_else(|| format!("unknown effect \"{}\"", f.effect))?;
        let keys = f.keys.into_iter().chain(f.key).collect();
        Ok(Self { id: 0, kind, on: f.on, keys, values: params::from_map(kind.info().params, &f.params) })
    }
}

/// Smoothed parameters with an update every [`Control::FRAMES`] frames, independent of blocks.
///
/// ```ignore
/// let mut at = 0;
/// while at < l.len() {
///     let n = self.ctl.advance(l.len() - at);
///     let v = &self.ctl.par.now;
///     // compute coefficients from `v`, then process `n` frames from `at`
///     at += n;
/// }
/// ```
pub struct Control {
    pub par: Smooth,
    tick: usize,
}

impl Control {
    pub const FRAMES: usize = 16;

    pub fn new(defs: Defs) -> Self {
        Self { par: Smooth::new(defs), tick: 0 }
    }

    /// The number of frames, at most `left`, for which the current values are valid.
    pub fn advance(&mut self, left: usize) -> usize {
        if self.tick == 0 {
            self.par.step();
        }
        let n = (Self::FRAMES - self.tick).min(left);
        self.tick = (self.tick + n) % Self::FRAMES;
        n
    }
}

#[cfg(test)]
mod conformance {
    use super::*;
    use crate::dsp::{Rng, sin1};

    const SR: f32 = 48000.0;
    const CTX: Ctx = Ctx::new(120.0);

    /// All effects, or those with the text of the variable `DEVICE` in their name.
    fn kinds() -> impl Iterator<Item = FxKind> {
        let want = std::env::var("DEVICE").unwrap_or_default().to_lowercase();
        FxKind::ALL.into_iter().filter(move |k| k.info().name.to_lowercase().contains(&want))
    }

    /// Prints the CPU load and the output peak of each preset. Run with
    /// `cargo test fx::conformance::cost -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn cost() {
        each_preset(|name, s| {
            let mut e = s.build(SR);
            let (mut l, mut r) = signal(48000 * 5);
            let t = std::time::Instant::now();
            run(&mut *e, &mut l, &mut r, 64);
            let load = t.elapsed().as_secs_f32() / 5.0 * 100.0;
            println!("{name:40} {load:5.2}% of one core, peak {:.2}", peak(&l).max(peak(&r)));
        });
    }

    fn peak(x: &[f32]) -> f32 {
        x.iter().fold(0.0, |a, b| a.max(b.abs()))
    }

    fn run(e: &mut dyn Effect, l: &mut [f32], r: &mut [f32], size: usize) {
        l.chunks_mut(size).zip(r.chunks_mut(size)).for_each(|(l, r)| e.process(l, r, &CTX));
    }

    /// A tone with some noise, at a usual track level.
    fn signal(n: usize) -> (Vec<f32>, Vec<f32>) {
        let mut rng = Rng::new(3);
        let l: Vec<f32> = (0..n).map(|i| sin1(i as f32 * 220.0 / SR) * 0.3 + rng.bi() * 0.05).collect();
        let r = l.iter().map(|x| x * 0.7).collect();
        (l, r)
    }

    fn each_preset(f: impl Fn(&str, Slot)) {
        for k in kinds() {
            for (i, p) in k.info().presets.iter().enumerate() {
                f(&format!("{}/{}", k.info().name, p.0), Slot::new(1, k, i));
            }
        }
    }

    /// A loud key has an effect on `keyed` effects and on no others.
    #[test]
    fn keys_are_used_as_declared() {
        for k in kinds() {
            let info = k.info();
            let mut changed = false;
            for i in 0..info.presets.len() {
                let run = |key: Option<f32>, size: usize| {
                    let mut e = Slot::new(1, k, i).build(SR);
                    let (mut l, mut r) = signal(24000);
                    l.iter_mut().chain(&mut r).for_each(|x| *x *= 0.05);
                    let key = key.map(|g| {
                        let (l, r) = signal(24000);
                        (l.iter().map(|x| x * g).collect::<Vec<_>>(), r.iter().map(|x| x * g).collect::<Vec<_>>())
                    });
                    for at in (0..l.len()).step_by(size) {
                        let end = (at + size).min(l.len());
                        let side = key.as_ref().map(|k| (&k.0[at..end], &k.1[at..end]));
                        e.process(&mut l[at..end], &mut r[at..end], &Ctx { side, ..CTX });
                    }
                    l
                };
                let far = |a: &[f32], b: &[f32]| a.iter().zip(b).fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
                let loud = run(Some(1.0), 64);
                changed |= far(&run(None, 64), &loud) > 1e-3;
                // The key of the ring modulator is not a replacement for the input but for a tone.
                let same = k == FxKind::RingMod || far(&run(Some(0.05), 64), &run(None, 64)) < 1e-6;
                assert!(same, "{}: a key like the input", info.name);
                assert!(far(&run(Some(1.0), 7), &loud) < 1e-3, "{}: depends on the block size", info.name);
            }
            assert_eq!(changed, info.keyed, "{}", info.name);
        }
    }

    #[test]
    fn tables_are_valid() {
        for k in kinds() {
            params::check_table(k.info().name, k.info().params, k.info().presets);
            crate::graph::check(k.info().name, k.info().params, k.info().graphs, |g| g);
        }
    }

    #[test]
    fn silence_stays_silent() {
        each_preset(|name, s| {
            let (mut l, mut r) = (vec![0.0; 4800], vec![0.0; 4800]);
            run(&mut *s.build(SR), &mut l, &mut r, 64);
            assert!(peak(&l).max(peak(&r)) < 1e-6, "{name}");
        });
    }

    #[test]
    fn level_is_sane_and_tails_end() {
        each_preset(|name, s| {
            let mut e = s.build(SR);
            let (mut l, mut r) = signal(48000);
            run(&mut *e, &mut l, &mut r, 64);
            let top = peak(&l).max(peak(&r));
            assert!((0.05..1.2).contains(&top), "{name}: peak {top}");
            let (mut l, mut r) = (vec![0.0; 48000 * 30], vec![0.0; 48000 * 30]);
            run(&mut *e, &mut l, &mut r, 64);
            assert!(peak(&l[48000 * 29..]) < 1e-3, "{name}: the tail does not end");
        });
    }

    #[test]
    fn extreme_values_stay_finite() {
        for k in kinds() {
            for hi in [false, true] {
                let values = k.info().params.iter().map(|d| if hi { d.max } else { d.min }).collect();
                let mut e = Slot { id: 1, kind: k, on: true, keys: vec![], values }.build(SR);
                let (mut l, mut r) = signal(48000 * 4);
                run(&mut *e, &mut l, &mut r, 64);
                assert!(l.iter().chain(&r).all(|x| x.is_finite() && x.abs() < 60.0), "{k:?} {hi}");
            }
        }
    }

    #[test]
    fn block_size_has_no_effect() {
        each_preset(|name, s| {
            let go = |size| {
                let (mut l, mut r) = signal(9600);
                run(&mut *s.build(SR), &mut l, &mut r, size);
                l
            };
            assert!(go(64).iter().zip(go(7)).all(|(a, b)| (a - b).abs() < 1e-3), "{name}");
        });
    }

    #[test]
    fn mix_at_zero_is_transparent() {
        for k in kinds() {
            let Some(d) = k.info().params.iter().find(|d| d.name == "Mix") else { continue };
            let mut e = Slot::new(1, k, 0).with(&d.id(), 0.0).build(SR);
            let (mut l, mut r) = signal(9600);
            let dry = l.clone();
            run(&mut *e, &mut l, &mut r, 64);
            assert!(l.iter().zip(dry).all(|(a, b)| (a - b).abs() < 1e-5), "{k:?}");
        }
    }

    #[test]
    fn reset_ends_the_tail() {
        each_preset(|name, s| {
            let mut e = s.build(SR);
            let (mut l, mut r) = signal(48000);
            run(&mut *e, &mut l, &mut r, 64);
            e.reset();
            let (mut l, mut r) = (vec![0.0; 48000], vec![0.0; 48000]);
            run(&mut *e, &mut l, &mut r, 64);
            assert!(peak(&l).max(peak(&r)) < 1e-5, "{name}");
        });
    }
}
