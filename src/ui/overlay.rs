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
        Modal::Help { .. } => help(app, ui, area),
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
    // The groups are shown as headings, but not among the results of a search, which are sorted by
    // their quality. A row is a heading or the position of an item among those shown.
    let headed = query.is_empty() && items.iter().any(|i| !i.group.is_empty());
    let mut all: Vec<Result<usize, &'static str>> = vec![];
    for (k, i) in shown.iter().enumerate() {
        if headed && (k == 0 || items[shown[k - 1]].group != items[*i].group) {
            all.push(Err(items[*i].group));
        }
        all.push(Ok(k));
    }
    let groups = items.chunk_by(|a, b| a.group == b.group).filter(|g| !g[0].group.is_empty()).count();
    let widest = items.iter().map(|i| i.label.chars().count() + i.detail.chars().count()).max().unwrap_or(0);
    let w = (widest as u16 + 8).clamp(30, 64).min(area.width - 2);
    let most = if groups > 0 { 40 } else { 24 };
    let h = ((items.len() + groups) as u16 + 3).min(area.height - 4).min(most);
    let r = rect((area.width - w) / 2, (area.height - h) / 3, w, h);
    // The box is made shorter as the list is filtered; its top stays in place.
    let h = h.min(all.len() as u16 + 3);
    let r = rect(r.x, r.y, w, h);
    let rows = (h - 3) as usize;
    let at = all.iter().position(|r| *r == Ok(sel)).unwrap_or(0);
    let first = (at + 1).saturating_sub(rows);
    let head = if query.is_empty() { title.clone() } else { query.clone() };
    let typed = !query.is_empty();
    let text = |k: usize| (k, items[shown[k]].label.clone(), items[shown[k]].detail.clone());
    let lines: Vec<_> = all.into_iter().skip(first).take(rows).map(|r| r.map(text)).collect();
    frame(app, ui, r);
    let end = ui.text(r.x + 2, r.y + 1, w - 4, &head, if typed { t.bright } else { t.dim });
    ui.put(if typed { end } else { r.x + 1 }, r.y + 1, "▏", t.accent);
    let indent = if headed { 4 } else { 2 };
    for (slot, line) in lines.into_iter().enumerate() {
        let y = r.y + 2 + slot as u16;
        let (k, label, detail) = match line {
            Ok(item) => item,
            Err(group) => {
                ui.text(r.x + 2, y, w - 4, group, t.accent);
                continue;
            }
        };
        let on = k == sel;
        if on {
            ui.fill(rect(r.x, y, w, 1), t.accent);
        }
        let end = ui.text(r.x + indent, y, w - 2 - indent, &label, if on { t.bg } else { t.bright });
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

/// The sections of the key overview, each with its keys and their descriptions.
pub fn key_sections() -> Vec<(&'static str, Vec<(String, &'static str)>)> {
    let mut out: Vec<(&str, Vec<(String, &str)>)> = vec![];
    for part in BINDS.chunk_by(|a, b| a.section == b.section) {
        let keys = part.iter().filter(|b| !b.keys.is_empty()).map(|b| (b.keys.join(" "), b.name));
        out.push((part[0].section, keys.collect()));
    }
    out.push(("Playing", vec![("z x".into(), "Octave down, up")]));
    out.push(("Drawn curve", super::shape::KEYS.iter().map(|k| (k.0.to_string(), k.1)).collect()));
    out.push(("Files", crate::browse::KEYS.iter().map(|k| (k.0.to_string(), k.1)).collect()));
    out
}

/// The sections are on the left and the keys of the selected one on the right.
fn help(app: &mut App, ui: &mut Ui, area: Rect) {
    const SIDE: u16 = 14;
    let t = ui.t;
    let sections = key_sections();
    let Modal::Help { sel, top } = &mut app.modal else { return };
    let sel = *sel;
    let lines = &sections[sel].1;
    let rows = (lines.len().max(sections.len()) as u16).min(area.height - 5);
    let more = lines.len().saturating_sub(rows as usize);
    *top = (*top).min(more);
    let top = *top;
    let w = 70.min(area.width - 2);
    let r = rect((area.width - w) / 2, 2, w, rows + 2);
    frame(app, ui, r);

    let first = (sel + 1).saturating_sub(rows as usize);
    for (y, (i, s)) in (r.y + 1..r.bottom() - 1).zip(sections.iter().enumerate().skip(first)) {
        let line = rect(r.x, y, SIDE, 1);
        if i == sel {
            ui.fill(line, t.accent);
        }
        ui.text(r.x + 2, y, SIDE - 3, s.0, if i == sel { t.bg } else { t.text });
        app.hits.push((line, Hit::Section(i)));
    }

    let x = r.x + SIDE + 2;
    let keys_w = lines.iter().map(|l| l.0.chars().count()).max().unwrap_or(0) as u16 + 2;
    for (y, (keys, name)) in (r.y + 1..r.bottom() - 1).zip(lines.iter().skip(top)) {
        ui.text(x, y, keys_w, keys, t.bright);
        ui.text(x + keys_w, y, (r.right() - 2).saturating_sub(x + keys_w), name, t.text);
    }
    if top > 0 {
        ui.put(r.right() - 1, r.y + 1, "▴", t.accent);
    }
    if top < more {
        ui.put(r.right() - 1, r.bottom() - 2, "▾", t.accent);
    }
}
