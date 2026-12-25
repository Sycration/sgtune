//! The echoes of the Worn Tape Echo over time: the three heads and the repeats through the loop.

use crate::graph::{Graph, Handle, Look, View};

/// The length of the time axis in seconds. The position is the square root of the time, so that
/// short delays have enough room.
const AXIS: f32 = 3.2;
/// The distance of the heads in beats for the choices of `Sync`, at an assumed 120 bpm.
const BEATS: [f32; 7] = [0.0, 0.25, 1.0 / 3.0, 0.5, 0.75, 1.0, 1.5];
/// The active heads for the choices of `Heads`.
const HEADS: [[bool; 3]; 7] = [
    [true, false, false],
    [false, true, false],
    [false, false, true],
    [true, true, false],
    [false, true, true],
    [true, false, true],
    [true, true, true],
];
/// The half-width of an echo on the axis, and the most echoes that are computed.
const WIDTH: f32 = 0.015;
const MAX: usize = 200;

pub const GRAPHS: &[Graph] = &[Graph::new("", echoes, &[
    // The first head. The time goes from 0.02 s to 1 s, exponentially.
    Handle::new(Some("echo.time"), None, |v| (spacing(v).sqrt(), echoes(v, spacing(v).sqrt()))).span(0.48, 1.0),
    // The fourth echo is the first one that has been through the loop for most settings.
    Handle::new(None, Some("echo.feedback"), |v| {
        let x = (4.0 * spacing(v)).sqrt();
        (x, echoes(v, x))
    }).span(1.0, 0.5),
])
.look(Look::Area)];

/// The time between two heads as a part of the axis.
fn spacing(v: &View) -> f32 {
    let secs = match v.get("echo.sync") as usize {
        0 => v.get("echo.time"),
        s => BEATS[s.min(6)] * 0.5,
    };
    secs / AXIS
}

/// The level of the n-th echo. Head `h` reads `h` times the distance behind the write position
/// and has the weight `1 / count`, and the sum is returned with `feedback`. The output is louder
/// by the square root of the count. The loss of highs and the saturation are not drawn.
fn level(v: &View, out: &mut [f32; MAX + 1], upto: usize) {
    let heads = HEADS[(v.get("echo.heads") as usize).min(6)];
    let count = heads.iter().filter(|h| **h).count() as f32;
    let fb = v.get("echo.feedback");
    out[0] = 0.0;
    for m in 1..=upto {
        let mut e = 0.0;
        for (h, on) in heads.iter().enumerate() {
            if *on && m > h {
                e += (if m == h + 1 { 1.0 } else { 0.0 } + fb * out[m - h - 1]) / count;
            }
        }
        out[m] = e;
    }
    out[1..=upto].iter_mut().for_each(|e| *e *= count.sqrt());
}

fn echoes(v: &View, x: f32) -> f32 {
    let s = spacing(v);
    let near = ((x * x / s).round() as usize).min(MAX - 1);
    let mut e = [0.0; MAX + 1];
    level(v, &mut e, (near + 2).min(MAX));
    (near.saturating_sub(2)..=near + 2)
        .filter(|m| (1..=MAX).contains(m))
        .map(|m| (0.9 * e[m]).min(1.0) * (1.0 - (x - (m as f32 * s).sqrt()).abs() / WIDTH).max(0.0))
        .fold(0.0, f32::max)
}
