//! Blown Pipe Waveguide: a physical model of blown wind instruments.
//!
//! One bore is a delay line with a one-pole reflection filter. A breath-driven excitation closes
//! the loop, and three of them can be chosen:
//!
//! - **Flute Jet**: the air jet crosses the mouth hole after a delay (the "jet delay", a fixed
//!   fraction of the period) and is shaped by a cubic function `x - x^3`. The loop sign is
//!   positive, so all harmonics sound.
//! - **Clarinet**: a single reed on a cylindrical bore. The reed is a clipped linear function of
//!   the pressure difference across it. The loop has half the period of delay and an inversion,
//!   so mainly odd harmonics sound.
//! - **Saxophone**: the same reed on a conical-like bore, which is modelled by a loop of one
//!   full period and a positive sign, so all harmonics sound. Together with a low stiffness
//!   and a dark tone this also serves as a brass-like sound.
//!
//! ## Tuning
//!
//! The nonlinearities have no memory, but the harmonics they create are shifted by the filters
//! of the loop, and that moves the pitch slightly. Three measures are combined:
//!
//! 1. The line length is the period minus the phase delays of the reflection filter, the DC
//!    blocker and the jet filter. These are computed from their exact responses, at a frequency
//!    a little above the fundamental ([`PULL`]), which accounts for the shifted harmonics. The
//!    gain of the loop at the fundamental is held constant.
//! 2. A measured correction curve ([`static_pull`]) is the start value of a length correction.
//! 3. In the reed modes the period is measured from zero crossings of the filtered bore signal,
//!    and the correction is adjusted until it equals the played period. This is slow enough to
//!    leave vibrato and glide alone. The jet loop is not stable with tracking, so it has none.
//!
//! The line length is interpolated over each control block, so glide and vibrato are free of
//! steps. In the Flute Jet mode, the `Jet Delay` parameter sets the length of the jet as a
//! fraction of the period and the brightness of the jet; it has no effect on the reeds.
//!
//! ## Overblow
//!
//! A three-tap comb `1 - c (z^M + z^-M)` is read from the same line. It has no phase shift and
//! leaves the fundamental at unity, but raises the 2nd (flute, saxophone) or 3rd (clarinet)
//! harmonic by `1 + 2c`, so the pipe speaks an octave or a twelfth higher at high settings.
//!
//! ## Voices
//!
//! Voices are managed by [`Poly`]. In the mono modes one voice glides between pitches, and in
//! legato mode the breath continues between overlapping notes. A stolen voice is faded out in
//! 3 ms before it is restarted.

use super::{Info, Mode, Poly, Synth, Voice};
use crate::dsp::{OnePole, Ring, Rng, Svf, SvfK, pitch_hz};
use crate::params::{Curve::*, Defs, Smooth, Unit, choice, p, pct, secs};
use std::f32::consts::{PI, TAU};

// Indices into the parameter table, in table order.
const LEVEL: usize = 0;
const MODE: usize = 1;
const GLIDE: usize = 2;
const WIDTH: usize = 3;
const EXCITE: usize = 4;
const EMBOUCH: usize = 5;
const JET: usize = 6;
const DAMPING: usize = 7;
const OVERBLOW: usize = 8;
const PRESSURE: usize = 9;
const ATTACK: usize = 10;
const RELEASE: usize = 11;
const NOISE: usize = 12;
const CHIFF: usize = 13;
const GROWL: usize = 14;
const TONE: usize = 15;
const BODY: usize = 16;
const BODY_HZ: usize = 17;
const V_RATE: usize = 18;
const V_DEPTH: usize = 19;
const V_DELAY: usize = 20;

const PARAMS: Defs = &[
    pct("Voice", "Level", 0.7),
    choice("Voice", "Mode", &["Poly", "Mono", "Legato"], 0),
    p("Voice", "Glide", 0.0, 1.0, 0.08, Cube, Unit::Sec),
    pct("Voice", "Width", 0.4),
    choice("Pipe", "Excite", &["Flute Jet", "Clarinet", "Saxophone"], 0),
    pct("Pipe", "Embouch", 0.5),
    pct("Pipe", "Jet Delay", 0.5),
    pct("Pipe", "Damping", 0.4),
    pct("Pipe", "Overblow", 0.0),
    pct("Breath", "Pressure", 0.55),
    secs("Breath", "Attack", 0.01, 1.0, 0.08),
    secs("Breath", "Release", 0.03, 2.0, 0.15),
    pct("Breath", "Noise", 0.25),
    pct("Breath", "Chiff", 0.3),
    pct("Breath", "Growl", 0.0),
    pct("Tone", "Tone", 0.6),
    pct("Tone", "Body", 0.25),
    p("Tone", "Body Hz", 200.0, 4000.0, 900.0, Exp, Unit::Hz),
    p("Vibrato", "Rate", 2.0, 9.0, 5.2, Lin, Unit::Hz),
    pct("Vibrato", "Depth", 0.0),
    secs("Vibrato", "Delay", 0.05, 2.0, 0.4),
];

pub static INFO: Info = Info {
    name: "Blown Pipe Waveguide",
    about: "flute, clarinet, sax",
    params: PARAMS,
    presets: &[
        ("Concert Flute", &[]),
        ("Breathy Bamboo", &[
            ("breath.noise", 0.7), ("breath.chiff", 0.5), ("pipe.damping", 0.55), ("breath.pressure", 0.4),
            ("pipe.embouch", 0.8), ("tone.tone", 0.45), ("breath.attack", 0.12), ("vibrato.depth", 0.25),
            ("vibrato.delay", 0.6),
        ]),
        ("Reedy Twelfth", &[
            ("pipe.excite", 1.0), ("pipe.overblow", 0.8), ("breath.pressure", 0.75), ("breath.chiff", 0.5),
            ("tone.tone", 0.7), ("breath.attack", 0.04), ("pipe.embouch", 0.6),
        ]),
        ("Warm Clarinet", &[
            ("pipe.excite", 1.0), ("pipe.damping", 0.35), ("tone.tone", 0.55), ("vibrato.depth", 0.1),
            ("tone.body", 0.35), ("tone.body_hz", 700.0),
        ]),
        ("Chalumeau Growl", &[
            ("pipe.excite", 1.0), ("pipe.embouch", 0.3), ("breath.pressure", 0.85), ("breath.growl", 0.6),
            ("breath.noise", 0.4), ("breath.chiff", 0.5), ("tone.tone", 0.75), ("breath.attack", 0.03),
        ]),
        ("Tenor Sax Legato", &[
            ("pipe.excite", 2.0), ("voice.mode", 2.0), ("voice.glide", 0.12), ("vibrato.depth", 0.4),
            ("vibrato.delay", 0.5), ("tone.tone", 0.55), ("tone.body", 0.4), ("tone.body_hz", 650.0),
            ("breath.noise", 0.3), ("breath.release", 0.2),
        ]),
        ("Muted Brass", &[
            ("pipe.excite", 2.0), ("pipe.embouch", 0.1), ("pipe.damping", 0.15), ("tone.tone", 0.85),
            ("breath.pressure", 0.9), ("breath.attack", 0.05), ("breath.chiff", 0.5), ("tone.body_hz", 1800.0),
            ("tone.body", 0.4), ("breath.noise", 0.1),
        ]),
    ],
    pads: &[],
    home: 60,
    graphs: crate::graphs::blown_pipe::GRAPHS,
    make: |sr| Box::new(BlownPipe::new(sr)),
};

/// Frames between recomputations of the loop coefficients.
const CTRL: usize = 16;
/// Lowest and highest pitch at which the line is tuned.
const LOW: f32 = 24.0;
const HIGH: f32 = 100.0;

/// The delays of the loop filters are evaluated at this multiple of the fundamental. The
/// harmonics of the oscillation are shifted by the filters too, and since the nonlinearity mixes
/// them with the fundamental, a delay measured a little above it gives the correct pitch.
const PULL: f32 = 1.6;

/// Cutoff of the DC blocker in the loop, in Hz.
const DC_HZ: f32 = 12.0;

/// Phase delay in frames and magnitude of the one-pole lowpass `y += (x - y) k` at `w` rad/frame.
fn lp_response(k: f32, w: f32) -> (f32, f32) {
    let a = 1.0 - k;
    let (re, im) = (1.0 - a * w.cos(), a * w.sin());
    (im.atan2(re) / w, k / re.hypot(im))
}

/// The same for the highpass `x - lowpass(x)`; its delay is negative.
fn hp_response(k: f32, w: f32) -> (f32, f32) {
    let a = 1.0 - k;
    let (re, im) = (1.0 - a * w.cos(), a * w.sin());
    let (nr, ni) = (1.0 - w.cos(), w.sin());
    let arg = ni.atan2(nr) - im.atan2(re);
    (-arg / w, a * nr.hypot(ni) / re.hypot(im))
}

/// Measured relative error of the line length (natural log) that the pull of the nonlinearity
/// leaves after the phase delays of the filters are subtracted. It is applied as the start value
/// of the pitch correction, so that the note begins close to its pitch.
fn static_pull(kind: usize, hz: f32) -> f32 {
    let low = (61.7 / hz).powi(3);
    match kind {
        0 => 0.0043,
        1 => 0.0032 + 0.0105 * low,
        _ => 0.0014 + 0.0053 * low * (61.7 / hz).powf(0.8),
    }
}

/// Bounded loop saturation, unity slope at zero.
#[inline]
fn sat(x: f32) -> f32 {
    1.5 * crate::dsp::tanh(x * (1.0 / 1.5))
}

struct V {
    sr: f32,
    bore: Ring,
    jet: Ring,
    rng: Rng,
    /// Sounding, including the release.
    active: bool,
    held: bool,
    mono: bool,
    pitch: f32,
    target: f32,
    vel: f32,
    /// A note waiting for the fade-out of a stolen voice to end.
    pend: Option<(f32, f32)>,
    fade: f32,
    env: f32,
    attacking: bool,
    /// Decaying burst at the start of a note.
    chiff: f32,
    age: u32,
    lfo: f32,
    growl: f32,
    cnt: usize,
    // Filters.
    lp: OnePole,
    hp: OnePole,
    jlp: OnePole,
    tone: OnePole,
    noise_lp: OnePole,
    air_lp: OnePole,
    /// Highpass for the radiated breath noise of the left and right channel.
    air: [OnePole; 2],
    /// Pitch tracking: two poles for a clean fundamental, the last sample, frames since the
    /// last upward zero crossing, the wanted period and the correction (natural log) of the line.
    track: [OnePole; 2],
    k_track: f32,
    last_z: f32,
    since: f32,
    hi: f32,
    lo: f32,
    armed: bool,
    want: f32,
    corr: f32,
    corr_s: f32,
    /// An impulse put into the line at the start of a note, so that the loop starts at its period.
    kick: f32,
    // Coefficients, set every control block.
    kind: usize,
    k_lp: f32,
    k_hp: f32,
    k_jlp: f32,
    k_tone: f32,
    gain: f32,
    db: f32,
    db_step: f32,
    dj: f32,
    comb: f32,
    comb_m: f32,
    comb_norm: f32,
    /// Breath, jet gain, jet offset, reed slope, noise and chiff amounts.
    bss: f32,
    jet_gain: f32,
    offset: f32,
    slope: f32,
    mod_p: f32,
    noise: f32,
    chiff_amt: f32,
    out_gain: f32,
    air_gain: f32,
    width: f32,
    pan: [f32; 2],
}

impl Voice for V {
    fn start(&mut self, pitch: u8, vel: f32, legato: bool) {
        let pitch = pitch as f32;
        self.held = true;
        if self.active && !self.mono {
            // A stolen or retriggered voice is faded out before the new note.
            self.pend = Some((pitch, vel));
            return;
        }
        if self.active {
            // Mono modes: the breath and the line continue and the pitch glides.
            self.target = pitch;
            self.vel = vel;
            self.attacking = true;
            if !legato {
                self.chiff = 1.0;
            }
            return;
        }
        self.begin(pitch, vel);
    }
    fn release(&mut self) {
        self.held = false;
        self.attacking = false;
    }
    fn idle(&self) -> bool {
        !self.active
    }
}

impl V {
    fn new(sr: f32, seed: u32) -> Self {
        // The longest line is a full period at the lowest pitch with the comb taps on top.
        let n = (sr / pitch_hz(LOW) * 1.5) as usize + 16;
        let k_hp = OnePole::coef(DC_HZ, sr);
        Self {
            sr,
            bore: Ring::new(n),
            jet: Ring::new(n),
            rng: Rng::new(seed),
            active: false,
            held: false,
            mono: false,
            pitch: 60.0,
            target: 60.0,
            vel: 0.0,
            pend: None,
            fade: 1.0,
            env: 0.0,
            attacking: false,
            chiff: 0.0,
            age: 0,
            lfo: 0.0,
            growl: 0.0,
            cnt: 0,
            lp: OnePole::default(),
            hp: OnePole::default(),
            jlp: OnePole::default(),
            tone: OnePole::default(),
            noise_lp: OnePole::default(),
            air_lp: OnePole::default(),
            air: Default::default(),
            track: Default::default(),
            k_track: 0.5,
            last_z: 0.0,
            since: 0.0,
            hi: 0.0,
            lo: 0.0,
            armed: false,
            want: 100.0,
            corr: 0.0,
            corr_s: 0.0,
            kick: 0.0,
            kind: 0,
            k_lp: 0.5,
            k_hp,
            k_jlp: 0.5,
            k_tone: 0.5,
            gain: 1.0,
            db: 100.0,
            db_step: 0.0,
            dj: 10.0,
            comb: 0.0,
            comb_m: 10.0,
            comb_norm: 1.0,
            bss: 0.5,
            jet_gain: 1.5,
            offset: 0.1,
            slope: -0.3,
            mod_p: 1.0,
            noise: 0.0,
            chiff_amt: 0.0,
            out_gain: 1.0,
            air_gain: 0.0,
            width: 0.0,
            pan: [1.0, 1.0],
        }
    }

    /// Starts a note on a silent line.
    fn begin(&mut self, pitch: f32, vel: f32) {
        self.bore.clear();
        self.jet.clear();
        self.lp = OnePole::default();
        self.hp = OnePole::default();
        self.jlp = OnePole::default();
        self.tone = OnePole::default();
        self.noise_lp = OnePole::default();
        self.air_lp = OnePole::default();
        self.air = Default::default();
        self.track = Default::default();
        self.last_z = 0.0;
        self.since = 0.0;
        self.hi = 0.0;
        self.lo = 0.0;
        self.armed = false;
        self.corr = 0.0;
        self.corr_s = 0.0;
        self.kick = 0.3;
        self.pitch = pitch;
        self.target = pitch;
        self.vel = vel;
        self.active = true;
        self.attacking = true;
        self.env = 0.0;
        self.chiff = 1.0;
        self.age = 0;
        self.lfo = 0.0;
        self.fade = 1.0;
        self.cnt = 0;
        self.pend = None;
    }

    /// Measures the period of the fundamental from upward zero crossings and moves the line
    /// length slowly so that the measured period meets the wanted one. This takes up the
    /// small pull of the nonlinearity on the pitch.
    #[inline]
    fn follow(&mut self, y: f32) {
        let a = self.track[0].lp(y, self.k_track);
        let z = self.track[1].lp(a, self.k_track);
        self.since += 1.0;
        // Schmitt trigger around the middle of the swing, so that an asymmetric wave or noise
        // gives one crossing per period.
        let decay = 1.0 / (4.0 * self.want);
        self.hi = (self.hi - self.hi * decay).max(z);
        self.lo = (self.lo - self.lo * decay).min(z);
        let (mid, half) = (0.5 * (self.hi + self.lo), 0.5 * (self.hi - self.lo));
        let z = z - mid;
        if z < -0.3 * half {
            self.armed = true;
        }
        if self.armed && self.last_z <= 0.0 && z > 0.0 {
            self.armed = false;
            let s = self.last_z / (self.last_z - z);
            let period = self.since - (1.0 - s);
            self.since = 1.0 - s;
            let err = (self.want / period).ln();
            if err.abs() < 0.08 {
                let k = (period / (0.02 * self.sr)).min(0.5);
                self.corr = (self.corr + k * err).clamp(-0.05, 0.05);
            }
        }
        self.last_z = z;
    }

    /// Recomputes the loop coefficients; called every `CTRL` frames of the voice.
    fn control(&mut self, v: &[f32]) {
        let sr = self.sr;
        let t = CTRL as f32 / sr;
        self.age += CTRL as u32;
        let secs = self.age as f32 / sr;
        let kind = v[EXCITE] as usize;
        self.kind = kind;
        // Glide: a one-pole approach with the time constant a third of the glide time.
        let g = v[GLIDE];
        let a = if self.mono && g > 0.002 { 1.0 - (-3.0 * t / g).exp() } else { 1.0 };
        self.pitch += (self.target - self.pitch) * a;
        // Vibrato, with an onset delay; it moves the pitch by up to 35 cents and the breath by 15%.
        self.lfo = (self.lfo + v[V_RATE] * t).fract();
        let ramp = ((secs - v[V_DELAY]) / 0.4).clamp(0.0, 1.0);
        let vib = crate::dsp::sin1(self.lfo) * v[V_DEPTH] * ramp;
        // Growl: a fast, slightly irregular modulation of the breath.
        self.growl = (self.growl + (55.0 + 8.0 * self.rng.bi()) * t).fract();
        let growl = v[GROWL] * 0.5 * (1.0 + crate::dsp::sin1(self.growl));
        // The attack chiff decays with a time constant of 25 ms.
        self.chiff *= (-t / 0.025).exp();
        let ob = v[OVERBLOW];
        let pr = v[PRESSURE];
        self.mod_p = (0.9 + 0.1 * self.vel)
            * (1.0 + 0.15 * v[CHIFF] * self.chiff)
            * (1.0 + 0.15 * vib)
            * (1.0 - 0.55 * growl)
            * (1.0 + 0.12 * ob);
        self.noise = v[NOISE];
        self.chiff_amt = v[CHIFF] * self.chiff;

        let semis = (self.pitch + vib * 0.35).clamp(LOW, HIGH);
        let hz = pitch_hz(semis);
        let w = TAU * hz / sr;
        let full = sr / hz;
        let loop_len = if kind == 1 { 0.5 * full } else { full };
        let damp = v[DAMPING];

        // Reflection filter, DC blocker: their delays and their gains at the fundamental.
        let ratio = 2.6 + 14.0 * (1.0 - damp) * (1.0 - damp);
        self.k_lp = OnePole::coef(hz * ratio, sr);
        let wd = w * if kind == 0 { 2.0 } else { PULL };
        let (d_lp, _) = lp_response(self.k_lp, wd);
        let (_, m_lp) = lp_response(self.k_lp, w);
        let (d_hp, _) = hp_response(self.k_hp, wd);
        let (_, m_hp) = hp_response(self.k_hp, w);
        let mut delay = 1.0 + d_lp + d_hp;
        let mut gain = (0.985 - 0.04 * damp) / (m_lp * m_hp);
        let emb = v[EMBOUCH];
        match kind {
            0 => {
                // The jet is a fixed fraction of the period; a short one is brighter.
                let jr = 0.5 - 0.3 * v[JET];
                self.k_jlp = OnePole::coef(hz * 4.0 / jr, sr);
                let (d_j, _) = lp_response(self.k_jlp, wd);
                let (_, m_j) = lp_response(self.k_jlp, w);
                self.dj = (jr * full).max(1.0);
                delay += self.dj + d_j;
                gain /= m_j;
                self.offset = 0.02 + 0.2 * emb;
                self.jet_gain = 1.6 + 1.2 * pr;
            }
            _ => {
                self.slope = -0.44 + 0.2 * emb;
                self.bss = 0.5 + 0.45 * pr;
                gain *= 1.35;
            }
        }
        self.gain = gain;
        // The comb of the overblow: the harmonic `h` is raised, the fundamental is unchanged.
        let h = if kind == 1 { 3.0 } else { 2.0 };
        self.comb = (0.2 * ob * ob).min(0.12);
        self.comb_m = full / (2.0 * h);
        self.comb_norm = 1.0 / (1.0 - 2.0 * self.comb * (PI / h).cos());
        let top = self.bore.max_delay() - 4.0;
        self.k_track = OnePole::coef(hz * 0.7, sr);
        self.want = full;
        if self.age <= CTRL as u32 {
            self.corr = static_pull(kind, hz);
            self.corr_s = self.corr;
        }
        self.corr_s += (self.corr - self.corr_s) * 0.2;
        let db = (loop_len * self.corr_s.exp() - delay).clamp(1.0 + self.comb_m, top - self.comb_m);
        // A first call sets the line length at once; later ones ramp over the block.
        self.db_step = if self.age <= CTRL as u32 { 0.0 } else { (db - self.db) / CTRL as f32 };
        if self.age <= CTRL as u32 {
            self.db = db;
        }
        self.k_tone = OnePole::coef(hz * (1.6 + 36.0 * v[TONE] * v[TONE]), sr);
        self.width = v[WIDTH];
        let pan = ((semis - 60.0) / 36.0).clamp(-1.0, 1.0) * v[WIDTH] * 0.6;
        let ang = (pan + 1.0) * PI * 0.25;
        self.pan = [ang.cos() * std::f32::consts::SQRT_2, ang.sin() * std::f32::consts::SQRT_2];
        let ks = [1.6, 0.42, 0.38][kind.min(2)];
        self.out_gain = ks * (0.4 + 0.6 * self.vel) / (1.0 + 1.6 * ob * ob);
        self.air_gain = (v[NOISE] * 0.1 + self.chiff_amt * 0.12) * (0.3 + 0.7 * self.vel);
    }
}

struct BlownPipe {
    sr: f32,
    par: Smooth,
    poly: Poly<V>,
    body: [Svf; 2],
    tick: usize,
}

impl BlownPipe {
    fn new(sr: f32) -> Self {
        Self {
            sr,
            par: Smooth::new(PARAMS),
            poly: Poly::new(6, |i| V::new(sr, 11 + i as u32)),
            body: Default::default(),
            tick: 0,
        }
    }
}

impl V {
    fn run(&mut self, v: &[f32], l: &mut [f32], r: &mut [f32]) {
        let sr = self.sr;
        let rel = 1.0 / (v[RELEASE] * sr);
        let atk = 1.0 / (v[ATTACK] * sr);
        let fade_step = 1.0 / (0.003 * sr);
        for (l, r) in l.iter_mut().zip(r.iter_mut()) {
            if !self.active {
                return;
            }
            if self.cnt == 0 {
                self.control(v);
            }
            self.cnt = (self.cnt + 1) % CTRL;
            // Envelope of the breath pressure.
            if self.attacking {
                self.env = (self.env + atk).min(1.0);
            } else if !self.held {
                self.env = (self.env - rel).max(0.0);
            }
            if self.pend.is_some() {
                self.fade -= fade_step;
                if self.fade <= 0.0 {
                    let (pitch, vel) = self.pend.take().unwrap_or((60.0, 0.5));
                    if self.held {
                        self.begin(pitch, vel);
                        continue;
                    }
                    self.active = false;
                    return;
                }
            }
            if !self.held && self.env <= 0.0 && self.pend.is_none() {
                self.active = false;
                return;
            }
            self.db += self.db_step;
            let pn = self.env * self.mod_p;
            let nz = self.rng.bi();

            // The line output, with the comb of the overblow.
            let mut y = self.bore.read(self.db);
            if self.comb > 0.0 {
                let (a, b) = (self.bore.read(self.db - self.comb_m), self.bore.read(self.db + self.comb_m));
                y = (y - self.comb * (a + b)) * self.comb_norm;
            }
            y = self.lp.lp(y, self.k_lp) * self.gain;

            let nl = self.noise_lp.lp(nz, 0.5);
            let inj = match self.kind {
                0 => {
                    self.jet.push(self.jlp.lp(y * pn * self.jet_gain, self.k_jlp));
                    let x = self.jet.read(self.dj) + self.offset + nl * self.noise * 0.06 * pn;
                    let x = x.clamp(-1.3, 1.3);
                    x - x * x * x
                }
                kind => {
                    let b = pn * self.bss * (1.0 + nl * self.noise * 0.08);
                    let pd = if kind == 1 { -y - b } else { y - b };
                    b + pd * (0.7 + self.slope * pd).clamp(-1.0, 1.0)
                }
            };
            if self.kind != 0 {
                self.follow(y);
            }
            let chf = self.air_lp.hp(nz, 0.3) * self.chiff_amt * 0.15;
            let line = self.hp.hp(sat(inj), self.k_hp) + chf + std::mem::take(&mut self.kick);
            self.bore.push(line);

            let gate = (self.env * 3.0).min(1.0) * self.fade;
            let o = self.tone.lp(y, self.k_tone) * self.out_gain;
            // The radiated breath noise is different in the two channels.
            let breath = self.air_gain * pn.min(1.0);
            let (na, nb) = (self.rng.bi(), self.rng.bi());
            let air = [self.air[0].hp(na, 0.12) * breath, self.air[1].hp(nb, 0.12) * breath];
            let wide = self.width;
            *l += (o * self.pan[0] + air[0] * (0.3 + 0.7 * wide) + air[1] * 0.3 * (1.0 - wide)) * gate;
            *r += (o * self.pan[1] + air[1] * (0.3 + 0.7 * wide) + air[0] * 0.3 * (1.0 - wide)) * gate;
        }
    }
}

impl Synth for BlownPipe {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.par.set(v, jump);
        let mode = [Mode::Poly, Mode::Mono, Mode::Legato][(v[MODE] as usize).min(2)];
        if mode != self.poly.mode {
            self.poly.release_all();
            self.poly.mode = mode;
        }
        let mono = self.poly.mode != Mode::Poly;
        for vo in &mut self.poly.voices {
            vo.mono = mono;
        }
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
            let v = &self.par.now;
            for vo in &mut self.poly.voices {
                vo.run(v, &mut l[at..at + n], &mut r[at..at + n]);
            }
            at += n;
        }
        let v = &self.par.now;
        let level = v[LEVEL] * v[LEVEL];
        let k = [0.97, 1.03].map(|s| SvfK::new(v[BODY_HZ] * s, 0.6, self.sr));
        for ((out, body), k) in [l, r].into_iter().zip(&mut self.body).zip(&k) {
            for x in out {
                let band = body.run(*x, k).1;
                *x = (*x + band * v[BODY]) * level;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::{Kind, Patch, render_note};

    const SR: f32 = 48000.0;

    /// Frequency from the autocorrelation peak near several periods, as in the conformance test.
    fn measured_hz(x: &[f32], want: f32) -> f32 {
        let corr = |lag: usize| -> f32 { x[..8000].iter().zip(&x[lag..]).map(|(a, b)| a * b).sum() };
        let base = SR / want;
        let k = (2000.0 / base).floor().max(1.0);
        let c = (base * k) as usize;
        let w = (base * 0.4) as usize;
        let best = (c - w..c + w).max_by(|a, b| corr(*a).total_cmp(&corr(*b))).unwrap();
        let (a, b, d) = (corr(best - 1), corr(best), corr(best + 1));
        SR * k / (best as f32 + 0.5 * (a - d) / (a - 2.0 * b + d))
    }

    /// Every preset speaks at low and high velocity over the range, and the presets without
    /// overblow are within 12 cents after 0.3 s (vibrato and growl are switched off).
    #[test]
    fn presets_speak_and_are_in_tune() {
        for i in 0..INFO.presets.len() {
            let (name, mut patch) = Patch::preset(Kind::BlownPipe, i);
            patch.values[V_DEPTH] = 0.0;
            patch.values[GROWL] = 0.0;
            for pitch in [36, 57, 81, 96] {
                for vel in [0.3, 1.0] {
                    let mut synth = patch.build(SR);
                    let (mut l, mut r) = (vec![0.0; 36000], vec![0.0; 36000]);
                    synth.note_on(pitch, vel);
                    for (l, r) in l.chunks_mut(64).zip(r.chunks_mut(64)) {
                        synth.render(l, r);
                    }
                    let peak = l[14400..].iter().fold(0.0f32, |a, b| a.max(b.abs()));
                    assert!(peak > 0.05, "{name} {pitch} {vel}: does not speak ({peak})");
                    if patch.values[OVERBLOW] < 0.3 {
                        let want = pitch_hz(pitch as f32);
                        let cents = 1200.0 * (measured_hz(&l[14400..], want) / want).log2();
                        assert!(cents.abs() < 12.0, "{name} {pitch} {vel}: {cents:+.1} cents");
                    }
                }
            }
        }
    }

    /// The three excitations are in tune at their defaults over the whole range.
    #[test]
    fn all_excitations_are_in_tune() {
        for kind in 0..3 {
            let mut values = crate::params::defaults(PARAMS);
            values[EXCITE] = kind as f32;
            let patch = Patch { kind: Kind::BlownPipe, values };
            for pitch in [36, 48, 60, 72, 84, 96] {
                let (l, _) = render_note(&patch, SR, pitch, 0.6, 0.6);
                let want = pitch_hz(pitch as f32);
                let cents = 1200.0 * (measured_hz(&l[10000..], want) / want).log2();
                assert!(cents.abs() < 10.0, "excitation {kind} {pitch}: {cents:+.1} cents");
            }
        }
    }

    /// With the overblow raised, the clarinet speaks at its third harmonic.
    #[test]
    fn overblown_clarinet_speaks_a_twelfth_up() {
        let mut values = crate::params::defaults(PARAMS);
        values[EXCITE] = 1.0;
        values[OVERBLOW] = 0.8;
        let patch = Patch { kind: Kind::BlownPipe, values };
        let (l, _) = render_note(&patch, SR, 60, 0.9, 0.9);
        let sp = crate::dsp::spectrum(&l[20000..20000 + 16384]);
        let bin = |h: f32| (h * pitch_hz(60.0) * 16384.0 / SR).round() as usize;
        assert!(sp[bin(3.0)] > 2.0 * sp[bin(1.0)]);
    }
}
