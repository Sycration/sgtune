//! Keyboard and mouse input.

use crate::actions::{Act, Pane, lookup};
use crate::graph::{View, solve};
use crate::app::{App, Drag, HandleAt, Hit, Modal, Ref, place};
use crate::browse::{Job, Out};
use crate::music::{MAX_TICK, PPQ};
use crate::ui;
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;

/// The name of a key as used in the command table, such as `ctrl+s` or `shift+up`.
fn key_name(k: &KeyEvent) -> String {
    let mut m = k.modifiers;
    let base = match k.code {
        KeyCode::Char(' ') => "space".to_string(),
        KeyCode::Char(c) => {
            // Shift is already part of the character.
            let upper = m.contains(KeyModifiers::SHIFT) && c.is_lowercase();
            m.remove(KeyModifiers::SHIFT);
            if upper { c.to_uppercase().collect() } else { c.to_string() }
        }
        KeyCode::Enter => "enter".into(),
        KeyCode::Esc => "esc".into(),
        KeyCode::Tab | KeyCode::BackTab => {
            m.remove(KeyModifiers::SHIFT);
            "tab".into()
        }
        KeyCode::Backspace => "backspace".into(),
        KeyCode::Delete => "delete".into(),
        KeyCode::Up => "up".into(),
        KeyCode::Down => "down".into(),
        KeyCode::Left => "left".into(),
        KeyCode::Right => "right".into(),
        KeyCode::Home => "home".into(),
        KeyCode::End => "end".into(),
        KeyCode::PageUp => "pageup".into(),
        KeyCode::PageDown => "pagedown".into(),
        KeyCode::F(n) => format!("f{n}"),
        _ => return String::new(),
    };
    let mut s = String::new();
    for (bit, name) in [(KeyModifiers::CONTROL, "ctrl+"), (KeyModifiers::ALT, "alt+"), (KeyModifiers::SHIFT, "shift+")] {
        if m.contains(bit) {
            s.push_str(name);
        }
    }
    s + &base
}

pub fn key(app: &mut App, k: KeyEvent) {
    let plain = !k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
    if k.kind == KeyEventKind::Release {
        if let KeyCode::Char(c) = k.code {
            app.key_up(c.to_ascii_lowercase());
        }
        return;
    }
    if !matches!(app.modal, Modal::None) {
        return modal_key(app, k, plain);
    }
    if app.keys && plain && let KeyCode::Char(c) = k.code
        // Shifted letters are still commands.
        && !c.is_uppercase()
        && !(k.modifiers.contains(KeyModifiers::SHIFT) && c.is_alphabetic())
    {
        if app.key_pitch(c).is_some() {
            return app.key_down(c);
        }
        if (c == 'z' || c == 'x') && !app.drums() {
            app.finish_held();
            app.octave = (app.octave + if c == 'x' { 1 } else { -1 }).clamp(-4, 4);
            return;
        }
    }
    let name = key_name(&k);
    if app.keys && name == "esc" {
        return app.act(Act::Keys);
    }
    let Some(a) = lookup(&name, app.focus) else { return };
    let once = matches!(a, Act::Play | Act::Rec | Act::Loop | Act::Click | Act::Keys | Act::Zoom | Act::Mute | Act::Solo);
    if !(once && k.kind == KeyEventKind::Repeat) {
        app.act(a);
    }
}

fn modal_key(app: &mut App, k: KeyEvent, plain: bool) {
    if let Modal::Files(b) = &mut app.modal {
        let out = b.key(k);
        return app.browsed(out);
    }
    let quit = !plain && matches!(k.code, KeyCode::Char('c' | 'q'));
    if k.code == KeyCode::Esc || quit {
        return app.close();
    }
    match &mut app.modal {
        Modal::None | Modal::Files(_) => {}
        Modal::Help(s) => match k.code {
            KeyCode::Down | KeyCode::Right | KeyCode::PageDown | KeyCode::Char(' ') => *s += 1,
            KeyCode::Up | KeyCode::Left | KeyCode::PageUp => *s = s.saturating_sub(1),
            _ => app.modal = Modal::None,
        },
        Modal::List { items, query, sel, .. } => {
            let n = App::matches(items, query).len();
            match k.code {
                KeyCode::Up => *sel = if *sel == 0 { n.saturating_sub(1) } else { *sel - 1 },
                KeyCode::Down | KeyCode::Tab => *sel = if *sel + 1 >= n { 0 } else { *sel + 1 },
                KeyCode::PageUp => *sel = sel.saturating_sub(10),
                KeyCode::PageDown => *sel = (*sel + 10).min(n.saturating_sub(1)),
                KeyCode::Backspace => {
                    query.pop();
                    *sel = 0;
                }
                KeyCode::Char(c) if plain => {
                    query.push(c);
                    *sel = 0;
                }
                KeyCode::Enter => {
                    let s = *sel;
                    choose(app, s);
                }
                _ => {}
            }
        }
        Modal::Text { text, ask, fresh, .. } => match k.code {
            KeyCode::Enter => {
                let (ask, text) = (*ask, text.clone());
                app.answer(ask, &text);
            }
            KeyCode::Backspace => {
                if std::mem::take(fresh) {
                    text.clear();
                }
                text.pop();
            }
            KeyCode::Char('u') if !plain => text.clear(),
            KeyCode::Char(c) if plain => {
                if std::mem::take(fresh) {
                    text.clear();
                }
                text.push(c);
            }
            KeyCode::Left | KeyCode::Right | KeyCode::End => *fresh = false,
            _ => {}
        },
    }
}

fn choose(app: &mut App, row: usize) {
    let Modal::List { items, query, .. } = &app.modal else { return };
    if let Some(i) = App::matches(items, query).get(row) {
        let p = items[*i].pick.clone();
        app.pick(p);
    }
}

pub fn paste(app: &mut App, s: &str) {
    if let Modal::Files(b) = &mut app.modal {
        return b.insert(s);
    }
    if let Modal::Text { text, fresh, .. } = &mut app.modal {
        if std::mem::take(fresh) {
            text.clear();
        }
        text.extend(s.chars().filter(|c| !c.is_control()));
    }
}

fn row_at(app: &App, y: u16) -> usize {
    let a = app.roll.view.area;
    let line = (y.max(a.y) - a.y) as usize;
    let k = if app.roll.half { line * 2 } else { line / app.roll.tall as usize };
    (app.roll.top + k).min(app.rows().len().saturating_sub(1))
}

fn track_at(app: &App, y: u16) -> usize {
    app.top + (y.max(app.view.area.y) - app.view.area.y) as usize / app.row_h.max(1) as usize
}

fn snap(t: i64, g: i64) -> i64 {
    (t + g / 2).div_euclid(g) * g
}

pub fn mouse(app: &mut App, m: MouseEvent) {
    let (x, y) = (m.column, m.row);
    let inside = |r: &Rect| x >= r.x && x < r.right() && y >= r.y && y < r.bottom();
    let hit = app.hits.iter().rev().find(|(r, _)| inside(r)).map(|h| h.1);
    match m.kind {
        MouseEventKind::Down(b) => {
            if let Some(h) = hit {
                down(app, h, b, x, y, m.modifiers);
            }
        }
        MouseEventKind::Drag(_) => drag(app, x, y, m.modifiers),
        MouseEventKind::Up(_) => up(app),
        MouseEventKind::ScrollUp => scroll(app, hit, -1, m.modifiers),
        MouseEventKind::ScrollDown => scroll(app, hit, 1, m.modifiers),
        MouseEventKind::ScrollLeft => scroll(app, hit, -1, KeyModifiers::SHIFT),
        MouseEventKind::ScrollRight => scroll(app, hit, 1, KeyModifiers::SHIFT),
        _ => {}
    }
}

fn down(app: &mut App, h: Hit, b: MouseButton, x: u16, y: u16, mods: KeyModifiers) {
    let left = b == MouseButton::Left;
    let double = left && app.double_click(x, y);
    // A click in a pane also gives it the focus.
    let pane = match h {
        Hit::Pane(p) => Some(p),
        Hit::SongRuler | Hit::SongLane => Some(Pane::Song),
        Hit::RollRuler | Hit::RollKeys | Hit::RollGrid | Hit::RollVel => Some(Pane::Roll),
        Hit::Param(Ref::Patch(..) | Ref::Fx(..), ..) | Hit::Pad(_) | Hit::Graph(_) | Hit::Device(_) | Hit::MasterDevice(_) => Some(Pane::Sound),
        Hit::Act(Act::PrevPreset | Act::NextPreset | Act::Presets | Act::AddFx | Act::Menu) => Some(Pane::Sound),
        Hit::Param(..) => Some(Pane::Mix),
        _ => None,
    };
    if let Some(p) = pane {
        app.act(Act::Goto(p));
    }
    match h {
        Hit::Act(a) => app.act(a),
        Hit::Item(i) => choose(app, i),
        Hit::Device(i) => {
            app.open_device(i);
            if !left {
                app.act(Act::Menu);
            } else if double {
                app.act(Act::Instrument);
            } else {
                app.drag = Drag::Device { at: x, moved: false };
            }
        }
        Hit::MasterDevice(i) => {
            app.on_master = true;
            app.open_device(i);
            if !left {
                app.act(Act::Menu);
            }
        }
        Hit::Entry(_) | Hit::Place(_) | Hit::Crumb(_) | Hit::File(_) => file_down(app, h, double),
        Hit::Outside => app.close(),
        Hit::Header(i) => {
            app.select_track(i as i32);
            if !left {
                app.track_menu();
            } else if double {
                app.act(Act::Goto(Pane::Sound));
            } else {
                let column = app.hits.iter().any(|(r, h)| matches!(h, Hit::Header(_)) && r.x == 0 && x < r.right() && y >= r.y && y < r.bottom());
                app.drag = Drag::Track { column, moved: false };
            }
        }
        Hit::TrackMenu(i) => {
            app.select_track(i as i32);
            app.track_menu();
        }
        Hit::Mute(i) | Hit::Solo(i) => {
            let (track, master) = (app.track, app.on_master);
            app.track = i;
            app.on_master = false;
            app.act(if matches!(h, Hit::Mute(_)) { Act::Mute } else { Act::Solo });
            (app.track, app.on_master) = (track, master);
        }
        Hit::Param(r, rect, vertical) => {
            app.point_at(r);
            if double || !left {
                let d = app.def(r).def;
                app.set(r, d);
                return;
            }
            app.drag = Drag::Param { r, from: app.def(r).norm(app.get(r)), at: (x, y), rect, vertical };
            if app.def(r).stepped() && x >= rect.x && x < rect.right() {
                drag(app, x, y, mods);
            }
        }
        Hit::Pad(p) => {
            app.roll.pitch = p;
            if left {
                app.preview(p, 110);
            } else {
                app.act(Act::PadSound);
            }
        }
        Hit::Graph(area) => {
            let far = |h: &&HandleAt| (h.at.0 as i32 - x as i32).pow(2) + (h.at.1 as i32 - y as i32).pow(2) * 4;
            let Some(h) = app.handles.iter().filter(|h| h.area == area).min_by_key(far) else { return };
            let (hx, hy) = (h.x, h.y);
            let h = h.clone();
            if let Some(r) = hx.or(hy) {
                app.point_at(r);
            }
            if double || !left {
                let def = |r: Option<Ref>| r.map(|r| (r, app.def(r).def));
                let (a, b) = (def(hx), def(hy));
                app.set_both(a, b);
                return;
            }
            let norm = |r: Option<Ref>| r.map_or(0.0, |r| app.def(r).norm(app.get(r)));
            // A handle outside of the graph is shown at the edge and dragged from there.
            let start = app.with_view(&h, h.handle.at);
            let start = (start.0.clamp(0.0, 1.0), start.1.clamp(0.0, 1.0));
            app.drag = Drag::Handle { h, from: (norm(hx), norm(hy)), start, at: (x, y) };
        }
        Hit::SongRuler => {
            let t = app.view.tick(x);
            if left {
                app.drag = Drag::LoopRange { from: t.max(0), moved: false };
            } else {
                let bar = app.song.bar();
                app.seek(t / bar * bar);
                app.drag = Drag::Scrub;
            }
        }
        Hit::SongLane => song_down(app, b, x, y, double),
        Hit::RollRuler => {
            let g = app.grid();
            app.roll.at = app.roll.view.tick(x.max(app.roll.view.area.x)).max(0) / g * g;
            app.act(Act::PlayHere);
        }
        Hit::RollKeys => {
            let p = app.rows()[row_at(app, y)];
            app.roll.pitch = p;
            app.preview(p, 100);
            app.drag = Drag::Keys(p);
        }
        Hit::RollGrid => roll_down(app, b, x, y, mods),
        Hit::RollVel => {
            app.mark("");
            app.drag = Drag::Vel;
            drag(app, x, y, mods);
        }
        Hit::Pane(_) | Hit::Block => {}
    }
}

fn file_down(app: &mut App, h: Hit, double: bool) {
    let Modal::Files(b) = &mut app.modal else { return };
    let mut out = Out::Stay;
    match h {
        Hit::File(btn) => out = b.press(btn),
        // Folders and files are opened by a double click.
        Hit::Entry(i) => {
            b.replace = None;
            b.folder = None;
            b.select(i);
            if double {
                out = b.accept();
            }
        }
        Hit::Place(i) => b.place(i),
        Hit::Crumb(i) => {
            let dir = b.crumbs().get(i).map(|c| c.1.clone());
            b.folder = None;
            b.go(dir);
        }
        _ => {}
    }
    app.browsed(out);
}

fn song_down(app: &mut App, b: MouseButton, x: u16, y: u16, double: bool) {
    let i = track_at(app, y);
    if i >= app.song.tracks.len() {
        return;
    }
    app.select_track(i as i32);
    let t = app.view.tick(x).clamp(0, MAX_TICK - 1);
    let bar = app.song.bar();
    let clip = app.song.tracks[i].clip_at(t);
    app.cur = match clip {
        Some(c) => (t / bar * bar).max(app.song.tracks[i].clips[c].start),
        None => t / bar * bar,
    };
    if b == MouseButton::Right {
        return app.act(Act::Delete);
    }
    if double {
        return app.act(Act::Enter);
    }
    if let Some(idx) = clip {
        let c = &app.song.tracks[i].clips[idx];
        // The last cell of a clip is the handle for its length.
        let last = app.view.col(c.end() - 1) - app.view.col(c.start) > 1
            && app.view.col(c.end() - 1) == (x - app.view.area.x) as i64;
        app.drag = if last {
            Drag::ClipEnd { track: i, idx, orig: app.song.tracks[i].clips.clone() }
        } else {
            let orig = app.song.tracks.iter().map(|t| t.clips.clone()).collect();
            Drag::Clip { track: i, idx, grab: t - c.start, orig, moved: false }
        };
    }
}

fn roll_down(app: &mut App, b: MouseButton, x: u16, y: u16, mods: KeyModifiers) {
    let t = app.roll.view.tick(x).max(0);
    let row = row_at(app, y);
    let mut pitch = app.rows()[row];
    let tpc = app.roll.view.tpc;
    // A note is hit if any part of it is in the cell.
    let find = |app: &App, p: u8| {
        app.note_at(t, p).or_else(|| {
            let c = app.clip()?;
            c.notes.iter().position(|n| n.pitch == p && n.start < t + tpc && n.end() > t)
        })
    };
    let mut note = find(app, pitch);
    if note.is_none() && app.roll.half && let Some(p) = app.rows().get(row + 1).copied() {
        note = find(app, p);
        if note.is_some() {
            pitch = p;
        }
    }
    let g = app.grid();
    app.roll.anchor = None;
    app.roll.pitch = pitch;
    app.roll.at = t / g * g;
    if b == MouseButton::Right || b == MouseButton::Middle {
        app.mark("");
        app.drag = Drag::Erase;
        return drag(app, x, y, mods);
    }
    if mods.intersects(KeyModifiers::SHIFT | KeyModifiers::CONTROL) && note.is_none() {
        app.drag = Drag::Marquee { from: (t, row) };
        return;
    }
    let was_new = note.is_none();
    if was_new {
        app.clear_sel();
        app.add_note(app.roll.at, pitch);
        note = app.note_at(app.roll.at, pitch);
    }
    let Some(i) = note else { return };
    let track = app.track;
    let Some(ci) = app.clip_idx() else { return };
    let n = app.song.tracks[track].clips[ci].notes[i].clone();
    if !was_new {
        if mods.contains(KeyModifiers::SHIFT) {
            let s = &mut app.song.tracks[track].clips[ci].notes[i].sel;
            *s = !*s;
            return;
        }
        if !n.sel {
            app.clear_sel();
        }
        app.roll.vel = n.vel;
        app.roll.len = n.len;
        app.preview(pitch, n.vel);
    }
    app.song.tracks[track].clips[ci].notes[i].sel = true;
    let orig = app.song.tracks[track].clips[ci].notes.clone();
    let v = app.roll.view;
    let tail = v.col(n.end() - 1) == v.col(t) && (was_new || v.col(n.start) != v.col(t));
    app.drag = if tail {
        Drag::Size { grab: n.end(), orig }
    } else {
        Drag::Notes { grab: (t, row), orig, moved: false, was_new }
    };
}

/// The new position of the selected track while it is dragged. The headers are in a column in the
/// song pane and in a row in the mixer. Past the visible headers, the track is moved step by step.
fn track_target(app: &App, column: bool, x: u16, y: u16) -> Option<usize> {
    let p = if column { y } else { x };
    let heads = app.hits.iter().filter_map(|(r, h)| match h {
        Hit::Header(i) if column && r.x == 0 => Some((r.y, r.bottom(), *i)),
        Hit::Header(i) if !column && r.x > 0 => Some((r.x, r.right(), *i)),
        _ => None,
    });
    let heads: Vec<_> = heads.collect();
    let (first, last) = (heads.first()?, heads.last()?);
    let to = if p < first.0 {
        app.track.checked_sub(1)?
    } else if p >= last.1 {
        app.track + 1
    } else {
        heads.iter().find(|h| p >= h.0 && p < h.1)?.2
    };
    (to != app.track && to < app.song.tracks.len()).then_some(to)
}

/// The position to which the selected effect is moved. Names have different widths, so the
/// pointer must be where the dragged effect will be; otherwise it would jump back and forth.
fn device_target(app: &App, x: u16) -> Option<usize> {
    let devices = || app.hits.iter().filter_map(|(r, h)| if let Hit::Device(i) = h { Some((*r, *i)) } else { None });
    let w = devices().find(|d| d.1 == app.device)?.0.width;
    let (r, to) = devices().find(|(r, _)| x >= r.x && x < r.right())?;
    let there = if to > app.device { x + w >= r.right() } else { x < r.x + w };
    (there && app.can_move_fx(to)).then_some(to)
}

fn drag(app: &mut App, x: u16, y: u16, mods: KeyModifiers) {
    let mut d = std::mem::replace(&mut app.drag, Drag::None);
    let g = app.grid();
    let bar = app.song.bar();
    match &mut d {
        Drag::None => {}
        Drag::Handle { h, from, start, at } => {
            // As with sliders, ctrl gives fine steps.
            let fine = if mods.contains(KeyModifiers::CONTROL) { 0.2 } else { 1.0 };
            let dx = (x as f32 - at.0 as f32) / h.area.width as f32 * fine;
            let dy = (at.1 as f32 - y as f32) / h.area.height as f32 * fine;
            let (a, b) = app.with_view(h, |v| {
                let find = |name: Option<&str>| name.and_then(|n| v.find(n));
                let mut moved = v.v.to_vec();
                let mut a = None;
                if let Some(i) = find(h.handle.x) {
                    let guess = from.0 + dx / h.handle.span.0;
                    let n = if dx == 0.0 { Some(from.0) } else { solve(v, i, |v| (h.handle.at)(v).0, start.0 + dx, guess) };
                    if let Some(n) = n {
                        moved[i] = v.defs[i].denorm(n);
                        a = h.x.map(|r| (r, moved[i]));
                    }
                }
                // The height can depend on the first parameter as well.
                let v = View { v: &moved, ..*v };
                let b = find(h.handle.y).and_then(|i| {
                    let guess = from.1 + dy / h.handle.span.1;
                    let n = if dy == 0.0 { Some(from.1) } else { solve(&v, i, |v| (h.handle.at)(v).1, start.1 + dy, guess) };
                    h.y.zip(n).map(|(r, n)| (r, v.defs[i].denorm(n)))
                });
                (a, b)
            });
            app.set_both(a, b);
        }
        Drag::Param { r, from, at, rect, vertical } => {
            let def = app.def(*r);
            if *vertical {
                let start = ui::fader_pos(def.denorm(*from));
                let v = start + (at.1 as f32 - y as f32) / rect.height.max(1) as f32;
                app.set(*r, ui::fader_value(v));
            } else if def.stepped() {
                let i = (x.saturating_sub(rect.x)) as f32 / (rect.width as f32 / (def.max - def.min + 1.0)).max(1.0);
                app.set(*r, def.min + i.floor());
            } else {
                // Moving away vertically gives fine steps, as does ctrl.
                let fine = if mods.contains(KeyModifiers::CONTROL) { 0.2 } else { 1.0 };
                let v = *from + (x as f32 - at.0 as f32) / rect.width.max(1) as f32 * fine
                    + (at.1 as f32 - y as f32) * 0.01;
                app.set(*r, def.denorm(v));
            }
        }
        Drag::Track { column, moved } => {
            if let Some(to) = track_target(app, *column, x, y) {
                if !std::mem::replace(moved, true) {
                    app.mark("");
                }
                app.move_track(to);
            }
        }
        Drag::Device { at, moved } => {
            // The names shift when a device is selected, so another one can be under the pointer
            // right after the press. The pointer must have been moved towards the new position.
            let towards = |to: usize| if to > app.device { x >= *at + 2 } else { x + 2 <= *at };
            if let Some(to) = device_target(app, x).filter(|to| towards(*to)) {
                *at = x;
                if !std::mem::replace(moved, true) {
                    app.mark("");
                }
                app.move_fx(to);
            }
        }
        Drag::Notes { grab, orig, moved, was_new } => {
            let t = app.roll.view.tick(x);
            let dt = if (t - grab.0).abs() * 2 >= g || app.roll.view.tpc >= g { snap(t - grab.0, g) } else { 0 };
            let dr = row_at(app, y) as i32 - grab.1 as i32;
            if (dt, dr) != (0, 0) || *moved {
                if !*moved && !*was_new {
                    app.mark("");
                }
                app.mark("drag");
                *moved = true;
                let rows = app.rows();
                let first = orig.iter().filter(|n| n.sel).map(|n| n.start).min().unwrap_or(0);
                let dt = dt.max(-first);
                let before = app.roll.pitch;
                if let Some(i) = app.clip_idx() {
                    let c = &mut app.song.tracks[app.track].clips[i];
                    let len = c.len;
                    c.notes = orig.clone();
                    for n in c.notes.iter_mut().filter(|n| n.sel) {
                        n.start = (n.start + dt).min(len - 1);
                        n.len = n.len.min(len - n.start);
                        let r = App::row_of(&rows, n.pitch) as i32 + dr;
                        n.pitch = rows[r.clamp(0, rows.len() as i32 - 1) as usize];
                    }
                    app.roll.at = (t / g * g).clamp(0, len - 1);
                }
                app.roll.pitch = rows[row_at(app, y)];
                if app.roll.pitch != before {
                    app.preview(app.roll.pitch, app.roll.vel);
                }
            }
        }
        Drag::Size { grab, orig } => {
            app.mark("drag");
            let t = app.roll.view.tick(x) + app.roll.view.tpc;
            let dt = snap(t - *grab, g);
            if let Some(i) = app.clip_idx() {
                let c = &mut app.song.tracks[app.track].clips[i];
                let len = c.len;
                for (n, o) in c.notes.iter_mut().zip(orig.iter()).filter(|(_, o)| o.sel) {
                    n.len = (o.len + dt).max(g.min(o.len)).min(len - o.start);
                    app.roll.len = n.len;
                }
            }
        }
        Drag::Vel => {
            app.mark("vel drag");
            let a = app.roll.view.area;
            let r = app.hits.iter().find(|h| h.1 == Hit::RollVel).map(|h| h.0).unwrap_or(a);
            let v = 1.0 - (y.max(r.y) - r.y) as f32 / r.height.saturating_sub(1).max(1) as f32;
            let vel = (v.clamp(0.0, 1.0) * 126.0) as u8 + 1;
            let t = app.roll.view.tick(x);
            let (tpc, pitch) = (app.roll.view.tpc, app.roll.pitch);
            if let Some(i) = app.clip_idx() {
                let notes = &mut app.song.tracks[app.track].clips[i].notes;
                let here = |n: &crate::music::Note| n.start >= t && n.start < t + tpc;
                // With several notes in a column, selected ones or the cursor row come first.
                let any_sel = notes.iter().any(|n| here(n) && n.sel);
                let any_row = notes.iter().any(|n| here(n) && n.pitch == pitch);
                for n in notes.iter_mut().filter(|n| here(n)) {
                    if (!any_sel || n.sel) && (any_sel || !any_row || n.pitch == pitch) {
                        n.vel = vel;
                    }
                }
            }
            app.roll.vel = vel;
        }
        Drag::Marquee { from } => {
            let (t, row) = (app.roll.view.tick(x).max(0), row_at(app, y));
            let (a, b) = (from.0.min(t), from.0.max(t) + app.roll.view.tpc);
            let (hi, lo) = (from.1.min(row), from.1.max(row));
            let rows = app.rows();
            app.roll.anchor = Some((from.0 / g * g, from.1));
            app.roll.at = t / g * g;
            app.roll.pitch = rows[row];
            if let Some(i) = app.clip_idx() {
                for n in &mut app.song.tracks[app.track].clips[i].notes {
                    let r = App::row_of(&rows, n.pitch);
                    n.sel = n.end() > a && n.start < b && r >= hi && r <= lo;
                }
            }
        }
        Drag::Erase => {
            app.mark("erase");
            let t = app.roll.view.tick(x);
            let (tpc, row, half) = (app.roll.view.tpc, row_at(app, y), app.roll.half);
            let rows = app.rows();
            if let Some(i) = app.clip_idx() {
                app.song.tracks[app.track].clips[i].notes.retain(|n| {
                    let r = App::row_of(&rows, n.pitch);
                    let on = r == row || half && r == row + 1;
                    !(on && n.start < t + tpc && n.end() > t)
                });
            }
        }
        Drag::Clip { track, idx, grab, orig, moved } => {
            let to = track_at(app, y).min(app.song.tracks.len() - 1);
            let c = orig[*track][*idx].clone();
            let fine = if mods.contains(KeyModifiers::CONTROL) { PPQ } else { bar };
            let start = snap(app.view.tick(x) - *grab, fine).max(0);
            if *moved || start != c.start || to != *track {
                if !*moved {
                    app.mark("");
                }
                app.mark("clip drag");
                *moved = true;
                for (t, o) in app.song.tracks.iter_mut().zip(orig.iter()) {
                    t.clips = o.clone();
                }
                app.song.tracks[*track].clips.remove(*idx);
                let t = &mut app.song.tracks[to];
                t.clear_range(start, start + c.span, None);
                t.clips.push(crate::music::Clip { start, ..c });
                t.clips.sort_by_key(|c| c.start);
                app.track = to;
                app.cur = start;
            }
        }
        Drag::ClipEnd { track, idx, orig } => {
            app.mark("clip end");
            let unit = if mods.contains(KeyModifiers::CONTROL) { PPQ } else { bar };
            let end = snap(app.view.tick(x) + app.view.tpc, unit);
            let t = &mut app.song.tracks[*track];
            t.clips = orig.clone();
            let limit = t.next_clip_start(t.clips[*idx].start, Some(*idx));
            let c = &mut t.clips[*idx];
            c.span = (end.min(limit) - c.start).max(unit.min(c.span));
            app.cur = app.cur.min(c.end() - 1);
        }
        Drag::LoopRange { from, moved } => {
            let t = app.view.tick(x).max(0);
            if *moved || (t - *from).abs() >= app.view.tpc.max(bar / 2) {
                app.mark(if *moved { "loop" } else { "" });
                app.mark("loop");
                *moved = true;
                let (a, b) = ((*from).min(t), (*from).max(t));
                app.song.loop_start = a / bar * bar;
                app.song.loop_end = ((b + bar - 1) / bar * bar).max(app.song.loop_start + bar);
                app.song.loop_on = true;
            }
        }
        Drag::Scrub => {
            let t = app.view.tick(x).max(0);
            app.seek(t / bar * bar);
        }
        Drag::Keys(last) => {
            let p = app.rows()[row_at(app, y)];
            if p != *last {
                *last = p;
                app.roll.pitch = p;
                app.preview(p, 100);
            }
        }
    }
    app.drag = d;
}

fn up(app: &mut App) {
    match std::mem::replace(&mut app.drag, Drag::None) {
        Drag::Notes { moved, was_new, .. } => {
            if moved {
                settle(app);
            }
            if was_new || !moved {
                // A single clicked note is not left selected.
                deselect_single(app);
            }
        }
        Drag::Size { .. } => {
            settle(app);
            deselect_single(app);
        }
        // The result of an edit is heard at once, unless the song is playing.
        Drag::Handle { .. } | Drag::Param { r: Ref::Patch(..), .. } if app.drums() && !app.playing() => {
            app.audition();
        }
        Drag::Marquee { .. } => app.roll.anchor = None,
        Drag::LoopRange { from, moved: false } => {
            let bar = app.song.bar();
            app.seek(from / bar * bar);
        }
        _ => {}
    }
}

/// After a drag, moved notes replace those that they cover.
fn settle(app: &mut App) {
    let Some(i) = app.clip_idx() else { return };
    let notes = &mut app.song.tracks[app.track].clips[i].notes;
    let (moved, mut rest): (Vec<_>, Vec<_>) = notes.drain(..).partition(|n| n.sel);
    moved.into_iter().for_each(|n| place(&mut rest, n));
    *notes = rest;
    app.resend();
}

fn deselect_single(app: &mut App) {
    if app.clip().is_some_and(|c| c.notes.iter().filter(|n| n.sel).count() == 1) {
        app.clear_sel();
    }
}

fn scroll(app: &mut App, hit: Option<Hit>, dir: i32, mods: KeyModifiers) {
    let ctrl = mods.contains(KeyModifiers::CONTROL);
    let side = mods.intersects(KeyModifiers::SHIFT | KeyModifiers::ALT);
    if let Modal::List { sel, items, query, .. } = &mut app.modal {
        let n = App::matches(items, query).len() as i32;
        *sel = (*sel as i32 + dir).clamp(0, (n - 1).max(0)) as usize;
        return;
    }
    if let Modal::Files(b) = &mut app.modal {
        // The name that is being typed is not replaced by scrolling.
        if b.job == Job::Open || b.sel.is_some() {
            b.step(dir);
        }
        return;
    }
    if let Modal::Help(s) = &mut app.modal {
        *s = (*s as i32 + dir).max(0) as u16;
        return;
    }
    match hit {
        Some(Hit::Act(Act::Tempo)) => {
            let v = app.song.bpm - dir as f32;
            app.set_tempo(v);
        }
        Some(Hit::Param(r, ..)) => {
            app.point_at(r);
            let v = app.def(r).nudge(app.get(r), -dir as f32 * if ctrl { 1.0 } else { 3.0 }, 100.0);
            app.set(r, v);
        }
        Some(Hit::RollGrid | Hit::RollKeys | Hit::RollVel | Hit::RollRuler) => {
            if ctrl {
                let focus = std::mem::replace(&mut app.focus, Pane::Roll);
                app.act(if dir < 0 { Act::ZoomIn } else { Act::ZoomOut });
                app.focus = focus;
            } else if side || hit == Some(Hit::RollRuler) {
                let v = &mut app.roll.view;
                v.at = (v.at + dir as i64 * 6 * v.tpc).max(0);
            } else {
                let max = app.rows().len().saturating_sub(app.roll_height()) as i32;
                app.roll.top = (app.roll.top as i32 + dir * 2).clamp(0, max.max(0)) as usize;
            }
        }
        Some(Hit::SongLane | Hit::SongRuler) => {
            if ctrl {
                let focus = std::mem::replace(&mut app.focus, Pane::Song);
                app.act(if dir < 0 { Act::ZoomIn } else { Act::ZoomOut });
                app.focus = focus;
            } else {
                let v = &mut app.view;
                v.at = (v.at + dir as i64 * 6 * v.tpc).max(0);
            }
        }
        Some(Hit::Header(_)) => app.select_track(app.track as i32 + dir),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::music::{Clip, Note, Song};
    use crate::{audio, ui};
    use ratatui::buffer::Buffer;
    use ratatui::crossterm::event::{KeyEventState, MouseEventKind::*};

    fn app(song: Song) -> App {
        let mut a = App::new(song, None, audio::Options { silent: true, ..Default::default() });
        a.releases = true;
        draw(&mut a, 140, 44);
        a
    }
    fn draw(a: &mut App, w: u16, h: u16) -> Buffer {
        let mut b = Buffer::empty(Rect::new(0, 0, w, h));
        ui::draw(a, &mut b);
        b
    }
    fn send(a: &mut App, code: KeyCode, modifiers: KeyModifiers, kind: KeyEventKind) {
        key(a, KeyEvent { code, modifiers, kind, state: KeyEventState::NONE });
        draw(a, 140, 44);
    }
    fn press(a: &mut App, s: &str) {
        s.chars().for_each(|c| send(a, KeyCode::Char(c), KeyModifiers::NONE, KeyEventKind::Press));
    }
    fn code(a: &mut App, c: KeyCode) {
        send(a, c, KeyModifiers::NONE, KeyEventKind::Press);
    }
    fn at(a: &mut App, kind: MouseEventKind, x: u16, y: u16) {
        mouse(a, MouseEvent { kind, column: x, row: y, modifiers: KeyModifiers::NONE });
        draw(a, 140, 44);
    }
    fn notes(a: &App) -> Vec<Note> {
        a.clip().map(|c| c.notes.clone()).unwrap_or_default()
    }
    const L: MouseButton = MouseButton::Left;

    #[test]
    fn enter_toggles_a_note_and_makes_the_clip() {
        let mut a = app(Song::starter());
        a.track = 2;
        press(&mut a, "2");
        assert!(a.clip().is_none());
        code(&mut a, KeyCode::Enter);
        assert_eq!(notes(&a).len(), 1);
        code(&mut a, KeyCode::Enter);
        assert_eq!(notes(&a).len(), 0);
        press(&mut a, "uuu");
        assert!(a.song.tracks[2].clips.is_empty());
        press(&mut a, "U");
        assert_eq!(notes(&a).len(), 1);
    }

    #[test]
    fn chord_stamps_stay_in_the_scale() {
        let mut a = app(Song::starter());
        a.track = 2;
        press(&mut a, "2c");
        a.roll.pitch = 57;
        code(&mut a, KeyCode::Enter);
        assert_eq!(notes(&a).iter().map(|n| n.pitch).collect::<Vec<_>>(), [57, 60, 64]);
    }

    #[test]
    fn notes_past_the_end_extend_the_clip() {
        let mut a = app(Song::starter());
        press(&mut a, "2a");
        assert_eq!(a.clip().unwrap().len, 1920);
        a.roll.at = 1920 * 2 + 240;
        press(&mut a, "a");
        assert_eq!((a.clip().unwrap().len, a.clip().unwrap().span), (1920 * 3, 1920 * 3));
    }

    #[test]
    fn range_duplicate_and_paste() {
        let mut a = app(Song::starter());
        press(&mut a, "2a");
        press(&mut a, "v");
        send(&mut a, KeyCode::Right, KeyModifiers::SHIFT, KeyEventKind::Press);
        code(&mut a, KeyCode::Left);
        press(&mut a, "d");
        assert_eq!(notes(&a).iter().map(|n| n.start).collect::<Vec<_>>(), [0, 480]);
        press(&mut a, "y");
        a.roll.at = 960;
        press(&mut a, "p");
        assert_eq!(notes(&a).iter().map(|n| n.start).collect::<Vec<_>>(), [0, 480, 960]);
    }

    #[test]
    fn mouse_adds_moves_resizes_and_erases() {
        let mut a = app(Song::starter());
        a.track = 2;
        press(&mut a, "2");
        code(&mut a, KeyCode::Enter);
        press(&mut a, "u");
        let g = a.roll.view.area;
        let cells = (120 / a.roll.view.tpc) as u16;
        let (x, y) = (g.x + cells * 4, g.y + 5);
        at(&mut a, Down(L), x, y);
        at(&mut a, Up(L), x, y);
        let n = notes(&a);
        assert_eq!((n.len(), n[0].start), (1, 480));
        let p = n[0].pitch;
        // From the first cell: move by two steps and three rows.
        at(&mut a, Down(L), x, y);
        at(&mut a, Drag(L), x + cells, y + 1);
        at(&mut a, Drag(L), x + cells * 2, y + 3);
        at(&mut a, Up(L), x + cells * 2, y + 3);
        assert_eq!((notes(&a)[0].start, notes(&a)[0].pitch), (720, p - 3));
        // From the last cell: change the length.
        let end = x + cells * 3 - 1;
        at(&mut a, Down(L), end, y + 3);
        at(&mut a, Drag(L), end + cells * 2, y + 3);
        at(&mut a, Up(L), end + cells * 2, y + 3);
        assert_eq!((notes(&a)[0].start, notes(&a)[0].len), (720, 360));
        press(&mut a, "u");
        assert_eq!(notes(&a)[0].len, 120);
        press(&mut a, "u");
        assert_eq!(notes(&a)[0].start, 480);
        at(&mut a, Down(MouseButton::Right), x, y);
        assert!(notes(&a).is_empty());
    }

    #[test]
    fn dragging_a_clip_keeps_others_until_it_is_dropped() {
        let mut s = Song::starter();
        s.tracks[0].clips = vec![Clip::new(0, 1920), Clip::new(3840, 1920)];
        let mut a = app(s);
        press(&mut a, "1");
        let v = a.view;
        let col = |bar: i64| v.area.x + v.col(bar * 1920) as u16 + 1;
        let y = v.area.y;
        at(&mut a, Down(L), col(0), y);
        at(&mut a, Drag(L), col(2), y);
        assert_eq!(a.song.tracks[0].clips.len(), 1);
        at(&mut a, Drag(L), col(4), y);
        at(&mut a, Up(L), col(4), y);
        let starts: Vec<_> = a.song.tracks[0].clips.iter().map(|c| c.start).collect();
        assert_eq!(starts, [3840, 7680]);
        press(&mut a, "u");
        assert_eq!(a.song.tracks[0].clips[0].start, 0);
    }

    #[test]
    fn step_input_with_held_chords() {
        let mut a = app(Song::starter());
        a.track = 2;
        press(&mut a, "2r");
        assert!(a.keys && a.rec);
        press(&mut a, "ad");
        for c in ['a', 'd'] {
            send(&mut a, KeyCode::Char(c), KeyModifiers::NONE, KeyEventKind::Release);
        }
        press(&mut a, "g");
        let n = notes(&a);
        assert_eq!(n.iter().map(|n| (n.start, n.pitch)).collect::<Vec<_>>(), [(0, 60), (0, 64), (120, 67)]);
    }

    #[test]
    fn live_recording_is_quantized_to_a_clip() {
        let mut a = app(Song::starter());
        a.track = 1;
        a.song.loop_on = false;
        press(&mut a, "2r");
        a.play_from(0, false);
        std::thread::sleep(std::time::Duration::from_millis(520));
        press(&mut a, "a");
        std::thread::sleep(std::time::Duration::from_millis(120));
        send(&mut a, KeyCode::Char('a'), KeyModifiers::NONE, KeyEventKind::Release);
        a.act(Act::Play);
        let c = &a.song.tracks[1].clips[0];
        assert_eq!(c.notes.len(), 1);
        assert!(c.notes[0].start % 120 == 0 && (360..=720).contains(&c.notes[0].start), "{:?}", c.notes);
    }

    #[test]
    fn effect_chains_are_edited_with_keys() {
        use crate::fx::FxKind;
        let mut a = app(Song::starter());
        let kinds = |a: &App| a.song.tracks[1].fx.iter().map(|s| s.kind).collect::<Vec<_>>();
        a.track = 1;
        press(&mut a, "3a");
        for c in "reverb".chars() {
            code(&mut a, KeyCode::Char(c));
        }
        code(&mut a, KeyCode::Enter);
        press(&mut a, "a");
        code(&mut a, KeyCode::Enter);
        assert_eq!(kinds(&a), [FxKind::Reverb, FxKind::Eq]);
        send(&mut a, KeyCode::Left, KeyModifiers::ALT, KeyEventKind::Press);
        assert_eq!(kinds(&a), [FxKind::Eq, FxKind::Reverb]);
        // The moved effect is still selected; its second parameter is changed.
        code(&mut a, KeyCode::Down);
        code(&mut a, KeyCode::Right);
        assert!(a.song.tracks[1].fx[0].values[1] > 0.0);
        press(&mut a, "B");
        assert!(!a.song.tracks[1].fx[0].on);
        press(&mut a, "x");
        assert_eq!(kinds(&a), [FxKind::Reverb]);
        press(&mut a, "uuuuu");
        assert!(kinds(&a).len() < 2);
        let r = Song::from_json(&a.song.to_json()).unwrap();
        assert_eq!(r.tracks[1].fx.len(), a.song.tracks[1].fx.len());
    }

    #[test]
    fn songs_are_saved_and_opened_in_the_browser() {
        let mut a = app(Song::starter());
        a.song.bpm = 97.0;
        a.dirty = true;
        // A save that was cancelled must not lead to the end of the program later.
        a.act(Act::Quit);
        code(&mut a, KeyCode::Enter);
        assert!(matches!(a.modal, Modal::Files(_)));
        code(&mut a, KeyCode::Esc);
        a.act(Act::SaveAs);
        press(&mut a, "first song");
        code(&mut a, KeyCode::Enter);
        assert!(!a.quit && !a.dirty && matches!(a.modal, Modal::None));
        assert!(a.path.as_ref().unwrap().ends_with("first song.sgtune"));
        a.act(Act::New);
        assert_ne!(a.song.bpm, 97.0);
        a.dirty = true;
        a.act(Act::Open);
        press(&mut a, "first");
        for (w, h) in [(140, 44), (80, 24), (41, 12), (10, 3)] {
            draw(&mut a, w, h);
        }
        code(&mut a, KeyCode::Enter);
        // The question about unsaved changes follows the choice of a file.
        assert!(matches!(a.modal, Modal::List { .. }));
        code(&mut a, KeyCode::Down);
        code(&mut a, KeyCode::Enter);
        assert_eq!(a.song.bpm, 97.0);
        assert_eq!(crate::files::recent().len(), 1);
        a.act(Act::Export);
        code(&mut a, KeyCode::Enter);
        assert!(matches!(&a.modal, Modal::Files(b) if b.error.is_some()), "an empty song is not exported");
    }

    fn spot(a: &App, f: impl Fn(&Hit) -> bool) -> Rect {
        a.hits.iter().rev().find(|h| f(&h.1)).expect("no such target").0
    }
    fn effects(a: &App) -> Vec<&'static str> {
        a.song.tracks[a.track].fx.iter().map(|s| s.kind.info().name).collect()
    }

    #[test]
    fn tracks_are_moved_and_deleted_with_the_mouse() {
        let mut a = app(crate::demo::demo());
        let names = |a: &App| a.song.tracks.iter().map(|t| t.name.clone()).collect::<Vec<_>>();
        let before = names(&a);
        for pane in [Pane::Song, Pane::Mix] {
            a.act(Act::Goto(pane));
            draw(&mut a, 140, 44);
            let song = pane == Pane::Song;
            let head = |a: &App, i: usize| {
                a.hits.iter().find(|(r, h)| matches!(h, Hit::Header(k) if *k == i) && (r.x == 0) == song).unwrap().0
            };
            let (from, to) = (head(&a, 0), head(&a, 2));
            at(&mut a, Down(L), from.x + 3, from.y);
            at(&mut a, Drag(L), to.x + 3, to.y);
            at(&mut a, Drag(L), to.x + 4, to.y);
            at(&mut a, Up(L), to.x + 4, to.y);
            let mut want = before.clone();
            want[..3].rotate_left(1);
            assert_eq!(names(&a), want, "{pane:?}");
            // One undo step for the whole drag.
            press(&mut a, "u");
            assert_eq!(names(&a), before);
        }
        let r = spot(&a, |h| matches!(h, Hit::Header(1)));
        at(&mut a, Down(MouseButton::Right), r.x + 3, r.y);
        press(&mut a, "delete");
        code(&mut a, KeyCode::Enter);
        assert_eq!(names(&a).len(), before.len() - 1);
        assert!(!names(&a).contains(&before[1]));
    }

    #[test]
    fn effects_are_moved_and_swapped() {
        let mut a = app(Song::starter());
        a.act(Act::Goto(Pane::Sound));
        a.song.tracks[0].fx.clear();
        for name in ["ring mod", "3-band comp"] {
            a.act(Act::AddFx);
            press(&mut a, name);
            code(&mut a, KeyCode::Enter);
        }
        assert_eq!(effects(&a), ["Ring Modulator", "3-Band Compressor"]);
        // The pointer passes over the wider name without the order changing back and forth.
        let from = spot(&a, |h| matches!(h, Hit::Device(1)));
        at(&mut a, Down(L), from.x + 1, from.y);
        let to = spot(&a, |h| matches!(h, Hit::Device(2)));
        for x in from.x + 1..to.right() {
            at(&mut a, Drag(L), x, from.y);
        }
        at(&mut a, Up(L), to.right() - 1, from.y);
        assert_eq!(effects(&a), ["3-Band Compressor", "Ring Modulator"]);
        // The first name becomes shorter when the second is selected, which moves the second away
        // from the pointer. A press with a tiny movement leaves the order as it is.
        for x in [0, 1] {
            let r = spot(&a, |h| matches!(h, Hit::Device(2)));
            // Different columns, as this would be a double click otherwise.
            let press = r.right() - 1 - 4 * x;
            at(&mut a, Down(L), press, r.y);
            at(&mut a, Drag(L), press - 1 + 2 * x, r.y);
            at(&mut a, Up(L), press, r.y);
            assert!(matches!(a.modal, Modal::None));
            assert_eq!(effects(&a), ["3-Band Compressor", "Ring Modulator"]);
        }
        // An effect is not moved before the instrument.
        let from = spot(&a, |h| matches!(h, Hit::Device(1)));
        at(&mut a, Down(L), from.x + 1, from.y);
        at(&mut a, Drag(L), 2, from.y);
        at(&mut a, Up(L), 2, from.y);
        assert_eq!(effects(&a), ["3-Band Compressor", "Ring Modulator"]);
        // The effect is swapped in place and stays switched off. The instrument is not changed.
        let synth = a.song.tracks[0].patch.kind;
        a.act(Act::Bypass);
        press(&mut a, "I");
        press(&mut a, "phaser");
        code(&mut a, KeyCode::Enter);
        assert_eq!(effects(&a), ["Allpass Phaser", "Ring Modulator"]);
        assert!(!a.song.tracks[0].fx[0].on && a.song.tracks[0].patch.kind == synth);
        // The buttons of the chain also work while another pane has the focus.
        a.act(Act::Goto(Pane::Song));
        draw(&mut a, 140, 44);
        let r = spot(&a, |h| matches!(h, Hit::Act(Act::AddFx)));
        at(&mut a, Down(L), r.x + 1, r.y);
        assert!(matches!(a.modal, Modal::List { .. }));
    }

    #[test]
    fn drum_pads_are_edited_one_at_a_time() {
        let mut a = app(Song::starter());
        a.act(Act::Goto(Pane::Sound));
        press(&mut a, "I");
        press(&mut a, "layered");
        code(&mut a, KeyCode::Enter);
        let info = a.song.tracks[0].patch.kind.info();
        let values = |a: &App| a.song.tracks[0].patch.values.clone();
        // The pads that differ between two sets of values.
        let changed = |x: &[f32], y: &[f32]| -> Vec<&str> {
            let own = |p: &&crate::synth::Pad| info.page(p.pitch).is_some_and(|r| x[r.clone()] != y[r]);
            info.pads.iter().filter(own).map(|p| p.name).collect()
        };
        let start = values(&a);
        // A handle changes two parameters of the selected pad, in one undo step.
        let r = spot(&a, |h| matches!(h, Hit::Pad(38)));
        at(&mut a, Down(L), r.x + 1, r.y);
        at(&mut a, Up(L), r.x + 1, r.y);
        assert_eq!(a.roll.pitch, 38);
        let get = |a: &App, id: &str| values(a)[info.params.iter().position(|d| d.id() == id).unwrap()];
        let h = a.handles.iter().find(|h| h.x.is_some_and(|r| a.def(r).id() == "snare_tone.decay")).unwrap();
        let (x, y) = h.at;
        at(&mut a, Down(L), x, y);
        at(&mut a, Drag(L), x + 2, y - 1);
        at(&mut a, Drag(L), x + 4, y - 2);
        at(&mut a, Up(L), x + 4, y - 2);
        assert!(get(&a, "snare_tone.decay") > 0.2 && get(&a, "snare_tone.curve") > 0.1);
        assert_eq!(changed(&start, &values(&a)), ["Snare"]);
        a.act(Act::Goto(Pane::Sound));
        press(&mut a, "u");
        assert!(values(&a) == start);
        // Random settings, the clipboard and the sound list change only the selected pad.
        press(&mut a, "g");
        assert_eq!(changed(&start, &values(&a)), ["Snare"]);
        press(&mut a, "y}p");
        assert_eq!(changed(&start, &values(&a)), ["Snare", "Slap"]);
        press(&mut a, "P");
        press(&mut a, "slap studio");
        code(&mut a, KeyCode::Enter);
        press(&mut a, "{P");
        code(&mut a, KeyCode::Enter);
        assert!(values(&a) == start);
        // The cursor stays at the same parameter when another pad is selected.
        press(&mut a, "}");
        let d = |a: &App| info.params[a.param].id();
        a.param = info.params.iter().position(|d| d.id() == "slap_noise.freq").unwrap();
        press(&mut a, "}");
        assert_eq!(d(&a), "clap_noise.freq");
        for (w, h) in [(200, 60), (110, 44), (80, 24), (40, 12)] {
            draw(&mut a, w, h);
        }
    }

    /// All handles of all devices are dragged by a few cells.
    #[test]
    fn handles_follow_the_pointer() {
        use crate::fx::{FxKind, Slot};
        use crate::params::Curve;
        use crate::synth::{Kind, Patch};
        use std::collections::BTreeSet;
        let mut bad = vec![];
        let (mut used, mut idle) = (BTreeSet::new(), BTreeSet::new());
        let synths = Kind::ALL.iter().map(|k| (Some(*k), None));
        let effects = FxKind::ALL.iter().map(|k| (None, Some(*k)));
        let count = |s: Option<Kind>, f: Option<FxKind>| s.map_or_else(|| f.unwrap().info().presets.len(), |k| k.info().presets.len());
        let all = synths.chain(effects).flat_map(|(s, f)| (0..count(s, f)).map(move |i| (s, f, i)));
        for (synth, fx, preset) in all {
            let mut a = app(Song::starter());
            a.on_master = false;
            a.track = 0;
            a.act(Act::Goto(Pane::Sound));
            a.song.tracks[0].fx.clear();
            if let Some(k) = synth {
                a.song.tracks[0].patch = Patch::preset(k, preset).1;
            }
            if let Some(k) = fx {
                a.song.tracks[0].fx.push(Slot::new(99, k, preset));
            }
            a.open_device(fx.is_some() as usize);
            draw(&mut a, 140, 44);
            let kind = synth.map_or_else(|| fx.unwrap().info().name, |k| k.info().name).to_string();
            let name = format!("{kind} {preset}");
            let wanted = a.device_graphs(a.current().unwrap()).iter().any(|g| !g.handles.is_empty());
            if wanted && a.handles.is_empty() {
                bad.push(format!("{name}: no graph is shown"));
            }
            let song = a.song.clone();
            for i in 0..a.handles.len() {
                let (area, (x, y)) = (a.handles[i].area, a.handles[i].at);
                let ids = (a.handles[i].x, a.handles[i].y);
                let label = |a: &App| [ids.0, ids.1].iter().flatten().map(|r| a.def(*r).id()).collect::<Vec<_>>().join(", ");
                // A handle at the position of another one cannot be selected on its own.
                if a.handles.iter().enumerate().any(|(k, h)| k != i && h.area == area && h.at == (x, y)) {
                    bad.push(format!("{name}: {} is covered", label(&a)));
                    continue;
                }
                let smooth = |r: Option<Ref>| r.is_some_and(|r| !matches!(a.def(r).curve, Curve::Int | Curve::Choice(_)));
                let smooth = (smooth(ids.0), smooth(ids.1));
                // Towards the middle, where more room is left.
                let to_x = if x < area.x + area.width / 2 { x + 3 } else { x - 3 };
                let to_y = if y < area.y + area.height / 2 { y + 1 } else { y - 1 };
                for (tx, ty) in [(to_x, y), (x, to_y)] {
                    let horizontal = ty == y;
                    if !(if horizontal { smooth.0 } else { smooth.1 }) {
                        continue;
                    }
                    a.last_click = None;
                    let r = if horizontal { ids.0 } else { ids.1 }.unwrap();
                    let before = a.get(r);
                    at(&mut a, Down(L), x, y);
                    at(&mut a, Drag(L), tx, ty);
                    at(&mut a, Up(L), tx, ty);
                    // In some presets a parameter has no effect, but not in all of them.
                    let id = (kind.clone(), a.def(r).id());
                    if a.get(r) == before {
                        idle.insert(id);
                        a.song = song.clone();
                        continue;
                    }
                    used.insert(id);
                    let Some(h) = a.handles.get(i) else { panic!("{name}: a handle was lost") };
                    let off = if horizontal { h.at.0.abs_diff(tx) } else { h.at.1.abs_diff(ty) };
                    // Handles at the limit of a parameter stay behind, as do those that are limited in
                    // the sound itself.
                    let reach = a.with_view(h, |v| {
                        let k = v.find(if horizontal { h.handle.x } else { h.handle.y }.unwrap()).unwrap();
                        let near = |n: i32| {
                            let mut w = v.v.to_vec();
                            w[k] = v.defs[k].denorm(n as f32 / 200.0);
                            let p = (h.handle.at)(&View { v: &w, ..*v });
                            let (p, to) = if horizontal {
                                (p.0 * area.width as f32, (tx - area.x) as f32)
                            } else {
                                ((1.0 - p.1) * area.height as f32, (ty - area.y) as f32)
                            };
                            (p - to - 0.5).abs() < 1.0
                        };
                        (0..=200).any(near)
                    });
                    let n = a.def(r).norm(a.get(r));
                    if off > 1 && reach && n > 0.0 && n < 1.0 {
                        bad.push(format!("{name}: {} is {off} cells from the pointer", a.def(r).id()));
                    } else if horizontal && h.at.0 == x && n > 0.0 && n < 1.0 {
                        bad.push(format!("{name}: {} does not move", a.def(r).id()));
                    }
                    a.song = song.clone();
                    draw(&mut a, 140, 44);
                }
            }
        }
        bad.extend(idle.difference(&used).map(|(k, id)| format!("{k}: {id} is never changed")));
        assert!(bad.is_empty(), "\n{}", bad.join("\n"));
    }

    /// Every command in every pane, on empty and full songs, at several sizes.
    #[test]
    fn no_command_panics() {
        let empty = Song::empty();
        for song in [empty, Song::starter(), crate::demo::demo()] {
            for (pane, master) in [
                (Pane::Song, false),
                (Pane::Roll, false),
                (Pane::Sound, false),
                (Pane::Sound, true),
                (Pane::Mix, false),
                (Pane::Mix, true),
            ] {
                let mut a = app(song.clone());
                a.on_master = master;
                a.act(Act::Goto(pane));
                for round in 0..3 {
                    for b in crate::actions::BINDS {
                        // Commands that touch files are left out.
                        if matches!(b.act, Act::Save | Act::Recover | Act::Theme | Act::Goto(_) | Act::NextPane) {
                            continue;
                        }
                        a.act(b.act);
                        for (w, h) in [(140, 44), (80, 24), (41, 12), (10, 3), (230, 70)] {
                            draw(&mut a, w, h);
                        }
                        if !matches!(a.modal, Modal::None) {
                            key(&mut a, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
                        }
                    }
                    a.cur = round * 1920 * 9;
                    a.tick();
                }
            }
        }
    }

    #[test]
    fn random_mouse_input_does_not_panic() {
        let mut r = crate::dsp::Rng::new(42);
        let mut a = app(crate::demo::demo());
        for i in 0..6000 {
            if i % 60 == 0 {
                a.act([Act::Goto(Pane::Roll), Act::Goto(Pane::Sound), Act::Goto(Pane::Mix), Act::Half, Act::Fold][r.below(5)]);
            }
            let (x, y) = (r.below(140) as u16, 2 + r.below(42) as u16);
            let b = [L, L, MouseButton::Right][r.below(3)];
            let kind = [Down(b), Drag(b), Drag(b), Up(b), ScrollUp, ScrollDown][r.below(6)];
            let modifiers = [KeyModifiers::NONE, KeyModifiers::SHIFT, KeyModifiers::CONTROL][r.below(3)];
            mouse(&mut a, MouseEvent { kind, column: x, row: y, modifiers });
            a.modal = Modal::None;
            draw(&mut a, 140, 44);
            for t in &a.song.tracks {
                assert!(t.clips.windows(2).all(|w| w[0].end() <= w[1].start), "clips overlap");
            }
        }
    }
}
