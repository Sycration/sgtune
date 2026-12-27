//! Step Arpeggiator: the held notes one after the other.

use super::{Ctx, MidiInfo, RATES, rate};
use crate::graph::View;
use crate::music::Note;
use crate::params::{Curve::*, Defs, Unit, choice, p};

const PARAMS: Defs = &[
    choice("Arp", "Order", &["Up", "Down", "Up-Down", "Played", "Random", "Chord"], 0),
    choice("Arp", "Rate", RATES, 9),
    p("Arp", "Octaves", 1.0, 4.0, 1.0, Int, Unit::None),
    p("Steps", "Gate", 0.05, 1.0, 0.8, Lin, Unit::Pct),
    // Whether the order starts again with every new note.
    choice("Steps", "Restart", &["Off", "On"], 1),
    p("Steps", "Accent", 0.0, 1.0, 0.0, Lin, Unit::Pct),
    p("Steps", "Every", 2.0, 16.0, 4.0, Int, Unit::None),
];

pub static INFO: MidiInfo = MidiInfo {
    name: "Step Arpeggiator",
    params: PARAMS,
    presets: &[
        ("Up", &[]),
        ("Down", &[("arp.order", 1.0)]),
        ("Two Octave Climb", &[("arp.order", 2.0), ("arp.octaves", 2.0), ("steps.gate", 0.6)]),
        ("Fast Chip Chord", &[("arp.rate", 11.0), ("steps.gate", 1.0)]),
        ("Triplet Roll", &[("arp.rate", 8.0), ("steps.accent", 0.4), ("steps.every", 3.0)]),
        ("Offbeat Stabs", &[("arp.order", 5.0), ("arp.rate", 6.0), ("steps.gate", 0.35), ("steps.accent", 0.5), ("steps.every", 2.0)]),
        ("Scatter", &[("arp.order", 4.0), ("arp.octaves", 3.0), ("steps.gate", 0.4)]),
    ],
    graphs: &[],
    apply,
};

fn apply(notes: &[Note], v: &View, ctx: &Ctx, out: &mut Vec<Note>) {
    let order = v.get("arp.order") as usize;
    let step = rate(v.get("arp.rate"));
    let octaves = v.get("arp.octaves") as i32;
    let len = ((step as f32 * v.get("steps.gate")) as i64).max(1);
    let restart = v.get("steps.restart") > 0.5;
    let (accent, every) = (v.get("steps.accent"), v.get("steps.every") as usize);

    let mut next = 0;
    let mut held: Vec<&Note> = vec![];
    while let Some(first) = notes.get(next) {
        // The steps are counted from the first note after a rest.
        let mut t = first.start;
        let (mut count, mut place) = (0, 0);
        loop {
            held.retain(|n| n.end() > t);
            let before = held.len();
            while let Some(n) = notes.get(next).filter(|n| n.start <= t) {
                // A note that is shorter than a step is not lost.
                held.push(n);
                next += 1;
            }
            if restart && held.len() > before {
                place = 0;
            }
            if held.is_empty() {
                break;
            }
            // The step is played now, also by a chord that ends before the next one starts.
            let mut all: Vec<Note> = (0..octaves).flat_map(|o| held.iter().filter_map(move |n| n.shifted(o * 12))).collect();
            if order != 3 {
                all.sort_by_key(|n| n.pitch);
            }
            all.dedup_by_key(|n| n.pitch);
            let n = all.len();
            let chosen = match order {
                1 => n - 1 - place % n,
                2 if n > 1 => {
                    let i = place % (2 * n - 2);
                    if i < n { i } else { 2 * n - 2 - i }
                }
                4 => (ctx.chance(t, 0, 1) * n as f32) as usize % n,
                _ => place % n,
            };
            let soft = if count % every == 0 { 1.0 } else { 1.0 - accent };
            let end = held.iter().map(|n| n.end()).max().unwrap_or(t);
            let play = |n: &Note| Note { start: t, len: len.min((end - t).max(1)), ..n.scaled(soft) };
            if order == 5 {
                out.extend(all.iter().map(play));
            } else {
                out.push(play(&all[chosen]));
            }
            if out.len() >= super::MAX_NOTES {
                return;
            }
            count += 1;
            place += 1;
            t += step;
            // After the end of all notes, the steps are counted from the next one.
            if end <= t && notes.get(next).is_none_or(|n| n.start >= end) {
                held.clear();
                break;
            }
        }
    }
}
