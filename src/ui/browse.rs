//! The file browser.

use super::{Ui, overlay::frame, rect};
use crate::app::{App, Hit, Modal};
use crate::browse::{Btn, Job, age, size};
use ratatui::layout::Rect;

/// The end of a text that is longer than `max`.
fn tail(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max { s.into() } else { std::iter::once('…').chain(s.chars().skip(n + 1 - max)).collect() }
}

pub fn draw(app: &mut App, ui: &mut Ui, area: Rect) {
    let t = ui.t;
    let w = 92.min(area.width - 2);
    let h = 28.min(area.height - 3);
    let r = rect((area.width - w) / 2, 2 + (area.height - 2 - h) / 3, w, h);
    frame(app, ui, r);
    let Modal::Files(b) = &mut app.modal else { return };
    let hits = &mut app.hits;

    // The open folder. The first parts are left out when the line is too long.
    let sort = if b.by_name { "name" } else { "date" };
    let end = r.right() - 8;
    let crumbs = b.crumbs();
    let width = |c: &[(String, _)]| c.iter().map(|c| c.0.chars().count() + 3).sum::<usize>();
    let skip = (0..crumbs.len()).find(|i| width(&crumbs[*i..]) + 4 < (end - r.x) as usize);
    let mut x = r.x + 2;
    if crumbs.is_empty() {
        ui.text(x, r.y + 1, 20, "Recent", t.bright);
    }
    let last = crumbs.len().saturating_sub(1);
    for (i, (name, _)) in crumbs.iter().enumerate().skip(skip.unwrap_or(last)) {
        let e = ui.text(x, r.y + 1, end.saturating_sub(x), name, if i == last { t.bright } else { t.text });
        hits.push((rect(x, r.y + 1, e - x, 1), Hit::Crumb(i)));
        x = e;
        if i < last {
            ui.text(x + 1, r.y + 1, 1, "›", t.dim);
            x += 3;
        }
    }
    if b.dir.is_some() {
        ui.right(r.right() - 2, r.y + 1, &format!("↓ {sort}"), t.dim);
        hits.push((rect(r.right() - 9, r.y + 1, 8, 1), Hit::File(Btn::Sort)));
    }

    // Places on the left, when there is room.
    let side = if w >= 60 { 17 } else { 0 };
    let list = rect(r.x + side, r.y + 3, w - side, h.saturating_sub(7).max(1));
    if side > 0 {
        for (i, (name, path)) in b.places.iter().enumerate().take(list.height as usize) {
            let y = list.y + i as u16;
            let on = *path == b.dir;
            ui.text(r.x + 2, y, side - 3, name, if on { t.accent } else { t.text });
            hits.push((rect(r.x, y, side, 1), Hit::Place(i)));
        }
    }

    let shown = b.shown();
    b.rows = list.height as usize;
    let sel = b.sel.unwrap_or(0);
    b.top = b.top.min(sel).max((sel + 1).saturating_sub(b.rows)).min(shown.len().saturating_sub(b.rows));
    for (row, i) in shown.iter().enumerate().skip(b.top).take(b.rows) {
        let e = &b.entries[*i];
        let y = list.y + (row - b.top) as u16;
        let on = b.sel == Some(row);
        if on {
            ui.fill(rect(list.x, y, list.width, 1), t.accent);
        }
        let (main, dim) = if on { (t.bg, t.bg) } else { (if e.dir { t.accent } else { t.bright }, t.dim) };
        let time = e.time.map(age).unwrap_or_default();
        let detail = match &b.dir {
            _ if e.dir => String::new(),
            Some(_) => format!("{:>9}  {time:>7}", size(e.size)),
            None => {
                let d = e.path.parent().unwrap_or(&e.path);
                let d = d.strip_prefix(crate::files::home()).map_or(d.display().to_string(), |p| format!("~/{}", p.display()));
                format!("{}  {time:>7}", tail(&d, 28))
            }
        };
        let room = list.width.saturating_sub(4);
        let detail = if room > detail.chars().count() as u16 + 14 { detail } else { String::new() };
        let name = if e.dir { format!("{}/", e.name) } else { e.path.file_stem().unwrap_or_default().to_string_lossy().into() };
        ui.text(list.x + 2, y, room - detail.chars().count() as u16, &name, main);
        ui.right(list.right() - 2, y, &detail, dim);
        hits.push((rect(list.x, y, list.width, 1), Hit::Entry(row)));
    }
    if shown.len() > b.rows {
        // The position in a long list, on the right edge.
        let (n, len) = (shown.len() as f32, list.height as f32);
        let a = (b.top as f32 / n * len) as u16;
        let k = ((b.rows as f32 / n * len).ceil() as u16).max(1);
        for y in a..(a + k).min(list.height) {
            ui.put(list.right() - 1, list.y + y, "▐", t.dim);
        }
    }

    // The name, the filter, a question or an error.
    let y = r.bottom() - 3;
    let x = r.x + 2;
    let room = w - 4;
    ui.fill(rect(r.x + 1, y, w - 2, 1), t.panel);
    let info = b.info();
    if let Some(p) = &b.replace {
        let name = p.file_name().unwrap_or_default().to_string_lossy();
        ui.text(x, y, room, &format!("{name} exists"), t.rec);
    } else {
        let (head, text, fresh, ext) = match &b.folder {
            Some(f) => ("New folder ", f.as_str(), false, ""),
            None if b.job == Job::Open => ("", b.text.as_str(), false, ""),
            None => ("", b.text.as_str(), b.fresh && b.sel.is_none(), b.job.ext()),
        };
        let x = ui.text(x, y, room, head, t.dim);
        let s = tail(text, (room as usize).saturating_sub(head.len() + ext.len() + 2));
        if fresh {
            ui.fill(rect(x, y, s.chars().count() as u16, 1), t.accent);
        }
        let end = ui.text(x, y, room, &s, if fresh { t.bg } else { t.bright });
        if b.sel.is_none() || b.job == Job::Open || b.folder.is_some() {
            ui.put(end, y, "▏", t.accent);
        }
        if !ext.is_empty() && !text.ends_with(&format!(".{ext}")) {
            ui.text(end + 1, y, 8, &format!(".{ext}"), t.dim);
        }
        let (right, c) = match (&b.error, info) {
            (Some(e), _) => (e.clone(), t.rec),
            (None, Some(i)) if b.folder.is_none() => (i, t.dim),
            _ => (String::new(), t.dim),
        };
        let free = (r.right() - 2).saturating_sub(end + 9);
        if right.chars().count() as u16 <= free || b.error.is_some() {
            ui.right(r.right() - 2, y, &right, c);
        }
    }

    let y = r.bottom() - 1;
    let ok = if b.replace.is_some() { "Replace" } else if b.folder.is_some() { "Create" } else { b.job.verb() };
    let mut end = r.right() - 1;
    for (name, btn, main) in [(ok, Btn::Ok, true), ("Cancel", Btn::Cancel, false)] {
        let bw = name.len() as u16 + 4;
        let q = rect(end - bw, y, bw, 1);
        ui.fill(q, if main { t.accent } else { t.panel });
        ui.text(q.x + 2, y, bw, name, if main { t.bg } else { t.text });
        hits.push((q, Hit::File(btn)));
        end = q.x - 1;
    }
    if b.dir.is_some() && b.folder.is_none() {
        let q = rect(r.x + 1, y, 14, 1);
        ui.fill(q, t.panel);
        ui.text(q.x + 2, y, 12, "New folder", t.text);
        hits.push((q, Hit::File(Btn::NewFolder)));
    }
}
