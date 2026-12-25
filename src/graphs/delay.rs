//! The echoes of the Ping-Pong Delay over time.

use crate::graph::{Graph, Handle, Look, View};

/// The length of the time axis in beats. The position is the square root of the time, so that
/// short delays have enough room.
const AXIS: f32 = 6.0;
/// The delay times in beats, in the order of the choices of `Time`.
const BEATS: [f32; 7] = [0.25, 1.0 / 3.0, 0.5, 0.75, 1.0, 1.5, 2.0];
/// The half-width of an echo on the axis.
const WIDTH: f32 = 0.015;

pub const GRAPHS: &[Graph] = &[Graph::new("", echoes, &[
    // The second echo has the height of the feedback.
    Handle::new(Some("echo.time"), Some("echo.feedback"), |v| ((2.0 * spacing(v)).sqrt(), 0.9 * v.get("echo.feedback")))
        .span(0.53, 0.9 * 0.95),
])
.look(Look::Area)];

/// The time between two echoes as a part of the axis.
fn spacing(v: &View) -> f32 {
    BEATS[(v.get("echo.time") as usize).min(6)] / AXIS
}

/// Echoes at multiples of the time, each one `feedback` times as high as the one before. The
/// tempo is assumed to be 120 bpm only for the axis, which is in beats. The side of the echo,
/// the tone and the mix are not drawn.
fn echoes(v: &View, x: f32) -> f32 {
    let (s, fb) = (spacing(v), v.get("echo.feedback"));
    let near = (x * x / s).round() as i32;
    (near - 2..=near + 2)
        .filter(|k| (1..=48).contains(k))
        .map(|k| 0.9 * fb.powi(k - 1) * (1.0 - (x - (k as f32 * s).sqrt()).abs() / WIDTH).max(0.0))
        .fold(0.0, f32::max)
}
