//! The display of the effect "Spectrum Analyzer".

use super::{Dots, Rgb, Ui, rect};
use crate::app::App;
use crate::dsp::spectrum_with;
use crate::graph::{hz_at, hz_pos};
use crate::music::NAMES;
use ratatui::layout::Rect;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::time::Instant;

/// The cosine series of the windows.
const WINDOWS: [&[f32]; 5] = [
    &[0.5, 0.5],
    &[0.54, 0.46],
    &[0.35875, 0.48829, 0.14128, 0.01168],
    &[0.215_578_95, 0.416_631_58, 0.277_263_16, 0.083_578_95, 0.006_947_37],
    &[1.0],
];
/// The time that is covered by the spectrogram, in seconds.
const SPAN: f32 = 8.0;
/// The fall of the peaks in dB per second.
const FALL: f32 = 12.0;
const FLOOR: f32 = -160.0;

/// What is kept between frames.
#[derive(Default)]
struct State {
    /// The effect and the settings with which the magnitudes were made.
    key: (u32, Vec<f32>, u16),
    at: Option<Instant>,
    /// The magnitudes of both signals after smoothing.
    mags: [Vec<f32>; 2],
    /// The highest levels in dB, one for each column of dots.
    peaks: Vec<f32>,
    /// The rows of the spectrogram, from new to old, with levels in dB for each cell. The first
    /// is still being filled.
    rows: VecDeque<Vec<f32>>,
    row_secs: f32,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

/// `v` are the parameters of the effect and `id` is that of its slot.
pub fn draw(app: &mut App, ui: &mut Ui, r: Rect, color: Rgb, id: u32, v: &[f32]) {
    app.watch = id;
    let sr = app.audio.sr;
    let n = 1024usize << v[5] as usize;
    let [l, right] = app.audio.link.shared.watched(n);
    let mix = |k: f32| -> Vec<f32> { l.iter().zip(&right).map(|(a, b)| (a + b * k) * 0.5).collect() };
    let signals = match v[1] as usize {
        0 => vec![mix(1.0)],
        1 => vec![l, right],
        _ => vec![mix(1.0), mix(-1.0)],
    };
    let new = signals.iter().map(|x| spectrum_with(x, WINDOWS[v[6] as usize]));
    STATE.with_borrow_mut(|s| {
        // The gain and the range can be changed without a new start.
        let settings = [v[1], v[2], v[5], v[6], v[8]].to_vec();
        if s.key != (id, settings.clone(), r.width) {
            *s = State { key: (id, settings, r.width), ..State::default() };
        }
        let secs = s.at.map_or(0.0, |t| t.elapsed().as_secs_f32()).min(1.0);
        s.at = Some(Instant::now());
        let part = if v[7] < 0.001 { 1.0 } else { 1.0 - (-secs / v[7]).exp() };
        for (old, new) in s.mags.iter_mut().zip(new) {
            if old.len() == new.len() {
                old.iter_mut().zip(new).for_each(|(a, b)| *a += (b - *a) * part);
            } else {
                *old = new;
            }
        }
        show(s, ui, r, color, v, sr, secs);
    });
}

fn show(s: &mut State, ui: &mut Ui, r: Rect, color: Rgb, v: &[f32], sr: f32, secs: f32) {
    let t = ui.t;
    ui.fill(r, t.panel);
    if r.height < 3 {
        return;
    }
    let (gain, range, tilt) = (v[3], v[4], v[8]);
    let count = if v[1] == 0.0 { 1 } else { 2 };
    let a = rect(r.x, r.y, r.width, r.height - 1);
    let dots = r.width as usize * 2;
    let levels: Vec<Vec<f32>> = s.mags[..count].iter().map(|m| columns(m, sr, tilt, dots)).collect();
    let highest: Vec<f32> = (0..dots).map(|i| levels.iter().fold(FLOOR, |a, l| a.max(l[i]))).collect();

    s.peaks.resize(dots, FLOOR);
    let fall = if v[2] == 1.0 { FALL * secs } else { 0.0 };
    s.peaks.iter_mut().zip(&highest).for_each(|(p, x)| *p = (*p - fall).max(*x));

    let view = v[0] as usize;
    let top = match view {
        0 => a.height,
        1 => 0,
        _ => a.height.div_ceil(2),
    };
    let pos = |db: f32| ((db + gain + range) / range).clamp(0.0, 1.0);
    if top > 0 {
        let a = rect(a.x, a.y, a.width, top);
        let mut grid = Dots::new(a);
        let (w, h) = (grid.w(), grid.h());
        let y = |p: f32| ((1.0 - p) * (h - 1) as f32).round() as i32;
        for hz in [100.0, 1000.0, 10000.0] {
            (0..h).step_by(2).for_each(|y| grid.set((hz_pos(hz) * w as f32) as i32, y));
        }
        // Lines at multiples of 24 dB below the top, which is 0 dB without a gain.
        let lines = || (1..5).map(|i| i as f32 * -24.0).filter(|db| -db < range);
        for db in lines() {
            (0..w).step_by(4).for_each(|x| grid.set(x, y(1.0 + db / range)));
        }
        grid.draw(ui, |_, _| t.line);
        let mut area = Dots::new(a);
        for (x, db) in levels[0].iter().enumerate().filter(|l| pos(*l.1) > 0.0) {
            area.vline(x as i32, y(pos(*db)), h - 1);
        }
        area.draw(ui, |_, _| color.mix(t.panel, 0.2));
        let line = |ui: &mut Ui, x: &[f32], c: Rgb| {
            if x.iter().any(|db| pos(*db) > 0.0) {
                let mut d = Dots::new(a);
                d.curve(&x.iter().map(|db| pos(*db) * 2.0 - 1.0).collect::<Vec<_>>());
                d.draw(ui, |_, _| c);
            }
        };
        if count == 2 {
            line(ui, &levels[1], t.accent);
        }
        if v[2] > 0.0 {
            line(ui, &s.peaks, color.mix(t.bright, 0.5));
        }
        if a.height >= 6 {
            for db in lines() {
                let row = y(1.0 + db / range) as u16 / 4;
                ui.text(a.x, a.y + row, 5, &format!("{:.0}", db - gain), t.dim);
            }
        }
    }
    rows(s, ui, rect(a.x, a.y + top, a.width, a.height - top), color, &highest, secs, pos);

    for (hz, name) in [(50.0, "50"), (100.0, "100"), (200.0, "200"), (500.0, "500"), (1000.0, "1k"), (2000.0, "2k"), (5000.0, "5k"), (10000.0, "10k")] {
        let x = (hz_pos(hz) * r.width as f32) as u16;
        // The names in between are only shown when there is space.
        if r.width >= 60 || matches!(name, "100" | "1k" | "10k") {
            ui.text(r.x + x.saturating_sub(name.len() as u16 / 2), r.bottom() - 1, name.len() as u16, name, t.dim);
        }
    }
    if let Some((hz, db)) = loudest(&s.mags[..count], sr).filter(|l| l.1 > -100.0) {
        let note = 69.0 + 12.0 * (hz / 440.0).log2();
        let near = note.round();
        let name = format!("{}{} {:+.0}ct", NAMES[near as usize % 12], near as i32 / 12 - 1, (note - near) * 100.0);
        let text = format!(" {hz:.1}Hz  {name}  {db:.1}dB");
        let w = (text.chars().count() as u16).min(r.width);
        ui.fill(rect(r.right() - w, r.y, w, 1), t.panel);
        ui.right(r.right(), r.y, &text, t.text);
    }
}

/// The spectrogram: each cell has two rows, and the latest sound is at the top.
fn rows(s: &mut State, ui: &mut Ui, a: Rect, color: Rgb, highest: &[f32], secs: f32, pos: impl Fn(f32) -> f32) {
    let t = ui.t;
    if a.height == 0 {
        return s.rows.clear();
    }
    let count = a.height as usize * 2;
    s.row_secs += secs;
    let each = SPAN / count as f32;
    let new = (s.row_secs / each) as usize;
    s.row_secs -= new as f32 * each;
    let cells: Vec<f32> = highest.chunks(2).map(|c| c.iter().fold(FLOOR, |a, b| a.max(*b))).collect();
    if s.rows.is_empty() {
        s.rows.push_front(cells.clone());
    }
    s.rows[0].iter_mut().zip(&cells).for_each(|(a, b)| *a = a.max(*b));
    (0..new.min(count)).for_each(|_| s.rows.push_front(cells.clone()));
    s.rows.truncate(count);
    let shade = |db: f32| {
        let p = pos(db);
        if p < 0.6 { t.panel.mix(color, p / 0.6) } else { color.mix(t.bright, (p - 0.6) / 0.4) }
    };
    for (y, pair) in s.rows.make_contiguous().chunks(2).enumerate() {
        for x in 0..a.width {
            let upper = shade(pair[0][x as usize]);
            let lower = pair.get(1).map_or(t.panel, |r| shade(r[x as usize]));
            let at = (a.x + x, a.y + y as u16);
            ui.fill(rect(at.0, at.1, 1, 1), lower);
            ui.put(at.0, at.1, "▀", upper);
        }
    }
}

/// The level in dB for each of `n` columns on the logarithmic axis: the highest value of all
/// frequencies in a column, or a value between two of them. The tilt is in dB per octave from 1 kHz.
fn columns(m: &[f32], sr: f32, tilt: f32, n: usize) -> Vec<f32> {
    let bin = |x: usize| hz_at(x as f32 / n as f32) * m.len() as f32 * 2.0 / sr;
    let value = |p: f32| {
        let i = p as usize;
        let at = |i: usize| m.get(i).copied().unwrap_or(0.0);
        at(i) + (at(i + 1) - at(i)) * p.fract()
    };
    (0..n)
        .map(|x| {
            let (from, to) = (bin(x), bin(x + 1));
            let inner = (from.ceil() as usize..=to as usize).map(|i| m.get(i).copied().unwrap_or(0.0));
            let top = inner.fold(value(from), f32::max);
            let octaves = (hz_at((x as f32 + 0.5) / n as f32) / 1000.0).log2();
            20.0 * top.max(1e-8).log10() + if top > 1e-8 { tilt * octaves } else { 0.0 }
        })
        .collect()
}

/// The frequency and the level of the strongest partial from 20 Hz on. The frequency is that of a
/// parabola through the highest level and the two beside it, which is more exact than the distance
/// of the measured frequencies.
fn loudest(mags: &[Vec<f32>], sr: f32) -> Option<(f32, f32)> {
    let m = mags.iter().max_by(|a, b| top(a).total_cmp(&top(b)))?;
    let from = ((20.0 * m.len() as f32 * 2.0 / sr) as usize).max(1);
    let i = (from..m.len() - 1).max_by(|a, b| m[*a].total_cmp(&m[*b]))?;
    let [a, b, c] = [m[i - 1], m[i], m[i + 1]].map(|x| 20.0 * x.max(1e-8).log10());
    let bend = a - 2.0 * b + c;
    let off = if bend < -1e-6 { (0.5 * (a - c) / bend).clamp(-0.5, 0.5) } else { 0.0 };
    Some(((i as f32 + off) * sr / (m.len() * 2) as f32, b - 0.25 * (a - c) * off))
}

fn top(x: &[f32]) -> f32 {
    x.iter().fold(0.0, |a, b| a.max(*b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, n: usize) -> Vec<f32> {
        (0..n).map(|i| (std::f64::consts::TAU * hz as f64 * i as f64 / 48000.0).sin() as f32 * 0.5).collect()
    }

    #[test]
    fn a_tone_is_found_with_every_window() {
        for w in WINDOWS {
            for hz in [82.4, 441.7, 5000.3] {
                let (got, db) = loudest(&[spectrum_with(&tone(hz, 8192), w)], 48000.0).unwrap();
                assert!((got - hz).abs() < 1.6, "{got}, not {hz}");
                assert!((db + 6.0).abs() < if w.len() == 1 { 4.0 } else { 0.5 }, "{db}");
            }
        }
    }

    #[test]
    fn columns_are_at_the_right_frequency() {
        for size in [1024, 32768] {
            let c = columns(&spectrum_with(&tone(1000.0, size), WINDOWS[0]), 48000.0, 3.0, 200);
            let best = (0..200).max_by(|a, b| c[*a].total_cmp(&c[*b])).unwrap();
            assert!((best as f32 / 200.0 - hz_pos(1000.0)).abs() < 0.012, "{best}");
            assert!((c[best] + 6.0).abs() < 1.6);
        }
    }
}
