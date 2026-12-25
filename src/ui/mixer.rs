//! The mixer: channel strips, the master section and an output spectrum.

use super::{Ui, header, meter, rect, slider};
use crate::actions::Pane;
use crate::app::{App, Chain, Hit, Ref};
use crate::dsp::spectrum;
use crate::music::{MAX_TRACKS, MIX, mix};
use crate::ui::theme::Rgb;
use ratatui::layout::Rect;

const STRIP: u16 = 11;
const SIDE: u16 = 30;

pub fn draw(app: &mut App, ui: &mut Ui, r: Rect) {
    let t = ui.t;
    header(ui, r, app.focus == Pane::Mix);
    let body = rect(r.x, r.y + 1, r.width, r.height - 1);
    let label = 8;
    let side = if r.width >= 70 { SIDE } else { 0 };
    let show_master = side > 0 || app.on_master;
    let strips = rect(body.x + label, body.y, body.width - label - side, body.height);
    if side == 0 && app.on_master {
        master(app, ui, body);
        return;
    }
    // The five small parameters are below the fader.
    let small = MIX.len() as u16 - 1;
    let fader_h = body.height.saturating_sub(small + 1).max(1);
    for (i, d) in MIX.iter().enumerate().skip(1) {
        let y = body.y + fader_h + i as u16;
        if y < body.bottom() {
            let on = app.focus == Pane::Mix && !app.on_master && app.mix_row == i;
            ui.text(r.x + 1, y, label - 1, d.name, if on { t.bright } else { t.dim });
        }
    }
    let n = app.song.tracks.len();
    let fit = (strips.width / STRIP).max(1) as usize;
    let first = (app.track + 1).saturating_sub(fit);
    for i in first..n.min(first + fit) {
        let x = strips.x + (i - first) as u16 * STRIP;
        strip(app, ui, rect(x, r.y, STRIP - 1, r.height), i, fader_h);
    }
    if show_master {
        master(app, ui, rect(r.right() - side, body.y, side, body.height));
    }
}

/// Fader positions: the upper part of the dB range is given most of the travel.
pub fn fader_pos(v: f32) -> f32 {
    ((v + 60.0) / 66.0).clamp(0.0, 1.0).powf(1.8)
}
pub fn fader_value(p: f32) -> f32 {
    p.clamp(0.0, 1.0).powf(1.0 / 1.8) * 66.0 - 60.0
}

fn strip(app: &mut App, ui: &mut Ui, r: Rect, i: usize, fader_h: u16) {
    let t = ui.t;
    let track = &app.song.tracks[i];
    let sel = i == app.track && !app.on_master;
    let color = t.tracks[track.color as usize];
    let body = rect(r.x, r.y + 1, r.width, r.height - 1);
    if sel {
        ui.fill(body, t.panel);
    }
    ui.text(r.x, r.y, r.width, &track.name, if sel { t.bright } else { color });
    app.hits.push((rect(r.x, r.y, r.width, r.height), Hit::Header(i)));

    let fader = rect(r.x + 1, body.y, 3, fader_h);
    let level = Ref::Mix(i, mix::LEVEL);
    let on = app.focused() == Some(level);
    let v = track.mix[mix::LEVEL];
    let c = if track.mute { t.dim } else { color };
    let c = if on { c.mix(t.bright, 0.3) } else { c };
    ui.column(fader, fader_pos(v), |h| c.mix(t.bg, 0.35 * (1.0 - h)), t.raised);
    let back = if sel { t.panel } else { t.bg };
    let peak = meter(app.peaks[i]);
    let colors: [Rgb; 3] = [t.play, t.warm, t.rec];
    let pick = move |h: f32| if h > 0.92 { colors[2] } else if h > 0.75 { colors[1] } else { colors[0] };
    ui.column(rect(r.x + 5, body.y, 1, fader_h), peak, pick, t.raised.mix(back, 0.4));
    ui.text(r.x + 7, body.y, 1, "M", if track.mute { t.rec } else { t.line });
    ui.text(r.x + 9, body.y, 1, "S", if track.solo { t.warm } else { t.line });
    if fader_h >= 2 {
        ui.right(r.right(), body.y + fader_h - 1, &MIX[0].show(v), if on { t.bright } else { t.text });
    }
    app.hits.push((rect(fader.x - 1, fader.y, 6, fader_h), Hit::Param(level, fader, true)));
    app.hits.push((rect(r.x + 7, body.y, 1, 1), Hit::Mute(i)));
    app.hits.push((rect(r.x + 9, body.y, 1, 1), Hit::Solo(i)));

    for k in 1..MIX.len() {
        let y = body.y + fader_h + k as u16;
        if y >= body.bottom() {
            break;
        }
        let p = Ref::Mix(i, k);
        let d = &MIX[k];
        let v = app.get(p);
        let on = app.focused() == Some(p);
        let line = rect(r.x, y, r.width, 1);
        if on {
            ui.fill(line, t.raised);
        }
        let bar = rect(r.x + 1, y, 4, 1);
        let n = d.norm(v);
        let c = if on { color.mix(t.bright, 0.3) } else { color };
        ui.rail(bar, if d.bipolar() { 0.5 } else { 0.0 }, n, c, t.line);
        ui.right(r.right(), y, &d.show(v), if on { t.bright } else { t.dim });
        app.hits.push((line, Hit::Param(p, bar, false)));
    }
}

fn master(app: &mut App, ui: &mut Ui, r: Rect) {
    let t = ui.t;
    let x = r.x + 1;
    let w = r.width - 2;
    let color = t.accent;
    ui.text(x, r.y, w, "Master", color);
    // Gain reduction of the limiter, from the right.
    let g = app.audio.link.shared.reduction();
    let red = (-20.0 * g.max(0.01).log10() / 12.0).clamp(0.0, 1.0);
    ui.rail(rect(x + 9, r.y, w - 9, 1), 1.0 - red, 1.0, t.rec, t.raised);
    slider(app, ui, rect(x, r.y + 1, w, 1), Ref::Master(0), color, 9);
    // The sends and the master chain. A click opens the device in the sound pane.
    let mut y = r.y + 3;
    let devices = [Chain::Sends, Chain::Master].into_iter().flat_map(|c| app.chain(c)).map(|s| (s.kind.info().name, s.on));
    for (i, (name, on)) in devices.collect::<Vec<_>>().into_iter().enumerate() {
        if y >= r.bottom() {
            return;
        }
        ui.text(x, y, w, name, if on { t.text } else { t.line });
        app.hits.push((rect(x, y, w, 1), Hit::MasterDevice(i)));
        y += 1;
    }
    let spare = r.bottom() - y;
    if spare >= 4 {
        let a = rect(x, y + 1, w - 3, r.bottom() - y - 1);
        let s = spectrum(&app.audio.link.shared.scope(4096));
        let sr = app.audio.sr;
        for i in 0..a.width {
            let bin = |x: f32| ((30.0 * 600f32.powf(x / a.width as f32) * 4096.0 / sr) as usize).clamp(1, 2047);
            let m = s[bin(i as f32)..=bin(i as f32 + 1.0)].iter().fold(0.0f32, |a, b| a.max(*b));
            // A tilt of 3 dB per octave makes a balanced mix look level.
            let tilt = i as f32 / a.width as f32 * 9.2 * 3.0;
            let v = (20.0 * m.max(1e-7).log10() + tilt + 72.0) / 72.0;
            ui.column(rect(a.x + i, a.y, 1, a.height), v, |h| t.accent.mix(t.rec, h * 0.8), t.panel);
        }
        for c in 0..2u16 {
            let v = meter(app.peaks[MAX_TRACKS + c as usize]);
            let colors = (t.play, t.warm, t.rec);
            let pick = move |h: f32| if h > 0.92 { colors.2 } else if h > 0.75 { colors.1 } else { colors.0 };
            ui.column(rect(a.right() + 1 + c, a.y, 1, a.height), v, pick, t.panel);
        }
    }
}

#[test]
fn fader_curve_is_invertible() {
    for v in [-60.0, -20.0, 0.0, 6.0] {
        assert!((fader_value(fader_pos(v)) - v).abs() < 0.01);
    }
}
