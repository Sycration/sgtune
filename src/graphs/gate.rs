//! The Noise Gate: the gain over the input level, and the gain over time.

use crate::graph::{Graph, Handle, View};

/// The lowest level of the level axis, in dB.
const LOW: f32 = -70.0;
/// The range of the gain axis in dB. The top of the drawing is 0 dB.
const DEPTH: f32 = 60.0;

pub const GRAPHS: &[Graph] = &[
    Graph::new("", time, &[
        // The widths are those of `time_marks` with the range at -60 dB.
        Handle::new(Some("timing.attack"), None, |v| (time_marks(v)[1], height(0.0))).span(0.18, 1.0),
        Handle::new(Some("timing.hold"), None, |v| (time_marks(v)[3], height(0.0))).span(0.2, 1.0),
        Handle::new(Some("timing.release"), None, |v| (time_marks(v)[4], height(v.get("level.range")))).span(0.28, 1.0),
    ])
    .now(|v, l, line| {
        let [open, attack, off, hold, release] = time_marks(v);
        if let Some(at) = l.get(2) {
            let (from, to) = if at <= 1.0 { (open, attack) } else if at < 3.0 { (off, hold) } else { (hold, release) };
            let part = if at <= 1.0 { at } else { at.fract() };
            line(from + (to - from) * part);
        }
    }),
    Graph::new("Level", level, &[
        Handle::new(Some("Threshold"), None, |v| ((v.get("Threshold") - LOW) / -LOW, height(0.0))),
        Handle::new(None, Some("Range"), |v| (0.5 * close_pos(v), height(v.get("Range")))).span(1.0, 0.88),
        Handle::new(Some("Hysteresis"), None, |v| (close_pos(v), height(v.get("Range")))).span(-12.0 / -LOW, 1.0),
    ])
    .act(|_, _| height(0.0), |_, l| Some((1.0 - l.get(1)? / LOW, 1.0)))
    .now(|_, l, line| l.get(1).into_iter().for_each(|level| line(1.0 - level / LOW))),
];

/// The height of a gain in dB, with a margin at the bottom and the top.
fn height(gain_db: f32) -> f32 {
    0.06 + 0.88 * (1.0 + gain_db / DEPTH).clamp(0.0, 1.0)
}

/// The position of the level at which the gate closes.
fn close_pos(v: &View) -> f32 {
    ((v.get("Threshold") - v.get("Hysteresis") - LOW) / -LOW).max(0.0)
}

/// The gain in dB at a level. Between the closing and the opening level, which is the
/// hysteresis, the gain depends on the direction of the level; it is drawn as a ramp.
fn level(v: &View, x: f32) -> f32 {
    let (thr, hyst, range) = (v.get("Threshold"), v.get("Hysteresis"), v.get("Range"));
    let level = LOW * (1.0 - x);
    height(if level >= thr {
        0.0
    } else if level <= thr - hyst {
        range
    } else {
        range * (thr - level) / hyst
    })
}

/// The positions in time of the opening, the end of the attack, the fall of the input, the end
/// of the hold and the end of the release. The gain moves by 60 dB in the attack or release
/// time, so a smaller range takes proportionally less time. The widths are by the position of
/// each time in its range, not to scale.
fn time_marks(v: &View) -> [f32; 5] {
    let s = (-v.get("level.range") / DEPTH).clamp(0.0, 1.0);
    let open = 0.04;
    let attack = open + (0.02 + 0.18 * v.norm("timing.attack")) * s;
    let off = attack + 0.15;
    let hold = off + 0.2 * v.norm("timing.hold");
    let release = hold + (0.02 + 0.28 * v.norm("timing.release")) * s;
    [open, attack, off, hold, release]
}

/// The gain over time after a signal that starts, then stops.
fn time(v: &View, x: f32) -> f32 {
    let [open, attack, off, hold, release] = time_marks(v);
    let range = v.get("level.range");
    height(if x < open {
        range
    } else if x < attack {
        range * (1.0 - (x - open) / (attack - open).max(1e-4))
    } else if x < hold.max(off) {
        0.0
    } else if x < release {
        range * (x - hold) / (release - hold).max(1e-4)
    } else {
        range
    })
}
