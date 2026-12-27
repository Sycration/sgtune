//! The wave of the two lines, the course of the distortion and the amplitude envelope of the
//! Phase Distortion Synth.

use crate::{adsr_graph, lfo_graph};
use crate::dsp::{blep, sin1, wrap};
use crate::graph::{ADSR, Graph, Handle, Look, View, adsr, adsr_pos, sine};

pub const GRAPHS: &[Graph] = &[
    Graph::new("", wave, &[
        // The distortion at the start of the note is the amount plus the depth of the envelope.
        Handle::new(Some("dcw.amount"), Some("dcw.env"), |v| (v.norm("dcw.amount"), v.norm("dcw.env")))
            .span(1.0, 1.0),
    ])
    .look(Look::Wave),
    Graph::new("", distortion, &[
        Handle::new(Some("dcw_env.attack"), Some("dcw.amount"), |v| {
            (v.norm("dcw_env.attack") * ADSR[0], peak(v))
        })
        .span(ADSR[0], 0.94),
        Handle::new(Some("dcw_env.decay"), None, |v| {
            (v.norm("dcw_env.attack") * ADSR[0] + v.norm("dcw_env.decay") * ADSR[1], settled(v))
        })
        .span(ADSR[1], 1.0),
        Handle::new(Some("dcw_env.release"), Some("dcw.amount"), |v| {
            let [a, d, s, r] = ADSR;
            (v.norm("dcw_env.attack") * a + v.norm("dcw_env.decay") * d + s + v.norm("dcw_env.release") * r, v.get("dcw.amount") * 0.94)
        })
        .span(ADSR[3], 0.94),
    ])
    .now(|v, l, line| {
        if let Some(at) = l.get(1) {
            line(adsr_pos(v.norm("dcw_env.attack"), v.norm("dcw_env.decay"), v.norm("dcw_env.release"), at));
        }
    }),
    adsr_graph!("Amp env", 0, "Attack", "Decay", "Sustain", "Release"),
    lfo_graph!("LFO", 2, "Rate", |_: &View| 1.0, [], sine),
];

/// The phase increment of middle C at 48 kHz; the edge of a bend is not narrower than three samples.
const DT: f32 = 261.63 / 48000.0;

fn cos1(psi: f32) -> f32 {
    sin1(psi + 0.25)
}

/// One line for the phase `ph` and distortion `d`, as in the synth.
fn line(kind: usize, ph: f32, d: f32) -> f32 {
    let edge = (0.5 * (1.0 - d)).max(3.0 * DT).min(0.5);
    match kind {
        0 => cos1(if ph < edge { ph * 0.5 / edge } else { 0.5 + (ph - edge) * 0.5 / (1.0 - edge) }),
        1 => cos1(if ph < 0.5 { (ph / edge).min(0.5) } else { 0.5 + ((ph - 0.5) / edge).min(0.5) }),
        2 => cos1(if ph < 0.5 { ph * (1.0 + d) } else { 0.5 * (1.0 + d) + (ph - 0.5) * (1.0 - d) }),
        _ => {
            let res = (1.0 + d * 11.0).min(0.4 / DT).max(1.0);
            let c = cos1(res * ph);
            if kind == 3 { c * (1.0 - ph) + 0.5 * blep(ph, DT) } else { c * (0.5 - 0.5 * cos1(ph)) }
        }
    }
}

/// Two cycles of the sum of both lines at the highest distortion of a note (the envelope at its
/// peak, no velocity or LFO), centred in the stereo field. The ring modulation fades to the product.
fn wave(v: &View, x: f32) -> f32 {
    let d = (v.get("dcw.amount") + v.get("dcw.env")).clamp(0.0, 1.0);
    let r2 = ((v.get("line_2.semi") + v.get("line_2.detune") / 100.0) / 12.0).exp2();
    let r1 = (v.get("line_1.detune") / 1200.0).exp2();
    let x1 = line(v.get("line_1.wave") as usize, wrap(2.0 * x * r1), d) * v.get("line_1.level");
    let x2 = line(v.get("line_2.wave") as usize, wrap(2.0 * x * r2), d) * v.get("line_2.level");
    let ring = v.get("mix.ring");
    let y = (1.0 - ring) * (x1 + x2) * 0.7 + ring * x1 * x2 * 1.4 * 0.7;
    0.5 + 0.45 * y.clamp(-1.0, 1.0)
}

/// The distortion over time: the amount plus the envelope times its depth. The release returns
/// the envelope to 0, so the distortion rests at the amount.
fn distortion(v: &View, x: f32) -> f32 {
    let env = adsr(v.norm("dcw_env.attack"), v.norm("dcw_env.decay"), v.get("dcw_env.sustain"), v.norm("dcw_env.release"), x);
    // `adsr` is scaled to 0.94 of the height.
    (v.get("dcw.amount") + v.get("dcw.env") * env / 0.94).clamp(0.0, 1.0) * 0.94
}

fn peak(v: &View) -> f32 {
    (v.get("dcw.amount") + v.get("dcw.env")).clamp(0.0, 1.0) * 0.94
}

fn settled(v: &View) -> f32 {
    (v.get("dcw.amount") + v.get("dcw.env") * v.get("dcw_env.sustain")).clamp(0.0, 1.0) * 0.94
}
