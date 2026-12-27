//! The sea goat of "SG Dance", drawn with two pixels per cell.

use super::theme::hex;
use super::{Rgb, Ui};
use ratatui::layout::Rect;
use std::f32::consts::PI;

const W: usize = 26;
const H: usize = 24;

const HORN: Rgb = hex(0xe9c46a);
const HORN_SHADE: Rgb = hex(0xb98f3c);
const EYE: Rgb = hex(0x10151b);
const NOSE: Rgb = hex(0xd98a9c);
const TAIL: Rgb = hex(0x4fb8cf);
const SCALES: Rgb = hex(0x2f8aa3);
const FIN: Rgb = hex(0x7fdcc4);

/// The colours that depend on the background: fur, its shade, beard and hooves.
struct Coat {
    fur: Rgb,
    shade: Rgb,
    beard: Rgb,
    hoof: Rgb,
}
const WHITE: Coat = Coat { fur: hex(0xe8e4da), shade: hex(0xb9b6b0), beard: hex(0xa39d92), hoof: hex(0x6b5a50) };
const BROWN: Coat = Coat { fur: hex(0xa87b55), shade: hex(0x84603f), beard: hex(0x6e4f35), hoof: hex(0x3d3029) };

/// h, H: horns, w: fur, s: its shade, e: eyes, n: nose, b: beard.
const HEAD: [&str; 13] = [
    "hh.......hh",
    ".hh.....hh.",
    ".Hh.....hH.",
    "..hwwwwwh..",
    "sswwwwwwwss",
    ".swwwwwwws.",
    "..wewwwew..",
    "..wwwwwww..",
    "...wwwww...",
    "...wnnnw...",
    "....www....",
    "....bbb....",
    ".....b.....",
];

type P = (f32, f32);

struct Pixels([[Option<Rgb>; W]; H]);

impl Pixels {
    fn set(&mut self, x: i32, y: i32, c: Rgb) {
        if (0..W as i32).contains(&x) && (0..H as i32).contains(&y) {
            self.0[y as usize][x as usize] = Some(c);
        }
    }

    fn disc(&mut self, (cx, cy): P, rx: f32, ry: f32, c: Rgb) {
        for y in (cy - ry).floor() as i32..=(cy + ry).ceil() as i32 {
            for x in (cx - rx).floor() as i32..=(cx + rx).ceil() as i32 {
                if ((x as f32 - cx) / rx).powi(2) + ((y as f32 - cy) / ry).powi(2) <= 1.0 {
                    self.set(x, y, c);
                }
            }
        }
    }

    /// A line with the radius `r`, or a thin one with 0.
    fn line(&mut self, a: P, b: P, r: f32, c: Rgb) {
        let n = ((b.0 - a.0).hypot(b.1 - a.1) * 2.0).ceil() + 1.0;
        for i in 0..=n as i32 {
            let k = i as f32 / n;
            let p = (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k);
            if r > 0.0 { self.disc(p, r, r, c) } else { self.set(p.0.round() as i32, p.1.round() as i32, c) }
        }
    }
}

fn bezier(p: [P; 4], t: f32) -> P {
    let u = 1.0 - t;
    let k = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
    p.iter().zip(k).fold((0.0, 0.0), |a, (p, k)| (a.0 + p.0 * k, a.1 + p.1 * k))
}

/// The picture at a time in beats, or at rest. On each beat, the lean is furthest to one side.
fn pixels(beat: Option<f32>, coat: &Coat) -> Pixels {
    let mut g = Pixels([[None; W]; H]);
    let s = beat.map_or(0.0, |b| (PI * b).cos());
    let down = (1.0 - s.abs()).round();
    let lean = (s * 2.0).round();
    let x = 11.0 + lean * 0.6;

    let tail = [(x, 17.0 + down), (8.0 - lean, 22.0), (15.0, 24.5), (20.0, 20.0 + s)];
    for i in 0..=60 {
        let t = i as f32 / 60.0;
        let r = 2.9 * (1.0 - t) + 0.8;
        g.disc(bezier(tail, t), r, r * 0.8, TAIL);
    }
    for i in (10..=52).step_by(9) {
        let t = i as f32 / 60.0;
        let (p, r) = (bezier(tail, t), 2.4 * (1.0 - t) + 0.3);
        g.line((p.0 - r, p.1), (p.0 + r, p.1), 0.0, SCALES);
    }
    let end = tail[3];
    g.line(end, (end.0 + 2.4, end.1 - 3.4), 0.8, FIN);
    g.line(end, (end.0 + 3.0, end.1 + 1.6), 0.8, FIN);

    g.disc((x, 13.5 + down), 3.4, 2.8, coat.fur);
    for (side, up) in [(-1.0, s > 0.0), (1.0, s < 0.0)] {
        let shoulder = (x + side * 3.0, 13.0 + down);
        let elbow = (shoulder.0 + side * 2.4, shoulder.1 + if up { -0.6 } else { 1.4 });
        let hand = (shoulder.0 + side * 3.4, shoulder.1 + if up { -5.0 } else { 1.5 });
        g.line(shoulder, elbow, 0.7, coat.fur);
        g.line(elbow, hand, 0.6, coat.fur);
        g.disc((hand.0, hand.1 + if up { -1.0 } else { 1.0 }), 0.8, 0.6, coat.hoof);
    }
    for (y, row) in HEAD.iter().enumerate() {
        for (i, c) in row.chars().enumerate() {
            let c = match c {
                'h' => HORN,
                'H' => HORN_SHADE,
                'w' => coat.fur,
                's' => coat.shade,
                'e' => EYE,
                'n' => NOSE,
                'b' => coat.beard,
                _ => continue,
            };
            g.set(6 + lean as i32 + i as i32, y as i32 + down as i32, c);
        }
    }
    g
}

/// Draws the goat in the bottom right of `r`, over what is there. If `r` is not high enough, the
/// lower part is cut off. `beat` is the time in beats during playback.
pub fn draw(ui: &mut Ui, r: Rect, beat: Option<f32>) {
    if r.width < W as u16 {
        return;
    }
    let g = pixels(beat, if ui.t.bg.0 < 128 { &WHITE } else { &BROWN });
    let (left, top) = (r.right() - W as u16, r.bottom().saturating_sub(H as u16 / 2).max(r.y));
    for (y, pair) in (top..r.bottom()).zip(g.0.chunks(2)) {
        for (x, (a, b)) in (left..).zip(pair[0].iter().zip(&pair[1])) {
            match (a, b) {
                (Some(a), Some(b)) => {
                    ui.put(x, y, "▀", *a);
                    ui.tint(x, y, *b, 1.0);
                }
                (Some(a), None) => ui.put(x, y, "▀", *a),
                (None, Some(b)) => ui.put(x, y, "▄", *b),
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sides_are_changed_with_each_beat() {
        let at = |b: f32| pixels(Some(b), &WHITE).0;
        assert!(at(0.0) == at(2.0) && at(1.0) == at(3.0) && at(0.0) != at(1.0) && at(0.0) != at(0.5));
        // Nothing is cut off at the sides.
        for i in 0..40 {
            assert!(at(i as f32 / 20.0).iter().all(|r| r[0].is_none() && r[W - 1].is_none()));
        }
        // The highest hoof is on the left at even beats and on the right at odd ones.
        let hoof = |b: f32| at(b).iter().find_map(|r| r.iter().position(|c| *c == Some(WHITE.hoof))).unwrap();
        assert!(hoof(0.0) < W / 2 && hoof(1.0) > W / 2 && hoof(-1.0) == hoof(1.0));
    }
}
