//! The sound pane: the device chain of a track or of the master, graphs of the selected device,
//! drum pads, and parameter cards.

use super::{Dots, Rgb, Ui, balls, header, meters, rect, scope, shape, slider, spectrum as analyzer};
use crate::actions::{Act, Pane};
use crate::app::{App, Chain, Device, Drag, HandleAt, Hit, Ref, Row};
use crate::dsp::{pitch_hz, sin1, spectrum};
use crate::fx::{Ctx, FxKind, Slot};
use crate::graph::{Look, View};
use crate::midi::{self, MidiKind};
use crate::music::{Note, PPQ};
use crate::synth::{Kind, MAX_BLOCK, Patch, render_note};
use ratatui::layout::Rect;
use std::cell::RefCell;
use std::collections::HashMap;

const SR: f32 = 48000.0;
const SECS: f32 = 1.6;

struct Graphs {
    key: (&'static str, Vec<f32>, u8, f32),
    /// A short piece of the waveform.
    wave: Vec<f32>,
    /// The signal for the loudness graph.
    audio: Vec<f32>,
    /// Magnitudes from 0 Hz to half of the sample rate; 1 is the top of the graph.
    spectrum: Vec<f32>,
}

thread_local! {
    static GRAPHS: RefCell<Option<Graphs>> = const { RefCell::new(None) };
}

fn mono(l: &[f32], r: &[f32]) -> Vec<f32> {
    l.iter().zip(r).map(|(a, b)| (a + b) * 0.5).collect()
}

fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.02, |a, b| a.max(b.abs()))
}

/// A note of an instrument: two periods, or the first 30 ms of a drum.
fn synth_graphs(patch: &Patch, pitch: u8) -> (Vec<f32>, Vec<f32>, Vec<f32>) {
    let (l, r) = render_note(patch, SR, pitch, SECS * 0.6, SECS);
    let mut audio = mono(&l, &r);
    let drums = patch.kind.is_drums();
    if drums {
        audio.truncate((SR * 0.8) as usize);
    }
    let (from, span) = if drums {
        (0, SR * 0.03)
    } else {
        let from = (4800..9600).find(|i| audio[i - 1] < 0.0 && audio[*i] >= 0.0).unwrap_or(4800);
        (from, 2.0 * SR / pitch_hz(pitch as f32))
    };
    let wave = audio[from..(from + span as usize + 1).min(audio.len())].to_vec();
    let at = if drums { 0 } else { 4800 };
    let top = peak(&audio);
    let spectrum = spectrum(&audio[at..at + 8192]).into_iter().map(|m| m / top).collect();
    (wave, audio, spectrum)
}

/// The response of an effect to a sine, to a short burst, and to an impulse.
fn fx_graphs(slot: &Slot, bpm: f32) -> (Vec<f32>, Vec<f32>, Vec<f32>) {
    let run = |n: usize, f: &dyn Fn(usize) -> f32| {
        let mut l: Vec<f32> = (0..n).map(f).collect();
        let mut r = l.clone();
        let mut e = slot.build(SR);
        let ctx = Ctx::new(bpm);
        l.chunks_mut(MAX_BLOCK).zip(r.chunks_mut(MAX_BLOCK)).for_each(|(l, r)| e.process(l, r, &ctx));
        mono(&l, &r)
    };
    let sine = run(9600 + 961, &|i| sin1(i as f32 / 480.0) * 0.4);
    let burst = run((SR * SECS) as usize, &|i| sin1(i as f32 / 80.0) * 0.5 * (-(i as f32) / 1200.0).exp());
    // The impulse is at the middle of the analysis window, where the window is 1. The factor
    // places an unchanged signal 18 dB below the top.
    let impulse = run(8192, &|i| if i == 4096 { 0.5 } else { 0.0 });
    let response = spectrum(&impulse).into_iter().map(|m| m * 4096.0 * 0.125).collect();
    (sine[9600..].to_vec(), burst, response)
}

/// The graphs show real output and are made again whenever the device has changed.
fn with_graphs(app: &App, d: Device, f: impl FnOnce(&Graphs)) {
    let (_, _, name, values) = app.device_info(d);
    let (pitch, bpm) = match d {
        Device::Synth(t) if app.song.tracks[t].patch.kind.is_drums() => (app.roll.pitch, 0.0),
        Device::Synth(t) => (app.song.tracks[t].patch.kind.info().home, 0.0),
        Device::Midi(..) | Device::Fx(..) => (0, app.song.bpm),
    };
    let key = (name, values.clone(), pitch, bpm);
    GRAPHS.with_borrow_mut(|g| {
        if g.as_ref().is_none_or(|g| g.key != key) {
            let (wave, audio, spectrum) = match d {
                // The notes are shown instead, see `notes`.
                Device::Midi(..) => return,
                Device::Synth(t) => synth_graphs(&app.song.tracks[t].patch, pitch),
                Device::Fx(c, k) => fx_graphs(&app.chain(c)[k], bpm),
            };
            *g = Some(Graphs { key, wave, audio, spectrum });
        }
        f(g.as_ref().expect("the graphs were just made"));
    });
}

pub fn draw(app: &mut App, ui: &mut Ui, r: Rect) {
    let t = ui.t;
    header(ui, r, app.focus == Pane::Sound);
    let here = app.here();
    let color = match here {
        Chain::Track(_) if app.tr().is_none() => t.accent,
        _ => app.label(here).1.map_or(t.accent, |c| t.tracks[c as usize]),
    };
    chain(app, ui, r, color);
    let Some(device) = app.current() else { return };
    let mut y = r.y + 1;
    match device {
        Device::Synth(t) => {
            let track = &app.song.tracks[t];
            app.watch = track.id;
            app.live.pad = track.patch.kind.info().pads.iter().position(|p| p.pitch == app.roll.pitch).unwrap_or(0);
        }
        Device::Fx(c, k) => {
            let slot = &app.chain(c)[k];
            (app.watch, app.live.keyed) = (slot.id, !slot.keys.is_empty());
        }
        Device::Midi(..) => {}
    }

    app.align_param();
    let paged = app.pad_page().is_some();
    if let (true, Device::Synth(t)) = (paged && r.width >= 100 && r.height >= 20, device) {
        // The pads, the sound of the selected one and the settings of the kit are on the left.
        let kind = app.song.tracks[t].patch.kind;
        let left = rect(r.x + 1, y, 36, r.bottom() - y);
        let defs = kind.info().params;
        let (own, kit): (Vec<Row>, Vec<Row>) =
            app.rows_shown().into_iter().partition(|r| kind.info().pad_of(defs[r.param].group).is_some());
        let groups = kit.chunk_by(|a, b| a.group == b.group).count();
        let kit_h = (kit.len() + groups * 2).saturating_sub(1) as u16;
        let cell = if left.height >= 13 + kit_h { 3 } else { 2 };
        pad_grid(app, ui, rect(left.x, left.y, left.width, cell * 4), color, t);
        let y = left.y + cell * 4 + 1;
        let space = left.bottom().saturating_sub(y + kit_h + 1);
        let y = if space >= 3 {
            let area = rect(left.x, y, left.width - 1, space.min(7));
            with_graphs(app, device, |g| loudness(ui, g, area, color));
            area.bottom() + 1
        } else {
            y
        };
        cards(app, ui, rect(left.x - 1, y, left.width + 1, left.bottom().saturating_sub(y)), color, device, &kit);
        cards(app, ui, rect(left.right() + 1, left.y, r.right() - left.right() - 1, left.height), color, device, &own);
        return;
    }

    let pads = match device {
        Device::Synth(t) => app.song.tracks[t].patch.kind.info().pads,
        Device::Midi(..) | Device::Fx(..) => &[],
    };
    if !pads.is_empty() {
        let w = (r.width / pads.len() as u16).clamp(5, 12);
        let sel = pads.iter().position(|p| p.pitch == app.roll.pitch).unwrap_or(0) as u16;
        // The pads are scrolled when the pane is narrow.
        let first = (sel + 1).saturating_sub(r.width / w) as usize;
        for (i, p) in pads.iter().skip(first).enumerate() {
            let px = r.x + i as u16 * w;
            if px + w > r.right() {
                break;
            }
            let on = lit(app, p.pitch);
            let sel = app.roll.pitch == p.pitch;
            let bg = if on { color } else if sel { t.raised.mix(color, 0.3) } else { t.raised };
            ui.fill(rect(px, y, w - 1, 1), bg);
            ui.text(px + 1, y, w - 2, p.name, if on { t.bg } else { t.text });
            app.hits.push((rect(px, y, w - 1, 1), Hit::Pad(p.pitch)));
        }
        y += 2;
    }

    if let Some((tabs, now)) = app.tabs() {
        let mut x = r.x + 1;
        // The pages of the modulation sources have a row of their own.
        let source = |name: &str| app.mods().is_some_and(|(_, m)| m.sources.iter().any(|s| s.name == name));
        let own: Vec<usize> = (0..tabs.len()).filter(|i| !source(tabs[*i].0)).collect();
        for i in own {
            let name = tabs[i].0;
            let w = name.len() as u16 + 2;
            if x + w > r.right() {
                break;
            }
            ui.fill(rect(x, y, w, 1), if i == now { color } else { t.raised });
            ui.text(x + 1, y, w - 1, name, if i == now { t.bg } else { t.text });
            app.hits.push((rect(x, y, w, 1), Hit::Tab(i)));
            x += w + 1;
        }
        y += 1;
        if app.mods().is_some() {
            y += shape::sources(app, ui, rect(r.x, y, r.width, r.bottom().saturating_sub(y).min(2)), color);
        }
        y += 1;
    }

    let list = app.rows_shown();
    let space = r.bottom().saturating_sub(y);
    if app.shape().is_some() {
        // The curve is as high as possible while all rows fit below it.
        let cols = (r.width / 27).max(1) as usize;
        let fits = |h: &u16| flow(&list, space.saturating_sub(h + 1).max(2), &|_| 0).last().is_none_or(|c| c.0 < cols);
        let most = if list.is_empty() { space } else { space.saturating_sub(5).min(20) };
        let h = (4..=most).rev().find(fits).unwrap_or(4);
        if h <= space && r.width > 12 {
            shape::draw(app, ui, rect(r.x + 1, y, r.width - 2, h), color);
            y += h + 1;
        }
        return cards(app, ui, rect(r.x, y, r.width, r.bottom().saturating_sub(y)), color, device, &list);
    }
    if let Device::Fx(c, k) = device
        && let FxKind::Scope | FxKind::Spectrum = app.chain(c)[k].kind
    {
        // One row is for the names of the groups and four are for their parameters.
        let h = space.saturating_sub(6).max(space / 2);
        let slot = app.chain(c)[k].clone();
        if h >= 3 && r.width > 12 {
            let draw = if slot.kind == FxKind::Scope { scope::draw } else { analyzer::draw };
            draw(app, ui, rect(r.x + 1, y, r.width - 2, h), color, slot.id, &slot.values);
            y += h + 1;
        }
        return cards(app, ui, rect(r.x, y, r.width, r.bottom().saturating_sub(y)), color, device, &list);
    }
    if let Device::Midi(track, k) = device
        && app.song.tracks[track].midi[k].kind == MidiKind::BouncingBalls
    {
        // One row is for the names of the groups and four are for their parameters.
        let h = space.saturating_sub(6).max(space / 2);
        if h >= 3 && r.width > 12 {
            balls::draw(app, ui, rect(r.x + 1, y, r.width - 2, h), color, track, k);
            y += h + 1;
        }
        return cards(app, ui, rect(r.x, y, r.width, r.bottom().saturating_sub(y)), color, device, &list);
    }
    let wide = app.device_graphs(device).iter().filter(|g| g.group.is_empty()).count() as u16;
    let mut r = r;
    if let Device::Fx(c, k) = device
        && let n @ 1.. = app.chain(c)[k].kind.info().reductions
        && space >= 7
    {
        // The meters must not take the place of a slider or of the curve.
        let shown = |w: u16| {
            let fits = flow(&list, space, &|_| 0).last().is_some_and(|c| c.0 < (w / 27) as usize);
            fits && (wide == 0) | (top_height(app, device, &list, w, space, true) > 0 || top_height(app, device, &list, r.width, space, true) == 0)
        };
        let small = [false, true].into_iter().find(|s| r.width > meters::width(n, *s) + 2 && shown(r.width - meters::width(n, *s) - 2));
        if let Some(small) = small {
            let w = meters::width(n, small);
            let a = rect(r.right() - w - 1, y, w, space);
            meters::draw(ui, a, color, &app.live, n, small);
            app.hits.push((a, Hit::Meters));
            r.width -= w + 2;
        }
    }
    let top = if paged { 0 } else { top_height(app, device, &list, r.width, space, wide > 0) };
    if top > 0 {
        // The graphs of the whole device, followed by pictures of the sound as far as they fit.
        // A graph is twice as wide as a picture.
        let dynamics = matches!(device, Device::Fx(c, k) if app.chain(c)[k].kind.info().reductions > 0);
        let pictures = if dynamics {
            // There is one wide graph instead.
            if r.width >= 40 { wide * 2 } else { 0 }
        } else if wide == 0 { 3 } else { (r.width / 24).saturating_sub(wide * 2).min(3) };
        let units = wide * 2 + pictures;
        let edge = |i: u16| r.x + 1 + (i as u32 * (r.width - 1) as u32 / units as u32) as u16;
        let area = |i: u16, n: u16| rect(edge(i), y, edge(i + n) - edge(i) - 1, top);
        if wide > 0 {
            // Graphs of the whole device have all parameters, including those that are not shown.
            let defs = app.device_info(device).0;
            let all: Vec<Row> = (0..defs.len()).map(|param| Row { param, group: defs[param].group, link: None }).collect();
            shapes(app, ui, area(0, wide * 2), color, device, "", &all);
        }
        if let (Device::Midi(t, k), 1..) = (device, pictures) {
            notes(app, ui, area(wide * 2, pictures), color, t, k);
        }
        if !dynamics {
            with_graphs(app, device, |g| (0..pictures).for_each(|i| picture(ui, g, area(wide * 2 + i, 1), color, i)));
        } else if pictures > 0 {
            meters::history(ui, area(wide * 2, pictures), color, &app.live);
        }
        y += top + 1;
    }
    cards(app, ui, rect(r.x, y, r.width, r.bottom().saturating_sub(y)), color, device, &list);
}

/// The first bars of the current clip, or a chord if it is empty, before and after a MIDI effect.
fn notes(app: &App, ui: &mut Ui, a: Rect, color: Rgb, track: usize, k: usize) {
    let t = ui.t;
    ui.fill(a, t.panel);
    let ctx = midi::Ctx::of(&app.song, &app.song.tracks[track]);
    let clip = app.clip().filter(|c| c.notes.iter().any(|n| n.start < c.len));
    let len = clip.map_or(app.song.bar(), |c| c.len.min(app.song.bar() * 2));
    let start = clip.map_or(0, |c| c.start);
    let input: Vec<Note> = match clip {
        Some(c) => {
            let own = c.notes.iter().filter(|n| n.start < len);
            own.map(|n| Note { start: start + n.start, len: n.len.min(len - n.start), ..n.clone() }).collect()
        }
        None => {
            let root = ctx.key.degree(60, 0).unwrap_or(60);
            [0, 2, 4].iter().filter_map(|d| ctx.key.degree(root, *d)).map(|p| Note::new(0, PPQ * 2, p, 100)).collect()
        }
    };
    let slots = &app.song.tracks[track].midi;
    let mut before = midi::run(&slots[..k], input, &ctx);
    midi::tidy(&mut before);
    let after = slots[k].apply(&before, &ctx);
    let seen = || before.iter().chain(&after).filter(|n| n.start < start + len);
    let (Some(low), Some(high)) = (seen().map(|n| n.pitch).min(), seen().map(|n| n.pitch).max()) else { return };
    for (list, c) in [(&before, t.dim.mix(t.panel, 0.4)), (&after, color)] {
        let mut d = Dots::new(a);
        let (w, h) = (d.w() as i64, d.h());
        let rows = (high - low) as i32 + 1;
        let thick = ((h - 2) / rows).clamp(1, 3);
        for n in list.iter() {
            let x = |t: i64| ((t - start) * w / len) as i32;
            let y = 1 + (high as i32 - n.pitch as i32) * (h - 2 - thick) / (rows - 1).max(1);
            // A gap of a dot is left between notes.
            for x in x(n.start)..=(x(n.end()) - 2).max(x(n.start)) {
                d.vline(x, y, y + thick - 1);
            }
        }
        d.draw(ui, |_, _| c);
    }
}

/// The height of the graphs above the sliders, such that all sliders can still be shown, and
/// the graphs of the groups as well if possible.
fn top_height(app: &App, device: Device, list: &[Row], width: u16, space: u16, wide: bool) -> u16 {
    let cols = (width / 27).max(1) as usize;
    let grouped = app.device_graphs(device).iter().any(|g| !g.group.is_empty());
    let mut best = (0, 0);
    for top in (0..=if wide { 14 } else { 7 }).filter(|t| *t == 0 || *t >= 3) {
        let below = space.saturating_sub(if top > 0 { top + 1 } else { 0 });
        for g in (0..=8).filter(|g| *g == 0 || *g >= 3 && grouped) {
            let extra = |group| if drawn(app, device, list, group) { g } else { 0 };
            let places = flow(list, below, &extra);
            // A graph is not shown when its group would be continued in another column by it.
            let split = |p: &[(usize, u16, Option<Row>, &str)]| p.iter().any(|i| i.1 == 0 && i.2.is_some());
            let whole = g == 0 || !split(&places) || split(&flow(list, below, &|_| 0));
            let fits = below > 1 && whole && places.last().is_some_and(|c| c.0 < cols);
            // Both kinds should be shown, and graphs of the device are preferred to pictures.
            let score = top.min(8) * if wide { 3 } else { 1 } + top.saturating_sub(8) + g.min(6) * 3 + if top > 0 && wide { 12 } else { 0 } + if g > 0 { 8 } else { 0 };
            if fits && score > best.0 {
                best = (score, top);
            }
        }
    }
    best.1
}

/// Whether a group in the list has graphs of its own. A heading can also be above connections only.
fn drawn(app: &App, device: Device, list: &[Row], group: &'static str) -> bool {
    if !list.iter().any(|r| r.group == group && r.link.is_none()) {
        return false;
    }
    let name = group_name(app, device, group);
    app.device_graphs(device).iter().any(|g| g.group == name)
}

/// The name of a group, without that of its drum pad.
fn group_name(app: &App, device: Device, group: &'static str) -> &'static str {
    match device {
        Device::Synth(t) => app.song.tracks[t].patch.kind.info().group_name(group),
        Device::Midi(..) | Device::Fx(..) => group,
    }
}

/// Whether a pad is lit, because it is played by hand or by the song.
fn lit(app: &App, pitch: u8) -> bool {
    app.held.iter().any(|h| h.pitch == pitch) || sounding(app, pitch)
}

/// The peaks of the first 0.4 s of a pad, at 400 per second.
type Peaks = Vec<f32>;

thread_local! {
    /// The values from which each picture was made, and the picture.
    static PADS: RefCell<HashMap<(Kind, u8), (Vec<f32>, Peaks)>> = RefCell::default();
}

/// The pads in rows of four from the bottom, each with a picture of its sound.
fn pad_grid(app: &mut App, ui: &mut Ui, r: Rect, color: Rgb, track: usize) {
    let t = ui.t;
    let patch = &app.song.tracks[track].patch;
    let info = patch.kind.info();
    let (w, h) = (r.width / 4, r.height / 4);
    for (i, p) in info.pads.iter().enumerate().take(16) {
        let (col, row) = (i as u16 % 4, 3 - i as u16 / 4);
        let cell = rect(r.x + col * w, r.y + row * h, w - 1, h);
        let (on, sel) = (lit(app, p.pitch), app.roll.pitch == p.pitch);
        let back = if on { t.panel.mix(color, 0.45) } else { t.panel };
        ui.fill(cell, back);
        ui.fill(rect(cell.x, cell.y, cell.width, 1), if sel { color } else { t.raised });
        ui.text(cell.x + 1, cell.y, cell.width - 1, p.name, if sel { t.bg } else { t.text });
        let own = info.page(p.pitch).map_or(&[][..], |g| &patch.values[g]);
        PADS.with_borrow_mut(|all| {
            let (key, peaks) = all.entry((patch.kind, p.pitch)).or_default();
            if key != own {
                // The settings of the kit do not matter for such a small picture.
                *key = own.to_vec();
                let (l, r) = render_note(patch, SR, p.pitch, 0.1, 0.4);
                *peaks = mono(&l, &r).chunks(120).map(|c| c.iter().fold(0.0, |a: f32, b| a.max(b.abs()))).collect();
            }
            let mut d = Dots::new(rect(cell.x, cell.y + 1, cell.width, h - 1));
            let (n, mid) = (d.w() as usize, d.h() / 2);
            let top = peak(peaks);
            for (x, c) in peaks.chunks((peaks.len() / n).max(1)).take(n).enumerate() {
                let a = ((c.iter().fold(0.0f32, |a, b| a.max(*b)) / top).sqrt() * mid as f32) as i32;
                if a > 0 {
                    d.vline(x as i32, mid - a, mid + a - 1);
                }
            }
            d.draw(ui, |_, _| if sel || on { color } else { color.mix(back, 0.45) });
        });
        app.hits.push((cell, Hit::Pad(p.pitch)));
    }
}

/// The graphs of a group with their handles, side by side. The group `""` is the whole device.
fn shapes(app: &mut App, ui: &mut Ui, r: Rect, color: Rgb, device: Device, group: &'static str, list: &[Row]) {
    let t = ui.t;
    let (defs, _, _, values) = app.device_info(device);
    let whole = group.is_empty();
    let own = |r: &&Row| r.link.is_none() && (whole || r.group == group);
    let Some(from) = list.iter().find(own).map(|r| r.param) else { return };
    let to = from + list.iter().filter(own).count();
    let values = values[from..to].to_vec();
    let v = View { defs: &defs[from..to], v: &values, whole };
    let find = |name: Option<&str>| name.and_then(|n| v.find(n)).map(|i| App::device_ref(device, from + i));
    let name = group_name(app, device, group);
    let graphs = || app.device_graphs(device).iter().filter(|g| g.group == name);
    let w = (r.width + 1) / graphs().count().max(1) as u16;
    let mut handles = vec![];
    for (k, g) in graphs().enumerate() {
        let a = rect(r.x + k as u16 * w, r.y, w - 1, r.height);
        ui.fill(a, t.panel);
        let mut d = Dots::new(a);
        let (n, h) = (d.w(), d.h());
        let dot = |y: f32| ((1.0 - y.clamp(0.0, 1.0)) * (h - 1) as f32).round() as i32;
        let at = |x: i32| (g.curve)(&v, x as f32 / (n - 1) as f32);
        match g.look {
            Look::Line => d.curve(&(0..n).map(|x| at(x) * 2.0 - 1.0).collect::<Vec<_>>()),
            Look::Area => (0..n).filter(|x| at(*x) > 0.0).for_each(|x| d.vline(x, dot(at(x)), h - 1)),
            Look::Mirror => (0..n).filter(|x| at(*x) > 0.5).for_each(|x| d.vline(x, dot(at(x)), dot(1.0 - at(x)))),
            Look::Wave => (0..n).for_each(|x| d.vline(x, h / 2, dot(at(x)))),
            Look::Bars(_) => {}
        }
        d.draw(ui, |_, _| if g.look == Look::Line { color } else { color.mix(t.panel, 0.2) });
        if let Look::Bars(n) = g.look {
            let edge = |i: u16| a.x + (i as u32 * a.width as u32 / n as u32) as u16;
            for i in 0..n {
                let (x, end) = (edge(i), edge(i + 1));
                let w = (end - x).saturating_sub(if a.width >= n * 2 { 1 } else { 0 });
                let y = (g.curve)(&v, (i as f32 + 0.5) / n as f32).clamp(0.0, 1.0);
                ui.column(rect(x, a.y, w, a.height), y, |_| color.mix(t.panel, 0.2), t.panel);
            }
        }
        // Where the curve is active, the part between it and the curve of an unchanged signal is
        // filled.
        if let Some(act) = g.act
            && let Some((from, to)) = (act.span)(&v, &app.live)
        {
            let mut d = Dots::new(a);
            for x in 0..n {
                let part = x as f32 / (n - 1) as f32;
                let (y, rest) = (at(x), (act.rest)(&v, part));
                // A difference below the height of a dot is still shown by the colour.
                if (from..=to).contains(&part) && (y - rest).abs() > 0.004 {
                    d.vline(x, dot(y), dot(rest));
                }
            }
            d.draw(ui, |_, _| t.warm);
        }
        if let Some(now) = g.now {
            let mut d = Dots::new(a);
            now(&v, &app.live, &mut |x| {
                if x >= 0.0 {
                    d.vline((x.min(1.0) * (n - 1) as f32).round() as i32, 0, h - 1);
                }
            });
            d.draw(ui, |_, _| t.bright);
        }
        for h in g.handles {
            let (x, y) = (h.at)(&v);
            let cell = |p: f32, n: u16| ((p.clamp(0.0, 1.0) * n as f32) as u16).min(n - 1);
            let at = (a.x + cell(x, a.width), a.y + cell(1.0 - y, a.height));
            let (x, y) = (find(h.x), find(h.y));
            let on = app.focused().is_some_and(|f| Some(f) == x || Some(f) == y);
            ui.handle(at.0, at.1, if on { t.accent } else { t.bright });
            handles.push(HandleAt { area: a, at, x, y, handle: h, device, params: from..to, whole });
        }
    }
    for h in &handles {
        app.hits.push((h.area, Hit::Graph(h.area)));
    }
    app.handles.extend(handles);
}

/// The devices in signal order. The preset of the selected one is shown after its name.
fn chain(app: &mut App, ui: &mut Ui, r: Rect, color: Rgb) {
    let t = ui.t;
    let devices = app.devices();
    let names: Vec<&str> = devices.iter().map(|d| app.device_info(*d).2).collect();
    let presets: Vec<&str> =
        devices.iter().map(|d| app.preset_of(*d).map_or("edited", |i| app.device_info(*d).1[i].0)).collect();
    // When the chain is too long, the first devices are left out until the selected one fits.
    // The source of the key input, for effects that have one.
    let key = |d: &Device| match d {
        Device::Fx(c, k) => {
            let s = &app.chain(*c)[*k];
            s.kind.info().keyed.then(|| app.key_name(s))
        }
        _ => None,
    };
    // Without a connection, the button is only shown for the selected device.
    let keys: Vec<Option<String>> =
        devices.iter().enumerate().map(|(i, d)| key(d).filter(|k| i == app.device || !k.is_empty())).collect();
    let extra = |i: usize| keys[i].as_ref().map_or(0, |k| k.chars().count() + 3);
    let width = |i: usize| names[i].len() + 5 + extra(i) + if i == app.device { presets[i].len().min(20) + 7 } else { 0 };
    let fits = |first: &usize| (*first..=app.device).map(width).sum::<usize>() + if *first == 0 { 8 } else { 3 } <= r.width as usize;
    let first = (0..app.device).find(fits).unwrap_or(app.device);
    let mut x = r.x + 1;
    if first == 0 && app.on_track() {
        ui.text(x, r.y, 1, "+", t.bright);
        app.hits.push((rect(x - 1, r.y, 3, 1), Hit::Act(Act::AddMidi)));
        ui.text(x + 2, r.y, 1, "→", t.dim);
        x += 5;
    }
    for (i, d) in devices.iter().enumerate().skip(first) {
        let on = app.device_on(*d);
        let sel = i == app.device;
        let w = names[i].len() as u16;
        if sel {
            ui.fill(rect(x - 1, r.y, w + 2, 1), if on { color } else { t.dim });
        }
        ui.text(x, r.y, w, names[i], if sel { t.bg } else if on { color } else { t.dim });
        app.hits.push((rect(x - 1, r.y, w + 2, 1), Hit::Device(i)));
        x += w + 2;
        if sel {
            let buttons = [("‹", Act::PrevPreset), (presets[i], Act::Presets), ("›", Act::NextPreset), ("≡", Act::Menu)];
            for (s, a) in buttons {
                let end = ui.text(x, r.y, 20, s, t.bright);
                app.hits.push((rect(x - 1, r.y, end - x + 2, 1), Hit::Act(a)));
                x = end + 1;
            }
        }
        if let Some(k) = &keys[i] {
            ui.text(x, r.y, 1, "◂", t.accent);
            let end = ui.text(x + 2, r.y, 16, k, t.accent).max(x + 1);
            app.hits.push((rect(x - 1, r.y, end - x + 2, 1), if sel { Hit::Act(Act::KeyInput) } else { Hit::Device(i) }));
            x = end + 1;
        }
        ui.text(x, r.y, 1, "→", t.dim);
        x += 3;
    }
    ui.text(x, r.y, 1, "+", t.bright);
    app.hits.push((rect(x - 1, r.y, 3, 1), Hit::Act(Act::AddFx)));
    let here = app.here();
    if app.route(here).is_some() {
        let name = app.output_name(here).to_string();
        ui.text(x + 3, r.y, 1, "▸", t.dim);
        let end = ui.text(x + 5, r.y, 16, &name, t.text);
        app.hits.push((rect(x + 2, r.y, end - x, 1), Hit::Output(here)));
    }
}

/// A picture of the sound: 0 is the waveform, 1 the loudness, 2 the spectrum.
fn picture(ui: &mut Ui, g: &Graphs, a: Rect, color: Rgb, which: u16) {
    let t = ui.t;
    ui.fill(a, t.panel);
    match which {
        0 => {
            let mut d = Dots::new(a);
            let top = peak(&g.wave);
            let n = d.w() as usize;
            let v: Vec<f32> = (0..n).map(|i| g.wave[i * (g.wave.len() - 1) / n] / top * 0.92).collect();
            d.curve(&v);
            d.draw(ui, |_, _| color);
        }
        1 => loudness(ui, g, a, color),
        _ => {
            // From 30 Hz to 18 kHz over 66 dB.
            for x in 0..a.width {
                let bin = |x: f32| ((30.0 * 600f32.powf(x / a.width as f32) * 8192.0 / SR) as usize).clamp(1, 4095);
                let m = g.spectrum[bin(x as f32)..=bin(x as f32 + 1.0)].iter().fold(0.0f32, |a, b| a.max(*b));
                let v = 1.0 + 20.0 * m.max(1e-6).log10() / 66.0;
                ui.column(rect(a.x + x, a.y, 1, a.height), v, |h| color.mix(t.bright, h * 0.5), t.panel);
            }
        }
    }
}

/// Loudness over time.
fn loudness(ui: &mut Ui, g: &Graphs, area: Rect, color: Rgb) {
    let t = ui.t;
    ui.fill(area, t.panel);
    let mut d = Dots::new(area);
    let top = peak(&g.audio);
    let (n, mid) = (d.w() as usize, d.h() / 2);
    for (x, c) in g.audio.chunks(g.audio.len() / n).take(n).enumerate() {
        let a = c.iter().fold(0.0f32, |a, b| a.max(b.abs())) / top;
        let h = (a * mid as f32 * 0.95) as i32;
        if h > 0 {
            d.vline(x as i32, mid - h, mid + h - 1);
        }
    }
    d.draw(ui, |_, _| color.mix(t.panel, 0.25));
}

/// Whether a sequenced note of this pitch has just started.
fn sounding(app: &App, pitch: u8) -> bool {
    let Some(c) = app.clip().filter(|_| app.playing()) else { return false };
    let p = app.heard() as i64;
    let local = (p - c.start).rem_euclid(c.len);
    c.has(p) && c.notes.iter().any(|n| n.pitch == pitch && n.start <= local && local < n.start + 100)
}

/// Places parameters in columns of height `h`: (column, row, parameter), or a group title.
/// `extra` rows are left free below the title of a group.
fn flow(
    list: &[Row], h: u16, extra: &dyn Fn(&'static str) -> u16,
) -> Vec<(usize, u16, Option<Row>, &'static str)> {
    let mut out = vec![];
    let (mut col, mut y) = (0, 0u16);
    for part in list.chunk_by(|a, b| a.group == b.group) {
        let g = part[0].group;
        let more = extra(g);
        if y > 0 && y + part.len() as u16 + 1 + more > h {
            col += 1;
            y = 0;
        }
        out.push((col, y, None, g));
        y += 1 + more;
        for k in part {
            if y >= h {
                col += 1;
                y = 0;
            }
            out.push((col, y, Some(*k), g));
            y += 1;
        }
        y += 1;
    }
    out
}

/// A slider with what is added by the connections: the range over which the value is moved, and its present
/// place. For a connection, it is the amount, with the source or the target as its name.
fn line(app: &mut App, ui: &mut Ui, r: Rect, p: Ref, row: &Row, color: Rgb) {
    let t = ui.t;
    let Some((track, m)) = app.mods() else { return slider(app, ui, r, p, None, color, 10) };
    let defs = app.song.tracks[track].patch.kind.info().params;
    if let Some((l, target)) = row.link {
        let c = if l.off { t.dim } else { t.accent };
        if target {
            let d = &defs[l.param];
            // In a narrow column, only the present place of the unmodulated value is shown.
            let small = r.width < 34;
            let w = if small { r.width / 2 + 2 } else { 18 };
            let name: String = format!("→ {} {}", d.group, d.name).chars().take(w as usize - 1).collect();
            slider(app, ui, r, p, Some(&name), c, w + if small { 2 } else { 4 });
            return zero(app, ui, r.x + w, r.y, row.param, &l, small);
        }
        // The number at the end is kept when the name is too long.
        let name = m.sources[l.source].name;
        let name = match name.rsplit_once(' ') {
            Some((word, n)) if name.len() > 7 => format!("↳ {}{n}", &word[..word.len().min(6)]),
            _ => format!("↳ {name}"),
        };
        let w = 10.max(name.chars().count() as u16 + 1);
        slider(app, ui, r, p, Some(&name), c, w + 4);
        return zero(app, ui, r.x + w, r.y, row.param, &l, false);
    }
    slider(app, ui, r, p, None, color, 10);
    let Some((_, Hit::Param(_, bar, _))) = app.hits.last().copied() else { return };
    let values = &app.song.tracks[track].patch.values;
    let (d, v) = (&defs[row.param], values[row.param]);
    let base = d.norm(v);
    let (mut low, mut high, mut now) = (base, base, None);
    for l in app.links().iter().filter(|l| l.param == row.param && !l.off) {
        let amount = values[m.at(l.slot, crate::modulation::AMOUNT)];
        low += if l.both_ways { -amount.abs() } else { amount.min(0.0) };
        high += if l.both_ways { amount.abs() } else { amount.max(0.0) };
        now = app.live.get(crate::modulation::PLACES + l.slot);
    }
    if high > low {
        let from = if d.bipolar() { 0.5 } else { 0.0 };
        for i in 0..bar.width {
            let at = (i as f32 + 0.5) / bar.width as f32;
            if (low..=high).contains(&at) {
                let filled = at > base.min(from) && at < base.max(from);
                ui.put(bar.x + i, bar.y, if filled { "━" } else { "╌" }, t.accent);
            }
        }
        // The unmodulated value, with the same signs as on the rows of the connections.
        let sign = if low >= base { "├" } else if high <= base { "┤" } else { "┼" };
        ui.put(shape::cell(bar, base, 0.0).0, bar.y, sign, t.bright);
        if let Some(n) = now {
            ui.put(bar.x + shape::cell(bar, n, 0.0).0 - bar.x, bar.y, "●", t.bright);
        }
    }
    // While a source is dragged, the possible targets are marked.
    if let Drag::Source { moved: true, .. } = app.drag
        && m.target_of(d).is_some()
    {
        let over = app.hover.is_some_and(|(x, y)| y == r.y && (r.x..r.right()).contains(&x));
        if over {
            ui.fill(r, t.accent);
        }
        ui.text(r.x, r.y, 10, d.name, if over { t.bg } else { t.accent });
    }
}

/// The switch for the place of the unmodulated value in the range of a connection.
fn zero(app: &mut App, ui: &mut Ui, x: u16, y: u16, amount: usize, l: &crate::modulation::Link, small: bool) {
    let t = ui.t;
    let now = app.zero(l);
    for (i, (z, sign)) in crate::app::Zero::ALL.into_iter().filter(|a| !small || a.0 == now).enumerate() {
        let at = rect(x + i as u16, y, 1, 1);
        ui.put(at.x, y, sign, if z != now { t.dim } else if l.off { t.text } else { t.bright });
        app.hits.push((at, Hit::Zero(amount, (!small).then_some(z))));
    }
}

fn cards(app: &mut App, ui: &mut Ui, r: Rect, color: Rgb, device: Device, list: &[Row]) {
    let t = ui.t;
    let fit = (r.width / 27).max(1) as usize;
    let h = r.height.max(2);
    // Graphs are shown as large as possible without an additional column.
    let drawn = |g| drawn(app, device, list, g);
    let columns = |gh: u16| flow(list, h, &|g| if drawn(g) { gh } else { 0 }).last().map_or(1, |i| i.0 + 1);
    let place = |h: u16, gh: u16| flow(list, h, &|g| if drawn(g) { gh } else { 0 });
    // Whether a group is continued in another column.
    let split = |h: u16, gh: u16| place(h, gh).iter().any(|i| i.1 == 0 && i.2.is_some());
    let gh = (3..=8).rev().find(|gh| columns(*gh) <= fit.max(columns(0)) && (!split(h, *gh) || split(h, 0))).unwrap_or(0);
    // Short lists are spread over the width with even columns.
    let spread = |h: &u16| place(*h, gh).last().is_some_and(|i| i.0 < fit) && !split(*h, gh);
    let items = place((4..h).find(spread).filter(|_| app.pad_page().is_none()).unwrap_or(h), gh);
    let with: Vec<&str> = items.iter().map(|i| i.3).filter(|g| gh > 0 && drawn(g)).collect();
    let total = items.last().map_or(1, |i| i.0 + 1);
    let w = (r.width / fit.min(total) as u16).min(36);
    let sel = items.iter().find(|i| i.2.is_some_and(|r| r.param == app.param)).map_or(0, |i| i.0);
    // The columns are scrolled only as far as needed for the selected parameter.
    let first = (sel + 1).saturating_sub(fit).max(if sel + fit >= total { total.saturating_sub(fit) } else { 0 }).min(sel);
    for (col, y, param, group) in items {
        if col < first || col >= first + fit || y >= r.height {
            continue;
        }
        let x = r.x + 1 + (col - first) as u16 * w;
        match param {
            None => {
                ui.text(x, r.y + y, w - 2, group_name(app, device, group), color);
                if with.contains(&group) && y + gh < r.height {
                    shapes(app, ui, rect(x, r.y + y + 1, w - 2, gh), color, device, group, list);
                }
            }
            Some(row) => line(app, ui, rect(x, r.y + y, w - 2, 1), App::device_ref(device, row.param), &row, color),
        }
    }
    if first > 0 {
        ui.put(r.x, r.y, "‹", t.accent);
    }
    if first + fit < total {
        ui.put(r.right() - 1, r.y, "›", t.accent);
    }
}
