//! The drawbars of the Drawbar Tonewheel Organ, the percussion decay, the preamp and the tone.

use crate::graph::{Graph, Handle, Look, View, filter_gain, gain_pos, hz_at, hz_pos, Pass, sine};
use crate::lfo_graph;

/// A drawbar from 0 to 8 as a bar. Its height is the position, as on a real drawbar.
macro_rules! bar {
    ($name:literal, $i:literal, $n:literal) => {
        Handle::new(None, Some($name), |v| (($i as f32 + 0.5) / $n as f32, v.norm($name)))
    };
}

pub const GRAPHS: &[Graph] = &[
    Graph::new("Bars low", |v, x| bars(v, x, &["16'", "5 1/3'", "8'", "4'"]), &[
        bar!("16'", 0, 4),
        bar!("5 1/3'", 1, 4),
        bar!("8'", 2, 4),
        bar!("4'", 3, 4),
    ])
    .look(Look::Bars(4)),
    Graph::new("Bars high", |v, x| bars(v, x, &["2 2/3'", "2'", "1 3/5'", "1 1/3'", "1'"]), &[
        bar!("2 2/3'", 0, 5),
        bar!("2'", 1, 5),
        bar!("1 3/5'", 2, 5),
        bar!("1 1/3'", 3, 5),
        bar!("1'", 4, 5),
    ])
    .look(Look::Bars(5)),
    Graph::new("Percussion", percussion, &[
        // The handle is at the fall to one half (-6 dB); the span is ln(30) / ln(300).
        Handle::new(Some("Decay"), None, |v| ((0.15 * v.get("Decay") / 0.01).ln() / 5.704, 0.45 * v.get("Level"))).span(0.596, 1.0),
        Handle::new(None, Some("Level"), |v| (0.02, 0.9 * v.get("Level") * (-4.6 * time(0.02) / v.get("Decay")).exp())).span(1.0, 0.9),
    ])
    .look(Look::Area)
    .now(|v, l, line| {
        if let Some(level) = l.get(0) {
            // The time after which the level is reached.
            let t = -v.get("Decay") * level.clamp(1e-6, 1.0).ln() / 4.6;
            line((t.max(0.01) / 0.01).ln() / 5.704);
        }
    }),
    lfo_graph!("Scanner", 1, "Rate", |v: &View| v.norm("Depth"), ["Depth"], sine),
    Graph::new("Preamp", drive, &[
        Handle::new(None, Some("Drive"), |v| (0.55, drive(v, 0.55))).span(1.0, 0.05),
    ]),
    Graph::new("Preamp", tone, &[
        // The range of 1 kHz to 16 kHz is 0.401 of the axis.
        Handle::new(Some("Tone"), None, |v| (hz_pos(v.get("Tone")), tone(v, hz_pos(v.get("Tone"))))).span(0.401, 1.0),
    ])
    .look(Look::Area),
    Graph::new("Rotary", crossover, &[
        // The range of 300 Hz to 1.5 kHz is 0.233 of the axis.
        Handle::new(Some("Crossover"), None, |v| (hz_pos(v.get("Crossover")), crossover(v, hz_pos(v.get("Crossover")))))
            .span(0.233, 1.0),
    ]),
];

/// The height of a drawbar of the group, found by the position in it.
fn bars(v: &View, x: f32, names: &[&str]) -> f32 {
    let i = ((x * names.len() as f32) as usize).min(names.len() - 1);
    v.norm(names[i])
}

/// The decaying harmonic after a key press, on a logarithmic time axis from 10 ms to 3 s. The
/// decay time is the time for a fall by 40 dB; the drawn height is the amplitude. The mode is
/// not considered, so that the curve is also drawn while the percussion is off.
fn percussion(v: &View, x: f32) -> f32 {
    0.9 * v.get("Level") * (-4.6 * time(x) / v.get("Decay")).exp()
}

fn time(x: f32) -> f32 {
    0.01 * 300f32.powf(x)
}

/// The characteristic of the overdrive for an input from -1 to 1, blended with the dry signal
/// in the same way as in the sound.
fn drive(v: &View, x: f32) -> f32 {
    let d = v.get("Drive");
    let g = 1.0 + 9.0 * d;
    let wet = (d * 8.0).min(1.0);
    let i = x * 2.0 - 1.0;
    0.5 + 0.5 * (i + wet * ((g * i).tanh() * g.powf(-0.6) - i))
}

/// The one-pole low-pass of the tone control.
fn tone(v: &View, x: f32) -> f32 {
    let w = hz_at(x) / v.get("Tone");
    gain_pos((1.0 / (1.0 + w * w)).sqrt(), 0.8, 40.0)
}

/// The crossover between drum and horn: the larger of the two filters, 12 dB per octave each.
fn crossover(v: &View, x: f32) -> f32 {
    let (hz, c) = (hz_at(x), v.get("Crossover"));
    let low = filter_gain(Pass::Low, c, 0.0, hz);
    let high = filter_gain(Pass::High, c, 0.0, hz);
    gain_pos(low.max(high), 0.8, 20.0)
}
