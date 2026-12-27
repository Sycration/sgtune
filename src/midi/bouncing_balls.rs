//! Bouncing Ball Sequencer: balls that fall on a piano keyboard, seen from the side. A note is
//! played by each impact.
//!
//! The balls are thrown at the start of each clip and bounce up to its end. The notes in the clips
//! are ignored. Keys that are played live are passed on.
//!
//! The simulation has a fixed step in ticks, so the result only depends on the
//! parameters, and the balls follow the tempo. Between impacts, the paths are exact parabolas; the
//! time of an impact is computed within the step. As a long song has many steps, the simulations
//! that were used last are kept and only continued when more is needed. The results are the same
//! without that.
//!
//! The height of the space is 1, times are in beats, and `y` is the height of the centre of a ball.
//! The picture is drawn in `src/ui/balls.rs` with [`scene`].

use super::{Ctx, MAX_NOTES, MidiInfo, RATES, rate};
use crate::dsp::Rng;
use crate::graph::View;
use crate::music::{Key, MAX_TICK, Note, PPQ};
use crate::params::{Curve::*, Defs, Unit, choice, p, pct};
use std::cell::RefCell;

const PARAMS: Defs = &[
    p("Balls", "Count", 1.0, 16.0, 4.0, Int, Unit::None),
    p("Balls", "Size", 0.02, 0.15, 0.05, Lin, Unit::Pct),
    choice("Balls", "Collide", &["Off", "On"], 1),
    p("Balls", "Seed", 0.0, 99.0, 1.0, Int, Unit::None),
    // The range of the heights at the throw. The two can also be the other way round.
    pct("Throw", "Lowest", 0.45),
    pct("Throw", "Highest", 0.9),
    p("Throw", "Speed", 0.0, 4.0, 0.7, Lin, Unit::None),
    choice("Throw", "Direction", &["Sideways", "Random"], 0),
    p("Motion", "Gravity", 0.0, 30.0, 2.5, Cube, Unit::None),
    p("Motion", "Bounce", 0.3, 1.0, 1.0, Lin, Unit::Pct),
    // The number of bars after which the balls are thrown again.
    choice("Motion", "Restart", &["Off", "1", "2", "4", "8", "16"], 0),
    p("Piano", "Lowest", 21.0, 96.0, 48.0, Int, Unit::Pitch),
    p("Piano", "Octaves", 1.0, 6.0, 3.0, Int, Unit::None),
    choice("Piano", "Keys", &["Scale", "White", "All"], 0),
    choice("Notes", "Length", RATES, 6),
    pct("Notes", "Velocity", 0.85),
    // How much the velocity depends on the speed of the impact.
    pct("Notes", "Dynamics", 0.6),
    choice("Notes", "Quantize", GRIDS, 0),
];
const GRIDS: &[&str] = &["Off", "1/4", "1/8", "1/8T", "1/16", "1/16T", "1/32"];
const GRID_TICKS: [i64; 7] = [1, 480, 240, 160, 120, 80, 60];

pub static INFO: MidiInfo = MidiInfo {
    name: "Bouncing Ball Sequencer",
    params: PARAMS,
    presets: &[
        ("Four Balls", &[]),
        ("Dropped Marbles", &[
            ("balls.count", 6.0), ("balls.size", 0.03), ("motion.gravity", 8.0), ("motion.bounce", 0.8), ("motion.restart", 2.0),
            ("throw.speed", 0.5), ("notes.length", 9.0), ("notes.dynamics", 0.9),
        ]),
        ("Slow Balloons", &[
            ("balls.count", 3.0), ("balls.size", 0.12), ("motion.gravity", 0.5), ("throw.speed", 0.3), ("notes.length", 1.0),
            ("piano.octaves", 2.0),
        ]),
        ("On the Grid", &[
            ("balls.count", 5.0), ("motion.gravity", 5.0), ("notes.quantize", 4.0), ("notes.length", 9.0), ("motion.restart", 3.0),
        ]),
        ("Pinball", &[
            ("balls.count", 9.0), ("balls.size", 0.08), ("throw.speed", 2.5), ("motion.gravity", 6.0), ("piano.octaves", 4.0),
            ("notes.length", 9.0), ("notes.velocity", 0.75),
        ]),
        ("One Ball Bass", &[
            ("balls.count", 1.0), ("piano.lowest", 28.0), ("piano.octaves", 1.0), ("throw.lowest", 0.3), ("throw.highest", 0.6), ("throw.speed", 0.9),
            ("notes.quantize", 2.0),
        ]),
        ("Weightless", &[
            ("balls.count", 6.0), ("motion.gravity", 0.0), ("throw.direction", 1.0), ("throw.lowest", 0.0), ("throw.highest", 1.0),
            ("notes.length", 4.0),
        ]),
    ],
    graphs: &[],
    apply,
};

/// The width of the space, for a height of 1.
const WIDTH: f32 = 3.0;
const STEP: i64 = 5;
/// Seconds do not matter here: this is the length of a step in beats.
const DT: f32 = STEP as f32 / PPQ as f32;
/// The steps between two stored states, which is one beat.
const STORE: i64 = PPQ / STEP;
/// A ball whose next jump would be shorter than this, in beats, stays on the floor.
const SHORTEST: f32 = 40.0 / PPQ as f32;
/// The simulations that are kept.
const KEPT: usize = 16;

#[derive(Clone)]
struct Ball {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
}

struct Hit {
    /// In ticks from the throw.
    at: i64,
    /// The place on the keyboard, from 0 to 1.
    x: f32,
    /// Relative to a fall through the whole height, or to the throw if that is faster.
    speed: f32,
}

/// The parameters on which the motion depends.
#[derive(Clone, Copy, PartialEq)]
struct Setup {
    count: usize,
    radius: f32,
    collide: bool,
    seed: u32,
    lowest: f32,
    highest: f32,
    speed: f32,
    /// Whether the balls are thrown in all directions, or only to the left and right.
    around: bool,
    gravity: f32,
    bounce: f32,
}

impl Setup {
    fn of(v: &View) -> Self {
        Self {
            count: v.get("balls.count") as usize,
            radius: v.get("balls.size"),
            collide: v.get("balls.collide") > 0.5,
            seed: v.get("balls.seed") as u32,
            lowest: v.get("throw.lowest"),
            highest: v.get("throw.highest"),
            speed: v.get("throw.speed"),
            around: v.get("throw.direction") > 0.5,
            gravity: v.get("motion.gravity"),
            bounce: v.get("motion.bounce"),
        }
    }

    /// The balls at the throw.
    fn balls(&self) -> Vec<Ball> {
        let mut r = Rng::new(self.seed + 1);
        // The first numbers after similar seeds are similar.
        (0..8).for_each(|_| {
            r.next();
        });
        let mut out: Vec<Ball> = vec![];
        let d = self.radius;
        for _ in 0..self.count {
            let mut new = || {
                let x = d + r.uni() * (WIDTH - 2.0 * d);
                let y = d + (1.0 - 2.0 * d) * (self.lowest + (self.highest - self.lowest) * r.uni());
                let side = r.bi();
                if !self.around {
                    return Ball { x, y, vx: side * self.speed, vy: 0.0 };
                }
                // No ball is slower than half of the speed, as it could stay in place without gravity.
                let speed = self.speed * (0.5 + 0.5 * side.abs());
                let (up, along) = (r.uni() * std::f32::consts::TAU).sin_cos();
                Ball { x, y, vx: along * speed, vy: up * speed }
            };
            // A place without another ball, if one is found.
            let mut ball = new();
            for _ in 0..30 {
                if out.iter().all(|b| (b.x - ball.x).hypot(b.y - ball.y) > 2.0 * d) {
                    break;
                }
                ball = new();
            }
            out.push(ball);
        }
        out
    }

    /// Moves all balls by a step. `hit` receives the part of the step, the place and the speed of
    /// each impact on the floor.
    fn step(&self, balls: &mut [Ball], mut hit: impl FnMut(f32, f32, f32)) {
        let (r, g) = (self.radius, self.gravity);
        for b in balls.iter_mut() {
            let (mut left, start) = (DT, b.x);
            // More impacts than this do not fit into a step, because of the shortest jump.
            for _ in 0..4 {
                let above = (b.y - r).max(0.0);
                if above == 0.0 && b.vy == 0.0 {
                    b.y = r;
                    break;
                }
                let speed = (b.vy * b.vy + 2.0 * g * above).sqrt();
                // Without gravity, the floor is only reached by balls that move down.
                let fall = match b.vy {
                    vy if vy < 0.0 => 2.0 * above / (speed - vy),
                    _ if g == 0.0 => f32::INFINITY,
                    vy => (vy + speed) / g,
                };
                if fall > left {
                    b.y += b.vy * left - 0.5 * g * left * left;
                    b.vy -= g * left;
                    break;
                }
                left -= fall;
                b.y = r;
                if 2.0 * speed / g < SHORTEST {
                    b.vy = 0.0;
                    break;
                }
                let x = fold(start + b.vx * (DT - left), r).0;
                hit(1.0 - left / DT, x / WIDTH, (speed / (2.0 * g).sqrt().max(self.speed)).min(1.0));
                b.vy = speed * self.bounce;
                if 2.0 * b.vy / g < SHORTEST {
                    b.vy = 0.0;
                }
            }
            // The walls and the ceiling.
            let (x, turned) = fold(start + b.vx * DT, r);
            b.x = x;
            if turned {
                b.vx = -b.vx;
            }
            if b.y > 1.0 - r {
                // The energy of the height above the ceiling is kept as speed.
                b.vy = -(b.vy * b.vy + 2.0 * g * (b.y - (1.0 - r))).sqrt();
                b.y = 1.0 - r;
            }
        }
        if !self.collide {
            return;
        }
        for i in 1..balls.len() {
            let (first, rest) = balls.split_at_mut(i);
            let b = &mut rest[0];
            for a in first {
                let (dx, dy) = (b.x - a.x, b.y - a.y);
                let far = (dx * dx + dy * dy).sqrt();
                if far >= 2.0 * r || far < 1e-6 {
                    continue;
                }
                let (nx, ny) = (dx / far, dy / far);
                let toward = (a.vx - b.vx) * nx + (a.vy - b.vy) * ny;
                // Balls that are already moving apart are left alone.
                if toward > 0.0 {
                    let k = toward * (1.0 + self.bounce) * 0.5;
                    (a.vx, a.vy) = (a.vx - k * nx, a.vy - k * ny);
                    (b.vx, b.vy) = (b.vx + k * nx, b.vy + k * ny);
                }
            }
        }
    }
}

/// The place after a reflection at a wall, and whether there was one.
fn fold(x: f32, r: f32) -> (f32, bool) {
    let y = if x < r { 2.0 * r - x } else if x > WIDTH - r { 2.0 * (WIDTH - r) - x } else { x };
    (y.clamp(r, WIDTH - r), y != x)
}

struct Simulation {
    setup: Setup,
    balls: Vec<Ball>,
    steps: i64,
    /// In the order of the steps.
    hits: Vec<Hit>,
    /// The balls after each [`STORE`] steps.
    states: Vec<Vec<Ball>>,
}

impl Simulation {
    fn new(setup: Setup) -> Self {
        Self { setup, balls: setup.balls(), steps: 0, hits: vec![], states: vec![] }
    }

    /// Continues up to a time in ticks.
    fn extend(&mut self, to: i64) {
        while self.steps * STEP <= to {
            if self.steps % STORE == 0 {
                self.states.push(self.balls.clone());
            }
            let at = self.steps * STEP;
            let hits = &mut self.hits;
            self.setup.step(&mut self.balls, |part, x, speed| {
                hits.push(Hit { at: at + ((part * STEP as f32) as i64).min(STEP - 1), x, speed });
            });
            self.steps += 1;
        }
    }

    /// The impacts before a time. Within a step they are not in order.
    fn until(&self, t: i64) -> impl Iterator<Item = &Hit> {
        self.hits.iter().take_while(move |h| h.at < t + STEP).filter(move |h| h.at < t)
    }

    /// The balls at a time for which [`extend`](Self::extend) was called.
    fn at(&self, t: i64) -> Vec<Ball> {
        let steps = t / STEP;
        let mut balls = self.states[(steps / STORE) as usize].clone();
        (0..steps % STORE).for_each(|_| self.setup.step(&mut balls, |_, _, _| {}));
        balls
    }
}

/// Calls `f` with the simulation for the parameters, computed up to a time in ticks.
fn simulated<R>(v: &View, to: i64, f: impl FnOnce(&Simulation) -> R) -> R {
    thread_local! {
        /// The one that was used last is at the end.
        static ALL: RefCell<Vec<Simulation>> = const { RefCell::new(vec![]) };
    }
    let setup = Setup::of(v);
    ALL.with_borrow_mut(|all| {
        let old = all.iter().position(|s| s.setup == setup).map(|i| all.remove(i));
        let mut s = old.unwrap_or_else(|| Simulation::new(setup));
        s.extend(to.min(MAX_TICK));
        let result = f(&s);
        if all.len() >= KEPT {
            all.remove(0);
        }
        all.push(s);
        result
    })
}

/// The keys from left to right.
fn keys(v: &View, key: Key) -> Vec<u8> {
    let low = v.get("piano.lowest") as i32;
    let kind = v.get("piano.keys") as usize;
    let c_major = Key { root: 0, scale: 1 };
    let used = |p: &u8| match kind {
        0 => key.contains(*p),
        1 => c_major.contains(*p),
        _ => true,
    };
    (low..=low + 12 * v.get("piano.octaves") as i32).filter_map(|p| u8::try_from(p).ok()).filter(|p| *p < 128).filter(used).collect()
}

fn key_at(x: f32, count: usize) -> usize {
    ((x * count as f32) as usize).min(count - 1)
}

/// The time between two throws, in ticks.
fn period(v: &View, ctx: &Ctx) -> i64 {
    match v.get("motion.restart") as u32 {
        0 => MAX_TICK,
        n => (1 << (n - 1)) * ctx.beats as i64 * PPQ,
    }
}

/// The time of a note: that of the impact, or the next one on the grid.
fn on_grid(v: &View, t: i64) -> i64 {
    let grid = GRID_TICKS[v.get("notes.quantize") as usize];
    (t + grid - 1) / grid * grid
}

fn apply(notes: &[Note], v: &View, ctx: &Ctx, out: &mut Vec<Note>) {
    if ctx.clips.is_empty() {
        return out.extend(notes.iter().cloned());
    }
    let (keys, period) = (keys(v, ctx.key), period(v, ctx));
    let len = rate(v.get("notes.length"));
    let (level, dynamics) = (v.get("notes.velocity") * 127.0, v.get("notes.dynamics"));
    let longest = ctx.clips.iter().map(|c| c.1 - c.0).max().unwrap_or(0);
    simulated(v, period.min(longest), |s| {
        for (start, end) in &ctx.clips {
            for from in (*start..*end).step_by(period as usize) {
                let limit = period.min(end - from);
                for h in s.until(limit) {
                    let at = from + on_grid(v, h.at);
                    if at >= *end {
                        continue;
                    }
                    if out.len() >= MAX_NOTES {
                        return;
                    }
                    let vel = level * (1.0 - dynamics + dynamics * h.speed);
                    let vel = vel.round().clamp(1.0, 127.0) as u8;
                    out.push(Note::new(at, len.min(end - at), keys[key_at(h.x, keys.len())], vel));
                }
            }
        }
    });
}

/// What is seen at a moment.
pub struct Scene {
    /// The places of the balls from the left and from the bottom, as parts of the space.
    pub balls: Vec<(f32, f32)>,
    /// The radius as a part of the width and of the height.
    pub radius: (f32, f32),
    /// The pitches of the keys, and how recently each was struck, from 1 down to 0.
    pub keys: Vec<(u8, f32)>,
}

/// The balls at a time of the song in ticks, before swing. There are none outside of the clips.
pub fn scene(v: &View, ctx: &Ctx, at: i64) -> Scene {
    /// The time in ticks for which a key is lit.
    const LIT: i64 = 240;
    let r = v.get("balls.size");
    let mut keys: Vec<(u8, f32)> = keys(v, ctx.key).into_iter().map(|p| (p, 0.0)).collect();
    let mut balls = vec![];
    if let Some(clip) = ctx.clips.iter().find(|c| (c.0..c.1).contains(&at)) {
        let t = (at - clip.0) % period(v, ctx);
        simulated(v, t, |s| {
            for h in s.until(t + 1) {
                let since = t - on_grid(v, h.at);
                if (0..LIT).contains(&since) {
                    let i = key_at(h.x, keys.len());
                    keys[i].1 = keys[i].1.max(1.0 - since as f32 / LIT as f32);
                }
            }
            balls = s.at(t).iter().map(|b| (b.x / WIDTH, b.y)).collect();
        });
    }
    Scene { balls, radius: (r / WIDTH, r), keys }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::midi::{MidiKind, MidiSlot};

    fn slot(changes: &[(&str, f32)]) -> MidiSlot {
        MidiSlot { kind: MidiKind::BouncingBalls, on: true, values: crate::params::with_changes(PARAMS, changes) }
    }
    fn ctx(len: i64) -> Ctx {
        Ctx { bpm: 120.0, beats: 4, key: Key { root: 9, scale: 0 }, clips: vec![(0, len)] }
    }
    fn view(s: &MidiSlot) -> View<'_> {
        View { defs: PARAMS, v: &s.values, whole: true }
    }

    #[test]
    fn a_ball_bounces_evenly_without_losses() {
        let s = slot(&[("balls.count", 1.0), ("throw.speed", 0.0)]);
        let n = s.apply(&[], &ctx(PPQ * 400));
        let h = Setup::of(&view(&s)).balls()[0].y - 0.05;
        let jump = 2.0 * (2.0 * h / 2.5).sqrt() * PPQ as f32;
        assert!(n.len() > 100);
        for (i, n) in n.iter().enumerate() {
            let want = jump * (i as f32 + 0.5);
            assert!((n.start as f32 - want).abs() < 4.0, "{i}: {} {want}", n.start);
        }
        // With losses, the jumps get shorter and end.
        let n = slot(&[("balls.count", 1.0), ("throw.speed", 0.0), ("motion.bounce", 0.7)]).apply(&[], &ctx(PPQ * 400));
        let gaps: Vec<i64> = n.windows(2).map(|w| w[1].start - w[0].start).collect();
        assert!(gaps.len() > 3 && gaps.windows(2).all(|w| w[1] < w[0]) && n.last().unwrap().start < PPQ * 20);
    }

    #[test]
    fn balls_fly_evenly_without_gravity() {
        let s = slot(&[("balls.count", 1.0), ("motion.gravity", 0.0), ("throw.direction", 1.0)]);
        let ball = &Setup::of(&view(&s)).balls()[0];
        let n = s.apply(&[], &ctx(PPQ * 400));
        let turn = 2.0 * 0.9 / ball.vy.abs() * PPQ as f32;
        assert!(n.len() > 10);
        for (i, w) in n.windows(2).enumerate() {
            let gap = (w[1].start - w[0].start) as f32;
            assert!((gap - turn).abs() < 4.0, "{i}: {gap} {turn}");
        }
        // The floor is never reached by balls that are thrown sideways.
        assert!(slot(&[("balls.count", 1.0), ("motion.gravity", 0.0)]).apply(&[], &ctx(PPQ * 400)).is_empty());
    }

    #[test]
    fn throws_are_within_the_settings() {
        for (a, b) in [(0.2, 0.4), (0.4, 0.2), (1.0, 1.0), (0.0, 0.0)] {
            for seed in 0..30 {
                let at = [("balls.count", 16.0), ("balls.seed", seed as f32), ("throw.lowest", a), ("throw.highest", b)];
                let s = slot(&[&at[..], &[("throw.direction", 1.0)]].concat());
                let balls = Setup::of(&view(&s)).balls();
                let (lo, hi) = (0.05 + 0.9 * a.min(b) - 1e-4, 0.05 + 0.9 * a.max(b) + 1e-4);
                assert!(balls.iter().all(|b| (lo..=hi).contains(&b.y) && (0.349..0.701).contains(&b.vx.hypot(b.vy))));
                assert!(balls.iter().any(|b| b.vy > 0.0) && balls.iter().any(|b| b.vy < 0.0));
                assert!(Setup::of(&view(&slot(&at))).balls().iter().all(|b| b.vy == 0.0));
            }
        }
    }

    #[test]
    fn energy_is_kept_in_collisions() {
        energy_is_kept(&[]);
        energy_is_kept(&[("motion.gravity", 0.0), ("throw.direction", 1.0)]);
        energy_is_kept(&[("motion.gravity", 0.001), ("throw.direction", 1.0)]);
    }

    fn energy_is_kept(changes: &[(&str, f32)]) {
        let s = slot(&[&[("balls.count", 12.0), ("balls.size", 0.08), ("throw.speed", 1.0)], changes].concat());
        let setup = Setup::of(&view(&s));
        let mut balls = setup.balls();
        let energy = |b: &[Ball]| b.iter().map(|b| 0.5 * (b.vx * b.vx + b.vy * b.vy) + setup.gravity * b.y).sum::<f32>();
        let before = energy(&balls);
        for _ in 0..100_000 {
            setup.step(&mut balls, |_, _, _| {});
            assert!(balls.iter().all(|b| (0.0..=WIDTH).contains(&b.x) && (0.0..=1.0).contains(&b.y)));
        }
        let after = energy(&balls);
        assert!((after / before - 1.0).abs() < 0.01, "{before} {after}");
    }

    #[test]
    fn notes_are_in_the_scale_and_on_the_grid_and_repeat() {
        let bar = PPQ * 4;
        let n = slot(&[("notes.quantize", 4.0), ("motion.restart", 2.0)]).apply(&[], &ctx(bar * 8));
        assert!(n.iter().all(|n| n.start % 120 == 0 && ctx(0).key.contains(n.pitch) && (48..=84).contains(&n.pitch)));
        let part = |i: i64| {
            let inside = n.iter().filter(move |n| (i * bar * 2..(i + 1) * bar * 2).contains(&n.start));
            inside.map(|n| (n.start - i * bar * 2, n.pitch)).collect::<Vec<_>>()
        };
        // The first notes of a part can be late ones of the part before.
        assert!(part(1).len() > 4 && part(1) == part(2) && part(2) == part(3));
    }

    #[test]
    fn struck_keys_are_lit() {
        for q in [0.0, 2.0] {
            let s = slot(&[("notes.quantize", q)]);
            let c = ctx(PPQ * 64);
            for n in s.apply(&[], &c) {
                let scene = scene(&view(&s), &c, n.start);
                assert!(scene.keys.iter().any(|k| *k == (n.pitch, 1.0)), "{n:?}");
            }
        }
    }

    #[test]
    fn balls_are_only_in_clips_and_notes_are_ignored() {
        let s = slot(&[]);
        let c = Ctx { clips: vec![(960, 9600), (20000, 26000)], ..ctx(0) };
        let n = s.apply(&[], &c);
        let inside = |n: &Note| c.clips.iter().any(|c| n.start >= c.0 && n.end() <= c.1);
        assert!(!n.is_empty() && n.iter().all(inside));
        assert_eq!(s.apply(&[Note::new(1000, 100, 60, 90)], &c), n);
        // Each clip starts with the same throw.
        let first = |from: i64| n.iter().filter(move |n| (from..from + 5000).contains(&n.start)).map(move |n| (n.start - from, n.pitch));
        assert!(first(960).eq(first(20000)));
        assert!(scene(&view(&s), &c, 15000).balls.is_empty() && scene(&view(&s), &c, 960).balls.len() == 4);
        // Keys that are played live are heard.
        let held = [Note::new(5, 100, 60, 90)];
        assert_eq!(s.apply(&held, &Ctx { clips: vec![], ..c }), held);
    }

    /// The picture does not depend on what was computed before.
    #[test]
    fn scenes_are_repeatable() {
        let (s, c) = (slot(&[]), ctx(MAX_TICK));
        let late = scene(&view(&s), &c, 54321).balls;
        s.apply(&[], &ctx(PPQ * 1000));
        scene(&view(&s), &c, 17);
        assert_eq!(late, scene(&view(&s), &c, 54321).balls);
    }
}
