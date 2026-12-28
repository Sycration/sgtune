//! 4-Op FM: four-operator phase modulation in the manner of the Yamaha DX11 and TX81Z, for
//! electric pianos, basses, bells and metal.
//!
//! Each operator has one of the eight waves of the TX81Z or a saw, square or triangle, one of its
//! 64 frequency ratios with a fine part, an offset in Hz (or, without a ratio, a fixed frequency),
//! and an envelope with two decays. The operators are connected by one of the eight algorithms of
//! the DX11, or by a ninth one with three parallel modulators. Operator D is fed back to itself.
//!
//! The phase of a carrier is moved by up to four cycles by a modulator at full level and with an
//! amount of 400%, which is the range of the hardware (8 pi). With such depths, the spectrum is
//! much wider than the audible range, so the operators and the filter are run at twice the sample
//! rate. The sum of all voices is then reduced to the sample rate by a half-band filter.
//!
//! Two LFOs, two envelopes, the velocity and the key are connected to the other parameters by
//! four modulation slots. They are calculated every `CTRL` frames, and gains are ramped in between.

use super::{Info, Mode, Poly, Synth, Voice};
use crate::dsp::{Halve, OnePole, Svf, SvfK, blep, pitch_hz, wrap};
use crate::live::Report;
use crate::params::{Curve::*, Defs, ParamDef, Smooth, Unit, choice, p, pct, secs};
use std::collections::BTreeMap;

/// Frames between updates of the modulation and of the smoothed parameters.
const CTRL: usize = 16;

/// For each algorithm: the modulators of A, B and C as bit sets, and the set of carriers.
/// Bit 0 is A. An operator is only modulated by later ones, so D to A is the render order.
pub const ALGOS: [([u8; 3], u8); 9] = [
    ([0b0010, 0b0100, 0b1000], 0b0001),
    ([0b0010, 0b1100, 0], 0b0001),
    ([0b1010, 0b0100, 0], 0b0001),
    ([0b0110, 0, 0b1000], 0b0001),
    ([0b1000, 0b1000, 0b1000], 0b0111),
    ([0b0010, 0, 0b1000], 0b0101),
    ([0, 0, 0b1000], 0b0111),
    ([0, 0, 0], 0b1111),
    ([0b1110, 0, 0], 0b0001),
];
const ALGO_NAMES: &[&str] = &[
    "1 D>C>B>A", "2 CD>B>A", "3 C>B>A D>A", "4 D>C>A B>A", "5 D>ABC", "6 B>A D>C", "7 A B D>C", "8 A B C D", "9 BCD>A",
];

const WAVES: &[&str] =
    &["Sine", "TX W2", "TX W3", "TX W4", "TX W5", "TX W6", "TX W7", "TX W8", "Saw", "Square", "Triangle"];
const SAW: usize = 8;
const SQUARE: usize = 9;

/// The ratios of the hardware. The first entry is for operators with a fixed frequency.
const RATIO_NAMES: &[&str] = &[
    "Fixed", "0.50", "0.71", "0.78", "0.87", "1.00", "1.41", "1.57", "1.73", "2.00", "2.82", "3.00", "3.14", "3.46",
    "4.00", "4.24", "4.71", "5.00", "5.19", "5.65", "6.00", "6.28", "6.92", "7.00", "7.07", "7.85", "8.00", "8.48",
    "8.65", "9.00", "9.42", "9.89", "10.00", "10.38", "10.99", "11.00", "11.30", "12.00", "12.11", "12.56", "12.72",
    "13.00", "13.84", "14.00", "14.10", "14.13", "15.00", "15.55", "15.57", "15.70", "16.96", "17.27", "17.30",
    "18.37", "18.84", "19.03", "19.78", "20.41", "20.76", "21.20", "21.98", "22.49", "23.55", "24.22", "25.95",
];
const RATIOS: [f32; 65] = [
    0.0, 0.5, 0.71, 0.78, 0.87, 1.0, 1.41, 1.57, 1.73, 2.0, 2.82, 3.0, 3.14, 3.46, 4.0, 4.24, 4.71, 5.0, 5.19, 5.65,
    6.0, 6.28, 6.92, 7.0, 7.07, 7.85, 8.0, 8.48, 8.65, 9.0, 9.42, 9.89, 10.0, 10.38, 10.99, 11.0, 11.3, 12.0, 12.11,
    12.56, 12.72, 13.0, 13.84, 14.0, 14.1, 14.13, 15.0, 15.55, 15.57, 15.7, 16.96, 17.27, 17.3, 18.37, 18.84, 19.03,
    19.78, 20.41, 20.76, 21.2, 21.98, 22.49, 23.55, 24.22, 25.95,
];

const SYNC: &[&str] = &["Free", "1/1", "1/2", "1/4", "1/8", "1/16", "1/4.", "1/8.", "1/8T", "1/16T"];
/// The length of one cycle in beats for each entry of `SYNC`; the first is unused.
const BEATS: [f32; 10] = [1.0, 4.0, 2.0, 1.0, 0.5, 0.25, 1.5, 0.75, 1.0 / 3.0, 1.0 / 6.0];

const SOURCES: &[&str] = &["Off", "LFO 1", "LFO 2", "Env 1", "Env 2", "Velocity", "Key"];
const TARGETS: &[&str] = &[
    "Pitch", "Pitch A", "Pitch B", "Pitch C", "Pitch D", "Level A", "Level B", "Level C", "Level D", "Phase A",
    "Phase B", "Phase C", "Phase D", "Feedback", "FM Amount", "Cutoff", "Reso", "Pan", "Volume",
];
// Positions in `TARGETS`. Those for operators are followed by the ones of the other operators.
const PITCH: usize = 0;
const PITCH_OP: usize = 1;
const LEVEL_OP: usize = 5;
const PHASE_OP: usize = 9;
const FEEDBACK: usize = 13;
const AMOUNT: usize = 14;
const CUTOFF: usize = 15;
const RESO: usize = 16;
const PAN: usize = 17;
const VOLUME: usize = 18;

// Positions in the parameter table.
const OPS: usize = 3;
const OP_LEN: usize = 16;
const FILTER: usize = OPS + 4 * OP_LEN;
const ENVS: usize = FILTER + 4;
const LFOS: usize = ENVS + 2 * 5;
const SLOTS: usize = LFOS + 2 * 5;
const VOICE: usize = SLOTS + 4 * 3;
const LEN: usize = VOICE + 5;
// Positions in the part of an operator. The five values of the envelope come first in its group.
const OP_ENV: usize = 10;
const KEY_RATE: usize = 15;

/// The parameters of an operator. The defaults are given for the first preset.
const fn op(g: &'static str, env: &'static str, ratio: usize, level: f32, key: f32, decay: f32, release: f32) -> [ParamDef; OP_LEN] {
    let e = envelope(env, 0.002, decay, 0.0, release);
    [
        choice(g, "Wave", WAVES, 0),
        choice(g, "Invert", &["Off", "On"], 0),
        choice(g, "Ratio", RATIO_NAMES, ratio),
        p(g, "Fine", 0.0, 1.0, 0.0, Lin, Unit::None),
        p(g, "Offset", 0.0, 10000.0, 0.0, Cube, Unit::Hz),
        p(g, "Phase", 0.0, 180.0, 0.0, Lin, Unit::Deg),
        pct(g, "Level", level),
        pct(g, "Velocity", 0.6),
        // An octave at 100%.
        p(g, "Vel Freq", -1.0, 1.0, 0.0, Lin, Unit::Pct),
        pct(g, "Key Level", key),
        e[0],
        e[1],
        e[2],
        e[3],
        e[4],
        pct(env, "Key Rate", 0.0),
    ]
}

/// `Break` is the level at which the first decay ends and the second one starts. The speed of the
/// second one is `Fall`; at 0 the level is held.
const fn envelope(g: &'static str, attack: f32, decay: f32, brk: f32, release: f32) -> [ParamDef; 5] {
    [
        secs(g, "Attack", 0.001, 10.0, attack),
        secs(g, "Decay", 0.005, 30.0, decay),
        pct(g, "Break", brk),
        p(g, "Fall dB/s", 0.0, 200.0, 0.0, Cube, Unit::None),
        secs(g, "Release", 0.005, 30.0, release),
    ]
}

const fn lfo(g: &'static str, rate: f32) -> [ParamDef; 5] {
    [
        choice(g, "Wave", &["Sine", "Saw", "Square", "Triangle", "S&H", "Perlin"], 0),
        choice(g, "Sync", SYNC, 0),
        p(g, "Rate", 0.05, 50.0, rate, Exp, Unit::Hz),
        choice(g, "Start", &["Free", "Note"], 0),
        p(g, "Delay", 0.0, 5.0, 0.0, Cube, Unit::Sec),
    ]
}

const fn slot(g: &'static str) -> [ParamDef; 3] {
    [choice(g, "Source", SOURCES, 0), choice(g, "Target", TARGETS, 0), p(g, "Depth", -1.0, 1.0, 0.0, Lin, Unit::Pct)]
}

const fn put<const N: usize>(all: &mut [ParamDef; LEN], at: usize, part: [ParamDef; N]) {
    let mut i = 0;
    while i < N {
        all[at + i] = part[i];
        i += 1;
    }
}

const TABLE: [ParamDef; LEN] = {
    let mut t = [choice("FM", "Algorithm", ALGO_NAMES, 5); LEN];
    // The number of cycles by which the phase is moved at full level.
    t[1] = p("FM", "Amount", 0.0, 4.0, 1.0, Cube, Unit::Pct);
    t[2] = pct("FM", "Feedback", 0.0);
    put(&mut t, OPS, op("Op A", "Op A env", 5, 1.0, 0.0, 4.8, 0.285));
    put(&mut t, OPS + OP_LEN, op("Op B", "Op B env", 5, 0.4, 0.35, 1.92, 2.4));
    put(&mut t, OPS + 2 * OP_LEN, op("Op C", "Op C env", 5, 0.5, 0.0, 3.2, 0.279));
    put(&mut t, OPS + 3 * OP_LEN, op("Op D", "Op D env", 43, 0.2, 0.35, 0.4, 0.5));
    put(&mut t, FILTER, [
        choice("Filter", "Type", &["Off", "LP6", "LP12", "LP18", "LP24", "HP12", "BP12"], 0),
        p("Filter", "Cutoff", 30.0, 18000.0, 4000.0, Exp, Unit::Hz),
        pct("Filter", "Reso", 0.1),
        pct("Filter", "Track", 0.3),
    ]);
    put(&mut t, ENVS, envelope("Env 1", 0.002, 0.4, 0.0, 0.3));
    put(&mut t, ENVS + 5, envelope("Env 2", 0.002, 0.4, 0.0, 0.3));
    put(&mut t, LFOS, lfo("LFO 1", 4.5));
    put(&mut t, LFOS + 5, lfo("LFO 2", 0.5));
    put(&mut t, SLOTS, slot("Mod 1"));
    put(&mut t, SLOTS + 3, slot("Mod 2"));
    put(&mut t, SLOTS + 6, slot("Mod 3"));
    put(&mut t, SLOTS + 9, slot("Mod 4"));
    put(&mut t, VOICE, [
        choice("Voice", "Mode", &["Poly", "Mono", "Legato"], 0),
        p("Voice", "Glide", 0.0, 0.5, 0.0, Cube, Unit::Sec),
        // The distance between the left and the right side.
        p("Voice", "Detune", 0.0, 30.0, 4.0, Lin, Unit::Cent),
        pct("Voice", "Drift", 0.0),
        pct("Voice", "Level", 0.7),
    ]);
    t
};
const PARAMS: Defs = &TABLE;

/// Position of a ratio in the table, for presets.
const fn r(ratio: f32) -> f32 {
    let mut i = 0;
    while RATIOS[i] != ratio {
        i += 1;
    }
    i as f32
}

pub static INFO: Info = Info {
    name: "4-Op FM",
    params: PARAMS,
    presets: &[
        ("Tine Piano", &[
            ("mod_1.source", 1.0), ("mod_1.target", 17.0), ("mod_1.depth", -0.125),
        ]),
        ("Deep Bell", &[
            ("op_b.ratio", r(7.0)), ("op_b.level", 0.34), ("op_c.ratio", r(2.0)), ("op_c.level", 0.35),
            ("op_d.ratio", r(11.0)), ("op_d.level", 0.25), ("op_a_env.decay", 14.4), ("op_a_env.release", 2.2),
            ("op_b_env.decay", 9.6), ("op_b_env.release", 12.0), ("op_c_env.decay", 8.0), ("op_c_env.release", 2.0),
            ("op_d_env.decay", 3.2), ("op_d_env.release", 4.0), ("voice.detune", 7.0),
        ]),
        ("Solid Bass", &[
            ("fm.algorithm", 0.0), ("op_b.level", 0.45), ("op_c.ratio", r(2.0)), ("op_c.level", 0.3),
            ("op_c.key_level", 0.35), ("op_d.level", 0.0), ("op_a_env.decay", 3.2), ("op_a_env.release", 0.078),
            ("op_b_env.decay", 0.48), ("op_b_env.release", 0.6), ("op_c_env.decay", 0.192), ("op_c_env.release", 0.24),
            ("voice.detune", 0.0),
        ]),
        ("Drawbars", &[
            ("fm.algorithm", 7.0), ("op_a.ratio", r(0.5)), ("op_a.level", 0.8), ("op_b.level", 0.9),
            ("op_b.key_level", 0.0), ("op_c.ratio", r(2.0)), ("op_c.level", 0.6), ("op_d.ratio", r(3.0)),
            ("op_d.level", 0.35), ("op_d.key_level", 0.0), ("op_a.velocity", 0.2), ("op_b.velocity", 0.2),
            ("op_c.velocity", 0.2), ("op_d.velocity", 0.2), ("op_a_env.break", 1.0), ("op_b_env.break", 1.0),
            ("op_c_env.break", 1.0), ("op_d_env.break", 1.0), ("op_a_env.release", 0.06), ("op_b_env.release", 0.06),
            ("op_c_env.release", 0.06), ("op_d_env.release", 0.06), ("lfo_1.rate", 6.2), ("mod_1.source", 1.0),
            ("mod_1.target", 17.0), ("mod_1.depth", -0.1), ("voice.detune", 6.0),
        ]),
        ("Brass Plate", &[
            ("fm.algorithm", 1.0), ("fm.feedback", 0.84), ("op_b.level", 0.5), ("op_c.level", 0.25),
            ("op_c.key_level", 0.35), ("op_d.ratio", r(1.0)), ("op_a_env.attack", 0.09), ("op_b_env.attack", 0.06),
            ("op_c_env.attack", 0.06), ("op_d_env.attack", 0.06), ("op_a_env.break", 0.75), ("op_b_env.break", 0.75),
            ("op_c_env.break", 0.75), ("op_d_env.break", 0.75), ("op_a_env.release", 0.15), ("op_b_env.release", 30.0),
            ("op_c_env.release", 30.0), ("op_d_env.release", 30.0), ("op_b_env.decay", 9.6), ("op_c_env.decay", 6.4),
        ]),
        ("Toy Box", &[
            ("op_a.ratio", r(4.0)), ("op_b.ratio", r(9.0)), ("op_b.level", 0.2), ("op_c.ratio", r(2.0)),
            ("op_c.level", 0.4), ("op_d.level", 0.0), ("op_a_env.decay", 1.44), ("op_a_env.release", 0.39),
            ("op_b_env.decay", 0.24), ("op_b_env.release", 0.3), ("op_c_env.decay", 0.96), ("op_c_env.release", 0.35),
        ]),
        ("Cold Choir", &[
            ("fm.algorithm", 4.0), ("op_b.ratio", r(2.0)), ("op_b.level", 0.5), ("op_b.key_level", 0.0),
            ("op_c.ratio", r(3.0)), ("op_c.level", 0.35), ("op_d.ratio", r(1.0)), ("op_a_env.attack", 1.05),
            ("op_b_env.attack", 1.05), ("op_c_env.attack", 1.05), ("op_a_env.release", 1.8), ("op_b_env.release", 1.8),
            ("op_c_env.release", 1.8), ("op_d_env.attack", 0.7), ("op_d_env.release", 30.0), ("op_a_env.break", 0.9),
            ("op_b_env.break", 0.9), ("op_c_env.break", 0.9), ("op_d_env.break", 0.9), ("lfo_1.rate", 0.4),
            ("mod_1.source", 1.0), ("mod_1.target", 17.0), ("mod_1.depth", -0.1), ("voice.detune", 14.0),
        ]),
        ("Rubber Bass", &[
            ("fm.algorithm", 2.0), ("fm.amount", 1.1), ("fm.feedback", 0.35), ("op_a.ratio", r(0.5)),
            ("op_a.wave", 1.0), ("op_b.ratio", r(0.5)), ("op_b.level", 0.62), ("op_b.wave", 0.0),
            ("op_c.ratio", r(1.0)), ("op_c.level", 0.45), ("op_c.wave", 5.0), ("op_c.key_level", 0.35),
            ("op_d.ratio", r(3.0)), ("op_d.level", 0.38), ("op_a_env.decay", 0.5), ("op_a_env.fall_db/s", 6.0),
            ("op_a_env.release", 0.09), ("op_a_env.break", 0.75), ("op_b_env.decay", 0.35),
            ("op_b_env.fall_db/s", 12.0), ("op_b_env.release", 0.3), ("op_b_env.break", 0.45), ("op_c_env.decay", 0.22),
            ("op_c_env.release", 0.3), ("op_c_env.break", 0.2), ("op_d_env.decay", 0.07), ("op_d_env.release", 0.2),
            ("voice.detune", 0.0), ("voice.mode", 1.0),
        ]),
        ("Reed Harmonica", &[
            ("fm.algorithm", 5.0), ("fm.feedback", 0.3), ("op_a.wave", 4.0), ("op_a.level", 0.9),
            ("op_b.ratio", r(2.0)), ("op_b.level", 0.45), ("op_c.ratio", r(2.0)), ("op_c.wave", 6.0),
            ("op_c.level", 0.55), ("op_d.ratio", r(1.0)), ("op_d.level", 0.5), ("op_a_env.attack", 0.05),
            ("op_b_env.attack", 0.05), ("op_c_env.attack", 0.05), ("op_d_env.attack", 0.05), ("op_a_env.break", 0.9),
            ("op_b_env.break", 0.9), ("op_c_env.break", 0.9), ("op_d_env.break", 0.9), ("op_a_env.release", 0.12),
            ("op_c_env.release", 0.12), ("lfo_1.rate", 5.4), ("lfo_1.delay", 0.4), ("lfo_1.start", 1.0),
            ("mod_1.source", 1.0), ("mod_1.target", 0.0), ("mod_1.depth", 0.2), ("mod_2.source", 1.0),
            ("mod_2.target", 18.0), ("mod_2.depth", 0.12),
        ]),
        ("Filter Brass", &[
            ("fm.algorithm", 4.0), ("fm.amount", 1.2), ("op_a.wave", 8.0), ("op_b.wave", 8.0), ("op_b.offset", 0.7),
            ("op_b.level", 0.9), ("op_b.key_level", 0.0), ("op_c.ratio", r(0.5)), ("op_c.wave", 9.0),
            ("op_c.level", 0.6), ("op_d.ratio", r(1.0)), ("op_d.level", 0.3), ("op_a_env.attack", 0.04),
            ("op_b_env.attack", 0.04), ("op_c_env.attack", 0.04), ("op_a_env.decay", 0.8), ("op_b_env.decay", 0.8),
            ("op_c_env.decay", 0.8), ("op_a_env.release", 0.25), ("op_b_env.release", 0.25), ("op_c_env.release", 0.25),
            ("op_a_env.break", 0.8), ("op_b_env.break", 0.8), ("op_c_env.break", 0.8), ("op_d_env.decay", 0.5),
            ("op_d_env.break", 0.3), ("filter.type", 4.0), ("filter.cutoff", 500.0), ("filter.reso", 0.2),
            ("filter.track", 0.5), ("env_1.attack", 0.07), ("env_1.decay", 0.7), ("env_1.break", 0.5),
            ("mod_1.source", 3.0), ("mod_1.target", 15.0), ("mod_1.depth", 0.55), ("mod_2.source", 5.0),
            ("mod_2.target", 15.0), ("mod_2.depth", 0.15), ("voice.level", 0.75),
        ]),
        ("Breathing Glass", &[
            ("fm.algorithm", 5.0), ("fm.amount", 0.7), ("op_a.wave", 1.0), ("op_b.ratio", r(3.0)), ("op_b.level", 0.5),
            ("op_b.offset", 0.4), ("op_c.ratio", r(2.0)), ("op_c.wave", 1.0), ("op_c.level", 0.6), ("op_c.offset", 0.6),
            ("op_d.ratio", r(7.0)), ("op_d.level", 0.4), ("op_a_env.attack", 0.9), ("op_b_env.attack", 0.9),
            ("op_c_env.attack", 0.9), ("op_d_env.attack", 0.9), ("op_a_env.break", 0.85), ("op_b_env.break", 0.85),
            ("op_c_env.break", 0.85), ("op_d_env.break", 0.85), ("op_a_env.release", 2.2), ("op_c_env.release", 2.2),
            ("op_b_env.release", 4.0), ("op_d_env.release", 4.0), ("lfo_1.wave", 5.0), ("lfo_1.rate", 0.6),
            ("lfo_2.wave", 5.0), ("lfo_2.rate", 0.35), ("mod_1.source", 1.0), ("mod_1.target", 14.0),
            ("mod_1.depth", 0.2), ("mod_2.source", 2.0), ("mod_2.target", 17.0), ("mod_2.depth", 0.6),
            ("voice.drift", 0.35), ("voice.detune", 9.0),
        ]),
        ("Sunken Gong", &[
            ("fm.algorithm", 3.0), ("fm.amount", 1.5), ("op_b.ratio", r(0.0)), ("op_b.offset", 173.0),
            ("op_b.level", 0.5), ("op_c.ratio", r(1.41)), ("op_c.level", 0.55), ("op_c.key_level", 0.35),
            ("op_d.ratio", r(0.0)), ("op_d.offset", 61.0), ("op_d.level", 0.5), ("op_a_env.decay", 12.0),
            ("op_a_env.release", 3.0), ("op_b_env.attack", 0.15), ("op_b_env.decay", 7.0), ("op_b_env.release", 8.0),
            ("op_c_env.decay", 9.0), ("op_c_env.release", 8.0), ("op_d_env.decay", 5.0), ("op_d_env.release", 8.0),
            ("voice.detune", 6.0),
        ]),
        ("Clock Wobble", &[
            ("fm.algorithm", 1.0), ("fm.amount", 0.5), ("fm.feedback", 0.4), ("op_a.ratio", r(0.5)),
            ("op_b.ratio", r(0.5)), ("op_b.level", 0.8), ("op_c.ratio", r(1.0)), ("op_c.level", 0.4),
            ("op_c.wave", 3.0), ("op_c.key_level", 0.35), ("op_d.ratio", r(2.0)), ("op_d.level", 0.4),
            ("op_a_env.break", 1.0), ("op_b_env.break", 1.0), ("op_c_env.break", 1.0), ("op_d_env.break", 1.0),
            ("op_a_env.release", 0.1), ("op_b_env.release", 0.1), ("op_c_env.release", 0.1), ("op_d_env.release", 0.1),
            ("lfo_1.sync", 4.0), ("lfo_2.wave", 4.0), ("lfo_2.sync", 3.0), ("mod_1.source", 1.0),
            ("mod_1.target", 14.0), ("mod_1.depth", 0.12), ("mod_2.source", 2.0), ("mod_2.target", 7.0),
            ("mod_2.depth", 0.3), ("voice.mode", 2.0), ("voice.glide", 0.08),
        ]),
        ("Hollow Marimba", &[
            ("fm.algorithm", 5.0), ("op_a.wave", 0.0), ("op_b.ratio", r(4.0)), ("op_b.level", 0.4),
            ("op_b.velocity", 0.9), ("op_c.ratio", r(4.0)), ("op_c.level", 0.35), ("op_c.wave", 1.0),
            ("op_d.ratio", r(11.0)), ("op_d.level", 0.35), ("op_d.velocity", 0.9), ("op_a_env.decay", 1.1),
            ("op_a_env.release", 0.6), ("op_a_env.key_rate", 0.5), ("op_b_env.decay", 0.09), ("op_b_env.release", 0.1),
            ("op_b_env.key_rate", 0.5), ("op_c_env.decay", 0.35), ("op_c_env.release", 0.3), ("op_c_env.key_rate", 0.5),
            ("op_d_env.decay", 0.04), ("op_d_env.release", 0.1), ("voice.detune", 0.0),
        ]),
    ],
    pads: &[],
    tabs: &[
        ("Op A", &["Op A", "Op A env"]),
        ("Op B", &["Op B", "Op B env"]),
        ("Op C", &["Op C", "Op C env"]),
        ("Op D", &["Op D", "Op D env"]),
        ("Modulation", &["Env 1", "Env 2", "LFO 1", "LFO 2", "Mod 1", "Mod 2", "Mod 3", "Mod 4"]),
    ],
    mods: None,
    shapes: &[],
    home: 60,
    graphs: crate::graphs::fm4::GRAPHS,
    make: |sr| Box::new(Fm4::new(sr)),
};

/// Converts the values of songs from before the operators had their own envelopes and waves.
pub fn upgrade(v: &mut BTreeMap<String, f32>) {
    let Some(routing) = v.get("shape.routing").copied() else { return };
    let old = std::mem::take(v);
    let get = |id: &str, def: f32| old.get(id).copied().filter(|x| x.is_finite()).unwrap_or(def);
    let algo = [0, 5, 8, 4, 1, 7][(routing.max(0.0) as usize).min(5)];
    let sustain = get("env.sustain", 0.0);
    let release = get("env.release", 0.3).max(0.01);
    let mut set = |id: String, x: f32| v.insert(id, x);
    set("fm.algorithm".into(), algo as f32);
    set("fm.amount".into(), 0.25 + 1.5 * get("shape.bright", 0.5));
    // The feedback did not depend on the level of the operator.
    let d = get("op_d.level", 0.2).max(0.05);
    set("fm.feedback".into(), (get("shape.feedback", 0.0) * 0.175f32.sqrt() / d).min(1.0));
    const OLD: [f32; 12] = [0.5, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 11.0, 14.0];
    let defaults = [(1.0, 1.0, 3.0), (1.0, 0.4, 1.2), (1.0, 0.5, 2.0), (11.0, 0.2, 0.25)];
    for (i, (op, (ratio, level, decay))) in ["op_a", "op_b", "op_c", "op_d"].iter().zip(defaults).enumerate() {
        let carrier = ALGOS[algo].1 >> i & 1 == 1;
        let decay = get(&format!("{op}.decay"), decay).max(0.02);
        let ratio = OLD[(get(&format!("{op}.ratio"), ratio).max(0.0) as usize).min(11)];
        set(format!("{op}.ratio"), RATIOS.iter().position(|r| *r == ratio).unwrap_or(5) as f32);
        set(format!("{op}.level"), get(&format!("{op}.level"), level));
        set(format!("{op}.velocity"), get("env.velocity", 0.6));
        set(format!("{op}.key_level"), if carrier { 0.0 } else { 0.35 });
        // The attack of the carriers was applied twice, which made it slower.
        let attack = get("env.attack", 0.002).max(0.001);
        set(format!("{op}_env.attack"), if carrier && attack > 0.01 { 1.5 * attack } else { attack });
        set(format!("{op}_env.decay"), decay * 1.6);
        set(format!("{op}_env.break"), sustain);
        // The decay went on during the release, which was only applied to the output.
        let falling = sustain < 0.01;
        let end = match (carrier, falling) {
            (true, true) => 5.0 / (5.0 / release + 2.5 / decay),
            (true, false) => release,
            (false, true) => 2.0 * decay,
            (false, false) => 30.0,
        };
        set(format!("{op}_env.release"), end);
    }
    set("voice.detune".into(), get("shape.detune", 4.0));
    set("voice.level".into(), get("trem.level", 0.7));
    set("lfo_1.rate".into(), get("trem.rate", 4.5));
    let depth = get("trem.depth", 0.0);
    if depth > 0.0 {
        set("mod_1.source".into(), 1.0);
        set("mod_1.target".into(), PAN as f32);
        set("mod_1.depth".into(), -0.5 * depth);
    }
}

/// The ratio of an operator from its two parameters.
pub fn ratio(coarse: f32, fine: f32) -> f32 {
    // Without a ratio, the frequency is only given by the offset.
    match RATIOS[(coarse as usize).min(RATIOS.len() - 1)] {
        0.0 => 0.0,
        r => r + fine,
    }
}

/// The nearest integer, for values up to some thousands. In a number of this size there is no room
/// for a fraction. `f32::round` is a function call on processors without SSE 4.1.
#[inline(always)]
fn round(t: f32) -> f32 {
    const BIG: f32 = 12_582_912.0;
    (t + BIG) - BIG
}

/// The sine of a phase in cycles, with an error below 1e-5. A more accurate one than
/// [`crate::dsp::sin1`] is used, since the harmonics of the error are multiplied by the modulation.
#[inline(always)]
fn sine(t: f32) -> f32 {
    // The distance to the next maximum, from which the angle within a quarter follows.
    let u = t - 0.25;
    let x = (0.25 - (u - round(u)).abs()) * std::f32::consts::TAU;
    let s = x * x;
    x * (1.0 + s * (-1.0 / 6.0 + s * (1.0 / 120.0 + s * (-1.0 / 5040.0 + s * (1.0 / 362_880.0)))))
}

/// The value of a wave at a phase in cycles. `dt` is the distance to the previous phase, for the
/// smoothing of steps.
#[inline]
pub fn shape(wave: usize, t: f32, dt: f32) -> f32 {
    if wave == 0 {
        return sine(t);
    }
    let t = t - round(t);
    let t = if t < 0.0 { t + 1.0 } else { t };
    let first = t < 0.5;
    match wave {
        1 => {
            let s = sine(t);
            s * s.abs()
        }
        2 if first => sine(t),
        3 if first => sine(t).powi(2),
        4 if first => sine(2.0 * t),
        5 if first => {
            let s = sine(2.0 * t);
            s * s.abs()
        }
        6 if first => sine(2.0 * t).abs(),
        7 if first => sine(2.0 * t).powi(2),
        2..=7 => 0.0,
        SAW => 1.0 - 2.0 * t + blep(t, dt.abs().clamp(1e-6, 0.5)),
        SQUARE => {
            let dt = dt.abs().clamp(1e-6, 0.5);
            (if first { 1.0 } else { -1.0 }) + blep(t, dt) - blep(wrap(t + 0.5), dt)
        }
        _ => 1.0 - 4.0 * (wrap(t + 0.25) - 0.5).abs(),
    }
}

/// A random value from -1 to 1 for a position in a sequence.
fn hash(i: u32, seed: u32) -> f32 {
    let mut x = i.wrapping_mul(0x9E37_79B1) ^ seed.wrapping_mul(0x85EB_CA6B);
    x = (x ^ x >> 15).wrapping_mul(0x2C1B_3C6D);
    x = (x ^ x >> 12).wrapping_mul(0x297A_2D39);
    (x ^ x >> 15) as i32 as f32 / 2_147_483_648.0
}

/// Smooth noise with about one change of direction per cycle.
fn perlin(cycle: u32, t: f32, seed: u32) -> f32 {
    let (a, b) = (hash(cycle, seed) * t, hash(cycle.wrapping_add(1), seed) * (t - 1.0));
    let fade = t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    ((a + (b - a) * fade) * 2.0).clamp(-1.0, 1.0)
}

/// The value of an LFO from -1 to 1 in a cycle, at a phase from 0 to 1.
pub fn lfo_wave(wave: usize, cycle: u32, t: f32) -> f32 {
    match wave {
        0 => sine(t),
        1 => 1.0 - 2.0 * t,
        2 => if t < 0.5 { 1.0 } else { -1.0 },
        3 => shape(10, t, 0.0),
        4 => hash(cycle, 1),
        _ => perlin(cycle, t, 2),
    }
}

#[derive(Clone, Copy, Default)]
struct Lfo {
    cycle: u32,
    phase: f32,
}

impl Lfo {
    fn step(&mut self, by: f32) {
        self.phase += by;
        self.cycle = self.cycle.wrapping_add(self.phase as u32);
        self.phase = self.phase.fract();
    }
}

#[derive(Clone, Copy, PartialEq, Default)]
enum Stage {
    #[default]
    Idle,
    Attack,
    Decay,
    Release,
}

/// An envelope with two decays: the part above the break level falls quickly, and the part below
/// it with the slope of the second decay.
#[derive(Clone, Copy, Default)]
struct Eg {
    stage: Stage,
    level: f32,
    /// The remaining parts of the first and of the second decay, from 1 down.
    quick: f32,
    slow: f32,
    /// The level at the start of the release.
    from: f32,
}

#[derive(Clone, Copy)]
struct EgRates {
    a: f32,
    d: f32,
    brk: f32,
    fall: f32,
    r: f32,
}

impl EgRates {
    /// From the five parameters. All stages are faster by the factor `speed`.
    fn new(v: &[f32], speed: f32, rate: f32) -> Self {
        // As in `dsp::EnvRates`: the attack is aimed at 1.3.
        let k = |t: f32, n: f32| 1.0 - (-n * speed / (t.max(0.0005) * rate)).exp();
        Self { a: k(v[0], 1.466), d: k(v[1], 4.0), brk: v[2], fall: 10f32.powf(-v[3] * speed / (20.0 * rate)), r: k(v[4], 5.0) }
    }
}

impl Eg {
    fn trigger(&mut self) {
        self.stage = Stage::Attack;
    }
    fn release(&mut self) {
        if !matches!(self.stage, Stage::Idle | Stage::Release) {
            self.stage = Stage::Release;
            self.from = self.level;
        }
    }
    fn idle(&self) -> bool {
        self.stage == Stage::Idle
    }
    #[inline]
    fn next(&mut self, k: &EgRates) -> f32 {
        match self.stage {
            Stage::Idle => return 0.0,
            Stage::Attack => {
                self.level += (1.3 - self.level) * k.a;
                if self.level >= 1.0 {
                    self.level = 1.0;
                    self.stage = Stage::Decay;
                    (self.quick, self.slow) = (1.0, 1.0);
                }
                return self.level;
            }
            Stage::Decay => {
                self.quick -= self.quick * k.d;
                self.slow *= k.fall;
                self.level = (1.0 - k.brk) * self.quick + k.brk * self.slow;
            }
            Stage::Release => self.level -= self.level * k.r,
        }
        if self.level < 1e-4 {
            self.level = 0.0;
            self.stage = Stage::Idle;
        }
        self.level
    }
    /// The position in the course, with the meaning of [`crate::dsp::Env::at`]; 2 to 3 is the
    /// second decay.
    fn at(&self) -> f32 {
        let fall = |x: f32, n: f32| (-x.clamp((-n).exp(), 1.0).ln() / n).clamp(0.0, 1.0);
        match self.stage {
            Stage::Idle => f32::NAN,
            Stage::Attack => fall(1.0 - self.level / 1.3, 1.466),
            Stage::Decay if self.quick > 0.019 => 1.0 + fall(self.quick, 4.0),
            Stage::Decay => 3.0 - self.slow,
            Stage::Release => 3.0 + fall(self.level / self.from.max(1e-4), 5.0),
        }
    }
}

/// The filters of one of the two sides.
#[derive(Clone, Default)]
struct Side {
    pole: OnePole,
    low: Svf,
    high: Svf,
}

/// The values that are ramped between two control updates.
#[derive(Clone, Copy, Default)]
struct Ramp {
    now: [f32; RAMP],
    step: [f32; RAMP],
}

impl Ramp {
    fn aim(&mut self, to: [f32; RAMP], frames: usize, jump: bool) {
        if jump {
            (self.now, self.step) = (to, [0.0; RAMP]);
        } else {
            self.step = std::array::from_fn(|i| (to[i] - self.now[i]) / frames as f32);
        }
    }
    #[inline]
    fn next(&mut self) {
        for (n, s) in self.now.iter_mut().zip(&self.step) {
            *n += s;
        }
    }
}

// Positions in the ramp of a voice; the gains of the operators are first.
const G_FEEDBACK: usize = 4;
const G_SHIFT: usize = 5;
const G_SIDE: usize = 9;
const RAMP: usize = 11;

#[derive(Clone, Copy)]
struct FilterK {
    kind: usize,
    pole: f32,
    main: SvfK,
    flat: SvfK,
}

#[derive(Clone)]
struct V {
    on: bool,
    /// A note was started, and no control update has been made since then.
    fresh: bool,
    pitch: f32,
    to: f32,
    vel: f32,
    egs: [Eg; 4],
    rates: [EgRates; 4],
    envs: [Eg; 2],
    lfos: [Lfo; 2],
    /// Seconds since the start.
    age: f32,
    seed: u32,
    /// The phases of each operator. The two sides differ by the detune amount.
    phase: [[f32; 2]; 4],
    /// The previous phase shifts by the modulators.
    shift: [[f32; 2]; 4],
    /// The last two outputs of operator D.
    last: [[f32; 2]; 2],
    sides: [Side; 2],
    /// Cycles per step at the double sample rate, for both sides.
    inc: [[f32; 2]; 4],
    ramp: Ramp,
    filter: FilterK,
    /// The present cutoff in Hz.
    cutoff: f32,
}

impl Default for V {
    fn default() -> Self {
        Self {
            on: false,
            fresh: false,
            pitch: 60.0,
            to: 60.0,
            vel: 0.0,
            egs: Default::default(),
            rates: [EgRates { a: 0.0, d: 0.0, brk: 0.0, fall: 1.0, r: 0.0 }; 4],
            envs: Default::default(),
            lfos: Default::default(),
            age: 0.0,
            seed: 0,
            phase: Default::default(),
            shift: Default::default(),
            last: Default::default(),
            sides: Default::default(),
            inc: Default::default(),
            ramp: Ramp::default(),
            filter: FilterK { kind: 0, pole: 0.0, main: SvfK::default(), flat: SvfK::default() },
            cutoff: 0.0,
        }
    }
}

impl Voice for V {
    fn start(&mut self, pitch: u8, vel: f32, legato: bool) {
        self.to = pitch as f32;
        if legato && self.on {
            return;
        }
        if !self.on {
            self.phase = Default::default();
            self.shift = Default::default();
            self.last = Default::default();
            self.sides = Default::default();
            self.egs = Default::default();
            self.envs = Default::default();
        }
        self.vel = vel;
        self.lfos = Default::default();
        self.age = 0.0;
        self.seed = self.seed.wrapping_add(1);
        // A sounding voice is not set to its new gains at once, which would click.
        self.fresh = !self.on;
        self.on = true;
        self.egs.iter_mut().chain(&mut self.envs).for_each(Eg::trigger);
    }
    fn release(&mut self) {
        self.egs.iter_mut().chain(&mut self.envs).for_each(Eg::release);
    }
    fn idle(&self) -> bool {
        !self.on
    }
}

/// What is the same for all voices during a control update.
struct Control<'a> {
    v: &'a [f32],
    sr: f32,
    /// The free-running LFOs, and the cycles of each per update.
    lfos: [Lfo; 2],
    turn: [f32; 2],
    /// Frames until the next update.
    frames: usize,
}

impl V {
    fn control(&mut self, c: &Control) {
        let v = c.v;
        let jump = std::mem::take(&mut self.fresh);
        let dt = CTRL as f32 / c.sr;
        if !jump {
            self.age += dt;
            self.lfos.iter_mut().zip(c.turn).for_each(|(l, t)| l.step(t));
        }
        let carriers = ALGOS[(v[0] as usize).min(ALGOS.len() - 1)].1;
        if (0..4).all(|i| carriers >> i & 1 == 0 || self.egs[i].idle()) {
            self.on = false;
            return;
        }

        // The sources and the slots.
        let mut source = [0.0; SOURCES.len()];
        for i in 0..2 {
            let l = &v[LFOS + 5 * i..];
            let at = if l[3] > 0.5 { self.lfos[i] } else { c.lfos[i] };
            // After the delay, the depth is increased over a part of its time.
            let fade = ((self.age - l[4]) / (0.3 * l[4]).max(1e-4)).clamp(0.0, 1.0);
            source[1 + i] = lfo_wave(l[0] as usize, at.cycle, at.phase) * if l[4] > 0.0 { fade } else { 1.0 };
            source[3 + i] = self.envs[i].next(&EgRates::new(&v[ENVS + 5 * i..], 1.0, c.sr / CTRL as f32));
        }
        source[5] = self.vel;
        source[6] = ((self.to - 60.0) / 48.0).clamp(-1.0, 1.0);
        let mut m = [0.0; TARGETS.len()];
        for s in v[SLOTS..VOICE].chunks_exact(3) {
            let target = (s[1] as usize).min(TARGETS.len() - 1);
            // Two octaves at the full depth, with fine steps for a vibrato.
            let depth = if target < LEVEL_OP { 2.0 * s[2] * s[2] * s[2] } else { s[2] };
            m[target] += source[(s[0] as usize).min(SOURCES.len() - 1)] * depth;
        }

        // Pitch.
        let glide = v[VOICE + 1];
        if glide < 0.001 {
            self.pitch = self.to;
        } else {
            self.pitch += (self.to - self.pitch) * (1.0 - (-4.0 * dt / glide).exp());
        }
        let at = self.age * 0.7;
        let drift = v[VOICE + 3] * 0.3 * perlin(at as u32, at.fract(), self.seed.wrapping_add(7));
        let hz = pitch_hz(self.pitch + drift + 12.0 * m[PITCH]);
        let detune = (v[VOICE + 2] / 2400.0).exp2();

        // Operators.
        let sr2 = 2.0 * c.sr;
        let level = v[VOICE + 4] * v[VOICE + 4] * (1.0 + m[VOLUME]).clamp(0.0, 2.0) * 1.6 * 0.42
            / (carriers.count_ones() as f32).sqrt();
        let amount = (v[1] + 4.0 * m[AMOUNT]).clamp(0.0, 4.0);
        let mut to = [0.0; RAMP];
        for i in 0..4 {
            let o = &v[OPS + OP_LEN * i..][..OP_LEN];
            let f = (hz * ratio(o[2], o[3]) + o[4]) * (m[PITCH_OP + i] + o[8] * self.vel).exp2();
            // Those above it are silent.
            self.inc[i] = [f / detune / sr2, f * detune / sr2].map(|x| x.min(0.5));
            // Operators above the usable band are faded out.
            let top = (1.0 - (f - sr2 * 0.3) / (sr2 * 0.1)).clamp(0.0, 1.0);
            let l = (o[6] + m[LEVEL_OP + i]).clamp(0.0, 1.0);
            let key = (500.0 / hz).powf(o[9]).min(1.6);
            let sign = if o[1] > 0.5 { -1.0 } else { 1.0 };
            to[i] = l * l * key * top * sign
                * if carriers >> i & 1 == 1 {
                    level * (1.0 - o[7] * (1.0 - self.vel * self.vel))
                } else {
                    amount * (1.0 - o[7] * (1.0 - self.vel))
                };
            if i == 3 {
                let fb = (v[2] + m[FEEDBACK]).clamp(0.0, 1.0);
                // Up to two cycles, as in the hardware (4 pi).
                to[G_FEEDBACK] = fb * fb * 2.0 * l * l * top;
            }
            to[G_SHIFT + i] = o[5] / 360.0 + 0.5 * m[PHASE_OP + i];
            let speed = ((self.to - 60.0) / 12.0 * o[KEY_RATE]).exp2();
            self.rates[i] = EgRates::new(&o[OP_ENV..], speed, c.sr);
        }
        let pan = m[PAN].clamp(-1.0, 1.0);
        (to[G_SIDE], to[G_SIDE + 1]) = (1.0 - pan, 1.0 + pan);
        self.ramp.aim(to, c.frames, jump);

        // Filter.
        let f = &v[FILTER..];
        self.filter.kind = f[0] as usize;
        if self.filter.kind > 0 {
            let cut = f[1] * ((self.pitch - 60.0) / 12.0 * f[3] + 6.0 * m[CUTOFF]).exp2();
            let cut = cut.clamp(20.0, 20000.0f32.min(c.sr * 0.45));
            let reso = (f[2] + m[RESO]).clamp(0.0, 1.0) * MAX_RESO;
            self.cutoff = cut;
            self.filter.pole = OnePole::coef(cut, sr2);
            self.filter.main = SvfK::new(cut, reso, sr2);
            self.filter.flat = SvfK::new(cut, 0.0, sr2);
        }
    }

    /// Adds to the sum, which is at the double sample rate.
    fn render(&mut self, mods: [u8; 3], carriers: u8, waves: [usize; 4], sum: &mut [[f32; 2]]) {
        let bit = |set: u8, j: usize| if set >> j & 1 == 1 { 1.0 } else { 0.0 };
        // The connections as factors, which are faster than branches.
        let paths: [[f32; 4]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| bit(mods[i], j)));
        let heard: [f32; 4] = std::array::from_fn(|i| bit(carriers, i));
        for pair in sum.chunks_exact_mut(2) {
            self.ramp.next();
            let g = self.ramp.now;
            let env: [f32; 4] = std::array::from_fn(|i| self.egs[i].next(&self.rates[i]));
            let feedback = 0.5 * env[3] * g[G_FEEDBACK];
            for out in pair {
                let back = [0, 1].map(|k| (self.last[0][k] + self.last[1][k]) * feedback);
                let d = self.operator(3, waves[3], [0, 1].map(|k| g[G_SHIFT + 3] + back[k]));
                self.last = [d, self.last[0]];
                let mut o = [[0.0f32; 2]; 4];
                o[3] = d.map(|y| y * env[3] * g[3]);
                for i in (0..3).rev() {
                    let shift = [0, 1].map(|k| {
                        let from = &paths[i];
                        g[G_SHIFT + i] + o[1][k] * from[1] + o[2][k] * from[2] + o[3][k] * from[3]
                    });
                    o[i] = self.operator(i, waves[i], shift).map(|y| y * env[i] * g[i]);
                }
                let mut x = [0, 1].map(|k| (0..4).map(|i| o[i][k] * heard[i]).sum::<f32>());
                if self.filter.kind > 0 {
                    x = [0, 1].map(|k| self.sides[k].filter(x[k], &self.filter));
                }
                out[0] += x[0] * g[G_SIDE];
                out[1] += x[1] * g[G_SIDE + 1];
            }
        }
    }

    /// The next output of an operator before its envelope, for both sides.
    #[inline(always)]
    fn operator(&mut self, i: usize, wave: usize, shift: [f32; 2]) -> [f32; 2] {
        let (phase, inc) = (self.phase[i], self.inc[i]);
        let y = if wave == 0 {
            [0, 1].map(|k| sine(phase[k] + shift[k]))
        } else {
            [0, 1].map(|k| shape(wave, phase[k] + shift[k], inc[k] + shift[k] - self.shift[i][k]))
        };
        self.shift[i] = shift;
        self.phase[i] = [0, 1].map(|k| {
            let p = phase[k] + inc[k];
            if p >= 1.0 { p - 1.0 } else { p }
        });
        y
    }
}

/// The part of the range of the filter resonance that is used.
pub const MAX_RESO: f32 = 0.9;

impl Side {
    #[inline]
    fn filter(&mut self, x: f32, k: &FilterK) -> f32 {
        match k.kind {
            0 => x,
            1 => self.pole.lp(x, k.pole),
            2 => self.low.run(x, &k.main).0,
            3 => self.pole.lp(self.low.run(x, &k.main).0, k.pole),
            4 => self.high.run(self.low.run(x, &k.main).0, &k.flat).0,
            5 => self.low.run(x, &k.main).2,
            _ => self.low.band(x, &k.main),
        }
    }
}

struct Fm4 {
    sr: f32,
    par: Smooth,
    poly: Poly<V>,
    bpm: f32,
    lfos: [Lfo; 2],
    tick: usize,
    /// The pitch of the latest note, for the glide.
    last: Option<f32>,
    halve: Halve,
    /// Some waves have a mean other than 0.
    dc: [OnePole; 2],
    /// Frames until the filters above are silent after the last voice.
    tail: usize,
}

impl Fm4 {
    fn new(sr: f32) -> Self {
        // The voices differ in their drift.
        let poly = Poly::new(16, |i| V { seed: i as u32 * 1000, ..V::default() });
        Self {
            sr,
            par: Smooth::new(PARAMS),
            poly,
            bpm: 120.0,
            lfos: Default::default(),
            tick: 0,
            last: None,
            halve: Halve::new(),
            dc: Default::default(),
            tail: 0,
        }
    }

    /// Renders up to the next control update at most.
    fn part(&mut self, l: &mut [f32], r: &mut [f32]) {
        let v = &self.par.now;
        let turn = std::array::from_fn(|i| {
            let l = &v[LFOS + 5 * i..];
            let hz = if l[1] > 0.5 { self.bpm / 60.0 / BEATS[(l[1] as usize).min(9)] } else { l[2] };
            hz * CTRL as f32 / self.sr
        });
        if self.tick == 0 {
            self.lfos.iter_mut().zip(turn).for_each(|(l, t)| l.step(t));
        }
        let c = Control { v, sr: self.sr, lfos: self.lfos, turn, frames: CTRL - self.tick };
        let (mods, carriers) = ALGOS[(v[0] as usize).min(ALGOS.len() - 1)];
        let waves = std::array::from_fn(|i| v[OPS + OP_LEN * i] as usize);
        let mut sum = [[0.0; 2]; 2 * CTRL];
        let sum = &mut sum[..2 * l.len()];
        for vo in self.poly.voices.iter_mut().filter(|vo| vo.on) {
            if self.tick == 0 || vo.fresh {
                vo.control(&c);
            }
            if vo.on {
                self.tail = self.sr as usize;
                vo.render(mods, carriers, waves, sum);
            }
        }
        if self.tail == 0 {
            l.fill(0.0);
            r.fill(0.0);
            return;
        }
        self.tail = self.tail.saturating_sub(l.len());
        let k = OnePole::coef(8.0, self.sr);
        for ((l, r), s) in l.iter_mut().zip(r).zip(sum.chunks_exact(2)) {
            let y = self.halve.run([s[0], s[1]]);
            *l = self.dc[0].hp(y[0], k);
            *r = self.dc[1].hp(y[1], k);
        }
    }
}

impl Synth for Fm4 {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.par.set(v, jump);
        let mode = [Mode::Poly, Mode::Mono, Mode::Legato][(v[VOICE] as usize).min(2)];
        if mode != self.poly.mode {
            self.poly.release_all();
            self.poly.mode = mode;
        }
    }
    fn set_tempo(&mut self, bpm: f32) {
        self.bpm = bpm;
    }
    fn note_on(&mut self, pitch: u8, vel: f32) {
        self.poly.note_on(pitch, vel);
        let from = self.last.replace(pitch as f32).unwrap_or(pitch as f32);
        for vo in self.poly.voices.iter_mut().filter(|vo| vo.fresh) {
            vo.pitch = from;
        }
    }
    fn note_off(&mut self, pitch: u8) {
        self.poly.note_off(pitch);
    }
    fn render(&mut self, l: &mut [f32], r: &mut [f32]) {
        let mut at = 0;
        while at < l.len() {
            if self.tick == 0 {
                self.par.step();
            }
            let n = (CTRL - self.tick).min(l.len() - at);
            self.part(&mut l[at..at + n], &mut r[at..at + n]);
            self.tick = (self.tick + n) % CTRL;
            at += n;
        }
    }

    // The envelopes of the operators, the two others, the phases of the LFOs, and the cutoff.
    fn live(&self, out: &mut Report) {
        let v = &self.par.now;
        let latest = self.poly.latest();
        for i in 0..2 {
            let own = latest.filter(|_| v[LFOS + 5 * i + 3] > 0.5);
            out[6 + i] = own.map_or(self.lfos[i], |vo| vo.lfos[i]).phase;
        }
        if let Some(vo) = latest {
            for (o, e) in out.iter_mut().zip(vo.egs.iter().chain(&vo.envs)) {
                *o = e.at();
            }
            if vo.filter.kind > 0 {
                out[8] = vo.cutoff;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::spectrum_with;
    use crate::params::{from_map, with_changes};
    use std::f32::consts::TAU;

    const SR: f32 = 48000.0;
    /// Held at full level, without velocity, detune and key scaling: a plain set of sines, of
    /// which only operator A is heard.
    const PLAIN: &[(&str, f32)] = &[
        ("fm.algorithm", 0.0), ("voice.detune", 0.0), ("voice.level", 1.0),
        ("op_a_env.attack", 0.001), ("op_b_env.attack", 0.001), ("op_c_env.attack", 0.001), ("op_d_env.attack", 0.001),
        ("op_a_env.break", 1.0), ("op_b_env.break", 1.0), ("op_c_env.break", 1.0), ("op_d_env.break", 1.0),
        ("op_b.key_level", 0.0), ("op_d.key_level", 0.0), ("op_b.level", 0.0), ("op_c.level", 0.0), ("op_d.level", 0.0),
        ("op_d.ratio", 5.0),
    ];

    fn synth(changes: &[(&str, f32)]) -> Fm4 {
        let all: Vec<_> = PLAIN.iter().chain(changes).copied().collect();
        assert!(all.iter().all(|c| PARAMS.iter().any(|d| d.is(c.0))));
        let mut s = Fm4::new(SR);
        s.set_params(&with_changes(PARAMS, &all), true);
        s
    }

    fn run(s: &mut Fm4, n: usize) -> [Vec<f32>; 2] {
        let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
        l.chunks_mut(64).zip(r.chunks_mut(64)).for_each(|(l, r)| s.render(l, r));
        [l, r]
    }

    fn note(changes: &[(&str, f32)], pitch: u8, n: usize) -> Vec<f32> {
        let mut s = synth(changes);
        s.note_on(pitch, 1.0);
        let [l, _] = run(&mut s, n);
        l
    }

    /// The magnitudes near the multiples of a frequency, from 0, for the second half of 2^16 frames.
    fn partials(x: &[f32], hz: f32, n: usize) -> Vec<f32> {
        let s = spectrum_with(&x[32768..65536], &[0.42, 0.5, 0.08]);
        (0..n).map(|k| {
            let at = (k as f32 * hz * 32768.0 / SR).round() as usize;
            // The energy is spread by the window by this factor.
            (s[at.saturating_sub(3)..at + 4].iter().map(|x| x * x).sum::<f32>() / 1.7268).sqrt()
        }).collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|x| x * x).sum::<f32>() / x.len() as f32).sqrt()
    }

    #[test]
    fn the_sine_is_accurate() {
        (-3000..3000).map(|i| i as f32 / 1000.0).for_each(|t| assert!((sine(t) - (t * TAU).sin()).abs() < 1e-5, "{t}"));
    }

    #[test]
    fn the_modulation_depth_is_that_of_the_formula() {
        // sin(a + I sin b) with a frequency ratio of 1:4 has the partials J_k(I) at |1 + 4k|.
        let bessel = |n: i32, x: f32| {
            (0..2000).map(|i| (i as f32 + 0.5) / 2000.0 * TAU / 2.0).map(|t| (n as f32 * t - x * t.sin()).cos()).sum::<f32>() / 2000.0
        };
        let hz = pitch_hz(45.0);
        // The greatest depth is that of the hardware: four cycles.
        for amount in [0.25, 1.0, 4.0] {
            let x = note(&[("op_b.ratio", r(4.0)), ("op_b.level", 1.0), ("fm.amount", amount)], 45, 65536);
            let got = partials(&x, hz, 110);
            for k in 0..27 {
                let (up, down) = (bessel(k, amount * TAU).abs(), bessel(k + 1, amount * TAU).abs());
                let scale = 1.6 * 0.42;
                assert!((got[1 + 4 * k as usize] / scale - up).abs() < 0.02, "{amount} {k}: {} {up}", got[1 + 4 * k as usize] / scale);
                assert!((got[3 + 4 * k as usize] / scale - down).abs() < 0.02, "{amount} {k}: {} {down}", got[3 + 4 * k as usize] / scale);
            }
        }
    }

    #[test]
    fn waves_have_their_shapes() {
        for (i, name) in WAVES.iter().enumerate() {
            let at = |t: f32| shape(i, t, 1e-6);
            assert!((0..100).all(|k| at(k as f32 / 100.0 + 0.003).abs() <= 1.001), "{name}");
            // The second half is silent in W3 to W8.
            assert_eq!((2..8).contains(&i), (51..100).all(|k| at(k as f32 / 100.0) == 0.0), "{name}");
        }
        assert!((shape(4, 0.375, 0.0) + 1.0).abs() < 1e-3 && (shape(6, 0.375, 0.0) - 1.0).abs() < 1e-3);
        // The pinched waves are the squares of the others.
        for (a, b) in [(0, 1), (2, 3), (4, 5), (6, 7)] {
            assert!((0..100).map(|k| k as f32 / 100.0).all(|t| (shape(a, t, 0.0).powi(2) - shape(b, t, 0.0).abs()).abs() < 1e-3));
        }
    }

    /// The loudest component that is not a multiple of the frequency, relative to the loudest one.
    fn alias(changes: &[(&str, f32)], pitch: u8) -> f32 {
        let x = note(changes, pitch, 65536);
        let s = spectrum_with(&x[32768..65536], &[0.35875, 0.48829, 0.14128, 0.01168]);
        let step = pitch_hz(pitch as f32) * 32768.0 / SR;
        let top = s.iter().fold(0.0f32, |a, b| a.max(*b));
        // Up to 16 kHz.
        let rest = (30..10922).filter(|i| {
            let k = *i as f32 / step;
            (k - k.round()).abs() * step > 8.0
        });
        20.0 * (rest.map(|i| s[i]).fold(1e-9, f32::max) / top).log10()
    }

    #[test]
    fn high_notes_do_not_alias() {
        let fm: &[(&str, f32)] = &[("op_b.ratio", r(3.0)), ("op_b.level", 0.8)];
        assert!(alias(&[], 96) < -80.0, "sine {}", alias(&[], 96));
        assert!(alias(fm, 84) < -70.0, "fm {}", alias(fm, 84));
        for (wave, limit) in [(1.0, -70.0), (2.0, -50.0), (6.0, -45.0), (7.0, -55.0), (8.0, -40.0), (9.0, -40.0), (10.0, -50.0)] {
            let a = alias(&[("op_a.wave", wave)], 84);
            assert!(a < limit, "{} {a}", WAVES[wave as usize]);
        }
    }

    #[test]
    fn fixed_frequencies_do_not_follow_the_keys() {
        for pitch in [40, 80] {
            let x = note(&[("op_a.ratio", 0.0), ("op_a.offset", 1000.0)], pitch, 65536);
            assert!(partials(&x, 1000.0, 2)[1] > 0.6);
        }
        let x = note(&[("op_a.offset", 100.0)], 69, 65536);
        assert!(partials(&x, 540.0, 2)[1] > 0.6);
        let x = note(&[("op_a.fine", 0.25)], 69, 65536);
        assert!(partials(&x, 550.0, 2)[1] > 0.6);
    }

    #[test]
    fn the_second_decay_has_the_given_slope() {
        let x = note(&[("op_a_env.decay", 0.1), ("op_a_env.break", 0.5), ("op_a_env.fall_db/s", 20.0)], 69, 96000);
        let level = |secs: f32| 20.0 * rms(&x[(secs * SR) as usize..][..4800]).log10();
        assert!((level(0.5) - level(1.5) - 20.0).abs() < 0.2);
        // Without a slope, the level is held.
        let x = note(&[("op_a_env.decay", 0.1), ("op_a_env.break", 0.5)], 69, 96000);
        assert!((rms(&x[24000..28800]) / rms(&x[90000..94800]) - 1.0).abs() < 0.01);
    }

    #[test]
    fn high_keys_can_be_faster() {
        let level = |rate, pitch| rms(&note(&[("op_a_env.break", 0.0), ("op_a_env.key_rate", rate)], pitch, 48000)[43200..]);
        assert!((level(0.0, 84) / level(0.0, 60) - 1.0).abs() < 0.02);
        assert!(level(1.0, 84) < 0.3 * level(1.0, 60));
    }

    #[test]
    fn every_modulation_target_has_an_effect() {
        let base: &[(&str, f32)] = &[
            ("fm.algorithm", 0.0), ("op_b.level", 0.5), ("op_c.level", 0.5), ("op_d.level", 0.5), ("fm.feedback", 0.4),
            ("filter.type", 2.0), ("filter.cutoff", 1500.0), ("filter.reso", 0.5), ("mod_1.depth", 0.6),
        ];
        let play = |source: f32, target: usize| {
            let set = [("mod_1.source", source), ("mod_1.target", target as f32), ("lfo_1.rate", 9.0)];
            note(&[base, &set].concat(), 50, 12000)
        };
        let still = play(0.0, 0);
        for (i, name) in TARGETS.iter().enumerate() {
            let change = play(1.0, i).iter().zip(&still).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            assert!(change > 0.01, "{name}: {change}");
        }
        for (i, name) in SOURCES.iter().enumerate().skip(1) {
            let change = play(i as f32, VOLUME).iter().zip(&still).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            assert!(change > 0.01, "{name}: {change}");
        }
    }

    #[test]
    fn an_lfo_can_follow_the_tempo() {
        // A square with a cycle per beat, which switches the level.
        let set = [
            ("lfo_1.wave", 2.0), ("lfo_1.sync", 3.0), ("lfo_1.start", 1.0),
            ("mod_1.source", 1.0), ("mod_1.target", VOLUME as f32), ("mod_1.depth", 1.0),
        ];
        for bpm in [60.0, 150.0] {
            let mut s = synth(&set);
            s.set_tempo(bpm);
            s.note_on(69, 1.0);
            let [x, _] = run(&mut s, 96000);
            let beat = (SR * 60.0 / bpm) as usize;
            for k in 0..2 {
                assert!(rms(&x[beat * k + beat / 8..][..beat / 4]) > 0.5, "{bpm}");
                assert!(rms(&x[beat * k + beat * 5 / 8..][..beat / 4]) < 0.01, "{bpm}");
            }
        }
    }

    #[test]
    fn notes_glide_in_mono_mode() {
        let mut s = synth(&[("voice.mode", 2.0), ("voice.glide", 0.3)]);
        s.note_on(57, 1.0);
        run(&mut s, 9600);
        s.note_on(69, 1.0);
        run(&mut s, 2400);
        assert!((58.0..68.0).contains(&s.poly.voices[0].pitch));
        run(&mut s, 48000);
        assert!((s.poly.voices[0].pitch - 69.0).abs() < 0.01);
    }

    #[test]
    fn songs_from_before_the_waves_are_converted() {
        let old = [
            ("shape.routing", 2.0), ("shape.bright", 0.5), ("shape.detune", 7.0), ("op_a.ratio", 1.0), ("op_d.ratio", 11.0),
            ("op_b.level", 0.3), ("op_b.decay", 1.0), ("env.sustain", 0.4), ("env.velocity", 0.1), ("trem.depth", 0.5), ("trem.level", 0.6),
        ];
        let mut m = old.iter().map(|(k, v)| (k.to_string(), *v)).collect();
        upgrade(&mut m);
        assert!(m.keys().all(|k| PARAMS.iter().any(|d| d.id() == *k)), "{m:?}");
        let v = from_map(PARAMS, &m);
        let get = |id: &str| v[PARAMS.iter().position(|d| d.is(id)).unwrap()];
        assert_eq!((get("fm.algorithm"), get("fm.amount"), get("voice.detune"), get("voice.level")), (8.0, 1.0, 7.0, 0.6));
        assert_eq!((get("op_a.ratio"), get("op_d.ratio"), get("op_b.level"), get("op_c.velocity")), (r(1.0), r(14.0), 0.3, 0.1));
        assert_eq!((get("op_b_env.break"), get("mod_1.depth")), (0.4, -0.25));
        // Values in the present form are not changed.
        let mut again = m.clone();
        upgrade(&mut again);
        assert_eq!(m, again);
    }

    #[test]
    fn names_and_values_of_the_ratios_agree() {
        assert_eq!(RATIO_NAMES.len(), RATIOS.len());
        RATIO_NAMES.iter().zip(RATIOS).skip(1).for_each(|(n, r)| assert_eq!(n.parse(), Ok(r)));
    }
}
