//! Layered Drum Synth Kit: sixteen pads with one and the same deep engine, so that any sound can
//! be put on any pad.
//!
//! ## Signal path of a pad
//!
//! ```text
//! Tone   sine with feedback, FM and five drum modes ─┐
//! Noise  source ─ burst envelope ─ swept filter ─────┼─ Drive ─ Crush ─ Tone filter ─ Pan ─┬─ mix
//! Click  damped impulse ─────────────────────────────┘                                     └─ room
//! ```
//!
//! The ranges and shapes follow from measurements of many recorded and electronic drums:
//!
//! - **Pitch** falls in two stages. A snap of a few milliseconds is heard as the attack, and a
//!   slower sweep as the punch. Both are exponential in semitones.
//! - **Envelopes** are seldom exponential. The level in decibels is `-60 (t / Decay)^c`; the
//!   `Curve` sets `c`. At 0 it is an exponential decay, above it the sound is held and then drops,
//!   and below it a sharp attack is followed by a long tail.
//! - **Claps** consist of several bursts with irregular distances and levels. The decay starts at
//!   the last one.
//! - **Noise** is different in the two channels, by the amount of `Width`.
//!
//! ## Parameters
//!
//! The table has [`N`] entries for every pad, followed by those of the whole kit. Each group is
//! named after its pad ("Kick Tone"), so the sound pane shows one pad at a time.

use super::cymbal::{self, Cymbal};
use super::{Info, Pad, Synth};
use crate::dsp::{OnePole, Ring, Rng, Svf, SvfK, blep, sin1, tanh, wrap};
use crate::graph::{Graph, Handle, View};
use crate::live::{Live, Report};
use crate::params::{Curve::*, Defs, ParamDef, Smooth, Unit, choice, p, pct, secs};

// The parameters of a pad, in table order.
const T_LEVEL: usize = 0;
const TUNE: usize = 1;
const SWEEP: usize = 2;
const FALL: usize = 3;
const SNAP: usize = 4;
const SHAPE: usize = 5;
const MODES: usize = 6;
const MATERIAL: usize = 7;
const FM: usize = 8;
const FM_RATIO: usize = 9;
const T_DECAY: usize = 10;
const T_CURVE: usize = 11;
const N_LEVEL: usize = 12;
const SOURCE: usize = 13;
const N_PITCH: usize = 14;
const FILTER: usize = 15;
const N_HZ: usize = 16;
const RESO: usize = 17;
const N_SWEEP: usize = 18;
const ATTACK: usize = 19;
const N_DECAY: usize = 20;
const N_CURVE: usize = 21;
const BURSTS: usize = 22;
const SPREAD: usize = 23;
const C_LEVEL: usize = 24;
const C_HZ: usize = 25;
const DRIVE: usize = 26;
const TONE: usize = 27;
const CRUSH: usize = 28;
const ROOM: usize = 29;
const WIDTH: usize = 30;
const PAN: usize = 31;
const DYNAMICS: usize = 32;
const CHOKE: usize = 33;
const LEVEL: usize = 34;
/// Parameters per pad.
const N: usize = 35;

const fn bi(group: &'static str, name: &'static str, unit: Unit, max: f32) -> ParamDef {
    p(group, name, -max, max, 0.0, Lin, unit)
}

/// The table of one pad. The groups and defaults are replaced for each pad.
const PAD: [ParamDef; N] = [
    pct("Tone", "Level", 0.0),
    p("Tone", "Tune", 20.0, 4000.0, 200.0, Exp, Unit::Hz),
    p("Tone", "Sweep", 0.0, 60.0, 0.0, Lin, Unit::Semi),
    secs("Tone", "Fall", 0.003, 0.5, 0.04),
    p("Tone", "Snap", 0.0, 60.0, 0.0, Lin, Unit::Semi),
    pct("Tone", "Shape", 0.0),
    pct("Tone", "Modes", 0.0),
    choice("Tone", "Material", &["Skin", "Shell", "Wood", "Metal", "Harmonic"], 0),
    pct("Tone", "FM", 0.0),
    p("Tone", "FM Ratio", 0.25, 12.0, 1.5, Exp, Unit::None),
    secs("Tone", "Decay", 0.01, 8.0, 0.3),
    bi("Tone", "Curve", Unit::Pct, 1.0),
    pct("Noise", "Level", 0.0),
    choice("Noise", "Source", &["White", "Metal", "Crash", "Dust", "Digital", "Ride", "Hats"], 0),
    p("Noise", "Pitch", 0.25, 4.0, 1.0, Exp, Unit::None),
    choice("Noise", "Filter", &["Low", "Band", "High"], 2),
    p("Noise", "Freq", 80.0, 16000.0, 5000.0, Exp, Unit::Hz),
    pct("Noise", "Reso", 0.1),
    p("Noise", "Sweep", -48.0, 48.0, 0.0, Lin, Unit::Semi),
    p("Noise", "Attack", 0.0, 1.0, 0.0, Cube, Unit::Sec),
    secs("Noise", "Decay", 0.01, 8.0, 0.1),
    bi("Noise", "Curve", Unit::Pct, 1.0),
    p("Noise", "Bursts", 1.0, 8.0, 1.0, Int, Unit::None),
    secs("Noise", "Spread", 0.003, 0.06, 0.01),
    pct("Click", "Level", 0.0),
    p("Click", "Freq", 200.0, 12000.0, 2500.0, Exp, Unit::Hz),
    pct("Out", "Drive", 0.0),
    bi("Out", "Tone", Unit::Pct, 1.0),
    pct("Out", "Crush", 0.0),
    pct("Out", "Room", 0.0),
    pct("Out", "Width", 0.5),
    bi("Out", "Pan", Unit::Pan, 1.0),
    pct("Out", "Dynamics", 0.7),
    choice("Out", "Choke", &["Off", "A", "B", "C"], 0),
    pct("Out", "Level", 0.7),
];

// The parameters of the kit follow those of the pads.
const VARY: usize = 0;
const GLUE: usize = 1;
const K_DRIVE: usize = 2;
const K_LEVEL: usize = 3;
const R_SIZE: usize = 4;
const R_DECAY: usize = 5;
const R_TONE: usize = 6;
const KIT: [ParamDef; 7] = [
    pct("Kit", "Vary", 0.15),
    pct("Kit", "Glue", 0.2),
    pct("Kit", "Drive", 0.1),
    pct("Kit", "Level", 0.7),
    pct("Room", "Size", 0.4),
    secs("Room", "Decay", 0.1, 4.0, 0.6),
    p("Room", "Tone", 500.0, 16000.0, 5000.0, Exp, Unit::Hz),
];

macro_rules! pads {
    ($($name:literal $pitch:literal $($v:literal)*;)*) => {
        const PADS: usize = [$($pitch),*].len();
        const PAD_LIST: [Pad; PADS] = [$(Pad { pitch: $pitch, name: $name }),*];
        const GROUPS: [[&str; 4]; PADS] =
            [$([concat!($name, " Tone"), concat!($name, " Noise"), concat!($name, " Click"), concat!($name, " Out")]),*];
        const DEFAULTS: [[f32; N]; PADS] = [$([$($v),*]),*];
    };
}

// Defaults of the pads, which are the first preset, in rows of Tone, Noise, Click and Out.
pads! {
    "Kick" 36
        1.0 50.0 24.0 0.042 22.0 0.05 0.0 0.0 0.0 1.5 0.42 0.45
        0.12 0.0 1.0 0.0 2500.0 0.1 0.0 0.0 0.03 0.0 1.0 0.01
        0.25 2600.0
        0.15 0.0 0.0 0.0 0.2 0.0 0.6 0.0 0.939;
    "Sub" 35
        1.0 43.0 18.0 0.03 12.0 0.12 0.0 0.0 0.0 1.5 1.6 0.35
        0.0 0.0 1.0 0.0 1000.0 0.1 0.0 0.0 0.05 0.0 1.0 0.01
        0.12 1500.0
        0.3 0.0 0.0 0.0 0.0 0.0 0.5 0.0 0.819;
    "Rim" 37
        0.8 480.0 5.0 0.004 0.0 0.1 0.7 2.0 0.0 1.5 0.07 0.0
        0.35 0.0 1.0 1.0 3200.0 0.3 0.0 0.0 0.05 0.0 1.0 0.01
        0.5 2200.0
        0.2 0.0 0.0 0.1 0.4 0.2 0.7 0.0 0.7;
    "Snare" 38
        0.65 188.0 9.0 0.012 7.0 0.05 0.45 1.0 0.0 1.5 0.2 0.1
        0.75 0.0 1.0 1.0 2500.0 0.1 6.0 0.0 0.27 0.25 1.0 0.01
        0.35 2000.0
        0.2 -0.2 0.0 0.12 0.45 0.0 0.8 0.0 0.784;
    "Slap" 40
        0.4 250.0 12.0 0.01 8.0 0.0 0.3 1.0 0.0 1.5 0.11 0.1
        0.85 0.0 1.0 1.0 2700.0 0.25 7.0 0.0 0.16 0.35 2.0 0.006
        0.5 3500.0
        0.25 -0.15 0.0 0.2 0.6 0.1 0.7 0.0 0.7;
    "Clap" 39
        0.0 400.0 0.0 0.01 0.0 0.0 0.0 0.0 0.0 1.5 0.1 0.0
        1.0 0.0 1.0 1.0 1300.0 0.32 2.0 0.0 0.24 0.0 5.0 0.0095
        0.0 2000.0
        0.25 -0.25 0.0 0.18 0.65 -0.08 0.6 0.0 0.8;
    "Hat" 42
        0.0 400.0 0.0 0.01 0.0 0.0 0.0 0.0 0.0 1.5 0.05 0.0
        0.8 6.0 1.0 2.0 700.0 0.0 0.0 0.0 0.16 0.0 1.0 0.01
        0.15 9000.0
        0.0 0.0 0.0 0.02 0.4 0.18 0.8 2.0 0.548;
    "Pedal" 44
        0.0 400.0 0.0 0.01 0.0 0.0 0.0 0.0 0.0 1.5 0.05 0.0
        0.8 6.0 0.88 2.0 500.0 0.0 0.0 0.004 0.15 0.15 1.0 0.01
        0.0 6000.0
        0.0 0.0 0.0 0.04 0.4 0.18 0.8 2.0 0.484;
    "Open" 46
        0.0 400.0 0.0 0.01 0.0 0.0 0.0 0.0 0.0 1.5 0.05 0.0
        0.8 6.0 1.0 2.0 500.0 0.0 0.0 0.0 0.7 0.0 1.0 0.01
        0.12 9000.0
        0.0 0.0 0.0 0.05 0.55 0.18 0.7 2.0 0.474;
    "Shaker" 70
        0.0 400.0 0.0 0.01 0.0 0.0 0.0 0.0 0.0 1.5 0.05 0.0
        0.9 0.0 1.0 1.0 6800.0 0.35 0.0 0.018 0.09 0.1 1.0 0.01
        0.0 6000.0
        0.0 -0.08 0.0 0.08 0.4 -0.35 0.8 0.0 0.657;
    "Bell" 56
        0.8 562.0 0.0 0.01 0.0 0.45 0.8 3.0 0.0 1.5 0.45 -0.35
        0.0 0.0 1.0 1.0 3000.0 0.3 0.0 0.0 0.05 0.0 1.0 0.01
        0.3 3000.0
        0.35 0.2 0.0 0.08 0.3 0.35 0.7 0.0 0.6;
    "Tom lo" 41
        0.9 82.0 9.0 0.05 9.0 0.0 0.3 0.0 0.0 1.5 0.5 0.15
        0.15 0.0 1.0 0.0 1800.0 0.1 -10.0 0.0 0.12 0.0 1.0 0.01
        0.25 1800.0
        0.15 0.0 0.0 0.12 0.4 -0.4 0.8 0.0 0.855;
    "Tom mid" 45
        0.9 118.0 9.0 0.045 9.0 0.0 0.3 0.0 0.0 1.5 0.42 0.15
        0.15 0.0 1.0 0.0 2200.0 0.1 -10.0 0.0 0.11 0.0 1.0 0.01
        0.25 2000.0
        0.15 0.0 0.0 0.12 0.4 0.0 0.8 0.0 0.776;
    "Tom hi" 48
        0.9 165.0 9.0 0.04 9.0 0.0 0.3 0.0 0.0 1.5 0.35 0.15
        0.15 0.0 1.0 0.0 2600.0 0.1 -10.0 0.0 0.1 0.0 1.0 0.01
        0.25 2300.0
        0.15 0.0 0.0 0.12 0.4 0.38 0.8 0.0 0.828;
    "Ride" 51
        0.0 510.0 0.0 0.01 0.0 0.0 0.9 3.0 0.0 1.5 1.4 -0.2
        0.8 5.0 1.0 2.0 300.0 0.0 0.0 0.0 2.6 -0.15 1.0 0.01
        0.25 4500.0
        0.0 0.0 0.0 0.05 0.6 0.3 0.8 0.0 0.43;
    "Crash" 49
        0.0 400.0 0.0 0.01 0.0 0.0 0.0 0.0 0.0 1.5 0.5 0.0
        0.9 2.0 1.0 2.0 200.0 0.0 0.0 0.0 3.2 -0.05 1.0 0.01
        0.1 3000.0
        0.0 0.0 0.0 0.1 0.8 -0.25 0.7 0.0 0.62;
}

const TOTAL: usize = PADS * N + KIT.len();

const TABLE: [ParamDef; TOTAL] = {
    let mut out = [KIT[0]; TOTAL];
    let mut i = 0;
    while i < PADS * N {
        let (pad, k) = (i / N, i % N);
        let group = if k < N_LEVEL { 0 } else if k < C_LEVEL { 1 } else if k < DRIVE { 2 } else { 3 };
        out[i] = PAD[k];
        out[i].group = GROUPS[pad][group];
        out[i].def = DEFAULTS[pad][k];
        i += 1;
    }
    while i < TOTAL {
        out[i] = KIT[i - PADS * N];
        i += 1;
    }
    out
};
static PARAMS: [ParamDef; TOTAL] = TABLE;

pub static INFO: Info = Info {
    name: "Layered Drum Synth Kit",
    params: &PARAMS as Defs,
    presets: super::layered_drum_presets::PRESETS,
    pads: &PAD_LIST,
    tabs: &[],
    mods: None,
    shapes: &[],
    home: 36,
    graphs: GRAPHS,
    make: |sr| Box::new(Kit::new(sr)),
};

/// The time at a position of a time graph: 3 ms to 8 s on a logarithmic scale.
fn time(x: f32) -> f32 {
    0.003 * (8.0f32 / 0.003).powf(x)
}
fn time_at(t: f32) -> f32 {
    ((t / 0.003).ln() / (8.0f32 / 0.003).ln()).clamp(0.0, 1.0)
}

/// Height in a level graph, which covers 48 dB.
fn height(level: f32) -> f32 {
    1.0 + 20.0 * level.max(1e-6).log10() / 48.0
}

/// The level at the given fraction of the decay time, where the handle for the curve is placed.
const BEND: f32 = 0.45;

/// The level of the noise over time. The bursts are drawn at equal distances.
fn noise_level(v: &View, x: f32) -> f32 {
    let [attack, decay, c, bursts, spread] = [ATTACK, N_DECAY, N_CURVE, BURSTS, SPREAD].map(|i| v[i - N_LEVEL]);
    let (t, start) = (time(x), (bursts - 1.0) * spread);
    let level = if t < start {
        (-2.2 * (t % spread) / spread).exp()
    } else if t - start < attack {
        ((t - start) / attack).powi(2)
    } else {
        env((t - start - attack) / decay, curve(c))
    };
    height(level * v[0])
}

/// The response of the noise filter from 80 Hz to 16 kHz.
fn response(v: &View, x: f32) -> f32 {
    let w = 200f32.powf(x) * 80.0 / v[N_HZ - N_LEVEL];
    let k = 2.0 - 1.96 * (v[RESO - N_LEVEL] * 0.96).sqrt();
    let a = 1.0 / ((1.0 - w * w).powi(2) + (k * w).powi(2)).sqrt();
    let a = a * match v[FILTER - N_LEVEL] as usize {
        0 => 1.0,
        1 => w,
        _ => w * w,
    };
    0.6 + a.max(1e-6).log10() * 0.4
}

/// The line at the time since the hit of the selected pad.
fn since_hit(_: &View, l: &Live, line: &mut dyn FnMut(f32)) {
    if let Some(t) = l.get(l.pad) {
        line(time_at(t).clamp(0.0, 1.0));
    }
}

const GRAPHS: &[Graph] = &[
    // Pitch over time, from 20 Hz to 8 kHz.
    Graph::new(
        "Tone",
        |v, x| {
            let t = time(x) - 0.003;
            let semis = v[SWEEP] * (-t / v[FALL]).exp() + v[SNAP] * (-t / 0.004).exp();
            (v[TUNE] * (semis / 12.0).exp2() / 20.0).ln() / 400f32.ln()
        },
        &[
            Handle::new(None, Some("Tune"), |v| (0.92, (v[TUNE] / 20.0).ln() / 400f32.ln())),
            Handle::new(Some("Fall"), Some("Sweep"), |v| {
                let y = (v[TUNE] / 20.0).ln() + v[SWEEP] / 12.0 * 2f32.ln() * (-1.0f32).exp();
                (time_at(v[FALL] + 0.003), y / 400f32.ln())
            }),
            Handle::new(None, Some("Snap"), |v| {
                (0.0, ((v[TUNE] / 20.0).ln() + (v[SWEEP] + v[SNAP]) / 12.0 * 2f32.ln()) / 400f32.ln())
            }),
        ],
    )
    .now(since_hit),
    // Level over time.
    Graph::new(
        "Tone",
        |v, x| height(v[T_LEVEL] * env(time(x) / v[T_DECAY], curve(v[T_CURVE]))),
        &[
            Handle::new(Some("Decay"), Some("Curve"), |v| {
                let level = v[T_LEVEL] * env(BEND, curve(v[T_CURVE]));
                (time_at(BEND * v[T_DECAY]), height(level))
            }),
            Handle::new(None, Some("Level"), |v| (0.0, height(v[T_LEVEL]))),
        ],
    )
    .now(since_hit),
    Graph::new(
        "Noise",
        noise_level,
        &[
            Handle::new(Some("Decay"), Some("Curve"), |v| {
                let start = (v[BURSTS - N_LEVEL] - 1.0) * v[SPREAD - N_LEVEL] + v[ATTACK - N_LEVEL];
                let level = v[0] * env(BEND, curve(v[N_CURVE - N_LEVEL]));
                (time_at(start + BEND * v[N_DECAY - N_LEVEL]), height(level))
            }),
            Handle::new(None, Some("Level"), |v| (0.0, height(v[0]))),
        ],
    )
    .now(since_hit),
    Graph::new(
        "Noise",
        response,
        &[Handle::new(Some("Freq"), Some("Reso"), |v| {
            let x = (v[N_HZ - N_LEVEL] / 80.0).ln() / 200f32.ln();
            (x, response(v, x))
        })],
    ),
    // Output over input of the drive.
    Graph::new(
        "Out",
        |v, x| {
            let d = v[0];
            let g = 10f32.powf(d * 1.9);
            let x = x * 2.0 - 1.0;
            let wet = (d * 10.0).min(1.0);
            let y = (tanh(x * g + 0.2 * d) - tanh(0.2 * d)) * 0.75 / tanh(g * 0.75);
            0.5 + (x + (y - x) * wet) * 0.45
        },
        &[Handle::new(None, Some("Drive"), |v| (0.75, 0.6 + v[0] * 0.35))],
    ),
    Graph::new(
        "Out",
        |v, x| {
            // The tone filter from 20 Hz to 18 kHz.
            let (hz, tone) = (20.0 * 900f32.powf(x), v[TONE - DRIVE]);
            let w = if tone < 0.0 { hz / (18000.0 * (6.0 * tone).exp2()) } else { 20.0 * (8.6 * tone).exp2() / hz };
            0.75 - (1.0 + w.powi(4)).log10() * 0.25
        },
        &[Handle::new(Some("Tone"), None, |v| {
            let tone = v[TONE - DRIVE];
            (if tone < 0.0 { 1.0 + tone * 0.61 } else { tone * 0.88 }, 0.67)
        })
        // Between the slopes of both sides.
        .span(1.45, 1.0)],
    ),
];

/// Frequency ratios of the modes over the fundamental.
const RATIOS: [[f32; 5]; 5] = [
    [1.59, 2.14, 2.30, 2.65, 2.92],
    [1.47, 1.83, 2.41, 3.05, 3.85],
    [2.76, 4.10, 5.40, 7.20, 8.93],
    [1.504, 2.02, 2.74, 3.76, 5.43],
    [2.0, 3.0, 4.0, 5.0, 6.0],
];
/// Square frequencies of the metallic source, as in analog drum machines.
const METAL: [f32; 6] = [205.3, 304.4, 369.6, 522.7, 540.0, 800.0];

/// The cymbal of a noise source.
fn cymbal(source: f32) -> Option<cymbal::Metal> {
    match source as usize {
        2 => Some(cymbal::Metal::Crash),
        5 => Some(cymbal::Metal::Ride),
        6 => Some(cymbal::Metal::Hats),
        _ => None,
    }
}

/// Frames between computations of the envelopes and coefficients of a pad.
const CTRL: u32 = 16;

/// Envelope with the exponent `c`: -60 dB at `t = 1`, and exactly 0 from about -80 dB on.
fn env(t: f32, c: f32) -> f32 {
    if t <= 0.0 {
        return 1.0;
    }
    (((-6.9078 * t.powf(c)).exp() - 1e-4) * 1.0001).max(0.0)
}

fn curve(v: f32) -> f32 {
    (v * if v > 0.0 { 2.0 } else { 1.3 }).exp2()
}

/// A value that is computed at control rate and interpolated in between.
#[derive(Clone, Copy, Default)]
struct Ramp {
    v: f32,
    step: f32,
}

impl Ramp {
    fn to(&mut self, v: f32, jump: bool) {
        if jump {
            self.v = v;
        }
        self.step = (v - self.v) / CTRL as f32;
    }
    #[inline]
    fn next(&mut self) -> f32 {
        self.v += self.step;
        self.v
    }
}

#[derive(Clone)]
struct Voice {
    on: bool,
    /// Frames since the hit.
    n: u32,
    vel: f32,
    rng: Rng,
    /// Random deviations of pitch, decay and brightness of this hit, from -1 to 1.
    vary: [f32; 3],
    phase: f32,
    fed: [f32; 2],
    mode_phase: [f32; 5],
    fm_phase: f32,
    metal: [f32; 6],
    cymbal: Box<Cymbal>,
    held: [f32; 2],
    hold: f32,
    /// Bursts that are still to come, the frame of the next one, and the level of the current one.
    bursts: u32,
    next: u32,
    burst: f32,
    /// The frame of the last burst, from which the noise decays.
    from: u32,
    filter: [Svf; 2],
    tilt: [Svf; 2],
    crushed: [f32; 2],
    crush: f32,
    // Ramps and coefficients.
    dt: Ramp,
    tone: Ramp,
    modes: [Ramp; 5],
    fm: Ramp,
    noise: Ramp,
    filter_k: SvfK,
    tilt_k: SvfK,
    /// The rest of the previous hit is faded out after a retrigger, which prevents a click.
    last: [f32; 2],
    ghost: [f32; 2],
}

impl Voice {
    fn new(seed: u32) -> Self {
        Self {
            on: false,
            n: 0,
            vel: 0.0,
            rng: Rng::new(seed),
            vary: [0.0; 3],
            phase: 0.0,
            fed: [0.0; 2],
            mode_phase: [0.0; 5],
            fm_phase: 0.0,
            metal: [0.0, 0.31, 0.72, 0.18, 0.53, 0.87],
            cymbal: Cymbal::new(),
            held: [0.0; 2],
            hold: 0.0,
            bursts: 0,
            next: 0,
            burst: 0.0,
            from: 0,
            filter: Default::default(),
            tilt: Default::default(),
            crushed: [0.0; 2],
            crush: 1.0,
            dt: Ramp::default(),
            tone: Ramp::default(),
            modes: [Ramp::default(); 5],
            fm: Ramp::default(),
            noise: Ramp::default(),
            filter_k: SvfK::default(),
            tilt_k: SvfK::default(),
            last: [0.0; 2],
            ghost: [0.0; 2],
        }
    }

    fn stop(&mut self) {
        self.on = false;
        for c in 0..2 {
            self.ghost[c] += self.last[c];
            self.last[c] = 0.0;
        }
    }

    fn hit(&mut self, vel: f32, bursts: u32, v: &[f32], sr: f32) {
        let ringing = self.on;
        let mut fresh = true;
        if let Some(metal) = cymbal(v[SOURCE]).filter(|_| v[N_LEVEL] > 0.0) {
            // The rest of the previous hit continues at its level, whatever the new velocity is.
            let gain = |vel: f32| loudness(v, vel) * (1.0 - 0.3 * v[DYNAMICS] * (1.0 - vel));
            let keep = if ringing { self.noise.v * gain(self.vel) / gain(vel) } else { 0.0 };
            self.cymbal.hit(metal, &cymbal::Hit {
                pitch: v[N_PITCH],
                decay: v[N_DECAY],
                outer: v[N_DECAY],
                force: 1.0 - v[DYNAMICS] * (1.0 - vel),
                keep,
            }, sr);
            // It must not be heard twice.
            self.last = [0.0; 2];
            fresh = !ringing;
        }
        self.stop();
        self.on = true;
        self.n = 0;
        self.vel = vel;
        self.vary = std::array::from_fn(|_| self.rng.bi());
        self.phase = 0.0;
        self.fed = [0.0; 2];
        self.mode_phase = [0.0; 5];
        self.fm_phase = 0.0;
        self.hold = 1.0;
        self.crush = 1.0;
        self.bursts = bursts;
        self.next = 0;
        self.burst = 0.0;
        self.from = 0;
        if fresh {
            self.filter = Default::default();
            self.tilt = Default::default();
        }
    }

    /// Directs the ramps at the values of the frame `end`. Returns false when the sound has ended.
    fn control(&mut self, end: u32, v: &[f32], vary: f32, sr: f32) -> bool {
        let jump = end == 0;
        let t = |n: u32| n as f32 / sr;
        let soft = v[DYNAMICS] * (1.0 - self.vel);
        let stretch = (self.vary[1] * vary * 0.4).exp2();

        let at = t(end);
        let semis = v[SWEEP] * (-at / v[FALL]).exp()
            + v[SNAP] * (1.0 - 0.5 * soft) * (-at / 0.004).exp()
            + self.vary[0] * vary * 0.8;
        let hz = v[TUNE] * (semis / 12.0).exp2();
        self.dt.to((hz / sr).min(0.4), jump);
        let decay = v[T_DECAY] * stretch;
        let c = curve(v[T_CURVE]);
        let e = env(at / decay, c);
        self.tone.to(e * v[T_LEVEL] * (1.0 - 0.35 * v[MODES]), jump);
        let ratios = &RATIOS[v[MATERIAL] as usize];
        for (k, m) in self.modes.iter_mut().enumerate() {
            let audible = hz * ratios[k] < 0.42 * sr;
            // Higher modes are shorter and softer.
            let level = v[MODES] * v[T_LEVEL] * [0.62, 0.45, 0.34, 0.26, 0.2][k];
            m.to(if audible { level * env(at * ratios[k].sqrt() / decay, c) } else { 0.0 }, jump);
        }
        let depth = v[FM] * v[FM] * 1.6 * (1.0 - 0.6 * soft);
        self.fm.to(depth * env(at * 2.0 / decay, 1.0), jump);

        let mut n = 0.0;
        let attack = v[ATTACK];
        let since = t(end.saturating_sub(self.from));
        if self.bursts == 0 {
            let rise = if since < attack { since / attack } else { 1.0 };
            n = rise * rise * env((since - attack).max(0.0) / (v[N_DECAY] * stretch), curve(v[N_CURVE]));
        }
        self.noise.to(n, jump);
        let swept = v[N_SWEEP] * (-since * 5.0 / v[N_DECAY]).exp() + (self.vary[2] * vary - soft) * 5.0;
        let hz = (v[N_HZ] * (swept / 12.0).exp2()).clamp(40.0, 18000.0);
        self.filter_k = SvfK::new(hz, v[RESO] * 0.96, sr);
        let hz = if v[TONE] < 0.0 { 18000.0 * (6.0 * v[TONE]).exp2() } else { 20.0 * (8.6 * v[TONE]).exp2() };
        self.tilt_k = SvfK::new(hz, 0.12, sr);
        e > 0.0 && v[T_LEVEL] > 0.0 || n > 0.0 && v[N_LEVEL] > 0.0 || self.bursts > 0 || at < 0.03 || since < attack
    }

    fn source(&mut self, v: &[f32], sr: f32) -> (f32, f32) {
        let pitch = v[N_PITCH];
        match v[SOURCE] as usize {
            0 => (self.rng.bi(), self.rng.bi()),
            1 => {
                let mut s = [0.0; 6];
                for ((s, ph), hz) in s.iter_mut().zip(&mut self.metal).zip(METAL) {
                    let dt = hz * pitch / sr;
                    *ph = wrap(*ph + dt);
                    *s = if *ph < 0.5 { 1.0 } else { -1.0 } + blep(*ph, dt) - blep(wrap(*ph + 0.5), dt);
                }
                let (a, b, k) = (s[0] + s[2] + s[4], s[1] + s[3] + s[5], 0.24);
                let (n, m) = (self.rng.bi() * 0.3, self.rng.bi() * 0.3);
                ((a + b) * k + n, (a - b) * k + m)
            }
            3 => {
                let mut dust = || if self.rng.uni() < 1500.0 * pitch / sr { self.rng.bi() * 3.0 } else { 0.0 };
                (dust(), dust())
            }
            2 | 5 | 6 => self.cymbal.next(&mut self.rng).into(),
            _ => {
                self.hold += 6000.0 * pitch / sr;
                if self.hold >= 1.0 {
                    self.hold -= 1.0;
                    self.held = [self.rng.bi().signum() * 0.7, self.rng.bi().signum() * 0.7];
                }
                (self.held[0], self.held[1])
            }
        }
    }

    #[inline]
    fn next(&mut self, v: &[f32], vary: f32, sr: f32) -> [f32; 2] {
        if self.n.is_multiple_of(CTRL) {
            if self.n == 0 {
                self.control(0, v, vary, sr);
            }
            if !self.control(self.n + CTRL, v, vary, sr) {
                self.on = false;
                self.last = [0.0; 2];
                return [0.0; 2];
            }
        }
        let soft = v[DYNAMICS] * (1.0 - self.vel);
        let mut x = 0.0;

        let dt = self.dt.next();
        let (tone, fm) = (self.tone.next(), self.fm.next());
        if v[T_LEVEL] > 0.0 {
            let mut bend = 0.0;
            if fm > 1e-4 {
                self.fm_phase = wrap(self.fm_phase + dt * v[FM_RATIO]);
                bend = sin1(self.fm_phase) * fm;
            }
            self.phase = wrap(self.phase + dt);
            // Feedback adds even and odd harmonics, up to a sawtooth.
            let s = sin1(self.phase + bend + (self.fed[0] + self.fed[1]) * 0.1 * v[SHAPE]);
            self.fed = [s, self.fed[0]];
            x += s * tone;
            if v[MODES] > 0.0 {
                let ratios = &RATIOS[v[MATERIAL] as usize];
                for ((m, ph), ratio) in self.modes.iter_mut().zip(&mut self.mode_phase).zip(ratios) {
                    *ph = wrap(*ph + dt * ratio);
                    x += sin1(*ph + bend) * m.next();
                }
            }
        }

        if v[C_LEVEL] > 0.0 && self.n < 2400 {
            let t = self.n as f32 / sr;
            let hz = v[C_HZ];
            let ring = sin1(t * hz + 0.25) * (-t * hz * 0.9).exp();
            let puff = self.rng.bi() * (-t * 900.0).exp() * 0.5;
            x += (ring + puff) * v[C_LEVEL] * (1.0 - 0.6 * soft);
        }
        let mut out = [x; 2];

        let tail = self.noise.next();
        if v[N_LEVEL] > 0.0 {
            if self.bursts > 0 && self.n >= self.next {
                self.bursts -= 1;
                self.burst = 0.6 + 0.4 * self.rng.uni();
                self.next = self.n + (v[SPREAD] * (0.65 + 0.7 * self.rng.uni()) * sr) as u32;
                if self.bursts == 0 {
                    // The decay starts here; the ramp is restarted at full level.
                    self.from = self.n;
                    self.noise = Ramp { v: if v[ATTACK] > 0.0 { 0.0 } else { 1.0 }, step: 0.0 };
                    self.burst = 0.0;
                }
            }
            self.burst *= 1.0 - (2.2 / (v[SPREAD] * sr)).min(0.5);
            let gain = tail.max(self.burst) * v[N_LEVEL] * (1.0 - 0.3 * soft);
            let (a, b) = self.source(v, sr);
            let wide = v[WIDTH];
            let (mid, side) = ((a + b) * 0.5, (a - b) * 0.5);
            let mid = mid * (2.0 - wide).sqrt();
            for (c, s) in [mid + side * wide, mid - side * wide].into_iter().enumerate() {
                let (low, band, high) = self.filter[c].run(s, &self.filter_k);
                out[c] += gain * match v[FILTER] as usize {
                    0 => low * (6000.0 / v[N_HZ]).sqrt().clamp(1.0, 5.0),
                    1 => band * (9000.0 / v[N_HZ]).sqrt().clamp(1.2, 5.0),
                    _ => high * 1.3,
                };
            }
        }

        if v[DRIVE] > 0.0 {
            let g = 10f32.powf(v[DRIVE] * 1.9);
            let wet = (v[DRIVE] * 10.0).min(1.0);
            // A small offset adds even harmonics.
            let o = 0.2 * v[DRIVE];
            let back = 0.75 / tanh(g * 0.75);
            for x in &mut out {
                *x += ((tanh(*x * g + o) - tanh(o)) * back - *x) * wet;
            }
        }
        if v[CRUSH] > 0.0 {
            self.crush += 1.0 / (1.0 + v[CRUSH] * v[CRUSH] * 22.0) * (48000.0 / sr).min(1.0);
            if self.crush >= 1.0 {
                self.crush -= 1.0;
                let steps = (12.0 - 9.0 * v[CRUSH]).exp2();
                self.crushed = out.map(|x| (x * steps).round() / steps);
            }
            out = self.crushed;
        }
        if v[TONE].abs() > 0.01 {
            for (x, f) in out.iter_mut().zip(&mut self.tilt) {
                let (low, _, high) = f.run(*x, &self.tilt_k);
                *x = if v[TONE] < 0.0 { low } else { high };
            }
        }
        self.n += 1;
        let gain = v[LEVEL] * v[LEVEL] * loudness(v, self.vel) * (1.0 + 0.15 * vary * self.vary[1]);
        let pan = v[PAN];
        self.last = [out[0] * gain * (1.0 - pan.max(0.0)), out[1] * gain * (1.0 + pan.min(0.0))];
        self.last
    }
}

/// The gain of a velocity.
fn loudness(v: &[f32], vel: f32) -> f32 {
    1.0 - v[DYNAMICS] * (1.0 - (0.1 + 0.9 * vel * vel))
}

/// A small room: two diffusers per channel and four delay lines with feedback.
struct Room {
    ap: [[Ring; 2]; 2],
    line: [Ring; 4],
    damp: [OnePole; 4],
    cut: [OnePole; 2],
    /// Frames for which the tail can still be heard.
    left: u32,
}

const LINES: [f32; 4] = [0.0297, 0.0371, 0.0411, 0.0437];

impl Room {
    fn new(sr: f32) -> Self {
        let ring = |s: f32| Ring::new((s * sr) as usize + 8);
        Self {
            ap: std::array::from_fn(|_| [ring(0.012), ring(0.008)]),
            line: std::array::from_fn(|_| ring(0.1)),
            damp: Default::default(),
            cut: Default::default(),
            left: 0,
        }
    }

    #[inline]
    fn next(&mut self, x: [f32; 2], scale: f32, fb: &[f32; 4], damp: f32, sr: f32) -> [f32; 2] {
        let mut input = x;
        for (c, (x, ap)) in input.iter_mut().zip(&mut self.ap).enumerate() {
            for (k, ring) in ap.iter_mut().enumerate() {
                let d = ([[0.0047, 0.0031], [0.0053, 0.0027]][c][k] * sr) as usize;
                let z = ring.tap(d);
                let y = z - 0.6 * *x;
                ring.push(*x + 0.6 * y);
                *x = y;
            }
        }
        let mut o = [0.0; 4];
        for i in 0..4 {
            o[i] = self.damp[i].lp(self.line[i].read(LINES[i] * scale * sr), damp) * fb[i];
        }
        let half = (o[0] + o[1] + o[2] + o[3]) * 0.5;
        for i in 0..4 {
            self.line[i].push(input[i % 2] * if i < 2 { 1.0 } else { -1.0 } + o[i] - half);
        }
        let k = OnePole::coef(120.0, sr);
        [self.cut[0].hp(o[0] - o[2] + input[0] * 0.3, k), self.cut[1].hp(o[1] - o[3] + input[1] * 0.3, k)]
    }
}

struct Kit {
    sr: f32,
    par: Smooth,
    voices: Vec<Voice>,
    room: Room,
    room_scale: Ramp,
    room_fb: [f32; 4],
    room_damp: f32,
    level: f32,
    dc: [OnePole; 2],
    tick: u32,
}

impl Kit {
    fn new(sr: f32) -> Self {
        Self {
            sr,
            par: Smooth::new(INFO.params),
            voices: (0..PADS as u32).map(|i| Voice::new(77 + i)).collect(),
            room: Room::new(sr),
            room_scale: Ramp::default(),
            room_fb: [0.0; 4],
            room_damp: 0.5,
            level: 0.0,
            dc: Default::default(),
            tick: 0,
        }
    }
}

impl Synth for Kit {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.par.set(v, jump);
        if jump {
            self.room_scale.v = 0.35 + 1.6 * v[PADS * N + R_SIZE];
        }
    }

    fn note_on(&mut self, pitch: u8, vel: f32) {
        let Some(i) = PAD_LIST.iter().position(|p| p.pitch == pitch) else { return };
        let get = |pad: usize, k: usize| self.par.now[pad * N + k];
        let group = get(i, CHOKE);
        let bursts = if get(i, N_LEVEL) > 0.0 { get(i, BURSTS) as u32 } else { 0 };
        for (k, v) in self.voices.iter_mut().enumerate() {
            if k != i && v.on && group > 0.0 && get(k, CHOKE) == group {
                v.stop();
            }
        }
        self.voices[i].hit(vel, bursts, &self.par.now[i * N..(i + 1) * N], self.sr);
    }

    fn note_off(&mut self, _: u8) {}

    fn render(&mut self, l: &mut [f32], r: &mut [f32]) {
        let sr = self.sr;
        let fade = (-1.0 / (0.002 * sr)).exp();
        let cut = OnePole::coef(10.0, sr);
        let (attack, release) = (OnePole::coef(60.0, sr), OnePole::coef(1.6, sr));
        for (l, r) in l.iter_mut().zip(r) {
            if self.tick == 0 {
                self.par.step();
                let k = &self.par.now[PADS * N..];
                self.room_scale.to(0.35 + 1.6 * k[R_SIZE], false);
                self.room_damp = OnePole::coef(k[R_TONE], sr);
                let scale = self.room_scale.v;
                self.room_fb = LINES.map(|d| 10f32.powf(-3.0 * d * scale / k[R_DECAY]).min(0.97));
            }
            self.tick = (self.tick + 1) % CTRL;
            let (pads, kit) = self.par.now.split_at(PADS * N);
            let mut dry = [0.0; 2];
            let mut send = [0.0; 2];
            for (voice, v) in self.voices.iter_mut().zip(pads.chunks_exact(N)) {
                if voice.on {
                    let s = voice.next(v, kit[VARY], sr);
                    let wet = v[ROOM] * v[ROOM];
                    for c in 0..2 {
                        dry[c] += s[c];
                        send[c] += s[c] * wet;
                    }
                }
                for c in 0..2 {
                    dry[c] += voice.ghost[c];
                    voice.ghost[c] *= fade;
                }
            }
            if send != [0.0; 2] {
                self.room.left = ((kit[R_DECAY] * 2.0 + 0.2) * sr) as u32;
            }
            let scale = self.room_scale.next();
            if self.room.left > 0 {
                self.room.left -= 1;
                let w = self.room.next(send, scale, &self.room_fb, self.room_damp, sr);
                dry[0] += w[0] * 1.4;
                dry[1] += w[1] * 1.4;
            }
            // The compressor follows the louder channel.
            let glue = kit[GLUE];
            let top = dry[0].abs().max(dry[1].abs());
            self.level += (top - self.level) * if top > self.level { attack } else { release };
            let over = (self.level / (0.5 - 0.38 * glue)).max(1.0);
            let gain = over.powf(-0.75 * glue) * (1.0 + 0.9 * glue);
            let g = (1.0 + kit[K_DRIVE] * kit[K_DRIVE] * 9.0) * gain;
            let back = 1.25 * kit[K_LEVEL] * kit[K_LEVEL] / (1.0 + kit[K_DRIVE] * 1.6);
            *l = self.dc[0].hp(tanh(dry[0] * g) * back, cut);
            *r = self.dc[1].hp(tanh(dry[1] * g) * back, cut);
        }
    }

    // The time since the hit in seconds for each pad that sounds.
    fn live(&self, out: &mut Report) {
        for (o, v) in out.iter_mut().zip(&self.voices).filter(|(_, v)| v.on) {
            *o = v.n as f32 / self.sr;
        }
    }
}
