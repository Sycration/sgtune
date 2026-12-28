//! The editor for the drawn curves of LFOs and remaps, and the row of modulation sources.

use super::{Dots, Rgb, Ui, rect};
use crate::app::{App, Drag, Hit};
use crate::modulation::Points;
use ratatui::layout::Rect;

/// The keys while a curve is edited, for the key overview.
pub const KEYS: &[(&str, &str)] = &[
    ("← →", "Previous, next point"),
    ("↑ ↓", "Raise, lower the point"),
    ("shift+↑ ↓", "Raise, lower a lot"),
    ("shift+← →", "Move the point along the grid"),
    ("ctrl+← →", "Move the point a little"),
    (", .", "Bend the part after the point"),
    ("enter a", "Add a point"),
    ("x backspace", "Remove the point"),
    ("[ ]", "Coarser, finer grid"),
    ("p", "Standard shapes"),
    ("esc", "Stop editing"),
];

/// The cell of a position from 0 to 1. The top and the bottom row are 1 and 0.
pub fn cell(a: Rect, x: f32, y: f32) -> (u16, u16) {
    let on = |v: f32, n: u16| (v.clamp(0.0, 1.0) * (n - 1) as f32).round() as u16;
    (a.x + on(x, a.width), a.bottom() - 1 - on(y, a.height))
}

/// The position of a cell.
pub fn place(a: Rect, x: u16, y: u16) -> (f32, f32) {
    let part = |v: i32, n: u16| (v as f32 / (n.max(2) - 1) as f32).clamp(0.0, 1.0);
    (part(x as i32 - a.x as i32, a.width), part(a.bottom() as i32 - 1 - y as i32, a.height))
}

/// The handles for the bends, in the middle of each part that is not level or a step.
pub fn bends(p: &Points) -> impl Iterator<Item = (usize, f32, f32)> + '_ {
    p.list().windows(2).enumerate().filter(|(_, w)| w[1][0] - w[0][0] > 0.02 && (w[1][1] - w[0][1]).abs() > 0.01).map(|(i, w)| {
        let x = (w[0][0] + w[1][0]) * 0.5;
        (i, x, p.at(x))
    })
}

pub fn draw(app: &mut App, ui: &mut Ui, a: Rect, color: Rgb) {
    let t = ui.t;
    let (Some(p), Some((_, shape))) = (app.points(), app.shape()) else { return };
    ui.fill(a, t.panel);
    // Every other column of the grid is a little brighter.
    let grid = app.shape_grid();
    for x in 0..a.width {
        if (place(a, a.x + x, a.y).0 * grid).min(grid - 0.01) as u32 % 2 == 1 {
            (a.y..a.bottom()).for_each(|y| ui.tint(a.x + x, y, t.raised, 0.6));
        }
    }
    let mut d = Dots::new(a);
    let n = d.w();
    let x_of = |x: i32| x as f32 / (n - 1) as f32;
    d.curve(&(0..n).map(|x| p.at(x_of(x)) * 2.0 - 1.0).collect::<Vec<_>>());
    d.draw(ui, |_, _| color);
    if let Some(x) = shape.live.and_then(|i| app.live.get(i)) {
        let mut d = Dots::new(a);
        d.vline((x.clamp(0.0, 1.0) * (n - 1) as f32) as i32, 0, d.h() - 1);
        d.draw(ui, |_, _| t.bright);
    }
    for (_, x, y) in bends(&p) {
        let (x, y) = cell(a, x, y);
        ui.put(x, y, "◦", t.text);
    }
    let sel = app.point.map(|i| i.min(p.n - 1));
    for (i, q) in p.list().iter().enumerate() {
        let (x, y) = cell(a, q[0], q[1]);
        ui.handle(x, y, if sel == Some(i) { t.accent } else { t.bright });
    }
    // The selected one is above others in the same cell.
    if let Some(i) = sel {
        let (x, y) = cell(a, p.p[i][0], p.p[i][1]);
        ui.handle(x, y, t.accent);
    }
    app.hits.push((a, Hit::Shape(a)));
}

/// The sources as small buttons: a click opens the settings, and a drag onto a parameter makes a connection.
/// The number of rows is returned. Those with a number are close to each other.
pub fn sources(app: &mut App, ui: &mut Ui, r: Rect, color: Rgb) -> u16 {
    let t = ui.t;
    let (Some((_, m)), Some((tabs, now))) = (app.mods(), app.tabs()) else { return 0 };
    let links = app.links();
    let taken = if let Drag::Source { source, .. } = app.drag { Some(source) } else { None };
    // The first word is shortened when the pane is narrow.
    let split = |name: &'static str| name.rsplit_once(' ').filter(|n| n.1.parse::<u8>().is_ok()).unwrap_or((name, ""));
    let width = |long: bool| -> usize {
        let mut last = "";
        m.sources.iter().skip(1).map(|s| {
            let (word, number) = split(s.name);
            let first = word != std::mem::replace(&mut last, word);
            2 + if number.is_empty() { 0 } else { 1 } + if first { 2 + if long { word.len() } else { word.len().min(3) } } else { 0 }
        }).sum()
    };
    let long = width(true) <= r.width as usize;
    let (mut x, mut y, mut last) = (r.x + 1, r.y, "");
    for (i, s) in m.sources.iter().enumerate().skip(1) {
        let (word, number) = split(s.name);
        let first = word != std::mem::replace(&mut last, word);
        let word = if long { word } else { &word[..word.len().min(3)] };
        let text = match (first, number) {
            (true, "") => word.to_string(),
            (true, n) => format!("{word} {n}"),
            (false, n) => n.to_string(),
        };
        let w = text.len() as u16 + 2;
        if first && x > r.x + 1 {
            x += 1;
        }
        if x + w > r.right() {
            (x, y) = (r.x + 1, y + 1);
        }
        if y >= r.bottom() {
            break;
        }
        let used = links.iter().any(|l| l.source == i || l.scale == i);
        // Several sources share the page of the macros, so the selected parameter decides there.
        let sel = taken == Some(i) || taken.is_none() && s.tab == tabs[now].0 && (s.tab == s.name || app.source_selected(i));
        ui.fill(rect(x, y, w, 1), if sel { color } else { t.raised });
        ui.text(x + 1, y, w - 1, &text, if sel { t.bg } else if used { color } else { t.dim });
        app.hits.push((rect(x, y, w, 1), Hit::Source(i)));
        x += w;
    }
    y - r.y + 1
}
