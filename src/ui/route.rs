//! The routing matrix: tracks and buses in rows, and in columns the master and the buses, followed
//! by the key inputs of effects.

use super::{Ui, header, rect};
use crate::actions::{Act, Pane};
use crate::app::{App, Cell, Chain, Col, Hit};
use crate::ui::theme::Rgb;
use ratatui::layout::Rect;

const NAME: u16 = 15;
const COL: u16 = 11;
/// The width of a key input, for the name of an effect or a track.
const KEY: u16 = 14;

pub fn draw(app: &mut App, ui: &mut Ui, r: Rect) {
    let t = ui.t;
    let focus = app.focus == Pane::Route;
    header(ui, r, focus);
    let color = |app: &App, c: Chain| app.label(c).1.map_or(t.accent, |c| t.tracks[c as usize]);
    let (rows, cols) = (app.rows_of_matrix(), app.cols_of_matrix());
    let keys = cols.iter().any(|c| matches!(c, Col::Key(..)));
    let sel = (app.cell.0.min(rows.len().saturating_sub(1)), app.cell.1.min(cols.len() - 1));

    // The columns in two groups with a gap between them. Those at the left are left out until
    // the selected one can be seen.
    let is_key = |i: usize| matches!(cols[i], Col::Key(..));
    let gap = |i: usize| i > 0 && is_key(i) && !is_key(i - 1);
    let own = |i: usize| if is_key(i) { KEY } else { COL };
    let width = |i: usize, first: usize| own(i) + if i > first && gap(i) { 2 } else { 0 };
    let space = r.width.saturating_sub(NAME);
    let first = (0..sel.1).find(|f| (*f..=sel.1).map(|i| width(i, *f)).sum::<u16>() <= space).unwrap_or(sel.1);
    let mut x = r.x + NAME;
    let mut places: Vec<(usize, u16)> = vec![];
    for i in first..cols.len() {
        let w = width(i, first);
        if x + w > r.right() {
            break;
        }
        places.push((i, x + w - own(i)));
        x += w;
    }

    let top = r.y + if keys { 2 } else { 1 };
    for (i, x) in &places {
        let on = focus && *i == sel.1;
        let (strip, device) = match cols[*i] {
            Col::Bus(b) => (Chain::Bus(b), None),
            Col::Key(c, k) => (c, Some(k)),
            Col::Master => (Chain::Master, None),
        };
        let c = color(app, strip);
        let area = rect(*x, r.y, own(*i), top - r.y);
        let mut y = r.y;
        if let Some(k) = device {
            // The last word is the kind of effect: "Compressor", "Gate", "Filter".
            let name = app.chain(strip)[k].kind.info().name;
            ui.text(*x + 1, y, 1, "◂", t.accent);
            ui.text(*x + 3, y, KEY - 4, name.rsplit(' ').next().unwrap_or(name), if on { t.bright } else { t.text });
            y += 1;
        }
        ui.text(*x + 1, y, area.width - 2, app.label(strip).0, if on { t.bright } else { c });
        if let Some(k) = device {
            app.hits.push((area, Hit::Open(strip, k)));
        } else {
            app.hits.push((area, Hit::Strip(strip)));
        }
    }

    let lines = r.bottom().saturating_sub(top) as usize;
    let skip = (sel.0 + 1).saturating_sub(lines);
    for (row, c) in rows.iter().copied().enumerate().skip(skip).take(lines) {
        let y = top + (row - skip) as u16;
        let here = row == sel.0;
        let c_row = color(app, c);
        let back = if here { t.panel } else { t.bg };
        ui.fill(rect(r.x, y, r.width, 1), back);
        let muted = match c {
            Chain::Track(i) => app.song.tracks[i].mute,
            Chain::Bus(i) => app.song.buses[i].mute,
            Chain::Master => false,
        };
        ui.put(r.x, y, "▌", c_row);
        ui.text(r.x + 2, y, NAME - 3, app.label(c).0, if muted { t.dim } else if here { t.bright } else { t.text });
        app.hits.push((rect(r.x, y, NAME, 1), Hit::Strip(c)));
        for (i, x) in &places {
            let on = here && *i == sel.1;
            let area = rect(*x, y, own(*i), 1);
            if on {
                ui.fill(area, if focus { t.raised.mix(t.accent, 0.2) } else { t.raised });
            }
            cell(ui, area, app.cell_at(c, cols[*i]), c_row, on);
            app.hits.push((area, Hit::Cell(row, *i)));
        }
    }
    let y = top + (rows.len() - skip.min(rows.len())) as u16;
    if y < r.bottom() {
        ui.text(r.x + 2, y, 1, "+", t.dim);
        app.hits.push((rect(r.x, y, NAME, 1), Hit::Act(Act::AddBus)));
    }
}

fn cell(ui: &mut Ui, a: Rect, c: Cell, color: Rgb, on: bool) {
    let t = ui.t;
    match c {
        Cell::Empty => ui.put(a.x + 1, a.y, "·", if on { t.text } else { t.line }),
        Cell::Blocked => {}
        Cell::Output => ui.put(a.x + 1, a.y, "●", color),
        Cell::Key => ui.put(a.x + 1, a.y, "◆", t.accent),
        Cell::Send(v) => {
            ui.rail(rect(a.x + 1, a.y, 5, 1), 0.0, v, color, t.line);
            ui.right(a.right() - 1, a.y, &format!("{:.0}%", v * 100.0), if on { t.bright } else { t.dim });
        }
    }
}
