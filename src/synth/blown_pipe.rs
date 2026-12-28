//! Blown Pipe Waveguide: a physical model of blown wind instruments.
//!
//! The bore is a delay line with losses. It is driven at the mouthpiece by the breath, and the
//! wave that leaves the bell is heard. Five kinds of mouthpiece and bore can be chosen:
//!
//! - **Flute Jet**: an open pipe. The wave in the pipe deflects the air jet, which crosses the
//!   mouth hole in half a period and blows into and out of the pipe. The flow is a `tanh` of the
//!   deflection. `Embouch` moves the jet off the edge, which gives the even harmonics.
//! - **Stopped Jet**: the same jet on a pipe with a closed end, as in a pan flute. The loop has
//!   half the period of delay and an inversion, so mainly odd harmonics sound.
//! - **Clarinet**: a single reed on a cylinder, which also has mainly odd harmonics. The flow
//!   through the reed is given by the equation of Bernoulli and is zero while the reed is closed
//!   ([`reed`]).
//! - **Saxophone**: a reed on a cone, also used for the double reeds. A cone without its tip
//!   acts on the reed like two cylinders in parallel, one of them as long as the missing tip.
//!   The reed is closed for the travel time in the tip, which is fixed in seconds. The spectrum
//!   has a minimum at the inverse of this time, `Cone Hz`.
//! - **Lip Reed**: a brass instrument. The lips are a resonator at the played pitch that is
//!   driven by the pressure in the mouthpiece, and the flow depends on the square of the opening.
//!
//! ## From the bore to the ear
//!
//! The character of a wind instrument is given by features at fixed frequencies, which do not
//! move with the pitch: the bell and the open tone holes radiate high harmonics better than low
//! ones up to `Bell Hz`, and there are up to two formants (`Body`). In a loud brass sound the
//! crests of the wave are faster than the troughs, which makes the wave steep and the sound
//! brassy; this is a delay that depends on the amplitude (`Brassy`). The velocity sets the
//! pressure of the breath, so loud notes are also brighter.
//!
//! ## Tuning
//!
//! The line length is the period minus the phase delays of the loop filters. The remaining
//! error is a few cents. The period is measured from zero crossings of the filtered bore signal,
//! and the length is corrected slowly, so that vibrato and glide are left alone. A sine at the
//! played pitch is added to the breath at the start of a note, so that the pipe speaks in the
//! correct register.
//!
//! ## Overblow
//!
//! For the jets the delay of the jet is shortened, which supports the next resonance. For the
//! reeds and lips a three-tap comb `1 - c (z^M + z^-M)` is read from the line, which lowers the
//! fundamental without a phase shift. The pipe speaks an octave higher at high settings, or a
//! twelfth higher when it has only odd harmonics.
//!
//! ## Voices
//!
//! Voices are managed by [`Poly`]. In the mono modes one voice glides between pitches, and in
//! legato mode the breath continues between overlapping notes. A stolen voice is faded out in
//! 3 ms before it is restarted.

use super::{Info, Mode, Poly, Synth, Voice};
use crate::dsp::{OnePole, Ring, Rng, Svf, SvfK, pitch_hz, tanh};
use crate::live::Report;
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
const CONE_HZ: usize = 7;
const DAMPING: usize = 8;
const OVERBLOW: usize = 9;
const BELL_HZ: usize = 10;
const BRASSY: usize = 11;
const PRESSURE: usize = 12;
const ATTACK: usize = 13;
const RELEASE: usize = 14;
const NOISE: usize = 15;
const CHIFF: usize = 16;
const GROWL: usize = 17;
const TONE: usize = 18;
const BODY: usize = 19;
const BODY_HZ: usize = 20;
const BODY2: usize = 21;
const BODY2_HZ: usize = 22;
const V_RATE: usize = 23;
const V_DEPTH: usize = 24;
const V_DELAY: usize = 25;

// The excitations, in the order of the choice.
const FLUTE: usize = 0;
const CLARINET: usize = 1;
const CONE: usize = 2;
const LIP: usize = 3;
const STOPPED: usize = 4;

const PARAMS: Defs = &[
    pct("Voice", "Level", 0.7),
    choice("Voice", "Mode", &["Poly", "Mono", "Legato"], 0),
    p("Voice", "Glide", 0.0, 1.0, 0.08, Cube, Unit::Sec),
    pct("Voice", "Width", 0.4),
    choice("Pipe", "Excite", &["Flute Jet", "Clarinet", "Saxophone", "Lip Reed", "Stopped Jet"], 0),
    pct("Pipe", "Embouch", 0.5),
    pct("Pipe", "Jet Delay", 0.5),
    p("Pipe", "Cone Hz", 400.0, 6000.0, 1200.0, Exp, Unit::Hz),
    pct("Pipe", "Damping", 0.4),
    pct("Pipe", "Overblow", 0.0),
    p("Pipe", "Bell Hz", 150.0, 5000.0, 1500.0, Exp, Unit::Hz),
    pct("Pipe", "Brassy", 0.0),
    pct("Breath", "Pressure", 0.55),
    secs("Breath", "Attack", 0.01, 1.0, 0.06),
    secs("Breath", "Release", 0.03, 2.0, 0.12),
    pct("Breath", "Noise", 0.25),
    pct("Breath", "Chiff", 0.3),
    pct("Breath", "Growl", 0.0),
    pct("Tone", "Tone", 0.5),
    pct("Tone", "Body", 0.0),
    p("Tone", "Body Hz", 200.0, 4000.0, 900.0, Exp, Unit::Hz),
    pct("Tone", "Body 2", 0.0),
    p("Tone", "Body 2 Hz", 500.0, 8000.0, 5500.0, Exp, Unit::Hz),
    p("Vibrato", "Rate", 2.0, 9.0, 5.2, Lin, Unit::Hz),
    pct("Vibrato", "Depth", 0.0),
    secs("Vibrato", "Delay", 0.05, 2.0, 0.4),
];

pub static INFO: Info = Info {
    name: "Blown Pipe Waveguide",
    params: PARAMS,
    presets: &[
        ("Concert Flute", &[
            ("vibrato.depth", 0.3), ("vibrato.delay", 0.35), ("pipe.bell_hz", 2100.0),
        ]),
        ("Breathy Bamboo", &[
            ("breath.noise", 0.5), ("breath.chiff", 0.5), ("pipe.damping", 0.6), ("breath.pressure", 0.4),
            ("pipe.embouch", 0.75), ("tone.tone", 0.45), ("breath.attack", 0.1), ("vibrato.depth", 0.45),
            ("vibrato.delay", 0.6), ("vibrato.rate", 4.6), ("tone.body", 0.2), ("tone.body_hz", 1100.0),
        ]),
        ("Reedy Twelfth", &[
            ("pipe.excite", 1.0), ("pipe.overblow", 0.8), ("breath.pressure", 0.75), ("breath.chiff", 0.4),
            ("breath.attack", 0.04), ("pipe.embouch", 0.6),
        ]),
        ("Warm Clarinet", &[
            ("pipe.excite", 1.0), ("pipe.embouch", 0.45), ("breath.pressure", 0.45), ("breath.noise", 0.1),
            ("breath.chiff", 0.15), ("tone.tone", 0.4), ("tone.body_2", 0.15), ("tone.body_2_hz", 3200.0),
        ]),
        ("Chalumeau Growl", &[
            ("pipe.excite", 1.0), ("pipe.embouch", 0.7), ("breath.pressure", 0.85), ("breath.growl", 0.6),
            ("breath.noise", 0.4), ("breath.chiff", 0.5), ("tone.tone", 0.55), ("breath.attack", 0.03),
        ]),
        ("Tenor Sax Legato", &[
            ("pipe.excite", 2.0), ("voice.mode", 2.0), ("voice.glide", 0.08), ("vibrato.depth", 0.45),
            ("vibrato.delay", 0.5), ("vibrato.rate", 4.8), ("pipe.cone_hz", 900.0), ("pipe.bell_hz", 800.0),
            ("pipe.embouch", 0.6), ("breath.pressure", 0.65), ("breath.noise", 0.35), ("tone.tone", 0.45),
            ("tone.body", 0.3), ("tone.body_hz", 650.0), ("tone.body_2", 0.2), ("tone.body_2_hz", 2000.0),
        ]),
        ("Muted Brass", &[
            ("pipe.excite", 3.0), ("pipe.brassy", 0.6), ("pipe.bell_hz", 2500.0), ("breath.pressure", 0.7),
            ("breath.attack", 0.03), ("breath.noise", 0.1), ("tone.tone", 0.65), ("tone.body", 0.6),
            ("tone.body_hz", 1700.0), ("tone.body_2", 0.4), ("tone.body_2_hz", 3500.0),
        ]),
        ("Alto Recorder", &[
            ("pipe.embouch", 0.15), ("pipe.damping", 0.55), ("breath.noise", 0.15), ("breath.chiff", 0.7),
            ("breath.attack", 0.025), ("breath.release", 0.07), ("breath.pressure", 0.4), ("tone.tone", 0.4),
        ]),
        ("Pan Flute", &[
            ("pipe.excite", 4.0), ("breath.noise", 0.5), ("breath.chiff", 0.7), ("breath.attack", 0.03),
            ("breath.release", 0.18), ("pipe.damping", 0.5), ("tone.tone", 0.4), ("vibrato.depth", 0.25),
        ]),
        ("Oboe", &[
            ("pipe.excite", 2.0), ("pipe.cone_hz", 3600.0), ("pipe.bell_hz", 1500.0), ("pipe.embouch", 0.55),
            ("pipe.damping", 0.3), ("breath.pressure", 0.6), ("breath.noise", 0.06), ("breath.chiff", 0.1),
            ("breath.attack", 0.04), ("tone.tone", 0.55), ("tone.body", 0.5), ("tone.body_hz", 1100.0),
            ("tone.body_2", 0.4), ("tone.body_2_hz", 2900.0), ("vibrato.depth", 0.25),
        ]),
        ("Bassoon", &[
            ("pipe.excite", 2.0), ("pipe.cone_hz", 1500.0), ("pipe.bell_hz", 450.0), ("pipe.embouch", 0.5),
            ("pipe.damping", 0.6), ("breath.pressure", 0.5), ("breath.noise", 0.1), ("breath.chiff", 0.15),
            ("breath.attack", 0.04), ("tone.tone", 0.25), ("tone.body", 0.6), ("tone.body_hz", 500.0),
            ("tone.body_2", 0.2), ("tone.body_2_hz", 1150.0), ("vibrato.depth", 0.15),
        ]),
        ("Trumpet", &[
            ("pipe.excite", 3.0), ("pipe.brassy", 0.75), ("pipe.bell_hz", 1200.0), ("breath.pressure", 0.75),
            ("breath.attack", 0.03), ("breath.release", 0.08), ("breath.noise", 0.06), ("tone.tone", 0.6),
            ("tone.body", 0.3), ("tone.body_hz", 1300.0), ("tone.body_2", 0.15), ("tone.body_2_hz", 2500.0),
            ("vibrato.depth", 0.15), ("vibrato.delay", 0.6),
        ]),
        ("Trombone", &[
            ("pipe.excite", 3.0), ("pipe.brassy", 0.8), ("pipe.bell_hz", 700.0), ("breath.pressure", 0.75),
            ("breath.attack", 0.04), ("breath.release", 0.1), ("breath.noise", 0.06), ("tone.tone", 0.45),
            ("tone.body", 0.35), ("tone.body_hz", 550.0), ("tone.body_2", 0.15), ("tone.body_2_hz", 1500.0),
        ]),
        ("French Horn", &[
            ("voice.level", 1.0),
            ("pipe.excite", 3.0), ("pipe.brassy", 0.4), ("pipe.bell_hz", 450.0), ("breath.pressure", 0.55),
            ("breath.attack", 0.07), ("breath.release", 0.18), ("breath.noise", 0.08), ("tone.tone", 0.15),
            ("tone.body", 0.4), ("tone.body_hz", 340.0), ("tone.body_2", 0.1), ("tone.body_2_hz", 750.0),
        ]),
    ],
    pads: &[],
    tabs: &[],
    mods: None,
    shapes: &[],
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

/// Resonance of the two formants of the body.
const BODY_RESO: f32 = 0.6;

/// Resonance of the lips, and the factor `k` of the filter at that setting, by which the peak of
/// its band output is brought to 1.
const LIP_RESO: f32 = 0.75;
const LIP_LOSS: f32 = 0.3026;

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

/// The pressure in the mouthpiece behind a reed.
///
/// All pressures are relative to the one that closes the reed. `mouth` is the breath, `s` the sum
/// of the waves that arrive at the reed, and `z` the opening of the reed with the bore
/// impedance. The flow is `z (1 - x) sqrt(x)` for a pressure difference `x`, by the equation of
/// Bernoulli, and zero when the reed is closed; it is solved together with `p = s + flow`.
#[inline]
fn reed(mouth: f32, s: f32, z: f32) -> f32 {
    let q = mouth - s;
    if q >= 1.0 {
        return s;
    }
    if q <= 0.0 {
        return s - z * root(z, -q);
    }
    let mut r = root(z, q);
    for _ in 0..3 {
        let f = r * r + z * (1.0 - r * r) * r - q;
        r -= f / (2.0 * r + z * (1.0 - 3.0 * r * r)).max(0.05);
    }
    mouth - r * r
}

/// The positive solution of `r^2 + z r = q`.
#[inline]
fn root(z: f32, q: f32) -> f32 {
    0.5 * ((z * z + 4.0 * q).sqrt() - z)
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
    tone: [OnePole; 2],
    bell: OnePole,
    lip: Svf,
    /// A sine at the played pitch that is added to the breath, mostly at the start of a note. It
    /// makes the pipe speak in the played register and not in one of the others.
    seed: f32,
    seed_step: f32,
    seed_amt: f32,
    /// The mean deflection of the jet.
    swing: f32,
    k_swing: f32,
    /// The movement of the lips.
    lip_x: f32,
    lip_k: SvfK,
    /// The outgoing wave, read with a delay that depends on its amplitude.
    horn: Ring,
    far: f32,
    drift: [[OnePole; 2]; 2],
    noise_lp: [OnePole; 2],
    noise_hp: OnePole,
    k_noise: f32,
    chiff_lp: [OnePole; 2],
    /// Two lowpass poles for the radiated breath noise of the left and right channel.
    air_lp: [[OnePole; 2]; 2],
    k_air: f32,
    k_loop: f32,
    /// The breath without steps between the control blocks.
    pn_mod: f32,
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
    /// The period of the played pitch.
    period: f32,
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
    /// The delay of the short side of the cone.
    ds: f32,
    k_bell: f32,
    steep: f32,
    bss: f32,
    jet_gain: f32,
    offset: f32,
    /// The opening of the reed or the lips.
    open: f32,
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
            tone: Default::default(),
            bell: OnePole::default(),
            lip: Svf::default(),
            lip_x: 0.0,
            swing: 0.0,
            seed: 0.0,
            seed_step: 0.0,
            seed_amt: 0.0,
            k_swing: 0.001,
            lip_k: SvfK::default(),
            horn: Ring::new(n),
            far: 0.0,
            drift: Default::default(),
            noise_lp: Default::default(),
            noise_hp: OnePole::default(),
            k_noise: OnePole::coef(700.0, sr),
            chiff_lp: Default::default(),
            air_lp: Default::default(),
            k_air: 0.3,
            k_loop: 0.3,
            pn_mod: 1.0,
            air: Default::default(),
            track: Default::default(),
            k_track: 0.5,
            last_z: 0.0,
            since: 0.0,
            hi: 0.0,
            lo: 0.0,
            armed: false,
            want: 100.0,
            period: 100.0,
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
            open: 0.4,
            ds: 10.0,
            k_bell: 0.5,
            steep: 0.0,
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
        self.tone = Default::default();
        self.bell = OnePole::default();
        self.lip = Svf::default();
        self.lip_x = 0.0;
        self.swing = 0.0;
        self.seed = 0.0;
        self.horn.clear();
        self.far = 0.0;
        self.noise_lp = Default::default();
        self.noise_hp = OnePole::default();
        self.chiff_lp = Default::default();
        self.air_lp = Default::default();
        self.pn_mod = 1.0;
        self.air = Default::default();
        self.track = Default::default();
        self.last_z = 0.0;
        self.since = 0.0;
        self.hi = 0.0;
        self.lo = 0.0;
        self.armed = false;
        self.corr = 0.0;
        self.corr_s = 0.0;
        self.kick = 0.5;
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
        if z < -0.5 * half {
            self.armed = true;
        }
        if self.armed && self.last_z <= 0.0 && z > 0.0 {
            self.armed = false;
            let s = self.last_z / (self.last_z - z);
            let period = self.since - (1.0 - s);
            self.since = 1.0 - s;
            let err = (self.want / period).ln();
            if err.abs() < 0.08 {
                let k = (period / (0.02 * self.sr)).min(0.2);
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
        // Small slow random changes of breath and pitch, as in a player. Two poles are needed, since
        // the fast part of a change is heard as roughness.
        let k_drift = 1.0 - (-TAU * 1.5 * t).exp();
        let (na, nb) = (self.rng.bi(), self.rng.bi());
        let shake = self.drift[0][0].lp(na, k_drift);
        let shake = self.drift[0][1].lp(shake, k_drift) * 1.4 / k_drift.sqrt();
        let waver = self.drift[1][0].lp(nb, k_drift);
        let waver = self.drift[1][1].lp(waver, k_drift) * 1.4 / k_drift.sqrt();
        // The velocity changes the breath, and with it the spectrum, not only the level.
        let blow = v[PRESSURE] * (0.35 + 0.65 * self.vel);
        self.mod_p = (1.0 + 0.05 * shake)
            * (1.0 + 0.25 * v[CHIFF] * self.chiff)
            * (1.0 + 0.12 * vib)
            * (1.0 - 0.5 * growl);
        // Noise is heard over a wide range of levels, so the control has a square law.
        self.noise = v[NOISE] * v[NOISE];
        self.chiff_amt = v[CHIFF] * self.chiff;

        let semis = (self.pitch + vib * 0.35 + 0.03 * waver).clamp(LOW, HIGH);
        let hz = pitch_hz(semis);
        let w = TAU * hz / sr;
        let full = sr / hz;
        let half = kind == CLARINET || kind == STOPPED;
        let loop_len = if half { 0.5 * full } else { full };
        let damp = v[DAMPING];
        // The harmonic that is raised by the overblow, and the one at which the pipe speaks.
        let h = if half { 3.0 } else { 2.0 };
        let reg = if ob > 0.5 { h } else { 1.0 };

        // The losses have a corner at a fixed frequency, but not below the lowest harmonics.
        self.k_lp = OnePole::coef((7000.0 * 0.1f32.powf(damp)).hypot(2.5 * reg * hz), sr);
        let wd = w * PULL * reg;
        let (d_lp, _) = lp_response(self.k_lp, wd);
        let (_, m_lp) = lp_response(self.k_lp, w);
        let mut delay = 1.0 + d_lp;
        let mut gain = 1.0 / m_lp;
        if kind == FLUTE || kind == LIP || kind == STOPPED {
            // Only these loops have a gain at zero frequency that has to be blocked.
            delay += hp_response(self.k_hp, wd).0;
            gain /= hp_response(self.k_hp, w).1;
        }
        let emb = v[EMBOUCH];
        self.dj = 1.0;
        self.ds = 1.0;
        match kind {
            FLUTE | STOPPED => {
                gain *= 0.95 - 0.06 * damp;
                // The wave on the jet arrives after half a period, which supports the played
                // pitch. A faster jet supports the next resonance, and the pipe is overblown.
                // At the start of a note this happens for a moment.
                let ratio = (0.5 + 0.12 * (0.5 - v[JET])) * (1.0 - 0.5 * ob.max(0.7 * self.chiff_amt));
                self.k_jlp = OnePole::coef(6.0 * hz, sr);
                self.dj = (ratio * full - lp_response(self.k_jlp, w).0).max(1.0);
                self.offset = 1.4 * emb;
                self.jet_gain = 2.5 + 3.0 * blow;
                self.bss = 0.13;
            }
            LIP => {
                gain *= 0.93 - 0.08 * damp;
                self.lip_k = SvfK::new(hz, LIP_RESO, sr);
                self.open = 0.1 + 0.5 * emb;
                self.jet_gain = 1.9;
                self.bss = 0.25 + 0.75 * blow;
            }
            _ => {
                gain *= 0.97 - 0.05 * damp;
                self.open = 0.2 + 0.5 * emb;
                self.bss = 0.4 + if kind == CONE { 0.36 } else { 0.5 } * blow;
            }
        }
        let mut long = loop_len;
        if kind == CONE {
            // The missing tip of the cone has a fixed length, so the reed is closed for a fixed
            // time in each period. The lower limit keeps high notes in their register; it is not a
            // simple fraction, since that would remove a harmonic completely.
            let tip = (sr / v[CONE_HZ]).clamp(0.18 * full, 0.3 * full).max(2.5);
            self.ds = tip - 1.0;
            long -= tip;
        }
        self.gain = gain;
        // The comb of the overblow: the harmonic `h` is kept, the fundamental is lowered.
        self.comb = if kind == FLUTE || kind == STOPPED { 0.0 } else { 0.15 * ob };
        self.comb_m = full / (2.0 * h);
        self.comb_norm = 1.0 / (1.0 + 2.0 * self.comb);
        let top = self.bore.max_delay() - 4.0;
        self.k_track = OnePole::coef(hz * 0.7 * reg, sr);
        self.want = full / reg;
        self.period = full;
        self.seed_step = reg / full;
        self.seed_amt = 0.25 * (-secs / 0.06).exp() + if kind == CONE || kind == CLARINET { 0.12 } else { 0.0 };
        self.k_swing = 0.5 / full;
        if self.age <= CTRL as u32 {
            self.corr = 0.0;
            self.corr_s = 0.0;
        }
        self.corr_s += (self.corr - self.corr_s) * 0.2;
        let edge = if self.comb > 0.0 { self.comb_m } else { 0.0 };
        let db = (long + loop_len * (self.corr_s.exp() - 1.0) - delay).clamp(1.0 + edge, top - edge);
        // A first call sets the line length at once; later ones ramp over the block.
        self.db_step = if self.age <= CTRL as u32 { 0.0 } else { (db - self.db) / CTRL as f32 };
        if self.age <= CTRL as u32 {
            self.db = db;
        }
        // The bell and the open tone holes radiate the high harmonics best.
        self.k_bell = OnePole::coef(v[BELL_HZ], sr);
        let level = 1.0 / hp_response(self.k_bell, w * if kind == CONE { 4.0 } else { 2.0 }).1;
        // The crests of a loud wave are faster than the troughs, so the wave becomes steep.
        self.steep = v[BRASSY] / w;
        // Soft notes are darker.
        let soft = 0.4f32.powf(1.0 - self.vel);
        self.k_tone = OnePole::coef((soft * 700.0 * 20f32.powf(v[TONE])).hypot(reg * hz), sr);
        self.width = v[WIDTH];
        let pan = ((semis - 60.0) / 36.0).clamp(-1.0, 1.0) * v[WIDTH] * 0.6;
        let ang = (pan + 1.0) * PI * 0.25;
        self.pan = [ang.cos() * std::f32::consts::SQRT_2, ang.sin() * std::f32::consts::SQRT_2];
        // The gain, and how much the low notes are lowered.
        let (ks, low) = [(0.35, 0.5), (1.7, 0.8), (0.65, 0.8), (0.88, 0.7), (0.4, 0.5)][kind.min(4)];
        let ks = ks * (hz / (hz + 200.0)).powf(low);
        // An overblown note is weaker, mostly in the high range.
        let ks = if reg > 1.0 { ks * 1.2 * (hz / (hz + 200.0)).sqrt() } else { ks };
        self.out_gain = ks * level * (0.45 + 0.55 * self.vel);
        // Turbulence is a broad hump around 1 to 4 kHz, without the hiss of white noise above it.
        let corner = [2400.0, 2200.0, 2200.0, 2000.0, 2400.0][kind.min(4)];
        self.k_air = OnePole::coef(corner * (0.6 + 0.4 * self.vel), sr);
        self.k_loop = OnePole::coef(corner, sr);
        self.air_gain = (self.noise * 0.3 + self.chiff_amt * 0.15) * (0.3 + 0.7 * self.vel);
    }
}

struct BlownPipe {
    sr: f32,
    par: Smooth,
    poly: Poly<V>,
    body: [[Svf; 2]; 2],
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
            self.seed += self.seed_step;
            self.seed -= self.seed.floor();
            let seed = crate::dsp::sin1(self.seed) * self.seed_amt;
            self.pn_mod += (self.mod_p - self.pn_mod) * 0.03;
            let pn = self.env * self.pn_mod;
            let nz = self.rng.bi();

            // The line output, with the comb of the overblow.
            let mut y = self.bore.read(self.db);
            if self.comb > 0.0 {
                let (a, b) = (self.bore.read(self.db - self.comb_m), self.bore.read(self.db + self.comb_m));
                y = (y - self.comb * (a + b)) * self.comb_norm;
            }
            y = self.lp.lp(y, self.k_lp) * self.gain;

            // Turbulence has little energy at low frequencies, where it would disturb the pitch.
            let nl = self.noise_lp[0].lp(nz, self.k_loop);
            let nl = self.noise_lp[1].lp(nl, self.k_loop) * 2.0;
            let nl = self.noise_hp.hp(nl, self.k_noise);
            let chf = self.chiff_lp[0].lp(nz, self.k_loop);
            let chf = self.chiff_lp[1].lp(chf, self.k_loop) * self.chiff_amt * 0.2;
            // The flow through the mouthpiece from 0 to 1. The turbulence follows it, so the
            // noise pulses with the tone and is not a separate sound.
            let gust;
            let kick = std::mem::take(&mut self.kick) * pn.max(0.2);
            // `out` is the wave that leaves the mouthpiece.
            let out = match self.kind {
                FLUTE | STOPPED => {
                    if self.kind == STOPPED {
                        y = -y;
                    }
                    self.jet.push(self.jlp.lp(y, self.k_jlp));
                    let jet = self.jet.read(self.dj);
                    // The jet is off the edge of the mouth hole by a part of its swing. This
                    // gives the even harmonics, and a weak wave can still grow.
                    self.swing += (jet.abs() - self.swing) * self.k_swing;
                    let x = (self.offset * self.swing - jet) * self.jet_gain + nl * self.noise * 0.6;
                    let flow = tanh(x) + seed + nl * self.noise * 0.35;
                    gust = 0.5 + 0.5 * tanh(x);
                    self.hp.hp(y + flow * pn * self.bss + chf, self.k_hp)
                }
                LIP => {
                    // The lips are a resonator at the played pitch that is opened by the pressure
                    // in the mouthpiece; the flow depends on the opening and the pressure.
                    let mouth = pn * self.bss * (1.0 + nl * self.noise * 0.3 + seed);
                    let z = (self.open + self.jet_gain * self.lip_x).clamp(0.0, 1.4);
                    let z = z * z;
                    let q = mouth - 2.0 * y;
                    let p = 2.0 * y + z * root(z, q.abs()) * q.signum();
                    self.lip_x = self.lip.run(p, &self.lip_k).1 * LIP_LOSS;
                    gust = (0.7 * z).min(1.0);
                    self.hp.hp(p - y + chf, self.k_hp)
                }
                kind => {
                    let mouth = pn * self.bss * (1.0 + nl * self.noise * 0.12 + seed);
                    let a = -y;
                    let b = if kind == CONE { -0.985 * self.jet.read(self.ds) } else { a };
                    let p = reed(mouth, a + b, self.open);
                    gust = ((p - a - b) / (0.385 * self.open)).clamp(0.0, 1.0);
                    let p = p + chf;
                    if kind == CONE {
                        self.jet.push(p - b);
                    }
                    y = a;
                    p - a
                }
            };
            let out = out.clamp(-4.0, 4.0);
            self.follow(y);
            self.bore.push(out + kick);

            self.horn.push(out);
            // The mean delay follows the pitch without steps, which would be heard as clicks.
            let far = 0.25 * self.period + 2.0;
            self.far = if self.far > 0.0 { self.far + (far - self.far) * 0.001 } else { far };
            let far = self.far;
            let late = (self.horn.read(far) * self.steep).clamp(-far + 2.0, far);
            let heard = self.bell.hp(self.horn.read(far - late), self.k_bell);

            let gate = (self.env * 3.0).min(1.0) * self.fade;
            let o = self.tone[0].lp(heard, self.k_tone);
            let o = self.tone[1].lp(o, self.k_tone) * self.out_gain;
            // The radiated breath noise comes from one place, with a small difference between the
            // channels.
            let breath = self.air_gain * pn.min(1.0) * (0.25 + 0.75 * gust);
            let side = self.rng.bi() * 0.35 * self.width;
            let mut air = [nz + side, nz - side];
            for ((x, hp), lp) in air.iter_mut().zip(&mut self.air).zip(&mut self.air_lp) {
                let y = lp[0].lp(hp.hp(*x, 0.08), self.k_air);
                *x = lp[1].lp(y, self.k_air) * breath;
            }
            *l += (o + air[0]) * self.pan[0] * gate;
            *r += (o + air[1]) * self.pan[1] * gate;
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
        let k = [0.97, 1.03].map(|d| [BODY_HZ, BODY2_HZ].map(|hz| SvfK::new(v[hz] * d, BODY_RESO, self.sr)));
        for ((out, body), k) in [l, r].into_iter().zip(&mut self.body).zip(&k) {
            for x in out {
                let (a, b) = (body[0].run(*x, &k[0]).1, body[1].run(*x, &k[1]).1);
                *x = (*x + 1.5 * (a * v[BODY] + b * v[BODY2])) * level;
            }
        }
    }

    // The course of the breath, as in `Env::at`, and the phase of the vibrato.
    fn live(&self, out: &mut Report) {
        if let Some(vo) = self.poly.latest() {
            out[0] = if !vo.held { 4.0 - vo.env } else if vo.env < 1.0 { vo.env } else { 2.0 };
            out[1] = vo.lfo;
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
        for kind in 0..5 {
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

    /// Notes of the presets for conical reeds and brass sound at the played pitch and not in the
    /// next register, where the fundamental and the third harmonic are both missing.
    #[test]
    fn notes_speak_in_the_played_register() {
        for i in 0..INFO.presets.len() {
            let (name, patch) = Patch::preset(Kind::BlownPipe, i);
            if ![CONE, LIP].contains(&(patch.values[EXCITE] as usize)) {
                continue;
            }
            for pitch in 40..88 {
                for vel in [0.3, 0.7, 1.0] {
                    let mut synth = patch.build(SR);
                    let (mut l, mut r) = (vec![0.0; 28384], vec![0.0; 28384]);
                    synth.note_on(pitch, vel);
                    for (l, r) in l.chunks_mut(64).zip(r.chunks_mut(64)) {
                        synth.render(l, r);
                    }
                    let sp = crate::dsp::spectrum(&l[12000..]);
                    let at = |h: f32| {
                        let c = h * pitch_hz(pitch as f32) * 16384.0 / SR;
                        sp[(c * 0.97) as usize..(c * 1.03) as usize + 2].iter().fold(0.0f32, |a, b| a.max(*b))
                    };
                    assert!(at(1.0).max(at(3.0)) > 0.05 * at(2.0), "{name} {pitch} {vel}: octave");
                    assert!(at(1.0).max(at(2.0)) > 0.05 * at(3.0), "{name} {pitch} {vel}: twelfth");
                }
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
        for pitch in [45, 60, 72] {
            let (l, _) = render_note(&patch, SR, pitch, 0.9, 0.9);
            let want = 3.0 * pitch_hz(pitch as f32);
            let cents = 1200.0 * (measured_hz(&l[20000..], want) / want).log2();
            assert!(cents.abs() < 10.0, "{pitch}: {cents:+.1} cents");
        }
    }

    /// Prints for each preset the levels of 14 harmonics in dB, the pitch error early and late in
    /// the note, the peak, the loudness, the time to half the loudness and the ratio of tone to
    /// noise: `cargo test blown_pipe::tests::report -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn report() {
        for i in 0..INFO.presets.len() {
            let (name, patch) = Patch::preset(Kind::BlownPipe, i);
            for pitch in [36, 48, 55, 60, 67, 72, 79, 84, 91] {
                for vel in [0.3, 1.0] {
                    let mut synth = patch.build(SR);
                    let (mut l, mut r) = (vec![0.0; 72000], vec![0.0; 72000]);
                    synth.note_on(pitch, vel);
                    for (l, r) in l.chunks_mut(64).zip(r.chunks_mut(64)) {
                        synth.render(l, r);
                    }
                    let want = pitch_hz(pitch as f32);
                    let sp = crate::dsp::spectrum(&l[30000..30000 + 32768]);
                    let at = |h: usize| {
                        let c = h as f32 * want * 32768.0 / SR;
                        let (a, b) = ((c * 0.975) as usize, (c * 1.025) as usize + 2);
                        sp[a.min(16383)..b.min(16384)].iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-6)
                    };
                    let top = (1..=20).map(at).fold(0.0, f32::max);
                    let row: String = (1..=14).map(|h| format!("{:4.0}", 20.0 * (at(h) / top).log10())).collect();
                    let cents = 1200.0 * (measured_hz(&l[14400..], want) / want).log2();
                    let early = 1200.0 * (measured_hz(&l[2400..], want) / want).log2();
                    let peak = l.iter().fold(0.0f32, |a, b| a.max(b.abs()));
                    let rms = |a: usize| (l[a..a + 960].iter().map(|x| x * x).sum::<f32>() / 960.0).sqrt();
                    let end = rms(48000);
                    let rise = (0..50).find(|n| rms(n * 960) > 0.5 * end).unwrap_or(99) * 20;
                    let all: f32 = sp.iter().map(|x| x * x).sum();
                    let tones: f32 = (1..=60).map(|h| {
                        let c = (h as f32 * want * 32768.0 / SR) as usize;
                        let d = 6 + c / 300;
                        sp[(c - d).min(16383)..(c + d).min(16384)].iter().map(|x| x * x).sum::<f32>()
                    }).sum();
                    let hnr = 10.0 * (tones / (all - tones).max(1e-9)).log10();
                    println!("{name:17}{pitch:3} {vel:.1} {row} | {early:+6.1} {cents:+6.1}c pk {peak:.2} rms {end:.3} {rise}ms hnr {hnr:.0}");
                }
            }
        }
    }

    /// The breath noise has no hiss: above 9 kHz a sustained note is at least 40 dB below its
    /// whole level, in every preset.
    #[test]
    fn breath_noise_is_not_hiss() {
        for i in 0..INFO.presets.len() {
            let (name, patch) = Patch::preset(Kind::BlownPipe, i);
            let (l, _) = render_note(&patch, SR, 60, 1.0, 1.0);
            let sp = crate::dsp::spectrum(&l[14000..14000 + 32768]);
            let power = |x: &[f32]| x.iter().map(|x| x * x).sum::<f32>();
            let high = 10.0 * (power(&sp[(9000.0 * 32768.0 / SR) as usize..]) / power(&sp)).log10();
            assert!(high < -40.0, "{name}: {high:.0} dB");
        }
    }
}
