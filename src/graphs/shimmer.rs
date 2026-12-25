//! The climbing stages of the Shimmer Reverb, and the decay with the swell of the bloom.

use crate::graph::{Graph, Handle, Look, View, hz_pos};

/// The pitch ratios of the choices of `Interval`.
const RATIOS: [f32; 4] = [2.0, 1.498_307, 0.5, 4.0];
/// The mean length of the delay lines in seconds at full size.
const LINE: f32 = 0.05485;
/// The frequency of the source, in Hz. The stages are repeated shifts of it.
const SOURCE: f32 = 200.0;
/// The half-width of a stage on the axis.
const WIDTH: f32 = 0.012;
/// The time axis is logarithmic from 10 ms; its length in natural logarithms (70 s).
const SPAN: f32 = 8.854;

pub const GRAPHS: &[Graph] = &[
    Graph::new("", stages, &[
        // The first stage. The height is in dB and goes with the logarithm of the amount.
        Handle::new(None, Some("shimmer.amount"), |v| (hz_pos(SOURCE * ratio(v)), height(v, 1))).span(1.0, 0.5),
    ])
    .look(Look::Area),
    Graph::new("Space", tail, &[
        // The point at -30 dB. The decay goes from 0.3 s to 60 s, which is ln(200) of the axis.
        Handle::new(Some("Decay"), None, |v| (time_pos(v.get("Predelay") + v.get("Decay") * 0.5), 0.475))
            .span(5.298 / SPAN, 1.0),
        Handle::new(Some("Predelay"), None, |v| (time_pos(v.get("Predelay")), 0.95)).span(2.996 / SPAN, 1.0),
        // The level 50 ms after the start, which the bloom lowers.
        Handle::new(None, Some("Bloom"), |v| (time_pos(v.get("Predelay") + 0.05), tail(v, time_pos(v.get("Predelay") + 0.05))))
            .span(1.0, -0.3),
    ])
    .look(Look::Area),
];

fn ratio(v: &View) -> f32 {
    RATIOS[(v.get("shimmer.interval") as usize).min(3)]
}

/// The relative level of stage `n` (0 is the source) in dB, from 0 downwards. Each pass through
/// the loop moves the fraction `(0.8 amount)^2 / 8` of the energy to the next stage, while the
/// loss per pass, which grows with the frequency because of the damping and shrinks above the
/// low cut, is that of the decay time.
fn height(v: &View, n: usize) -> f32 {
    let (decay, size) = (v.get("space.decay"), v.get("space.size"));
    let (damping, low_cut) = (v.get("tone.damping"), v.get("tone.low_cut"));
    let moved = (0.8 * v.get("shimmer.amount")).powi(2) / 8.0;
    let r = ratio(v);
    let mut db = 0.0;
    for j in 1..=n {
        let hz = SOURCE * r.powi(j as i32);
        let low = (hz / low_cut).powi(2);
        let pass = 10f32.powf(-6.0 * LINE * size / decay) / (1.0 + (hz / damping).powi(2)) * low / (1.0 + low);
        db += 10.0 * (moved / (1.0 - pass + moved)).max(1e-9).log10();
    }
    (0.9 + db / 50.0).clamp(0.0, 0.9)
}

/// Peaks at the frequencies of the stages, which are the source shifted again and again.
fn stages(v: &View, x: f32) -> f32 {
    let r = ratio(v);
    (0..8)
        .map(|j| (hz_pos(SOURCE * r.powi(j)), j as usize))
        .filter(|(at, _)| (0.0..=1.0).contains(at) && (x - at).abs() < WIDTH)
        .map(|(at, j)| height(v, j) * (1.0 - (x - at).abs() / WIDTH))
        .fold(0.0, f32::max)
}

fn time_pos(t: f32) -> f32 {
    (t.max(0.01) / 0.01).ln() / SPAN
}

/// The level in dB as height, after the predelay: a fall to -60 dB after the decay time, and
/// for a steady input the swell of the bloom, which is a rise with a time constant of
/// `0.002 + 0.5 bloom` seconds.
fn tail(v: &View, x: f32) -> f32 {
    let t = 0.01 * (x * SPAN).exp() - v.get("Predelay");
    if t < 0.0 {
        return 0.0;
    }
    let rise = 1.0 - (-t / (0.002 + 0.5 * v.get("Bloom"))).exp();
    let db = -60.0 * t / v.get("Decay") + 20.0 * rise.max(1e-6).log10();
    (0.95 * (1.0 + db / 60.0)).clamp(0.0, 0.95)
}
