//! The 3-Band Compressor: the thresholds of the bands over frequency, and the transfer curve of
//! each band.

use crate::graph::{Graph, Handle, View, hz_at, hz_pos};

/// The height of the threshold of a band: -48 dB to 0 dB is 0.8 of the picture.
fn thresh_height(v: &View, band: &str) -> f32 {
    0.1 + 0.8 * v.norm(band)
}

/// The shares of the low, mid and high band at a position of the axis. The magnitudes of the
/// Linkwitz-Riley slopes add up to 1.
fn shares(v: &View, x: f32) -> [f32; 3] {
    let hz = hz_at(x);
    let a = (hz / v.get("crossover.low_freq")).powi(4);
    let b = (hz / v.get("crossover.high_freq")).powi(4);
    [1.0 / (1.0 + a), a / (1.0 + a) / (1.0 + b), a / (1.0 + a) * b / (1.0 + b)]
}

/// The thresholds of the bands, blended over the crossovers.
fn thresholds(v: &View, x: f32) -> f32 {
    let w = shares(v, x);
    w[0] * thresh_height(v, "low.thresh") + w[1] * thresh_height(v, "mid.thresh") + w[2] * thresh_height(v, "high.thresh")
}

/// The centres of the bands on the axis.
fn centres(v: &View) -> [f32; 3] {
    let (low, high) = (hz_pos(v.get("crossover.low_freq")), hz_pos(v.get("crossover.high_freq")));
    [low * 0.5, (low + high) * 0.5, (high + 1.0) * 0.5]
}

/// The transfer graph of one band, from -60 dB to 0 dB at the input and from -72 dB to 12 dB at
/// the output.
macro_rules! band {
    ($group:literal, $live:literal) => {
        Graph::new($group, transfer, &[
            Handle::new(Some("Thresh"), None, |v| {
                let x = (v.get("Thresh") + 60.0) / 60.0;
                (x, transfer(v, x))
            })
            .span(0.8, 1.0),
            Handle::new(None, Some("Ratio"), |v| (1.0, transfer(v, 1.0))).span(1.0, -0.2),
            Handle::new(None, Some("Gain"), |v| (0.04, transfer(v, 0.04))).span(1.0, 24.0 / 84.0),
        ])
        .act(|v, x| (12.0 + 60.0 * x + v.get("Gain")) / 84.0, |v, l| {
            // Loud parts are reduced from the threshold up, and quiet ones raised from there down.
            let (level, thresh) = (1.0 + l.get($live)? / 60.0, 1.0 + v.get("Thresh") / 60.0);
            let knee = 0.05;
            Some(if level > thresh - knee { (thresh - knee, level) } else { (level, thresh - knee) })
        })
        .now(|_, l, line| l.get($live).into_iter().for_each(|level| line(1.0 + level / 60.0)))
    };
}

pub const GRAPHS: &[Graph] = &[
    Graph::new("", thresholds, &[
        // The ranges of 60 Hz to 800 Hz and of 1 kHz to 12 kHz are 0.375 and 0.360 of the axis.
        Handle::new(Some("crossover.low_freq"), None, |v| {
            let x = hz_pos(v.get("crossover.low_freq"));
            (x, thresholds(v, x))
        })
        .span(0.375, 1.0),
        Handle::new(Some("crossover.high_freq"), None, |v| {
            let x = hz_pos(v.get("crossover.high_freq"));
            (x, thresholds(v, x))
        })
        .span(0.36, 1.0),
        Handle::new(None, Some("low.thresh"), |v| (centres(v)[0], thresholds(v, centres(v)[0]))).span(1.0, 0.8),
        Handle::new(None, Some("mid.thresh"), |v| (centres(v)[1], thresholds(v, centres(v)[1]))).span(1.0, 0.8),
        Handle::new(None, Some("high.thresh"), |v| (centres(v)[2], thresholds(v, centres(v)[2]))).span(1.0, 0.8),
    ])
    .look(crate::graph::Look::Area),
    band!("Low", 3),
    band!("Mid", 4),
    band!("High", 5),
];

/// The gain in dB of a band at a level, as in the audio code, with the 6 dB knee and the upward
/// part that fades out below -60 dB.
fn transfer(v: &View, x: f32) -> f32 {
    let level = -60.0 * (1.0 - x);
    let (thresh, ratio, upward) = (v.get("Thresh"), v.get("Ratio"), v.get("Upward"));
    let slope = 1.0 - 1.0 / ratio;
    let knee = |o: f32| {
        if o <= -3.0 {
            0.0
        } else if o < 3.0 {
            (o + 3.0) * (o + 3.0) / 12.0
        } else {
            o
        }
    };
    let over = level - thresh;
    let boost = (upward * slope * knee(-over)).min(12.0) * ((level + 75.0) / 15.0).clamp(0.0, 1.0);
    (level + boost - slope * knee(over) + v.get("Gain") + 72.0) / 84.0
}
