//! Modal Mallet Percussion: struck bars, plates, membranes and bells from a bank of resonators.
//!
//! Each voice holds up to 20 damped sinusoidal modes, every one a complex one-pole resonator
//! (a rotating phasor with a radius below one), so the cost is a handful of multiplications per
//! mode and sample, and the state cannot become unstable at any setting. A note is started by
//! feeding a short mallet pulse into all modes at once; the pulse is a raised cosine of unit
//! area whose length is the contact time. A long pulse (soft mallet, soft touch) attenuates the
//! upper modes through its spectrum, a short one excites all of them.
//!
//! - **Model** selects the mode ratios: the marimba and vibraphone bars (tuned 1 : 4 : 10 and
//!   free-bar series above), a glass ring, a rectangular plate, a circular membrane (Bessel
//!   zeros) and a tubular bell, for which the played pitch is the strike tone (fourth bar mode)
//!   and the lower modes are weak.
//! - **Position** sets the mode gains as `|sin(pi n x)|`, so that striking at the centre removes
//!   the even modes. **Bright** is the spectral tilt of the mode gains.
//! - **Damping** shortens the decay of mode `k` by `ratio^-(2 damping)`, **Release** is the time
//!   in which a note that is ended is damped, and **Stretch** raises the mode ratios to a power
//!   so that the fundamental stays in place while the upper modes move.
//! - **Motor** is an amplitude modulation shared by all voices, offset in phase between the
//!   channels (the fans of a vibraphone).
//!
//! Modes above 0.45 of the sample rate are not computed. A retrigger adds a new pulse to the
//! modes that are still sounding, which is continuous; a voice goes idle when all modes have
//! decayed below -100 dB.

use super::{Info, Poly, Synth, Voice};
use crate::dsp::{pitch_hz, sin1};
use crate::live::Report;
use crate::params::{Curve::*, Defs, Smooth, Unit, choice, p, pct, secs};
use std::f32::consts::{PI, TAU};

const MODES: usize = 20;
const CTRL: usize = 16;
/// Output scale of the unit-energy mode gains.
const OUT: f32 = 0.9;

const PARAMS: Defs = &[
    pct("Mallet", "Hardness", 0.5),
    pct("Mallet", "Position", 0.3),
    pct("Mallet", "Velocity", 0.6),
    choice("Material", "Model", &["Marimba Bar", "Vibraphone Bar", "Glass Bowl", "Metal Plate", "Drum Membrane", "Tubular Bell"], 0),
    p("Material", "Stretch", -1.0, 1.0, 0.0, Lin, Unit::None),
    pct("Material", "Bright", 0.5),
    p("Material", "Modes", 4.0, MODES as f32, 16.0, Int, Unit::None),
    secs("Decay", "Decay", 0.1, 20.0, 1.5),
    pct("Decay", "Damping", 0.5),
    secs("Decay", "Release", 0.03, 10.0, 0.6),
    pct("Motor", "Depth", 0.0),
    p("Motor", "Rate", 0.5, 10.0, 4.5, Exp, Unit::Hz),
    pct("Voice", "Width", 0.4),
    pct("Voice", "Level", 0.7),
];

pub static INFO: Info = Info {
    name: "Modal Mallet Percussion",
    params: PARAMS,
    presets: &[
        ("Warm Marimba", &[]),
        ("Motor Vibes", &[
            ("material.model", 1.0), ("decay.decay", 5.0), ("decay.damping", 0.3), ("decay.release", 3.0),
            ("motor.depth", 0.55), ("motor.rate", 5.0), ("mallet.hardness", 0.4), ("voice.width", 0.7),
        ]),
        ("Glass Bowl Ring", &[
            ("material.model", 2.0), ("mallet.hardness", 0.8), ("decay.decay", 5.0), ("decay.damping", 0.25),
            ("decay.release", 4.0), ("voice.width", 0.8), ("material.bright", 0.4),
        ]),
        ("Tubular Bell", &[
            ("material.model", 5.0), ("mallet.hardness", 0.75), ("mallet.position", 0.2), ("decay.decay", 9.0),
            ("decay.damping", 0.2), ("decay.release", 6.0), ("material.bright", 0.55), ("voice.width", 0.6), ("voice.level", 0.6),
        ]),
        ("Tuned Tom", &[
            ("material.model", 4.0), ("decay.decay", 0.7), ("decay.damping", 0.55), ("decay.release", 0.25),
            ("mallet.hardness", 0.45), ("mallet.position", 0.45), ("material.bright", 0.65),
        ]),
        ("Rusty Plate", &[
            ("material.model", 3.0), ("mallet.hardness", 0.95), ("decay.decay", 3.5), ("decay.damping", 0.35),
            ("decay.release", 2.0), ("material.stretch", 0.3), ("material.bright", 0.7), ("voice.width", 0.9), ("voice.level", 0.6),
        ]),
        ("Felt Wood Block", &[
            ("mallet.hardness", 0.1), ("mallet.position", 0.5), ("decay.decay", 0.4), ("decay.damping", 0.7),
            ("decay.release", 0.1), ("material.bright", 0.35), ("voice.level", 0.85),
        ]),
    ],
    pads: &[],
    tabs: &[],
    mods: None,
    shapes: &[],
    home: 60,
    graphs: crate::graphs::modal::GRAPHS,
    make: |sr| Box::new(Modal::new(sr)),
};

/// Frequency ratio of the free-free bar mode `m` (1 is the fundamental).
fn bar(m: usize) -> f32 {
    let x = (2 * m + 1) as f32 / 3.0;
    x * x
}

/// The mode ratios of a model, relative to the played pitch.
fn ratios(model: usize) -> [f32; MODES] {
    let mut out = [1.0; MODES];
    match model {
        0 | 1 => {
            let tuned = if model == 0 { [1.0, 3.95, 9.8] } else { [1.0, 3.99, 10.1] };
            for (k, r) in out.iter_mut().enumerate() {
                *r = if k < 3 { tuned[k] } else { bar(k + 3) };
            }
        }
        2 => {
            // Bending modes of a ring, n (n^2 - 1) / sqrt(n^2 + 1) from n = 2.
            let f = |n: f32| n * (n * n - 1.0) / (n * n + 1.0).sqrt();
            for (k, r) in out.iter_mut().enumerate() {
                *r = f((k + 2) as f32) / f(2.0);
            }
        }
        3 => {
            // Simply supported rectangular plate with sides 1 : 1.37, modes sorted by frequency.
            let mut all = [0.0f32; 36];
            for m in 0..6 {
                for n in 0..6 {
                    all[m * 6 + n] = ((m + 1) * (m + 1)) as f32 + ((n + 1) as f32 / 1.37).powi(2);
                }
            }
            all.sort_by(|a, b| a.total_cmp(b));
            for (r, a) in out.iter_mut().zip(all) {
                *r = a / all[0];
            }
        }
        4 => {
            // Ratios of the zeros of the Bessel functions of a circular membrane.
            const BESSEL: [f32; 16] = [
                1.0, 1.594, 2.136, 2.295, 2.653, 2.917, 3.156, 3.500, 3.598, 3.647, 4.059, 4.131, 4.230, 4.601,
                4.830, 4.903,
            ];
            for (k, r) in out.iter_mut().enumerate() {
                *r = if k < 16 { BESSEL[k] } else { 4.903 + (k - 15) as f32 * 0.38 };
            }
        }
        _ => {
            // The strike tone is the fourth bar mode, so the first modes lie below the played pitch.
            for (k, r) in out.iter_mut().enumerate() {
                *r = bar(k + 3) / bar(4);
            }
        }
    }
    out
}

struct V {
    pitch: f32,
    vel: f32,
    held: bool,
    active: bool,
    begin: bool,
    re: [f32; MODES],
    im: [f32; MODES],
    /// Excitation gain of each mode, fixed at the start of a note.
    gain: [f32; MODES],
    /// Rotation with decay: `r cos w` and `r sin w`, per control block.
    ca: [f32; MODES],
    cb: [f32; MODES],
    pulse: usize,
    pulse_len: usize,
}

impl Voice for V {
    fn start(&mut self, pitch: u8, vel: f32, _: bool) {
        self.pitch = pitch as f32;
        self.vel = vel;
        self.held = true;
        self.active = true;
        self.begin = true;
    }
    fn release(&mut self) {
        self.held = false;
    }
    fn idle(&self) -> bool {
        !self.active
    }
}

struct Modal {
    sr: f32,
    par: Smooth,
    poly: Poly<V>,
    /// log2 of the mode ratios, per model.
    lr: [[f32; MODES]; 6],
    lfo: f32,
    tick: usize,
}

/// Sets the mallet pulse length and the mode gains of a note that is starting.
fn strike(v: &[f32], lr: &[f32; MODES], sr: f32, vo: &mut V) {
    let hz = pitch_hz(vo.pitch);
    let vel = 1.0 - v[2] * (1.0 - vo.vel);
    let hard = 1.0 - v[0];
    // The contact time is relative to the period, so that a soft mallet keeps the fundamental.
    let t = (0.03 + 0.7 * hard * hard) * (1.5 - 0.8 * vel) / hz;
    vo.pulse_len = ((t * sr).round() as usize).clamp(2, 4096);
    vo.pulse = 0;
    let pos = 0.02 + 0.48 * v[1];
    let tilt = 0.1 + 1.4 * (1.0 - v[5]);
    let mut energy = 1e-6;
    for k in 0..MODES {
        let a = if lr[k] < 0.0 { (2.0 * lr[k]).exp2() } else { (-tilt * lr[k]).exp2() };
        let reach = hz * lr[k].exp2() < 0.45 * sr && k < v[6] as usize;
        let shape = (PI * (k + 1) as f32 * pos).sin().abs().max(0.04);
        vo.gain[k] = if reach { a * shape } else { 0.0 };
        energy += vo.gain[k] * vo.gain[k];
    }
    let amp = 1.0 - v[2] * (1.0 - vo.vel * vo.vel);
    let norm = amp * OUT / energy.sqrt();
    vo.gain.iter_mut().for_each(|g| *g *= norm);
}

impl Modal {
    fn new(sr: f32) -> Self {
        let voice = |_| V {
            pitch: 60.0,
            vel: 0.0,
            held: false,
            active: false,
            begin: false,
            re: [0.0; MODES],
            im: [0.0; MODES],
            gain: [0.0; MODES],
            ca: [0.0; MODES],
            cb: [0.0; MODES],
            pulse: 0,
            pulse_len: 2,
        };
        Self {
            sr,
            par: Smooth::new(PARAMS),
            poly: Poly::new(12, voice),
            lr: std::array::from_fn(|m| ratios(m).map(f32::log2)),
            lfo: 0.0,
            tick: 0,
        }
    }

    /// Renders one control block (at most `CTRL` frames) of all voices into `l` and `r`.
    fn voices(&mut self, l: &mut [f32], r: &mut [f32]) {
        let sr = self.sr;
        let v = &self.par.now;
        let lr = &self.lr[(v[3] as usize).min(5)];
        let expo = 1.0 + 0.35 * v[4];
        let width = v[12];
        let nmax = v[6] as usize;
        let n = l.len();
        for vo in &mut self.poly.voices {
            if !vo.active {
                continue;
            }
            if vo.begin {
                vo.begin = false;
                strike(v, lr, sr, vo);
            }
            let hz = pitch_hz(vo.pitch);
            // Coefficients of the modes that are below 0.45 of the sample rate.
            let mut nact = 0;
            for k in 0..nmax.min(MODES) {
                let f = hz * (lr[k] * expo).exp2();
                if f >= 0.45 * sr {
                    break;
                }
                let mut t60 = v[7] * (-2.0 * v[8] * lr[k]).exp2();
                if !vo.held {
                    t60 = t60.min(v[9]);
                }
                let rad = (-6.9078 / (t60.max(0.004) * sr)).exp();
                let (s, c) = (TAU * f / sr).sin_cos();
                vo.ca[k] = rad * c;
                vo.cb[k] = rad * s;
                nact = k + 1;
            }
            // The states of all other modes are cleared, or they would remain and keep the voice active.
            vo.re[nact..].fill(0.0);
            vo.im[nact..].fill(0.0);
            let pan = ((vo.pitch - 60.0) / 60.0 * 0.35 * width).clamp(-0.4, 0.4);
            let (pl, pr) = (1.0 - pan, 1.0 + pan);
            for i in 0..n {
                let h = if vo.pulse < vo.pulse_len {
                    let s = sin1(0.5 * (vo.pulse as f32 + 0.5) / vo.pulse_len as f32);
                    vo.pulse += 1;
                    2.0 * s * s / vo.pulse_len as f32
                } else {
                    0.0
                };
                let (mut even, mut odd) = (0.0, 0.0);
                for k in 0..nact {
                    let (a, b) = (vo.re[k], vo.im[k]);
                    let x = vo.ca[k] * a - vo.cb[k] * b + vo.gain[k] * h;
                    vo.re[k] = x;
                    vo.im[k] = vo.ca[k] * b + vo.cb[k] * a;
                    if k & 1 == 0 {
                        even += x;
                    } else {
                        odd += x;
                    }
                }
                let mid = 0.5 * (even + odd);
                let side = 0.5 * (even - odd) * width;
                l[i] += (mid + side) * pl;
                r[i] += (mid - side) * pr;
            }
            // Tiny states are cleared against denormals, and a decayed voice is made idle.
            let mut sum = 0.0;
            for k in 0..MODES {
                let m = vo.re[k].abs() + vo.im[k].abs();
                if m < 1e-15 {
                    vo.re[k] = 0.0;
                    vo.im[k] = 0.0;
                }
                sum += m;
            }
            if sum < 3e-6 && vo.pulse >= vo.pulse_len {
                vo.active = false;
                vo.re = [0.0; MODES];
                vo.im = [0.0; MODES];
            }
        }
        let (depth, rate) = (v[10], v[11]);
        let level = v[13] * v[13];
        for i in 0..n {
            let (a, b) = (self.lfo, self.lfo + 0.25 * width);
            let (ma, mb) = (1.0 - depth * 0.5 * (1.0 - sin1(a + 0.25)), 1.0 - depth * 0.5 * (1.0 - sin1(b + 0.25)));
            l[i] *= ma * level;
            r[i] *= mb * level;
            self.lfo += rate / sr;
            self.lfo -= self.lfo.floor();
        }
    }
}

impl Synth for Modal {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.par.set(v, jump);
    }
    fn note_on(&mut self, pitch: u8, vel: f32) {
        self.poly.note_on(pitch, vel);
    }
    fn note_off(&mut self, pitch: u8) {
        self.poly.note_off(pitch);
    }
    fn render(&mut self, l: &mut [f32], r: &mut [f32]) {
        l.fill(0.0);
        r.fill(0.0);
        let mut at = 0;
        while at < l.len() {
            if self.tick == 0 {
                self.par.step();
            }
            let n = (CTRL - self.tick).min(l.len() - at);
            self.tick = (self.tick + n) % CTRL;
            self.voices(&mut l[at..at + n], &mut r[at..at + n]);
            at += n;
        }
    }

    // The phase of the motor.
    fn live(&self, out: &mut Report) {
        if self.par.now[10] > 0.0 {
            out[0] = self.lfo;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::spectrum;
    use crate::synth::{Kind, Patch, render_note};

    #[test]
    fn default_model_has_its_fundamental_at_the_played_pitch() {
        let (l, _) = render_note(&Patch::preset(Kind::Modal, 0).1, 48000.0, 57, 1.0, 1.0);
        let s = spectrum(&l[2000..2000 + 16384]);
        let bin = 220.0 * 16384.0 / 48000.0;
        let peak = (0..s.len()).max_by(|a, b| s[*a].total_cmp(&s[*b])).unwrap();
        assert!((peak as f32 - bin).abs() < 2.0, "peak at bin {peak}, wanted {bin}");
    }

    #[test]
    fn a_voice_ends_after_modes_were_dropped() {
        let mut v = crate::params::defaults(PARAMS);
        let mut m = Modal::new(48000.0);
        m.set_params(&v, true);
        let (mut l, mut r) = ([0.0; 64], [0.0; 64]);
        m.note_on(48, 1.0);
        m.render(&mut l, &mut r);
        v[6] = 4.0;
        m.set_params(&v, true);
        m.note_off(48);
        (0..3000).for_each(|_| m.render(&mut l, &mut r));
        assert!(m.poly.voices.iter().all(|v| v.idle()));
    }

    #[test]
    fn models_have_distinct_mode_ratios() {
        for m in 0..6 {
            let r = ratios(m);
            assert!(r.windows(2).all(|w| w[1] > w[0]), "model {m} is not ascending");
        }
        assert!((ratios(5)[1] - 1.0).abs() < 1e-5);
    }
}
