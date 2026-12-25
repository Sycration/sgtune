//! The response of the 3-Band EQ over the whole audible range.

use crate::graph::{Graph, Handle, View, gain_pos, hz_at, hz_pos};

/// The position of a frequency control: its whole range is a part of the axis.
macro_rules! band {
    ($freq:literal, $gain:literal, $lo:literal, $hi:literal) => {
        Handle::new(Some($freq), Some($gain), |v| (hz_pos(v.get($freq)), 0.5 + v.get($gain) / RANGE))
            // ln(1000) = 6.9078 is the length of the axis.
            .span(ln($hi / $lo) / 6.9078, 36.0 / RANGE)
    };
}

/// The height of the graph in decibels, with 0 dB in the middle.
const RANGE: f32 = 44.0;

/// A natural logarithm for constants.
const fn ln(x: f32) -> f32 {
    let (y, mut term, mut sum, mut n) = ((x - 1.0) / (x + 1.0), 0.0, 0.0, 0);
    while n < 200 {
        term = if n == 0 { y } else { term * y * y };
        sum += 2.0 * term / (2 * n + 1) as f32;
        n += 1;
    }
    sum
}

pub const GRAPHS: &[Graph] = &[Graph::new("", response, &[
    band!("low.freq", "low.gain", 30.0, 600.0),
    band!("mid.freq", "mid.gain", 150.0, 8000.0),
    band!("high.freq", "high.gain", 1500.0, 16000.0),
])];

/// The gain of the three analog prototypes of the Audio EQ Cookbook, multiplied.
fn response(v: &View, x: f32) -> f32 {
    let hz = hz_at(x);
    let shelf = |w: f32, gain: f32| {
        // The low shelf; the high shelf is the same with the frequency ratio inverted.
        let a = 10f32.powf(gain / 40.0);
        let q = (a.sqrt() * w / 0.707).powi(2);
        a * (((a - w * w).powi(2) + q) / ((1.0 - a * w * w).powi(2) + q)).sqrt()
    };
    let bell = |w: f32, gain: f32, width: f32| {
        let a = 10f32.powf(gain / 40.0);
        let flat = (1.0 - w * w).powi(2);
        ((flat + (a * w / width).powi(2)) / (flat + (w / (a * width)).powi(2)).max(1e-9)).sqrt()
    };
    let gain = shelf(hz / v.get("low.freq"), v.get("low.gain"))
        * bell(hz / v.get("mid.freq"), v.get("mid.gain"), v.get("mid.width"))
        * shelf(v.get("high.freq") / hz, v.get("high.gain"));
    gain_pos(gain, 0.5, RANGE)
}
