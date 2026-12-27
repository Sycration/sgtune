//! Note Echo: repeats of each note, which can climb or fall through the scale.

use super::{Ctx, MidiInfo, RATES, rate};
use crate::graph::{Graph, Handle, Look, View};
use crate::music::Note;
use crate::params::{Curve::*, Defs, Unit, choice, p, pct};

const PARAMS: Defs = &[
    choice("Echo", "Time", RATES, 4),
    p("Echo", "Repeats", 1.0, 16.0, 3.0, Int, Unit::None),
    pct("Echo", "Decay", 0.35),
    p("Echo", "Climb", -7.0, 7.0, 0.0, Int, Unit::None),
    choice("Echo", "Dry", &["Off", "On"], 1),
];

pub static INFO: MidiInfo = MidiInfo {
    name: "Note Echo",
    params: PARAMS,
    presets: &[
        ("Dotted", &[]),
        ("Climbing Thirds", &[("echo.time", 6.0), ("echo.climb", 2.0), ("echo.repeats", 4.0), ("echo.decay", 0.2)]),
        ("Falling Scale", &[("echo.time", 9.0), ("echo.climb", -1.0), ("echo.repeats", 7.0), ("echo.decay", 0.12)]),
        ("Long Tail", &[("echo.time", 3.0), ("echo.repeats", 8.0), ("echo.decay", 0.25)]),
        ("Late Answer", &[("echo.time", 1.0), ("echo.repeats", 1.0), ("echo.climb", 4.0), ("echo.decay", 0.3)]),
    ],
    graphs: &[Graph::new("", level, &[
        Handle::new(None, Some("echo.decay"), |v| (1.5 / 17.0, 1.0 - v.get("echo.decay"))).span(1.0, -1.0),
        Handle::new(Some("echo.repeats"), None, |v| ((v.get("echo.repeats") + 0.5) / 17.0, 0.0)).span(15.0 / 17.0, 1.0),
    ])
    .look(Look::Bars(17))],
    apply,
};

/// The velocity of the note and of each repeat.
fn level(v: &View, x: f32) -> f32 {
    let i = (x * 17.0).floor();
    match i {
        _ if i > v.get("echo.repeats") => 0.0,
        0.0 => v.get("echo.dry"),
        _ => (1.0 - v.get("echo.decay")).powf(i),
    }
}

fn apply(notes: &[Note], v: &View, ctx: &Ctx, out: &mut Vec<Note>) {
    let time = rate(v.get("echo.time"));
    let repeats = v.get("echo.repeats") as i64;
    let keep = 1.0 - v.get("echo.decay");
    let climb = v.get("echo.climb") as i32;
    let first = if v.get("echo.dry") > 0.5 { 0 } else { 1 };
    for n in notes {
        for i in first..=repeats {
            let level = keep.powi(i as i32);
            // Repeats that are too soft to be heard are left out.
            if n.vel as f32 * level < 1.0 {
                break;
            }
            // The played note is kept when it is not in the scale.
            let pitch = if climb == 0 || i == 0 { Some(n.pitch) } else { ctx.key.degree(n.pitch, climb * i as i32) };
            let Some(pitch) = pitch else { break };
            out.push(Note { start: n.start + i * time, pitch, ..n.scaled(level) });
        }
    }
}
