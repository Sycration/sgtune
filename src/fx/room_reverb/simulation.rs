//! The simulation of a room: from the settings to four impulse responses.
//!
//! The model follows the Room Builder of LSP Plugins (`RayTrace3D` and `raytrace.cpp` in
//! lsp-dsp-units, (C) Vladimir Sadovnikov, LGPL-3.0-or-later): waves are followed from a source
//! from wall to wall, lose a part at each material, and are added to the response of each
//! microphone with its delay and the gain of its direction. The microphone arrangements and
//! patterns are those of `rt_configure_capture` and `RayTrace3D::capture`. The following is
//! different:
//!
//! - The rooms are convex and described by planes, so no meshes are needed.
//! - Early reflections are found with image sources and are exact. Rays are used for what is
//!   scattered and for the late part. At each wall, a ray is seen by all microphones, which gives
//!   a dense response with a few hundred rays.
//! - Absorption depends on the frequency, in four bands, and the air is included.

use crate::dsp::{OnePole, Rng};
use std::f32::consts::{PI, TAU};

/// The longest response in seconds.
pub const LONGEST: f32 = 6.0;
/// The speed of sound in m/s.
const SPEED: f32 = 343.0;
pub const BANDS: usize = 4;
/// The centres of the bands and the frequencies between them, in Hz.
pub const CENTRES: [f32; BANDS] = [125.0, 500.0, 2000.0, 8000.0];
const SPLITS: [f32; BANDS - 1] = [250.0, 1000.0, 4000.0];
/// The loss of energy in air per metre, at 20 °C and 50% humidity.
pub const AIR: [f32; BANDS] = [0.0001, 0.0006, 0.0021, 0.023];

/// Rays are stopped, and responses end, at this part of the energy (-70 dB).
const END: f32 = 1e-7;
/// The aim for the number of late reflections per second.
const DENSITY: f32 = 20000.0;
/// The most image sources for each source.
const IMAGES: usize = 40000;

pub const SHAPES: &[&str] = &["Box", "Gabled", "Fan", "Octagon", "Dome"];
pub const MATERIALS: &[&str] = &[
    "Concrete", "Brick", "Marble", "Glass", "Wood", "Gypsum", "Carpet", "Velvet", "Mineral Wool", "Audience", "Water", "Open",
];
/// The absorbed part of the energy in each band: common values for the materials.
pub const ABSORPTION: [[f32; BANDS]; 12] = [
    [0.01, 0.015, 0.02, 0.03],
    [0.03, 0.03, 0.05, 0.07],
    [0.01, 0.01, 0.02, 0.02],
    [0.35, 0.18, 0.07, 0.04],
    [0.28, 0.17, 0.10, 0.11],
    [0.29, 0.05, 0.07, 0.09],
    [0.02, 0.14, 0.60, 0.65],
    [0.14, 0.55, 0.70, 0.65],
    [0.25, 0.85, 0.95, 0.95],
    [0.39, 0.80, 0.94, 0.87],
    [0.01, 0.01, 0.02, 0.03],
    [1.0, 1.0, 1.0, 1.0],
];
pub const SETUPS: &[&str] = &["XY", "AB", "ORTF", "MS"];
pub const PATTERNS: &[&str] = &["Cardioid", "Supercardioid", "Hypercardioid", "Figure-8", "Omni"];
/// The gain in all directions and the gain along the axis.
const GAINS: [(f32, f32); 5] = [(0.5, 0.5), (1.0 / 3.0, 2.0 / 3.0), (0.2, 0.8), (0.0, 1.0), (1.0, 0.0)];

/// Everything on which the response depends. Positions are parts of the length and width; with a
/// view along the length, a higher second part is further to the left.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Settings {
    pub shape: usize,
    /// Length, width and height in metres.
    pub size: V,
    pub scatter: f32,
    /// The materials of the walls, the floor and the ceiling.
    pub materials: [usize; 3],
    pub source: (f32, f32),
    /// The distance between the left and right source in metres.
    pub spread: f32,
    pub mic: (f32, f32),
    pub setup: usize,
    pub pattern: usize,
    /// The angle between the microphones in degrees.
    pub angle: f32,
    /// The distance between the microphones of an AB pair in metres.
    pub spacing: f32,
    /// The level of the direct sound.
    pub direct: f32,
}

/// The responses from left to left, left to right, right to left and right to right.
pub type Responses = [Vec<f32>; 4];

type V = [f32; 3];

fn add(a: V, b: V, k: f32) -> V {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k]
}
fn dot(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
/// The direction and the length.
fn unit(a: V) -> (V, f32) {
    let len = dot(a, a).sqrt().max(1e-6);
    (a.map(|x| x / len), len)
}

struct Face {
    /// Points into the room.
    normal: V,
    offset: f32,
    /// Wall, floor or ceiling.
    part: usize,
}

impl Face {
    fn new(point: V, normal: V, part: usize) -> Self {
        let normal = unit(normal).0;
        Self { normal, offset: -dot(normal, point), part }
    }
    fn height(&self, p: V) -> f32 {
        dot(self.normal, p) + self.offset
    }
}

/// A convex room. The length is along x, from 0, the width is around y = 0, and the floor is at 0.
fn faces(s: &Settings) -> Vec<Face> {
    let [l, w, h] = s.size;
    let mut f = vec![Face::new([0.0; 3], [0.0, 0.0, 1.0], 1)];
    let wall = |p: V, n: V| Face::new(p, n, 0);
    let ends = [wall([0.0; 3], [1.0, 0.0, 0.0]), wall([l, 0.0, 0.0], [-1.0, 0.0, 0.0])];
    let sides = [-1.0, 1.0].map(|k| wall([0.0, k * w / 2.0, 0.0], [0.0, -k, 0.0]));
    let flat = Face::new([0.0, 0.0, h], [0.0, 0.0, -1.0], 2);
    match s.shape {
        0 => f.extend(ends.into_iter().chain(sides).chain([flat])),
        1 => {
            f.extend(ends.into_iter().chain(sides));
            f.extend([-1.0, 1.0].map(|k| Face::new([0.0, 0.0, h], [0.0, -k * (1.0 - EAVES) * h, -w / 2.0], 2)));
        }
        2 => {
            let slope = w * (1.0 - NARROW) / 2.0;
            f.extend(ends);
            f.extend([-1.0, 1.0].map(|k| wall([l, k * w / 2.0, 0.0], [slope, -k * l, 0.0])));
            f.push(flat);
        }
        _ => {
            // Planes that touch an ellipse, and an ellipsoid above the walls of the dome.
            let dome = s.shape == 4;
            for (cos, sin) in (0..8).map(|i| (TAU * i as f32 / 8.0).sin_cos()).map(|(s, c)| (c, s)) {
                let at = |r: f32, z: f32| [l / 2.0 + r * cos * l / 2.0, r * sin * w / 2.0, z];
                let out = [-cos / (l / 2.0), -sin / (w / 2.0)];
                f.push(wall(at(1.0, 0.0), [out[0], out[1], 0.0]));
                if dome {
                    let (up, side) = (40f32.to_radians()).sin_cos();
                    let rise = h * (1.0 - DRUM);
                    f.push(Face::new(at(side, h * DRUM + rise * up), [out[0] * side, out[1] * side, -up / rise], 2));
                }
            }
            f.push(flat);
        }
    }
    f
}

/// The height of the side walls of the gabled room and of the dome, and the width of the narrow
/// end of the fan, as parts of the whole.
const EAVES: f32 = 0.6;
const DRUM: f32 = 0.4;
const NARROW: f32 = 0.45;

/// Half of the width of the room at a part of its length, from 0 to 1.
pub fn outline(shape: usize, x: f32) -> f32 {
    match shape {
        0 | 1 => 1.0,
        2 => NARROW + (1.0 - NARROW) * x,
        // An octagon around a circle: its corners are at tan(22.5°).
        _ => (std::f32::consts::SQRT_2 - (2.0 * x - 1.0).abs()).min(1.0),
    }
}

/// The volume and the areas of the walls, the floor and the ceiling. The curved parts are
/// approximations.
pub fn measures(shape: usize, [l, w, h]: V) -> (f32, [f32; 3]) {
    let floor = l * w;
    match shape {
        0 => (floor * h, [2.0 * h * (l + w), floor, floor]),
        1 => {
            let roof = 2.0 * l * (w / 2.0).hypot((1.0 - EAVES) * h);
            (floor * h * (1.0 + EAVES) / 2.0, [2.0 * l * h * EAVES + w * h * (1.0 + EAVES), floor, roof])
        }
        2 => {
            let floor = floor * (1.0 + NARROW) / 2.0;
            let side = l.hypot(w * (1.0 - NARROW) / 2.0);
            (floor * h, [h * (w * (1.0 + NARROW) + 2.0 * side), floor, floor])
        }
        _ => {
            let floor = floor * 0.8284;
            let around = 1.657 * (l + w);
            if shape == 3 {
                return (floor * h, [around * h, floor, floor]);
            }
            let (a, b, c) = (l / 2.0, w / 2.0, h * (1.0 - DRUM));
            let mean = (((a * b).powf(1.6) + (a * c).powf(1.6) + (b * c).powf(1.6)) / 3.0).powf(1.0 / 1.6);
            (floor * h * (DRUM + (1.0 - DRUM) * 0.72), [around * h * DRUM, floor, TAU * mean * 1.05])
        }
    }
}

/// The time for a fall of 60 dB in each band, by the formula of Eyring.
pub fn decay_times(shape: usize, size: V, materials: [usize; 3]) -> [f32; BANDS] {
    let (volume, areas) = measures(shape, size);
    let all: f32 = areas.iter().sum();
    std::array::from_fn(|b| {
        let lost: f32 = areas.iter().zip(materials).map(|(a, m)| a * ABSORPTION[m][b]).sum();
        let mean = (lost / all).min(0.999);
        24.0 * 10f32.ln() * volume / (SPEED * (-all * (1.0 - mean).ln() + 4.0 * AIR[b] * volume))
    })
}

struct Mic {
    at: V,
    /// The gain in all directions, and the vector whose product with the direction is added.
    all: f32,
    axis: V,
}

struct Room {
    faces: Vec<Face>,
    /// The part of the energy that is left after each kind of face.
    kept: [[f32; BANDS]; 3],
    scatter: f32,
}

impl Room {
    /// The face that is reached from a point inside, and its distance.
    fn hit(&self, p: V, dir: V) -> (usize, f32) {
        let mut best = (0, f32::MAX);
        for (i, f) in self.faces.iter().enumerate() {
            let toward = -dot(f.normal, dir);
            if toward > 1e-6 {
                let t = f.height(p).max(0.0) / toward;
                if t < best.1 {
                    best = (i, t);
                }
            }
        }
        best
    }

    /// The closest point that is not in or behind a wall.
    fn inside(&self, mut p: V) -> V {
        for _ in 0..20 {
            for f in &self.faces {
                p = add(p, f.normal, (0.2 - f.height(p)).max(0.0));
            }
        }
        p
    }

    /// Whether the last image source is seen from a point through all faces of its path.
    fn seen(&self, mut p: V, path: &[(usize, V)]) -> bool {
        path.iter().rev().all(|(face, image)| {
            let dir = unit(add(*image, p, -1.0)).0;
            let (hit, t) = self.hit(p, dir);
            p = add(p, dir, t);
            hit == *face
        })
    }

    /// Calls `found` for the path of each image source up to an order. The path has the faces and
    /// the images behind them; `at` is the last one.
    fn images(&self, at: V, order: usize, path: &mut Vec<(usize, V)>, found: &mut impl FnMut(&[(usize, V)])) {
        if !path.is_empty() {
            found(path);
        }
        if path.len() == order {
            return;
        }
        let last = path.last().map(|p| p.0);
        for (i, f) in self.faces.iter().enumerate() {
            let height = f.height(at);
            if Some(i) != last && height > 0.0 {
                let image = add(at, f.normal, -2.0 * height);
                path.push((i, image));
                self.images(image, order, path, found);
                path.pop();
            }
        }
    }
}

/// The impulses of each band and path.
struct Trains {
    sr: f32,
    /// The time of the direct sound, which is the start of the response.
    start: f32,
    x: [[Vec<f32>; 4]; BANDS],
}

impl Trains {
    /// Adds a wave with an energy per band, which has gone `far` metres. The direct sound has the
    /// energy 1 after a metre.
    fn put(&mut self, path: usize, far: f32, energy: &[f32; BANDS], gain: f32) {
        let i = ((far / SPEED - self.start).max(0.0) * self.sr).round() as usize;
        if i >= self.x[0][path].len() {
            return;
        }
        for b in 0..BANDS {
            self.x[b][path][i] += (energy[b] * (-AIR[b] * far).exp()).sqrt() * gain;
        }
    }
}

fn times(a: &[f32; BANDS], b: &[f32; BANDS]) -> [f32; BANDS] {
    std::array::from_fn(|i| a[i] * b[i])
}

/// Follows the sound through the room.
fn trace(s: &Settings, sr: f32) -> Trains {
    let kept = s.materials.map(|m| ABSORPTION[m].map(|a| 1.0 - a));
    let room = Room { faces: faces(s), kept, scatter: s.scatter };
    let [l, w, h] = s.size;
    let place = |(x, y): (f32, f32), z: f32| room.inside([x * l, (y - 0.5) * w, z.min(h * 0.6)]);
    let (source, mic) = (place(s.source, 1.5), place(s.mic, 1.7));
    // The microphones and the two sources face each other.
    let (front, apart) = unit([source[0] - mic[0], source[1] - mic[1], 0.0]);
    let front = if apart < 0.01 { [-1.0, 0.0, 0.0] } else { front };
    let left = [-front[1], front[0], 0.0];
    let sources = [0.5, -0.5].map(|k| room.inside(add(source, left, k * s.spread)));
    let mics = [1.0, -1.0].map(|side: f32| {
        let (all, along) = GAINS[s.pattern];
        let (sin, cos) = (side * s.angle.to_radians() / 2.0).sin_cos();
        let turned = add(front.map(|x| x * cos), left, sin);
        let (off, axis) = match s.setup {
            0 => (0.0, turned.map(|x| x * along)),
            1 => (s.spacing / 2.0, front.map(|x| x * along)),
            // The ears of a head are 15 cm apart.
            2 => (0.075, turned.map(|x| x * along)),
            // The sum and the difference with a figure-8 microphone that points to the left.
            _ => (0.0, add(front.map(|x| x * along), left, side)),
        };
        Mic { at: room.inside(add(mic, left, side * off)), all, axis }
    });
    let paths = || (0..2).flat_map(|a| (0..2).map(move |b| (a, b)));
    let distance = |(a, b): (usize, usize)| unit(add(sources[a], mics[b].at, -1.0)).1.max(0.3);
    let nearest = paths().map(distance).fold(f32::MAX, f32::min);

    let (volume, areas) = measures(s.shape, s.size);
    let area: f32 = areas.iter().sum();
    let slowest = decay_times(s.shape, s.size, s.materials).into_iter().fold(0.0, f32::max);
    // Parts of the sound can last longer than the mean, for example between two hard walls.
    let longest = (slowest * 2.0 + 0.3).min(LONGEST);
    let n = (longest * sr) as usize;
    let empty = || std::array::from_fn(|_| vec![0.0; n]);
    let mut out = Trains { sr, start: nearest / SPEED, x: std::array::from_fn(|_| empty()) };
    // The part of the energy that is reflected as by a mirror after `k` faces.
    let mirrored = |k: usize| (1.0 - s.scatter).powi(k as i32);

    let count = room.faces.len();
    let order = (1..=6).rev().find(|o| count * (count - 1).pow(o - 1) <= IMAGES).unwrap_or(1) as usize;
    let mean_path = 4.0 * volume / area;
    let rays = ((DENSITY * mean_path / SPEED) as usize).clamp(300, 3000);
    for (a, source) in sources.iter().enumerate() {
        for (b, mic) in mics.iter().enumerate() {
            let (dir, _) = unit(add(*source, mic.at, -1.0));
            let far = distance((a, b));
            out.put(a * 2 + b, far, &[1.0; BANDS], s.direct * (mic.all + dot(mic.axis, dir)) / far);
        }
        room.images(*source, order, &mut vec![], &mut |path| {
            let image = path[path.len() - 1].1;
            let seen = mics.each_ref().map(|m| room.seen(m.at, path));
            if seen == [false; 2] {
                return;
            }
            let energy = path.iter().fold([mirrored(path.len()); BANDS], |e, f| times(&e, &room.kept[room.faces[f.0].part]));
            for (b, mic) in mics.iter().enumerate().filter(|m| seen[m.0]) {
                let (dir, far) = unit(add(image, mic.at, -1.0));
                out.put(a * 2 + b, far, &energy, (mic.all + dot(mic.axis, dir)) / far);
            }
        });

        let mut rng = Rng::new(77 + a as u32);
        for i in 0..rays {
            // Even directions on a sphere.
            let z = 1.0 - (2 * i + 1) as f32 / rays as f32;
            let (sin, cos) = (i as f32 * 2.399_963_2).sin_cos();
            let flat = (1.0 - z * z).sqrt();
            let (mut p, mut dir) = (*source, [flat * cos, flat * sin, z]);
            let mut energy = [1.0 / rays as f32; BANDS];
            let mut far = 0.0;
            // The number of faces is limited for rays that are caught in a corner.
            for k in 1..20000 {
                let (hit, t) = room.hit(p, dir);
                let face = &room.faces[hit];
                p = add(p, dir, t);
                far += t;
                energy = times(&energy, &room.kept[face.part]);
                let most = energy.iter().zip(AIR).map(|(e, a)| e * (-a * far).exp()).fold(0.0, f32::max);
                if most * rays as f32 <= END || far > longest * SPEED {
                    break;
                }
                // All of this is seen by the microphones as from a dull surface, except for what is
                // already contained in the image sources.
                let part = if k <= order { 1.0 - mirrored(k) } else { 1.0 };
                let sign = if rng.next() & 1 == 0 { 1.0 } else { -1.0 };
                for (b, mic) in mics.iter().enumerate().filter(|_| part > 0.0) {
                    let (from, d) = unit(add(p, mic.at, -1.0));
                    let d = d.max(0.3);
                    let slant = -dot(face.normal, from);
                    let gain = (4.0 * part * slant.max(0.0)).sqrt() / d;
                    out.put(a * 2 + b, far + d, &energy, sign * gain * (mic.all + dot(mic.axis, from)));
                }
                dir = if rng.uni() < room.scatter {
                    dull(face.normal, &mut rng)
                } else {
                    unit(add(dir, face.normal, -2.0 * dot(dir, face.normal))).0
                };
            }
        }
    }

    out
}

/// Computes the responses, without the time that the direct sound takes. The total level does not
/// depend on the room. The same settings always give the same result.
pub fn simulate(s: &Settings, sr: f32) -> Responses {
    let trains = trace(s, sr);
    let (n, nearest) = (trains.x[0][0].len(), trains.start * SPEED);
    let mut done = join(trains.x, sr);
    let energy = |x: &[f32]| x.iter().map(|x| x * x).sum::<f32>();
    // The level at one microphone for equal signals at both sources. A room without reflections is
    // not made louder without limit.
    let total = done.iter().map(|x| energy(x)).sum::<f32>() / 2.0;
    let scale = (LEVEL / total.max(1e-12)).sqrt().min(4.0 * nearest);
    let len = done.iter().map(|x| {
        let mut rest = 0.0;
        x.iter().rposition(|x| {
            rest += x * x;
            rest > total * END
        })
    });
    let len = len.map(|i| i.map_or(1, |i| i + 1)).max().unwrap_or(1);
    let fade = (sr * 0.3) as usize;
    for x in &mut done {
        x.truncate(len);
        x.iter_mut().for_each(|x| *x *= scale);
        if len > n * 9 / 10 {
            // The end was cut off.
            for (i, x) in x.iter_mut().rev().take(fade).enumerate() {
                *x *= i as f32 / fade as f32;
            }
        }
    }
    done
}

/// The energy of the responses at one microphone.
const LEVEL: f32 = 0.5;

/// A random direction from a dull surface, by the law of Lambert.
fn dull(normal: V, rng: &mut Rng) -> V {
    let z = rng.bi();
    let (sin, cos) = (rng.bi() * PI).sin_cos();
    let flat = (1.0 - z * z).max(0.0).sqrt();
    // Rays along the surface are avoided.
    unit(add([flat * cos, flat * sin, z], normal, 1.01)).0
}

/// Joins the bands with filters whose sum is 1, so that equal bands give the impulse itself.
fn join(bands: [[Vec<f32>; 4]; BANDS], sr: f32) -> Responses {
    let k = SPLITS.map(|hz| OnePole::coef(hz, sr));
    let [low, mid, high, top] = bands;
    let mut out = top;
    for (path, out) in out.iter_mut().enumerate() {
        let mut f: [OnePole; BANDS - 1] = Default::default();
        for (i, y) in out.iter_mut().enumerate() {
            *y += f[2].lp(high[path][i] - *y, k[2]);
            *y += f[1].lp(mid[path][i] - *y, k[1]);
            *y += f[0].lp(low[path][i] - *y, k[0]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hall(shape: usize, material: usize) -> Settings {
        Settings {
            shape,
            size: [14.0, 9.0, 6.0],
            scatter: 0.4,
            materials: [material; 3],
            source: (0.25, 0.45),
            spread: 2.0,
            mic: (0.7, 0.55),
            setup: 0,
            pattern: 4,
            angle: 90.0,
            spacing: 1.0,
            direct: 0.0,
        }
    }

    /// The time for a fall of 60 dB, from the fall between -5 dB and -25 dB.
    fn measured(x: &[f32], sr: f32) -> f32 {
        let total: f32 = x.iter().map(|x| x * x).sum();
        let mut rest = total;
        let mut at = [0.0; 2];
        for (i, x) in x.iter().enumerate() {
            for (at, db) in at.iter_mut().zip([-5.0, -25.0]) {
                if *at == 0.0 && rest < total * 10f32.powf(db / 10.0) {
                    *at = i as f32 / sr;
                }
            }
            rest -= x * x;
        }
        (at[1] - at[0]) * 3.0
    }

    #[test]
    fn rooms_decay_as_calculated() {
        for shape in 0..SHAPES.len() {
            for material in [2, 4] {
                let s = hall(shape, material);
                let trains = trace(&s, 48000.0);
                for (band, want) in decay_times(shape, s.size, s.materials).into_iter().enumerate() {
                    let got = measured(&trains.x[band][0], 48000.0);
                    println!("{} {} {band}: {got:.2} s, calculated {want:.2} s", SHAPES[shape], MATERIALS[material]);
                    // Longer ones are cut off.
                    let fine = want > LONGEST / 2.0 || (0.75..1.33).contains(&(got / want));
                    assert!(fine, "{}: {got} s, not {want} s", SHAPES[shape]);
                }
            }
        }
    }

    /// The first reflection in a box is the one from the floor, and its time is known.
    #[test]
    fn the_first_reflection_is_exact() {
        let s = Settings { spread: 0.0, scatter: 0.0, ..hall(0, 0) };
        let x = &simulate(&s, 48000.0)[0];
        let flat = (0.45f32 * 14.0).hypot(0.1 * 9.0);
        let late = (flat.hypot(3.2) - flat.hypot(0.2)) / SPEED * 48000.0;
        let first = x.iter().position(|x| x.abs() > 1e-4).unwrap();
        assert!((first as f32 - late).abs() <= 1.5, "{first}, not {late}");
    }

    #[test]
    fn sides_are_kept_apart() {
        // With a pair that is turned outwards, the left source is louder on the left.
        let s = Settings { pattern: 0, spread: 6.0, direct: 1.0, materials: [8; 3], ..hall(0, 0) };
        let e = simulate(&s, 48000.0).map(|x| x.iter().map(|x| x * x).sum::<f32>());
        assert!(e[0] > e[1] * 1.3 && e[3] > e[2] * 1.3, "{e:?}");
    }

    /// Prints the time that is needed. Run with `--ignored --nocapture`.
    #[test]
    #[ignore]
    fn cost() {
        for shape in 0..SHAPES.len() {
            for size in [[3.0, 3.0, 2.5], [14.0, 9.0, 6.0], [60.0, 40.0, 25.0]] {
                let t = std::time::Instant::now();
                let x = simulate(&Settings { size, ..hall(shape, 0) }, 48000.0);
                println!("{} {size:?}: {:?} for {:.2} s", SHAPES[shape], t.elapsed(), x[0].len() as f32 / 48000.0);
            }
        }
    }
}
