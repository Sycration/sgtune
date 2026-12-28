//! Drawing. All mouse targets are registered here while the frame is drawn.

mod balls;
mod dance;
mod meters;
mod mixer;
mod browse;
pub mod overlay;
mod roll;
mod route;
mod scope;
pub mod shape;
mod song;
mod sound;
mod spectrum;
pub mod theme;

pub use mixer::{fader_pos, fader_value};

use crate::actions::{Act, Pane};
use crate::app::{App, Hit, Ref, STAMPS};
use crate::music::{GRIDS, MAX_TRACKS, NAMES, SCALES, show_pos};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use theme::{Rgb, THEMES, Theme};

/// The parts of a frame that every drawing function needs.
pub struct Ui<'a> {
    pub buf: &'a mut Buffer,
    pub t: &'static Theme,
}

/// Left blocks in eighths of a cell.
const LEFT: [&str; 9] = [" ", "▏", "▎", "▍", "▌", "▋", "▊", "▉", "█"];
const LOWER: [&str; 9] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];

pub fn rect(x: u16, y: u16, w: u16, h: u16) -> Rect {
    Rect { x, y, width: w, height: h }
}

impl Ui<'_> {
    pub fn fill(&mut self, r: Rect, bg: Rgb) {
        let r = r.intersection(self.buf.area);
        for y in r.top()..r.bottom() {
            for x in r.left()..r.right() {
                self.buf[(x, y)].set_symbol(" ").set_bg(bg.into());
            }
        }
    }

    /// Writes text over the existing background and returns the column after it.
    pub fn text(&mut self, x: u16, y: u16, max: u16, s: &str, fg: Rgb) -> u16 {
        let a = self.buf.area;
        if y >= a.bottom() || x >= a.right() || max == 0 {
            return x;
        }
        let style = ratatui::style::Style::default().fg(fg.into());
        self.buf.set_stringn(x, y, s, max.min(a.right() - x) as usize, style).0
    }

    pub fn right(&mut self, end: u16, y: u16, s: &str, fg: Rgb) {
        let w = s.chars().count() as u16;
        self.text(end.saturating_sub(w), y, w, s, fg);
    }

    pub fn put(&mut self, x: u16, y: u16, s: &str, fg: Rgb) {
        if let Some(c) = self.buf.cell_mut((x, y)) {
            c.set_symbol(s).set_fg(fg.into());
        }
    }

    /// A point that can be dragged. The colour of a filled cell is kept behind it.
    pub fn handle(&mut self, x: u16, y: u16, fg: Rgb) {
        if let Some(c) = self.buf.cell_mut((x, y)) {
            if c.symbol() == "█" {
                c.bg = c.fg;
            }
            c.set_symbol("●").set_fg(fg.into());
        }
    }

    pub fn bg(&self, x: u16, y: u16) -> Rgb {
        match self.buf.cell((x, y)).map(|c| c.bg) {
            Some(ratatui::style::Color::Rgb(r, g, b)) => Rgb(r, g, b),
            _ => self.t.bg,
        }
    }

    pub fn tint(&mut self, x: u16, y: u16, to: Rgb, amount: f32) {
        let bg = self.bg(x, y).mix(to, amount);
        if let Some(c) = self.buf.cell_mut((x, y)) {
            c.set_bg(bg.into());
        }
    }

    /// A thin horizontal slider from `a` to `b`, both 0..1, in steps of half a cell.
    pub fn rail(&mut self, r: Rect, a: f32, b: f32, fg: Rgb, back: Rgb) {
        let total = r.width as f32 * 2.0;
        let (a, b) = ((a.min(b) * total).round() as i32, (a.max(b) * total).round() as i32);
        for i in 0..r.width as i32 {
            let (l, h) = (a <= i * 2 && b > i * 2, a <= i * 2 + 1 && b > i * 2 + 1);
            let (sym, c) = match (l, h) {
                (true, true) => ("━", fg),
                (true, false) => ("╸", fg),
                (false, true) => ("╺", fg),
                _ => ("─", back),
            };
            self.put(r.x + i as u16, r.y, sym, c);
        }
    }

    /// Covers a cell from eighth `s` to `e`. Only spans that touch a cell edge can be exact.
    pub fn span(&mut self, x: u16, y: u16, s: i32, e: i32, fg: Rgb, back: Rgb) {
        let (sym, f, b) = match (s, e) {
            _ if e <= s => (" ", fg, back),
            (0, e) => (LEFT[e as usize], fg, back),
            (s, 8) => (LEFT[s as usize], back, fg),
            (s, e) => (if e - s > 3 { "▌" } else { "▎" }, fg, back),
        };
        if let Some(c) = self.buf.cell_mut((x, y)) {
            c.set_symbol(sym).set_fg(f.into()).set_bg(b.into());
        }
    }

    /// A vertical bar that grows upwards, 0..1.
    pub fn column(&mut self, r: Rect, v: f32, color: impl Fn(f32) -> Rgb, back: Rgb) {
        let total = (v.clamp(0.0, 1.0) * r.height as f32 * 8.0).round() as i32;
        for i in 0..r.height {
            let level = (total - i as i32 * 8).clamp(0, 8) as usize;
            let fg = color((i as f32 + 0.5) / r.height as f32);
            for x in r.left()..r.right() {
                if let Some(c) = self.buf.cell_mut((x, r.bottom() - 1 - i)) {
                    c.set_symbol(LOWER[level]).set_fg(fg.into()).set_bg(back.into());
                }
            }
        }
    }

    pub fn meter_color(&self, at: f32) -> Rgb {
        if at > 0.92 { self.t.rec } else if at > 0.75 { self.t.warm } else { self.t.play }
    }
}

/// A peak level to a 0..1 meter position over a 48 dB range.
pub fn meter(v: f32) -> f32 {
    (1.0 + 20.0 * v.max(1e-6).log10() / 48.0).clamp(0.0, 1.0)
}

/// Braille dots: two columns and four rows per cell.
pub struct Dots {
    r: Rect,
    bits: Vec<u8>,
}

impl Dots {
    pub fn new(r: Rect) -> Self {
        Self { r, bits: vec![0; r.width as usize * r.height as usize] }
    }
    pub fn w(&self) -> i32 {
        self.r.width as i32 * 2
    }
    pub fn h(&self) -> i32 {
        self.r.height as i32 * 4
    }
    pub fn set(&mut self, x: i32, y: i32) {
        if x < 0 || y < 0 || x >= self.w() || y >= self.h() {
            return;
        }
        let bit = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]][y as usize % 4][x as usize % 2];
        self.bits[(y / 4 * self.r.width as i32 + x / 2) as usize] |= bit;
    }
    pub fn vline(&mut self, x: i32, a: i32, b: i32) {
        (a.min(b)..=a.max(b)).for_each(|y| self.set(x, y));
    }
    /// Connects one value per column, each -1..1 with positive values up.
    pub fn curve(&mut self, v: &[f32]) {
        let h = self.h() as f32 - 1.0;
        let y = |v: f32| ((0.5 - v.clamp(-1.0, 1.0) * 0.5) * h).round() as i32;
        let mut last = v.first().map_or(0, |v| y(*v));
        for (x, v) in v.iter().enumerate() {
            let now = y(*v);
            self.vline(x as i32, now, if now == last { now } else { last + (now - last).signum() });
            last = now;
        }
    }
    pub fn draw(&self, ui: &mut Ui, color: impl Fn(u16, u16) -> Rgb) {
        for (i, b) in self.bits.iter().enumerate().filter(|b| *b.1 != 0) {
            let (x, y) = (i as u16 % self.r.width, i as u16 / self.r.width);
            let ch = char::from_u32(0x2800 + *b as u32).unwrap_or(' ');
            let mut s = [0; 4];
            ui.put(self.r.x + x, self.r.y + y, ch.encode_utf8(&mut s), color(x, y));
        }
    }
}

pub fn draw(app: &mut App, buf: &mut Buffer) {
    app.live.update(&app.audio.link.shared, app.watch);
    app.watch = 0;
    panes(app, buf);
    // This is set once per frame, since the recording is started again by each change.
    app.audio.link.shared.watch(app.watch);
}

fn panes(app: &mut App, buf: &mut Buffer) {
    let area = buf.area;
    let t = &THEMES[app.theme];
    let mut ui = Ui { buf, t };
    app.hits.clear();
    app.handles.clear();
    ui.fill(area, t.bg);
    if area.width < 40 || area.height < 12 {
        ui.text(0, 0, area.width, "40x12 cells are needed", t.text);
        return;
    }
    transport(app, &mut ui, rect(0, 0, area.width, 2));

    let body = rect(0, 2, area.width, area.height - 2);
    let n = app.song.tracks.len() as u16;
    let solo = app.zoom || body.height < 22;
    let (top, low) = if solo {
        if app.focus == Pane::Song { (Some(body), None) } else { (None, Some(body)) }
    } else {
        // Track rows are as tall as they can be within a bit under half of the height.
        let max = body.height * 9 / 20;
        let rows = (2..=4).rev().find(|h| n * h + 2 <= max).unwrap_or(2);
        let want = (n * rows + 2).min(max).max(6);
        (Some(rect(0, 2, body.width, want)), Some(rect(0, 2 + want, body.width, body.height - want)))
    };
    if let Some(r) = top {
        app.hits.push((r, Hit::Pane(Pane::Song)));
        song::draw(app, &mut ui, r);
    }
    if let Some(r) = low {
        app.hits.push((r, Hit::Pane(app.lower)));
        match app.lower {
            Pane::Mix => mixer::draw(app, &mut ui, r),
            Pane::Route => route::draw(app, &mut ui, r),
            Pane::Sound => sound::draw(app, &mut ui, r),
            _ => roll::draw(app, &mut ui, r),
        }
    }
    overlay::draw(app, &mut ui);
}

/// Two rows: buttons, position and key data on the left, output display on the right.
fn transport(app: &mut App, ui: &mut Ui, r: Rect) {
    let t = ui.t;
    ui.fill(r, t.panel);
    let playing = app.playing();
    let pos = if playing { app.heard() } else { app.from as f64 };
    let beat = playing && (pos.rem_euclid(480.0)) < 120.0;
    let mut x = 1;
    let on = |b: bool, c: Rgb| if b { c } else { t.dim };
    let buttons = [
        (if playing { "■" } else { "►" }, on(playing, t.play), Act::Play),
        ("●", on(app.rec, if playing && !beat { t.rec.mix(t.panel, 0.4) } else { t.rec }), Act::Rec),
        ("∞", on(app.song.loop_on, t.accent), Act::Loop),
        ("♪", on(app.click, t.accent), Act::Click),
    ];
    for (s, c, a) in buttons {
        ui.text(x + 1, 0, 1, s, c);
        app.hits.push((rect(x, 0, 3, 1), Hit::Act(a)));
        x += 3;
    }
    x += 1;
    let shown = show_pos(pos.floor() as i64, app.song.beats);
    ui.text(x, 0, 9, &shown, if pos < 0.0 { t.rec } else { t.bright });
    x += 10;
    let field = |ui: &mut Ui, app: &mut App, x: &mut u16, s: String, c: Rgb, a: Act| {
        let w = s.chars().count() as u16;
        ui.text(*x, 0, w, &s, c);
        app.hits.push((rect(*x, 0, w, 1), Hit::Act(a)));
        *x += w + 2;
    };
    let bpm = format!("{} bpm", app.song.bpm);
    field(ui, app, &mut x, bpm, if beat { t.bright } else { t.text }, Act::Tempo);
    let s = &app.song;
    // The space is part of the key, so that there is more to click on.
    let root = format!("{} ", NAMES[s.root as usize]);
    let scale = SCALES[s.scale as usize].0.to_string();
    let meter_text = format!("{}/4", s.beats);
    let swing = (s.swing > 0.0).then(|| format!("~{:.0}%", s.swing * 100.0));
    field(ui, app, &mut x, meter_text, t.text, Act::Meter);
    field(ui, app, &mut x, root, t.text, Act::Root);
    x -= 2;
    field(ui, app, &mut x, scale, t.text, Act::Scale);
    if let Some(s) = swing {
        field(ui, app, &mut x, s, t.text, Act::Swing);
    }

    let mut tx = 1;
    for (p, name) in [(Pane::Song, "Song"), (Pane::Roll, "Notes"), (Pane::Sound, "Sound"), (Pane::Mix, "Mix"), (Pane::Route, "Route")] {
        let w = name.len() as u16 + 2;
        let active = app.focus == p;
        if active {
            ui.fill(rect(tx, 1, w, 1), t.accent);
        }
        ui.text(tx + 1, 1, w, name, if active { t.bg } else { t.dim });
        app.hits.push((rect(tx, 1, w, 1), Hit::Act(Act::Goto(p))));
        tx += w;
    }
    tx += 2;
    let file = app.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().to_string());
    if file.is_some() || app.dirty {
        let s = format!("{}{}", file.unwrap_or("untitled".into()), if app.dirty { "*" } else { "" });
        tx = ui.text(tx, 1, 24, &s, t.dim) + 2;
    }
    if app.keys {
        tx = {
            let s = if app.octave == 0 { "♫".to_string() } else { format!("♫ {:+}", app.octave) };
            ui.text(tx, 1, 20, &s, t.accent) + 2
        };
    }
    if app.lower == Pane::Roll {
        let r = &app.roll;
        let s = format!("{}  {}{}", GRIDS[r.grid].0, STAMPS[r.stamp].0, if r.draw { "  draw" } else { "" });
        tx = ui.text(tx, 1, 20, &s, t.text) + 2;
    }
    let left = x.max(tx);

    // Output meters and oscilloscope.
    let end = r.right() - 1;
    let mw = 14.min(end.saturating_sub(left + 2));
    if mw >= 6 {
        for ch in 0..2 {
            let v = meter(app.peaks[MAX_TRACKS + ch as usize]);
            let mr = rect(end - mw, ch, mw, 1);
            for i in 0..mw {
                let at = (i as f32 + 0.5) / mw as f32;
                ui.put(mr.x + i, ch, "━", if at < v { ui.meter_color(at) } else { t.raised });
            }
        }
    }
    let sw = 32.min(end.saturating_sub(left + mw + 4));
    if sw >= 8 {
        let r = rect(end - mw - 2 - sw, 0, sw, 2);
        let mut d = Dots::new(r);
        let x = app.audio.link.shared.scope(2048);
        // The trace is started at a rising zero crossing, which keeps it steady.
        let need = d.w() as usize * 10;
        let start = (1..x.len() - need).find(|i| x[i - 1] < 0.0 && x[*i] >= 0.0).unwrap_or(0);
        let mut v: Vec<f32> = (0..d.w() as usize).map(|i| x[start + i * 10]).collect();
        fill_height(&mut v, &mut app.scope_top);
        d.curve(&v);
        let c = if app.audio.problem.is_some() { t.rec } else { t.accent };
        d.draw(ui, |_, _| c);
    }
}

/// Scales a trace to the full height, since there are only eight dots. `top` is the highest recent
/// value. It falls slowly, so that the scale is steady. Below -40 dB, the trace becomes flat.
fn fill_height(trace: &mut [f32], top: &mut f32) {
    let peak = trace.iter().fold(0.01f32, |a, v| a.max(v.abs()));
    *top = peak.max(*top * 0.97);
    trace.iter_mut().for_each(|v| *v /= *top);
}

#[test]
fn quiet_traces_fill_the_height() {
    let mut top = 0.0;
    let mut quiet = [0.05, -0.05, 0.0];
    fill_height(&mut quiet, &mut top);
    assert_eq!(quiet, [1.0, -1.0, 0.0]);
    let mut silent = [1e-5; 3];
    (0..200).for_each(|_| fill_height(&mut [0.0; 3], &mut top));
    fill_height(&mut silent, &mut top);
    assert!(silent[0] < 0.01);
}

/// One parameter as a slider row: name, bar, value.
///
/// `label` is shown in place of the name.
pub fn slider(app: &mut App, ui: &mut Ui, r: Rect, p: Ref, label: Option<&str>, color: Rgb, name_w: u16) {
    let t = ui.t;
    let d = app.def(p);
    let v = app.get(p);
    let on = app.focused() == Some(p);
    if on {
        ui.fill(r, t.raised);
    }
    ui.text(r.x, r.y, name_w, label.unwrap_or(d.name), if on { t.bright } else { t.text });
    let val_w = match d.curve {
        crate::params::Curve::Choice(items) => {
            let longest = items.iter().map(|i| i.chars().count()).max().unwrap_or(0) as u16 + 1;
            let room = r.width.saturating_sub(name_w);
            // At least one cell per choice is kept for the rail. A longer list has an ordinary rail.
            if items.len() as u16 + 7 > room { longest.min(room / 2) } else { longest.min(room - items.len() as u16).max(7) }
        }
        _ => 7,
    };
    let bar = rect(r.x + name_w, r.y, r.width.saturating_sub(name_w + val_w), 1);
    let n = d.norm(v);
    let c = if on { color.mix(t.bright, 0.25) } else { color };
    let from = if d.bipolar() { 0.5 } else { 0.0 };
    if let crate::params::Curve::Choice(items) = d.curve
        && items.len() as u16 <= bar.width
    {
        // The choices are shown as positions on a rail.
        let k = items.len() as u16;
        let w = (bar.width / k).max(1);
        for i in 0..k.min(bar.width) {
            let sel = i == v as u16;
            for j in 0..w.saturating_sub(1).max(1) {
                ui.put(bar.x + i * w + j, r.y, "━", if sel { c } else { t.line });
            }
        }
        let s = d.show(v);
        ui.right(r.right(), r.y, &s, if on { t.bright } else { t.text });
    } else {
        ui.rail(bar, from, n, c, t.line);
        if d.bipolar() {
            ui.put(bar.x + bar.width / 2, r.y, "┿", if (n - 0.5).abs() < 0.03 { c } else { t.dim });
        }
        let s: String = d.show(v).chars().take(val_w as usize).collect();
        ui.right(r.right(), r.y, &s, if on { t.bright } else { t.dim });
    }
    app.hits.push((r, Hit::Param(p, bar, false)));
}

/// The header line of a pane. The accent colour marks the pane that receives keys.
pub fn header(ui: &mut Ui, r: Rect, focused: bool) {
    let t = ui.t;
    ui.fill(rect(r.x, r.y, r.width, 1), if focused { t.raised.mix(t.accent, 0.14) } else { t.panel });
}
