//! Chip Pulse Synth: an 8-bit console style voice.
//!
//! One oscillator per voice with stepped waveforms: pulse with duty 12.5, 25, 50 or 75 %
//! (band-limited edges), a 16-level stepped triangle, and two LFSR noise generators. The noise
//! clock follows the played pitch; the long 15-bit register gives hiss, the short 5-bit one
//! (period 31 clocks) repeats at the pitch itself and sounds like a buzzing tone.
//!
//! Everything that moves is counted in "frames" of control blocks like the hardware: an arpeggio
//! (octave, major, minor or fifth) steps through its notes at a fixed rate, a linear pitch sweep
//! runs for a set time, vibrato fades in after a delay, and the volume envelope can be quantized
//! to 16, 8 or 4 levels. The arpeggio, the sweep and the vibrato are off at the defaults.

use super::{Info, Mode, Poly, Synth, Voice};
use crate::dsp::{Env, EnvRates, OnePole, osc, pitch_hz, sin1, wrap};
use crate::live::Report;
use crate::params::{Curve::*, Defs, Smooth, Unit, choice, p, pct, secs};

/// Frames between updates of modulation, envelope rates and smoothed parameters.
const CTRL: usize = 16;
/// Duty of the four pulse waves.
const DUTY: [f32; 4] = [0.125, 0.25, 0.5, 0.75];
/// Level of every wave, so that thin pulses are not much quieter than the square.
const GAIN: [f32; 7] = [0.62, 0.8, 1.0, 0.8, 1.0, 0.8, 0.8];
/// Semitone offsets of the arpeggios, `Off` first.
const ARP: [&[f32]; 5] = [&[0.0], &[0.0, 12.0], &[0.0, 4.0, 7.0], &[0.0, 3.0, 7.0], &[0.0, 7.0]];
/// Number of levels of the quantized envelope; 0 is smooth.
const LEVELS: [f32; 4] = [0.0, 16.0, 8.0, 4.0];

const WAVE: usize = 0;
const OCTAVE: usize = 1;
const FINE: usize = 2;
const ATTACK: usize = 3;
const DECAY: usize = 4;
const SUSTAIN: usize = 5;
const RELEASE: usize = 6;
const STEPS: usize = 7;
const ARP_MODE: usize = 8;
const ARP_RATE: usize = 9;
const SWEEP: usize = 10;
const SWEEP_TIME: usize = 11;
const VIB_RATE: usize = 12;
const VIB_DEPTH: usize = 13;
const VIB_DELAY: usize = 14;
const MODE: usize = 15;
const VELOCITY: usize = 16;
const TONE: usize = 17;
const LEVEL: usize = 18;

const PARAMS: Defs = &[
    choice("Osc", "Wave", &["Pulse 12.5%", "Pulse 25%", "Pulse 50%", "Pulse 75%", "Triangle", "Noise", "Buzz Noise"], 2),
    p("Osc", "Octave", -2.0, 2.0, 0.0, Int, Unit::None),
    p("Osc", "Fine", -50.0, 50.0, 0.0, Lin, Unit::Cent),
    secs("Env", "Attack", 0.001, 2.0, 0.001),
    secs("Env", "Decay", 0.005, 4.0, 0.3),
    pct("Env", "Sustain", 0.8),
    secs("Env", "Release", 0.005, 3.0, 0.06),
    choice("Env", "Steps", &["Smooth", "16 levels", "8 levels", "4 levels"], 0),
    choice("Arp", "Chord", &["Off", "Octave", "Major", "Minor", "Fifth"], 0),
    p("Arp", "Rate", 2.0, 60.0, 30.0, Exp, Unit::Hz),
    p("Sweep", "Amount", -24.0, 24.0, 0.0, Int, Unit::Semi),
    secs("Sweep", "Time", 0.01, 2.0, 0.15),
    p("Vibrato", "Rate", 1.0, 14.0, 6.0, Exp, Unit::Hz),
    p("Vibrato", "Depth", 0.0, 2.0, 0.0, Cube, Unit::Semi),
    p("Vibrato", "Delay", 0.0, 1.5, 0.25, Cube, Unit::Sec),
    choice("Voice", "Mode", &["Poly", "Mono", "Legato"], 0),
    pct("Voice", "Velocity", 0.5),
    p("Voice", "Tone", 1000.0, 16000.0, 12000.0, Exp, Unit::Hz),
    pct("Voice", "Level", 0.7),
];

pub static INFO: Info = Info {
    name: "Chip Pulse Synth",
    params: PARAMS,
    presets: &[
        ("Square Lead", &[("vibrato.depth", 0.3), ("vibrato.delay", 0.3), ("env.sustain", 0.85), ("voice.mode", 2.0)]),
        ("Thin Pulse Bass", &[
            ("osc.wave", 1.0), ("osc.octave", -1.0), ("env.decay", 0.18), ("env.sustain", 0.45),
            ("env.release", 0.04), ("voice.mode", 1.0),
        ]),
        ("Triangle Bass", &[("osc.wave", 4.0), ("osc.octave", -1.0), ("env.sustain", 1.0), ("env.release", 0.03)]),
        ("Arp Major", &[
            ("osc.wave", 1.0), ("arp.chord", 2.0), ("arp.rate", 24.0), ("env.sustain", 0.7),
            ("env.release", 0.1), ("voice.level", 0.6),
        ]),
        ("Laser Zap", &[
            ("osc.wave", 0.0), ("sweep.amount", -24.0), ("sweep.time", 0.18), ("env.decay", 0.22),
            ("env.sustain", 0.0), ("env.release", 0.03),
        ]),
        ("Noise Hat", &[
            ("osc.wave", 5.0), ("osc.octave", 2.0), ("env.decay", 0.05), ("env.sustain", 0.0),
            ("env.release", 0.02), ("voice.level", 0.6),
        ]),
        ("Stair Pluck", &[
            ("osc.wave", 2.0), ("env.steps", 2.0), ("env.decay", 0.35), ("env.sustain", 0.0),
            ("env.release", 0.1), ("vibrato.depth", 0.2), ("vibrato.delay", 0.0),
        ]),
    ],
    pads: &[],
    tabs: &[],
    mods: None,
    shapes: &[],
    home: 60,
    graphs: crate::graphs::chip::GRAPHS,
    make: |sr| Box::new(Chip::new(sr)),
};

/// One step of a linear feedback shift register: 15 bits when long, 5 bits (period 31) when short.
#[inline]
fn lfsr_step(s: u16, short: bool) -> u16 {
    if short {
        let s = (s & 31).max(1);
        (s >> 1) | (((s ^ (s >> 2)) & 1) << 4)
    } else {
        let s = (s & 0x7fff).max(1);
        (s >> 1) | (((s ^ (s >> 1)) & 1) << 14)
    }
}

struct V {
    pitch: u8,
    vel: f32,
    amp: Env,
    ph: f32,
    /// Phase increment per frame, from the pitch with arpeggio, sweep and vibrato.
    dt: f32,
    /// Seconds since the note was started, counted at control rate.
    age: f32,
    vib_ph: f32,
    lfsr: u16,
    /// Fraction of a noise clock that has passed.
    nacc: f32,
    /// The held noise sample.
    held: f32,
    lp: OnePole,
    fresh: bool,
}

impl Voice for V {
    fn start(&mut self, pitch: u8, vel: f32, legato: bool) {
        self.pitch = pitch;
        self.vel = vel;
        if self.amp.idle() {
            self.fresh = true;
            self.ph = 0.0;
            self.lfsr = 0x7fff;
            self.held = 1.0;
            self.lp = OnePole(0.0);
        }
        if !legato {
            self.amp.trigger();
            self.age = 0.0;
            self.vib_ph = 0.0;
        }
    }
    fn release(&mut self) {
        self.amp.release();
    }
    fn idle(&self) -> bool {
        self.amp.idle()
    }
}

struct Chip {
    sr: f32,
    par: Smooth,
    poly: Poly<V>,
    /// Frames since the last control update; kept across `render` calls.
    tick: usize,
    env: EnvRates,
    tone_k: f32,
}

impl Chip {
    fn new(sr: f32) -> Self {
        Self {
            sr,
            par: Smooth::new(PARAMS),
            poly: Poly::new(8, |_| V {
                pitch: 60,
                vel: 0.0,
                amp: Env::default(),
                ph: 0.0,
                dt: 0.0,
                age: 0.0,
                vib_ph: 0.0,
                lfsr: 0x7fff,
                nacc: 0.0,
                held: 1.0,
                lp: OnePole(0.0),
                fresh: true,
            }),
            tick: 0,
            env: EnvRates::new(0.01, 0.1, 1.0, 0.1, sr),
            tone_k: 1.0,
        }
    }

    fn control(&mut self) {
        self.par.step();
        let v = &self.par.now;
        self.env = EnvRates::new(v[ATTACK], v[DECAY], v[SUSTAIN], v[RELEASE], self.sr);
        self.tone_k = OnePole::coef(v[TONE], self.sr);
    }

    /// Updates the time of a voice and returns its phase increment.
    fn increment(&self, vo: &mut V, advance: bool) -> f32 {
        let v = &self.par.now;
        let step = CTRL as f32 / self.sr;
        if advance {
            vo.age += step;
            vo.vib_ph = wrap(vo.vib_ph + v[VIB_RATE] * step);
        }
        let notes = ARP[(v[ARP_MODE] as usize).min(4)];
        let arp = notes[(vo.age * v[ARP_RATE]) as usize % notes.len()];
        let sweep = v[SWEEP] * (vo.age / v[SWEEP_TIME]).min(1.0);
        let fade = ((vo.age - v[VIB_DELAY]) * 8.0).clamp(0.0, 1.0);
        let vib = sin1(vo.vib_ph) * v[VIB_DEPTH] * fade;
        let semis = vo.pitch as f32 + v[OCTAVE] * 12.0 + v[FINE] * 0.01 + arp + sweep + vib;
        (pitch_hz(semis) / self.sr).min(0.45)
    }
}

impl Synth for Chip {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.par.set(v, jump);
        let mode = [Mode::Poly, Mode::Mono, Mode::Legato][(v[MODE] as usize).min(2)];
        if mode != self.poly.mode {
            self.poly.release_all();
            self.poly.mode = mode;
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

    // The envelope, and the time since the start of the note in seconds.
    fn live(&self, out: &mut Report) {
        if let Some(vo) = self.poly.latest() {
            (out[0], out[1]) = (vo.amp.at(self.par.now[SUSTAIN]), vo.age);
        }
    }
}

impl Chip {
    fn voices(&mut self, l: &mut [f32], r: &mut [f32], ctl: bool) {
        let wave = (self.par.now[WAVE] as usize).min(6);
        let levels = LEVELS[(self.par.now[STEPS] as usize).min(3)];
        let vamt = self.par.now[VELOCITY];
        let level = self.par.now[LEVEL] * 0.5 * GAIN[wave];
        let k = self.tone_k;
        // The voices are taken out of the pool so that `increment` can borrow the parameters.
        let mut voices = std::mem::take(&mut self.poly.voices);
        for vo in &mut voices {
            if vo.amp.idle() {
                continue;
            }
            if ctl || vo.fresh {
                vo.dt = self.increment(vo, ctl);
                vo.fresh = false;
            }
            let gain = level * (1.0 - vamt + vamt * vo.vel);
            for (l, r) in l.iter_mut().zip(r.iter_mut()) {
                vo.ph = wrap(vo.ph + vo.dt);
                let x = match wave {
                    0..=3 => osc(1, vo.ph, vo.dt, DUTY[wave]),
                    4 => {
                        // Sixteen steps, like a 4-bit triangle channel.
                        let t = osc(2, vo.ph, vo.dt, 0.0);
                        ((t + 1.0) * 7.5).round() / 7.5 - 1.0
                    }
                    _ => {
                        vo.nacc += (vo.dt * 31.0).min(1.0);
                        if vo.nacc >= 1.0 {
                            vo.nacc -= 1.0;
                            vo.lfsr = lfsr_step(vo.lfsr, wave == 6);
                            vo.held = if vo.lfsr & 1 == 1 { 1.0 } else { -1.0 };
                        }
                        vo.held
                    }
                };
                let mut a = vo.amp.next(&self.env);
                if levels > 0.0 {
                    a = (a * levels).round() / levels;
                }
                let s = vo.lp.lp(x, k) * a * gain;
                *l += s;
                *r += s;
            }
        }
        self.poly.voices = voices;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_have_full_period() {
        let period = |short: bool, start: u16| {
            let mut s = lfsr_step(start, short);
            let mut n = 1;
            while s != start {
                s = lfsr_step(s, short);
                n += 1;
            }
            n
        };
        assert_eq!(period(true, 1), 31);
        assert_eq!(period(false, 1), 32767);
    }
}
