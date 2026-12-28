//! Connections from sources such as envelopes and LFOs to the parameters of an instrument, and the
//! drawn curves of the sources.
//!
//! An instrument with connections has [`Mods`] in its [`Info`](crate::synth::Info). The connections
//! are ordinary parameters in the table of the instrument, [`SLOT`] for each, so that songs, undo and
//! presets work without further code. They are made in the sound pane: with a key on the parameter,
//! or by dragging a source onto it. The amount of each is then a slider below the parameter.
//!
//! A drawn curve ([`Shape`]) consists of parameters as well: the number of points, the grid, and
//! three values for each of [`POINTS`] points.
//!
//! The meaning of a source or target in a song is its position in the list. New ones therefore have
//! to be added at the end.

use crate::params::{Curve, Defs, ParamDef, Unit, p};

/// The parameters of a connection, in this order.
pub const SOURCE: usize = 0;
pub const TARGET: usize = 1;
pub const AMOUNT: usize = 2;
/// 0 for a source from 0 to 1, and 1 for one from -1 to 1.
pub const BOTH_WAYS: usize = 3;
pub const CURVE: usize = 4;
/// A second source by which the amount is multiplied; 0 for none.
pub const SCALE: usize = 5;
pub const OFF: usize = 6;
pub const SLOT: usize = 7;

/// The place in the report of an instrument from which the positions of the targets follow, for each connection.
pub const PLACES: usize = 16;

/// A source of a connection.
pub struct Source {
    pub name: &'static str,
    /// The tab with its settings.
    pub tab: &'static str,
    /// Whether new connections go both ways from the set value.
    pub both_ways: bool,
}

pub struct Mods {
    /// The first is never used, since 0 stands for no connection.
    pub sources: &'static [Source],
    /// The ids of the parameters that can be modulated. The first is never used.
    pub targets: &'static [&'static str],
    /// The first parameter of the first connection.
    pub first: usize,
    pub slots: usize,
}

/// A connection in use.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Link {
    pub slot: usize,
    pub source: usize,
    /// The modulated parameter, as a position in the table.
    pub param: usize,
    pub scale: usize,
    pub both_ways: bool,
    pub off: bool,
}

impl Mods {
    pub fn at(&self, slot: usize, what: usize) -> usize {
        self.first + slot * SLOT + what
    }
    pub fn end(&self) -> usize {
        self.at(self.slots, 0)
    }
    /// The connection and its part to which a parameter belongs.
    pub fn slot_of(&self, param: usize) -> Option<(usize, usize)> {
        (self.first..self.end()).contains(&param).then(|| ((param - self.first) / SLOT, (param - self.first) % SLOT))
    }
    pub fn link(&self, defs: Defs, v: &[f32], slot: usize) -> Option<Link> {
        let get = |what| v[self.at(slot, what)] as usize;
        let (source, target) = (get(SOURCE), get(TARGET));
        if source == 0 || target == 0 || source >= self.sources.len() {
            return None;
        }
        let id = self.targets.get(target)?;
        let param = defs.iter().position(|d| d.is(id))?;
        let scale = get(SCALE);
        Some(Link { slot, source, param, scale, both_ways: get(BOTH_WAYS) == 1, off: get(OFF) == 1 })
    }
    pub fn links(&self, defs: Defs, v: &[f32]) -> Vec<Link> {
        (0..self.slots).filter_map(|s| self.link(defs, v, s)).collect()
    }
    /// A connection that is not in use.
    pub fn free(&self, v: &[f32]) -> Option<usize> {
        (0..self.slots).find(|s| v[self.at(*s, SOURCE)] == 0.0 || v[self.at(*s, TARGET)] == 0.0)
    }
    /// The number of a parameter in the list of targets.
    pub fn target_of(&self, d: &ParamDef) -> Option<usize> {
        self.targets.iter().skip(1).position(|t| d.is(t)).map(|i| i + 1)
    }
}

/// The parameters of a connection, for a table.
pub const fn slot(group: &'static str) -> [ParamDef; SLOT] {
    const fn data(group: &'static str, name: &'static str, max: f32) -> ParamDef {
        p(group, name, 0.0, max, 0.0, Curve::Int, Unit::Data)
    }
    [
        data(group, "Source", 255.0),
        data(group, "Target", 255.0),
        p(group, "Amount", -1.0, 1.0, 0.0, Curve::Lin, Unit::Pct),
        data(group, "Both", 1.0),
        p(group, "Curve", -1.0, 1.0, 0.0, Curve::Lin, Unit::Data),
        data(group, "Scale", 255.0),
        data(group, "Off", 1.0),
    ]
}

// ---------------------------------------------------------------------------------------------
// Curves
// ---------------------------------------------------------------------------------------------

/// The way from 0 to 1 with a bend `c` from -1 to 1: fast at first above 0, slow at first below.
#[inline]
pub fn bend(x: f32, c: f32) -> f32 {
    let k = 10.0 * c;
    if k.abs() < 0.02 { x } else { (1.0 - (-k * x).exp()) / (1.0 - (-k).exp()) }
}

/// The most points of a drawn curve.
pub const POINTS: usize = 32;
/// The parameters of a drawn curve: the number of points, the grid, and x, y and the bend of the
/// part that follows for each point.
pub const SHAPE: usize = 2 + POINTS * 3;

/// A drawn curve of an instrument.
pub struct Shape {
    /// The tab in which it is edited.
    pub tab: &'static str,
    /// Its first parameter.
    pub first: usize,
    /// The position of the phase in the report of the instrument.
    pub live: Option<usize>,
}

const POINT_NAMES: [[&str; 3]; POINTS] = {
    macro_rules! names { ($($n:literal)*) => { [$([concat!("X", $n), concat!("Y", $n), concat!("C", $n)]),*] } }
    names!(1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32)
};

/// The parameters of a drawn curve, for a table: a triangle, or a straight line from 0 to 1.
pub const fn shape(group: &'static str, line: bool) -> [ParamDef; SHAPE] {
    let mut out = [p(group, "Points", 2.0, POINTS as f32, if line { 2.0 } else { 3.0 }, Curve::Int, Unit::Data); SHAPE];
    out[1] = p(group, "Grid", 1.0, 32.0, 8.0, Curve::Int, Unit::Data);
    let mut i = 0;
    while i < POINTS {
        let (x, y) = match (line, i) {
            (_, 0) => (0.0, 0.0),
            (false, 1) => (0.5, 1.0),
            (false, 2) => (1.0, 0.0),
            _ => (1.0, 1.0),
        };
        out[2 + i * 3] = p(group, POINT_NAMES[i][0], 0.0, 1.0, x, Curve::Lin, Unit::Data);
        out[3 + i * 3] = p(group, POINT_NAMES[i][1], 0.0, 1.0, y, Curve::Lin, Unit::Data);
        out[4 + i * 3] = p(group, POINT_NAMES[i][2], -1.0, 1.0, 0.0, Curve::Lin, Unit::Data);
        i += 1;
    }
    out
}

/// A point: x, y and the bend of the part that follows.
pub type Point = [f32; 3];

/// The points of a drawn curve, from left to right. Two at the same place are a step.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Points {
    pub n: usize,
    pub p: [Point; POINTS],
}

impl Default for Points {
    fn default() -> Self {
        Self { n: 2, p: [[0.0; 3]; POINTS] }
    }
}

impl Points {
    /// Reads the parameters of a [`shape`].
    pub fn read(v: &[f32]) -> Self {
        Self { n: (v[0] as usize).clamp(2, POINTS), p: std::array::from_fn(|i| [v[2 + i * 3], v[3 + i * 3], v[4 + i * 3]]) }
    }
    pub fn of(list: &[Point]) -> Self {
        let mut new = Self { n: list.len().clamp(2, POINTS), ..Self::default() };
        new.p.iter_mut().zip(list).for_each(|(p, l)| *p = *l);
        new
    }
    pub fn list(&self) -> &[Point] {
        &self.p[..self.n]
    }
    /// The height at `x`, both from 0 to 1.
    #[inline]
    pub fn at(&self, x: f32) -> f32 {
        let i = self.list().iter().rposition(|p| p[0] <= x).unwrap_or(0);
        let a = self.p[i];
        if i + 1 >= self.n {
            return a[1];
        }
        let b = self.p[i + 1];
        let w = b[0] - a[0];
        if w < 1e-6 { b[1] } else { a[1] + (b[1] - a[1]) * bend(((x - a[0]) / w).clamp(0.0, 1.0), a[2]) }
    }
}

/// Curves to start from.
pub const SHAPES: &[(&str, &[Point])] = &[
    ("Triangle", &[[0.0, 0.0, 0.0], [0.5, 1.0, 0.0], [1.0, 0.0, 0.0]]),
    ("Sine", &[[0.0, 0.5, 0.17], [0.25, 1.0, -0.17], [0.5, 0.5, 0.17], [0.75, 0.0, -0.17], [1.0, 0.5, 0.0]]),
    ("Saw down", &[[0.0, 1.0, 0.0], [1.0, 0.0, 0.0]]),
    ("Saw up", &[[0.0, 0.0, 0.0], [1.0, 1.0, 0.0]]),
    ("Square", &[[0.0, 1.0, 0.0], [0.5, 1.0, 0.0], [0.5, 0.0, 0.0], [1.0, 0.0, 0.0]]),
    ("Pluck", &[[0.0, 1.0, 0.5], [1.0, 0.0, 0.0]]),
    ("Swell", &[[0.0, 0.0, -0.4], [1.0, 1.0, 0.0]]),
    ("Sidechain", &[[0.0, 0.0, 0.0], [0.08, 0.0, 0.25], [0.6, 1.0, 0.0], [1.0, 1.0, 0.0]]),
    ("Four steps", &[
        [0.0, 1.0, 0.0], [0.25, 1.0, 0.0], [0.25, 0.33, 0.0], [0.5, 0.33, 0.0], [0.5, 0.67, 0.0], [0.75, 0.67, 0.0],
        [0.75, 0.0, 0.0], [1.0, 0.0, 0.0],
    ]),
    ("Gallop", &[
        [0.0, 1.0, 0.3], [0.5, 0.0, 0.0], [0.5, 1.0, 0.3], [0.75, 0.0, 0.0], [0.75, 1.0, 0.3], [1.0, 0.0, 0.0],
    ]),
];

// ---------------------------------------------------------------------------------------------
// Envelope
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug, Default)]
enum Stage {
    #[default]
    Idle,
    Attack,
    Hold,
    Decay,
    Sustain,
    Release,
}

/// The settings of an [`Ahdsr`]: times in seconds, the sustain level and the bends of the attack, decay
/// and release.
#[derive(Clone, Copy, Debug)]
pub struct EnvSet {
    pub attack: f32,
    pub hold: f32,
    pub decay: f32,
    pub sustain: f32,
    pub release: f32,
    pub bends: [f32; 3],
}

impl EnvSet {
    /// Reads eight parameters: attack, hold, decay, sustain, release and the bends.
    pub fn read(v: &[f32]) -> Self {
        Self { attack: v[0], hold: v[1], decay: v[2], sustain: v[3], release: v[4], bends: [v[5], v[6], v[7]] }
    }
}

/// An envelope with a hold time and bent segments, which is moved on in steps of any length. A
/// retrigger continues from the present level.
#[derive(Clone, Default, Debug)]
pub struct Ahdsr {
    stage: Stage,
    /// The part of the stage that has passed.
    t: f32,
    from: f32,
    pub level: f32,
}

impl Ahdsr {
    pub fn trigger(&mut self) {
        (self.stage, self.t, self.from) = (Stage::Attack, 0.0, self.level);
    }
    pub fn release(&mut self) {
        if !matches!(self.stage, Stage::Idle | Stage::Release) {
            (self.stage, self.t, self.from) = (Stage::Release, 0.0, self.level);
        }
    }
    pub fn idle(&self) -> bool {
        self.stage == Stage::Idle
    }
    /// Moves on by `dt` seconds.
    pub fn step(&mut self, mut dt: f32, e: &EnvSet) -> f32 {
        // At most five stages end within a step.
        for _ in 0..5 {
            let len = match self.stage {
                Stage::Attack => e.attack,
                Stage::Hold => e.hold,
                Stage::Decay => e.decay,
                Stage::Release => e.release,
                Stage::Idle | Stage::Sustain => break,
            };
            let left = (1.0 - self.t) * len;
            if dt < left {
                self.t += dt / len;
                break;
            }
            dt -= left;
            self.t = 0.0;
            self.stage = match self.stage {
                Stage::Attack => Stage::Hold,
                Stage::Hold => Stage::Decay,
                Stage::Decay => Stage::Sustain,
                _ => Stage::Idle,
            };
        }
        let s = e.sustain;
        self.level = match self.stage {
            Stage::Idle => 0.0,
            Stage::Attack => self.from + (1.0 - self.from) * bend(self.t, e.bends[0]),
            Stage::Hold => 1.0,
            Stage::Decay => 1.0 + (s - 1.0) * bend(self.t, e.bends[1]),
            Stage::Sustain => s,
            Stage::Release => self.from * (1.0 - bend(self.t, e.bends[2])),
        };
        self.level
    }
    /// The position in the course: 0 to 1 is the attack, then follow the hold, decay, sustain (3) and
    /// from 4 to 5 the release. NaN when idle.
    pub fn at(&self) -> f32 {
        match self.stage {
            Stage::Idle => f32::NAN,
            Stage::Attack => self.t,
            Stage::Hold => 1.0 + self.t,
            Stage::Decay => 2.0 + self.t,
            Stage::Sustain => 3.0,
            Stage::Release => 4.0 + self.t,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Chaos
// ---------------------------------------------------------------------------------------------

/// The Lorenz attractor, for a movement that never repeats.
#[derive(Clone)]
pub struct Chaos([f32; 3]);

impl Chaos {
    pub fn new(start: f32) -> Self {
        Self([start, 1.0, 20.0])
    }
    /// Moves on by `cycles` turns, approximately, and gives a value from 0 to 1.
    pub fn step(&mut self, cycles: f32) -> f32 {
        // One turn takes about 0.75 units of time. Steps above 0.01 are not stable.
        let mut left = (cycles * 0.75).min(0.1);
        while left > 0.0 {
            let dt = left.min(0.005);
            let [x, y, z] = self.0;
            self.0 = [x + dt * 10.0 * (y - x), y + dt * (x * (28.0 - z) - y), z + dt * (x * y - 8.0 / 3.0 * z)];
            left -= dt;
        }
        (0.5 + self.0[0] / 40.0).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SET: EnvSet = EnvSet { attack: 0.1, hold: 0.05, decay: 0.2, sustain: 0.5, release: 0.4, bends: [0.0, 0.4, 0.5] };

    #[test]
    fn an_envelope_does_not_depend_on_the_length_of_the_steps() {
        let run = |dt: f32, secs: f32, off: f32| {
            let mut e = Ahdsr::default();
            e.trigger();
            let n = (secs / dt).round() as usize;
            for i in 0..n {
                if i == (off / dt).round() as usize {
                    e.release();
                }
                e.step(dt, &SET);
            }
            (e.level, e.at())
        };
        for (secs, off, at) in [(0.05, 9.0, 0.5), (0.125, 9.0, 1.5), (0.25, 9.0, 2.5), (1.0, 9.0, 3.0), (1.1, 1.0, 4.25)] {
            let (a, b) = (run(0.0001, secs, off), run(0.0125, secs, off));
            assert!((a.0 - b.0).abs() < 5e-3 && (a.1 - at).abs() < 1e-2 && (b.1 - at).abs() < 1e-2, "{secs}: {a:?} {b:?}");
        }
        assert!(run(0.001, 2.0, 1.0).1.is_nan());
        // A whole course can pass in one step.
        let mut e = Ahdsr::default();
        e.trigger();
        assert_eq!(e.step(1.0, &SET), 0.5);
    }

    #[test]
    fn curves_pass_through_their_points() {
        for (name, list) in SHAPES {
            let c = Points::of(list);
            for w in list.windows(2) {
                assert!(w[0][0] <= w[1][0], "{name}");
                if w[0][0] < w[1][0] {
                    assert!((c.at(w[0][0]) - w[0][1]).abs() < 1e-4 && (c.at(w[1][0] - 1e-5) - w[1][1]).abs() < 1e-2, "{name}");
                }
            }
            assert!((0..=1000).all(|i| (0.0..=1.0).contains(&c.at(i as f32 / 1000.0))), "{name}");
        }
        // The sine is close to a real one.
        let c = Points::of(SHAPES[1].1);
        for i in 0..100 {
            let x = i as f32 / 100.0;
            assert!((c.at(x) - 0.5 - 0.5 * (x * std::f32::consts::TAU).sin()).abs() < 0.04, "{x}");
        }
    }

    #[test]
    fn chaos_stays_in_range_and_moves() {
        let mut c = Chaos::new(1.0);
        let v: Vec<f32> = (0..20000).map(|_| c.step(0.01)).collect();
        let (low, high) = v.iter().fold((1.0f32, 0.0f32), |a, x| (a.0.min(*x), a.1.max(*x)));
        assert!(low < 0.15 && high > 0.85, "{low} {high}");
        assert!(v.windows(2).all(|w| (w[0] - w[1]).abs() < 0.1));
    }
}
