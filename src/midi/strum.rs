//! Chord Strummer: the notes of a chord shortly after each other.

use super::{Ctx, MidiInfo};
use crate::graph::View;
use crate::music::Note;
use crate::params::{Curve::*, Defs, Unit, choice, p};

const PARAMS: Defs = &[
    choice("Strum", "Direction", &["Up", "Down", "Alternate"], 0),
    p("Strum", "Time", 0.001, 0.25, 0.02, Exp, Unit::Sec),
    p("Strum", "Slope", -1.0, 1.0, 0.0, Lin, Unit::Pct),
];

pub static INFO: MidiInfo = MidiInfo {
    name: "Chord Strummer",
    params: PARAMS,
    presets: &[
        ("Soft Strum", &[("strum.slope", -0.3)]),
        ("Down and Up", &[("strum.direction", 2.0), ("strum.time", 0.014)]),
        ("Slow Harp", &[("strum.time", 0.11)]),
        ("Late Bass", &[("strum.direction", 1.0), ("strum.time", 0.045), ("strum.slope", 0.3)]),
    ],
    graphs: &[],
    apply,
};

fn apply(notes: &[Note], v: &View, ctx: &Ctx, out: &mut Vec<Note>) {
    let time = v.get("strum.time");
    let slope = v.get("strum.slope");
    // Notes with the same start are sorted by pitch.
    for (k, chord) in notes.chunk_by(|a, b| a.start == b.start).enumerate() {
        let down = match v.get("strum.direction") as usize {
            0 => false,
            1 => true,
            _ => k % 2 == 1,
        };
        for (i, n) in chord.iter().enumerate() {
            let i = if down { chord.len() - 1 - i } else { i };
            let late = ctx.ticks(time * i as f32);
            let at = i as f32 / (chord.len() - 1).max(1) as f32;
            let vel = if slope < 0.0 { 1.0 + slope * at } else { 1.0 - slope * (1.0 - at) };
            // The end stays, but a short note is not lost.
            let len = (n.len - late).max(n.len.min(60));
            let n = if chord.len() > 1 { n.scaled(vel) } else { n.clone() };
            out.push(Note { start: n.start + late, len, ..n });
        }
    }
}
