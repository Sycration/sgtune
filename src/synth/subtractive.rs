//! Analog Subtractive: a subtractive synth with two unison oscillators, a multimode filter and one LFO.

use super::{Info, Mode, Poly, Synth, Voice};
use crate::dsp::{Env, EnvRates, Rng, Svf, SvfK, osc, pitch_hz, sin1, tanh, wrap};
use crate::live::Report;
use crate::params::{Curve::*, Defs, Smooth, Unit, choice, p, pct, secs};

const WAVES: &[&str] = &["Saw", "Pulse", "Tri", "Sine"];
/// Frames between updates of modulation, filter coefficients and smoothed parameters.
const CTRL: usize = 16;
const UNI: usize = 7;

const PARAMS: Defs = &[
    choice("Osc 1", "Wave", WAVES, 0),
    p("Osc 1", "Width", 0.05, 0.95, 0.5, Lin, Unit::Pct),
    pct("Osc 1", "Level", 0.8),
    choice("Osc 2", "Wave", WAVES, 0),
    p("Osc 2", "Semi", -24.0, 24.0, 0.0, Int, Unit::Semi),
    p("Osc 2", "Fine", -50.0, 50.0, 7.0, Lin, Unit::Cent),
    pct("Osc 2", "Level", 0.0),
    pct("Mix", "Sub", 0.0),
    pct("Mix", "Noise", 0.0),
    p("Mix", "Unison", 1.0, UNI as f32, 1.0, Int, Unit::None),
    p("Mix", "Detune", 0.0, 60.0, 14.0, Lin, Unit::Cent),
    pct("Mix", "Spread", 0.6),
    choice("Filter", "Type", &["LP24", "LP12", "Band", "High"], 0),
    p("Filter", "Cutoff", 30.0, 18000.0, 2400.0, Exp, Unit::Hz),
    pct("Filter", "Reso", 0.15),
    p("Filter", "Env", -1.0, 1.0, 0.3, Lin, Unit::Pct),
    pct("Filter", "Track", 0.3),
    pct("Filter", "Drive", 0.1),
    secs("Filter env", "Attack", 0.001, 8.0, 0.002),
    secs("Filter env", "Decay", 0.005, 10.0, 0.35),
    pct("Filter env", "Sustain", 0.2),
    secs("Filter env", "Release", 0.005, 10.0, 0.25),
    secs("Amp env", "Attack", 0.001, 8.0, 0.003),
    secs("Amp env", "Decay", 0.005, 10.0, 0.4),
    pct("Amp env", "Sustain", 0.75),
    secs("Amp env", "Release", 0.005, 10.0, 0.18),
    choice("LFO", "Wave", &["Sine", "Tri", "Saw", "S&H"], 0),
    p("LFO", "Rate", 0.05, 20.0, 4.0, Exp, Unit::Hz),
    p("LFO", "Pitch", 0.0, 12.0, 0.0, Cube, Unit::None),
    pct("LFO", "Cutoff", 0.0),
    pct("LFO", "Width", 0.0),
    choice("Voice", "Mode", &["Poly", "Mono", "Legato"], 0),
    p("Voice", "Glide", 0.0, 1.0, 0.0, Cube, Unit::Sec),
    pct("Voice", "Velocity", 0.5),
    pct("Voice", "Level", 0.7),
];

pub static INFO: Info = Info {
    name: "Analog Subtractive",
    params: PARAMS,
    presets: &[
        ("Round Bass", &[
            ("osc_1.wave", 1.0), ("osc_2.wave", 0.0), ("osc_2.semi", 0.0), ("osc_2.level", 0.45),
            ("mix.sub", 0.6), ("filter.cutoff", 210.0), ("filter.reso", 0.25), ("filter.env", 0.5),
            ("filter.drive", 0.35), ("filter_env.decay", 0.22), ("filter_env.sustain", 0.1),
            ("amp_env.sustain", 0.8), ("amp_env.release", 0.08), ("voice.mode", 2.0), ("voice.glide", 0.04),
        ]),
        ("Wide Lead", &[
            ("mix.unison", 5.0), ("mix.detune", 18.0), ("mix.spread", 0.7), ("osc_2.wave", 1.0),
            ("osc_2.semi", 12.0), ("osc_2.level", 0.25), ("filter.cutoff", 3200.0), ("filter.env", 0.25),
            ("lfo.pitch", 0.09), ("lfo.rate", 5.2), ("voice.glide", 0.05), ("amp_env.release", 0.25),
        ]),
        ("Slow Dawn", &[
            ("mix.unison", 5.0), ("mix.detune", 22.0), ("mix.spread", 1.0), ("osc_2.level", 0.5),
            ("osc_2.semi", -12.0), ("filter.cutoff", 750.0), ("filter.env", 0.32), ("filter.type", 1.0),
            ("filter_env.attack", 1.4), ("filter_env.decay", 3.0), ("filter_env.sustain", 0.5),
            ("filter_env.release", 1.8), ("amp_env.attack", 0.55), ("amp_env.sustain", 0.9),
            ("amp_env.release", 1.6), ("lfo.rate", 0.17), ("lfo.cutoff", 0.18), ("voice.level", 0.55),
        ]),
        ("Acid Drip", &[
            ("filter.cutoff", 260.0), ("filter.reso", 0.86), ("filter.env", 0.62), ("filter.drive", 0.65),
            ("filter_env.decay", 0.2), ("filter_env.sustain", 0.0), ("amp_env.release", 0.05),
            ("voice.mode", 2.0), ("voice.glide", 0.055), ("voice.velocity", 0.9), ("voice.level", 0.6),
        ]),
        ("Club Stab", &[
            ("mix.unison", 7.0), ("mix.detune", 26.0), ("mix.spread", 0.9), ("filter.cutoff", 900.0),
            ("filter.env", 0.6), ("filter_env.decay", 0.28), ("filter_env.sustain", 0.0),
            ("amp_env.decay", 0.35), ("amp_env.sustain", 0.25), ("amp_env.release", 0.2),
        ]),
        ("Glass Keys", &[
            ("osc_1.wave", 2.0), ("osc_2.wave", 3.0), ("osc_2.semi", 24.0), ("osc_2.level", 0.22),
            ("osc_2.fine", 2.0), ("filter.cutoff", 4500.0), ("amp_env.decay", 1.3), ("amp_env.sustain", 0.0),
            ("amp_env.release", 0.6), ("voice.level", 0.9),
        ]),
        ("Hollow Reed", &[
            ("osc_1.wave", 1.0), ("osc_1.width", 0.32), ("lfo.width", 0.35), ("lfo.rate", 0.6),
            ("filter.cutoff", 1800.0), ("filter.type", 1.0), ("mix.noise", 0.05), ("amp_env.attack", 0.05),
        ]),
        ("Wind Machine", &[
            ("osc_1.level", 0.0), ("mix.noise", 0.9), ("filter.type", 2.0), ("filter.cutoff", 900.0),
            ("filter.reso", 0.8), ("filter.track", 1.0), ("filter.env", 0.0), ("lfo.wave", 1.0),
            ("lfo.rate", 0.13), ("lfo.cutoff", 0.4), ("amp_env.attack", 0.8), ("amp_env.release", 1.5),
            ("amp_env.sustain", 1.0), ("voice.level", 1.0),
        ]),
    ],
    pads: &[],
    tabs: &[],
    mods: None,
    shapes: &[],
    home: 48,
    graphs: crate::graphs::subtractive::GRAPHS,
    make: |sr| Box::new(Subtractive::new(sr)),
};

struct V {
    pitch: f32,
    target: f32,
    vel: f32,
    amp: Env,
    filt: Env,
    ph1: [f32; UNI],
    ph2: [f32; UNI],
    sub: f32,
    fl: [Svf; 2],
    fr: [Svf; 2],
    k: SvfK,
    flat: SvfK,
    /// The present cutoff.
    hz: f32,
    fresh: bool,
}

impl Voice for V {
    fn start(&mut self, pitch: u8, vel: f32, legato: bool) {
        self.target = pitch as f32;
        self.vel = vel;
        if self.amp.idle() {
            // From silence the pitch and the coefficients are set directly.
            self.fresh = true;
            self.fl = Default::default();
            self.fr = Default::default();
        }
        if !legato {
            self.amp.trigger();
            self.filt.trigger();
        }
    }
    fn release(&mut self) {
        self.amp.release();
        self.filt.release();
    }
    fn idle(&self) -> bool {
        self.amp.idle()
    }
}

struct Subtractive {
    sr: f32,
    par: Smooth,
    poly: Poly<V>,
    last_pitch: f32,
    rng: Rng,
    lfo: f32,
    hold: f32,
    /// Frames since the last control update; kept across `render` calls.
    tick: usize,
    env_a: EnvRates,
    env_f: EnvRates,
    vib: f32,
    pw: f32,
    cut_mod: f32,
}

impl Subtractive {
    fn new(sr: f32) -> Self {
        let mut rng = Rng::new(77);
        let phases: Vec<[f32; UNI]> = (0..32).map(|_| std::array::from_fn(|_| rng.uni())).collect();
        let e = EnvRates::new(0.01, 0.1, 1.0, 0.1, sr);
        Self {
            sr,
            par: Smooth::new(PARAMS),
            poly: Poly::new(16, |i| V {
                pitch: 60.0,
                target: 60.0,
                vel: 0.0,
                amp: Env::default(),
                filt: Env::default(),
                ph1: phases[i],
                ph2: phases[i + 16],
                sub: 0.0,
                fl: Default::default(),
                fr: Default::default(),
                k: SvfK::default(),
                flat: SvfK::default(),
                hz: 0.0,
                fresh: true,
            }),
            last_pitch: 60.0,
            rng,
            lfo: 0.0,
            hold: 0.0,
            tick: 0,
            env_a: e,
            env_f: e,
            vib: 0.0,
            pw: 0.5,
            cut_mod: 0.0,
        }
    }

    fn control(&mut self) {
        self.par.step();
        let v = &self.par.now;
        self.env_f = EnvRates::new(v[18], v[19], v[20], v[21], self.sr);
        self.env_a = EnvRates::new(v[22], v[23], v[24], v[25], self.sr);
        self.lfo += v[27] * CTRL as f32 / self.sr;
        if self.lfo >= 1.0 {
            self.lfo -= 1.0;
            self.hold = self.rng.bi();
        }
        let lfo = match v[26] as usize {
            0 => sin1(self.lfo),
            1 => 1.0 - 4.0 * (wrap(self.lfo + 0.25) - 0.5).abs(),
            2 => 1.0 - 2.0 * self.lfo,
            _ => self.hold,
        };
        self.vib = lfo * v[28];
        self.cut_mod = lfo * v[29] * 3.0;
        self.pw = (v[1] + lfo * v[30] * 0.45).clamp(0.05, 0.95);
    }
}

impl Synth for Subtractive {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.par.set(v, jump);
        let mode = [Mode::Poly, Mode::Mono, Mode::Legato][(v[31] as usize).min(2)];
        if mode != self.poly.mode {
            self.poly.release_all();
            self.poly.mode = mode;
        }
    }
    fn note_on(&mut self, pitch: u8, vel: f32) {
        self.poly.note_on(pitch, vel);
        // Glide from the previous note is also applied to voices that start from silence.
        for v in self.poly.voices.iter_mut().filter(|v| v.fresh && !v.amp.idle()) {
            v.pitch = self.last_pitch;
        }
        self.last_pitch = pitch as f32;
    }
    fn note_off(&mut self, pitch: u8) {
        self.poly.note_off(pitch);
    }

    fn render(&mut self, l: &mut [f32], r: &mut [f32]) {
        l.fill(0.0);
        r.fill(0.0);
        let mut at = 0;
        while at < l.len() {
            let ctl = self.tick == 0;
            if ctl {
                self.control();
            }
            let n = (CTRL - self.tick).min(l.len() - at);
            self.tick = (self.tick + n) % CTRL;
            self.voices(&mut l[at..at + n], &mut r[at..at + n], ctl);
            at += n;
        }
    }

    // The amplitude and the filter envelope, the phase of the LFO, and the cutoff in Hz.
    fn live(&self, out: &mut Report) {
        out[2] = self.lfo;
        if let Some(vo) = self.poly.latest() {
            let v = &self.par.now;
            (out[0], out[1], out[3]) = (vo.amp.at(v[24]), vo.filt.at(v[20]), vo.hz);
        }
    }
}

impl Subtractive {
    fn voices(&mut self, l: &mut [f32], r: &mut [f32], ctl: bool) {
        let v = &self.par.now;
        let sr = self.sr;
        let (w1, w2) = (v[0] as usize, v[3] as usize);
        let uni = v[9] as usize;
        let norm = 1.0 / (uni as f32).sqrt();
        let (g1, g2) = (v[2] * norm, v[6] * norm);
        let (sub, noise, width) = (v[7], v[8] * 0.7, v[11]);
        let drive = 1.0 + v[17] * v[17] * 12.0;
        let undrive = 1.0 / (1.0 + v[17] * 1.8);
        let level = v[34] * v[34] * 1.8;
        let glide = if v[32] < 0.001 { 1.0 } else { 1.0 - (-3.0 * CTRL as f32 / (v[32] * sr)).exp() };
        let kind = v[12] as usize;
        // Detune ratios and pan gains are the same for all voices.
        let mut det = [1.0; UNI];
        let mut pan = [(0.707, 0.707); UNI];
        if uni > 1 {
            for i in 0..uni {
                let x = i as f32 / (uni - 1) as f32 * 2.0 - 1.0;
                det[i] = (x * v[10] / 1200.0).exp2();
                let a = (x * width + 1.0) * std::f32::consts::FRAC_PI_4;
                pan[i] = (a.cos(), a.sin());
            }
        }
        let ratio2 = ((v[4] + v[5] / 100.0) / 12.0).exp2();

        for vo in &mut self.poly.voices {
            if vo.amp.idle() {
                continue;
            }
            if ctl || vo.fresh {
                vo.pitch += (vo.target - vo.pitch) * glide;
                let oct = v[15] * vo.filt.level * 6.0 * (1.0 - v[33] + v[33] * vo.vel)
                    + v[16] * (vo.pitch - 60.0) / 12.0
                    + self.cut_mod;
                let hz = (v[13] * oct.exp2()).clamp(20.0, 19000.0);
                vo.hz = hz;
                vo.k = SvfK::new(hz, v[14], sr);
                vo.flat = SvfK::new(hz, 0.09, sr);
                vo.fresh = false;
            }
            let dt = pitch_hz(vo.pitch + self.vib) / sr;
            let amp = level * (1.0 - v[33] + v[33] * vo.vel * vo.vel);
            for (l, r) in l.iter_mut().zip(r.iter_mut()) {
                let (mut x, mut y) = (0.0, 0.0);
                for i in 0..uni {
                    let d1 = (dt * det[i]).min(0.45);
                    vo.ph1[i] = wrap(vo.ph1[i] + d1);
                    let mut s = osc(w1, vo.ph1[i], d1, self.pw) * g1;
                    if g2 > 0.0 {
                        let d2 = (d1 * ratio2).min(0.45);
                        vo.ph2[i] = wrap(vo.ph2[i] + d2);
                        s += osc(w2, vo.ph2[i], d2, self.pw) * g2;
                    }
                    x += s * pan[i].0;
                    y += s * pan[i].1;
                }
                vo.sub = wrap(vo.sub + dt * 0.5);
                let c = sin1(vo.sub) * sub + self.rng.bi() * noise;
                x = tanh((x + c) * drive * 0.6) * undrive;
                y = tanh((y + c) * drive * 0.6) * undrive;
                let pick = |o: (f32, f32, f32)| match kind {
                    0 | 1 => o.0,
                    2 => o.1,
                    _ => o.2,
                };
                x = pick(vo.fl[0].run(x, &vo.k));
                y = pick(vo.fr[0].run(y, &vo.k));
                if kind == 0 {
                    // The second stage has no resonance, so the peak is not doubled.
                    x = vo.fl[1].run(x, &vo.flat).0;
                    y = vo.fr[1].run(y, &vo.flat).0;
                }
                vo.filt.next(&self.env_f);
                let a = vo.amp.next(&self.env_a) * amp;
                *l += tanh(x * 0.8) * a;
                *r += tanh(y * 0.8) * a;
            }
        }
    }
}
