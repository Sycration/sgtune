//! The picture of the MIDI effect "Bouncing Ball Sequencer".

use super::roll::is_black;
use super::{Dots, Rgb, Ui, rect};
use crate::app::App;
use crate::graph::View;
use crate::midi::bouncing_balls::scene;
use crate::midi::Ctx;
use ratatui::layout::Rect;

/// The balls above the keyboard, at the time that is heard.
pub fn draw(app: &App, ui: &mut Ui, r: Rect, color: Rgb, track: usize, k: usize) {
    let t = ui.t;
    let track = &app.song.tracks[track];
    let slot = &track.midi[k];
    let v = View { defs: slot.kind.info().params, v: &slot.values, whole: true };
    let scene = scene(&v, &Ctx::of(&app.song, track), app.heard_beat());
    let floor = (r.height / 5).clamp(1, 3);
    let a = rect(r.x, r.y, r.width, r.height - floor);
    ui.fill(a, t.panel);

    let n = scene.keys.len();
    let key = |x: u16| x as usize * n / r.width as usize;
    for x in 0..r.width {
        let (pitch, lit) = scene.keys[key(x)];
        let base = if is_black(pitch) { t.black_key } else { t.white_key };
        let lit = if slot.on { lit } else { 0.0 };
        ui.fill(rect(r.x + x, a.bottom(), 1, floor), base.mix(color, lit));
        // An edge between keys, where there is space.
        if r.width as usize >= n * 3 && x + 1 < r.width && key(x + 1) != key(x) {
            (0..floor).for_each(|y| ui.put(r.x + x, a.bottom() + y, "▕", t.dim));
        }
    }

    for (i, (x, y)) in scene.balls.iter().enumerate() {
        let mut d = Dots::new(a);
        let (w, h) = (d.w() as f32, d.h() as f32);
        let (cx, cy) = (x * w, (1.0 - y) * h);
        let (rx, ry) = ((scene.radius.0 * w).max(1.0), (scene.radius.1 * h).max(1.0));
        for px in (cx - rx).floor() as i32..=(cx + rx).ceil() as i32 {
            for py in (cy - ry).floor() as i32..=(cy + ry).ceil() as i32 {
                let (dx, dy) = ((px as f32 + 0.5 - cx) / rx, (py as f32 + 0.5 - cy) / ry);
                if dx * dx + dy * dy <= 1.0 {
                    d.set(px, py);
                }
            }
        }
        let c = t.tracks[i % t.tracks.len()];
        d.draw(ui, |_, _| if slot.on { c } else { t.dim });
    }
}
