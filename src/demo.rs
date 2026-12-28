//! Generated parts and the demo song.
//!
//! All generators take their harmony from `Song::vibe`, so parts made on different tracks
//! belong to the same chord progression.

use crate::dsp::Rng;
use crate::fx::{FxKind, Slot};
use crate::music::{Clip, Note, PPQ, SCALES, Song, mix};
use crate::params::{Defs, Unit, with_changes};
use crate::synth::{Kind, Preset};

const S16: i64 = PPQ / 4;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Idea {
    House,
    Break,
    Halftime,
    Electro,
    Chords,
    Bass,
    Arp,
    Melody,
}

impl Idea {
    pub const DRUMS: &'static [Idea] = &[Idea::House, Idea::Break, Idea::Halftime, Idea::Electro];
    pub const TONAL: &'static [Idea] = &[Idea::Melody, Idea::Bass, Idea::Chords, Idea::Arp];

    pub fn name(self) -> &'static str {
        match self {
            Idea::House => "Four on the floor",
            Idea::Break => "Breakbeat",
            Idea::Halftime => "Half-time",
            Idea::Electro => "Electro",
            Idea::Chords => "Chords",
            Idea::Bass => "Bassline",
            Idea::Arp => "Arpeggio",
            Idea::Melody => "Melody",
        }
    }
}

/// Scale degrees of the chord roots, one per bar.
const PROGS: [[i32; 4]; 10] = [
    [0, 5, 2, 6],
    [0, 3, 5, 4],
    [0, 6, 5, 6],
    [0, 2, 3, 5],
    [0, 4, 5, 3],
    [0, 0, 5, 6],
    [5, 6, 0, 0],
    [0, 3, 0, 4],
    [3, 0, 4, 0],
    [0, 5, 3, 4],
];

pub fn chord_degree(song: &Song, bar: i64) -> i32 {
    let mut r = Rng::new(song.vibe);
    let p = PROGS[r.below(PROGS.len())];
    p[bar.rem_euclid(4) as usize] % SCALES[song.scale as usize].1.len() as i32
}

fn root_near(song: &Song, pitch: u8) -> u8 {
    let base = pitch as i32 - pitch as i32 % 12 + song.root as i32;
    (if base > pitch as i32 + 6 { base - 12 } else { base }).clamp(0, 115) as u8
}

/// Notes for a pattern of `len` ticks that begins at `bar0` in the song.
pub fn generate(song: &Song, idea: Idea, len: i64, bar0: i64, seed: u32) -> Vec<Note> {
    let mut r = Rng::new(seed);
    let mut out: Vec<Note> = vec![];
    let bar = song.bar();
    let steps = bar / S16;
    let bars = (len + bar - 1) / bar;
    // The motif is reused in each bar, which makes the result sound intentional.
    let motif: Vec<(i64, i64, i32, u8)> = {
        let mut m = vec![];
        let mut at = if r.chance(0.3) { 2 } else { 0 };
        let mut deg = [0, 2, 4][r.below(3)];
        while at < steps {
            let d = [1, 2, 2, 3, 3, 4, 6][r.below(7)] as i64;
            if r.chance(0.82) {
                m.push((at, d.min(steps - at), deg, 74 + r.below(40) as u8));
            }
            deg = (deg + [-2, -1, -1, 1, 1, 2, 3][r.below(7)]).clamp(-3, 9);
            at += d;
        }
        m
    };
    let arp_shape: Vec<i32> = [
        vec![0, 2, 4, 7, 4, 2],
        vec![0, 4, 2, 7],
        vec![0, 2, 4, 6, 7, 9, 7, 4],
        vec![7, 4, 2, 0, 2, 4],
        vec![0, 7, 4, 9, 2, 7],
    ][r.below(5)]
    .clone();
    let bass: Vec<(i64, i64, i32)> = {
        let style = r.below(4);
        (0..steps)
            .filter_map(|s| match style {
                0 => (s % 4 == 2).then_some((s, 2, 0)),
                1 => (s % 2 == 0).then(|| (s, 2, if r.chance(0.2) { 7 } else { 0 })),
                2 => [0, 3, 6, 8, 11, 14].contains(&s).then(|| (s, 2, [0, 0, 7, 4][r.below(4)])),
                _ => r.chance(0.6).then(|| (s, 1, [0, 0, 0, 7, 2][r.below(5)])),
            })
            .collect()
    };
    let ghosts: Vec<i64> = (0..steps).filter(|s| s % 2 == 1 && r.chance(0.22)).collect();
    let spread = r.below(3) as i32;

    for b in 0..bars {
        let t0 = b * bar;
        let deg = chord_degree(song, bar0 + b);
        let last = b == bars - 1 && bars > 1;
        let mut hit = |s: i64, d: i64, p: u8, v: u8| {
            if s >= 0 && s < steps {
                out.push(Note::new(t0 + s * S16, d * S16, p, v));
            }
        };
        match idea {
            Idea::House => {
                for s in (0..steps).step_by(4) {
                    hit(s, 1, 36, 118);
                    hit(s + 2, 1, 46, 88);
                    if s % 8 == 4 {
                        hit(s, 1, 39, 104);
                    }
                }
                for s in 0..steps {
                    if s % 4 != 2 {
                        hit(s, 1, 42, if s % 2 == 0 { 70 } else { 44 });
                    }
                }
                ghosts.iter().for_each(|s| hit(*s, 1, 37, 60));
            }
            Idea::Break => {
                for s in [0, 2, 10, 11] {
                    hit(s, 1, 36, if s == 11 { 84 } else { 116 });
                }
                for s in [4, 12] {
                    hit(s, 1, 38, 114);
                }
                for s in ghosts.iter().filter(|s| ![11].contains(s)) {
                    hit(*s, 1, 38, 42);
                }
                for s in (0..steps).step_by(2) {
                    hit(s, 1, 42, if s % 4 == 0 { 92 } else { 66 });
                }
                if last {
                    hit(14, 1, 46, 90);
                    hit(15, 1, 38, 80);
                }
            }
            Idea::Halftime => {
                hit(0, 1, 36, 120);
                hit(if b % 2 == 0 { 6 } else { 10 }, 1, 36, 96);
                hit(8, 1, 38, 118);
                hit(8, 1, 39, 80);
                for s in 0..steps {
                    if s % 2 == 0 || ghosts.contains(&s) {
                        hit(s, 1, 42, 62 + (s % 4) as u8 * 12);
                    }
                }
                if last {
                    for (s, p) in [(12, 48), (13, 48), (14, 45), (15, 41)] {
                        hit(s, 1, p, 88);
                    }
                }
            }
            Idea::Electro => {
                for s in [0, 3, 6, 10] {
                    hit(s, 1, 36, 114);
                }
                for s in [4, 12] {
                    hit(s, 1, 38, 110);
                }
                for s in 0..steps {
                    hit(s, 1, if s % 8 == 6 { 46 } else { 42 }, if s % 4 == 0 { 84 } else { 56 });
                }
                for s in ghosts.iter().take(3) {
                    hit(*s, 1, 56, 70);
                }
            }
            Idea::Chords => {
                let root = song.degree_up(root_near(song, 52), deg);
                // Voices above the root are moved to a fixed register for smooth changes.
                let lift = |n: i32| {
                    let mut p = song.degree_up(root, n);
                    while p > 72 {
                        p -= 12;
                    }
                    while p < 57 {
                        p += 12;
                    }
                    p
                };
                let mut voices = vec![root, lift(2), lift(4)];
                if spread > 0 {
                    voices.push(lift(6));
                }
                voices.sort();
                voices.dedup();
                for (i, p) in voices.iter().enumerate() {
                    if spread == 2 {
                        for (s, d) in [(0, 3), (3, 3), (6, 4), (12, 3)] {
                            hit(s, d, *p, 92 - i as u8 * 6);
                        }
                    } else {
                        hit(0, steps, *p, 88 - i as u8 * 5);
                    }
                }
            }
            Idea::Bass => {
                let root = song.degree_up(root_near(song, 36), deg);
                for (s, d, n) in &bass {
                    hit(*s, *d, song.degree_up(root, *n), if s % 4 == 0 { 112 } else { 92 });
                }
            }
            Idea::Arp => {
                let root = song.degree_up(root_near(song, 62), deg);
                for s in 0..steps {
                    let i = ((b * steps + s) % arp_shape.len() as i64) as usize;
                    hit(s, 1, song.degree_up(root, arp_shape[i]), if s % 4 == 0 { 104 } else { 76 });
                }
            }
            Idea::Melody => {
                let root = root_near(song, 69);
                for (i, (s, d, n)) in motif.iter().map(|m| (m.0, m.1, m.2)).enumerate() {
                    // The strong first note is moved to a chord tone; the answer bar varies.
                    let mut n = if i == 0 { deg + [0, 2, 4][(b % 3) as usize] } else { n };
                    if b % 4 == 3 && i + 2 >= motif.len() {
                        n = deg;
                    }
                    hit(s, d, song.degree_up(root, n), motif[i].3);
                }
            }
        }
    }
    out.retain(|n| n.start < len);
    out.iter_mut().for_each(|n| n.len = n.len.min(len - n.start));
    out.sort_by_key(|n| (n.start, n.pitch));
    out.dedup_by_key(|n| (n.start, n.pitch));
    out
}

fn notes(list: &[(i64, i64, u8, u8)]) -> Vec<Note> {
    list.iter().map(|&(s, d, p, v)| Note::new(s * S16, d * S16, p, v)).collect()
}

fn clip(bar: i64, len: i64, span: i64, n: Vec<Note>) -> Clip {
    let b = PPQ * 4;
    Clip { start: bar * b, len: len * b, span: span * b, notes: n }
}

/// "Night Bus": 24 bars in A minor at 112 bpm. Am, F, C, G.
pub fn demo() -> Song {
    let mut s = Song::empty();
    s.bpm = 112.0;
    s.swing = 0.12;
    s.vibe = 1;
    s.loop_end = 24 * 1920;
    s.buses[1].fx[0] = s.buses[1].fx[0].clone().with("room.decay", 2.8);
    let add = |s: &mut Song, kind, preset, name: &str, set: &[(usize, f32)], sends: [f32; 2]| {
        let i = s.add_track(kind, preset);
        s.tracks[i].name = name.into();
        for (p, v) in set {
            s.tracks[i].mix[*p] = *v;
        }
        for (k, v) in sends.into_iter().enumerate() {
            let to = s.buses[k].id;
            s.tracks[i].route.set_level(to, v);
        }
        i
    };
    let drums = add(&mut s, Kind::DrumKit, 2, "Drums", &[(mix::LEVEL, -4.0)], [0.0, 0.03]);
    let bass = add(&mut s, Kind::Subtractive, 0, "Bass", &[(mix::LEVEL, -5.0), (mix::DUCK, 0.55)], [0.0, 0.0]);
    let pad = add(&mut s, Kind::Subtractive, 2, "Pad", &[(mix::LEVEL, -8.0), (mix::DUCK, 0.6)], [0.0, 0.5]);
    let keys = add(&mut s, Kind::Fm4, 0, "Tines", &[(mix::LEVEL, -8.0), (mix::PAN, -0.2)], [0.35, 0.35]);
    let pluck = add(&mut s, Kind::PluckedString, 3, "Strings", &[(mix::LEVEL, -6.0), (mix::PAN, 0.3)], [0.55, 0.4]);
    let lead = add(&mut s, Kind::Subtractive, 1, "Lead", &[(mix::LEVEL, -13.0), (mix::DUCK, 0.25)], [0.5, 0.4]);

    s.tracks[bass].fx = vec![Slot::new(0, FxKind::Drive, 0).with("drive.gain", 9.0).with("drive.mix", 0.5)];
    s.tracks[pad].fx = vec![Slot::new(0, FxKind::Eq, 1), Slot::new(0, FxKind::Chorus, 0)];
    s.tracks[keys].fx = vec![Slot::new(0, FxKind::Chorus, 0).with("chorus.mix", 0.3)];
    s.assign_ids();

    let mut hats = vec![];
    let mut full = vec![];
    for i in 0..32i64 {
        let hat = (i, 1, if i % 4 == 2 { 46 } else { 42 }, if i % 4 == 2 { 84 } else { 48 + (i % 2 == 0) as u8 * 18 });
        hats.push(hat);
        full.push(hat);
        if i % 4 == 0 {
            full.push((i, 1, 36, 118));
        }
        if i % 8 == 4 {
            full.push((i, 1, 39, 102));
            full.push((i, 1, 38, 70));
        }
    }
    full.extend([(7, 1, 37, 58), (14, 1, 36, 70), (19, 1, 37, 52), (23, 1, 37, 60), (30, 1, 36, 76), (31, 1, 38, 56)]);
    full.extend((0..16).map(|i| (i * 2 + 1, 1, 70, 40)));
    let mut fill = full.clone();
    fill.retain(|n| n.0 < 26);
    fill.extend([(26, 1, 48, 96), (27, 1, 48, 84), (28, 1, 45, 100), (29, 1, 45, 88), (30, 1, 41, 108), (31, 1, 41, 96)]);
    let mut open = notes(&full);
    open.push(Note::new(0, S16, 49, 92));
    s.tracks[drums].clips = vec![
        clip(4, 2, 4, notes(&hats)),
        clip(8, 2, 2, open.clone()),
        clip(10, 2, 4, notes(&full)),
        clip(14, 2, 2, notes(&fill)),
        clip(16, 2, 2, open),
        clip(18, 2, 4, notes(&full)),
        clip(22, 2, 2, notes(&fill)),
    ];

    let roots = [33u8, 29, 36, 31];
    let mut line = vec![];
    for (b, r) in roots.iter().enumerate() {
        let o = b as i64 * 16;
        for (at, d, up, v) in [(0, 2, 0, 116), (3, 2, 0, 92), (6, 2, 12, 100), (8, 2, 0, 108), (11, 1, 0, 88), (12, 2, 7, 98), (14, 2, 12, 92)] {
            line.push((o + at, d, r + up, v));
        }
    }
    s.tracks[bass].clips = vec![clip(8, 4, 16, notes(&line))];

    let chords: [[u8; 4]; 4] = [[57, 60, 64, 67], [57, 60, 65, 69], [55, 60, 64, 71], [55, 59, 62, 69]];
    let mut held = vec![];
    let mut comp = vec![];
    for (b, c) in chords.iter().enumerate() {
        let o = b as i64 * 16;
        for (i, p) in c.iter().enumerate() {
            held.push((o, 16, *p, 84));
            let v = 88 - i as u8 * 5;
            comp.extend([(o, 5, *p, v), (o + 6, 3, *p, v - 16), (o + 11, 4, *p, v - 10)]);
        }
    }
    s.tracks[pad].clips = vec![clip(0, 4, 24, notes(&held))];
    s.tracks[keys].clips = vec![clip(4, 4, 20, notes(&comp))];

    let mut run = vec![];
    for (b, c) in chords.iter().enumerate() {
        for (i, k) in [0usize, 2, 3, 1, 2, 3, 0, 3].iter().enumerate() {
            run.push((b as i64 * 16 + i as i64 * 2, 2, c[*k] + 12, if i % 4 == 0 { 100 } else { 74 }));
        }
    }
    s.tracks[pluck].clips = vec![clip(0, 4, 8, notes(&run)), clip(12, 4, 12, notes(&run))];

    let tune = [
        (0, 3, 76, 100), (3, 3, 74, 88), (6, 6, 72, 96), (12, 4, 69, 84), (16, 3, 72, 98), (19, 3, 74, 90),
        (22, 8, 76, 100), (32, 3, 79, 106), (35, 3, 76, 92), (38, 6, 74, 96), (44, 4, 72, 86),
        (48, 6, 74, 100), (54, 4, 71, 88), (58, 6, 67, 90),
    ];
    s.tracks[lead].clips = vec![clip(16, 4, 8, notes(&tune))];
    s
}

/// Random parameter values near a random preset. Used for instruments and effects.
pub fn mutate(defs: Defs, presets: &[Preset], seed: u32) -> Vec<f32> {
    let mut r = Rng::new(seed);
    let mut values = with_changes(defs, presets[r.below(presets.len())].1);
    for (d, v) in defs.iter().zip(&mut values) {
        // Levels are left alone, so that the result is always audible.
        let level = d.name == "Level" && !d.group.starts_with("Op ") || matches!(d.name, "Output" | "Makeup");
        if level || d.unit == Unit::Data || !r.chance(0.45) {
            continue;
        }
        *v = match d.stepped() {
            true if d.name == "Mode" || d.name == "Semi" => continue,
            true => d.denorm(r.uni()),
            false => d.denorm(d.norm(*v) + r.bi() * 0.28),
        };
    }
    values
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_notes_are_valid() {
        let mut s = Song::starter();
        for beats in [3, 4, 7] {
            s.beats = beats;
            for idea in Idea::DRUMS.iter().chain(Idea::TONAL) {
                for seed in 1..40 {
                    s.vibe = seed;
                    s.scale = (seed % SCALES.len() as u32) as u8;
                    let len = s.bar() * 4;
                    let n = generate(&s, *idea, len, 0, seed);
                    assert!(!n.is_empty(), "{idea:?} {seed}");
                    assert!(n.iter().all(|n| n.start >= 0 && n.len > 0 && n.end() <= len && n.vel > 0));
                    if Idea::TONAL.contains(idea) {
                        assert!(n.iter().all(|n| s.in_scale(n.pitch)), "{idea:?}");
                    }
                }
            }
        }
    }
}
