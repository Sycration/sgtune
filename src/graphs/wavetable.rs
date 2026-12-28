//! The waves of the oscillators, the filter response and the envelopes of the Wavetable Morph Synth. The LFOs
//! and remap curves are drawn by `src/ui/shape.rs`.

use crate::dsp::{sin1, tanh, wrap};
use crate::graph::{Graph, Handle, Look, View, gain_pos, hz_at, hz_pos, wave};
use crate::modulation::bend;
use crate::synth::filter_models::response;
use crate::synth::wavetable::{REMAP, sync_ratio, warp};
use crate::synth::wavetable_bank::{FRAMES, bank, size};
use std::cell::RefCell;

/// The widths of the attack, hold, decay, sustain and release at the ends of their ranges. The hold always has a
/// small width, so that its handle is apart from the one of the attack.
const PARTS: [f32; 5] = [0.24, 0.12, 0.24, 0.12, 0.24];

/// The ends of the parts of an envelope.
fn ends(v: &View) -> [f32; 5] {
    let a = v.norm("Attack") * PARTS[0];
    let h = a + 0.03 + v.norm("Hold") * (PARTS[1] - 0.03);
    let d = h + v.norm("Decay") * PARTS[2];
    let s = d + PARTS[3];
    [a, h, d, s, s + v.norm("Release") * PARTS[4]]
}

fn env(v: &View, x: f32) -> f32 {
    let [a, h, d, s, r] = ends(v);
    let level = v.get("Sustain");
    let part = |from: f32, to: f32| ((x - from) / (to - from).max(1e-6)).clamp(0.0, 1.0);
    0.94 * if x < a {
        bend(part(0.0, a), v.get("Att Curve"))
    } else if x < h {
        1.0
    } else if x < d {
        1.0 + (level - 1.0) * bend(part(h, d), v.get("Dec Curve"))
    } else if x < s {
        level
    } else {
        level * (1.0 - bend(part(s, r), v.get("Rel Curve")))
    }
}

macro_rules! envelope {
    ($group:literal, $live:literal) => {
        Graph::new($group, env, &[
            Handle::new(Some("Attack"), None, |v| (ends(v)[0], 0.94)).span(PARTS[0], 1.0),
            Handle::new(Some("Hold"), None, |v| (ends(v)[1], 0.94)).span(PARTS[1] - 0.03, 1.0),
            Handle::new(Some("Decay"), Some("Sustain"), |v| (ends(v)[2], v.get("Sustain") * 0.94)).span(PARTS[2], 0.94),
            Handle::new(Some("Release"), None, |v| (ends(v)[4], 0.0)).span(PARTS[4], 1.0),
        ])
        .now(|v, l, line| {
            if let Some(at) = l.get($live) {
                let e = ends(v);
                let i = (at as usize).min(4);
                let from = if i == 0 { 0.0 } else { e[i - 1] };
                line(from + (e[i] - from) * (at - i as f32));
            }
        })
    };
}

macro_rules! oscillator {
    ($group:literal, $live:literal) => {
        Graph::new($group, osc, &[
            Handle::new(Some("Position"), Some("Level"), |v| (v.norm("Position"), 0.5 + 0.45 * v.get("Level"))).span(1.0, 0.45),
        ])
        .now(|_, l, line| l.get($live).into_iter().for_each(&mut *line))
    };
}

pub const GRAPHS: &[Graph] = &[
    oscillator!("Osc A", 13),
    oscillator!("Osc B", 14),
    Graph::new("Sub", |v, x| 0.5 + 0.45 * sub(v.get("Wave") as usize, x * 2.0) * v.get("Level"), &[
        Handle::new(None, Some("Level"), |v| (0.12, 0.5 + 0.45 * sub(v.get("Wave") as usize, 0.24) * v.get("Level"))).span(1.0, 0.45),
    ])
    .look(Look::Wave),
    Graph::new("Filter", filter, &[
        // The range of 30 Hz to 18 kHz is 0.926 of the axis.
        Handle::new(Some("Cutoff"), Some("Reso"), |v| (hz_pos(v.get("Cutoff")), 0.25 + 0.65 * v.get("Reso"))).span(0.926, 0.65),
    ])
    .look(Look::Area)
    .now(|_, l, line| l.get(12).into_iter().for_each(|hz| line(hz_pos(hz)))),
    envelope!("Env 1", 0),
    envelope!("Env 2", 1),
    envelope!("Env 3", 2),
    envelope!("Env 4", 3),
];

fn sub(kind: usize, t: f32) -> f32 {
    match kind {
        0 => sin1(t),
        1 => tanh(2.2 * sin1(t)),
        2 => wave(1, t),
        3 => wave(2, t),
        4 => wave(3, t),
        _ => if wrap(t) < 0.25 { 1.0 } else { -0.33 },
    }
}

/// The wave of a table at a position from 0 to 1, from a level with 64 harmonics.
fn table_at(table: usize, pos: f32, x: f32) -> f32 {
    const MIP: usize = 2;
    let at = pos.clamp(0.0, 1.0) * (FRAMES - 1) as f32;
    let i = (at as usize).min(FRAMES - 2);
    let n = size(MIP);
    let k = ((wrap(x) * n as f32) as usize).min(n - 1) + 1;
    let (a, b) = (bank().frame(table, i, MIP)[k], bank().frame(table, i + 1, MIP)[k]);
    a + (b - a) * (at - i as f32)
}

/// Two cycles of the oscillator at the set position, without connections, unison and pitch. The warps with a
/// second oscillator are not drawn, and a remap is drawn without its curve, which is a parameter of another group.
fn osc(v: &View, x: f32) -> f32 {
    let line = std::array::from_fn(|i| (i as f32 / REMAP as f32).min(1.0));
    let (kind, amt) = (v.get("Warp") as usize, v.get("Warp Amt"));
    let amt = if (1..=3).contains(&kind) { sync_ratio(amt) } else { amt };
    let (at, factor) = warp(kind, amt, wrap(x * 2.0), 0.02, &line);
    let y = table_at(v.get("Table") as usize, v.get("Position"), at) * factor * v.get("Level");
    0.5 + 0.45 * y.clamp(-1.0, 1.0)
}

/// The settings of a filter and its response.
type Kept = ([u32; 4], Vec<f32>);

/// The response at the set cutoff, before the connections and the key tracking.
fn filter(v: &View, x: f32) -> f32 {
    thread_local! {
        static KEPT: RefCell<Kept> = const { RefCell::new(([0; 4], Vec::new())) };
    }
    let set = [v.get("Type"), v.get("Cutoff"), v.get("Reso"), v.get("Var")];
    KEPT.with_borrow_mut(|k| {
        let key = set.map(f32::to_bits);
        if k.0 != key || k.1.is_empty() {
            *k = (key, response(set[0] as usize, set[1], set[2], set[3]));
        }
        let at = (hz_at(x) / 24000.0 * k.1.len() as f32).min(k.1.len() as f32 - 1.001);
        let i = at as usize;
        gain_pos(k.1[i] + (k.1[i + 1] - k.1[i]) * (at - i as f32), 0.6, 60.0)
    })
}
