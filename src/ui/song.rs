//! The arrangement: track headers and clips on a timeline.

use super::{Dots, Ui, dance, header, meter, rect};
use crate::actions::{Act, Pane};
use crate::app::{App, Chain, Hit};
use crate::music::{Clip, PPQ, Track};
use crate::ui::theme::Rgb;
use ratatui::layout::Rect;

const HEAD: u16 = 20;

/// Bars between two numbers on a ruler, such that the numbers do not touch.
pub fn label_step(bar_cells: f32) -> i64 {
    [1, 2, 4, 8, 16, 32, 64, 128].into_iter().find(|s| *s as f32 * bar_cells >= 5.0).unwrap_or(256)
}

pub fn draw(app: &mut App, ui: &mut Ui, r: Rect) {
    let t = ui.t;
    let focused = app.focus == Pane::Song;
    header(ui, r, focused);
    let head = HEAD.min(r.width / 3);
    let lanes = rect(r.x + head, r.y + 1, r.width - head, r.height - 1);
    app.view.area = lanes;
    if std::mem::take(&mut app.view_fit) {
        app.fit_song();
    }
    let n = app.song.tracks.len();
    let row_h = (lanes.height.saturating_sub(1) / (n as u16).max(1)).clamp(2, 4);
    app.row_h = row_h;
    let fit = (lanes.height / row_h).max(1) as usize;
    app.top = app.top.min(app.track).max((app.track + 1).saturating_sub(fit)).min(n);

    let v = app.view;
    let bar = app.song.bar();
    let ruler = rect(lanes.x, r.y, lanes.width, 1);
    let (ls, le) = (app.song.loop_start, app.song.loop_end);
    let step = label_step(bar as f32 / v.tpc as f32) * bar;
    for i in 0..lanes.width {
        let a = v.tick(lanes.x + i);
        if a < le && a + v.tpc > ls {
            let c = if app.song.loop_on { t.accent } else { t.dim };
            ui.tint(lanes.x + i, r.y, c, if app.song.loop_on { 0.38 } else { 0.18 });
        }
    }
    let mut b = v.at / step * step;
    while b < v.at + lanes.width as i64 * v.tpc {
        let c = v.col(b);
        if c >= 0 && c < lanes.width as i64 {
            let x = lanes.x + c as u16;
            ui.text(x, r.y, lanes.right() - x, &format!("{}", b / bar + 1), t.text);
        }
        b += step;
    }
    app.hits.push((ruler, Hit::SongRuler));
    app.hits.push((lanes, Hit::SongLane));

    for (slot, i) in (app.top..n).enumerate() {
        let y = lanes.y + slot as u16 * row_h;
        if y >= lanes.bottom() {
            break;
        }
        let h = row_h.min(lanes.bottom() - y);
        track_head(app, ui, rect(r.x, y, head, h), i);
        lane(app, ui, rect(lanes.x, y, lanes.width, h), i, step);
    }
    let y = lanes.y + (n - app.top.min(n)) as u16 * row_h;
    if y < lanes.bottom() {
        ui.text(r.x + 1, y, 3, "+", t.dim);
        app.hits.push((rect(r.x, y, head, 1), Hit::Act(Act::AddTrack)));
    }

    let mark = v.col(app.from);
    if mark >= 0 && mark < lanes.width as i64 {
        ui.put(lanes.x + mark as u16, r.y, "▾", t.accent);
    }
    if app.playing() {
        let c = v.col(app.heard() as i64);
        if c >= 0 && c < lanes.width as i64 {
            let x = lanes.x + c as u16;
            for y in r.y..lanes.bottom() {
                ui.tint(x, y, t.bright, 0.38);
            }
        }
    }
    if app.dance {
        let beat = app.playing().then(|| (app.heard() / PPQ as f64) as f32);
        dance::draw(ui, lanes, beat);
    }
}

fn track_head(app: &mut App, ui: &mut Ui, r: Rect, i: usize) {
    let t = ui.t;
    let track = &app.song.tracks[i];
    let c = t.tracks[track.color as usize];
    let sel = i == app.track;
    ui.fill(r, if sel { t.raised } else { t.panel });
    for y in r.top()..r.bottom() {
        ui.put(r.x, y, "▌", c);
    }
    let name = if track.mute { t.dim } else if sel { t.bright } else { t.text };
    ui.text(r.x + 2, r.y, r.width.saturating_sub(7), &track.name, name);
    let (mx, sx) = (r.right() - 4, r.right() - 2);
    ui.text(mx, r.y, 1, "M", if track.mute { t.rec } else { t.line });
    ui.text(sx, r.y, 1, "S", if track.solo { t.warm } else { t.line });
    if r.height > 1 {
        let level = meter(app.peaks[i]);
        let m = rect(r.x + 2, r.y + 1, r.width.saturating_sub(if sel { 6 } else { 4 }), 1);
        for k in 0..m.width {
            let at = (k as f32 + 0.5) / m.width as f32;
            let lit = at < level;
            ui.put(m.x + k, m.y, "▂", if lit { ui.meter_color(at) } else { t.line.mix(t.panel, 0.4) });
        }
    }
    app.hits.push((r, Hit::Header(i)));
    if sel && r.height > 1 {
        ui.text(sx, r.y + 1, 1, "≡", t.text);
        app.hits.push((rect(sx - 1, r.y + 1, 3, 1), Hit::TrackMenu(i)));
    }
    app.hits.push((rect(mx, r.y, 1, 1), Hit::Mute(Chain::Track(i))));
    app.hits.push((rect(sx, r.y, 1, 1), Hit::Solo(Chain::Track(i))));
}

fn lane(app: &App, ui: &mut Ui, r: Rect, i: usize, step: i64) {
    let t = ui.t;
    let v = app.view;
    let track = &app.song.tracks[i];
    let sel = i == app.track;
    let bar = app.song.bar();
    let base = if i % 2 == 0 { t.bg } else { t.bg.mix(t.panel, 0.6) };
    ui.fill(r, base);
    for x in r.left()..r.right() {
        let a = v.tick(x);
        // Only the bars with a number are marked when bars are narrow.
        let every = if bar >= v.tpc * 3 { bar } else { step };
        if a.rem_euclid(every) < v.tpc {
            for y in r.top()..r.bottom() {
                ui.put(x, y, "▏", t.raised);
            }
        }
    }
    for (k, c) in track.clips.iter().enumerate() {
        clip(app, ui, r, track, c, sel && app.clip_idx() == Some(k));
    }
    if sel {
        let col = v.col(app.cur);
        let w = (bar / v.tpc).max(1);
        let on = app.focus == Pane::Song;
        for x in col.max(0)..(col + w).min(r.width as i64) {
            for y in r.top()..r.bottom() {
                ui.tint(r.x + x as u16, y, t.bright, if on { 0.2 } else { 0.07 });
            }
        }
        if on && col >= 0 && col < r.width as i64 {
            for y in r.top()..r.bottom() {
                ui.put(r.x + col as u16, y, "▎", t.bright);
            }
        }
    }
}

fn clip(app: &App, ui: &mut Ui, r: Rect, track: &Track, c: &Clip, sel: bool) {
    let t = ui.t;
    let v = app.view;
    let (a, b) = (v.col(c.start), v.col(c.end() - 1) + 1);
    let (x0, x1) = (a.max(0) as u16, b.clamp(0, r.width as i64) as u16);
    if b <= 0 || x0 >= r.width {
        return;
    }
    let mut color = t.tracks[track.color as usize];
    if track.mute {
        color = color.mix(t.dim, 0.75);
    }
    let body = t.bg.mix(color, if sel { 0.46 } else { 0.27 });
    let area = rect(r.x + x0, r.y, x1 - x0, r.height);
    ui.fill(area, body);

    // Notes as dots, scaled to the pitch range of the clip.
    let mut d = Dots::new(area);
    let lo = c.notes.iter().map(|n| n.pitch).min().unwrap_or(0) as i32;
    let hi = c.notes.iter().map(|n| n.pitch).max().unwrap_or(0) as i32;
    let range = (hi - lo).max(6);
    let pad = (range - (hi - lo)) / 2;
    let left = v.tick(area.x);
    let mut base = c.start;
    while base < c.end() {
        for n in &c.notes {
            let (s, e) = (base + n.start, (base + n.end()).min(c.end()));
            if n.start >= c.len || s >= c.end() {
                continue;
            }
            let x = (s - left) * 2 / v.tpc;
            let end = ((e - left) * 2 / v.tpc - 1).max(x);
            let y = (hi - n.pitch as i32 + pad) * (d.h() - 1) / range;
            for x in x.max(0)..=end.min(d.w() as i64) {
                d.set(x as i32, y);
            }
        }
        base += c.len;
    }
    let ink = color.mix(t.bright, if sel { 0.55 } else { 0.25 });
    d.draw(ui, |_, _| ink);
    // Pattern repeats are marked by a notch, the clip start by an edge.
    let mut rep = c.start;
    while rep < c.end() {
        let col = v.col(rep);
        if col >= 0 && col < r.width as i64 {
            let x = r.x + col as u16;
            let first = rep == c.start;
            for y in r.top()..if first { r.bottom() } else { r.top() + 1 } {
                let edge: Rgb = if first { color } else { color.mix(t.bg, 0.2) };
                ui.put(x, y, if first { "▎" } else { "▏" }, edge);
            }
        }
        rep += c.len.max(PPQ / 4);
    }
}
