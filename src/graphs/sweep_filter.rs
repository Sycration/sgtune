//! The response of the Resonant Sweep Filter, and the sweep of its cutoff over time.

use crate::graph::{Graph, Handle, Look, Pass, View, filter_gain, gain_pos, hz_at, hz_pos};

/// The length of the time axis in seconds.
const AXIS: f32 = 4.0;
/// The length of a cycle in beats for the choices of `Sync`; the first is unused.
const BEATS: [f32; 10] = [0.0, 4.0, 2.0, 1.0, 0.5, 0.25, 1.5, 0.75, 1.0 / 3.0, 1.0 / 6.0];

pub const GRAPHS: &[Graph] = &[
    Graph::new("", response, &[
        // The cutoff goes from 40 Hz to 16 kHz, which is ln(400) of the axis ln(1000). The
        // height follows the peak only roughly; it is not exact for the band-pass.
        Handle::new(Some("filter.cutoff"), Some("filter.reso"), |v| (hz_pos(v.get("filter.cutoff")), 0.5 + 0.4 * v.get("filter.reso")))
            .span(0.867, 0.4),
    ])
    .look(Look::Area)
    .now(|_, l, line| l.get(1).into_iter().for_each(|hz| line(hz_pos(hz)))),
    Graph::new("", sweep, &[
        // The maximum of the first cycle. The span of the rate is the slope at 0.5 Hz, and
        // the position is the reciprocal of the rate. Four octaves of ln(1000) at full depth.
        Handle::new(Some("sweep.rate"), Some("sweep.depth"), |v| {
            let top = hz_pos(v.get("filter.cutoff") * (4.0 * v.get("sweep.depth")).exp2());
            (peak(v) / (rate(v) * AXIS), top)
        })
        .span(-0.75, 0.4013),
        Handle::new(None, Some("filter.cutoff"), |v| (middle(v) / (rate(v) * AXIS), hz_pos(v.get("filter.cutoff")))).span(1.0, 0.867),
    ])
    .now(|v, l, line| l.cycle(0, rate(v) * AXIS).into_iter().for_each(line)),
];

/// The gain of one or two stages of the state-variable filter at the cutoff. The resonance
/// is `0.85 reso` in the audio code. Drive and the movement of the cutoff are not drawn.
fn response(v: &View, x: f32) -> f32 {
    let (hz, cut, reso) = (hz_at(x), v.get("filter.cutoff"), v.get("filter.reso") * 0.85);
    let pass = match v.get("filter.type") as usize {
        0 => Pass::Low,
        1 => Pass::Band,
        _ => Pass::High,
    };
    let one = filter_gain(pass, cut, reso, hz);
    let gain = if v.get("filter.slope") >= 0.5 { one * one } else { one };
    gain_pos(gain, 0.6, 60.0)
}

/// The rate in Hz, at an assumed 120 bpm for the synced values.
fn rate(v: &View) -> f32 {
    match v.get("sweep.sync") as usize {
        0 => v.get("sweep.rate"),
        s => 2.0 / BEATS[s.min(9)],
    }
}

/// The phase in cycles of the highest cutoff, taken at the end of the cycle for the sawtooth.
fn peak(v: &View) -> f32 {
    if v.get("sweep.wave") < 0.5 { 0.25 } else { 1.0 }
}

/// The phase at which the LFO is 0.
fn middle(v: &View) -> f32 {
    if v.get("sweep.wave") == 1.0 { 0.75 } else { 0.5 }
}

/// The LFO as in the audio code: sine, triangle, rising and falling sawtooth.
fn lfo(kind: usize, ph: f32) -> f32 {
    let ph = ph - ph.floor();
    match kind {
        0 => (ph * std::f32::consts::TAU).sin(),
        1 => 4.0 * (ph - 0.5).abs() - 1.0,
        2 => 2.0 * ph - 1.0,
        _ => 1.0 - 2.0 * ph,
    }
}

/// The cutoff over time, `Cutoff * 2^(4 depth lfo)`. The follower of the input level and the
/// offset of the right channel are not drawn.
fn sweep(v: &View, x: f32) -> f32 {
    let oct = 4.0 * v.get("sweep.depth") * lfo(v.get("sweep.wave") as usize, rate(v) * AXIS * x);
    hz_pos(v.get("filter.cutoff") * oct.exp2())
}
