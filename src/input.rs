//! Keyboard and mouse input.

use crate::actions::{Act, Pane, lookup};
use crate::graph::{View, solve};
use crate::app::{App, Chain, Device, Drag, HandleAt, Hit, Modal, Place, Ref};
use crate::browse::{Job, Out};
use crate::music::{MAX_TICK, PPQ};
use crate::ui::{self, overlay, shape};
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;

pub mod roll;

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
    match k.kind {
        KeyEventKind::Press => log!(Key, "press", name = key_name(&k), code = k.code, mods = k.modifiers),
        KeyEventKind::Repeat => log!(Key, "repeat", name = key_name(&k), code = k.code, mods = k.modifiers),
        KeyEventKind::Release => log!(Key, "release", name = key_name(&k), code = k.code, mods = k.modifiers),
    }
    let plain = !k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
    if k.kind == KeyEventKind::Release {
        // Some terminals accept the request for releases without sending any, so they are only
        // relied on once there has been one of a letter. Others only send those of keys like tab.
        if let KeyCode::Char(c) = k.code {
            app.releases = true;
            app.key_up(c.to_ascii_lowercase());
        }
        return;
    }
    if !matches!(app.modal, Modal::None) {
        return modal_key(app, k, plain);
    }
    if in_roll(&app.drag) && k.code == KeyCode::Esc {
        return app.cancel_drag();
    }
    if app.keys && plain && let KeyCode::Char(c) = k.code
        // Shifted letters are still commands.
        && !c.is_uppercase()
        && !(k.modifiers.contains(KeyModifiers::SHIFT) && c.is_alphabetic())
    {
        if app.key_pitch(c).is_some() {
            // The key by which the mode was entered can still be held.
            if k.kind != KeyEventKind::Repeat || app.held.iter().any(|h| h.key == c) {
                app.key_down(c);
            }
            return;
        }
        if (c == 'z' || c == 'x') && !app.drums() {
            app.finish_held();
            app.octave = (app.octave + if c == 'x' { 1 } else { -1 }).clamp(-4, 4);
            log!(Play, "octave", to = app.octave);
            return;
        }
    }
    let name = key_name(&k);
    if app.point.is_some() && app.focus == Pane::Sound && app.shape_key(&name) {
        return;
    }
    if app.keys && name == "esc" {
        return app.act(Act::Keys);
    }
    if lookup(&name, app.focus).is_none() {
        log!(Act, "ignore", name = name, error = "no command");
    }
    let Some(a) = lookup(&name, app.focus) else { return };
    let once = matches!(a, Act::Play | Act::Rec | Act::Loop | Act::Click | Act::Dance | Act::Keys | Act::Zoom | Act::Mute | Act::Solo);
    if once && k.kind == KeyEventKind::Repeat {
        log!(Act, "ignore", name = name, error = "repeat of a single command");
    }
    if !(once && k.kind == KeyEventKind::Repeat) {
        // The notes of a drag must not be changed by a command in the meantime.
        if in_roll(&app.drag) && !matches!(a, Act::Play | Act::Loop | Act::Click) {
            up(app);
        }
        app.act(a);
    }
}

fn modal_key(app: &mut App, k: KeyEvent, plain: bool) {
    if k.modifiers.contains(KeyModifiers::CONTROL)
        && let KeyCode::Char(c @ ('c' | 'x' | 'v')) = k.code
    {
        return clipboard(app, c);
    }
    if let Modal::Files(b) = &mut app.modal {
        let out = b.key(k);
        return app.browsed(out);
    }
    let quit = !plain && k.code == KeyCode::Char('q');
    if k.code == KeyCode::Esc || quit {
        return app.close();
    }
    match &mut app.modal {
        Modal::None | Modal::Files(_) => {}
        Modal::Help { sel, top } => {
            let n = overlay::key_sections().len();
            match k.code {
                KeyCode::Down | KeyCode::Tab => (*sel, *top) = ((*sel + 1) % n, 0),
                KeyCode::Up | KeyCode::BackTab => (*sel, *top) = ((*sel + n - 1) % n, 0),
                KeyCode::Right | KeyCode::PageDown | KeyCode::Char(' ') => *top += 10,
                KeyCode::Left | KeyCode::PageUp => *top = top.saturating_sub(10),
                _ => app.modal = Modal::None,
            }
        }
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
                _ => {
                    log!(Act, "ignore", name = key_name(&k), error = "no action in list");
                }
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
            _ => {
                log!(Act, "ignore", name = key_name(&k), error = "no action in text");
            }
        },
    }
}

/// Copies, cuts or pastes the text of the field that is being edited.
fn clipboard(app: &mut App, c: char) {
    if c == 'v' {
        let s = app.text_buf.clone();
        return paste(app, &s);
    }
    let text = match &mut app.modal {
        Modal::Text { text, .. } => text,
        Modal::List { query, .. } => query,
        Modal::Files(b) => b.folder.as_mut().unwrap_or(&mut b.text),
        _ => return,
    };
    if !text.is_empty() {
        app.text_buf = text.clone();
    }
    if c == 'x' {
        text.clear();
    }
}

fn choose(app: &mut App, row: usize) {
    let Modal::List { items, query, .. } = &app.modal else { return };
    if App::matches(items, query).get(row).is_none() {
        log!(App, "choose", error = "no item");
    }
    if let Some(i) = App::matches(items, query).get(row) {
        log!(App, "choose", name = items[*i].label);
        let p = items[*i].pick.clone();
        app.pick(p);
    }
}

pub fn paste(app: &mut App, s: &str) {
    log!(Key, "paste", count = s.chars().count());
    if matches!(app.modal, Modal::None) {
        // In some terminals, ctrl+v is taken for this and does not arrive as a key.
        if let Some(a) = lookup("ctrl+v", app.focus) {
            app.act(a);
        }
        return;
    }
    if let Modal::List { query, sel, .. } = &mut app.modal {
        query.extend(s.chars().filter(|c| !c.is_control()));
        *sel = 0;
        return;
    }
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

pub fn row_at(app: &App, y: u16) -> usize {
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

/// The movement closest to `d` by whole grid steps or to a grid line, for something at `at`.
fn near(d: i64, g: i64, at: i64) -> i64 {
    let (step, line) = (snap(d, g), snap(at + d, g) - at);
    if (d - step).abs() <= (d - line).abs() { step } else { line }
}

pub fn mouse(app: &mut App, m: MouseEvent) {
    let (x, y) = (m.column, m.row);
    app.hover = Some((x, y));
    let dragged = !matches!(app.drag, Drag::None);
    if dragged && matches!(m.kind, MouseEventKind::Down(_) | MouseEventKind::Moved) {
        // Another button was pressed, or the release was not reported.
        up(app);
    }
    let inside = |r: &Rect| x >= r.x && x < r.right() && y >= r.y && y < r.bottom();
    let hit = app.hits.iter().rev().find(|(r, _)| inside(r)).map(|h| h.1);
    match m.kind {
        MouseEventKind::Down(b) => {
            log!(Mouse, "down", hit = hit, button = b, x = x, y = y);
            if hit.is_none() {
                log!(Mouse, "ignore", x = x, y = y, error = "no target");
            }
            app.begin_drag();
            if let Some(h) = hit {
                down(app, h, b, x, y, m.modifiers);
                if !matches!(app.drag, Drag::None) {
                    log!(Mouse, "drag start", hit = h, x = x, y = y);
                }
            }
        }
        MouseEventKind::Drag(_) => {
            app.last_click = None;
            app.pull.0 = Some((x, y, m.modifiers));
            drag(app, x, y, m.modifiers)
        }
        MouseEventKind::Up(_) => {
            log!(Mouse, "up", hit = hit, x = x, y = y);
            if !matches!(app.drag, Drag::None) {
                log!(Mouse, "drag end", hit = hit, x = x, y = y);
            }
            up(app)
        }
        MouseEventKind::ScrollUp => scroll(app, hit, x, -1, m.modifiers),
        MouseEventKind::ScrollDown => scroll(app, hit, x, 1, m.modifiers),
        MouseEventKind::ScrollLeft => scroll(app, hit, x, -1, KeyModifiers::SHIFT),
        MouseEventKind::ScrollRight => scroll(app, hit, x, 1, KeyModifiers::SHIFT),
        _ => {}
    }
    // What is dragged stays at the pointer when the view is scrolled or zoomed.
    let wheel = matches!(m.kind, MouseEventKind::ScrollUp | MouseEventKind::ScrollDown | MouseEventKind::ScrollLeft | MouseEventKind::ScrollRight);
    if wheel && in_roll(&app.drag) && !matches!(app.drag, Drag::Pan { .. }) {
        drag(app, x, y, m.modifiers - KeyModifiers::CONTROL);
    }
}

fn down(app: &mut App, h: Hit, b: MouseButton, x: u16, y: u16, mods: KeyModifiers) {
    let left = b == MouseButton::Left;
    let double = left && app.double_click(x, y);
    if double {
        log!(Mouse, "double click", hit = h, x = x, y = y);
    }
    // A click in a pane also gives it the focus.
    let pane = match h {
        Hit::Pane(p) => Some(p),
        Hit::SongRuler | Hit::SongLane => Some(Pane::Song),
        Hit::RollRuler | Hit::RollKeys | Hit::RollGrid | Hit::RollVel => Some(Pane::Roll),
        Hit::Param(Ref::Patch(..) | Ref::Fx(..) | Ref::Midi(..), ..) | Hit::Pad(_) | Hit::Tab(_) | Hit::Source(_) | Hit::Zero(..) | Hit::Shape(_) | Hit::Meters | Hit::Graph(_) | Hit::Device(_) | Hit::Open(..) => Some(Pane::Sound),
        Hit::Act(Act::PrevPreset | Act::NextPreset | Act::Presets | Act::AddFx | Act::AddMidi | Act::KeyInput | Act::Menu) => Some(Pane::Sound),
        Hit::Cell(..) => Some(Pane::Route),
        Hit::Param(Ref::Send(..), ..) if app.lower == Pane::Route => Some(Pane::Route),
        Hit::Param(..) => Some(Pane::Mix),
        _ => None,
    };
    if let Some(p) = pane {
        app.act(Act::Goto(p));
    }
    match h {
        Hit::Act(a) => app.act(a),
        Hit::Item(i) => choose(app, i),
        Hit::Section(i) => app.modal = Modal::Help { sel: i, top: 0 },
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
        Hit::Open(c, k) => {
            app.select(c);
            let i = app.devices().iter().position(|d| *d == Device::Fx(c, k));
            app.open_device(i.unwrap_or(0));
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
        Hit::Strip(c) => {
            if let Some(row) = app.rows_of_matrix().iter().position(|r| *r == c).filter(|_| app.lower == Pane::Route) {
                app.point_at_cell(row, app.cell.1);
            }
            app.select(c);
            if !left {
                app.act(Act::Menu);
            } else if double {
                app.act(Act::Goto(Pane::Sound));
            }
        }
        Hit::Output(c) => {
            app.select(c);
            app.act(Act::Output);
        }
        Hit::Cell(row, col) => {
            app.point_at_cell(row, col);
            match app.cell_send() {
                _ if !left => app.clear_cell(),
                Some(r) => app.drag = Drag::Cell { send: (r, app.get(r)), at: (x, y), moved: double },
                None if !double => app.toggle_cell(),
                None => {}
            }
        }
        Hit::TrackMenu(i) => {
            app.select_track(i as i32);
            app.track_menu();
        }
        Hit::Mute(c) | Hit::Solo(c) => {
            // The selection stays as it is.
            let before = (app.track, app.place);
            match c {
                Chain::Track(t) => (app.track, app.place) = (t, Place::Track),
                Chain::Bus(b) => app.place = Place::Bus(b),
                Chain::Master => return,
            }
            app.act(if matches!(h, Hit::Mute(_)) { Act::Mute } else { Act::Solo });
            (app.track, app.place) = before;
        }
        Hit::Param(r, rect, vertical) => {
            app.point_at(r);
            if app.link_here().is_some() && (double || !left) {
                return app.link_menu();
            }
            if double || !left {
                let d = app.def(r).def;
                app.set(r, d);
                return;
            }
            app.drag = Drag::Param { r, from: app.def(r).norm(app.get(r)), at: (x, y), rect, vertical };
            if app.def(r).stepped() && !long(app, r, rect) && x >= rect.x && x < rect.right() {
                drag(app, x, y, mods);
            }
        }
        Hit::Tab(i) => app.open_tab(i),
        Hit::Source(source) if left => app.drag = Drag::Source { source, moved: false },
        Hit::Source(i) => {
            app.open_source(i);
            app.act(Act::SendTo);
        }
        Hit::Zero(amount, place) => {
            app.param = amount;
            match place {
                _ if !left => app.link_menu(),
                Some(z) => app.set_zero(z),
                None => app.act(Act::Zero),
            }
        }
        Hit::Shape(a) => shape_down(app, a, x, y, left),
        Hit::Pad(p) => {
            app.roll.pitch = p;
            if left {
                app.strike(p, 110);
            } else {
                app.act(Act::PadSound);
            }
        }
        Hit::Meters => app.live.reset(),
        Hit::Graph(area) => {
            let far = |h: &&HandleAt| (h.at.0 as i32 - x as i32).pow(2) + (h.at.1 as i32 - y as i32).pow(2) * 4;
            if !app.handles.iter().any(|h| h.area == area) {
                log!(Mouse, "ignore", hit = Hit::Graph(area), error = "no handle");
            }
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
            app.strike(p, 100);
            app.drag = Drag::Keys(p);
        }
        Hit::RollGrid => roll::down(app, b, x, y, mods, double),
        Hit::RollVel => roll::vel_down(app, x, y, mods),
        Hit::Pane(_) | Hit::Block => {
            log!(Mouse, "ignore", hit = h, error = "no action");
        }
    }
}

fn file_down(app: &mut App, h: Hit, double: bool) {
    log!(File, "browse", hit = h, double = double);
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
        _ => {
            log!(Mouse, "ignore", hit = h, error = "no action");
        }
    }
    app.browsed(out);
}

fn song_down(app: &mut App, b: MouseButton, x: u16, y: u16, double: bool) {
    let i = track_at(app, y);
    if i >= app.song.tracks.len() {
        log!(Mouse, "ignore", track = i, error = "no track");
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

/// Whether notes are edited or selected by the drag.
fn in_roll(d: &Drag) -> bool {
    matches!(
        d,
        Drag::Notes { .. } | Drag::Size { .. } | Drag::Vel { .. } | Drag::Marquee { .. } | Drag::Erase { .. } | Drag::Paint { .. } | Drag::Pan { .. }
    )
}

fn drag(app: &mut App, x: u16, y: u16, mods: KeyModifiers) {
    if in_roll(&app.drag) {
        return roll::drag(app, x, y, mods);
    }
    let mut d = std::mem::replace(&mut app.drag, Drag::None);
    let bar = app.song.bar();
    match &mut d {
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
            } else if def.stepped() && !long(app, *r, *rect) {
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
        Drag::Source { source, moved } => {
            let hit = app.hits.iter().rev().find(|(r, _)| r.contains((x, y).into())).map(|h| h.1);
            *moved |= hit != Some(Hit::Source(*source));
            // Another page is opened when the pointer is on its tab.
            if let (Some(Hit::Tab(i)), Some((_, now))) = (hit, app.tabs())
                && i != now
            {
                app.open_tab(i);
            }
        }
        Drag::Point { i, area } => {
            if let Some(mut p) = app.points() {
                let (px, py) = shape::place(*area, x, y);
                p.p[*i][1] = py;
                p.shift(*i, on_grid(app, px, mods));
                app.set_points(p, "drag");
            }
        }
        Drag::Bend { i, from, y: start } => {
            if let Some(mut p) = app.points() {
                // The middle of the part is always moved in the direction of the pointer.
                let up = if p.p[*i + 1][1] >= p.p[*i][1] { 1.0 } else { -1.0 };
                p.p[*i][2] = (*from + (*start as f32 - y as f32) * 0.08 * up).clamp(-1.0, 1.0);
                app.set_points(p, "drag");
            }
        }
        Drag::Steps { last, area, moved } => {
            if *moved || (x, y) != *last {
                steps(app, *area, *last, (x, y), !*moved);
                (*last, *moved) = ((x, y), true);
            }
        }
        Drag::Cell { send: (r, from), at, moved } => {
            *moved |= (x, y) != *at;
            if *moved {
                let fine = if mods.contains(KeyModifiers::CONTROL) { 0.2 } else { 1.0 };
                let d = (at.1 as f32 - y as f32) * 0.05 + (x as f32 - at.0 as f32) * 0.02;
                app.set(*r, *from + d * fine);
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
        Drag::Clip { track, idx, grab, orig, moved } => {
            let to = track_at(app, y).min(app.song.tracks.len() - 1);
            let c = orig[*track][*idx].clone();
            let fine = if mods.contains(KeyModifiers::CONTROL) { PPQ } else { bar };
            let start = snap(app.view.tick(x) - *grab, fine).max(0);
            if *moved || start != c.start || to != *track {
                app.mark_drag();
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
            app.mark_drag();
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
                app.mark_drag();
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
                app.strike(p, 100);
            }
        }
        _ => {}
    }
    app.drag = d;
}

/// Whether a parameter has more choices than there are cells on its rail. It is then changed relative to the
/// press, and a click opens a list.
fn long(app: &App, r: Ref, rail: Rect) -> bool {
    let d = app.def(r);
    matches!(d.curve, crate::params::Curve::Choice(items) if items.len() > rail.width as usize)
}

/// The place on the grid of the drawn curve that is closest to `x`. With alt or ctrl, it is not changed.
fn on_grid(app: &App, x: f32, mods: KeyModifiers) -> f32 {
    let grid = app.shape_grid();
    if mods.intersects(KeyModifiers::ALT | KeyModifiers::CONTROL) { x } else { (x * grid).round() / grid }
}

/// A press in the editor of a drawn curve.
fn shape_down(app: &mut App, area: Rect, x: u16, y: u16, left: bool) {
    let Some(mut p) = app.points() else { return };
    let near = |c: (u16, u16)| c.0.abs_diff(x) <= 1 && c.1 == y;
    let far = |c: (u16, u16)| c.0.abs_diff(x);
    let at = |i: &usize| shape::cell(area, p.p[*i][0], p.p[*i][1]);
    let point = (0..p.n).filter(|i| near(at(i))).min_by_key(|i| far(at(i)));
    if let Some(i) = point {
        app.point = Some(i);
        if left {
            app.drag = Drag::Point { i, area };
        } else {
            p.remove(i);
            app.point = Some(i.saturating_sub(1));
            app.set_points(p, "");
        }
        return;
    }
    if !left {
        app.drag = Drag::Steps { last: (x, y), area, moved: false };
        return;
    }
    let bend = shape::bends(&p).find(|(_, bx, by)| near(shape::cell(area, *bx, *by))).map(|b| b.0);
    if let Some(i) = bend {
        app.point = Some(i);
        app.drag = Drag::Bend { i, from: p.p[i][2], y };
        return;
    }
    let (px, py) = shape::place(area, x, y);
    match p.split(px) {
        Some(i) => {
            p.p[i][1] = py;
            app.point = Some(i);
            app.set_points(p, "drag");
            app.drag = Drag::Point { i, area };
        }
        None => app.warn(format!("{} points at most", crate::modulation::POINTS)),
    }
}

/// Draws level steps, one for each column of the grid between two cells.
fn steps(app: &mut App, area: Rect, from: (u16, u16), to: (u16, u16), first: bool) {
    let Some(mut p) = app.points() else { return };
    let grid = app.shape_grid();
    let column = |x: u16| (shape::place(area, x, 0).0 * grid).min(grid - 1.0).floor() as i32;
    let y = shape::place(area, 0, to.1).1;
    let (a, b) = (column(from.0), column(to.0));
    let mut fits = true;
    for k in a.min(b)..=a.max(b) {
        // The column of the last cell was already drawn at the height of that cell.
        if k != a || a == b || first {
            fits &= p.level(k as f32 / grid, (k + 1) as f32 / grid, y);
        }
    }
    app.set_points(p, "drag");
    if !fits {
        app.warn(format!("{} points at most", crate::modulation::POINTS));
    }
}

fn up(app: &mut App) {
    log_drag(app);
    match std::mem::replace(&mut app.drag, Drag::None) {
        d if in_roll(&d) => roll::up(app, d),
        // The result of an edit is heard at once, unless the song is playing.
        Drag::Handle { .. } | Drag::Param { r: Ref::Patch(..), .. } if app.drums() && !app.playing() => {
            app.audition();
        }
        Drag::Param { r, from, rect, vertical: false, .. } if long(app, r, rect) && app.def(r).norm(app.get(r)) == from => {
            app.choices(r);
        }
        Drag::Source { source, moved: false } => app.open_source(source),
        Drag::Source { source, .. } => {
            let at = app.hover.unwrap_or_default();
            let hit = app.hits.iter().rev().find(|(r, _)| r.contains(at.into())).map(|h| h.1);
            if let Some(Hit::Param(Ref::Patch(_, i), ..)) = hit {
                app.connect(source, i);
            }
        }
        Drag::Steps { moved: false, .. } => app.shapes_menu(),
        Drag::Cell { moved: false, .. } => app.toggle_cell(),
        Drag::LoopRange { from, moved: false } => {
            let bar = app.song.bar();
            app.seek(from / bar * bar);
        }
        _ => {}
    }
}

/// Writes the result of a drag to the log.
fn log_drag(app: &App) {
    match &app.drag {
        Drag::Param { r, .. } => log!(Song, "set", name = app.def(*r).name, to = app.get(*r)),
        Drag::Notes { moved: true, .. } => {
            log!(Song, "move notes", count = app.clip().map_or(0, |c| c.notes.iter().filter(|n| n.sel).count()));
        }
        Drag::LoopRange { moved: true, .. } => {
            log!(Play, "loop", on = app.song.loop_on, from = app.song.loop_start, to = app.song.loop_end);
        }
        _ => {}
    }
}

fn scroll(app: &mut App, hit: Option<Hit>, x: u16, dir: i32, mods: KeyModifiers) {
    log!(Mouse, "wheel", hit = hit, dir = dir, mods = mods);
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
    if let Modal::Help { sel, top } = &mut app.modal {
        if matches!(hit, Some(Hit::Section(_))) {
            let last = overlay::key_sections().len() as i32 - 1;
            (*sel, *top) = ((*sel as i32 + dir).clamp(0, last) as usize, 0);
        } else {
            *top = (*top as i32 + dir).max(0) as usize;
        }
        return;
    }
    match hit {
        Some(Hit::Act(Act::Tempo)) => {
            let v = app.song.bpm - dir as f32;
            app.set_tempo(v);
        }
        Some(Hit::Cell(row, col)) => {
            app.act(Act::Goto(Pane::Route));
            app.point_at_cell(row, col);
            if let Some(r) = app.cell_send() {
                app.set(r, app.def(r).nudge(app.get(r), -dir as f32 * if ctrl { 1.0 } else { 3.0 }, 100.0));
            }
        }
        Some(Hit::Param(r, ..)) => {
            app.point_at(r);
            let v = app.def(r).nudge(app.get(r), -dir as f32 * if ctrl { 1.0 } else { 3.0 }, 100.0);
            app.set(r, v);
        }
        Some(Hit::RollGrid | Hit::RollKeys | Hit::RollVel | Hit::RollRuler) => {
            if ctrl {
                let v = &mut app.roll.view;
                v.zoom(v.tick(x.max(v.area.x)), -dir);
            } else if side || hit == Some(Hit::RollRuler) {
                let v = &mut app.roll.view;
                v.at = (v.at + dir as i64 * 6 * v.tpc).max(0);
            } else {
                app.roll.top = (app.roll.top as i32 + dir * 2).clamp(0, roll::max_top(app)) as usize;
            }
        }
        Some(Hit::SongLane | Hit::SongRuler) => {
            if ctrl {
                let v = &mut app.view;
                v.zoom(v.tick(x.max(v.area.x)), -dir);
            } else {
                let v = &mut app.view;
                v.at = (v.at + dir as i64 * 6 * v.tpc).max(0);
            }
        }
        Some(Hit::Header(_)) => app.select_track(app.track as i32 + dir),
        _ => {
            log!(Mouse, "ignore", hit = hit, error = "no action");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Cell, Col};
    use crate::midi::{MidiKind, MidiSlot};
    use crate::music::{Clip, Note, Song};
    use crate::synth::Kind;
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
    fn ctrl(a: &mut App, c: char) {
        send(a, KeyCode::Char(c), KeyModifiers::CONTROL, KeyEventKind::Press);
    }
    /// A press at the first cell, a movement over the others and a release.
    fn pull(a: &mut App, b: MouseButton, modifiers: KeyModifiers, cells: &[(u16, u16)]) {
        let mut go = |kind, c: (u16, u16)| {
            mouse(a, MouseEvent { kind, column: c.0, row: c.1, modifiers });
            draw(a, 140, 44);
        };
        go(Down(b), cells[0]);
        cells[1..].iter().for_each(|c| go(Drag(b), *c));
        go(Up(b), cells[cells.len() - 1]);
        a.last_click = None;
    }
    fn double(a: &mut App, x: u16, y: u16) {
        for kind in [Down(L), Up(L), Down(L), Up(L)] {
            at(a, kind, x, y);
        }
    }
    /// A roll with an empty clip, the width of a sixteenth, and a cell on the third beat.
    fn roll() -> (App, u16, u16, u16) {
        let mut a = app(Song::starter());
        a.track = 2;
        press(&mut a, "2");
        code(&mut a, KeyCode::Enter);
        code(&mut a, KeyCode::Enter);
        a.roll.view.tpc = 30;
        let g = draw_area(&mut a);
        (a, 4, g.x + 32, g.y + 5)
    }
    fn draw_area(a: &mut App) -> Rect {
        draw(a, 140, 44);
        a.roll.view.area
    }
    const NONE: KeyModifiers = KeyModifiers::NONE;
    const CTRL: KeyModifiers = KeyModifiers::CONTROL;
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
        ctrl(&mut a, 'c');
        a.roll.at = 960;
        ctrl(&mut a, 'v');
        assert_eq!(notes(&a).iter().map(|n| n.start).collect::<Vec<_>>(), [0, 480, 960]);
    }

    #[test]
    fn mouse_adds_moves_resizes_and_erases() {
        let (mut a, c, x, y) = roll();
        // A single click only moves the cursor.
        pull(&mut a, L, NONE, &[(x, y)]);
        assert!(notes(&a).is_empty());
        assert_eq!(a.roll.at, 960);
        double(&mut a, x, y);
        let n = notes(&a);
        assert_eq!((n.len(), n[0].start, n[0].len), (1, 960, 120));
        let p = n[0].pitch;
        pull(&mut a, L, NONE, &[(x + 1, y), (x + 1 + c, y + 1), (x + 1 + c * 2, y + 3)]);
        assert_eq!((notes(&a)[0].start, notes(&a)[0].pitch), (1200, p - 3));
        // The end and the start are dragged.
        let (s, e) = (x + c * 2, x + c * 3 - 1);
        pull(&mut a, L, NONE, &[(e, y + 3), (e + c * 2, y + 3)]);
        assert_eq!((notes(&a)[0].start, notes(&a)[0].len), (1200, 360));
        pull(&mut a, L, NONE, &[(s, y + 3), (s - c, y + 3)]);
        assert_eq!((notes(&a)[0].start, notes(&a)[0].len), (1080, 480));
        // Each drag is one undo step.
        press(&mut a, "u");
        assert_eq!((notes(&a)[0].start, notes(&a)[0].len), (1200, 360));
        press(&mut a, "uu");
        assert_eq!((notes(&a)[0].start, notes(&a)[0].len), (960, 120));
        double(&mut a, x + 1, y);
        assert!(notes(&a).is_empty());
        press(&mut a, "u");
        assert_eq!(notes(&a).len(), 1);
        pull(&mut a, MouseButton::Right, NONE, &[(x + 12, y), (x - 6, y)]);
        assert!(notes(&a).is_empty());
    }

    #[test]
    fn a_new_note_is_sized_by_the_same_drag() {
        let (mut a, c, x, y) = roll();
        at(&mut a, Down(L), x, y);
        at(&mut a, Up(L), x, y);
        pull_on(&mut a, x, y, x + c * 3, y);
        assert_eq!(notes(&a).iter().map(|n| (n.start, n.len)).collect::<Vec<_>>(), [(960, 480)]);
        press(&mut a, "u");
        assert!(notes(&a).is_empty());
    }
    fn pull_on(a: &mut App, x: u16, y: u16, to: u16, ty: u16) {
        at(a, Down(L), x, y);
        at(a, Drag(L), to, ty);
        at(a, Up(L), to, ty);
    }

    #[test]
    fn notes_are_selected_moved_and_copied_together() {
        let (mut a, c, x, y) = roll();
        for i in 0..3 {
            double(&mut a, x + i * c * 2, y + i);
        }
        let before = notes(&a);
        // A rectangle that is drawn from an empty cell.
        pull(&mut a, L, NONE, &[(x - 2, y - 1), (x + c * 3, y + 1)]);
        assert_eq!(notes(&a).iter().filter(|n| n.sel).count(), 2);
        // A click with ctrl adds a note and removes it again.
        let third = (x + c * 4 + 1, y + 2);
        pull(&mut a, L, CTRL, &[third]);
        assert_eq!(notes(&a).iter().filter(|n| n.sel).count(), 3);
        // At the end of the clip, the group stops with its rhythm and pitches unchanged.
        pull(&mut a, L, NONE, &[third, (x + 80, y + 2)]);
        let far = notes(&a);
        assert_eq!(far[2].end(), 1920);
        for (n, o) in far.iter().zip(&before) {
            assert_eq!((n.start - far[0].start, n.len, n.pitch), (o.start - before[0].start, o.len, o.pitch));
        }
        press(&mut a, "u");
        pull(&mut a, L, CTRL, &[third]);
        assert_eq!(notes(&a).iter().filter(|n| n.sel).count(), 2);
        // A drag with ctrl leaves the originals.
        pull(&mut a, L, CTRL, &[(x + 1, y), (x + 1, y + 6)]);
        assert_eq!(notes(&a).len(), 5);
        assert_eq!(notes(&a).iter().filter(|n| n.sel && n.pitch < before[2].pitch).count(), 2);
        // Copy and paste of the selection.
        ctrl(&mut a, 'c');
        a.roll.at = 0;
        ctrl(&mut a, 'v');
        assert_eq!(notes(&a).len(), 7);
        ctrl(&mut a, 'x');
        assert_eq!(notes(&a).len(), 5);
        // A click on an empty cell ends the selection.
        pull(&mut a, L, NONE, &[(x + 40, y + 9)]);
        assert!(notes(&a).iter().all(|n| !n.sel));
    }

    #[test]
    fn the_grid_can_be_left_with_alt_and_is_found_again() {
        let (mut a, c, x, y) = roll();
        double(&mut a, x, y);
        pull(&mut a, L, KeyModifiers::ALT, &[(x + 1, y), (x + 2, y)]);
        assert_eq!(notes(&a)[0].start, 990);
        // The next grid line is closer than a whole step.
        pull(&mut a, L, NONE, &[(x + 2, y), (x + 2 + c - 1, y)]);
        assert_eq!(notes(&a)[0].start, 1080);
    }

    #[test]
    fn a_dropped_note_replaces_those_that_it_covers() {
        let (mut a, c, x, y) = roll();
        double(&mut a, x, y);
        double(&mut a, x + c * 2, y);
        // Lengthened over the start of the second note, and shortened again before the release.
        pull(&mut a, L, NONE, &[(x + 3, y), (x + 3 + c * 3, y), (x + 3 + c, y)]);
        assert_eq!(notes(&a).iter().map(|n| (n.start, n.len)).collect::<Vec<_>>(), [(960, 240), (1200, 120)]);
        pull(&mut a, L, NONE, &[(x + 7, y), (x + 7 + c * 2, y)]);
        assert_eq!(notes(&a).iter().map(|n| (n.start, n.len)).collect::<Vec<_>>(), [(960, 480)]);
    }

    #[test]
    fn a_drag_is_reverted_with_esc_and_a_lost_release_ends_it() {
        let (mut a, _, x, y) = roll();
        double(&mut a, x, y);
        let before = notes(&a)[0].clone();
        at(&mut a, Down(L), x + 1, y);
        at(&mut a, Drag(L), x + 9, y + 2);
        assert_ne!(notes(&a)[0].start, before.start);
        code(&mut a, KeyCode::Esc);
        assert_eq!((notes(&a)[0].start, notes(&a)[0].pitch), (before.start, before.pitch));
        at(&mut a, Drag(L), x + 20, y + 2);
        assert_eq!(notes(&a)[0].start, before.start);
        at(&mut a, Down(L), x + 1, y);
        at(&mut a, Moved, x + 9, y + 2);
        assert!(matches!(a.drag, crate::app::Drag::None));
    }

    #[test]
    fn drums_are_drawn_along_a_row() {
        let mut a = app(Song::starter());
        a.track = 0;
        assert!(a.drums());
        press(&mut a, "2aaB");
        a.roll.view.tpc = 30;
        let g = draw_area(&mut a);
        // The cells between the reports of the pointer are filled as well.
        pull(&mut a, L, NONE, &[(g.x, g.y + 1), (g.x + 28, g.y + 1)]);
        assert_eq!(notes(&a).iter().map(|n| n.start).collect::<Vec<_>>(), (0..8).map(|i| i * 120).collect::<Vec<_>>());
        pull(&mut a, L, NONE, &[(g.x + 1, g.y + 1), (g.x + 14, g.y + 1)]);
        assert_eq!(notes(&a).len(), 4);
        press(&mut a, "u");
        assert_eq!(notes(&a).len(), 8);
    }

    #[test]
    fn velocities_of_a_selection_are_moved_together() {
        let (mut a, c, x, y) = roll();
        double(&mut a, x, y);
        double(&mut a, x + c * 2, y);
        let i = a.clip_idx().unwrap();
        a.song.tracks[2].clips[i].notes[1].vel = 60;
        ctrl(&mut a, 'a');
        let lane = a.hits.iter().find(|h| h.1 == Hit::RollVel).unwrap().0;
        // The bar is also found from the cell next to it, and ctrl gives fine steps.
        pull(&mut a, L, CTRL, &[(x + 1, lane.y + 1), (x + 1, lane.y + 3)]);
        assert_eq!(notes(&a).iter().map(|n| n.vel).collect::<Vec<_>>(), [96, 56]);
        a.clear_sel();
        pull(&mut a, L, NONE, &[(x, lane.y)]);
        assert_eq!(notes(&a).iter().map(|n| n.vel).collect::<Vec<_>>(), [127, 56]);
    }

    #[test]
    fn the_view_is_moved_and_zoomed_at_the_pointer() {
        let (mut a, _, x, y) = roll();
        let (v, top) = (a.roll.view, a.roll.top);
        pull(&mut a, MouseButton::Middle, NONE, &[(x, y), (x - 8, y - 3)]);
        assert_eq!((a.roll.view.at, a.roll.top), (v.at + 240, top + 3));
        let t = a.roll.view.tick(x);
        mouse(&mut a, MouseEvent { kind: ScrollUp, column: x, row: y, modifiers: CTRL });
        assert!(a.roll.view.tpc < 30);
        assert!((a.roll.view.tick(x) - t).abs() <= 30);
    }

    #[test]
    fn copy_and_paste_are_ctrl_c_and_v_everywhere() {
        let mut s = Song::starter();
        s.tracks[0].clips = vec![Clip::new(0, 1920)];
        let mut a = app(s);
        press(&mut a, "1");
        ctrl(&mut a, 'c');
        a.cur = 3840;
        ctrl(&mut a, 'v');
        // Some terminals send this in place of the key.
        a.cur = 7680;
        paste(&mut a, "text");
        assert_eq!(a.song.tracks[0].clips.iter().map(|c| c.start).collect::<Vec<_>>(), [0, 3840, 7680]);
        assert!(!a.quit);
        a.act(Act::Rename);
        press(&mut a, "abc");
        ctrl(&mut a, 'c');
        ctrl(&mut a, 'v');
        assert!(matches!(&a.modal, Modal::Text { text, .. } if text == "abcabc"));
        code(&mut a, KeyCode::Esc);
        ctrl(&mut a, 'q');
        assert!(a.quit || !matches!(a.modal, Modal::None));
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
    fn notes_can_be_played_during_playback() {
        use MouseEventKind::{Down, Up};
        // The song is empty, so that only the played note is heard.
        let start = |track: usize, keys: &str| {
            let mut a = app(Song::starter());
            a.song.tracks.iter_mut().for_each(|t| t.clips.clear());
            a.track = track;
            press(&mut a, keys);
            a.play_from(0, false);
            std::thread::sleep(std::time::Duration::from_millis(150));
            assert!(a.playing() && loud(&a) < 1e-4, "{} {}", a.playing(), loud(&a));
            a
        };
        fn loud(a: &App) -> f32 {
            a.audio.link.shared.scope(2048).iter().fold(0.0, |m, x| m.max(x.abs()))
        }
        let heard = |a: &App, what: &str| {
            std::thread::sleep(std::time::Duration::from_millis(80));
            assert!(a.playing() && loud(a) > 0.001, "{what}: {}", loud(a));
        };
        let mut a = start(1, "2k");
        press(&mut a, "a");
        heard(&a, "computer keyboard");
        for (track, keys, pads) in [(1, "2", false), (0, "3", true)] {
            let mut a = start(track, keys);
            let hit = if pads { a.hits.iter().find(|h| matches!(h.1, Hit::Pad(38))) } else { a.hits.iter().find(|h| h.1 == Hit::RollKeys) };
            let r = hit.unwrap().0;
            at(&mut a, Down(L), r.x + 1, r.y);
            heard(&a, if pads { "pad" } else { "piano key" });
            at(&mut a, Up(L), r.x + 1, r.y);
        }
    }

    #[test]
    fn keyboard_notes_last_until_the_release() {
        let mut a = app(Song::starter());
        a.releases = false;
        a.track = 1;
        press(&mut a, "k");
        // The key that enters the mode is still held, and is not a note.
        send(&mut a, KeyCode::Char('k'), KeyModifiers::NONE, KeyEventKind::Repeat);
        assert!(a.held.is_empty() && !a.releases);
        send(&mut a, KeyCode::Char('k'), KeyModifiers::NONE, KeyEventKind::Release);
        press(&mut a, "ad");
        std::thread::sleep(std::time::Duration::from_millis(300));
        a.tick();
        assert_eq!(a.held.len(), 2);
        send(&mut a, KeyCode::Char('a'), KeyModifiers::NONE, KeyEventKind::Release);
        assert_eq!(a.held.iter().map(|h| h.key).collect::<String>(), "d");
    }

    #[test]
    fn keyboard_notes_end_without_releases() {
        let mut a = app(Song::starter());
        a.releases = false;
        a.track = 1;
        press(&mut a, "k");
        // A release of another key says nothing about letters.
        send(&mut a, KeyCode::Tab, KeyModifiers::NONE, KeyEventKind::Release);
        press(&mut a, "a");
        std::thread::sleep(std::time::Duration::from_millis(600));
        a.tick();
        assert_eq!(a.held.len(), 1, "ended before the first repeat");
        press(&mut a, "a");
        std::thread::sleep(std::time::Duration::from_millis(200));
        a.tick();
        assert!(a.held.is_empty());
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
        press(&mut a, "3-band eq");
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
    fn signals_are_routed_in_the_matrix() {
        let mut a = app(crate::demo::demo());
        press(&mut a, "5N");
        draw(&mut a, 140, 44);
        assert_eq!(a.here(), Chain::Bus(2));
        let bus = a.song.buses[2].id;
        let tracks = a.song.tracks.len();
        let cell = |a: &App, r: usize, c: usize| spot(a, |h| *h == Hit::Cell(r, c));
        let click = |a: &mut App, r: usize, c: usize, b: MouseButton| {
            let at_ = cell(a, r, c);
            a.last_click = None;
            at(a, Down(b), at_.x + 1, at_.y);
            at(a, Up(b), at_.x + 1, at_.y);
        };
        // A click makes the bus the output of a track, and a second one ends it.
        click(&mut a, 0, 3, L);
        click(&mut a, 1, 3, L);
        assert_eq!((a.song.tracks[0].route.out, a.song.tracks[1].route.out), (Some(bus), Some(bus)));
        assert_eq!((a.track, a.on_track()), (1, true));
        click(&mut a, 1, 3, L);
        assert_eq!(a.song.tracks[1].route.out, None);
        // Dragging sets a send, in one undo step, and a right click removes it.
        let c = cell(&a, 2, 3);
        let steps = a.undo.len();
        at(&mut a, Down(L), c.x + 1, c.y);
        for i in 1..=6 {
            at(&mut a, Drag(L), c.x + 1, c.y - i);
        }
        at(&mut a, Up(L), c.x + 1, c.y - 6);
        assert!((a.song.tracks[2].route.level(bus) - 0.3).abs() < 0.01 && a.song.tracks[2].route.out.is_none());
        assert_eq!(a.undo.len(), steps + 1);
        click(&mut a, 2, 3, MouseButton::Right);
        assert_eq!(a.song.tracks[2].route.level(bus), 0.0);
        // A loop is refused: the delay is already sent to the reverb.
        click(&mut a, tracks + 1, 1, L);
        assert_eq!(a.song.buses[1].route.out, None);
        assert!(a.toast.is_some());
        // With keys: a send, the output, and a disconnection.
        a.point_at_cell(3, 3);
        press(&mut a, "+=");
        assert!((a.song.tracks[3].route.level(bus) - 0.11).abs() < 0.005);
        code(&mut a, KeyCode::Enter);
        assert_eq!((a.song.tracks[3].route.out, a.song.tracks[3].route.level(bus)), (Some(bus), 0.0));
        code(&mut a, KeyCode::Backspace);
        assert_eq!(a.song.tracks[3].route.out, None);
        // Commands for tracks are applied to the bus of the row. Its tracks go on to the master.
        a.point_at_cell(tracks + 2, 0);
        press(&mut a, "m");
        assert!(a.song.buses[2].mute && !a.song.tracks[a.track].mute);
        press(&mut a, "X");
        assert_eq!((a.song.buses.len(), a.song.tracks[0].route.out), (2, None));
        ctrl(&mut a, 'z');
        assert_eq!(a.song.tracks[0].route.out, Some(bus));
    }

    #[test]
    fn sidechains_are_made_in_the_sound_pane() {
        let mut a = app(crate::demo::demo());
        a.select_track(1);
        press(&mut a, "3a");
        press(&mut a, "stereo comp");
        code(&mut a, KeyCode::Enter);
        draw(&mut a, 140, 44);
        let r = spot(&a, |h| *h == Hit::Act(Act::KeyInput));
        at(&mut a, Down(L), r.x + 1, r.y);
        at(&mut a, Up(L), r.x + 1, r.y);
        press(&mut a, "drums");
        code(&mut a, KeyCode::Enter);
        let (drums, bass) = (a.song.tracks[0].id, a.song.tracks[1].id);
        assert_eq!(a.song.tracks[1].fx[0].keys, [drums]);
        // The drums cannot be controlled by the bass now, which is shown in the matrix.
        press(&mut a, "5");
        let cols = a.cols_of_matrix();
        let col = cols.iter().position(|c| *c == Col::Key(Chain::Track(1), 0)).unwrap();
        assert_eq!(a.cell_at(Chain::Track(0), cols[col]), Cell::Key);
        assert_eq!(a.cell_at(Chain::Track(1), cols[col]), Cell::Blocked);
        a.point_at_cell(2, col);
        code(&mut a, KeyCode::Enter);
        let pad = a.song.tracks[2].id;
        assert_eq!(a.song.tracks[1].fx[0].keys, [drums, pad]);
        // A source that is connected is disconnected in the list.
        a.select_track(1);
        press(&mut a, "3");
        a.open_device(1);
        press(&mut a, "cdrums");
        code(&mut a, KeyCode::Enter);
        assert_eq!(a.song.tracks[1].fx[0].keys, [pad]);
        // The output is chosen at the end of the chain. A new bus can be made there.
        a.select_track(1);
        press(&mut a, "3");
        draw(&mut a, 140, 44);
        let r = spot(&a, |h| *h == Hit::Output(Chain::Track(1)));
        at(&mut a, Down(L), r.x + 1, r.y);
        at(&mut a, Up(L), r.x + 1, r.y);
        press(&mut a, "new bus");
        code(&mut a, KeyCode::Enter);
        assert_eq!(a.output_name(Chain::Track(1)), "Bus 1");
        // The key is removed together with its source.
        a.select_track(2);
        press(&mut a, "X");
        assert_eq!((a.song.tracks[1].id, a.song.tracks[1].fx[0].keys.len()), (bass, 0));
    }

    #[test]
    fn buses_are_strips_of_the_mixer() {
        let mut a = app(crate::demo::demo());
        press(&mut a, "4");
        draw(&mut a, 180, 44);
        let r = spot(&a, |h| *h == Hit::Mute(Chain::Bus(1)));
        at(&mut a, Down(L), r.x, r.y);
        assert!(a.song.buses[1].mute && a.on_track());
        let r = spot(&a, |h| *h == Hit::Strip(Chain::Bus(1)));
        at(&mut a, Down(L), r.x + 1, r.y);
        assert_eq!(a.here(), Chain::Bus(1));
        code(&mut a, KeyCode::Left);
        code(&mut a, KeyCode::Left);
        assert_eq!(a.here(), Chain::Track(a.song.tracks.len() - 1));
        // The sends are below the other parameters.
        let r = spot(&a, |h| matches!(h, Hit::Param(Ref::Send(Chain::Track(0), 1), ..)));
        at(&mut a, Down(L), r.x + 2, r.y);
        at(&mut a, Drag(L), r.x + 4, r.y);
        at(&mut a, Up(L), r.x + 4, r.y);
        let reverb = a.song.buses[1].id;
        assert!(a.song.tracks[0].route.level(reverb) > 0.4);
        // A preset on a bus for sends has no dry part.
        a.act(Act::Goto(Pane::Sound));
        a.select(Chain::Bus(1));
        press(&mut a, "]");
        let s = &a.song.buses[1].fx[0];
        assert_eq!(s.values[s.kind.info().params.iter().position(|d| d.name == "Mix").unwrap()], 1.0);
    }

    #[test]
    fn the_key_overview_has_sections() {
        let mut a = app(Song::starter());
        let all = overlay::key_sections();
        let names: std::collections::HashSet<_> = all.iter().map(|s| s.0).collect();
        assert!(names.len() == all.len() && all.iter().all(|s| !s.1.is_empty()));
        let state = |a: &App| match a.modal {
            Modal::Help { sel, top } => (overlay::key_sections()[sel].0, top),
            _ => ("", 0),
        };
        a.act(Act::Goto(Pane::Roll));
        press(&mut a, "?");
        assert_eq!(state(&a), ("Piano roll", 0));
        code(&mut a, KeyCode::Down);
        assert_eq!(state(&a), ("Sound", 0));
        code(&mut a, KeyCode::Up);
        // The last lines are reached, and not more than that.
        (0..9).for_each(|_| code(&mut a, KeyCode::PageDown));
        let (_, top) = state(&a);
        assert_eq!(top, all.iter().find(|s| s.0 == "Piano roll").unwrap().1.len() - 39);
        let r = spot(&a, |h| *h == Hit::Section(0));
        at(&mut a, MouseEventKind::Down(MouseButton::Left), r.x, r.y);
        at(&mut a, MouseEventKind::Up(MouseButton::Left), r.x, r.y);
        assert_eq!(state(&a), (all[0].0, 0));
        at(&mut a, MouseEventKind::ScrollDown, r.x, r.y);
        assert_eq!(state(&a), (all[1].0, 0));
        // Every section can be selected in the smallest window.
        for _ in 0..all.len() {
            draw(&mut a, 40, 12);
            let Modal::Help { sel, .. } = a.modal else { panic!() };
            spot(&a, |h| *h == Hit::Section(sel));
            code(&mut a, KeyCode::Down);
        }
        code(&mut a, KeyCode::Esc);
        assert!(matches!(a.modal, Modal::None));
    }

    #[test]
    fn the_sea_goat_is_drawn_over_the_song_only() {
        let mut a = app(crate::demo::demo());
        let before = draw(&mut a, 140, 44);
        let hits = a.hits.len();
        send(&mut a, KeyCode::Char('g'), KeyModifiers::CONTROL, KeyEventKind::Press);
        let after = draw(&mut a, 140, 44);
        let lanes = a.view.area;
        let changed: Vec<_> = lanes.positions().filter(|p| before[*p] != after[*p]).collect();
        assert!(changed.len() > 50 && changed.iter().all(|p| p.x >= lanes.right() - 26));
        assert_eq!(before.diff(&after).len(), changed.len());
        // The clips behind can still be clicked.
        assert_eq!(a.hits.len(), hits);
        send(&mut a, KeyCode::Char('g'), KeyModifiers::CONTROL, KeyEventKind::Press);
        assert!(draw(&mut a, 140, 44) == before);
    }

    #[test]
    fn key_and_scale_are_chosen_from_the_header() {
        let mut a = app(Song::starter());
        let (root, scale) = (a.song.root, a.song.scale);
        for act in [Act::Root, Act::Scale] {
            let r = spot(&a, |h| *h == Hit::Act(act));
            at(&mut a, MouseEventKind::Down(MouseButton::Left), r.x, r.y);
            at(&mut a, MouseEventKind::Up(MouseButton::Left), r.x, r.y);
            code(&mut a, KeyCode::Down);
            code(&mut a, KeyCode::Enter);
            assert!(a.song.root != root && (a.song.scale != scale) == (act == Act::Scale));
        }
    }

    #[test]
    fn midi_effects_are_edited_and_realized() {
        let mut a = app(Song::starter());
        let mut c = Clip::new(0, 1920);
        c.notes = vec![Note::new(0, 960, 57, 100)];
        a.song.tracks[0].clips = vec![c];
        let names = |a: &App| a.song.tracks[0].midi.iter().map(|m| m.kind.info().name).collect::<Vec<_>>();
        a.act(Act::Goto(Pane::Sound));
        assert_eq!(a.device, 0);
        for name in ["chord st", "step arp", "note echo"] {
            press(&mut a, "n");
            press(&mut a, name);
            code(&mut a, KeyCode::Enter);
            draw(&mut a, 140, 44);
        }
        assert_eq!(names(&a), ["Chord Stacker", "Step Arpeggiator", "Note Echo"]);
        // With the pointer, a MIDI effect is moved, but not to the other side of the instrument.
        let (from, to) = (spot(&a, |h| matches!(h, Hit::Device(2))), spot(&a, |h| matches!(h, Hit::Device(0))));
        at(&mut a, Down(L), from.x + 1, from.y);
        at(&mut a, Drag(L), to.x, to.y);
        at(&mut a, Up(L), to.x, to.y);
        assert_eq!(names(&a), ["Note Echo", "Chord Stacker", "Step Arpeggiator"]);
        assert_eq!(a.device, 0);
        ctrl(&mut a, 'z');
        a.open_device(2);
        assert!(!a.can_move_fx(3));
        // Another kind, a parameter, bypass and removal.
        press(&mut a, "I");
        press(&mut a, "ratchet");
        code(&mut a, KeyCode::Enter);
        assert_eq!(names(&a)[2], "Note Ratchet");
        a.act(Act::Bypass);
        assert!(!a.song.tracks[0].midi[2].on);
        code(&mut a, KeyCode::Delete);
        assert_eq!(names(&a), ["Chord Stacker", "Step Arpeggiator"]);
        // Only the first one is realized while it is selected.
        a.open_device(0);
        press(&mut a, "R");
        assert_eq!((names(&a), notes(&a).len()), (vec!["Step Arpeggiator"], 3));
        a.act(Act::Goto(Pane::Song));
        press(&mut a, "R");
        assert_eq!((names(&a).len(), notes(&a).len()), (0, 8));
        assert!(matches!(a.current(), Some(Device::Synth(0))));
        press(&mut a, "R");
        ctrl(&mut a, 'z');
        ctrl(&mut a, 'z');
        assert_eq!((names(&a).len(), notes(&a).len()), (2, 1));
        // The instrument stays selected on a track with another number of MIDI effects.
        a.open_device(2);
        assert!(matches!(a.current(), Some(Device::Synth(0))));
        a.select_track(1);
        assert!(matches!(a.current(), Some(Device::Synth(1))));
        a.select_track(0);
        assert!(matches!(a.current(), Some(Device::Synth(0))));
    }

    #[test]
    fn held_keys_pass_through_midi_effects() {
        let mut a = app(Song::starter());
        a.key_down('a');
        assert_eq!(a.played_notes(), []);
        a.key_up('a');
        a.song.tracks[0].midi = vec![MidiSlot::new(MidiKind::Arpeggiator, 0)];
        a.key_down('a');
        let low = a.roll.pitch;
        a.key_down('d');
        let high = a.roll.pitch;
        a.key_up('a');
        assert_eq!(a.played_notes(), [(low, false), (high, true)]);
        // The key is also released when the effect was removed in the meantime.
        a.song.tracks[0].midi.clear();
        a.key_up('d');
        assert_eq!(a.played_notes(), [(low, false), (high, false)]);
        a.act(Act::Panic);
        assert_eq!(a.played_notes(), []);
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
    fn devices_are_listed_by_function() {
        use crate::fx::FxKind;
        let mut a = app(Song::starter());
        a.act(Act::Goto(Pane::Sound));
        a.act(Act::AddFx);
        let rows = |b: &Buffer| -> Vec<String> {
            let line = |y| (40..100).map(|x| b[(x, y)].symbol()).collect::<String>().trim().to_string();
            (0..b.area.height).map(line).collect()
        };
        let b = rows(&draw(&mut a, 140, 44));
        let at = |name: &str| b.iter().position(|l| l.contains(name)).unwrap_or_else(|| panic!("{name}: {b:#?}"));
        assert!(at("Dynamics") < at("3-Band Compressor") && at("3-Band Compressor") < at("EQ & filter"));
        assert_eq!(at("Spectrum Analyzer") - at("Dynamics"), FxKind::ALL.len() + FxKind::GROUPS.len() - 1);
        // Headings are passed over by the cursor and cannot be clicked.
        (0..4).for_each(|_| code(&mut a, KeyCode::Down));
        draw(&mut a, 140, 44);
        let r = spot(&a, |h| *h == Hit::Item(4));
        assert_eq!(r.y as usize, at("3-Band EQ"));
        at_head(&mut a, r);
        // The selected item is visible in a small window.
        (4..FxKind::ALL.len() - 1).for_each(|_| code(&mut a, KeyCode::Down));
        assert!(rows(&draw(&mut a, 140, 16)).iter().any(|l| l.contains("Spectrum Analyzer")));
        // The name of a group finds its members.
        press(&mut a, "dynamics");
        let Modal::List { items, query, .. } = &a.modal else { panic!() };
        let found: Vec<&str> = App::matches(items, query).iter().map(|i| &*items[*i].label).collect();
        assert_eq!(found, ["Stereo Compressor", "3-Band Compressor", "Peak Limiter", "Noise Gate"]);
        // The present device is selected when it is swapped.
        code(&mut a, KeyCode::Enter);
        a.act(Act::Instrument);
        assert!(matches!(&a.modal, Modal::List { items, sel, .. } if items[*sel].label == "Stereo Compressor"));
    }

    /// A click on the heading above an item leaves the list open.
    fn at_head(a: &mut App, item: Rect) {
        at(a, Down(L), item.x + 3, item.y - 1);
        at(a, Up(L), item.x + 3, item.y - 1);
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
        ctrl(&mut a, 'c');
        press(&mut a, "}");
        ctrl(&mut a, 'v');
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
    fn operators_are_shown_one_at_a_time() {
        use crate::synth::{Kind, Patch};
        let mut a = app(Song::starter());
        (a.place, a.track) = (Place::Track, 0);
        a.act(Act::Goto(Pane::Sound));
        a.song.tracks[0].patch = Patch::preset(Kind::Fm4, 0).1;
        a.open_device(0);
        draw(&mut a, 140, 44);
        let id = |a: &App| Kind::Fm4.info().params[a.param].id();
        let shown = |a: &App, group: &str| a.shown_params().iter().any(|i| Kind::Fm4.info().params[*i].group == group);
        a.param = Kind::Fm4.info().params.iter().position(|d| d.id() == "op_a_env.decay").unwrap();
        assert!(shown(&a, "Op A") && shown(&a, "Filter") && !shown(&a, "Op B") && !shown(&a, "LFO 1"));
        // By key, the cursor stays on the same parameter.
        a.act(Act::NextPad);
        assert_eq!(id(&a), "op_b_env.decay");
        assert!(shown(&a, "Op B") && !shown(&a, "Op A"));
        a.act(Act::PrevPad);
        a.act(Act::PrevPad);
        assert!(shown(&a, "LFO 1") && shown(&a, "Mod 4") && !shown(&a, "Op A env"));
        // By mouse, and with a parameter that is always shown.
        a.param = Kind::Fm4.info().params.iter().position(|d| d.id() == "filter.cutoff").unwrap();
        draw(&mut a, 140, 44);
        let r = spot(&a, |h| matches!(h, Hit::Tab(2)));
        at(&mut a, Down(L), r.x + 1, r.y);
        at(&mut a, Up(L), r.x + 1, r.y);
        assert!(id(&a) == "filter.cutoff" && shown(&a, "Op C") && !shown(&a, "LFO 1"));
        draw(&mut a, 140, 44);
        assert!(shown(&a, "Op C") && !a.handles.is_empty());
    }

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
            a.place = Place::Track;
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
            for (pane, place) in [
                (Pane::Song, Place::Track),
                (Pane::Roll, Place::Track),
                (Pane::Sound, Place::Track),
                (Pane::Sound, Place::Bus(0)),
                (Pane::Sound, Place::Master),
                (Pane::Mix, Place::Track),
                (Pane::Mix, Place::Bus(1)),
                (Pane::Mix, Place::Master),
                (Pane::Route, Place::Track),
                (Pane::Route, Place::Bus(1)),
            ] {
                let mut a = app(song.clone());
                a.place = place;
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
                a.act([Act::Goto(Pane::Roll), Act::Goto(Pane::Sound), Act::Goto(Pane::Mix), Act::Goto(Pane::Route), Act::Half, Act::Fold][r.below(6)]);
            }
            let (x, y) = (r.below(140) as u16, 2 + r.below(42) as u16);
            let b = [L, L, MouseButton::Right, MouseButton::Middle][r.below(4)];
            let kind = [Down(b), Drag(b), Drag(b), Up(b), ScrollUp, ScrollDown, Moved][r.below(7)];
            let modifiers = [NONE, KeyModifiers::SHIFT, CTRL, KeyModifiers::ALT][r.below(4)];
            mouse(&mut a, MouseEvent { kind, column: x, row: y, modifiers });
            a.modal = Modal::None;
            a.pull.1 -= std::time::Duration::from_secs(1);
            roll::tick(&mut a);
            draw(&mut a, 140, 44);
            // There is never a loop.
            let ids = a.song.sources();
            let order: Vec<u32> = a.song.order().into_iter().map(|i| ids[i]).collect();
            let at = |id: u32| order.iter().position(|o| *o == id).unwrap();
            assert!(a.song.signals().iter().all(|(from, to)| at(*from) < at(*to)), "loop");
            assert!(a.song.tracks.iter().flat_map(|t| &t.clips).flat_map(|c| &c.notes).all(|n| n.start >= 0 && n.len > 0));
            for t in &a.song.tracks {
                assert!(t.clips.windows(2).all(|w| w[0].end() <= w[1].start), "clips overlap");
            }
        }
    }

    /// The sound pane over the whole window, with the wavetable synth and a preset.
    fn wavetable(preset: &str) -> App {
        let mut a = app(Song::starter());
        let info = Kind::Wavetable.info();
        let i = info.presets.iter().position(|p| p.0 == preset).unwrap();
        a.song.tracks[0].patch = crate::synth::Patch::preset(Kind::Wavetable, i).1;
        a.track = 0;
        press(&mut a, "3z");
        a
    }
    fn id(a: &App) -> String {
        Kind::Wavetable.info().params[a.param].id()
    }
    fn select(a: &mut App, id: &str) {
        press(a, "f");
        let d = Kind::Wavetable.info().params.iter().find(|d| d.id() == id).unwrap();
        press(a, &format!("{} {}", d.group, d.name));
        code(a, KeyCode::Enter);
        assert_eq!(self::id(a), id);
    }
    /// The middle of a target of the mouse.
    fn middle(a: &App, want: impl Fn(&Hit) -> bool) -> (u16, u16) {
        let r = spot(a, want);
        (r.x + r.width / 2, r.y + r.height / 2)
    }
    fn link_names(a: &App) -> Vec<(&'static str, String)> {
        let (_, m) = a.mods().unwrap();
        a.links().iter().map(|l| (m.sources[l.source].name, Kind::Wavetable.info().params[l.param].id())).collect()
    }

    #[test]
    fn connections_are_made_with_keys() {
        let mut a = wavetable("Plain Saw");
        select(&mut a, "filter.cutoff");
        press(&mut a, "M");
        press(&mut a, "LFO 3");
        code(&mut a, KeyCode::Enter);
        assert_eq!(link_names(&a), [("LFO 3", "filter.cutoff".to_string())]);
        // The amount is the selected row, below the parameter.
        let shown = a.shown_params();
        let at = shown.iter().position(|p| *p == a.param).unwrap();
        assert_eq!(Kind::Wavetable.info().params[shown[at - 1]].id(), "filter.cutoff");
        assert_eq!(a.get(a.focused().unwrap()), 0.25);
        code(&mut a, KeyCode::Right);
        assert!((a.get(a.focused().unwrap()) - 0.27).abs() < 1e-5);
        // The same connection is not made twice.
        select(&mut a, "filter.cutoff");
        press(&mut a, "M");
        press(&mut a, "LFO 3");
        code(&mut a, KeyCode::Enter);
        assert_eq!((a.links().len(), a.param), (1, shown[at]));

        // An LFO goes both ways at first, which is changed in the menu of the connection.
        assert!(a.links()[0].both_ways);
        press(&mut a, "M");
        code(&mut a, KeyCode::Enter);
        assert!(!a.links()[0].both_ways);
        press(&mut a, "M");
        press(&mut a, "Scale");
        code(&mut a, KeyCode::Enter);
        press(&mut a, "Macro 2");
        code(&mut a, KeyCode::Enter);
        assert_eq!(a.mods().unwrap().1.sources[a.links()[0].scale].name, "Macro 2");
        press(&mut a, "M");
        press(&mut a, "Curve");
        code(&mut a, KeyCode::Enter);
        press(&mut a, "-40");
        code(&mut a, KeyCode::Enter);
        let (t, m) = a.mods().unwrap();
        assert!((a.song.tracks[t].patch.values[m.at(0, crate::modulation::CURVE)] + 0.4).abs() < 1e-6);
        press(&mut a, "M");
        press(&mut a, "Change source");
        code(&mut a, KeyCode::Enter);
        press(&mut a, "Env 2");
        code(&mut a, KeyCode::Enter);
        assert_eq!(link_names(&a), [("Env 2", "filter.cutoff".to_string())]);

        // On the page of the source, it can be sent to a parameter, and all of its connections are shown.
        press(&mut a, "M");
        press(&mut a, "Go to Env 2");
        code(&mut a, KeyCode::Enter);
        assert_eq!(id(&a), "env_2.attack");
        press(&mut a, ">");
        press(&mut a, "Osc B Pan");
        code(&mut a, KeyCode::Enter);
        assert_eq!(link_names(&a), [("Env 2", "filter.cutoff".to_string()), ("Env 2", "osc_b.pan".to_string())]);
        assert_eq!(a.rows_shown().iter().filter(|r| r.link.is_some()).count(), 2);

        // Removed, and restored by undo.
        press(&mut a, "x");
        assert_eq!(a.links().len(), 1);
        code(&mut a, KeyCode::Down);
        code(&mut a, KeyCode::Backspace);
        assert_eq!(a.links().len(), 0);
        press(&mut a, "uu");
        assert_eq!(a.links().len(), 2);
        // After redo, the selected row can be gone.
        press(&mut a, "UU");
        assert!(a.links().is_empty() && a.shown_params().contains(&a.param));
        // A choice cannot be modulated.
        select(&mut a, "filter.type");
        press(&mut a, "M");
        assert!(matches!(a.modal, Modal::None));
    }

    #[test]
    fn an_end_of_the_range_is_put_at_the_value() {
        use crate::app::Zero;
        let mut a = wavetable("Plain Saw");
        select(&mut a, "filter.cutoff");
        press(&mut a, "M");
        press(&mut a, "LFO 3");
        code(&mut a, KeyCode::Enter);
        let (_, m) = a.mods().unwrap();
        let amount = a.param;
        let state = |a: &App| (a.zero(&a.links()[0]), a.song.tracks[0].patch.values[m.at(0, crate::modulation::AMOUNT)]);
        assert_eq!(state(&a), (Zero::Middle, 0.25));
        // The switch on the row, with one click for each place.
        for (z, v) in [(Zero::Bottom, 0.25), (Zero::Top, -0.25), (Zero::Middle, -0.25), (Zero::Bottom, 0.25)] {
            let to = middle(&a, |h| *h == Hit::Zero(amount, Some(z)));
            at(&mut a, Down(L), to.0, to.1);
            at(&mut a, Up(L), to.0, to.1);
            assert_eq!(state(&a), (z, v));
        }
        // The key goes through all of them, also from the row of the parameter.
        press(&mut a, "v");
        assert_eq!(state(&a), (Zero::Middle, 0.25));
        select(&mut a, "filter.cutoff");
        press(&mut a, "v");
        assert_eq!((state(&a), id(&a).as_str()), ((Zero::Top, -0.25), "filter.cutoff"));
        press(&mut a, "u");
        assert_eq!(state(&a), (Zero::Middle, 0.25));
    }

    #[test]
    fn a_source_is_dragged_onto_a_parameter() {
        let mut a = wavetable("Plain Saw");
        let param = |s: &str| Kind::Wavetable.info().params.iter().position(|d| d.id() == s).unwrap();
        let source = |a: &App, name: &str| a.mods().unwrap().1.sources.iter().position(|s| s.name == name).unwrap();
        let lfo = source(&a, "LFO 1");
        let from = middle(&a, |h| *h == Hit::Source(lfo));
        let on = |i: usize| move |h: &Hit| matches!(h, Hit::Param(Ref::Patch(_, k), ..) if *k == i);
        let to = middle(&a, on(param("osc_a.position")));
        pull(&mut a, L, KeyModifiers::NONE, &[from, (from.0, from.1 + 2), to]);
        assert_eq!(link_names(&a), [("LFO 1", "osc_a.position".to_string())]);
        // Another page is opened by moving over its tab.
        let tab = a.tabs().unwrap().0.iter().position(|t| t.0 == "Filter").unwrap();
        let over = middle(&a, |h| *h == Hit::Tab(tab));
        at(&mut a, Down(L), from.0, from.1);
        at(&mut a, Drag(L), over.0, over.1);
        assert_eq!(a.tabs().unwrap().1, tab);
        let to = middle(&a, on(param("filter.cutoff")));
        at(&mut a, Drag(L), to.0, to.1);
        at(&mut a, Up(L), to.0, to.1);
        assert_eq!(link_names(&a)[1], ("LFO 1", "filter.cutoff".to_string()));
        // Nothing is made on a parameter that cannot be modulated, or on no parameter.
        let to = middle(&a, on(param("filter.type")));
        pull(&mut a, L, KeyModifiers::NONE, &[from, to]);
        pull(&mut a, L, KeyModifiers::NONE, &[from, (100, 40)]);
        assert_eq!(a.links().len(), 2);
        // The page of the source is opened by a click, and the menu of a connection by a right click.
        at(&mut a, Down(L), from.0, from.1);
        at(&mut a, Up(L), from.0, from.1);
        assert_eq!(id(&a), "lfo_1.mode");
        let amount = a.rows_shown().iter().find(|r| r.link.is_some()).unwrap().param;
        let to = middle(&a, on(amount));
        at(&mut a, Down(MouseButton::Right), to.0, to.1);
        assert!(matches!(a.modal, Modal::List { .. }));
    }

    #[test]
    fn every_page_of_the_synth_can_be_used() {
        let mut a = wavetable("Slow Chaos");
        let n = a.tabs().unwrap().0.len();
        for (w, h) in [(140, 44), (80, 24), (50, 12)] {
            for i in 0..n {
                a.open_tab(i);
                draw(&mut a, w, h);
                assert_eq!(a.tabs().unwrap().1, i);
                assert!(a.rows_shown().is_empty() || a.shown_params().contains(&a.param));
                // Nothing that is not shown is changed.
                if a.rows_shown().is_empty() {
                    let before = a.song.tracks[0].patch.values.clone();
                    press(&mut a, "=-");
                    code(&mut a, KeyCode::Backspace);
                    code(&mut a, KeyCode::Down);
                    assert!(a.song.tracks[0].patch.values == before);
                }
            }
        }
        // Every parameter except those of connections and curves is on a page.
        let info = Kind::Wavetable.info();
        let mut seen: Vec<usize> = (0..n).flat_map(|i| { a.open_tab(i); a.shown_params() }).collect();
        seen.sort();
        seen.dedup();
        for (i, d) in info.params.iter().enumerate() {
            let hidden = d.unit == crate::params::Unit::Data || info.mods.unwrap().slot_of(i).is_some();
            assert!(hidden || seen.contains(&i), "{}", d.id());
        }
    }

    #[test]
    fn a_curve_is_drawn_with_keys() {
        let mut a = wavetable("Plain Saw");
        select(&mut a, "lfo_2.rate");
        press(&mut a, "E");
        assert_eq!(a.points().unwrap().n, 3);
        // The second point, up and to the next line of the grid.
        code(&mut a, KeyCode::Right);
        code(&mut a, KeyCode::Down);
        send(&mut a, KeyCode::Right, KeyModifiers::SHIFT, KeyEventKind::Press);
        let p = a.points().unwrap();
        assert!((p.p[1][0] - 0.625).abs() < 1e-5 && (p.p[1][1] - 0.98).abs() < 1e-5, "{:?}", p.list());
        press(&mut a, "..");
        assert!((a.points().unwrap().p[1][2] - 0.1).abs() < 1e-5);
        // A new point does not change the course, and is selected.
        let before = a.points().unwrap();
        code(&mut a, KeyCode::Enter);
        let after = a.points().unwrap();
        assert_eq!((after.n, a.point), (4, Some(2)));
        assert!((0..=200).all(|i| (before.at(i as f32 / 200.0) - after.at(i as f32 / 200.0)).abs() < 1e-3));
        press(&mut a, "x");
        assert_eq!(a.points().unwrap().n, 3);
        press(&mut a, "]");
        assert_eq!(a.shape_grid(), 12.0);
        press(&mut a, "p");
        press(&mut a, "Square");
        code(&mut a, KeyCode::Enter);
        assert_eq!(a.points().unwrap().n, 4);
        // The parameters are not changed until the end, and the other keys keep their meaning.
        press(&mut a, "u");
        assert_eq!(a.points().unwrap().n, 3);
        code(&mut a, KeyCode::Esc);
        assert_eq!(a.point, None);
        let r = a.focused().unwrap();
        let v = a.get(r);
        code(&mut a, KeyCode::Right);
        assert!(a.get(r) > v);
    }

    #[test]
    fn a_curve_is_drawn_with_the_mouse() {
        let mut a = wavetable("Plain Saw");
        select(&mut a, "lfo_1.rate");
        let area = spot(&a, |h| matches!(h, Hit::Shape(_)));
        let on = |x: f32, y: f32| shape::cell(area, x, y);
        // A new point is on the grid while it is dragged.
        pull(&mut a, L, KeyModifiers::NONE, &[on(0.2, 0.8), on(0.26, 1.0)]);
        let p = a.points().unwrap();
        assert!(p.n == 4 && p.p[1][0] == 0.25 && p.p[1][1] == 1.0, "{:?}", p.list());
        pull(&mut a, L, KeyModifiers::ALT, &[on(0.25, 1.0), on(0.31, 0.0)]);
        let p = a.points().unwrap();
        assert!((p.p[1][0] - 0.31).abs() < 0.01 && p.p[1][1] == 0.0, "{:?}", p.list());
        // One undo step for each drag.
        press(&mut a, "u");
        assert_eq!(a.points().unwrap().p[1][1], 1.0);
        pull(&mut a, MouseButton::Right, KeyModifiers::NONE, &[on(0.25, 1.0)]);
        assert_eq!(a.points().unwrap().n, 3);
        // The bend of the first part.
        let (_, x, y) = shape::bends(&a.points().unwrap()).next().unwrap();
        let c = on(x, y);
        pull(&mut a, L, KeyModifiers::NONE, &[c, (c.0, c.1 - 3)]);
        assert!(a.points().unwrap().p[0][2] > 0.2);
        // Steps are drawn with the right button, one for each column.
        let across: Vec<_> = (0..=40).map(|i| on(i as f32 / 40.0, if i < 20 { 1.0 } else { 0.0 })).collect();
        pull(&mut a, MouseButton::Right, KeyModifiers::NONE, &across);
        let p = a.points().unwrap();
        assert!(p.at(0.1) == 1.0 && p.at(0.4) == 1.0 && p.at(0.6) == 0.0 && p.at(0.99) == 0.0 && p.n <= 6, "{:?}", p.list());
        // The standard shapes are chosen from a list.
        pull(&mut a, MouseButton::Right, KeyModifiers::NONE, &[on(0.8, 0.5)]);
        assert!(matches!(a.modal, Modal::List { .. }));
    }

    #[test]
    fn long_lists_are_opened() {
        let mut a = wavetable("Plain Saw");
        select(&mut a, "filter.type");
        code(&mut a, KeyCode::Enter);
        press(&mut a, "Phaser 48 -");
        code(&mut a, KeyCode::Enter);
        let r = a.focused().unwrap();
        assert_eq!(a.def(r).show(a.get(r)), "Phaser 48 -");
        // Also by a click, and changed by a drag.
        let c = middle(&a, |h| matches!(h, Hit::Param(p, ..) if *p == r));
        pull(&mut a, L, KeyModifiers::NONE, &[c, (c.0 - 3, c.1)]);
        assert!(a.get(r) < 50.0 && matches!(a.modal, Modal::None));
        pull(&mut a, L, KeyModifiers::NONE, &[c]);
        assert!(matches!(a.modal, Modal::List { .. }));
    }
}
