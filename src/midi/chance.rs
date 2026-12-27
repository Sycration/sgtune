//! Note Chance Gate: leaves notes out at random.

use super::{Ctx, MidiInfo};
use crate::graph::View;
use crate::music::Note;
use crate::params::{Curve::*, Defs, Unit, choice, p, pct};

const PARAMS: Defs = &[
    pct("Chance", "Play", 0.7),
    choice("Chance", "Decide per", &["Note", "Chord"], 0),
    // Another selection of notes with the same settings.
    p("Chance", "Seed", 0.0, 99.0, 0.0, Int, Unit::None),
];

pub static INFO: MidiInfo = MidiInfo {
    name: "Note Chance Gate",
    params: PARAMS,
    presets: &[("Most", &[]), ("Half", &[("chance.play", 0.5)]), ("Few", &[("chance.play", 0.2)]), ("Whole Chords", &[("chance.decide_per", 1.0)])],
    graphs: &[],
    apply,
};

fn apply(notes: &[Note], v: &View, ctx: &Ctx, out: &mut Vec<Note>) {
    let (play, seed) = (v.get("chance.play"), v.get("chance.seed") as u32);
    let chord = v.get("chance.decide_per") > 0.5;
    let on = |n: &&Note| ctx.chance(n.start, if chord { 0 } else { n.pitch }, seed) < play;
    out.extend(notes.iter().filter(on).cloned());
}
