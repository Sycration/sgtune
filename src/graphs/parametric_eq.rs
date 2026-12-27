//! The response of the 8-Band Parametric EQ over the whole audible range, with a handle per band.

use crate::fx::eq::{biquad, response as gain_at};
use crate::fx::parametric_eq::{PER_BAND, shape};
use crate::graph::{Graph, Handle, View, gain_pos, hz_at, hz_pos};

/// The height of the graph in decibels, with 0 dB in the middle.
const RANGE: f32 = 44.0;

macro_rules! band {
    ($n:literal) => {
        Handle::new(Some(concat!("band_", $n, ".freq")), Some(concat!("band_", $n, ".gain")), |v| {
            let at = ($n - 1) * PER_BAND;
            let gain = if shape(v[at]).is_some_and(|s| s.has_gain()) { v[at + 2] } else { 0.0 };
            (hz_pos(v[at + 1]), 0.5 + gain / RANGE)
        })
        .span(1.0, 36.0 / RANGE)
    };
}

pub const GRAPHS: &[Graph] = &[Graph::new("", response, &[
    band!(1), band!(2), band!(3), band!(4), band!(5), band!(6), band!(7), band!(8),
])];

pub fn response(v: &View, x: f32) -> f32 {
    const SR: f32 = 48000.0;
    let hz = hz_at(x);
    let bands = v.v.chunks(PER_BAND).filter_map(|b| Some(gain_at(&biquad(shape(b[0])?, b[1], b[2], b[3], SR), hz / SR)));
    gain_pos(bands.product(), 0.5, RANGE)
}
