//! Note Length Shaper: shorter, longer or equal notes.

use super::{Ctx, MidiInfo, RATES, rate};
use crate::graph::View;
use crate::music::Note;
use crate::params::{Curve::*, Defs, Unit, choice, p};

const PARAMS: Defs = &[
    choice("Length", "Mode", &["Relative", "Fixed"], 0),
    p("Length", "Scale", 0.1, 4.0, 1.0, Exp, Unit::Pct),
    choice("Length", "Fixed", RATES, 9),
];

pub static INFO: MidiInfo = MidiInfo {
    name: "Note Length Shaper",
    params: PARAMS,
    presets: &[
        ("Staccato", &[("length.scale", 0.4)]),
        ("Overlap", &[("length.scale", 1.25)]),
        ("Equal Sixteenths", &[("length.mode", 1.0)]),
        ("Equal Beats", &[("length.mode", 1.0), ("length.fixed", 3.0)]),
    ],
    graphs: &[],
    apply,
};

fn apply(notes: &[Note], v: &View, _: &Ctx, out: &mut Vec<Note>) {
    let fixed = (v.get("length.mode") > 0.5).then(|| rate(v.get("length.fixed")));
    let scale = v.get("length.scale");
    let len = |n: &Note| fixed.unwrap_or(((n.len as f32 * scale).round() as i64).max(1));
    out.extend(notes.iter().map(|n| Note { len: len(n), ..n.clone() }));
}
