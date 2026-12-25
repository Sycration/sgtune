//! Lists, prompts, the key overview and messages.

use super::{Ui, rect};
use crate::actions::BINDS;
use crate::app::{App, Hit, Modal};
use ratatui::layout::Rect;

pub fn draw(app: &mut App, ui: &mut Ui) {
    let area = ui.buf.area;
    toast(app, ui, area);
    if matches!(app.modal, Modal::None) {
        return;
    }
    for y in 2..area.bottom() {
        for x in 0..area.right() {
            ui.tint(x, y, ui.t.bg, 0.6);
            if let Some(c) = ui.buf.cell_mut((x, y))
                && let ratatui::style::Color::Rgb(r, g, b) = c.fg
            {
                c.set_fg(super::Rgb(r, g, b).mix(ui.t.bg, 0.6).into());
            }
        }
    }
    app.hits.push((area, Hit::Outside));
    match app.modal {
        Modal::Help(_) => help(app, ui, area),
        Modal::List { .. } => list(app, ui, area),
        Modal::Text { .. } => prompt(app, ui, area),
        Modal::Files(_) => super::browse::draw(app, ui, area),
        Modal::None => {}
    }
}

fn toast(app: &App, ui: &mut Ui, area: Rect) {
    let t = ui.t;
    let s = match (&app.toast, app.export_progress()) {
        (_, Some(p)) => (format!("Exporting {p}%"), false),
        (Some((s, _, bad)), _) => (s.clone(), *bad),
        _ => return,
    };
    let w = (s.0.chars().count() as u16 + 4).min(area.width - 2);
    let r = rect(area.right() - w - 1, area.bottom() - 2, w, 1);
    ui.fill(r, if s.1 { t.rec } else { t.accent });
    ui.text(r.x + 2, r.y, w - 3, &s.0, t.bg);
}

pub fn frame(app: &mut App, ui: &mut Ui, r: Rect) {
    let t = ui.t;
    ui.fill(r, t.raised);
    for x in r.left()..r.right() {
        ui.put(x, r.y, "▔", t.accent);
    }
    app.hits.push((r, Hit::Block));
}

fn list(app: &mut App, ui: &mut Ui, area: Rect) {
    let t = ui.t;
    let Modal::List { title, items, query, sel } = &mut app.modal else { return };
    let shown = App::matches(items, query);
    *sel = (*sel).min(shown.len().saturating_sub(1));
    let sel = *sel;
    let widest = items.iter().map(|i| i.label.chars().count() + i.detail.chars().count()).max().unwrap_or(0);
    let w = (widest as u16 + 8).clamp(30, 64).min(area.width - 2);
    let h = (items.len() as u16 + 3).min(area.height - 4).min(24);
    let r = rect((area.width - w) / 2, (area.height - h) / 3, w, h);
    // The box is made shorter as the list is filtered; its top stays in place.
    let h = h.min(shown.len() as u16 + 3);
    let r = rect(r.x, r.y, w, h);
    let rows = (h - 3) as usize;
    let first = (sel + 1).saturating_sub(rows);
    let head = if query.is_empty() { title.clone() } else { query.clone() };
    let typed = !query.is_empty();
    let lines: Vec<(usize, String, String)> = shown
        .iter()
        .enumerate()
        .skip(first)
        .take(rows)
        .map(|(k, i)| (k, items[*i].label.clone(), items[*i].detail.clone()))
        .collect();
    frame(app, ui, r);
    let end = ui.text(r.x + 2, r.y + 1, w - 4, &head, if typed { t.bright } else { t.dim });
    ui.put(if typed { end } else { r.x + 1 }, r.y + 1, "▏", t.accent);
    for (slot, (k, label, detail)) in lines.into_iter().enumerate() {
        let y = r.y + 2 + slot as u16;
        let on = k == sel;
        if on {
            ui.fill(rect(r.x, y, w, 1), t.accent);
        }
        let end = ui.text(r.x + 2, y, w - 4, &label, if on { t.bg } else { t.bright });
        if end + detail.chars().count() as u16 + 1 < r.right() {
            ui.right(r.right() - 2, y, &detail, if on { t.bg } else { t.dim });
        }
        app.hits.push((rect(r.x, y, w, 1), Hit::Item(k)));
    }
}

fn prompt(app: &mut App, ui: &mut Ui, area: Rect) {
    let t = ui.t;
    let Modal::Text { title, text, fresh, .. } = &app.modal else { return };
    let (title, text, fresh) = (title.clone(), text.clone(), *fresh);
    let w = 60.min(area.width - 2);
    let r = rect((area.width - w) / 2, area.height / 3, w, 4);
    frame(app, ui, r);
    ui.text(r.x + 2, r.y + 1, w - 4, &title, t.dim);
    let room = (w - 5) as usize;
    let n = text.chars().count();
    let tail: String = text.chars().skip(n.saturating_sub(room)).collect();
    if fresh && n > 0 {
        // The whole text is selected and is replaced by the first typed character.
        ui.fill(rect(r.x + 2, r.y + 2, n.min(room) as u16, 1), t.accent);
    }
    let end = ui.text(r.x + 2, r.y + 2, w - 5, &tail, if fresh { t.bg } else { t.bright });
    ui.put(end, r.y + 2, "▏", t.accent);
}

fn help(app: &mut App, ui: &mut Ui, area: Rect) {
    let t = ui.t;
    let r = rect(2, 2, area.width - 4, area.height - 3);
    frame(app, ui, r);
    let mut lines: Vec<(bool, String, &str)> = vec![];
    let mut last = "";
    for b in BINDS.iter().filter(|b| !b.keys.is_empty()) {
        if b.section != last {
            if !last.is_empty() {
                lines.push((true, String::new(), ""));
            }
            lines.push((true, String::new(), b.section));
            last = b.section;
        }
        lines.push((false, b.keys.join(" "), b.name));
    }
    lines.push((true, String::new(), ""));
    lines.push((true, String::new(), "Files"));
    lines.extend(crate::browse::KEYS.iter().map(|k| (false, k.0.to_string(), k.1)));
    let col_w = 52;
    let cols = (r.width / col_w).max(1);
    let h = r.height - 2;
    let pages = (lines.len() as u16).div_ceil(h);
    let Modal::Help(scroll) = &mut app.modal else { return };
    *scroll = (*scroll).min(pages.saturating_sub(cols));
    let from = *scroll as usize * h as usize;
    for (i, (title, keys, name)) in lines.iter().enumerate().skip(from).take((cols * h) as usize) {
        let i = (i - from) as u16;
        let (x, y) = (r.x + 2 + i / h * col_w, r.y + 1 + i % h);
        if *title {
            ui.text(x, y, col_w - 2, name, t.accent);
        } else {
            ui.text(x, y, 17, keys, t.bright);
            ui.text(x + 18, y, col_w - 20, name, t.text);
        }
    }
}
