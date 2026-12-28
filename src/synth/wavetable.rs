//! Wavetable Morph Synth: two wavetable oscillators, a sub oscillator, noise and one filter, with four
//! envelopes, eight drawn LFOs and 32 connections from them to nearly every parameter.
//!
//! ## Sound
//!
//! The tables are in [`wavetable_bank`](super::wavetable_bank). Reading is a cubic interpolation inside a
//! frame, a linear one between two frames, and a short crossfade between two mip levels, so neither the
//! position nor the pitch produce steps. The mip level is chosen from the largest phase increment that occurs:
//! pitch, unison detune and the stretch factor of the warp.
//!
//! A warp changes the phase with which a frame is read ([`warp`]), or combines the oscillator with another
//! one: phase modulation (*FM*), amplitude modulation (*AM*) and ring modulation (*RM*). Oscillator B is
//! computed first. When it is itself modulated by A, the previous frame of A is used.
//!
//! *Remap* reads the phase from a drawn curve, which is kept as a table with [`REMAP`] entries.
//!
//! The filter types are in [`filter_models`](super::filter_models). Each of the four sources is sent through the
//! filter or past it.
//!
//! With `Quality` at 2x, all of this runs at twice the sample rate, and the sum of the voices is reduced by a
//! half-band filter. This is only done while harmonics are added by a warp, the drive or the filter
//! ([`Wavetable::rough`]). Even then, oscillators without a warp are computed at the normal rate, and their sum is
//! raised to the other one by [`Double`].
//!
//! Each part of a voice is computed for a whole control block before the next one. With many voices in unison, nearly
//! all of the time is spent in [`read_block`].
//!
//! ## Control
//!
//! Each voice has a control block of [`CTRL`] frames of its own, which starts with its note. In it, the
//! envelopes and LFOs are moved on, the connections are added to the positions of the parameters in their
//! ranges ([`Wavetable::modulate`]), and everything is derived from the result. Levels are interpolated.
//!
//! The parameters are in four parts: the ordinary ones ([`CORE`]), the connections, the drawn curves of the
//! LFOs and those of the remap. Only the first two are smoothed.

use super::filter_models::{self, Coefs, Filter};
use super::wavetable_bank::{Bank, FRAMES, H0, MIPS, NOISE, NOISE_NAMES, TABLE_NAMES, TABLES, bank, noises, size};
use super::{Info, Mode, Poly, Synth, Tab, Voice};
use crate::dsp::{Halve, Rng, osc, pitch_hz, tanh, wrap};
use crate::live::Report;
use crate::modulation::{self, Ahdsr, Chaos, EnvSet, Mods, Points, SHAPE, SLOT, Shape, Source, bend};
use crate::params::{Curve::*, Defs, ParamDef, Smooth, Unit, choice, p, pct, secs};
use std::collections::BTreeMap;
use std::f32::consts::{PI, TAU};

/// Frames between updates of modulation, filter coefficients and smoothed parameters.
const CTRL: usize = 16;
const UNI: usize = 16;
const VOICES: usize = 16;
pub const REMAP: usize = 256;

const OFF_ON: &[&str] = &["Off", "On"];
pub const WARPS: &[&str] = &[
    "Off", "Sync", "Sync Half", "Sync Window", "Bend +", "Bend -", "Bend +/-", "Twist", "PWM", "Asym +", "Asym -",
    "Asym +/-", "Flip", "Mirror", "Remap 1", "Remap 2", "Remap 3", "Remap 4", "Quantize", "FM Osc", "AM Osc", "RM Osc",
    "FM Noise", "FM Sub",
];
const FM_OSC: usize = 19;
const AM_OSC: usize = 20;
const RM_OSC: usize = 21;
const FM_NOISE: usize = 22;
const FM_SUB: usize = 23;

/// The semitones that are added to the voices of the unison in turn.
const STACKS: [&[f32]; 7] = [&[0.0], &[0.0, 12.0], &[0.0, 12.0, 24.0], &[0.0, 7.0, 12.0], &[0.0, 7.0, 12.0, 19.0], &[0.0, -12.0], &[0.0, -12.0, -24.0]];

const SYNC: &[&str] = &[
    "Free", "32 bar", "16 bar", "8 bar", "4 bar", "2 bar", "1/1", "1/2", "1/4", "1/8", "1/16", "1/32", "1/64", "1/2.", "1/4.",
    "1/8.", "1/16.", "1/2T", "1/4T", "1/8T", "1/16T", "1/32T",
];
/// The length of one cycle in beats for each entry of `SYNC`; the first is unused. A bar has four beats.
const BEATS: [f32; 22] = [
    1.0, 128.0, 64.0, 32.0, 16.0, 8.0, 4.0, 2.0, 1.0, 0.5, 0.25, 0.125, 0.0625, 3.0, 1.5, 0.75, 0.375, 4.0 / 3.0, 2.0 / 3.0,
    1.0 / 3.0, 1.0 / 6.0, 1.0 / 12.0,
];

// The parts of the table.
const OSC: usize = 19;
const SUB: usize = OSC * 2;
const NOI: usize = SUB + 4;
const FIL: usize = NOI + 8;
const INPUT: usize = FIL + 8;
const ENV: usize = INPUT + 4;
const ENVS: usize = 4;
const LFO: usize = ENV + ENVS * 8;
const LFOS: usize = 8;
const LFO_N: usize = 7;
const MACRO: usize = LFO + LFOS * LFO_N;
const CURVES: usize = MACRO + 4;
const VOI: usize = CURVES + 4;
/// The number of ordinary parameters.
const CORE: usize = VOI + 10;
const SLOTS: usize = 32;
const DRAWN: usize = CORE + SLOTS * SLOT;
const N: usize = DRAWN + (LFOS + 2) * SHAPE;

const fn oscillator(g: &'static str, u: &'static str, pos: f32, level: f32) -> [ParamDef; OSC] {
    [
        choice(g, "Table", TABLE_NAMES, 0),
        pct(g, "Position", pos),
        choice(g, "Warp", WARPS, 0),
        pct(g, "Warp Amt", 0.4),
        p(g, "Octave", -4.0, 4.0, 0.0, Int, Unit::None),
        p(g, "Semi", -24.0, 24.0, 0.0, Int, Unit::Semi),
        p(g, "Fine", -100.0, 100.0, 0.0, Lin, Unit::Cent),
        p(g, "Coarse", -64.0, 64.0, 0.0, Lin, Unit::Semi),
        p(g, "Pan", -1.0, 1.0, 0.0, Lin, Unit::Pan),
        p(g, "Phase", 0.0, 360.0, 0.0, Lin, Unit::Deg),
        pct(g, "Random", 1.0),
        pct(g, "Level", level),
        p(u, "Voices", 1.0, UNI as f32, 1.0, Int, Unit::None),
        p(u, "Detune", 0.0, 1200.0, 12.0, Cube, Unit::Cent),
        pct(u, "Blend", 0.5),
        pct(u, "Width", 0.6),
        choice(u, "Spacing", &["Even", "Super", "Outer", "Inner", "Random"], 0),
        choice(u, "Stack", &["Off", "+12", "+12 +24", "+7 +12", "+7 +12 +19", "-12", "-12 -24"], 0),
        p(u, "Spread", -1.0, 1.0, 0.0, Lin, Unit::Pct),
    ]
}

const fn envelope(g: &'static str, decay: f32, sustain: f32) -> [ParamDef; 8] {
    [
        secs(g, "Attack", 0.0005, 32.0, 0.002),
        p(g, "Hold", 0.0, 32.0, 0.0, Cube, Unit::Sec),
        secs(g, "Decay", 0.001, 32.0, decay),
        pct(g, "Sustain", sustain),
        secs(g, "Release", 0.001, 32.0, 0.2),
        p(g, "Att Curve", -1.0, 1.0, 0.15, Lin, Unit::Pct),
        p(g, "Dec Curve", -1.0, 1.0, 0.4, Lin, Unit::Pct),
        p(g, "Rel Curve", -1.0, 1.0, 0.5, Lin, Unit::Pct),
    ]
}

const fn lfo(g: &'static str) -> [ParamDef; LFO_N] {
    [
        choice(g, "Mode", &["Note", "Once", "Free"], 0),
        choice(g, "Sync", SYNC, 0),
        p(g, "Rate", 0.01, 100.0, 1.5, Exp, Unit::Hz),
        p(g, "Phase", 0.0, 360.0, 0.0, Lin, Unit::Deg),
        p(g, "Delay", 0.0, 16.0, 0.0, Cube, Unit::Sec),
        p(g, "Rise", 0.0, 16.0, 0.0, Cube, Unit::Sec),
        p(g, "Smooth", 0.0, 1.0, 0.0, Cube, Unit::Sec),
    ]
}

const fn put<const K: usize>(mut all: [ParamDef; N], at: usize, part: [ParamDef; K]) -> [ParamDef; N] {
    let mut i = 0;
    while i < K {
        all[at + i] = part[i];
        i += 1;
    }
    all
}

const ENV_NAMES: [&str; ENVS] = ["Env 1", "Env 2", "Env 3", "Env 4"];
const LFO_NAMES: [&str; LFOS] = ["LFO 1", "LFO 2", "LFO 3", "LFO 4", "LFO 5", "LFO 6", "LFO 7", "LFO 8"];
const DRAWN_NAMES: [&str; LFOS + 2] = [
    "LFO 1 shape", "LFO 2 shape", "LFO 3 shape", "LFO 4 shape", "LFO 5 shape", "LFO 6 shape", "LFO 7 shape", "LFO 8 shape",
    "Remap A", "Remap B",
];
const MOD_NAMES: [&str; SLOTS] = {
    macro_rules! names { ($($n:literal)*) => { [$(concat!("Mod ", $n)),*] } }
    names!(1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32)
};

static TABLE: [ParamDef; N] = {
    let mut t = [pct("", "", 0.0); N];
    t = put(t, 0, oscillator("Osc A", "Unison A", 0.0, 0.8));
    t = put(t, OSC, oscillator("Osc B", "Unison B", 0.5, 0.0));
    t = put(t, SUB, [
        choice("Sub", "Wave", &["Sine", "Rounded", "Triangle", "Saw", "Square", "Pulse"], 0),
        p("Sub", "Octave", -4.0, 4.0, -1.0, Int, Unit::None),
        p("Sub", "Pan", -1.0, 1.0, 0.0, Lin, Unit::Pan),
        pct("Sub", "Level", 0.0),
    ]);
    t = put(t, NOI, [
        choice("Noise", "Sound", NOISE_NAMES, 0),
        pct("Noise", "Start", 0.0),
        pct("Noise", "Random", 1.0),
        p("Noise", "Pitch", -48.0, 48.0, 0.0, Lin, Unit::Semi),
        choice("Noise", "Track", OFF_ON, 0),
        choice("Noise", "Play", &["Loop", "Once"], 0),
        p("Noise", "Pan", -1.0, 1.0, 0.0, Lin, Unit::Pan),
        pct("Noise", "Level", 0.0),
    ]);
    t = put(t, FIL, [
        choice("Filter", "Type", filter_models::NAMES, 7),
        p("Filter", "Cutoff", 30.0, 18000.0, 6000.0, Exp, Unit::Hz),
        pct("Filter", "Reso", 0.1),
        pct("Filter", "Drive", 0.0),
        pct("Filter", "Var", 0.5),
        p("Filter", "Pan", -1.0, 1.0, 0.0, Lin, Unit::Pan),
        pct("Filter", "Mix", 1.0),
        pct("Filter", "Track", 0.3),
    ]);
    t = put(t, INPUT, [
        choice("Filter in", "Osc A", OFF_ON, 1),
        choice("Filter in", "Osc B", OFF_ON, 1),
        choice("Filter in", "Sub", OFF_ON, 1),
        choice("Filter in", "Noise", OFF_ON, 1),
    ]);
    t = put(t, ENV, envelope(ENV_NAMES[0], 0.4, 0.8));
    t = put(t, ENV + 8, envelope(ENV_NAMES[1], 0.4, 0.3));
    t = put(t, ENV + 16, envelope(ENV_NAMES[2], 0.5, 0.0));
    t = put(t, ENV + 24, envelope(ENV_NAMES[3], 0.15, 0.0));
    let mut i = 0;
    while i < LFOS {
        t = put(t, LFO + i * LFO_N, lfo(LFO_NAMES[i]));
        i += 1;
    }
    t = put(t, MACRO, [
        pct("Macros", "Macro 1", 0.0),
        pct("Macros", "Macro 2", 0.0),
        pct("Macros", "Macro 3", 0.0),
        pct("Macros", "Macro 4", 0.0),
        p("Sources", "Vel Curve", -1.0, 1.0, 0.0, Lin, Unit::Pct),
        p("Sources", "Key Curve", -1.0, 1.0, 0.0, Lin, Unit::Pct),
        p("Sources", "Chaos 1", 0.01, 50.0, 0.5, Exp, Unit::Hz),
        p("Sources", "Chaos 2", 0.01, 50.0, 2.0, Exp, Unit::Hz),
    ]);
    t = put(t, VOI, [
        choice("Voice", "Mode", &["Poly", "Mono", "Legato"], 0),
        p("Voice", "Voices", 1.0, VOICES as f32, 12.0, Int, Unit::None),
        p("Voice", "Glide", 0.0, 10.0, 0.0, Cube, Unit::Sec),
        choice("Voice", "Slide", &["Overlap", "Always"], 0),
        choice("Voice", "Time for", &["Glide", "Octave"], 0),
        p("Voice", "Bend", -1.0, 1.0, 0.0, Lin, Unit::Pct),
        pct("Voice", "Velocity", 0.5),
        p("Voice", "Tune", -48.0, 48.0, 0.0, Lin, Unit::Semi),
        choice("Voice", "Quality", &["1x", "2x"], 1),
        pct("Voice", "Level", 0.7),
    ]);
    let mut i = 0;
    while i < SLOTS {
        t = put(t, CORE + i * SLOT, modulation::slot(MOD_NAMES[i]));
        i += 1;
    }
    let mut i = 0;
    while i < LFOS + 2 {
        t = put(t, DRAWN + i * SHAPE, modulation::shape(DRAWN_NAMES[i], i >= LFOS));
        i += 1;
    }
    t
};
const PARAMS: Defs = &TABLE;

const fn source(name: &'static str, tab: &'static str, both_ways: bool) -> Source {
    Source { name, tab, both_ways }
}

const S_ENV: usize = 1;
const S_LFO: usize = S_ENV + ENVS;
const S_MACRO: usize = S_LFO + LFOS;
const S_VEL: usize = S_MACRO + 4;
const S_KEY: usize = S_VEL + 1;
const S_RANDOM: usize = S_KEY + 1;
const S_ALT: usize = S_RANDOM + 2;
const S_CHAOS: usize = S_ALT + 2;
const S_NOISE: usize = S_CHAOS + 2;
const SOURCES: usize = S_NOISE + 1;

/// Songs refer to sources and targets by their position, so new ones are only added at the end.
static MODS: Mods = Mods {
    sources: &[
        source("Off", "", false),
        source("Env 1", "Env 1", false),
        source("Env 2", "Env 2", false),
        source("Env 3", "Env 3", false),
        source("Env 4", "Env 4", false),
        source("LFO 1", "LFO 1", true),
        source("LFO 2", "LFO 2", true),
        source("LFO 3", "LFO 3", true),
        source("LFO 4", "LFO 4", true),
        source("LFO 5", "LFO 5", true),
        source("LFO 6", "LFO 6", true),
        source("LFO 7", "LFO 7", true),
        source("LFO 8", "LFO 8", true),
        source("Macro 1", "Macros", false),
        source("Macro 2", "Macros", false),
        source("Macro 3", "Macros", false),
        source("Macro 4", "Macros", false),
        source("Velocity", "Macros", false),
        source("Key", "Macros", true),
        source("Random 1", "Macros", true),
        source("Random 2", "Macros", true),
        // 0 and 1 for every other note.
        source("Alternate 1", "Macros", false),
        // 0, 1/3, 2/3 and 1 for four notes in turn.
        source("Alternate 2", "Macros", false),
        source("Chaos 1", "Macros", true),
        source("Chaos 2", "Macros", true),
        source("Noise", "Sub + Noise", true),
    ],
    targets: &[
        "", "osc_a.position", "osc_a.warp_amt", "osc_a.fine", "osc_a.coarse", "osc_a.pan", "osc_a.phase", "osc_a.random",
        "osc_a.level", "unison_a.detune", "unison_a.blend", "unison_a.width", "unison_a.spread",
        "osc_b.position", "osc_b.warp_amt", "osc_b.fine", "osc_b.coarse", "osc_b.pan", "osc_b.phase", "osc_b.random",
        "osc_b.level", "unison_b.detune", "unison_b.blend", "unison_b.width", "unison_b.spread",
        "sub.pan", "sub.level", "noise.start", "noise.pitch", "noise.pan", "noise.level",
        "filter.cutoff", "filter.reso", "filter.drive", "filter.var", "filter.pan", "filter.mix",
        "env_1.attack", "env_1.hold", "env_1.decay", "env_1.sustain", "env_1.release",
        "env_2.attack", "env_2.hold", "env_2.decay", "env_2.sustain", "env_2.release",
        "env_3.attack", "env_3.hold", "env_3.decay", "env_3.sustain", "env_3.release",
        "env_4.attack", "env_4.hold", "env_4.decay", "env_4.sustain", "env_4.release",
        "lfo_1.rate", "lfo_1.rise", "lfo_1.smooth", "lfo_2.rate", "lfo_2.rise", "lfo_2.smooth",
        "lfo_3.rate", "lfo_3.rise", "lfo_3.smooth", "lfo_4.rate", "lfo_4.rise", "lfo_4.smooth",
        "lfo_5.rate", "lfo_5.rise", "lfo_5.smooth", "lfo_6.rate", "lfo_6.rise", "lfo_6.smooth",
        "lfo_7.rate", "lfo_7.rise", "lfo_7.smooth", "lfo_8.rate", "lfo_8.rise", "lfo_8.smooth",
        "voice.glide", "voice.tune", "voice.level", "filter.track",
    ],
    first: CORE,
    slots: SLOTS,
};

const TABS: &[Tab] = &[
    ("Oscillators", &["Osc A", "Unison A", "Osc B", "Unison B"]),
    ("Sub + Noise", &["Sub", "Noise"]),
    ("Filter", &["Filter", "Filter in"]),
    ("Voice", &["Voice"]),
    ("Macros", &["Macros", "Sources"]),
    ("Remap A", &[]),
    ("Remap B", &[]),
    ("Connections", &[]),
    ("Env 1", &["Env 1"]),
    ("Env 2", &["Env 2"]),
    ("Env 3", &["Env 3"]),
    ("Env 4", &["Env 4"]),
    ("LFO 1", &["LFO 1"]),
    ("LFO 2", &["LFO 2"]),
    ("LFO 3", &["LFO 3"]),
    ("LFO 4", &["LFO 4"]),
    ("LFO 5", &["LFO 5"]),
    ("LFO 6", &["LFO 6"]),
    ("LFO 7", &["LFO 7"]),
    ("LFO 8", &["LFO 8"]),
];

const fn drawn(tab: &'static str, i: usize) -> Shape {
    Shape { tab, first: DRAWN + i * SHAPE, live: if i < LFOS { Some(ENVS + i) } else { None } }
}

const SHAPES: &[Shape] = &[
    drawn("LFO 1", 0), drawn("LFO 2", 1), drawn("LFO 3", 2), drawn("LFO 4", 3), drawn("LFO 5", 4), drawn("LFO 6", 5),
    drawn("LFO 7", 6), drawn("LFO 8", 7), drawn("Remap A", 8), drawn("Remap B", 9),
];

include!("wavetable_presets.rs");

pub static INFO: Info = Info {
    name: "Wavetable Morph Synth",
    params: PARAMS,
    presets: PRESETS,
    pads: &[],
    tabs: TABS,
    mods: Some(&MODS),
    shapes: SHAPES,
    home: 48,
    graphs: crate::graphs::wavetable::GRAPHS,
    make: |sr| Box::new(Wavetable::new(sr)),
};

/// Converts the parameters of songs from before the connections existed. The two oscillators shared their
/// unison, and the envelopes and the LFO had fixed targets.
pub fn upgrade(m: &mut BTreeMap<String, f32>) {
    if !m.contains_key("unison.voices") {
        return;
    }
    let old = std::mem::take(m);
    let get = |id: &str, def: f32| old.get(id).copied().unwrap_or(def);
    let mut set = |id: &str, v: f32| {
        m.insert(id.to_string(), v);
    };
    for o in ["osc_a", "osc_b"] {
        for id in ["table", "position", "semi", "fine", "level", "warp_amt"] {
            if let Some(v) = old.get(&format!("{o}.{id}")) {
                set(&format!("{o}.{id}"), *v);
            }
        }
        let warp = [0.0, 4.0, 5.0, 7.0, 1.0][(get(&format!("{o}.warp"), 0.0) as usize).min(4)];
        set(&format!("{o}.warp"), warp);
        let u = o.replace("osc", "unison");
        set(&format!("{u}.voices"), get("unison.voices", 1.0));
        set(&format!("{u}.detune"), get("unison.detune", 12.0));
        set(&format!("{u}.width"), get("unison.spread", 0.6));
    }
    set("filter.type", [7.0, 5.0, 12.0, 9.0, 16.0][(get("filter.type", 0.0) as usize).min(4)]);
    for (id, def) in [("filter.cutoff", 6000.0), ("filter.reso", 0.1), ("filter.track", 0.3), ("voice.mode", 0.0), ("voice.velocity", 0.5), ("voice.level", 0.7)] {
        set(id, get(id, def));
    }
    let release = get("amp_env.release", 0.2);
    for (i, (group, attack, decay, sustain)) in
        [("amp_env", 0.004, 0.4, 0.8), ("filter_env", 0.002, 0.4, 0.3), ("pos_env", 0.005, 0.5, 0.0), ("pitch_env", 0.001, 0.15, 0.0)].into_iter().enumerate()
    {
        let new = format!("env_{}", i + 1);
        set(&format!("{new}.attack"), get(&format!("{group}.attack"), attack));
        set(&format!("{new}.decay"), get(&format!("{group}.decay"), decay));
        set(&format!("{new}.sustain"), get(&format!("{group}.sustain"), sustain));
        set(&format!("{new}.release"), release);
    }
    // The LFO was a sine that began with the note.
    set("lfo_1.rate", get("pos_lfo.rate", 1.5));
    let sine = Points::of(modulation::SHAPES[1].1);
    set("lfo_1_shape.points", sine.n as f32);
    for (i, p) in sine.list().iter().enumerate() {
        for (c, v) in ["x", "y", "c"].iter().zip(p) {
            set(&format!("lfo_1_shape.{c}{}", i + 1), *v);
        }
    }
    set("voice.quality", 0.0);
    let target = |id: &str| MODS.targets.iter().position(|t| *t == id).unwrap_or(0) as f32;
    // The envelope of the filter had a range of six octaves, and the cutoff has one of 9.23.
    let (filter, vel) = (get("filter.env", 0.2) * 6.0 / 600f32.log2(), get("voice.velocity", 0.5));
    let (pos, depth) = (get("pos_env.amount", 0.0), get("pos_lfo.depth", 0.0));
    let links = [
        (S_ENV + 1, "filter.cutoff", filter * (1.0 - vel), 0.0, 0),
        (S_ENV + 1, "filter.cutoff", filter * vel, 0.0, S_VEL),
        (S_ENV + 2, "osc_a.position", pos, 0.0, 0),
        (S_ENV + 2, "osc_b.position", pos, 0.0, 0),
        (S_LFO, "osc_a.position", depth, 1.0, 0),
        (S_LFO, "osc_b.position", depth, 1.0, 0),
        (S_ENV + 3, "voice.tune", get("pitch_env.amount", 0.0) / 96.0, 0.0, 0),
    ];
    for (i, (source, to, amount, both, scale)) in links.into_iter().filter(|l| l.2 != 0.0).enumerate() {
        let id = |what: &str| format!("mod_{}.{what}", i + 1);
        set(&id("source"), source as f32);
        set(&id("target"), target(to));
        set(&id("amount"), amount);
        set(&id("both"), both);
        set(&id("scale"), scale as f32);
    }
}

// ---------------------------------------------------------------------------------------------
// Oscillator
// ---------------------------------------------------------------------------------------------

/// Mip levels to read: a finer one, a safe one and the weight of the finer one.
type Mips = (usize, usize, f32);

/// Chooses the mip levels for the largest phase increment `dt` that is read.
///
/// Level `m` is free of aliasing when `dt` is at most `0.5 / (H0 >> m)`. In the last 15 percent
/// of the octave below that limit the finer level is faded out, so no step is heard.
fn pick_mips(dt: f32) -> Mips {
    let l = (2.0 * H0 as f32 * dt).max(1e-9).log2();
    if l <= 0.0 {
        return (0, 0, 0.0);
    }
    let lo = l.floor();
    let safe = (lo as usize + 1).min(MIPS - 1);
    let fine = (lo as usize).min(MIPS - 1);
    let u = l - lo;
    if u < 0.15 && fine != safe { (fine, safe, 1.0 - u / 0.15) } else { (safe, safe, 0.0) }
}

/// The most frames that are computed at once: a control block at twice the rate.
const BLOCK: usize = CTRL * 2;

/// The part of `t` after the point. Unlike `floor`, the conversion is a single instruction on all processors.
#[inline]
fn part(t: f32) -> f32 {
    let f = t - (t as i32) as f32;
    if f < 0.0 { f + 1.0 } else { f }
}

/// `sin1` for any phase, with [`part`].
#[inline]
fn sine(phase: f32) -> f32 {
    let x = part(phase) - 0.5;
    let y = x * (8.0 - 16.0 * x.abs());
    -y * (0.775 + 0.225 * y.abs())
}

/// The half cosine from 0 to 1 for `u` from 0 to 1, as a polynomial.
#[inline]
fn rise(u: f32) -> f32 {
    let z = (u.clamp(0.0, 1.0) - 0.5) * PI;
    let q = z * z;
    0.5 + 0.5 * z * (1.0 - q * (1.0 / 6.0 - q * (1.0 / 120.0 - q / 5040.0)))
}

/// A phase from 0 to 1 as a number of 32 bits, which wraps by itself.
#[inline]
fn whole(x: f32) -> u32 {
    ((x * 2_147_483_648.0) as i32 as u32) << 1
}

/// Applies a warp to the phases of a block. `factor` receives the change of the level.
fn warp_block<const KIND: usize>(at: &mut [u32], factor: &mut [f32], amt: f32, tw: f32, map: &Remap) {
    for (a, f) in at.iter_mut().zip(factor) {
        let (x, y) = warp(KIND, amt, (*a >> 8) as i32 as f32 * (1.0 / 16_777_216.0), tw, map);
        (*a, *f) = (whole(x), y);
    }
}

type WarpBlock = fn(&mut [u32], &mut [f32], f32, f32, &Remap);

/// One function for each warp that is not computed from another wave, so that the choice is made once for a block.
const WARP_BLOCK: [WarpBlock; FM_OSC] = [
    warp_block::<0>, warp_block::<1>, warp_block::<2>, warp_block::<3>, warp_block::<4>, warp_block::<5>, warp_block::<6>,
    warp_block::<7>, warp_block::<8>, warp_block::<9>, warp_block::<10>, warp_block::<11>, warp_block::<12>,
    warp_block::<13>, warp_block::<14>, warp_block::<15>, warp_block::<16>, warp_block::<17>, warp_block::<18>,
];

/// Four partial sums for each value of a block. They are only added up at the end, for all voices of the unison at once.
type Parts = [[f32; 4]; BLOCK];

/// Two neighbouring frames of a table, and how they are mixed: `mix` is changed by `step` for each value.
struct Pair<'a> {
    a: &'a [f32],
    b: &'a [f32],
    size: usize,
    mix: f32,
    step: f32,
}

/// Reads a pair of frames at the phases `at`, where 2^32 is a whole cycle, and adds the result to both sides.
/// The cubic interpolation is written as four weights, so that one instruction is used for four values.
#[inline]
fn read_block(l: &mut [[f32; 4]], r: &mut [[f32; 4]], at: &[u32], factor: &[f32], pair: &Pair, gain: [f32; 2]) {
    let bits = pair.size.trailing_zeros();
    let (fa, fb) = (&pair.a[..pair.size + 3], &pair.b[..pair.size + 3]);
    let mut mix = pair.mix;
    for (((l, r), at), factor) in l.iter_mut().zip(r).zip(at).zip(factor) {
        let i = (at >> (32 - bits)) as usize;
        let f = ((at << bits) >> 8) as i32 as f32 * (1.0 / 16_777_216.0);
        let (a, b): (&[f32; 4], &[f32; 4]) = (fa[i..i + 4].try_into().unwrap(), fb[i..i + 4].try_into().unwrap());
        const C1: [f32; 4] = [-0.5, 0.0, 0.5, 0.0];
        const C2: [f32; 4] = [1.0, -2.5, 2.0, -0.5];
        const C3: [f32; 4] = [-0.5, 1.5, -1.5, 0.5];
        const C0: [f32; 4] = [0.0, 1.0, 0.0, 0.0];
        let y: [f32; 4] = std::array::from_fn(|k| (a[k] + (b[k] - a[k]) * mix) * (((C3[k] * f + C2[k]) * f + C1[k]) * f + C0[k]));
        let (gl, gr) = (gain[0] * factor, gain[1] * factor);
        *l = std::array::from_fn(|k| l[k] + y[k] * gl);
        *r = std::array::from_fn(|k| r[k] + y[k] * gr);
        mix += pair.step;
    }
}

/// The delay of [`Double`] in values of the lower rate.
const LATE: usize = 8;
/// A sinc at the places between two values, with a Kaiser window. It is flat up to 0.4 of the sample rate.
const BETWEEN: [f32; 2 * LATE] = [
    -0.0029836, 0.0082015, -0.0175294, 0.0329990, -0.0582338, 0.1020005, -0.1962974, 0.6318433,
    0.6318433, -0.1962974, 0.1020005, -0.0582338, 0.0329990, -0.0175294, 0.0082015, -0.0029836,
];

/// Doubles the sample rate of a block.
#[derive(Clone, Copy, Default)]
struct Double([f32; 2 * LATE]);

impl Double {
    /// Adds twice as many values as `x` has to `out`.
    #[inline]
    fn add(&mut self, x: &[f32], out: &mut [f32]) {
        let mut line = [0.0f32; 2 * LATE + CTRL];
        line[..2 * LATE].copy_from_slice(&self.0);
        line[2 * LATE..2 * LATE + x.len()].copy_from_slice(x);
        for (i, out) in out.chunks_exact_mut(2).enumerate().take(x.len()) {
            let part: &[f32; 2 * LATE] = line[i + 1..i + 1 + 2 * LATE].try_into().unwrap();
            out[0] += part[LATE - 1];
            let mut sums = [0.0f32; 4];
            for (p, h) in part.chunks_exact(4).zip(BETWEEN.chunks_exact(4)) {
                (0..4).for_each(|k| sums[k] += p[k] * h[k]);
            }
            out[1] += (sums[0] + sums[1]) + (sums[2] + sums[3]);
        }
        self.0.copy_from_slice(&line[x.len()..x.len() + 2 * LATE]);
    }
}

/// The number of repeats of a sync warp for its amount.
pub fn sync_ratio(amt: f32) -> f32 {
    1.0 + 7.0 * amt
}

/// The drawn curve of a remap as a table with two guard entries.
pub type Remap = [f32; REMAP + 2];

pub fn remap_table(points: &Points) -> Remap {
    std::array::from_fn(|i| points.at((i as f32 / REMAP as f32).min(1.0)))
}

/// Warp of the cycle phase `ph`: the phase to read and a factor.
///
/// `amt` is the amount, or the repeat ratio for sync; `tw` is the length of the fades at jumps, in cycles. The
/// warps with a second oscillator are not handled here.
#[inline(always)]
pub fn warp(kind: usize, amt: f32, ph: f32, tw: f32, map: &Remap) -> (f32, f32) {
    let fade = |u: f32| if u >= 1.0 { 1.0 } else { rise(u) };
    let bent = |s: f32| ((ph - s * amt.abs() * sine(ph) * (1.0 / TAU)).clamp(0.0, 0.999_999), 1.0);
    // The middle of the cycle is moved to `at`.
    let pivot = |ph: f32, at: f32| if ph < at { 0.5 * ph / at } else { 0.5 + 0.5 * (ph - at) / (1.0 - at) };
    let both = amt * 2.0 - 1.0;
    let mapped = |ph: f32| {
        let at = ph * REMAP as f32;
        let i = (at as i32 as usize).min(REMAP - 1);
        let y = map[i] + (map[i + 1] - map[i]) * (at - i as f32);
        (ph + (y - ph) * amt).clamp(0.0, 0.999_999)
    };
    match kind {
        1 => (part(ph * amt), fade(ph / tw) * fade((1.0 - ph) / tw)),
        // The second half of the cycle is faded out, or the whole cycle is below a window.
        2 => (part(ph * amt), fade(ph / tw) * fade((1.0 - ph) * 2.0)),
        3 => (part(ph * amt), 0.5 - 0.5 * sine(ph + 0.25)),
        4 => bent(0.9),
        5 => bent(-0.9),
        6 => ((ph - 0.9 * both * sine(ph) * (1.0 / TAU)).clamp(0.0, 0.999_999), 1.0),
        7 => ((ph - 0.9 * amt * sine(2.0 * ph) * (0.5 / TAU)).clamp(0.0, 0.999_999), 1.0),
        8 => ((ph / (1.0 - 0.95 * amt)).min(0.999_999), 1.0),
        9 => (pivot(ph, 0.5 - 0.46 * amt), 1.0),
        10 => (pivot(ph, 0.5 + 0.46 * amt), 1.0),
        11 => (pivot(ph, 0.5 - 0.46 * both), 1.0),
        12 => {
            // The sign is changed at the start of the cycle and at a place in it, each over the length of a fade.
            let at = 1.0 - 0.95 * amt;
            // The upper half of the course.
            let turn = |d: f32| 2.0 * rise(0.5 + d / tw) - 1.0;
            let sign = if ph < at { turn(ph) * turn(at - ph) } else { -turn(ph - at) * turn(1.0 - ph) };
            (ph, 1.0 + (sign - 1.0) * (20.0 * amt).min(1.0))
        }
        13 => {
            let at = pivot(ph, 0.5 - 0.46 * both);
            ((if at < 0.5 { 2.0 * at } else { 2.0 - 2.0 * at }).clamp(0.0, 0.999_999), 1.0)
        }
        14 => (mapped(ph), 1.0),
        // Forwards and back.
        15 => (if ph < 0.5 { mapped(2.0 * ph) * 0.5 } else { 1.0 - mapped(2.0 - 2.0 * ph) * 0.5 }.min(0.999_999), 1.0),
        // Twice, and four times.
        16 => ((mapped(part(2.0 * ph)) + (2.0 * ph) as i32 as f32) * 0.5, 1.0),
        17 => ((mapped(part(4.0 * ph)) + (4.0 * ph) as i32 as f32) * 0.25, 1.0),
        18 => {
            let steps = 2.0 + 126.0 * (1.0 - amt).powi(3);
            ((ph * steps) as i32 as f32 / steps, 1.0)
        }
        _ => (ph, 1.0),
    }
}

/// The largest stretch of the phase increment that a warp causes.
///
/// `steep` is the steepest part of a remap, and `by` the frequency of the modulating wave as a multiple of the own one.
fn stretch(kind: usize, amt: f32, steep: f32, by: f32) -> f32 {
    match kind {
        // The fades at the cycle edges add about two harmonics of the cycle on each side.
        1..=3 => amt + 2.0,
        4..=7 => 1.0 + 3.0 * amt,
        // The bends in the phase add weak harmonics above, for which there is some room.
        8 => 1.6 / (1.0 - 0.95 * amt),
        9 | 10 => 1.6 / (1.0 - 0.92 * amt),
        11 => 1.6 / (1.0 - 0.92 * (amt * 2.0 - 1.0).abs()),
        // The sign change adds about as many harmonics as a sync.
        12 => 3.0,
        13 => 3.2 / (1.0 - 0.92 * (amt * 2.0 - 1.0).abs()),
        14..=17 => 1.0 + (1.6 * steep - 1.0).max(0.0) * amt,
        // The steepest part of a sine with a height of two cycles.
        FM_OSC | FM_NOISE | FM_SUB => 1.0 + 3.0 * TAU * amt * amt * by,
        20 | RM_OSC => 1.0 + amt,
        _ => 1.0,
    }
}

/// What is derived from the parameters of an oscillator for a control block.
#[derive(Clone, Copy)]
struct Tone {
    on: bool,
    /// Whether the other oscillator needs this one.
    needed: bool,
    table: usize,
    warp: usize,
    amt: f32,
    n: usize,
    /// Increment, gains and the offsets of position and warp for each voice of the unison.
    dt: [f32; UNI],
    ratio: [f32; UNI],
    gain: [[f32; 2]; UNI],
    spread: [f32; UNI],
    /// The settings for which ratios, gains and offsets were computed.
    key: [f32; 8],
    dt0: f32,
    mips: Mips,
}

impl Default for Tone {
    fn default() -> Self {
        Self {
            on: false, needed: false, table: 0, warp: 0, amt: 0.0, n: 1, dt: [0.0; UNI], ratio: [1.0; UNI], key: [f32::NAN; 8], gain: [[0.0; 2]; UNI],
            spread: [0.0; UNI], dt0: 0.0, mips: (0, 0, 0.0),
        }
    }
}

/// A value that is interpolated over a control block.
#[derive(Clone, Copy, Default)]
struct Ramp {
    now: f32,
    step: f32,
}

impl Ramp {
    fn aim(&mut self, to: f32, n: usize, jump: bool) {
        if jump {
            *self = Self { now: to, step: 0.0 };
        } else {
            self.step = (to - self.now) / n as f32;
        }
    }
    #[inline]
    fn next(&mut self) -> f32 {
        self.now += self.step;
        self.now
    }
    fn skip(&mut self, n: usize) {
        self.now += self.step * n as f32;
    }
}

// ---------------------------------------------------------------------------------------------
// Voices
// ---------------------------------------------------------------------------------------------

/// What is set for the voice that is started next.
#[derive(Clone, Copy, Default)]
struct Next {
    /// The pitch from which a glide starts, if there is one.
    from: Option<f32>,
    random: [f32; 2],
    alternate: [f32; 2],
    seed: u32,
}

struct V {
    pitch: f32,
    vel: f32,
    next: Next,
    /// The start and the course of the glide, and the present pitch.
    from: f32,
    slide: f32,
    gliding: f32,
    env: [Ahdsr; ENVS],
    lfo_phase: [f32; LFOS],
    lfo_out: [f32; LFOS],
    /// The rise times with their connections.
    rise: [f32; LFOS],
    /// Seconds since the start of the note.
    age: f32,
    /// Frames since the last control update.
    tick: usize,
    fresh: bool,
    phases: [[u32; UNI]; 2],
    /// The latest output of the first voice of each oscillator.
    last: [f32; 2],
    sub_phase: f32,
    noise_at: f32,
    noise_out: f32,
    tone: [Tone; 2],
    pos: [Ramp; 2],
    gain: [Ramp; 2],
    sub: [Ramp; 2],
    noise: [Ramp; 2],
    amp: [Ramp; 2],
    sub_dt: f32,
    noise_dt: f32,
    noise_level: f32,
    filter: [Filter; 2],
    /// For both sides of the oscillators that are computed at half the rate.
    double: [[Double; 2]; 2],
    k: Coefs,
    /// The settings for which the coefficients were computed.
    k_key: [f32; 5],
    drive: f32,
    mix: f32,
    /// The gains of the pan behind the filter.
    sides: [f32; 2],
    hz: f32,
    /// The position of the target of each connection in its range, for the picture.
    shown: [f32; SLOTS],
    rng: Rng,
}

impl V {
    fn new(i: usize) -> Self {
        Self {
            pitch: 60.0,
            vel: 0.0,
            next: Next::default(),
            from: 60.0,
            slide: 1.0,
            gliding: 60.0,
            env: Default::default(),
            lfo_phase: [0.0; LFOS],
            lfo_out: [0.0; LFOS],
            rise: [0.0; LFOS],
            age: 0.0,
            tick: 0,
            fresh: true,
            phases: [[0; UNI]; 2],
            last: [0.0; 2],
            sub_phase: 0.0,
            noise_at: 0.0,
            noise_out: 0.0,
            tone: Default::default(),
            pos: Default::default(),
            gain: Default::default(),
            sub: Default::default(),
            noise: Default::default(),
            amp: Default::default(),
            sub_dt: 0.0,
            noise_dt: 0.0,
            noise_level: 0.0,
            filter: Default::default(),
            double: Default::default(),
            k: Coefs::default(),
            k_key: [f32::NAN; 5],
            drive: 0.0,
            mix: 1.0,
            sides: [1.0; 2],
            hz: 0.0,
            shown: [f32::NAN; SLOTS],
            rng: Rng::new(31 + i as u32),
        }
    }
}

impl Voice for V {
    fn start(&mut self, pitch: u8, vel: f32, legato: bool) {
        self.pitch = pitch as f32;
        if self.idle() {
            self.fresh = true;
            self.last = [0.0; 2];
            self.filter.iter_mut().for_each(Filter::clear);
        }
        // The control block begins with the note.
        self.tick = 0;
        (self.from, self.slide) = self.next.from.map_or((self.pitch, 1.0), |f| (f, 0.0));
        if !legato {
            self.vel = vel;
            self.age = 0.0;
            self.rng = Rng::new(self.next.seed);
            self.env.iter_mut().for_each(Ahdsr::trigger);
        }
    }
    fn release(&mut self) {
        self.env.iter_mut().for_each(Ahdsr::release);
    }
    fn idle(&self) -> bool {
        self.env[0].idle() && self.amp[0].now.abs().max(self.amp[1].now.abs()) < 1e-6
    }
}

/// A connection, as read from the parameters.
#[derive(Clone, Copy, Default)]
struct Route {
    slot: usize,
    source: usize,
    target: usize,
    scale: usize,
    both_ways: bool,
    curve: f32,
}

struct Wavetable {
    sr: f32,
    bank: &'static Bank,
    noises: &'static [Vec<f32>],
    par: Smooth,
    poly: Poly<V>,
    /// Frames since the last step of the smoothed parameters; kept across `render` calls.
    tick: usize,
    bpm: f32,
    routes: [Route; SLOTS],
    routed: usize,
    /// The LFOs that are used by a connection.
    used: [bool; LFOS],
    shapes: [Points; LFOS],
    maps: [Remap; 2],
    map_points: [Points; 2],
    /// The steepest part of each remap.
    steep: [f32; 2],
    free: [f32; LFOS],
    chaos: [(Chaos, f32); 2],
    rng: Rng,
    notes: u32,
    held: [bool; 128],
    /// The pitch of the latest note, for the glide.
    last: Option<f32>,
    halve: Halve,
    twice: bool,
    /// Frames until the half-band filter is silent after the last voice.
    tail: usize,
}

/// What is common to all voices during a block.
struct Common<'a> {
    sr: f32,
    /// Oversampling.
    os: usize,
    bank: &'static Bank,
    noises: &'static [Vec<f32>],
    base: &'a [f32],
    bpm: f32,
    routes: &'a [Route],
    used: &'a [bool; LFOS],
    shapes: &'a [Points; LFOS],
    maps: &'a [Remap; 2],
    steep: [f32; 2],
    free: &'a [f32; LFOS],
    chaos: [f32; 2],
}

impl Wavetable {
    fn new(sr: f32) -> Self {
        let line = Points::of(&[[0.0, 0.0, 0.0], [1.0, 1.0, 0.0]]);
        Self {
            sr,
            bank: bank(),
            noises: noises(),
            par: Smooth::new(&PARAMS[..DRAWN]),
            poly: Poly::new(VOICES, V::new),
            tick: 0,
            bpm: 120.0,
            routes: [Route::default(); SLOTS],
            routed: 0,
            used: [false; LFOS],
            shapes: [Points::default(); LFOS],
            maps: [remap_table(&line); 2],
            map_points: [line; 2],
            steep: [1.0; 2],
            free: [0.0; LFOS],
            chaos: [(Chaos::new(1.0), 0.5), (Chaos::new(-4.0), 0.5)],
            rng: Rng::new(77),
            notes: 0,
            held: [false; 128],
            last: None,
            halve: Halve::new(),
            twice: false,
            tail: 0,
        }
    }

    /// Steps the parts that are shared by all voices.
    fn control(&mut self) {
        self.par.step();
        let dt = CTRL as f32 / self.sr;
        let v = &self.par.now;
        for (i, ph) in self.free.iter_mut().enumerate() {
            *ph = wrap(*ph + lfo_hz(&v[LFO + i * LFO_N..], self.bpm, 1.0) * dt);
        }
        for (i, (c, out)) in self.chaos.iter_mut().enumerate() {
            *out = c.step(v[CURVES + 2 + i] * dt);
        }
    }
}

/// The rate of an LFO in Hz. `more` is the factor by which its rate is modulated.
fn lfo_hz(v: &[f32], bpm: f32, more: f32) -> f32 {
    let sync = v[1] as usize;
    if sync == 0 { v[2] } else { bpm / 60.0 / BEATS[sync.min(BEATS.len() - 1)] * more }
}

impl Common<'_> {
    /// The values of all sources from 0 to 1, each with a weight for the delay and rise of an LFO.
    fn sources(&self, vo: &V) -> [(f32, f32); SOURCES] {
        let v = self.base;
        let mut out = [(0.0, 1.0); SOURCES];
        for i in 0..ENVS {
            out[S_ENV + i].0 = vo.env[i].level;
        }
        for i in 0..LFOS {
            let q = &v[LFO + i * LFO_N..];
            let late = vo.age - q[4];
            let rise = if late < 0.0 { 0.0 } else if vo.rise[i] > 1e-4 { (late / vo.rise[i]).min(1.0) } else { 1.0 };
            out[S_LFO + i] = (vo.lfo_out[i], rise);
        }
        for i in 0..4 {
            out[S_MACRO + i].0 = v[MACRO + i];
        }
        out[S_VEL].0 = bend(vo.vel, v[CURVES]);
        // The whole range is that of the keys.
        out[S_KEY].0 = bend((vo.gliding / 127.0).clamp(0.0, 1.0), v[CURVES + 1]);
        for i in 0..2 {
            out[S_RANDOM + i].0 = vo.next.random[i];
            out[S_ALT + i].0 = vo.next.alternate[i];
            out[S_CHAOS + i].0 = self.chaos[i];
        }
        out[S_NOISE].0 = (0.5 + vo.noise_out * 0.8).clamp(0.0, 1.0);
        out
    }

    /// The ordinary parameters with all connections. The amounts are parts of the range of a parameter, as on
    /// its slider.
    fn modulate(&self, vo: &mut V) -> [f32; CORE] {
        let mut v = [0.0; CORE];
        v.copy_from_slice(&self.base[..CORE]);
        if self.routes.is_empty() {
            return v;
        }
        let from = self.sources(vo);
        for (i, r) in self.routes.iter().enumerate() {
            // The parts for the same target are added up at its first connection.
            if self.routes[..i].iter().any(|o| o.target == r.target) {
                continue;
            }
            let mut sum = 0.0;
            for r in self.routes[i..].iter().filter(|o| o.target == r.target) {
                let (x, weight) = from[r.source];
                let x = bend(x, r.curve);
                let x = if r.both_ways { 2.0 * x - 1.0 } else { x };
                let scale = if r.scale == 0 { 1.0 } else { from[r.scale].0 * from[r.scale].1 };
                sum += self.base[CORE + r.slot * SLOT + modulation::AMOUNT] * x * weight * scale;
            }
            let d = &TABLE[r.target];
            let place = (d.norm(v[r.target]) + sum).clamp(0.0, 1.0);
            v[r.target] = d.denorm(place);
            for r in self.routes[i..].iter().filter(|o| o.target == r.target) {
                vo.shown[r.slot] = place;
            }
        }
        v
    }

    /// The first part of a control block: `dt` seconds have passed since the last one.
    fn control(&self, vo: &mut V, dt: f32) {
        let fresh = std::mem::take(&mut vo.fresh);
        // The times and rates of the sources are those of the previous block.
        let v = self.modulate(vo);
        for (i, e) in vo.env.iter_mut().enumerate() {
            e.step(dt, &EnvSet::read(&v[ENV + i * 8..]));
        }
        let start = vo.age == 0.0;
        for i in 0..LFOS {
            let at = LFO + i * LFO_N;
            let q = &v[at..at + LFO_N];
            let moved = lfo_hz(q, self.bpm, q[2] / self.base[at + 2]) * dt;
            vo.rise[i] = q[5];
            let ph = &mut vo.lfo_phase[i];
            match q[0] as usize {
                0 if start => *ph = wrap(q[3] / 360.0),
                1 if start => *ph = (q[3] / 360.0).min(0.999_99),
                _ if vo.age < q[4] && (q[0] as usize) < 2 => {}
                0 => *ph = wrap(*ph + moved),
                1 => *ph = (*ph + moved).min(1.0),
                _ => *ph = wrap(self.free[i] + q[3] / 360.0),
            }
            if self.used[i] {
                let to = self.shapes[i].at(*ph);
                let out = &mut vo.lfo_out[i];
                *out = if q[6] < 1e-4 || start { to } else { *out + (to - *out) * (1.0 - (-dt / (q[6] * 0.3)).exp()) };
            }
        }
        // The sources have their values for this block, so that a note starts with the right sound.
        let v = self.modulate(vo);
        self.derive(vo, &v, fresh, dt);
        vo.age += CTRL as f32 / self.sr;
    }

    /// Everything that is needed for the sound of a control block.
    fn derive(&self, vo: &mut V, v: &[f32; CORE], fresh: bool, dt: f32) {
        let sr = self.sr * self.os as f32;
        let n = CTRL * self.os;
        let voice = &v[VOI..];
        if vo.slide < 1.0 {
            let far = if voice[4] == 1.0 { (vo.pitch - vo.from).abs() / 12.0 } else { 1.0 };
            let time = voice[2] * far;
            vo.slide = if time < 1e-3 { 1.0 } else { (vo.slide + dt / time).min(1.0) };
        }
        vo.gliding = vo.from + (vo.pitch - vo.from) * bend(vo.slide, voice[5]);
        let pitch = vo.gliding + voice[7];
        let hz = pitch_hz(pitch);

        let own: [f32; 2] = std::array::from_fn(|o| {
            let q = &v[o * OSC..];
            hz / sr * ((q[4] * 12.0 + q[5] + q[6] / 100.0 + q[7]) / 12.0).exp2()
        });
        vo.sub_dt = (hz / sr * v[SUB + 1].exp2()).min(0.45);
        for o in 0..2 {
            let q = &v[o * OSC..(o + 1) * OSC];
            let other = &v[(1 - o) * OSC..];
            let t = &mut vo.tone[o];
            t.table = (q[0] as usize).min(TABLES - 1);
            t.warp = q[2] as usize;
            t.needed = matches!(other[2] as usize, FM_OSC..=RM_OSC) && (other[11] > 0.0 || vo.gain[1 - o].now > 0.0);
            t.on = q[11] > 0.0 || vo.gain[o].now > 0.0;
            t.n = (q[12] as usize).clamp(1, UNI);
            t.dt0 = own[o];
            // The unison is only computed again after a change.
            let key = [q[8], q[12], q[13], q[14], q[15], q[16], q[17], q[18]];
            if key != t.key {
                t.key = key;
                let (count, detune, blend, width) = (t.n as f32, q[13], q[14], q[15]);
                let stack = STACKS[(q[17] as usize).min(STACKS.len() - 1)];
                // At the middle, all voices are equally loud. Below, the inner ones prevail, and above the outer ones.
                let (inner, outer) = ((2.0 - 2.0 * blend).min(1.0), (2.0 * blend).min(1.0));
                let mut power = 0.0;
                for i in 0..t.n {
                    let x = if t.n == 1 { 0.0 } else { i as f32 / (count - 1.0) * 2.0 - 1.0 };
                    let place = match q[16] as usize {
                        0 => x,
                        // The spacing of the well-known stack of seven saws: narrow inside, wide outside.
                        1 => x * (0.35 + 0.65 * x.abs()),
                        2 => x.signum() * x.abs().sqrt() * (x != 0.0) as u8 as f32,
                        3 => x * x * x,
                        // The same for every note.
                        _ => x * (0.3 + 0.7 * super::wavetable_bank::hash(i + 1, 40 + o as u32)),
                    };
                    let middle = t.n <= 2 || x.abs() * (count - 1.0) < 1.5;
                    let w = if t.n == 1 { 1.0 } else if middle { inner } else { outer };
                    let semis = place * detune / 100.0 + stack[i % stack.len()];
                    t.ratio[i] = (semis / 12.0).exp2();
                    let a = ((x * width * (1.0 - q[8].abs()) + q[8]).clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
                    t.gain[i] = [a.cos() * w, a.sin() * w];
                    t.spread[i] = x * q[18] * 0.5;
                    power += w * w;
                }
                let norm = 1.0 / power.max(1e-3).sqrt();
                t.gain[..t.n].iter_mut().for_each(|g| *g = g.map(|g| g * norm));
            }
            let mut fastest = 0.0f32;
            for i in 0..t.n {
                t.dt[i] = (t.dt0 * t.ratio[i]).min(0.45);
                fastest = fastest.max(t.dt[i]);
            }
            // The repeated table is kept below an eighth of the sample rate.
            t.amt = if (1..=3).contains(&t.warp) { sync_ratio(q[3]).min((0.12 / fastest).max(1.0)) } else { q[3] };
            let most = if (1..=3).contains(&t.warp) { t.amt } else { (t.amt + q[18].abs() * 0.25).min(1.0) };
            let by = match t.warp {
                FM_OSC => own[1 - o] / own[o],
                FM_SUB => vo.sub_dt / own[o],
                _ => 1.0,
            };
            // The table itself has no harmonics above the hearing range, and the warped wave none above the limit.
            t.mips = pick_mips(fastest * stretch(t.warp, most, self.steep[o], by).max(self.os as f32));
            vo.pos[o].aim(q[1], n, fresh);
            vo.gain[o].aim(q[11], n, fresh);
            if fresh {
                for ph in &mut vo.phases[o] {
                    *ph = (wrap(q[9] / 360.0 + q[10] * vo.rng.uni()) * 4_294_967_296.0) as u32;
                }
            }
        }

        let sides = |pan: f32| {
            let a = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
            [a.cos(), a.sin()]
        };
        let (sub, noise) = (&v[SUB..], &v[NOI..]);
        let s = if sub[3] > 0.0 { sides(sub[2]) } else { [0.0; 2] };
        (0..2).for_each(|c| vo.sub[c].aim(sub[3] * s[c], n, fresh));
        let s = if noise[7] > 0.0 { sides(noise[6]) } else { [0.0; 2] };
        (0..2).for_each(|c| vo.noise[c].aim(noise[7] * s[c], n, fresh));
        let track = if noise[4] == 1.0 { pitch - 60.0 } else { 0.0 };
        vo.noise_dt = 48000.0 / sr * ((noise[3] + track) / 12.0).exp2();
        vo.noise_level = noise[7];
        if fresh {
            vo.double = Default::default();
            vo.sub_phase = 0.0;
            vo.noise_at = wrap(noise[1] + noise[2] * vo.rng.uni()) * NOISE as f32;
        }

        let f = &v[FIL..];
        vo.hz = (f[1] * (f[7] * (vo.gliding - 60.0) / 12.0).exp2()).clamp(20.0, 19000.0);
        let key = [f[0], vo.hz, f[2], f[4], sr];
        if key != vo.k_key {
            vo.k_key = key;
            vo.k = Coefs::new(f[0] as usize, vo.hz, f[2], f[4], sr);
        }
        // In the middle, the pan does not change the sides.
        (vo.drive, vo.mix, vo.sides) = (f[3], f[6], [(1.0 - f[5]).min(1.0), (1.0 + f[5]).min(1.0)]);

        let sens = v[VOI + 6];
        let level = voice[9] * voice[9] * 1.44 * (1.0 - sens + sens * vo.vel * vo.vel) * vo.env[0].level;
        (0..2).for_each(|c| vo.amp[c].aim(level, n, false));
    }

    /// Adds the next frames of an oscillator to `out`. `by` is the wave that modulates it, and `first` receives the
    /// first voice of the unison alone. With `half`, this is done at half the rate of the voice, and with the phases
    /// that are correct after the delay of [`Double`].
    fn tone(&self, vo: &mut V, o: usize, half: bool, by: &[f32], first: &mut [f32], out: &mut [[f32; BLOCK]; 2]) {
        let n = first.len();
        let (stride, ahead) = if half { (2, 2 * LATE as u32 - 1) } else { (1, 0) };
        let t = &vo.tone[o];
        let (pos, gain) = (vo.pos[o], vo.gain[o]);
        vo.pos[o].skip(n * stride);
        vo.gain[o].skip(n * stride);
        if !t.on && !t.needed {
            first.fill(0.0);
            return;
        }
        let (fine, safe, wf) = t.mips;
        let (mut left, mut right): (Parts, Parts) = ([[0.0; 4]; BLOCK], [[0.0; 4]; BLOCK]);
        // The place among the frames, for value `i` of the block.
        let place = |u: usize, i: usize| (pos.now + pos.step * ((i + 1) * stride) as f32 + t.spread[u]).clamp(0.0, 1.0) * (FRAMES - 1) as f32;
        let frame = |at: f32| (at as i32 as usize).min(FRAMES - 2);
        for u in 0..if t.on { t.n } else { 1 } {
            let mut at = [0u32; BLOCK];
            let mut factor = [1.0f32; BLOCK];
            let (at, factor) = (&mut at[..n], &mut factor[..n]);
            let (start, dt) = (vo.phases[o][u], whole(t.dt[u]));
            at.iter_mut().enumerate().for_each(|(i, a)| *a = start.wrapping_add(dt.wrapping_mul((i as u32 + 1) * stride as u32 + ahead)));
            vo.phases[o][u] = start.wrapping_add(dt.wrapping_mul((n * stride) as u32));
            let amt = if (1..=3).contains(&t.warp) { t.amt } else { (t.amt + t.spread[u] * 0.5).clamp(0.0, 1.0) };
            match t.warp {
                0 => {}
                FM_OSC | FM_NOISE | FM_SUB => {
                    // The depth of phase modulation is up to two cycles.
                    let depth = t.amt * t.amt * 2.0;
                    at.iter_mut().zip(by).for_each(|(a, by)| *a = a.wrapping_add(whole(part(by * depth))));
                }
                AM_OSC => factor.iter_mut().zip(by).for_each(|(f, by)| *f = 1.0 - 0.5 * amt + 0.5 * amt * by),
                RM_OSC => factor.iter_mut().zip(by).for_each(|(f, by)| *f = 1.0 - amt + amt * by),
                kind => {
                    let tw = (12.0 * self.os as f32 * t.dt0).min(0.45);
                    WARP_BLOCK[kind](at, factor, amt, tw, &self.maps[o]);
                }
            }
            let read = |l: &mut Parts, r: &mut Parts, gain: [f32; 2]| {
                let mut i = 0;
                while i < n {
                    // As long as the position is between the same two frames, they are read together.
                    let from = place(u, i);
                    let k = frame(from);
                    let end = if frame(place(u, n - 1)) == k { n } else { (i + 1..n).find(|i| frame(place(u, *i)) != k).unwrap_or(n) };
                    let step = if end - i > 1 { (place(u, end - 1) - from) / (end - i - 1) as f32 } else { 0.0 };
                    for (mip, w) in [(safe, 1.0 - wf), (fine, wf)] {
                        if w > 0.0 {
                            let (a, b) = (self.bank.frame(t.table, k, mip), self.bank.frame(t.table, k + 1, mip));
                            let pair = Pair { a, b, size: size(mip), mix: from - k as f32, step };
                            read_block(&mut l[i..end], &mut r[i..end], &at[i..end], &factor[i..end], &pair, gain.map(|g| g * w));
                        }
                    }
                    i = end;
                }
            };
            if u == 0 && t.needed {
                let (mut one, mut none): (Parts, Parts) = ([[0.0; 4]; BLOCK], [[0.0; 4]; BLOCK]);
                read(&mut one, &mut none, [1.0, 0.0]);
                first.iter_mut().zip(&one).for_each(|(y, p)| *y = p.iter().sum());
            }
            if t.on {
                read(&mut left, &mut right, t.gain[u]);
            }
        }
        for (out, sum) in out.iter_mut().zip([&left, &right]) {
            for (i, (y, p)) in out.iter_mut().zip(&sum[..n]).enumerate() {
                *y += ((p[0] + p[1]) + (p[2] + p[3])) * (gain.now + gain.step * ((i + 1) * stride) as f32);
            }
        }
    }

    /// Adds the next frames of a voice, at most [`BLOCK`]. Each has `os` values.
    fn voice(&self, vo: &mut V, l: &mut [f32], r: &mut [f32]) {
        let n = l.len();
        let v = self.base;
        let inputs: [bool; 4] = std::array::from_fn(|i| v[INPUT + i] == 1.0);
        let warps = [vo.tone[0].warp, vo.tone[1].warp];
        let noisy = vo.noise_level > 0.0 || vo.noise[0].now + vo.noise[1].now > 0.0 || warps.contains(&FM_NOISE) || self.routes.iter().any(|r| r.source == S_NOISE);
        let deep = vo.sub[0].now + vo.sub[1].now > 0.0 || vo.sub[0].step + vo.sub[1].step > 0.0 || warps.contains(&FM_SUB);
        // What goes past the filter, and what goes through it.
        let mut ways = [[[0.0f32; BLOCK]; 2]; 2];
        let (mut low, mut noise) = ([0.0f32; BLOCK], [0.0f32; BLOCK]);

        if deep {
            let (wave, dt) = (v[SUB] as usize, vo.sub_dt);
            for y in &mut low[..n] {
                vo.sub_phase = part(vo.sub_phase + dt);
                let ph = vo.sub_phase;
                *y = match wave {
                    0 => sine(ph),
                    1 => tanh(2.2 * sine(ph)) * 1.02,
                    2 => osc(2, ph, dt, 0.5),
                    3 => osc(0, ph, dt, 0.5),
                    4 => osc(1, ph, dt, 0.5),
                    _ => osc(1, ph, dt, 0.25) * 0.75,
                };
            }
            for (out, g) in ways[inputs[2] as usize].iter_mut().zip(&mut vo.sub) {
                out.iter_mut().zip(&low[..n]).for_each(|(o, x)| *o += g.next() * x);
            }
        } else {
            vo.sub.iter_mut().for_each(|g| g.skip(n));
        }

        if noisy {
            let (sound, once) = (&self.noises[(v[NOI] as usize).min(self.noises.len() - 1)], v[NOI + 5] == 1.0);
            let out = &mut ways[inputs[3] as usize];
            for i in 0..n {
                let g = [vo.noise[0].next(), vo.noise[1].next()];
                if once && vo.noise_at >= (NOISE - 2) as f32 {
                    vo.noise_out = 0.0;
                    continue;
                }
                vo.noise_at += vo.noise_dt;
                if vo.noise_at >= NOISE as f32 {
                    vo.noise_at = if once { NOISE as f32 - 1.0 } else { vo.noise_at % NOISE as f32 };
                }
                // The right side is read at another place, unless the sound has an end.
                let read = |at: f32| {
                    let i = (at as usize).min(NOISE - 1);
                    sound[i] + (sound[i + 1] - sound[i]) * (at - i as f32)
                };
                let a = read(vo.noise_at);
                let b = if once { a } else { read((vo.noise_at + NOISE as f32 * 0.5) % NOISE as f32) };
                vo.noise_out = a;
                noise[i] = a;
                out[0][i] += a * g[0];
                out[1][i] += b * g[1];
            }
        } else {
            vo.noise.iter_mut().for_each(|g| g.skip(n));
        }

        // An oscillator is computed after the one by which it is modulated. If each is modulated by the other, both
        // are computed value by value.
        let by_other = |o: usize| (FM_OSC..=RM_OSC).contains(&warps[o]);
        let order = if by_other(1) && !by_other(0) { [0, 1] } else { [1, 0] };
        let step = if by_other(0) && by_other(1) { 1 } else { n };
        let mut waves = [[0.0f32; BLOCK]; 2];
        // Without a warp, nothing is lost at half the rate, unless the wave itself is needed for the other oscillator.
        let half: [bool; 2] = std::array::from_fn(|o| self.os == 2 && warps[o] == 0 && !vo.tone[o].needed);
        for o in (0..2).filter(|o| half[*o]) {
            let mut out = [[0.0f32; BLOCK]; 2];
            self.tone(vo, o, true, &[], &mut [0.0; BLOCK][..n / 2], &mut out);
            let to = &mut ways[inputs[o] as usize];
            (0..2).for_each(|c| vo.double[o][c].add(&out[c][..n / 2], &mut to[c][..n]));
        }
        let mut at = 0;
        while at < n {
            let to = at + step;
            for o in order.into_iter().filter(|o| !half[*o]) {
                let mut wave = [0.0f32; BLOCK];
                let first = &mut wave[..step];
                let last = [vo.last[1 - o]];
                let by = match warps[o] {
                    FM_NOISE => &noise[at..to],
                    FM_SUB => &low[at..to],
                    _ if step == 1 => &last,
                    _ => &waves[1 - o][at..to],
                };
                if step == n {
                    self.tone(vo, o, false, by, first, &mut ways[inputs[o] as usize]);
                } else {
                    let mut out = [[0.0f32; BLOCK]; 2];
                    self.tone(vo, o, false, by, first, &mut out);
                    (0..2).for_each(|c| ways[inputs[o] as usize][c][at] += out[c][0]);
                }
                vo.last[o] = first[step - 1];
                waves[o][at..to].copy_from_slice(first);
            }
            at = to;
        }

        let drive = 1.0 + 15.0 * vo.drive * vo.drive;
        let after = if vo.drive > 0.0 { drive.powf(-0.6) } else { 1.0 };
        let [past, mut into] = ways;
        if vo.mix > 0.0 {
            let mut wet = into;
            let [a, b] = &mut wet;
            let (a, b) = (&mut a[..n], &mut b[..n]);
            if vo.drive > 0.0 {
                [&mut *a, &mut *b].into_iter().flatten().for_each(|x| *x = 3.0 * tanh(*x * drive / 3.0) * after);
            }
            Filter::block(&mut vo.filter, a, b, &vo.k);
            for (into, wet) in into.iter_mut().zip(&wet) {
                into[..n].iter_mut().zip(wet).for_each(|(x, w)| *x += (w - *x) * vo.mix);
            }
        }
        for (c, y) in [l, r].into_iter().enumerate() {
            let into = &into[c][..n];
            let (amp, side) = (vo.amp[c], vo.sides[c]);
            vo.amp[c].skip(n);
            for (i, (y, (x, p))) in y.iter_mut().zip(into.iter().zip(&past[c])).enumerate() {
                *y += (x * side + p).clamp(-6.0, 6.0) * (amp.now + amp.step * (i + 1) as f32);
            }
        }
    }
}

impl Synth for Wavetable {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.par.set(v, jump);
        let mode = [Mode::Poly, Mode::Mono, Mode::Legato][(v[VOI] as usize).min(2)];
        if mode != self.poly.mode {
            self.poly.release_all();
            self.poly.mode = mode;
        }
        self.poly.limit = v[VOI + 1] as usize;
        self.routed = 0;
        self.used = [false; LFOS];
        for slot in 0..SLOTS {
            let q = &v[CORE + slot * SLOT..];
            let (source, target, scale) = (q[modulation::SOURCE] as usize, q[modulation::TARGET] as usize, q[modulation::SCALE] as usize);
            if source == 0 || source >= SOURCES || target == 0 || scale >= SOURCES || q[modulation::OFF] == 1.0 {
                continue;
            }
            let Some(target) = target_index(target) else { continue };
            self.routes[self.routed] = Route { slot, source, target, scale, both_ways: q[modulation::BOTH_WAYS] == 1.0, curve: q[modulation::CURVE] };
            self.routed += 1;
            for s in [source, scale] {
                if (S_LFO..S_LFO + LFOS).contains(&s) {
                    self.used[s - S_LFO] = true;
                }
            }
        }
        for (i, s) in self.shapes.iter_mut().enumerate() {
            *s = Points::read(&v[DRAWN + i * SHAPE..]);
        }
        for i in 0..2 {
            let new = Points::read(&v[DRAWN + (LFOS + i) * SHAPE..]);
            if new != self.map_points[i] {
                self.map_points[i] = new;
                self.maps[i] = remap_table(&new);
                let rise = self.maps[i].windows(2).map(|w| (w[1] - w[0]).abs() * REMAP as f32);
                self.steep[i] = rise.fold(1.0, f32::max).min(16.0);
            }
        }
    }

    fn set_tempo(&mut self, bpm: f32) {
        self.bpm = bpm;
    }

    fn note_on(&mut self, pitch: u8, vel: f32) {
        let v = &self.par.now[VOI..];
        let overlap = self.held.contains(&true);
        let slides = v[2] > 1e-3 && (overlap || v[3] == 1.0);
        let mono = self.poly.mode != Mode::Poly;
        self.held[pitch as usize & 127] = true;
        self.notes = self.notes.wrapping_add(1);
        let new = Next {
            from: None,
            random: [self.rng.uni(), self.rng.uni()],
            alternate: [(self.notes % 2) as f32, (self.notes % 4) as f32 / 3.0],
            seed: self.rng.next(),
        };
        for vo in &mut self.poly.voices {
            // With one voice, the glide continues from where it is.
            let from = if mono && !vo.idle() { Some(vo.gliding) } else { self.last };
            let keep = mono && self.poly.mode == Mode::Legato && overlap;
            // The values of a voice are only replaced when it is started.
            vo.next = Next { from: from.filter(|_| slides), ..if keep || !mono && !vo.idle() { vo.next } else { new } };
        }
        self.last = Some(pitch as f32);
        self.poly.note_on(pitch, vel);
    }

    fn note_off(&mut self, pitch: u8) {
        self.held[pitch as usize & 127] = false;
        if self.poly.mode != Mode::Poly {
            // The voice can return to a key that is still held.
            let slides = self.par.now[VOI + 2] > 1e-3;
            let vo = &mut self.poly.voices[0];
            vo.next.from = slides.then_some(vo.gliding);
            if let Some(p) = self.held.iter().rposition(|h| *h) {
                self.last = Some(p as f32);
            }
        }
        self.poly.note_off(pitch);
    }

    fn render(&mut self, l: &mut [f32], r: &mut [f32]) {
        l.fill(0.0);
        r.fill(0.0);
        let mut at = 0;
        while at < l.len() {
            if self.tick == 0 {
                self.control();
            }
            let n = (CTRL - self.tick).min(l.len() - at);
            self.tick = (self.tick + n) % CTRL;
            self.voices(&mut l[at..at + n], &mut r[at..at + n]);
            at += n;
        }
    }

    // The courses of the envelopes, the phases of the LFOs, the cutoff in Hz, the positions of both
    // oscillators, and the positions of the targets of the connections in their ranges.
    fn live(&self, out: &mut Report) {
        if let Some(vo) = self.poly.latest() {
            (0..ENVS).for_each(|i| out[i] = vo.env[i].at());
            out[ENVS..ENVS + LFOS].copy_from_slice(&vo.lfo_phase);
            (out[12], out[13], out[14]) = (vo.hz, vo.pos[0].now, vo.pos[1].now);
            for r in &self.routes[..self.routed] {
                out[modulation::PLACES + r.slot] = vo.shown[r.slot];
            }
        }
    }
}

/// The parameter of a target. The list is searched only once.
fn target_index(target: usize) -> Option<usize> {
    static ALL: std::sync::OnceLock<Vec<Option<usize>>> = std::sync::OnceLock::new();
    let find = |t: &&str| PARAMS[..CORE].iter().position(|d| d.is(t));
    *ALL.get_or_init(|| MODS.targets.iter().map(find).collect()).get(target)?
}

impl Wavetable {
    /// Whether harmonics are added to the waves of the tables, which have none above the limit themselves. Only
    /// then is there something to be gained by twice the sample rate.
    fn rough(&self) -> bool {
        let v = &self.par.now;
        let moved = |i: usize| v[i] > 0.0 || self.routes[..self.routed].iter().any(|r| r.target == i);
        let heard = |o: usize| moved(o * OSC + 11);
        let warped = |o: usize| v[o * OSC + 2] > 0.0;
        // An oscillator can also be heard through the other one.
        let used = |o: usize| heard(o) || heard(1 - o) && (FM_OSC..=RM_OSC).contains(&(v[(1 - o) * OSC + 2] as usize));
        (0..2).any(|o| warped(o) && used(o))
            || moved(SUB + 3) && v[SUB] > 0.0 && v[SUB + 1] > 0.0
            || moved(FIL + 6) && (moved(FIL + 3) || filter_models::rough(v[FIL] as usize))
    }

    fn voices(&mut self, l: &mut [f32], r: &mut [f32]) {
        // The lower rate is only returned to in silence, so that no step is heard.
        let silent = self.poly.voices.iter().all(|v| v.idle());
        let twice = self.par.now[VOI + 8] == 1.0 && (self.rough() || self.twice && !silent);
        if twice != self.twice {
            // The control blocks have another length at the other rate.
            self.twice = twice;
            self.halve = Halve::new();
            self.poly.voices.iter_mut().for_each(|v| v.tick = 0);
        }
        let os = 1 + twice as usize;
        let common = Common {
            sr: self.sr,
            os,
            bank: self.bank,
            noises: self.noises,
            base: &self.par.now,
            bpm: self.bpm,
            routes: &self.routes[..self.routed],
            used: &self.used,
            shapes: &self.shapes,
            maps: &self.maps,
            steep: self.steep,
            free: &self.free,
            chaos: [self.chaos[0].1, self.chaos[1].1],
        };
        let mut sum = [[0.0f32; BLOCK]; 2];
        let total = l.len() * os;
        let [sl, sr] = &mut sum;
        let (sl, sr) = (&mut sl[..total], &mut sr[..total]);
        let mut any = false;
        for vo in &mut self.poly.voices {
            if vo.idle() {
                continue;
            }
            any = true;
            let mut at = 0;
            while at < l.len() {
                if vo.tick == 0 {
                    common.control(vo, if vo.age == 0.0 { 0.0 } else { CTRL as f32 / self.sr });
                }
                let n = (CTRL - vo.tick).min(l.len() - at);
                vo.tick = (vo.tick + n) % CTRL;
                let part = at * os..(at + n) * os;
                common.voice(vo, &mut sl[part.clone()], &mut sr[part]);
                at += n;
            }
        }
        if any {
            self.tail = 64;
        }
        if !twice {
            l.copy_from_slice(sl);
            r.copy_from_slice(sr);
        } else if self.tail > 0 {
            self.tail = self.tail.saturating_sub(l.len() * !any as usize);
            for ((l, r), (a, b)) in l.iter_mut().zip(r.iter_mut()).zip(sl.chunks_exact(2).zip(sr.chunks_exact(2))) {
                let y = self.halve.run([[a[0], b[0]], [a[1], b[1]]]);
                (*l, *r) = (y[0], y[1]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::spectrum;
    use crate::params::with_changes;
    use crate::synth::{Kind, Patch, PatchFile, render_note};

    /// A saw without filter, unison and velocity, with changes.
    fn plain(set: &[(&'static str, f32)]) -> Patch {
        let mut all = vec![("filter.mix", 0.0), ("env_1.sustain", 1.0), ("osc_a.random", 0.0), ("voice.velocity", 0.0), ("filter.track", 0.0)];
        all.extend_from_slice(set);
        Patch { kind: Kind::Wavetable, values: with_changes(PARAMS, &all) }
    }

    /// Adds a connection.
    fn link(p: &mut Patch, slot: usize, source: &str, target: &str, amount: f32) {
        let s = MODS.sources.iter().position(|s| s.name == source).unwrap();
        let t = MODS.targets.iter().position(|t| *t == target).unwrap();
        for (what, v) in [(modulation::SOURCE, s as f32), (modulation::TARGET, t as f32), (modulation::AMOUNT, amount), (modulation::BOTH_WAYS, MODS.sources[s].both_ways as u8 as f32)] {
            p.values[MODS.at(slot, what)] = v;
        }
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    fn far(a: &[f32], b: &[f32]) -> f32 {
        let d: Vec<f32> = a.iter().zip(b).map(|(a, b)| a - b).collect();
        rms(&d) / rms(a).max(rms(b)).max(1e-9)
    }

    /// The frequency from the zero crossings of a sine in half a second from `from`.
    fn hz_of(p: &Patch, pitch: u8, from: f32) -> f32 {
        let (l, _) = render_note(p, 48000.0, pitch, 3.0, 3.0);
        let x = &l[(from * 48000.0) as usize..][..24000];
        x.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f32 * 2.0
    }

    const SINE: (&str, f32) = ("osc_a.table", 8.0);

    /// Share of the energy below 17 kHz that is not at a harmonic of `hz` (aliasing and other noise), in dB. The
    /// half-band filter folds the range from 24 to 29 kHz into the one from 19 to 24 kHz, which is hardly audible.
    fn inharmonic_db(l: &[f32], hz: f32) -> f32 {
        let n = 16384;
        let s = spectrum(&l[l.len() - n..]);
        let bin = 48000.0 / n as f32;
        let (mut bad, mut all) = (0.0f32, 0.0f32);
        for (i, m) in s.iter().enumerate().skip(8) {
            let h = (i as f32 * bin / hz).round().max(1.0);
            all += m * m;
            if (i as f32 * bin - h * hz).abs() >= 12.0 * bin && i as f32 * bin < 17000.0 {
                bad += m * m;
            }
        }
        10.0 * (bad / all).log10()
    }

    #[test]
    fn high_notes_do_not_alias() {
        let mut worst: Vec<(f32, String)> = Vec::new();
        for (warp, name) in WARPS.iter().enumerate() {
            // Noise is not harmonic, and the quantized phase has edges that are meant to be rough.
            if warp == FM_NOISE || *name == "Quantize" {
                continue;
            }
            for table in [0, 3, 5, 8, 11] {
                for amt in [0.35, 0.8] {
                    for pitch in [84u8, 100] {
                        let p = plain(&[("osc_a.table", table as f32), ("osc_a.position", 0.55), ("osc_a.warp", warp as f32), ("osc_a.warp_amt", amt), ("sub.octave", 0.0), ("osc_b.table", 8.0), ("osc_b.position", 0.0)]);
                        let (l, _) = render_note(&p, 48000.0, pitch, 0.8, 0.8);
                        worst.push((inharmonic_db(&l, pitch_hz(pitch as f32)), format!("{name} {amt} {} {pitch}", TABLE_NAMES[table])));
                    }
                }
            }
        }
        // These have bends or jumps in the course of the phase.
        let sharp = |name: &str| ["PWM", "Asym", "Flip", "Mirror"].iter().any(|s| name.starts_with(s));
        worst.retain(|(db, name)| *db > if sharp(name) { -32.0 } else { -55.0 });
        assert!(worst.is_empty(), "{worst:#?}");
    }

    #[test]
    fn every_warp_changes_the_sound() {
        let of = |warp: usize, amt: f32| {
            let p = plain(&[("osc_a.warp", warp as f32), ("osc_a.warp_amt", amt), ("osc_b.table", 8.0), ("sub.octave", 0.0),
                ("lfo_1.rate", 1.0), ("remap_a.x2", 0.3), ("remap_a.y2", 0.8), ("remap_a.points", 3.0), ("osc_b.semi", 7.0)]);
            render_note(&p, 48000.0, 57, 0.3, 0.3).0
        };
        let all: Vec<Vec<f32>> = (0..WARPS.len()).map(|w| of(w, 0.8)).collect();
        for a in 0..all.len() {
            for b in a + 1..all.len() {
                assert!(far(&all[a], &all[b]) > 0.03, "{} and {}: {}", WARPS[a], WARPS[b], far(&all[a], &all[b]));
            }
        }
    }

    #[test]
    fn every_target_and_source_has_an_effect() {
        let set = [("osc_a.position", 0.5), ("osc_b.level", 0.5), ("sub.level", 0.3), ("noise.level", 0.2), ("filter.mix", 0.8), ("filter.cutoff", 900.0), ("filter.drive", 0.2), ("filter.reso", 0.4),
            ("filter.type", 31.0), ("unison_a.voices", 3.0), ("unison_b.voices", 3.0), ("osc_a.warp", 4.0), ("osc_b.warp", 4.0), ("osc_a.random", 0.3), ("osc_b.random", 0.3),
            ("env_1.sustain", 0.6), ("env_3.sustain", 0.5), ("env_4.sustain", 0.5), ("env_1.decay", 0.1), ("env_1.hold", 0.02), ("filter.track", 0.5), ("voice.glide", 0.2), ("voice.slide", 1.0)];
        let mut base = plain(&set);
        // Every source of the first kinds is in use, so that its own settings are heard.
        for i in 0..ENVS {
            link(&mut base, i, &format!("Env {}", i + 1), "filter.cutoff", 0.1);
        }
        for i in 0..LFOS {
            link(&mut base, 4 + i, &format!("LFO {}", i + 1), "filter.cutoff", 0.08);
        }
        let run = |p: &Patch| {
            let mut s = p.build(48000.0);
            let (mut l, mut r) = (vec![0.0; 24000], vec![0.0; 24000]);
            s.note_on(60, 0.6);
            s.render(&mut l[..6000], &mut r[..6000]);
            s.note_off(60);
            s.note_on(67, 0.9);
            s.render(&mut l[6000..18000], &mut r[6000..18000]);
            s.note_off(67);
            s.render(&mut l[18000..], &mut r[18000..]);
            l.extend(r);
            l
        };
        let old = run(&base);
        for t in &MODS.targets[1..] {
            assert!(PARAMS[..CORE].iter().any(|d| d.is(t)), "{t}");
            let mut p = base.clone();
            link(&mut p, 20, "Macro 1", t, 0.35);
            let i = PARAMS.iter().position(|d| d.id() == "macros.macro_1").unwrap();
            assert!(far(&old, &run(&p)) < 1e-6, "{t} without the macro");
            p.values[i] = 1.0;
            assert!(far(&old, &run(&p)) > 1e-3, "{t}");
        }
        for s in MODS.sources[1..].iter().filter(|s| !s.name.starts_with("Macro")) {
            let mut p = base.clone();
            link(&mut p, 20, s.name, "osc_a.position", 0.6);
            assert!(far(&old, &run(&p)) > 1e-3, "{}", s.name);
            // Without the connection.
            p.values[MODS.at(20, modulation::OFF)] = 1.0;
            assert!(far(&old, &run(&p)) < 1e-6, "{}", s.name);
        }
    }

    #[test]
    fn a_drawn_lfo_moves_the_pitch() {
        // Two steps: at the pitch of the key, and an octave above it.
        let mut p = plain(&[SINE, ("lfo_1.rate", 0.5), ("lfo_1_shape.points", 4.0), ("lfo_1_shape.x2", 0.5), ("lfo_1_shape.y2", 0.0), ("lfo_1_shape.x3", 0.5), ("lfo_1_shape.y3", 1.0)]);
        link(&mut p, 0, "LFO 1", "voice.tune", 0.125);
        p.values[MODS.at(0, modulation::BOTH_WAYS)] = 0.0;
        assert!((hz_of(&p, 57, 0.2) - 220.0).abs() < 3.0);
        assert!((hz_of(&p, 57, 1.2) - 440.0).abs() < 3.0);
        assert!((hz_of(&p, 57, 2.2) - 220.0).abs() < 3.0);
        // Played once, it stays at its end.
        let i = PARAMS.iter().position(|d| d.id() == "lfo_1.mode").unwrap();
        p.values[i] = 1.0;
        assert!((hz_of(&p, 57, 2.2) - 440.0).abs() < 3.0);
        // The amount is multiplied by a second source, which is zero here.
        p.values[MODS.at(0, modulation::SCALE)] = S_MACRO as f32;
        assert!((hz_of(&p, 57, 1.2) - 220.0).abs() < 3.0);
    }

    #[test]
    fn a_synced_lfo_follows_the_tempo() {
        // At 120 bpm, a cycle of one bar takes two seconds.
        let v = |sync: &str| [0.0, SYNC.iter().position(|s| *s == sync).unwrap() as f32, 1.0];
        assert_eq!(lfo_hz(&v("1/1"), 120.0, 1.0), 0.5);
        assert_eq!(lfo_hz(&v("1/4"), 120.0, 1.0), 2.0);
        assert!((lfo_hz(&v("1/8T"), 120.0, 1.0) - 6.0).abs() < 1e-4);
        assert!((lfo_hz(&v("1/4."), 120.0, 1.0) - 4.0 / 3.0).abs() < 1e-4);
        assert_eq!(SYNC.len(), BEATS.len());
    }

    #[test]
    fn a_glide_ends_at_the_pitch_of_the_key() {
        for (mode, slide) in [(0.0, 1.0), (1.0, 0.0), (2.0, 0.0)] {
            let p = plain(&[SINE, ("voice.mode", mode), ("voice.glide", 1.0), ("voice.slide", slide), ("env_1.release", 0.001)]);
            let mut s = p.build(48000.0);
            let run = |s: &mut Box<dyn Synth>, secs: f32| {
                let n = (secs * 48000.0) as usize;
                let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
                s.render(&mut l, &mut r);
                // Without the tiny ripples before the start of the note.
                l.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0 && w[1] - w[0] > 1e-3).count() as f32 / secs
            };
            s.note_on(57, 0.8);
            let first = run(&mut s, 0.5);
            assert!((first - 220.0).abs() < 4.0, "{mode}: {first}");
            s.note_on(69, 0.8);
            s.note_off(57);
            let early = run(&mut s, 0.3);
            assert!(early > 225.0 && early < 300.0, "{mode}: {early}");
            run(&mut s, 0.8);
            assert!((run(&mut s, 0.5) - 440.0).abs() < 4.0, "{mode}");
        }
    }

    #[test]
    fn stacks_and_unison_have_their_pitches() {
        let level = |p: &Patch, hz: f32| {
            let (l, _) = render_note(p, 48000.0, 57, 1.0, 1.0);
            let s = spectrum(&l[l.len() - 16384..]);
            let i = (hz / 48000.0 * 16384.0) as usize;
            s[i - 2..i + 3].iter().fold(0.0f32, |a, b| a.max(*b))
        };
        let p = plain(&[SINE, ("unison_a.voices", 3.0), ("unison_a.detune", 0.0), ("unison_a.stack", 3.0)]);
        let base = level(&p, 220.0);
        assert!(level(&p, 329.6) > base * 0.3 && level(&p, 440.0) > base * 0.3 && level(&p, 880.0) < base * 0.01);
    }

    #[test]
    fn sources_go_past_the_filter() {
        // The filter lets nothing through.
        let set = [("filter.type", 7.0), ("filter.cutoff", 30.0), ("filter.mix", 1.0), ("osc_a.octave", 3.0)];
        let mut p = plain(&set);
        let loud = |p: &Patch| rms(&render_note(p, 48000.0, 60, 0.5, 0.5).0);
        assert!(loud(&p) < 1e-3);
        let i = PARAMS.iter().position(|d| d.id() == "filter_in.osc_a").unwrap();
        p.values[i] = 0.0;
        assert!(loud(&p) > 0.02);
    }

    #[test]
    fn older_songs_are_converted() {
        let old = [
            ("osc_a.table", 3.0), ("osc_a.warp", 4.0), ("osc_a.warp_amt", 0.5), ("osc_b.level", 0.4), ("unison.voices", 3.0), ("unison.detune", 20.0), ("unison.spread", 0.7),
            ("filter.type", 4.0), ("filter.env", 0.5), ("filter.cutoff", 900.0), ("amp_env.release", 0.7), ("pos_env.amount", -0.3), ("pos_lfo.depth", 0.2), ("pos_lfo.rate", 3.0),
            ("pitch_env.amount", 12.0), ("voice.mode", 1.0), ("voice.velocity", 0.0),
        ];
        let file = PatchFile { synth: INFO.name.into(), params: old.iter().map(|(k, v)| (k.to_string(), *v)).collect() };
        let p = Patch::try_from(file).unwrap();
        let get = |id: &str| p.values[PARAMS.iter().position(|d| d.id() == id).unwrap()];
        assert_eq!(WARPS[get("osc_a.warp") as usize], "Sync");
        assert_eq!(filter_models::NAMES[get("filter.type") as usize], "Notch 12");
        assert_eq!((get("unison_b.voices"), get("unison_a.width"), get("env_1.release"), get("lfo_1.rate")), (3.0, 0.7, 0.7, 3.0));
        let links: Vec<_> = MODS.links(PARAMS, &p.values).iter().map(|l| (MODS.sources[l.source].name, PARAMS[l.param].id())).collect();
        let want = [("Env 2", "filter.cutoff"), ("Env 3", "osc_a.position"), ("Env 3", "osc_b.position"), ("LFO 1", "osc_a.position"), ("LFO 1", "osc_b.position"), ("Env 4", "voice.tune")];
        assert_eq!(links, want.map(|(a, b)| (a, b.to_string())));
        // A new song is not changed.
        let q = Patch::preset(Kind::Wavetable, 2).1;
        assert!(Patch::try_from(PatchFile::from(q.clone())).unwrap().values == q.values);
    }

    #[test]
    fn a_block_is_doubled_with_a_known_delay() {
        for cycles in [0.01f32, 0.1, 0.25, 0.37] {
            let wave = |i: f32| (i * cycles * std::f32::consts::TAU).sin();
            let mut double = Double::default();
            let mut out = vec![0.0f32; 512];
            let x: Vec<f32> = (0..256).map(|i| wave(i as f32)).collect();
            // The size of the parts makes no difference.
            for (x, out) in x.chunks(7).zip(out.chunks_mut(14)) {
                double.add(x, out);
            }
            for (i, y) in out.iter().enumerate().skip(64) {
                let want = wave(i as f32 * 0.5 - LATE as f32);
                assert!((y - want).abs() < 0.01, "{cycles} {i}: {y} {want}");
            }
        }
    }

    #[test]
    fn twice_the_rate_is_only_used_for_new_harmonics() {
        let rough = |changes: &[(&'static str, f32)]| {
            let mut s = Wavetable::new(48000.0);
            s.set_params(&crate::params::with_changes(PARAMS, changes), true);
            s.rough()
        };
        assert!(!rough(&[]));
        assert!(rough(&[("osc_a.warp", 4.0)]));
        assert!(!rough(&[("osc_b.warp", 4.0), ("osc_b.level", 0.0)]));
        assert!(rough(&[("filter.drive", 0.1)]) && !rough(&[("filter.drive", 0.1), ("filter.mix", 0.0)]));
        let ladder = filter_models::NAMES.iter().position(|n| *n == "Ladder 24").unwrap() as f32;
        assert!(rough(&[("filter.type", ladder)]));
    }
}
