//! The floor plan of the Ray-Traced Room Reverb, and the decay time at each frequency.

use crate::fx::room_reverb::simulation::{CENTRES, decay_times, outline};
use crate::graph::{Graph, Handle, Look, View, hz_at};

pub const GRAPHS: &[Graph] = &[
    Graph::new("", plan, &[
        Handle::new(Some("source.source_x"), Some("source.source_y"), |v| {
            (place(v.get("source.source_x")), place(v.get("source.source_y")))
        })
        .span(PLAN, PLAN),
        Handle::new(Some("microphones.mic_x"), Some("microphones.mic_y"), |v| {
            (place(v.get("microphones.mic_x")), place(v.get("microphones.mic_y")))
        })
        .span(PLAN, PLAN),
    ])
    .look(Look::Mirror),
    Graph::new("", decay, &[]).look(Look::Area),
];

/// The part of the graph that is taken by the room.
const PLAN: f32 = 0.92;

fn place(x: f32) -> f32 {
    0.5 + (x - 0.5) * PLAN
}

/// The wall on the left, seen from above. The other one is its mirror image.
fn plan(v: &View, x: f32) -> f32 {
    let x = (x - 0.5) / PLAN + 0.5;
    if (0.0..=1.0).contains(&x) { 0.5 + PLAN / 2.0 * outline(v.get("room.shape") as usize, x) } else { 0.0 }
}

/// The time for a fall of 60 dB, on a logarithmic axis from 0.05 s to 20 s.
fn decay(v: &View, x: f32) -> f32 {
    let size = ["room.length", "room.width", "room.height"].map(|n| v.get(n));
    let materials = ["surfaces.walls", "surfaces.floor", "surfaces.ceiling"].map(|n| v.get(n) as usize);
    let times = decay_times(v.get("room.shape") as usize, size, materials);
    // The bands are two octaves apart.
    let band = ((hz_at(x) / CENTRES[0]).log2() / 2.0).clamp(0.0, 2.999);
    let (i, part) = (band as usize, band.fract());
    let time = times[i] * (times[i + 1] / times[i]).powf(part);
    ((time / 0.05).ln() / 400f32.ln()).clamp(0.0, 1.0)
}
