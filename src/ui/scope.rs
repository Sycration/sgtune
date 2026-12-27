//! The display of the effect "Oscilloscope / Vectorscope".

use super::{Dots, Rgb, Ui, rect};
use crate::app::App;
use crate::dsp::db;
use ratatui::layout::Rect;

/// `v` are the parameters of the effect and `id` is that of its slot.
pub fn draw(app: &mut App, ui: &mut Ui, r: Rect, color: Rgb, id: u32, v: &[f32]) {
    app.watch = id;
    let shared = &app.audio.link.shared;
    let sr = app.audio.sr;
    // A trigger is looked for in 50 ms before the shown part, for tones down to 20 Hz.
    let n = ((v[0] * sr) as usize).max(4);
    let [l, right] = shared.watched(n + (sr * 0.05) as usize);
    // Cells are half as wide as they are high.
    let side = (r.height * 2).min(r.width * 2 / 5);
    let a = rect(r.x, r.y, r.width - side - 1, r.height);
    vector(ui, rect(r.right() - side, r.y, side, r.height), color, &l, &right, v[4] == 0.0, db(v[5]));

    let mix = |k: f32| -> Vec<f32> { l.iter().zip(&right).map(|(a, b)| (a + b * k) * 0.5).collect() };
    let start = match v[1] as usize {
        0 => trigger(&mix(1.0), n, 1.0),
        1 => trigger(&mix(1.0), n, -1.0),
        _ => l.len() - n,
    };
    let (t, gain) = (ui.t, db(v[3]));
    let top = rect(a.x, a.y, a.width, a.height / 2);
    let low = rect(a.x, a.y + top.height, a.width, a.height - top.height);
    ui.fill(a, t.panel);
    match v[2] as usize {
        1 => {
            trace(ui, a, &l[start..], n, gain, color);
            trace(ui, a, &right[start..], n, gain, t.accent);
        }
        k => {
            let (x, y) = if k == 0 { (l, right) } else { (mix(1.0), mix(-1.0)) };
            trace(ui, top, &x[start..], n, gain, color);
            trace(ui, low, &y[start..], n, gain, t.accent);
        }
    }
}

/// The latest place at which the signal passes zero upwards and is followed by `n` samples. The
/// signal has to have been clearly below zero before, so noise around zero is ignored.
fn trigger(x: &[f32], n: usize, sign: f32) -> usize {
    let end = x.len() - n;
    let low = -0.2 * x.iter().fold(0.0f32, |a, b| a.max(b.abs()));
    let (mut armed, mut found) = (false, end);
    for (i, x) in x[..=end.min(x.len() - 1)].iter().enumerate() {
        let x = x * sign;
        if armed && x >= 0.0 {
            (armed, found) = (false, i);
        }
        armed |= x < low;
    }
    found
}

/// The first `n` samples over the whole width.
fn trace(ui: &mut Ui, a: Rect, x: &[f32], n: usize, gain: f32, color: Rgb) {
    let t = ui.t;
    if a.height == 0 || a.width == 0 {
        return;
    }
    for i in 0..a.width {
        ui.put(a.x + i, a.y + a.height / 2, "─", t.line);
    }
    let mut d = Dots::new(a);
    let (w, h) = (d.w() as usize, d.h() as f32 - 1.0);
    let at = |i: usize| i as f32 * (n - 1) as f32 / w as f32;
    let y = |v: f32| ((0.5 - (v * gain).clamp(-1.0, 1.0) * 0.5) * h).round() as i32;
    let value = |p: f32| {
        let i = p as usize;
        x[i] + (x[(i + 1).min(n - 1)] - x[i]) * p.fract()
    };
    for i in 0..w {
        // All samples between two columns are covered, including the values at both edges.
        let (from, to) = (at(i), at(i + 1));
        let ends = [value(from), value(to)];
        let inner = &x[(from as usize + 1).min(to as usize)..to as usize];
        let (lo, hi) = inner.iter().chain(&ends).fold((f32::MAX, f32::MIN), |a, v| (a.0.min(*v), a.1.max(*v)));
        d.vline(i as i32, y(hi), y(lo));
    }
    d.draw(ui, |_, _| color);
}

/// The last 50 ms as points, with the correlation of both sides below: to the right for signals
/// that are alike and to the left for opposite ones.
fn vector(ui: &mut Ui, a: Rect, color: Rgb, l: &[f32], r: &[f32], rotated: bool, gain: f32) {
    let t = ui.t;
    ui.fill(a, t.panel);
    if a.width < 4 || a.height < 3 {
        return;
    }
    let plot = rect(a.x, a.y, a.width, a.height - 1);
    let mut axes = Dots::new(plot);
    let mut d = Dots::new(plot);
    let (cx, cy) = (d.w() / 2, d.h() / 2);
    let radius = (cx.min(cy) - 1) as f32;
    let spot = |l: f32, r: f32| {
        let (x, y) = if rotated { ((r - l) * 0.5, (l + r) * 0.5) } else { (l, r) };
        (cx + (x.clamp(-1.0, 1.0) * radius).round() as i32, cy - (y.clamp(-1.0, 1.0) * radius).round() as i32)
    };
    for i in (-(radius as i32)..=radius as i32).step_by(2) {
        let v = i as f32 / radius;
        for (x, y) in [spot(v, 0.0), spot(0.0, v)] {
            axes.set(x, y);
        }
    }
    axes.draw(ui, |_, _| t.line);
    let last = l.len().min(r.len()).min(2400);
    let points = || l[l.len() - last..].iter().zip(&r[r.len() - last..]);
    // Cells with more points are brighter.
    let mut count = vec![0u32; plot.width as usize * plot.height as usize];
    for (l, r) in points() {
        let (x, y) = spot(l * gain, r * gain);
        d.set(x, y);
        if let Some(c) = count.get_mut(y as usize / 4 * plot.width as usize + x as usize / 2) {
            *c += 1;
        }
    }
    let (ll, rr, lr) = points().fold((0.0, 0.0, 0.0), |s, (l, r)| (s.0 + l * l, s.1 + r * r, s.2 + l * r));
    if ll + rr > 1e-9 {
        d.draw(ui, |x, y| {
            let c = count[y as usize * plot.width as usize + x as usize] as f32;
            t.panel.mix(color, (0.45 + c / 24.0).min(1.0))
        });
    }
    let same: f32 = if ll * rr > 1e-18 { lr / (ll * rr).sqrt() } else { 0.0 };
    ui.rail(rect(a.x, a.bottom() - 1, a.width, 1), 0.5, same.clamp(-1.0, 1.0) * 0.5 + 0.5, if same < 0.0 { t.rec } else { color }, t.line);
}

#[test]
fn traces_start_at_the_same_phase() {
    let sine = |shift: usize| (0..3000).map(|i| crate::dsp::sin1((i + shift) as f32 / 400.0)).collect::<Vec<_>>();
    for shift in [0, 37, 155, 333] {
        let (x, up) = (sine(shift), trigger(&sine(shift), 600, 1.0));
        assert!(x[up].abs() < 0.02 && x[up + 100] > 0.99 && (2000..=2400).contains(&up));
        assert!(x[trigger(&x, 600, -1.0) + 100] < -0.99);
    }
    assert_eq!(trigger(&[0.0; 3000], 600, 1.0), 2400);
}
