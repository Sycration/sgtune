//! Drawings of parameters that are edited by dragging handles, such as an envelope or the
//! response of a filter.
//!
//! The drawings of a device are declared in its own file in `src/graphs/`, apart from the audio
//! code, and are referred to by `Info::graphs` or `FxInfo::graphs`. They are only used by the UI.
//!
//! All positions are from 0 to 1: `x` from the left and `y` from the bottom. Values outside of
//! this range are drawn at the edge.

use crate::live::Live;
use crate::params::ParamDef;
use std::f32::consts::TAU;
use std::ops::Index;

/// The values of the parameters of a graph.
///
/// For a graph of a group, these are the parameters of the group, found by their `name`. For a
/// graph of the whole device, these are all parameters, found by their id (`"filter.cutoff"`).
/// An index in table order can be used as well.
pub struct View<'a> {
    pub defs: &'static [ParamDef],
    pub v: &'a [f32],
    /// Whether all parameters of the device are contained.
    pub whole: bool,
}

impl View<'_> {
    pub fn find(&self, name: &str) -> Option<usize> {
        self.defs.iter().position(|d| if self.whole { d.is(name) } else { d.name == name })
    }
    /// The value of a parameter. For a name that does not exist, this is 0, and a test fails.
    pub fn get(&self, name: &str) -> f32 {
        let i = self.find(name);
        debug_assert!(i.is_some(), "no parameter {name}");
        i.map_or(0.0, |i| self.v[i])
    }
    /// The position of a parameter in its range, from 0 to 1, as on its slider.
    pub fn norm(&self, name: &str) -> f32 {
        self.find(name).map_or(0.0, |i| self.defs[i].norm(self.v[i]))
    }
}

impl Index<usize> for View<'_> {
    type Output = f32;
    fn index(&self, i: usize) -> &f32 {
        &self.v[i]
    }
}

/// How the values of [`Graph::curve`] are drawn.
#[derive(Clone, Copy, PartialEq)]
pub enum Look {
    /// A line.
    Line,
    /// The area between the line and the bottom. For spectra and responses.
    Area,
    /// The area between the line and its mirror image at the middle. For outlines, such as a floor plan.
    Mirror,
    /// Lines from the middle to the value. For waveforms and values with a sign.
    Wave,
    /// This number of separate bars from the bottom. The curve is read at the centre of each bar,
    /// `(i + 0.5) / n`. For harmonics, drawbars, steps and echoes.
    Bars(u16),
}

pub struct Graph {
    /// The name of the parameter group above whose sliders the graph is placed, or `""` for a
    /// graph of the whole device, which is placed at the top of the pane. For a group of a drum
    /// pad, it is the part after the name of the pad. Several graphs of a group are side by side.
    pub group: &'static str,
    pub look: Look,
    /// The height at a horizontal position.
    pub curve: fn(v: &View, x: f32) -> f32,
    pub handles: &'static [Handle],
    /// Calls the function with the horizontal positions at which the device is at present, such as
    /// the time in an envelope. A vertical line is drawn at each.
    pub now: Option<fn(v: &View, live: &Live, line: &mut dyn FnMut(f32))>,
    pub act: Option<Act>,
}

/// The effect of a curve on the present signal. The area between the curve and the one of an
/// unchanged signal is filled where the effect is active.
#[derive(Clone, Copy)]
pub struct Act {
    /// The curve without the effect.
    pub rest: fn(v: &View, x: f32) -> f32,
    /// The part of the horizontal axis that is filled.
    pub span: fn(v: &View, live: &Live) -> Option<(f32, f32)>,
}

impl Graph {
    pub const fn new(group: &'static str, curve: fn(&View, f32) -> f32, handles: &'static [Handle]) -> Self {
        Self { group, look: Look::Line, curve, handles, now: None, act: None }
    }
    pub const fn look(mut self, look: Look) -> Self {
        self.look = look;
        self
    }
    pub const fn now(mut self, now: fn(&View, &Live, &mut dyn FnMut(f32))) -> Self {
        self.now = Some(now);
        self
    }
    pub const fn act(mut self, rest: fn(&View, f32) -> f32, span: fn(&View, &Live) -> Option<(f32, f32)>) -> Self {
        self.act = Some(Act { rest, span });
        self
    }
}

/// A point that changes one or two parameters.
pub struct Handle {
    /// The parameters that are changed by horizontal and vertical movement, named as in [`View`].
    pub x: Option<&'static str>,
    pub y: Option<&'static str>,
    pub at: fn(v: &View) -> (f32, f32),
    /// The part of the graph over which the handle moves when a parameter goes through its whole
    /// range; negative when the handle moves to the left or down for higher values. During a drag,
    /// the value is found with `at`, and the span is only used to choose between several values with
    /// the same position, so that it can be approximate.
    pub span: (f32, f32),
}

impl Handle {
    pub const fn new(x: Option<&'static str>, y: Option<&'static str>, at: fn(&View) -> (f32, f32)) -> Self {
        Self { x, y, at, span: (1.0, 1.0) }
    }
    pub const fn span(mut self, x: f32, y: f32) -> Self {
        self.span = (x, y);
        self
    }
}

/// The position of parameter `i` in its range, from 0 to 1, for which `at` is closest to `target`.
/// `guess` is preferred among similar values. The result is `None` when `at` does not depend on
/// the parameter, as for the rate of an LFO that follows the tempo.
pub fn solve(view: &View, i: usize, at: impl Fn(&View) -> f32, target: f32, guess: f32) -> Option<f32> {
    let mut v = view.v.to_vec();
    let mut error = |n: f32| {
        v[i] = view.defs[i].denorm(n);
        let p = at(&View { defs: view.defs, v: &v, whole: view.whole });
        (p, (p - target).abs() + 0.01 * (n - guess).abs())
    };
    const N: i32 = 96;
    let (mut best, mut low, mut high) = ((guess.clamp(0.0, 1.0), f32::MAX), f32::MAX, f32::MIN);
    for k in 0..=N {
        let n = k as f32 / N as f32;
        let (p, e) = error(n);
        (low, high) = (low.min(p), high.max(p));
        if e < best.1 {
            best = (n, e);
        }
    }
    if high - low < 1e-3 {
        return None;
    }
    let mid = best.0;
    for k in -16..=16 {
        let n = (mid + k as f32 / (16 * N) as f32).clamp(0.0, 1.0);
        let (_, e) = error(n);
        if e < best.1 {
            best = (n, e);
        }
    }
    Some(best.0)
}

// Common curves.

/// The widths of the attack, decay, sustain and release parts of [`adsr`]. The first, second and
/// last are full when the position of the time parameter is 1.
pub const ADSR: [f32; 4] = [0.27, 0.27, 0.19, 0.27];

/// An envelope. `a`, `d` and `r` are the positions of the times in their ranges ([`View::norm`]),
/// `s` is the sustain level. Each part is as wide as its position times its width in [`ADSR`].
pub fn adsr(a: f32, d: f32, s: f32, r: f32, x: f32) -> f32 {
    let (wa, wd, wr) = (a * ADSR[0], d * ADSR[1], r * ADSR[3]);
    let bend = |t: f32| (-4.0 * t).exp();
    let level = if x < wa {
        // The curves of the parts are those of `Env`.
        1.3 * (1.0 - (-1.466 * x / wa).exp())
    } else if x < wa + wd {
        s + (1.0 - s) * bend((x - wa) / wd)
    } else if x < wa + wd + ADSR[2] {
        s
    } else if x < wa + wd + ADSR[2] + wr {
        s * (-5.0 * (x - wa - wd - ADSR[2]) / wr).exp()
    } else {
        0.0
    };
    level * 0.94
}

/// The position in the drawing of [`adsr`] for the course of an envelope, as given by
/// [`Env::at`](crate::dsp::Env::at).
pub fn adsr_pos(a: f32, d: f32, r: f32, at: f32) -> f32 {
    let (wa, wd, wr) = (a * ADSR[0], d * ADSR[1], r * ADSR[3]);
    if at < 1.0 {
        at * wa
    } else if at < 3.0 {
        wa + (at - 1.0).min(1.0) * wd
    } else {
        wa + wd + ADSR[2] + (at - 3.0) * wr
    }
}

/// The number of cycles in the graph of an LFO: more for a higher rate, but not to scale, so that
/// at least one is always shown.
pub fn lfo_cycles(v: &View, rate: &str) -> f32 {
    1.0 + 5.0 * v.norm(rate)
}

/// The first name of a list, if there is one. For [`lfo_graph`](crate::lfo_graph).
pub const fn first(names: &[&'static str]) -> Option<&'static str> {
    if names.is_empty() { None } else { Some(names[0]) }
}

/// A sine for [`lfo_graph`](crate::lfo_graph).
pub fn sine(_: &View, t: f32) -> f32 {
    wave(0, t)
}

/// Declares the graph of an LFO for a group. `$live` is the position of its phase in the report of
/// the device, `$depth` the parameter for the height, and `$wave` gives the value from -1 to 1 for
/// a time in cycles.
#[macro_export]
macro_rules! lfo_graph {
    ($group:literal, $live:literal, $rate:literal, $height:expr, [$($depth:literal)?], $wave:expr) => {
        $crate::graph::Graph::new(
            $group,
            |v, x| 0.5 + 0.45 * $height(v) * $wave(v, x * $crate::graph::lfo_cycles(v, $rate)),
            &[
                $crate::graph::Handle::new(Some($rate), $crate::graph::first(&[$($depth)?]), |v| {
                    (0.25 / $crate::graph::lfo_cycles(v, $rate), 0.5 + 0.45 * $height(v) * $wave(v, 0.25))
                })
                .span(-0.2, 0.45),
            ],
        )
        .now(|v, l, line| {
            if let Some(x) = l.cycle($live, $crate::graph::lfo_cycles(v, $rate)) {
                line(x);
            }
        })
    };
}

/// Declares the graph of an envelope for a group with the usual four parameters. `$live` is the
/// position of its course ([`Env::at`](crate::dsp::Env::at)) in the report of the device.
#[macro_export]
macro_rules! adsr_graph {
    ($group:literal, $live:literal, $a:literal, $d:literal, $s:literal, $r:literal) => {
        $crate::graph::Graph::new(
            $group,
            |v, x| $crate::graph::adsr(v.norm($a), v.norm($d), v.norm($s), v.norm($r), x),
            &[
                $crate::graph::Handle::new(Some($a), None, |v| (v.norm($a) * $crate::graph::ADSR[0], 0.94))
                    .span($crate::graph::ADSR[0], 1.0),
                $crate::graph::Handle::new(Some($d), Some($s), |v| {
                    let x = v.norm($a) * $crate::graph::ADSR[0] + v.norm($d) * $crate::graph::ADSR[1];
                    (x, v.norm($s) * 0.94)
                })
                .span($crate::graph::ADSR[1], 0.94),
                $crate::graph::Handle::new(Some($r), None, |v| {
                    let [a, d, s, r] = $crate::graph::ADSR;
                    (v.norm($a) * a + v.norm($d) * d + s + v.norm($r) * r, 0.0)
                })
                .span($crate::graph::ADSR[3], 1.0),
            ],
        )
        .now(|v, l, line| {
            if let Some(at) = l.get($live) {
                line($crate::graph::adsr_pos(v.norm($a), v.norm($d), v.norm($r), at));
            }
        })
    };
}

/// The frequency at a position of a logarithmic axis from 20 Hz to 20 kHz.
pub fn hz_at(x: f32) -> f32 {
    20.0 * 1000f32.powf(x)
}
/// The position of a frequency on that axis.
pub fn hz_pos(hz: f32) -> f32 {
    (hz / 20.0).ln() / 1000f32.ln()
}
/// Height of a gain factor, where 0 dB is at `zero` and `range` dB are shown in all.
pub fn gain_pos(gain: f32, zero: f32, range: f32) -> f32 {
    zero + 20.0 * gain.max(1e-6).log10() / range
}

#[derive(Clone, Copy, PartialEq)]
pub enum Pass {
    Low,
    Band,
    High,
}

/// The gain of a filter with 12 dB per octave at `hz`. `reso` is from 0 to 1, with the meaning of
/// [`SvfK::new`](crate::dsp::SvfK::new).
pub fn filter_gain(pass: Pass, cutoff: f32, reso: f32, hz: f32) -> f32 {
    let w = hz / cutoff;
    let k = 2.0 - 1.96 * reso.clamp(0.0, 1.0).sqrt();
    let a = 1.0 / ((1.0 - w * w).powi(2) + (k * w).powi(2)).sqrt().max(1e-3);
    match pass {
        Pass::Low => a,
        Pass::Band => a * w * k,
        Pass::High => a * w * w,
    }
}

/// Basic waves of the phase `t`, which is counted in cycles: sine, triangle, saw and square.
pub fn wave(kind: usize, t: f32) -> f32 {
    let t = t.rem_euclid(1.0);
    match kind {
        0 => (t * TAU).sin(),
        1 => 1.0 - 4.0 * ((t + 0.25).rem_euclid(1.0) - 0.5).abs(),
        2 => 1.0 - 2.0 * t,
        _ => if t < 0.5 { 1.0 } else { -1.0 },
    }
}

/// Test support: panics when a graph refers to a parameter that does not exist or when a curve
/// is not finite.
#[cfg(test)]
pub fn check(name: &str, params: &'static [ParamDef], graphs: &[Graph], group_name: impl Fn(&'static str) -> &'static str) {
    for g in graphs {
        let groups: Vec<_> = if g.group.is_empty() {
            vec![params]
        } else {
            params.chunk_by(|a, b| a.group == b.group).filter(|c| group_name(c[0].group) == g.group).collect()
        };
        assert!(!groups.is_empty(), "{name}: no group {}", g.group);
        let mut rng = crate::dsp::Rng::new(5);
        for defs in groups {
            let test = |norm: &mut dyn FnMut() -> f32| {
                let v: Vec<f32> = defs.iter().map(|d| d.denorm(norm())).collect();
                let v = View { defs, v: &v, whole: g.group.is_empty() };
                assert!((0..=100).all(|x| (g.curve)(&v, x as f32 / 100.0).is_finite()), "{name}: {}", g.group);
                for value in [0.0, 0.3, 1.0, 3.7, 900.0] {
                    let mut live = Live::default();
                    live.set([value; crate::live::LIVE]);
                    let fine = |x: f32| assert!(!x.is_nan(), "{name}: {}", g.group);
                    g.now.inspect(|now| now(&v, &live, &mut |x| fine(x)));
                    if let Some(a) = g.act {
                        (a.span)(&v, &live).inspect(|s| fine(s.0 + s.1));
                        fine((a.rest)(&v, 0.5));
                    }
                }
                for h in g.handles {
                    let (x, y) = (h.at)(&v);
                    assert!(x.is_finite() && y.is_finite() && h.span.0 != 0.0 && h.span.1 != 0.0, "{name}: {}", g.group);
                    assert!(h.x.is_some() || h.y.is_some(), "{name}: a handle without a parameter");
                    for id in [h.x, h.y].into_iter().flatten() {
                        assert!(v.find(id).is_some(), "{name}: no parameter {id}");
                    }
                }
            };
            for n in [0.0, 0.5, 1.0] {
                test(&mut || n);
            }
            (0..40).for_each(|_| test(&mut || rng.uni()));
        }
    }
}

/// Every graph with a line shows it at some time during a note, in at least one preset.
#[test]
fn lines_are_shown() {
    use crate::synth::{Kind, MAX_BLOCK};
    for kind in Kind::ALL {
        let info = kind.info();
        let mut seen: Vec<bool> = info.graphs.iter().map(|g| g.now.is_none()).collect();
        let pitches: Vec<u8> = if info.pads.is_empty() { vec![info.home] } else { info.pads.iter().map(|p| p.pitch).collect() };
        for i in 0..info.presets.len() {
            let values = crate::params::with_changes(info.params, info.presets[i].1);
            for (pad, pitch) in pitches.iter().enumerate() {
                let mut s = (info.make)(48000.0);
                s.set_params(&values, true);
                s.note_on(*pitch, 0.8);
                let mut live = Live::default();
                live.pad = pad;
                for _ in 0..12 {
                    s.render(&mut [0.0; MAX_BLOCK], &mut [0.0; MAX_BLOCK]);
                    let mut out = [f32::NAN; crate::live::LIVE];
                    s.live(&mut out);
                    assert!(out.iter().all(|v| !v.is_infinite()), "{}", info.name);
                    live.set(out);
                }
                for (g, seen) in info.graphs.iter().zip(&mut seen) {
                    let from = if g.group.is_empty() { 0 } else {
                        info.params.iter().position(|p| info.group_name(p.group) == g.group).unwrap()
                    };
                    let to = if g.group.is_empty() { info.params.len() } else {
                        from + info.params[from..].iter().take_while(|p| p.group == info.params[from].group).count()
                    };
                    let v = View { defs: &info.params[from..to], v: &values[from..to], whole: g.group.is_empty() };
                    g.now.inspect(|now| now(&v, &live, &mut |x| *seen |= (0.0..=1.0).contains(&x)));
                }
            }
        }
        for (g, seen) in info.graphs.iter().zip(&seen) {
            assert!(seen, "{}: {}", info.name, g.group);
        }
    }
}
