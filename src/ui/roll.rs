//! The piano roll: keys, note grid and velocity lane of one clip.

use super::song::label_step;
use super::{Ui, header, rect};
use crate::actions::Pane;
use crate::app::{App, Drag, Hit, Modal, Part};
use crate::input::roll::{self, span};
use crate::music::{PPQ, pitch_name};
use crate::ui::theme::Rgb;
use ratatui::layout::Rect;

const KEYS: u16 = 8;

pub fn is_black(p: u8) -> bool {
    [1, 3, 6, 8, 10].contains(&(p % 12))
}

struct Shape {
    a: i64,
    b: i64,
    color: Rgb,
    edge: Rgb,
}

pub fn draw(app: &mut App, ui: &mut Ui, r: Rect) {
    let t = ui.t;
    let focused = app.focus == Pane::Roll;
    header(ui, r, focused);
    let vel_h = if r.height >= 18 { 4 } else if r.height >= 12 { 2 } else { 0 };
    let mut grid = rect(r.x + KEYS, r.y + 1, r.width - KEYS, r.height - 1 - vel_h);
    app.roll.view.area = grid;
    app.visit_clip();
    let rows = app.rows();
    let half = app.roll.half;
    let tall = if !half && grid.height as usize >= rows.len() * 2 { 2 } else { 1 };
    app.roll.tall = tall;
    // Height that is not needed for the rows is added to the velocity lane.
    let need = if half { rows.len().div_ceil(2) } else { rows.len() * tall as usize };
    let spare = grid.height.saturating_sub(need as u16);
    grid.height -= spare;
    app.roll.view.area = grid;
    let vel_h = if vel_h > 0 { (vel_h + spare).min(10) } else { 0 };
    let shown = if half { grid.height as usize * 2 } else { (grid.height / tall) as usize };
    app.roll.top = app.roll.top.min(rows.len().saturating_sub(shown));
    let v = app.roll.view;
    let bar = app.song.bar();
    let drums = app.drums();
    let Some(track) = app.tr() else { return };
    let color = t.tracks[track.color as usize];
    let clip = app.clip();
    let len = clip.map_or(0, |c| c.len);
    let g = app.grid();

    // Clip-relative playhead, when it is inside this clip.
    let head = match (app.playing(), clip) {
        (true, Some(c)) => {
            let p = app.heard() as i64;
            c.has(p).then(|| (p - c.start) % c.len)
        }
        _ => None,
    };

    // Ruler.
    let step = label_step(bar as f32 / v.tpc as f32) * bar;
    for x in 0..grid.width {
        let a = v.tick(grid.x + x);
        if a >= len {
            ui.tint(grid.x + x, r.y, t.bg, 0.6);
        }
    }
    let beat_marks = PPQ / v.tpc >= 6;
    let mut b = v.at / step * step;
    while b < v.at + grid.width as i64 * v.tpc {
        for beat in 0..if beat_marks { app.song.beats as i64 } else { 1 } {
            let c = v.col(b + beat * PPQ);
            if c >= 0 && c < grid.width as i64 {
                let x = grid.x + c as u16;
                let (s, c) = if beat == 0 { (format!("{}", b / bar + 1), t.text) } else { (format!(".{}", beat + 1), t.line) };
                ui.text(x, r.y, grid.right() - x, &s, c);
            }
        }
        b += step;
    }
    let under = pitch_name(app.roll.pitch);
    if !drums {
        ui.text(r.x + 1, r.y, KEYS - 1, &under, t.accent);
    }

    // Pitches that sound now: from the playhead, and from held keys.
    let mut lit = [false; 128];
    if let (Some(h), Some(c)) = (head, clip) {
        c.notes.iter().filter(|n| n.start <= h && h < n.end()).for_each(|n| lit[n.pitch as usize] = true);
    }
    app.held.iter().for_each(|h| lit[h.pitch as usize] = true);

    // What a press would act on, or the area that is being selected.
    let hover = app.hover.filter(|(x, y)| {
        let inside = *x >= grid.x && *x < grid.right() && *y >= grid.y && *y < grid.bottom();
        inside && matches!(app.drag, Drag::None) && matches!(app.modal, Modal::None)
    });
    let target = hover.and_then(|(x, y)| roll::under(app, x, y));
    let blank = hover.filter(|_| target.is_none()).map(|(x, y)| {
        (v.tick(x).div_euclid(g) * g, crate::input::row_at(app, y))
    });
    let range = match app.drag {
        Drag::Marquee { from, to, .. } if from != to => Some(span(from, to, v.tpc)),
        _ => app.range_rows(),
    };
    let cursor = App::row_of(&rows, app.roll.pitch);
    let stamps: Vec<usize> = app.stamp_pitches(app.roll.pitch).iter().map(|p| App::row_of(&rows, *p)).collect();

    // Rows are painted to a list of colours first, because two of them can share a line.
    let w = grid.width as usize;
    let mut lines: Vec<Vec<Rgb>> = vec![];
    let mut marks: Vec<Vec<Shape>> = vec![];
    for k in 0..shown {
        let row = app.roll.top + k;
        let Some(&p) = rows.get(row) else { break };
        let tone = if drums {
            if row % 2 == 0 { t.bg } else { t.bg.mix(t.panel, 0.9) }
        } else if p % 12 == app.song.root {
            t.panel.mix(t.accent, 0.1)
        } else if app.song.in_scale(p) {
            t.panel
        } else {
            t.bg
        };
        let mut line = vec![tone; w];
        for (x, c) in line.iter_mut().enumerate() {
            let a = v.at + x as i64 * v.tpc;
            if a >= len {
                *c = c.mix(t.bg, 0.8).mix(Rgb(0, 0, 0), 0.18);
            } else if a.div_euclid(PPQ) % 2 == 1 {
                *c = c.mix(t.raised, 0.28);
            }
            if range.is_some_and(|(s, e, hi, lo)| a + v.tpc > s && a < e && row >= hi && row <= lo) {
                *c = c.mix(t.accent, 0.22);
            }
            if blank.is_some_and(|(s, k)| k == row && a + v.tpc > s && a < s + g) {
                *c = c.mix(t.text, 0.14);
            }
            if focused && a + v.tpc > app.roll.at && a < app.roll.at + g {
                if row == cursor {
                    *c = c.mix(t.accent, 0.6);
                } else if stamps.contains(&row) {
                    *c = c.mix(t.accent, 0.3);
                } else {
                    *c = c.mix(t.accent, 0.07);
                }
            }
        }
        let mut shapes = vec![];
        if app.roll.ghosts && let Some(cl) = clip {
            for (i, other) in app.song.tracks.iter().enumerate() {
                if i == app.track || other.patch.kind.is_drums() != drums {
                    continue;
                }
                let tint = tone.mix(t.tracks[other.color as usize], 0.16);
                for oc in other.clips.iter().filter(|o| o.start < cl.start + cl.len && o.end() > cl.start) {
                    let mut base = oc.start;
                    while base < oc.end().min(cl.start + cl.len) {
                        for n in oc.notes.iter().filter(|n| n.pitch == p) {
                            let a = base + n.start - cl.start;
                            if n.start < oc.len && a >= 0 && a < cl.len && base + n.start < oc.end() {
                                shapes.push(Shape { a, b: a + n.len, color: tint, edge: tint });
                            }
                        }
                        base += oc.len;
                    }
                }
            }
        }
        if let Some(c) = clip {
            for (i, n) in c.notes.iter().enumerate().filter(|(_, n)| n.pitch == p) {
                let now = head.is_some_and(|h| n.start <= h && h < n.end());
                let mut c = t.bg.mix(color, 0.45 + 0.55 * n.vel as f32 / 127.0);
                if n.sel {
                    c = t.bright.mix(color, 0.25);
                }
                if target.is_some_and(|h| h.0 == i) {
                    c = c.mix(t.text, 0.3);
                }
                if n.start >= len {
                    c = c.mix(t.bg, 0.7);
                }
                if now {
                    c = c.mix(t.bright, 0.55);
                }
                shapes.push(Shape { a: n.start, b: n.end(), color: c, edge: c.mix(t.bright, 0.5) });
            }
        }
        lines.push(line);
        marks.push(shapes);
    }

    for y in 0..grid.height {
        let sy = grid.y + y;
        if half {
            for x in 0..grid.width {
                let cell = |k: usize| -> Rgb {
                    let Some(line) = lines.get(k) else { return t.bg };
                    let a = v.at + x as i64 * v.tpc;
                    let hit = marks[k].iter().rfind(|s| s.a < a + v.tpc && s.b > a);
                    hit.map_or(line[x as usize], |s| {
                        if s.a >= a && s.edge != s.color { s.edge } else { s.color }
                    })
                };
                let (up, dn) = (cell(y as usize * 2), cell(y as usize * 2 + 1));
                ui.tint(grid.x + x, sy, dn, 1.0);
                ui.put(grid.x + x, sy, "▀", up);
            }
            continue;
        }
        let Some(line) = lines.get((y / tall) as usize) else { continue };
        for x in 0..grid.width {
            let a = v.at + x as i64 * v.tpc;
            let back = line[x as usize];
            ui.tint(grid.x + x, sy, back, 1.0);
            let on_bar = a.rem_euclid(bar) < v.tpc;
            let on_beat = v.tpc * 4 <= PPQ && a.rem_euclid(PPQ) < v.tpc;
            let on_grid = v.tpc * 3 <= g && a.rem_euclid(g) < v.tpc;
            if on_bar || on_beat || on_grid {
                let c = if on_bar { t.dim.mix(back, 0.35) } else if on_beat { t.line } else { t.line.mix(back, 0.6) };
                ui.put(grid.x + x, sy, "▏", if a >= len { c.mix(back, 0.7) } else { c });
            }
        }
        for s in &marks[(y / tall) as usize] {
            let unit = v.tpc as f32 / 8.0;
            let a = ((s.a - v.at) as f32 / unit).round() as i64;
            // A thin gap is left at the end, so that repeated notes stay distinct.
            let b = (((s.b - v.at) as f32 / unit).round() as i64 - 1).max(a + 2);
            for cx in (a.max(0) / 8)..=((b - 1).max(0) / 8).min(grid.width as i64 - 1) {
                let (l, e) = ((a - cx * 8).clamp(0, 8), (b - cx * 8).clamp(0, 8));
                let x = grid.x + cx as u16;
                let back = ui.bg(x, sy);
                ui.span(x, sy, l as i32, e as i32, s.color, back);
                if l == 0 && a == cx * 8 && e == 8 && s.edge != s.color {
                    ui.tint(x, sy, s.color, 1.0);
                    ui.put(x, sy, "▎", s.edge);
                }
            }
        }
    }

    // The edge by which a note would be resized.
    if !half && let (Some((x, y)), Some((_, part @ (Part::Left | Part::Right)))) = (hover, target) {
        ui.tint(x, y, color, 1.0);
        ui.put(x, y, if part == Part::Left { "▌" } else { "▐" }, t.bright);
    }

    if let Some(h) = head {
        let c = v.col(h);
        if c >= 0 && c < grid.width as i64 {
            for y in r.y..grid.bottom() {
                let x = grid.x + c as u16;
                ui.tint(x, y, t.bright, 0.3);
                if half && y > r.y && let Some(cell) = ui.buf.cell_mut((x, y)) {
                    if let ratatui::style::Color::Rgb(r, g, b) = cell.fg {
                        cell.set_fg(Rgb(r, g, b).mix(t.bright, 0.3).into());
                    }
                }
            }
        }
    }

    // Keys.
    for y in 0..grid.height {
        let sy = grid.y + y;
        let key = |k: usize| rows.get(app.roll.top + k).copied();
        let face = |p: Option<u8>| match p {
            None => t.bg,
            Some(p) if lit[p as usize] => color,
            Some(_) if drums => t.panel,
            Some(p) if is_black(p) => t.black_key,
            Some(_) => t.white_key,
        };
        if half {
            for x in 0..KEYS - 1 {
                ui.tint(r.x + x, sy, face(key(y as usize * 2 + 1)), 1.0);
                ui.put(r.x + x, sy, "▀", face(key(y as usize * 2)));
            }
            for k in [y as usize * 2, y as usize * 2 + 1] {
                if let Some(p) = key(k).filter(|p| p % 12 == 0 || drums) {
                    let name = if drums { pad_name(app, p) } else { pitch_name(p) };
                    ui.text(r.x + 1, sy, KEYS - 2, &name, if drums { t.text } else { t.black_key });
                    break;
                }
            }
            continue;
        }
        let k = (y / tall) as usize;
        let Some(p) = key(k) else { continue };
        let here = app.roll.top + k == cursor;
        if drums {
            ui.fill(rect(r.x, sy, KEYS - 1, 1), face(Some(p)));
            let c = if lit[p as usize] { t.bg } else if here { t.accent } else { t.text };
            if y % tall == 0 {
                ui.text(r.x + 1, sy, KEYS - 2, &pad_name(app, p), c);
            }
        } else {
            let white = if lit[p as usize] && !is_black(p) { color } else { t.white_key };
            ui.fill(rect(r.x, sy, KEYS - 1, 1), white);
            if is_black(p) {
                ui.fill(rect(r.x, sy, 4, 1), face(Some(p)));
            }
            if p % 12 == 0 || p % 12 == app.song.root || app.roll.fold || here {
                let s = pitch_name(p);
                if here {
                    let w = s.len() as u16;
                    ui.fill(rect(r.x + KEYS - 1 - w, sy, w, 1), t.accent);
                }
                let c = if here && t.bg.0 < 128 { t.bg } else { t.black_key };
                ui.right(r.x + KEYS - 1, sy, &s, c);
            }
        }
    }

    if vel_h > 0 {
        velocity(app, ui, rect(grid.x, grid.bottom(), grid.width, vel_h), color, cursor, &rows);
    }
    app.hits.push((rect(r.x, r.y, r.width, 1), Hit::RollRuler));
    app.hits.push((rect(r.x, grid.y, KEYS, grid.height), Hit::RollKeys));
    app.hits.push((grid, Hit::RollGrid));
}

fn pad_name(app: &App, p: u8) -> String {
    let pads = app.tr().map_or(&[][..], |t| t.patch.kind.info().pads);
    pads.iter().find(|x| x.pitch == p).map(|p| p.name.to_string()).unwrap_or_default()
}

fn velocity(app: &mut App, ui: &mut Ui, r: Rect, color: Rgb, cursor: usize, rows: &[u8]) {
    let t = ui.t;
    ui.fill(r, t.bg);
    let v = app.roll.view;
    if let Some(c) = app.clip() {
        // At one column, the note on the cursor row is drawn last and so stays visible.
        let mut notes: Vec<_> = c.notes.iter().filter(|n| n.start < c.len).collect();
        notes.sort_by_key(|n| (App::row_of(rows, n.pitch) == cursor, n.sel, 128 - n.vel));
        for n in notes {
            let col = v.col(n.start);
            if col < 0 || col >= r.width as i64 {
                continue;
            }
            let on = n.sel || App::row_of(rows, n.pitch) == cursor;
            let c = if on { color.mix(t.bright, 0.35) } else { color.mix(t.bg, 0.45) };
            ui.column(rect(r.x + col as u16, r.y, 1, r.height), n.vel as f32 / 127.0, |_| c, t.bg);
        }
    }
    if matches!(app.drag, Drag::Vel { .. }) {
        ui.right(r.x - 1, r.y, &app.roll.vel.to_string(), t.accent);
    }
    app.hits.push((r, Hit::RollVel));
}
