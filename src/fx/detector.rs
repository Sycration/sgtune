//! The filter of a control signal, for effects that are controlled by a level.
//!
//! Only the signal that is measured is filtered, not the one that is heard. Without the low
//! frequencies, for example, a compressor is not triggered by the bass. The parameters are those
//! of [`PARAMS`], and their graph is [`crate::graphs::detector::GRAPH`].

use crate::dsp::{Svf, SvfK};
use crate::params::{Curve::*, ParamDef, Unit, p};

/// To be placed at the end of a parameter table. At the end of its range, a filter is off.
pub const PARAMS: [ParamDef; 2] = [
    p("Detector", "Low Cut", LOWEST, 10000.0, LOWEST, Exp, Unit::Hz),
    p("Detector", "High Cut", 100.0, HIGHEST, HIGHEST, Exp, Unit::Hz),
];
const LOWEST: f32 = 20.0;
const HIGHEST: f32 = 20000.0;

/// Whether the filters are used at these frequencies. There is a small margin, since the ends of
/// the ranges are only approached by smoothed values.
pub fn active(low: f32, high: f32) -> (bool, bool) {
    (low > LOWEST * 1.02, high < HIGHEST / 1.02)
}

/// A low cut and a high cut with 12 dB per octave each, for both channels.
pub struct Detector {
    sr: f32,
    filters: [[Svf; 2]; 2],
    k: [SvfK; 2],
    on: (bool, bool),
    /// The highest level, which falls by 120 dB per second.
    peak: f32,
    fall: f32,
}

impl Detector {
    pub fn new(sr: f32) -> Self {
        Self {
            sr,
            filters: Default::default(),
            k: Default::default(),
            on: (false, false),
            peak: 0.0,
            fall: 10f32.powf(-6.0 / sr),
        }
    }

    /// Sets the frequencies, once for each part of a block.
    pub fn set(&mut self, low: f32, high: f32) {
        self.on = active(low, high);
        self.k = [low, high].map(|hz| SvfK::damped(hz, std::f32::consts::SQRT_2, self.sr));
    }

    /// Returns the level of a frame after the filters: the louder one of both sides.
    #[inline]
    pub fn level(&mut self, (l, r): (f32, f32)) -> f32 {
        let mut x = [l, r];
        for (x, [low, high]) in x.iter_mut().zip(&mut self.filters) {
            // A filter that is off is kept running, so that there is no jump when it is turned on.
            let cut = low.run(*x, &self.k[0]).2;
            *x = if self.on.0 { cut } else { *x };
            let cut = high.run(*x, &self.k[1]).0;
            *x = if self.on.1 { cut } else { *x };
        }
        let level = x[0].abs().max(x[1].abs());
        self.peak = level.max(self.peak * self.fall);
        level
    }

    /// The level in dB, for the graphs.
    pub fn shown(&self) -> f32 {
        20.0 * self.peak.max(1e-6).log10()
    }

    pub fn reset(&mut self) {
        *self = Self { k: self.k, on: self.on, ..Self::new(self.sr) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::sin1;
    use crate::graph::{View, hz_pos};
    use crate::graphs::detector::{RANGE, ZERO, response};

    #[test]
    fn the_filter_is_as_drawn() {
        const DEFS: &[ParamDef] = &PARAMS;
        for (low, high) in [(20.0, 20000.0), (200.0, 20000.0), (20.0, 500.0), (300.0, 3000.0)] {
            for hz in [40.0, 200.0, 500.0, 1000.0, 4000.0] {
                let mut d = Detector::new(48000.0);
                d.set(low, high);
                let level = |i: usize| (0.0, sin1((i as f32 * hz / 48000.0).fract()));
                let top = (0..48000).map(|i| (i, d.level(level(i)))).filter(|x| x.0 > 24000).fold(0.0f32, |a, x| a.max(x.1));
                let y = response(&View { defs: DEFS, v: &[low, high], whole: false }, hz_pos(hz));
                let drawn = (y - ZERO) * RANGE;
                // At high frequencies, the digital filter is a little steeper than the drawn one.
                assert!((20.0 * top.log10() - drawn).abs() < 0.7, "{low} {high} {hz}: {top} {drawn}");
            }
        }
    }
}
