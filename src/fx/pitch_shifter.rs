//! Granular Pitch Shifter: two voices built from overlapping, crossfaded delay-line grains.
//!
//! The mono sum of the input is written to one delay line. Each voice reads it with two grains
//! that are half a cycle apart and are weighted with complementary Hann windows, so that the sum
//! of the weights is exactly 1. The read position of a grain moves by `1 - ratio` frames per
//! frame, which shifts the pitch by `ratio`. Where a grain is restarted, its window is zero, so
//! the jump of the read position is not heard.
//!
//! Warble is reduced by choosing the restart position. Both grains of a voice read the same
//! signal at the same speed, and differ only by a constant time offset. For a periodic input the
//! crossfade is free of cancellation when this offset is a multiple of the period. A short time
//! before a grain restarts, the offset is searched by normalised cross-correlation between the
//! samples that the other grain will play and the candidates for the new grain. The search is
//! spread over ten control ticks of 16 frames: eight with 24 coarse candidates each, one with a
//! fine refinement and one that stores the result. Only one search runs per voice at a time, so
//! that the work per block is bounded and the result does not depend on the block length.
//!
//! The wet signal is delayed by the search lead time and by the sweep of the grains, about 20 to
//! 80 ms. The dry signal is not delayed. Feedback is taken from the shifted voices, is limited by
//! a soft clipper and has a gain of at most 0.9, so repeated shifts climb or fall in steps.

use super::{Control, Ctx, Effect, FxInfo};
use crate::dsp::{OnePole, Ring, sin1, tanh};
use crate::params::{Curve::*, Defs, Unit, choice, p, pct};
use std::f32::consts::SQRT_2;

const PARAMS: Defs = &[
    p("Voice 1", "Semitones", -24.0, 24.0, 12.0, Int, Unit::Semi),
    p("Voice 1", "Fine", -100.0, 100.0, 0.0, Lin, Unit::Cent),
    p("Voice 1", "Delay", 0.0, 0.5, 0.0, Cube, Unit::Sec),
    pct("Voice 1", "Level", 1.0),
    p("Voice 1", "Pan", -1.0, 1.0, 0.0, Lin, Unit::Pan),
    p("Voice 2", "Semitones", -24.0, 24.0, -12.0, Int, Unit::Semi),
    p("Voice 2", "Fine", -100.0, 100.0, 0.0, Lin, Unit::Cent),
    p("Voice 2", "Delay", 0.0, 0.5, 0.0, Cube, Unit::Sec),
    pct("Voice 2", "Level", 0.0),
    p("Voice 2", "Pan", -1.0, 1.0, 0.0, Lin, Unit::Pan),
    p("Grain", "Size", 0.02, 0.12, 0.05, Exp, Unit::Sec),
    choice("Grain", "Search", &["Off", "Near", "Wide"], 2),
    p("Loop", "Feedback", 0.0, 0.9, 0.0, Lin, Unit::Pct),
    p("Loop", "Tone", 800.0, 16000.0, 10000.0, Exp, Unit::Hz),
    pct("Loop", "Mix", 0.5),
];

const N: usize = PARAMS.len();

pub static INFO: FxInfo = FxInfo {
    name: "Granular Pitch Shifter",
    about: "two-voice pitch shifting",
    params: PARAMS,
    presets: &[
        ("Octave Up", &[]),
        ("Octave Down", &[("voice_1.semitones", -12.0), ("grain.size", 0.08)]),
        ("Fifth Stack", &[
            ("voice_1.semitones", 7.0), ("voice_1.level", 0.8), ("voice_1.pan", -0.5),
            ("voice_2.semitones", -5.0), ("voice_2.level", 0.7), ("voice_2.pan", 0.5), ("loop.mix", 0.45),
        ]),
        ("Micro Widener", &[
            ("voice_1.semitones", 0.0), ("voice_1.fine", 9.0), ("voice_1.delay", 0.012), ("voice_1.pan", -1.0),
            ("voice_2.semitones", 0.0), ("voice_2.fine", -9.0), ("voice_2.delay", 0.021), ("voice_2.level", 1.0),
            ("voice_2.pan", 1.0), ("grain.size", 0.04), ("loop.mix", 0.5),
        ]),
        ("Rising Spiral", &[
            ("voice_1.semitones", 5.0), ("voice_1.delay", 0.12), ("loop.feedback", 0.6), ("loop.tone", 6000.0),
            ("grain.size", 0.06), ("loop.mix", 0.4),
        ]),
    ],
    graphs: crate::graphs::pitch_shifter::GRAPHS,
    make: |sr| {
        let step = |div: f32| (sr / div).round().max(1.0);
        Box::new(PitchShifter {
            sr,
            ctl: Control::new(PARAMS),
            ring: Ring::new((sr * 0.75) as usize),
            voices: [Voice::new(0.0), Voice::new(0.25)],
            near: step(16000.0),
            wide: step(8000.0),
            since: 0,
            first: true,
            feedback: 0.0,
            block: OnePole::default(),
        })
    },
};

/// Frames per control tick.
const TICK: usize = 16;
/// Samples of the target in a correlation, taken every second frame.
const POINTS: usize = 64;
/// Coarse candidates, in steps of `Search::step`, and the number examined per tick.
const COARSE: usize = 192;
const PER_TICK: usize = 24;
/// The search starts when a grain restarts within this many frames.
const LEAD: f32 = 208.0;

/// Values shared by both voices in a tick; `steps` are the coarse steps of `Near` and `Wide`.
#[derive(Clone, Copy)]
struct Tick {
    sr: f32,
    size: f32,
    mode: usize,
    steps: [f32; 2],
    first: bool,
}

/// Linear interpolation, for the search.
#[inline]
fn lin(ring: &Ring, d: f32) -> f32 {
    let d = d.clamp(1.0, ring.max_delay() - 2.0);
    let i = d as usize;
    let f = d - i as f32;
    let a = ring.tap(i);
    a + (ring.tap(i + 1) - a) * f
}

/// A search for the restart offset of one grain.
struct Search {
    grain: usize,
    ticks: usize,
    /// Delay of the first sample of the candidate with offset 0, measured from the start.
    base: f32,
    ratio: f32,
    /// Spacing of the coarse candidates and half of the searched range, in frames.
    step: f32,
    reach: f32,
    target: [f32; POINTS],
    energy: f32,
    best: f32,
    best_score: f32,
}

impl Search {
    fn score(&self, ring: &Ring, offset: f32) -> f32 {
        let age = (self.ticks * TICK) as f32;
        let (mut c, mut e) = (0.0, 0.0);
        for (j, t) in self.target.iter().enumerate() {
            let x = lin(ring, self.base + offset + age - self.ratio * 2.0 * j as f32);
            c += t * x;
            e += x * x;
        }
        c / (self.energy * e + 1e-12).sqrt() - 0.04 * offset.abs() / self.reach
    }

    fn consider(&mut self, ring: &Ring, offset: f32) {
        let s = self.score(ring, offset);
        if s > self.best_score {
            (self.best_score, self.best) = (s, offset);
        }
    }

    /// Runs one tick. The result is returned when the search is complete.
    fn advance(&mut self, ring: &Ring) -> Option<f32> {
        let t = self.ticks;
        if t < COARSE / PER_TICK {
            for i in t * PER_TICK..(t + 1) * PER_TICK {
                self.consider(ring, (i as f32 - COARSE as f32 * 0.5) * self.step);
            }
        } else if t == COARSE / PER_TICK {
            let centre = self.best;
            for q in 1..self.step as usize {
                self.consider(ring, centre + q as f32);
                self.consider(ring, centre - q as f32);
            }
        } else {
            return Some(if self.energy < 1e-9 { 0.0 } else { self.best });
        }
        self.ticks += 1;
        None
    }
}

struct Voice {
    /// Phase of the first grain; the second one is half a cycle ahead.
    phase: f32,
    /// Restart offsets in use, and those chosen for the next restart.
    now: [f32; 2],
    next: [f32; 2],
    /// Set from the start of a search until the grain restarts.
    searched: [bool; 2],
    search: Option<Search>,
    /// Slewed pitch ratio, grain length and extra delay, in frames.
    ratio: f32,
    size: f32,
    extra: f32,
    inc: f32,
    /// Change of the read delay over one grain, `(ratio - 1) * length`.
    sweep: f32,
    centre: f32,
    tone: OnePole,
}

impl Voice {
    fn new(phase: f32) -> Self {
        Self {
            phase,
            now: [0.0; 2],
            next: [0.0; 2],
            searched: [false; 2],
            search: None,
            ratio: 1.0,
            size: 2400.0,
            extra: 0.0,
            inc: 1.0 / 2400.0,
            sweep: 0.0,
            centre: 2000.0,
            tone: OnePole::default(),
        }
    }

    fn clear(&mut self) {
        self.now = [0.0; 2];
        self.next = [0.0; 2];
        self.searched = [false; 2];
        self.search = None;
        self.tone = OnePole::default();
    }

    /// Updates the slewed values and runs a part of the search. `a` holds semitones, fine,
    /// delay, level and pan.
    fn tick(&mut self, ring: &Ring, a: &[f32], t: &Tick) {
        let Tick { sr, size, mode, steps, first } = *t;
        let k = if first { 1.0 } else { 0.05 };
        let want = ((a[0] + a[1] * 0.01) / 12.0).exp2();
        self.ratio += (want - self.ratio) * k;
        self.size += (size * sr - self.size) * k;
        self.extra += (a[2] * sr - self.extra) * k;
        let dev = (self.ratio - 1.0).abs();
        // Large shifts use shorter grains, which bounds the sweep and with it the latency.
        let length = self.size.min(0.1 * sr / dev.max(1e-3)).max((0.02 * sr).max(520.0));
        self.inc = 1.0 / length;
        self.sweep = (self.ratio - 1.0) * length;
        let reach = COARSE as f32 * 0.5 * steps[1];
        let lead = reach + dev * length * 0.5 + LEAD + 128.0 * self.ratio.max(1.0) + 16.0;
        self.centre = (lead + self.extra).min(ring.max_delay() - 8.0);
        if mode == 0 {
            self.next = [0.0; 2];
            self.search = None;
            return;
        }
        let step = steps[mode - 1];
        if let Some(s) = &mut self.search {
            if let Some(at) = s.advance(ring) {
                self.next[s.grain] = at;
                self.search = None;
            }
            return;
        }
        let left = |g: usize| (1.0 - (self.phase + 0.5 * g as f32).fract()) / self.inc;
        let g = if left(0) <= left(1) { 0 } else { 1 };
        let rem = left(g);
        if rem > LEAD + TICK as f32 || self.searched[g] {
            return;
        }
        self.searched[g] = true;
        let mut s = Search {
            grain: g,
            ticks: 0,
            base: self.centre + self.sweep * 0.5 - rem,
            ratio: self.ratio,
            step,
            reach: COARSE as f32 * 0.5 * step,
            target: [0.0; POINTS],
            energy: 0.0,
            best: 0.0,
            best_score: f32::MIN,
        };
        // What the other grain plays after the restart.
        let from = self.centre + self.now[1 - g] - rem;
        for (j, t) in s.target.iter_mut().enumerate() {
            *t = lin(ring, from - self.ratio * 2.0 * j as f32);
        }
        s.energy = s.target.iter().map(|t| t * t).sum();
        s.advance(ring);
        self.search = Some(s);
    }

    #[inline]
    fn restart(&mut self, g: usize) {
        self.now[g] = self.next[g];
        self.searched[g] = false;
        if self.search.as_ref().is_some_and(|s| s.grain == g) {
            self.search = None;
        }
    }

    /// The next output frame.
    #[inline]
    fn run(&mut self, ring: &Ring) -> f32 {
        let ph = self.phase;
        let wa = 0.5 - 0.5 * sin1(ph + 0.25);
        let pb = if ph >= 0.5 { ph - 0.5 } else { ph + 0.5 };
        let da = self.centre + self.now[0] + self.sweep * (0.5 - ph);
        let db = self.centre + self.now[1] + self.sweep * (0.5 - pb);
        let y = ring.read(da.max(2.0)) * wa + ring.read(db.max(2.0)) * (1.0 - wa);
        let np = ph + self.inc;
        if np >= 1.0 {
            self.phase = np - 1.0;
            self.restart(0);
        } else {
            if ph < 0.5 && np >= 0.5 {
                self.restart(1);
            }
            self.phase = np;
        }
        y
    }
}

struct PitchShifter {
    sr: f32,
    ctl: Control,
    ring: Ring,
    voices: [Voice; 2],
    /// Coarse step of the search in frames for `Near` and `Wide`.
    near: f32,
    wide: f32,
    since: usize,
    first: bool,
    feedback: f32,
    block: OnePole,
}

impl Effect for PitchShifter {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.ctl.par.set(v, jump);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], _: &Ctx) {
        let mut at = 0;
        while at < l.len() {
            let n = self.ctl.advance(l.len() - at);
            let mut v = [0.0; N];
            v.copy_from_slice(&self.ctl.par.now);
            let (fb, mix) = (v[12], v[14]);
            let tone = OnePole::coef(v[13], self.sr);
            let cut = OnePole::coef(30.0, self.sr);
            let size = v[10];
            let mode = v[11] as usize;
            let (mut gl, mut gr) = ([0.0; 2], [0.0; 2]);
            for i in 0..2 {
                let a = (v[i * 5 + 4] + 1.0) * 0.125;
                gl[i] = v[i * 5 + 3] * SQRT_2 * sin1(a + 0.25);
                gr[i] = v[i * 5 + 3] * SQRT_2 * sin1(a);
            }
            // The loop gain is at most `fb`, because the grains only form weighted averages.
            let norm = fb / (v[3] + v[8]).max(1.0);
            for (l, r) in l[at..at + n].iter_mut().zip(&mut r[at..at + n]) {
                if self.since == 0 {
                    let t = Tick { sr: self.sr, size, mode, steps: [self.near, self.wide], first: self.first };
                    for (i, vo) in self.voices.iter_mut().enumerate() {
                        vo.tick(&self.ring, &v[i * 5..i * 5 + 5], &t);
                    }
                    self.first = false;
                }
                self.since = (self.since + 1) % TICK;
                self.ring.push((*l + *r) * 0.5 + self.feedback + 1e-18);
                let (mut wl, mut wr, mut back) = (0.0, 0.0, 0.0);
                for (i, vo) in self.voices.iter_mut().enumerate() {
                    let y = vo.run(&self.ring);
                    let y = vo.tone.lp(y, tone);
                    wl += y * gl[i];
                    wr += y * gr[i];
                    back += y * v[i * 5 + 3];
                }
                self.feedback = tanh(self.block.hp(back, cut) * norm);
                *l += (wl - *l) * mix;
                *r += (wr - *r) * mix;
            }
            at += n;
        }
    }

    fn reset(&mut self) {
        self.ring.clear();
        self.voices.iter_mut().for_each(Voice::clear);
        self.feedback = 0.0;
        self.block = OnePole::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::spectrum;
    use crate::fx::{FxKind, Slot};
    use std::f32::consts::TAU;

    const SR: f32 = 48000.0;

    fn slot(semi: f32) -> Slot {
        Slot::new(1, FxKind::PitchShifter, 0).with("voice_1.semitones", semi).with("loop.mix", 1.0)
    }

    fn render(s: &Slot, input: &[f32]) -> Vec<f32> {
        let mut e = s.build(SR);
        let (mut l, mut r) = (input.to_vec(), input.to_vec());
        for (l, r) in l.chunks_mut(64).zip(r.chunks_mut(64)) {
            e.process(l, r, &Ctx { bpm: 120.0 });
        }
        l
    }

    fn saw(hz: f32, n: usize) -> Vec<f32> {
        (0..n).map(|i| ((i as f32 * hz / SR).fract() * 2.0 - 1.0) * 0.5).collect()
    }

    fn sine(hz: f32, n: usize) -> Vec<f32> {
        (0..n).map(|i| (TAU * hz * i as f32 / SR).sin() * 0.5).collect()
    }

    /// The frequency of the strongest spectral line in the last 32768 frames.
    fn peak_hz(x: &[f32]) -> f32 {
        let s = spectrum(&x[x.len() - 32768..]);
        let i = (1..s.len()).max_by(|a, b| s[*a].total_cmp(&s[*b])).unwrap();
        i as f32 * SR / 32768.0
    }

    /// Ratio of the smallest to the largest RMS over 50 ms windows in the last second.
    fn steadiness(x: &[f32]) -> f32 {
        let w: Vec<f32> = x[x.len() - 48000..]
            .chunks(2400)
            .map(|c| (c.iter().map(|a| a * a).sum::<f32>() / c.len() as f32).sqrt())
            .collect();
        w.iter().cloned().fold(f32::MAX, f32::min) / w.iter().cloned().fold(0.0, f32::max)
    }

    #[test]
    fn output_frequency_is_shifted() {
        for semi in [-24.0, -12.0, -5.0, 3.0, 7.0, 12.0, 19.0, 24.0] {
            let ratio = (semi / 12.0f32).exp2();
            for (name, x, hz) in [("sine", sine(300.0, 96000), 300.0), ("saw", saw(180.0, 96000), 180.0)] {
                let y = render(&slot(semi), &x);
                let got = peak_hz(&y);
                let want = hz * ratio;
                assert!((got - want).abs() < 0.02 * want + 1.5, "{name} {semi}: {got} vs {want}");
            }
        }
    }

    #[test]
    fn amplitude_is_steady_and_search_helps() {
        for hz in [150.0, 330.0] {
            let x = sine(hz, 96000);
            let on = steadiness(&render(&slot(7.0), &x));
            let off = steadiness(&render(&slot(7.0).with("grain.search", 0.0), &x));
            assert!(on > 0.8 && on >= off - 0.02, "{hz}: {on} vs {off}");
        }
    }

    #[test]
    fn dry_signal_is_not_delayed() {
        let x = sine(500.0, 4800);
        let y = render(&Slot::new(1, FxKind::PitchShifter, 0).with("loop.mix", 0.5), &x);
        // Only the dry half is present in the first 10 ms.
        assert!(x[..400].iter().zip(&y).all(|(a, b)| (a * 0.5 - b).abs() < 1e-4));
    }
}
