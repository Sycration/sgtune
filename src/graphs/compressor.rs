//! The transfer curve of the Stereo Compressor: output level over input level.

use super::detector;
use crate::graph::{Graph, Handle, View};
use crate::live::Live;

/// The lowest level of both axes and the highest output level, which is clipped, in dB.
const LOW: f32 = -60.0;
const TOP: f32 = 12.0;

pub const GRAPHS: &[Graph] = &[TRANSFER, detector::GRAPH];

const TRANSFER: Graph = Graph::new("", transfer, &[
    // The range of -48 dB to 0 dB is 0.8 of the input axis.
    Handle::new(Some("dynamics.threshold"), None, |v| {
        let x = (v.get("dynamics.threshold") - LOW) / -LOW;
        (x, transfer(v, x))
    })
    .span(0.8, 1.0),
    Handle::new(None, Some("dynamics.ratio"), |v| (1.0, transfer(v, 1.0))).span(1.0, -0.2),
    Handle::new(None, Some("dynamics.makeup"), |v| (0.04, transfer(v, 0.04))).span(1.0, 24.0 / (TOP - LOW)),
])
.act(|v, x| height(out_db(v, LOW * (1.0 - x), false)), |_, l| Some((0.0, level_pos(l))))
.now(|_, l, line| line(level_pos(l)));

/// The position of the level by which the effect is controlled, after its filter.
fn level_pos(l: &Live) -> f32 {
    1.0 - l.get(1).unwrap_or(l.key()) / LOW
}

/// The output level in dB for an input level, with the soft knee, makeup gain and mix of the
/// effect, or without a reduction. The attack and release times are not part of a static curve.
fn out_db(v: &View, level: f32, reduce: bool) -> f32 {
    let slope = if reduce { 1.0 - 1.0 / v.get("dynamics.ratio") } else { 0.0 };
    let over = level - v.get("dynamics.threshold");
    let reduction = slope
        * if over <= -3.0 {
            0.0
        } else if over < 3.0 {
            (over + 3.0) * (over + 3.0) / 12.0
        } else {
            over
        };
    // The mix is a blend of gain factors, as in the audio code.
    let gain = 1.0 + (10f32.powf((v.get("dynamics.makeup") - reduction) / 20.0) - 1.0) * v.get("dynamics.mix");
    level + 20.0 * gain.max(1e-6).log10()
}

fn transfer(v: &View, x: f32) -> f32 {
    height(out_db(v, LOW * (1.0 - x), true))
}

fn height(level: f32) -> f32 {
    (level - LOW) / (TOP - LOW)
}
