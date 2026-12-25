//! The output limiter. It is always last on the master and is not part of the effect list, so
//! that the output cannot clip whatever is in the chains.

use crate::dsp::Ring;

const CEIL: f32 = 0.966;

pub struct Limiter {
    lines: [Ring; 2],
    look: usize,
    peaks: Vec<f32>,
    at: usize,
    gain: f32,
    sr: f32,
    /// Lowest gain in the last block, for the gain-reduction meter.
    pub reduction: f32,
}

impl Limiter {
    pub fn new(sr: f32) -> Self {
        let look = (sr * 0.003) as usize;
        Self {
            lines: [Ring::new(look), Ring::new(look)],
            look,
            peaks: vec![0.0; look + 1],
            at: 0,
            gain: 1.0,
            sr,
            reduction: 1.0,
        }
    }

    /// The lookahead in frames, by which the whole output is delayed.
    pub fn latency(&self) -> usize {
        self.look
    }

    pub fn run(&mut self, l: &mut [f32], r: &mut [f32]) {
        let rel = 1.0 - (-1.0 / (0.09 * self.sr)).exp();
        let att = 1.0 - (-5.0 / self.look as f32).exp();
        self.reduction = 1.0;
        for (l, r) in l.iter_mut().zip(r) {
            self.lines[0].push(*l);
            self.lines[1].push(*r);
            self.peaks[self.at] = l.abs().max(r.abs());
            self.at = (self.at + 1) % self.peaks.len();
            let peak = self.peaks.iter().fold(0.0f32, |a, b| a.max(*b));
            let want = if peak > CEIL { CEIL / peak } else { 1.0 };
            self.gain += (want - self.gain) * if want < self.gain { att } else { rel };
            // The clamp catches the last fraction of a dB left by the smoothed attack.
            *l = (self.lines[0].tap(self.look) * self.gain).clamp(-0.99, 0.99);
            *r = (self.lines[1].tap(self.look) * self.gain).clamp(-0.99, 0.99);
            self.reduction = self.reduction.min(self.gain);
        }
    }
}
