//! Scale Quantizer: moves notes into a scale.

use super::{Ctx, MidiInfo};
use crate::graph::View;
use crate::music::{Key, NAMES, Note, SCALES};
use crate::params::{Defs, choice};

/// `Song` and the names of all scales.
const SCALE: [&str; SCALES.len() + 1] = {
    let mut a = ["Song"; SCALES.len() + 1];
    let mut i = 0;
    while i < SCALES.len() {
        a[i + 1] = SCALES[i].0;
        i += 1;
    }
    a
};
const ROOT: [&str; 13] = {
    let mut a = ["Song"; 13];
    let mut i = 0;
    while i < 12 {
        a[i + 1] = NAMES[i];
        i += 1;
    }
    a
};

const PARAMS: Defs = &[
    choice("Scale", "Root", &ROOT, 0),
    choice("Scale", "Scale", &SCALE, 0),
    choice("Notes", "Others", &["Nearest", "Up", "Down", "Remove"], 0),
];

pub static INFO: MidiInfo = MidiInfo {
    name: "Scale Quantizer",
    params: PARAMS,
    presets: &[("Nearest", &[]), ("Up", &[("notes.others", 1.0)]), ("Down", &[("notes.others", 2.0)]), ("Remove", &[("notes.others", 3.0)])],
    graphs: &[],
    apply,
};

fn apply(notes: &[Note], v: &View, ctx: &Ctx, out: &mut Vec<Note>) {
    let own = |id: &str, song: u8| (v.get(id) as u8).checked_sub(1).unwrap_or(song);
    let key = Key { root: own("scale.root", ctx.key.root), scale: own("scale.scale", ctx.key.scale) };
    let ways: &[i32] = match v.get("notes.others") as usize {
        0 => &[-1, 1],
        1 => &[1],
        2 => &[-1],
        _ => &[],
    };
    for n in notes {
        let near = (0..12).flat_map(|d| ways.iter().map(move |w| d * w));
        let mut tries = std::iter::once(0).chain(near).filter_map(|d| n.shifted(d));
        out.extend(tries.find(|n| key.contains(n.pitch)));
    }
}
