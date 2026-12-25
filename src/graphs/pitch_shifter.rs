//! The voices of the Granular Pitch Shifter as bars at their pitch, from 24 semitones down to
//! 24 up, with the dry signal in the middle and the repeats of the feedback.

use crate::graph::{Graph, Handle, Look, View};

/// The half-width of a bar on the axis.
const WIDTH: f32 = 0.015;

pub const GRAPHS: &[Graph] = &[Graph::new("", bars, &[
    Handle::new(Some("voice_1.semitones"), Some("voice_1.level"), |v| voice_at(v, 0)).span(1.0, 0.9),
    Handle::new(Some("voice_2.semitones"), Some("voice_2.level"), |v| voice_at(v, 1)).span(1.0, 0.9),
    // The dry signal has the level `1 - mix`.
    Handle::new(None, Some("loop.mix"), |v| (0.5, 0.9 * (1.0 - v.get("loop.mix")))).span(1.0, -0.9),
])
.look(Look::Area)];

fn shift(v: &View, i: usize) -> f32 {
    let id = |n: &str| format!("voice_{}.{n}", i + 1);
    v.get(&id("semitones")) + v.get(&id("fine")) * 0.01
}

fn level(v: &View, i: usize) -> f32 {
    v.get(&format!("voice_{}.level", i + 1))
}

/// The position and height of a voice.
fn voice_at(v: &View, i: usize) -> (f32, f32) {
    ((shift(v, i) + 24.0) / 48.0, 0.9 * level(v, i))
}

/// Bars for the dry signal, for each voice, and for the voices that are shifted again by the
/// feedback, up to three times. The level of a repeat is the product of the levels and of the
/// gain of the loop, `feedback / max(1, sum of levels)`. The wet levels are drawn without the
/// mix, and the delay, pan and tone are not drawn.
fn bars(v: &View, x: f32) -> f32 {
    let bar = |at: f32, h: f32| h * (1.0 - (x - at).abs() / WIDTH).max(0.0);
    let mut top = bar(0.5, 0.9 * (1.0 - v.get("loop.mix")));
    let gain = v.get("loop.feedback") / (level(v, 0) + level(v, 1)).max(1.0);
    let (mut semis, mut h) = ([0.0f32; 8], [1.0f32; 8]);
    let mut count = 1;
    for generation in 1..=3 {
        let mut next = ([0.0f32; 8], [0.0f32; 8], 0);
        for k in 0..count {
            for i in 0..2 {
                let (s, a) = (semis[k] + shift(v, i), h[k] * level(v, i) * if generation > 1 { gain } else { 1.0 });
                next.0[next.2] = s;
                next.1[next.2] = a;
                next.2 += 1;
                top = top.max(bar((s + 24.0) / 48.0, 0.9 * a));
            }
        }
        (semis, h, count) = (next.0, next.1, next.2);
        if gain == 0.0 {
            break;
        }
    }
    top
}
