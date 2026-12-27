//! Meters for the effects that control the level: the input, the key input, the output and the
//! gain reduction.

use super::{Dots, Rgb, Ui, rect};
use crate::live::{HISTORY, IN, Live, Moment, OUT, REDUCTION, SIDE};
use ratatui::layout::Rect;

/// The scale of the levels in dB.
const TOP: f32 = 6.0;
const LOW: f32 = -80.0;
/// The end of the scale of the reduction.
const MOST: f32 = 20.0;

/// The width with `n` reductions. The small form has no numbers.
pub fn width(n: usize, small: bool) -> u16 {
    let (group, _) = sizes(small);
    4 + 3 * (group + 1) + 4 + reduction_width(n, small)
}

/// The widths of a pair of bars and of the space between both.
fn sizes(small: bool) -> (u16, u16) {
    if small { (2, 0) } else { (5, 1) }
}

fn reduction_width(n: usize, small: bool) -> u16 {
    if small { n as u16 } else { 5 }
}

/// The part of the height below a level.
fn place(level: f32) -> f32 {
    ((level - LOW) / (TOP - LOW)).clamp(0.0, 1.0)
}

/// The largest number of marks at which each one has its own row.
fn step(range: f32, rows: u16, steps: [f32; 3]) -> f32 {
    steps.into_iter().find(|s| (rows - 1) as f32 * s / range >= 1.0).unwrap_or(steps[2])
}

pub fn draw(ui: &mut Ui, r: Rect, color: Rgb, live: &Live, n: usize, small: bool) {
    let t = ui.t;
    let (group, gap) = sizes(small);
    let h = r.height - if small { 1 } else { 2 };
    let y = r.y + 1;
    let row = |part: f32| y + h - 1 - ((part * h as f32) as u16).min(h - 1);

    let s = step(TOP - LOW, h, [10.0, 20.0, 40.0]);
    for i in (0..).map(|i| i as f32 * s).take_while(|v| *v <= -LOW) {
        ui.right(r.x + 3, row(place(-i)), &format!("{}", 0.0 - i), t.dim);
    }
    let mut x = r.x + 4;
    for (name, at, on) in [("In", IN, true), ("Side", SIDE, live.keyed), ("Out", OUT, true)] {
        ui.text(x, r.y, group, name, if on { t.text } else { t.dim });
        let w = (group - gap) / 2;
        for c in 0..2 {
            let m = live.meters[at + c];
            let bar = rect(x + c as u16 * (w + gap), y, w, h);
            let v = if on { place(m.now) } else { 0.0 };
            ui.column(bar, v, |p| if p > place(0.0) { t.rec } else { color }, t.panel);
            // The highest level is a line above the bar.
            let part = place(m.max) * h as f32;
            if on && m.max > LOW && row(place(m.max)) < row(v) {
                let line = ["▁", "─", "▔"][((part.fract() * 3.0) as usize).min(2)];
                let c = if m.max > 0.0 { t.rec } else { t.bright };
                (bar.left()..bar.right()).for_each(|x| ui.put(x, row(place(m.max)), line, c));
            }
        }
        let max = live.meters[at].max.max(live.meters[at + 1].max);
        if !small && on && max > LOW {
            ui.right(x + group, y + h, &number(max), if max > 0.0 { t.rec } else { t.text });
        }
        x += group + 1;
    }

    let s = step(MOST, h, [5.0, 10.0, 20.0]);
    for i in (0..).map(|i| i as f32 * s).take_while(|v| *v <= MOST) {
        ui.right(x + 3, row(1.0 - i / MOST), &format!("{}", 0.0 - i), t.dim);
    }
    x += 4;
    let all = reduction_width(n, small);
    ui.text(x, r.y, all, "R", t.text);
    let bars = &live.meters[REDUCTION..REDUCTION + n];
    let edge = |i: usize| x + (i as u16 * (all + 1)) / n as u16;
    for (i, m) in bars.iter().enumerate() {
        let w = if small { 1 } else { edge(i + 1) - edge(i) - 1 };
        let at = if small { x + i as u16 } else { edge(i) };
        // The bar hangs from the top, so the part below it is drawn.
        ui.column(rect(at, y, w, h), 1.0 - m.fast / MOST, |_| t.panel, t.warm);
    }
    let most = bars.iter().fold(0.0f32, |a, m| a.max(m.fast));
    if !small {
        ui.right(x + all, y + h, &number(-most), t.text);
    }
}

/// The lowest level in the history.
const HISTORY_LOW: f32 = -54.0;

/// The highest values of `n` columns of dots, from old to new, if any are known, and before them
/// those of one more column.
///
/// The limits of the columns are at fixed times, only complete ones are given, and `n` is even and
/// the picture moves by two columns, which is a cell. So a cell is never changed after it is
/// drawn, only moved. Otherwise the picture would flicker.
fn columns(all: impl DoubleEndedIterator<Item = Moment> + Clone, n: usize) -> Vec<Option<Moment>> {
    let step = HISTORY.as_secs_f64() / n as f64;
    let column = |m: &Moment| (m.at.as_secs_f64() / step) as i64;
    let mut out: Vec<Option<Moment>> = vec![None; n + 1];
    let Some(latest) = all.clone().next_back() else { return out };
    // Later moments can still be added to the column of the latest one.
    let first = column(&latest) / 2 * 2 - n as i64 - 1;
    let mut last = None;
    for m in all {
        let to = column(&m) - first;
        // A moment covers all columns since the one before it.
        let from = last.map_or(to, |l: i64| (l + 1).min(to));
        last = Some(to);
        for i in from.max(0)..=to.min(n as i64) {
            let old = out[i as usize].unwrap_or(m);
            out[i as usize] = Some(Moment {
                input: old.input.max(m.input),
                output: old.output.max(m.output),
                reduction: old.reduction.max(m.reduction),
                ..m
            });
        }
    }
    out
}

/// The last seconds: the input as an area, the output as a line, and the reduction from the top.
pub fn history(ui: &mut Ui, a: Rect, color: Rgb, live: &Live) {
    let t = ui.t;
    ui.fill(a, t.panel);
    let [mut output, mut reduction] = [(); 2].map(|_| Dots::new(a));
    let (n, h) = (output.w(), output.h());
    // The input has one value per cell, since it is behind the line of the output.
    let mut input = vec![0.0f32; a.width as usize];
    let row = |level: f32| (((TOP - level) / (TOP - HISTORY_LOW)).clamp(0.0, 1.0) * (h - 1) as f32).round() as i32;
    let columns = columns(live.history.iter().copied(), n as usize);
    // The line is continued from the column before the picture.
    let mut last = columns[0].map(|m| row(m.output));
    for (x, m) in columns[1..].iter().enumerate() {
        let (x, Some(m)) = (x as i32, m) else { continue };
        let part = (m.input - HISTORY_LOW) / (TOP - HISTORY_LOW);
        input[x as usize / 2] = input[x as usize / 2].max(part.min(1.0));
        let y = row(m.output);
        if m.output > HISTORY_LOW || last.is_some_and(|l| l < h - 1) {
            let from = last.unwrap_or(y);
            output.vline(x, y, if from == y { y } else { from + (y - from).signum() });
        }
        last = Some(y);
        // The scale of the meter, over half of the height.
        let depth = ((m.reduction / MOST).min(1.0) * (h / 2) as f32).round() as i32;
        if depth > 0 || m.reduction > 0.25 {
            reduction.vline(x, 0, depth.max(1) - 1);
        }
    }
    let dim = color.mix(t.panel, 0.7);
    for (x, part) in input.iter().enumerate() {
        let x = a.x + x as u16;
        let full = part * a.height as f32;
        ui.column(rect(x, a.y, 1, a.height), *part, |_| dim, t.panel);
        // The dots of the other two are drawn over the background, so it has the colour as well.
        ui.fill(rect(x, a.bottom() - full as u16, 1, full as u16), dim);
    }
    reduction.draw(ui, |_, _| t.warm);
    output.draw(ui, |_, _| color);
}

#[test]
fn history_is_moved_without_changes() {
    use ratatui::buffer::Buffer;
    let mut rng = crate::dsp::Rng::new(3);
    let (mut live, mut old) = (Live::default(), None::<Buffer>);
    let (mut ms, mut moved) = (5000, 0);
    let area = rect(0, 0, 47, 14);
    for _ in 0..1500 {
        // Frames of irregular length, all shorter than a cell of 85 ms.
        ms += 5 + (rng.uni() * 60.0) as u64;
        let input = -50.0 * rng.uni();
        live.remember(Moment {
            at: std::time::Duration::from_millis(ms),
            input,
            output: input + 6.0 * rng.bi(),
            reduction: 12.0 * rng.uni(),
        });
        let mut buf = Buffer::empty(area);
        history(&mut Ui { buf: &mut buf, t: &super::theme::THEMES[0] }, area, Rgb(200, 100, 50), &live);
        if let Some(old) = old.filter(|old| *old != buf) {
            moved += 1;
            for (x, y) in (0..area.width - 1).flat_map(|x| (0..area.height).map(move |y| (x, y))) {
                assert_eq!(buf[(x, y)], old[(x + 1, y)], "{x} {y}");
            }
        }
        old = Some(buf);
    }
    assert!(moved > 400);
    // There are no gaps.
    assert!(columns(live.history.iter().copied(), 94).iter().all(|m| m.is_some()));
}

/// A level in at most five characters.
fn number(v: f32) -> String {
    if v < -99.0 {
        return "-inf".into();
    }
    // Without a sign for zero.
    format!("{:.1}", (v * 10.0).round() / 10.0 + 0.0)
}

#[test]
fn marks_do_not_overlap() {
    for rows in 5..60 {
        assert!((rows - 1) as f32 * step(TOP - LOW, rows, [10.0, 20.0, 40.0]) / (TOP - LOW) >= 1.0);
        assert!((rows - 1) as f32 * step(MOST, rows, [5.0, 10.0, 20.0]) / MOST >= 1.0);
    }
    assert_eq!(["0.0", "-5.6", "-inf"], [&number(-0.01)[..], &number(-5.62), &number(-120.0)]);
}
