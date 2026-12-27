//! The mouse in the piano roll. The gestures are those of common sequencers: a click selects, a
//! double-click adds or deletes, a drag moves, resizes or selects. None of them depends on shift,
//! which many terminals reserve for the selection of text.

use super::{near, row_at};
use crate::app::{App, Click, Drag, Hit, Part, place};
use crate::music::Note;
use ratatui::crossterm::event::{KeyModifiers, MouseButton};
use std::time::{Duration, Instant};

/// The note in a cell, and which part of it. Edges are only separate where a cell is left for
/// the body.
pub fn under(app: &App, x: u16, y: u16) -> Option<(usize, Part)> {
    let v = app.roll.view;
    let (t, row) = (v.tick(x), row_at(app, y));
    let rows = app.rows();
    let notes = &app.clip()?.notes;
    let find = |p: u8| {
        let mid = t + v.tpc / 2;
        let at_mid = notes.iter().rposition(|n| n.pitch == p && n.start <= mid && mid < n.end());
        // A note is hit if any part of it is in the cell.
        at_mid.or_else(|| notes.iter().rposition(|n| n.pitch == p && n.start < t + v.tpc && n.end() > t))
    };
    let shared = if app.roll.half { 2 } else { 1 };
    let i = rows.iter().skip(row).take(shared).find_map(|p| find(*p))?;
    let n = &notes[i];
    let (first, last, here) = (v.col(n.start), v.col(n.end() - 1), v.col(t));
    let part = match last - first + 1 {
        2.. if here == last => Part::Right,
        4.. if here == first => Part::Left,
        _ => Part::Body,
    };
    Some((i, part))
}

/// The nearest cell of the grid.
fn clamp(app: &App, x: u16, y: u16) -> (u16, u16) {
    let a = app.roll.view.area;
    let end = |from: u16, size: u16| from + size.saturating_sub(1);
    (x.clamp(a.x, end(a.x, a.width)), y.clamp(a.y, end(a.y, a.height)))
}

fn notes(app: &mut App) -> Option<&mut Vec<Note>> {
    let i = app.clip_idx()?;
    Some(&mut app.song.tracks[app.track].clips[i].notes)
}

pub fn down(app: &mut App, b: MouseButton, x: u16, y: u16, mods: KeyModifiers, double: bool) {
    if b == MouseButton::Middle {
        app.drag = Drag::Pan { at: (x, y), from: (app.roll.view.at, app.roll.top) };
        return;
    }
    app.roll.anchor = None;
    if b == MouseButton::Right {
        app.drag = Drag::Erase { last: (x, y) };
        return drag(app, x, y, mods);
    }
    let (t, row) = (app.roll.view.tick(x).max(0), row_at(app, y));
    let g = app.grid();
    let more = mods.intersects(KeyModifiers::SHIFT | KeyModifiers::CONTROL);
    let Some((i, part)) = under(app, x, y) else {
        app.roll.at = t / g * g;
        app.roll.pitch = app.rows()[row];
        if !more {
            app.clear_sel();
            if app.roll.draw || double {
                return add(app, t);
            }
        }
        let keep = app.clip().map_or(vec![], |c| c.notes.iter().map(|n| n.sel).collect());
        app.drag = Drag::Marquee { from: (t, row), to: (t, row), keep };
        return;
    };
    if app.roll.draw && !more && part == Part::Body {
        app.drag = Drag::Erase { last: (x, y) };
        return drag(app, x, y, mods);
    }
    let n = app.clip().expect("a note was found in this clip").notes[i].clone();
    let click = match (more, n.sel) {
        (false, _) if double => Click::Delete(i),
        (false, true) => Click::Only(i),
        (true, true) => Click::Deselect(i),
        (true, false) => Click::Keep,
        (false, false) => {
            app.clear_sel();
            Click::Keep
        }
    };
    app.roll.at = (t / g * g).max(n.start);
    app.roll.pitch = n.pitch;
    app.roll.vel = n.vel;
    app.roll.len = n.len;
    if !double {
        app.preview(n.pitch, n.vel);
    }
    let Some(all) = notes(app) else { return };
    all[i].sel = true;
    let orig = all.clone();
    app.drag = match part {
        // With ctrl or shift, the whole note is one target for selecting and copying.
        Part::Left | Part::Right if !more => {
            Drag::Size { grab: t, note: i, left: part == Part::Left, orig, moved: false, new: false, click }
        }
        _ => Drag::Notes { grab: (t, row), note: i, orig, moved: false, click },
    };
}

/// Adds a note at the cursor. Until the button is released, its length follows the pointer; in
/// a drum kit, more hits are added instead.
fn add(app: &mut App, t: i64) {
    let (at, pitch) = (app.roll.at, app.roll.pitch);
    app.add_note(at, pitch);
    app.marked();
    let chord = app.stamp_pitches(pitch);
    let Some(all) = notes(app) else { return };
    all.iter_mut().filter(|n| n.start == at && chord.contains(&n.pitch)).for_each(|n| n.sel = true);
    let orig = all.clone();
    let Some(note) = orig.iter().position(|n| n.sel) else { return };
    app.drag = if app.roll.draw && app.drums() {
        Drag::Paint { pitch, last: at }
    } else {
        Drag::Size { grab: t, note, left: false, orig, moved: false, new: true, click: Click::Keep }
    };
}

/// Continues a drag that was started in the roll.
pub fn drag(app: &mut App, x: u16, y: u16, mods: KeyModifiers) {
    let mut d = std::mem::replace(&mut app.drag, Drag::None);
    let g = app.grid();
    let free = mods.contains(KeyModifiers::ALT);
    let len = app.clip().map_or(0, |c| c.len);
    let v = app.roll.view;
    let (cx, cy) = clamp(app, x, y);
    let (t, row) = (v.tick(cx), row_at(app, cy));
    match &mut d {
        Drag::Notes { grab, note, orig, moved, .. } => {
            let rows = app.rows();
            let n = orig[*note].clone();
            let dt = t - grab.0;
            let dt = if free { dt } else { near(dt, g, n.start) };
            // All notes are stopped together at the borders, so that chords and rhythms are kept.
            let sel = || orig.iter().filter(|n| n.sel);
            let first = sel().map(|n| n.start).min().unwrap_or(0);
            let end = sel().filter(|n| n.start < len).map(Note::end).max().unwrap_or(len);
            let dt = dt.min((len - end).max(0)).max(-first);
            let row_of = |n: &Note| App::row_of(&rows, n.pitch) as i32;
            let top = sel().map(row_of).min().unwrap_or(0);
            let low = sel().map(row_of).max().unwrap_or(0);
            let dr = (row as i32 - grab.1 as i32).clamp(-top, rows.len() as i32 - 1 - low);
            let changed = (dt, dr) != (0, 0);
            if changed || *moved {
                app.mark_drag();
                *moved = true;
                let copy = changed && mods.contains(KeyModifiers::CONTROL);
                let mut all = orig.clone();
                if copy {
                    all.extend(sel().cloned());
                    all[..orig.len()].iter_mut().for_each(|n| n.sel = false);
                }
                for n in all.iter_mut().filter(|n| n.sel) {
                    n.start += dt;
                    if dr != 0 {
                        n.pitch = rows[(row_of(n) + dr) as usize];
                    }
                }
                if let Some(ns) = notes(app) {
                    *ns = all;
                }
                app.roll.at = n.start + dt;
                let pitch = if dr == 0 { n.pitch } else { rows[(row_of(&n) + dr) as usize] };
                if std::mem::replace(&mut app.roll.pitch, pitch) != pitch {
                    app.preview(pitch, n.vel);
                }
            }
        }
        Drag::Size { grab, note, left, orig, moved, .. } => {
            let n = orig[*note].clone();
            let edge = if *left { n.start } else { n.end() };
            let dt = t - *grab;
            let dt = if free { dt } else { near(dt, g, edge) };
            if dt != 0 || *moved {
                app.mark_drag();
                *moved = true;
                let mut all = orig.clone();
                for n in all.iter_mut().filter(|n| n.sel) {
                    let least = if free { v.tpc } else { g }.min(n.len);
                    if *left {
                        let start = (n.start + dt).clamp(0, n.end() - least);
                        n.len = n.end() - start;
                        n.start = start;
                    } else {
                        n.len = (n.len + dt).max(least).min((len - n.start).max(n.len));
                    }
                }
                app.roll.len = all[*note].len;
                if *left {
                    app.roll.at = all[*note].start;
                }
                if let Some(ns) = notes(app) {
                    *ns = all;
                }
            }
        }
        Drag::Marquee { from, to, keep } => {
            *to = (t.max(0), row);
            let rows = app.rows();
            let (a, b, hi, lo) = span(*from, *to, v.tpc);
            // A press alone selects nothing.
            let any = to != from;
            for (i, n) in notes(app).into_iter().flatten().enumerate() {
                let r = App::row_of(&rows, n.pitch);
                let on = any && n.end() > a && n.start < b && r >= hi && r <= lo;
                n.sel = on || keep.get(i) == Some(&true);
            }
        }
        Drag::Erase { last } => {
            // The cells between two reports of the pointer are included.
            for (x, y) in path(*last, (cx, cy)) {
                while let Some((i, _)) = under(app, x, y) {
                    app.mark_drag();
                    if let Some(ns) = notes(app) {
                        ns.remove(i);
                    }
                }
            }
            *last = (cx, cy);
        }
        Drag::Paint { pitch, last } => {
            let to = t.max(0) / g * g;
            let (a, b) = (to.min(*last), to.max(*last));
            for k in 0..=(b - a) / g {
                app.paint(a + k * g, g, *pitch);
            }
            *last = to;
            app.roll.at = to;
        }
        Drag::Pan { at, from } => {
            app.roll.view.at = (from.0 - (x as i64 - at.0 as i64) * v.tpc).max(0);
            let lines = at.1 as i32 - y as i32;
            let by = if app.roll.half { lines * 2 } else { lines / app.roll.tall as i32 };
            app.roll.top = (from.1 as i32 + by).clamp(0, max_top(app)) as usize;
        }
        Drag::Vel { last, group } => {
            let r = app.hits.iter().find(|h| h.1 == Hit::RollVel).map_or(v.area, |h| h.0);
            let height = r.height.saturating_sub(1).max(1) as f32;
            if let Some((from, orig, which)) = group {
                // As with sliders, ctrl gives fine steps.
                let step = if mods.contains(KeyModifiers::CONTROL) { 2.0 } else { 126.0 / height };
                let by = ((*from as f32 - y as f32) * step).round() as i32;
                app.mark_drag();
                let mut vel = app.roll.vel;
                for ((n, o), _) in notes(app).into_iter().flatten().zip(orig.iter()).zip(which.iter()).filter(|p| *p.1) {
                    n.vel = (o.vel as i32 + by).clamp(1, 127) as u8;
                    vel = n.vel;
                }
                app.roll.vel = vel;
            } else {
                for (x, y) in path(*last, (cx, y)) {
                    let level = 1.0 - (y.max(r.y) - r.y) as f32 / height;
                    set_vel(app, x, (level.clamp(0.0, 1.0) * 126.0) as u8 + 1);
                }
                *last = (cx, y);
            }
        }
        _ => {}
    }
    app.drag = d;
}

/// The ticks and rows between two corners, both ordered. The end is that of the last cell.
pub fn span(a: (i64, usize), b: (i64, usize), tpc: i64) -> (i64, i64, usize, usize) {
    (a.0.min(b.0), a.0.max(b.0) + tpc, a.1.min(b.1), a.1.max(b.1))
}

/// The cells on a line between two cells, both included.
fn path(a: (u16, u16), b: (u16, u16)) -> impl Iterator<Item = (u16, u16)> {
    let (dx, dy) = (b.0 as i32 - a.0 as i32, b.1 as i32 - a.1 as i32);
    let n = dx.abs().max(dy.abs()).max(1);
    let on = move |from: u16, d: i32, i: i32| (from as f32 + d as f32 * i as f32 / n as f32).round() as u16;
    (0..=n).map(move |i| (on(a.0, dx, i), on(a.1, dy, i)))
}

/// The notes that start in a column of the velocity lane. With several of them, selected ones or
/// that on the cursor row come first.
fn starts(app: &App, x: u16) -> Vec<usize> {
    let Some(c) = app.clip() else { return vec![] };
    let (v, pitch) = (app.roll.view, app.roll.pitch);
    let col = x as i64 - v.area.x as i64;
    let all: Vec<usize> = (0..c.notes.len()).filter(|i| c.notes[*i].start < c.len && v.col(c.notes[*i].start) == col).collect();
    let only = |f: &dyn Fn(&Note) -> bool| -> Vec<usize> { all.iter().copied().filter(|i| f(&c.notes[*i])).collect() };
    let sel = only(&|n| n.sel);
    if !sel.is_empty() {
        return sel;
    }
    let row = only(&|n| n.pitch == pitch);
    if row.is_empty() { all } else { row }
}

fn set_vel(app: &mut App, x: u16, vel: u8) {
    let on = starts(app, x);
    if on.is_empty() {
        return;
    }
    app.mark_drag();
    if let Some(ns) = notes(app) {
        on.into_iter().for_each(|i| ns[i].vel = vel);
    }
    app.roll.vel = vel;
}

pub fn vel_down(app: &mut App, x: u16, y: u16, mods: KeyModifiers) {
    // The bars are one cell wide, so the cells next to one also belong to it.
    let near = [x, x.saturating_sub(1), x + 1].into_iter().find(|x| !starts(app, *x).is_empty());
    let on = near.map_or(vec![], |x| starts(app, x));
    let mut group = None;
    if let Some(c) = app.clip() {
        let sel = c.notes.iter().filter(|n| n.sel).count();
        let grabbed = on.first().is_some_and(|i| c.notes[*i].sel);
        let which: Vec<bool> = c.notes.iter().enumerate().map(|(i, n)| if grabbed { n.sel } else { on.contains(&i) }).collect();
        if !on.is_empty() && (grabbed && sel > 1 || mods.contains(KeyModifiers::CONTROL)) {
            group = Some((y, c.notes.clone(), which));
        }
    }
    let relative = group.is_some();
    let x = near.unwrap_or(x);
    app.drag = Drag::Vel { last: (x, y), group };
    if !relative {
        drag(app, x, y, mods);
    }
}

pub fn up(app: &mut App, d: Drag) {
    match d {
        Drag::Notes { orig, moved: true, .. } | Drag::Size { orig, moved: true, new: false, .. } => {
            if app.clip().is_some_and(|c| c.notes == orig) {
                app.unmark();
            } else {
                settle(app);
            }
        }
        Drag::Size { moved: true, .. } => settle(app),
        Drag::Notes { click, .. } | Drag::Size { click, .. } => match click {
            Click::Keep => {}
            Click::Only(i) => {
                app.clear_sel();
                if let Some(n) = notes(app).and_then(|n| n.get_mut(i)) {
                    n.sel = true;
                }
            }
            Click::Deselect(i) => {
                if let Some(n) = notes(app).and_then(|n| n.get_mut(i)) {
                    n.sel = false;
                }
            }
            Click::Delete(i) => {
                app.mark("");
                if let Some(n) = notes(app).filter(|n| i < n.len()) {
                    n.remove(i);
                }
            }
        },
        _ => {}
    }
}

/// After a drag, moved notes replace those of which the start is covered and cut those that are
/// still sounding.
fn settle(app: &mut App) {
    let Some(all) = notes(app) else { return };
    let (moved, mut rest): (Vec<_>, Vec<_>) = all.drain(..).partition(|n| n.sel);
    for m in &moved {
        rest.retain(|n| n.pitch != m.pitch || n.start < m.start || n.start >= m.end());
        for n in rest.iter_mut().filter(|n| n.pitch == m.pitch && n.start < m.start && n.end() > m.start) {
            n.len = m.start - n.start;
        }
    }
    moved.into_iter().for_each(|n| place(&mut rest, n));
    *all = rest;
    app.resend();
}

/// Largest index of the top row.
pub fn max_top(app: &App) -> i32 {
    app.rows().len().saturating_sub(app.roll_height()) as i32
}

/// Scrolls while a drag is held at the border of the grid.
pub fn tick(app: &mut App) {
    let Some((x, y, mods)) = app.pull.0 else { return };
    let rows = matches!(app.drag, Drag::Notes { .. } | Drag::Marquee { .. });
    if !rows && !matches!(app.drag, Drag::Size { .. } | Drag::Paint { .. }) || app.pull.1.elapsed() < Duration::from_millis(50) {
        return;
    }
    let (v, len) = (app.roll.view, app.clip().map_or(0, |c| c.len));
    let a = v.area;
    // Without the velocity lane, there can be nothing below the grid.
    let low = a.bottom().saturating_sub(if app.hits.iter().any(|h| h.1 == Hit::RollVel) { 0 } else { 1 });
    let dx = if x < a.x { -1 } else if x + 1 >= a.right() && v.at + a.width as i64 * v.tpc < len { 1 } else { 0 };
    let dy = if !rows { 0 } else if y < a.y { -1 } else if y >= low { 1 } else { 0 };
    let at = (v.at + dx * 2 * v.tpc).max(0);
    let top = (app.roll.top as i32 + dy).clamp(0, max_top(app)) as usize;
    if (at, top) != (v.at, app.roll.top) {
        (app.roll.view.at, app.roll.top) = (at, top);
        app.pull.1 = Instant::now();
        drag(app, x, y, mods);
    }
}
