//! The sound pane: the device chain of a track or of the master, graphs of the selected device,
//! drum pads, and parameter cards.

use super::{Dots, Rgb, Ui, header, rect, slider};
use crate::actions::{Act, Pane};
use crate::app::{App, Device, HandleAt, Hit};
use crate::dsp::{pitch_hz, sin1, spectrum};
use crate::fx::{Ctx, Slot};
use crate::graph::{Look, View};
use crate::params::Defs;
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
        let ctx = Ctx { bpm };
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
        Device::Fx(..) => (0, app.song.bpm),
    };
    let key = (name, values.clone(), pitch, bpm);
    GRAPHS.with_borrow_mut(|g| {
        if g.as_ref().is_none_or(|g| g.key != key) {
            let (wave, audio, spectrum) = match d {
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
    let color = match app.tr() {
        Some(track) if !app.on_master => t.tracks[track.color as usize],
        _ => t.accent,
    };
    chain(app, ui, r, color);
    let Some(device) = app.current() else { return };
    let mut y = r.y + 1;

    app.align_param();
    let paged = app.pad_page().is_some();
    if let (true, Device::Synth(t)) = (paged && r.width >= 100 && r.height >= 20, device) {
        // The pads, the sound of the selected one and the settings of the kit are on the left.
        let kind = app.song.tracks[t].patch.kind;
        let left = rect(r.x + 1, y, 36, r.bottom() - y);
        let defs = kind.info().params;
        let (own, kit): (Vec<usize>, Vec<usize>) =
            app.shown_params().into_iter().partition(|i| kind.info().pad_of(defs[*i].group).is_some());
        let groups = kit.chunk_by(|a, b| defs[*a].group == defs[*b].group).count();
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
        Device::Fx(..) => &[],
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

    let list = app.shown_params();
    let space = r.bottom().saturating_sub(y);
    let wide = app.device_graphs(device).iter().filter(|g| g.group.is_empty()).count() as u16;
    let top = if paged { 0 } else { top_height(app, device, &list, r.width, space, wide > 0) };
    if top > 0 {
        // The graphs of the whole device, followed by pictures of the sound as far as they fit.
        // A graph is twice as wide as a picture.
        let pictures = if wide == 0 { 3 } else { (r.width / 24).saturating_sub(wide * 2).min(3) };
        let units = wide * 2 + pictures;
        let edge = |i: u16| r.x + 1 + (i as u32 * (r.width - 1) as u32 / units as u32) as u16;
        let area = |i: u16, n: u16| rect(edge(i), y, edge(i + n) - edge(i) - 1, top);
        if wide > 0 {
            shapes(app, ui, area(0, wide * 2), color, device, "", &list);
        }
        with_graphs(app, device, |g| (0..pictures).for_each(|i| picture(ui, g, area(wide * 2 + i, 1), color, i)));
        y += top + 1;
    }
    cards(app, ui, rect(r.x, y, r.width, r.bottom().saturating_sub(y)), color, device, &list);
}

/// The height of the graphs above the sliders, such that all sliders can still be shown, and
/// the graphs of the groups as well if possible.
fn top_height(app: &App, device: Device, list: &[usize], width: u16, space: u16, wide: bool) -> u16 {
    let defs = app.device_info(device).0;
    let cols = (width / 27).max(1) as usize;
    let grouped = app.device_graphs(device).iter().any(|g| !g.group.is_empty());
    let mut best = (0, 0);
    for top in (0..=if wide { 14 } else { 7 }).filter(|t| *t == 0 || *t >= 3) {
        let below = space.saturating_sub(if top > 0 { top + 1 } else { 0 });
        for g in (0..=8).filter(|g| *g == 0 || *g >= 3 && grouped) {
            let extra = |group| if drawn(app, device, group) { g } else { 0 };
            let fits = below > 1 && flow(defs, list, below, &extra).last().is_some_and(|c| c.0 < cols);
            // Both kinds should be shown, and graphs of the device are preferred to pictures.
            let score = top.min(8) * if wide { 3 } else { 1 } + top.saturating_sub(8) + g.min(6) * 3 + if top > 0 && wide { 12 } else { 0 } + if g > 0 { 8 } else { 0 };
            if fits && score > best.0 {
                best = (score, top);
            }
        }
    }
    best.1
}

/// Whether a parameter group has graphs of its own.
fn drawn(app: &App, device: Device, group: &'static str) -> bool {
    let name = group_name(app, device, group);
    app.device_graphs(device).iter().any(|g| g.group == name)
}

/// The name of a group, without that of its drum pad.
fn group_name(app: &App, device: Device, group: &'static str) -> &'static str {
    match device {
        Device::Synth(t) => app.song.tracks[t].patch.kind.info().group_name(group),
        Device::Fx(..) => group,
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
fn shapes(app: &mut App, ui: &mut Ui, r: Rect, color: Rgb, device: Device, group: &'static str, list: &[usize]) {
    let t = ui.t;
    let (defs, _, _, values) = app.device_info(device);
    let whole = group.is_empty();
    let own = |i: &&usize| whole || defs[**i].group == group;
    let Some(from) = list.iter().find(own).copied() else { return };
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
    let width = |i: usize| names[i].len() + 5 + if i == app.device { presets[i].len().min(20) + 7 } else { 0 };
    let fits = |first: &usize| (*first..=app.device).map(width).sum::<usize>() + 3 <= r.width as usize;
    let first = (0..app.device).find(fits).unwrap_or(app.device);
    let mut x = r.x + 1;
    for (i, d) in devices.iter().enumerate().skip(first) {
        let on = !matches!(d, Device::Fx(c, k) if !app.chain(*c)[*k].on);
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
        ui.text(x, r.y, 1, "→", t.dim);
        x += 3;
    }
    ui.text(x, r.y, 1, "+", t.bright);
    app.hits.push((rect(x - 1, r.y, 3, 1), Hit::Act(Act::AddFx)));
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
    defs: Defs, list: &[usize], h: u16, extra: &dyn Fn(&'static str) -> u16,
) -> Vec<(usize, u16, Option<usize>, &'static str)> {
    let mut out = vec![];
    let (mut col, mut y) = (0, 0u16);
    for part in list.chunk_by(|a, b| defs[*a].group == defs[*b].group) {
        let g = defs[part[0]].group;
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

fn cards(app: &mut App, ui: &mut Ui, r: Rect, color: Rgb, device: Device, list: &[usize]) {
    let t = ui.t;
    let defs = app.device_info(device).0;
    let fit = (r.width / 27).max(1) as usize;
    let h = r.height.max(2);
    // Graphs are shown as large as possible without an additional column.
    let drawn = |g| drawn(app, device, g);
    let columns = |gh: u16| flow(defs, list, h, &|g| if drawn(g) { gh } else { 0 }).last().map_or(1, |i| i.0 + 1);
    let place = |h: u16, gh: u16| flow(defs, list, h, &|g| if drawn(g) { gh } else { 0 });
    // Whether a group is continued in another column.
    let split = |h: u16, gh: u16| place(h, gh).iter().any(|i| i.1 == 0 && i.2.is_some());
    let gh = (3..=8).rev().find(|gh| columns(*gh) <= fit.max(columns(0)) && (!split(h, *gh) || split(h, 0))).unwrap_or(0);
    // Short lists are spread over the width with even columns.
    let spread = |h: &u16| place(*h, gh).last().is_some_and(|i| i.0 < fit) && !split(*h, gh);
    let items = place((4..h).find(spread).filter(|_| app.pad_page().is_none()).unwrap_or(h), gh);
    let with: Vec<&str> = items.iter().map(|i| i.3).filter(|g| gh > 0 && drawn(g)).collect();
    let total = items.last().map_or(1, |i| i.0 + 1);
    let w = (r.width / fit.min(total) as u16).min(36);
    let sel = items.iter().find(|i| i.2 == Some(app.param)).map_or(0, |i| i.0);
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
            Some(i) => slider(app, ui, rect(x, r.y + y, w - 2, 1), App::device_ref(device, i), color, 10),
        }
    }
    if first > 0 {
        ui.put(r.x, r.y, "‹", t.accent);
    }
    if first + fit < total {
        ui.put(r.right() - 1, r.y, "›", t.accent);
    }
}
