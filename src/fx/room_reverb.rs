//! Ray-Traced Room Reverb: the reflections in a simulated room, applied by convolution.
//!
//! The responses are computed in [`simulation`], which takes some tens of milliseconds. For a new
//! instance this is done at once, on the UI thread. After a change of the room, the settings are
//! sent to a thread that belongs to the instance, and there is a crossfade to the new response
//! when it is ready.
//!
//! The first [`BLOCK`] samples of a response are applied directly, which has no latency. The rest
//! is divided into parts of the same length, which are applied as spectra. For the output of a
//! block, the parts from the second on only depend on blocks that are complete one block before,
//! so this work is spread evenly over the previous block.

pub mod simulation;

use super::{Control, Ctx, Effect, FxInfo};
use crate::dsp::{Fft, OnePole, Ring};
use crate::params::{Curve::*, Defs, Unit, choice, p, pct};
use rtrb::{Consumer, Producer, RingBuffer};
use simulation::{LONGEST, MATERIALS, PATTERNS, Responses, SETUPS, SHAPES, Settings, simulate};
use std::time::Duration;

const PARAMS: Defs = &[
    choice("Room", "Shape", SHAPES, 0),
    p("Room", "Length", 2.0, 80.0, 12.0, Exp, Unit::Meter),
    p("Room", "Width", 2.0, 60.0, 8.0, Exp, Unit::Meter),
    p("Room", "Height", 2.0, 40.0, 4.5, Exp, Unit::Meter),
    choice("Surfaces", "Walls", MATERIALS, 5),
    choice("Surfaces", "Floor", MATERIALS, 4),
    choice("Surfaces", "Ceiling", MATERIALS, 5),
    pct("Surfaces", "Scatter", 0.35),
    pct("Source", "Source X", 0.25),
    pct("Source", "Source Y", 0.45),
    p("Source", "Spread", 0.0, 12.0, 3.0, Lin, Unit::Meter),
    pct("Microphones", "Mic X", 0.7),
    pct("Microphones", "Mic Y", 0.55),
    choice("Microphones", "Setup", SETUPS, 2),
    choice("Microphones", "Pattern", PATTERNS, 0),
    p("Microphones", "Angle", 45.0, 135.0, 110.0, Lin, Unit::Deg),
    p("Microphones", "Spacing", 0.1, 10.0, 1.0, Exp, Unit::Meter),
    pct("Output", "Direct", 0.0),
    p("Output", "Predelay", 0.0, 0.2, 0.0, Lin, Unit::Sec),
    p("Output", "Low Cut", 20.0, 1000.0, 80.0, Exp, Unit::Hz),
    p("Output", "High Cut", 1000.0, 20000.0, 16000.0, Exp, Unit::Hz),
    pct("Output", "Mix", 0.3),
];
/// The number of parameters on which the responses depend. They are the first ones.
const ROOM: usize = 18;

pub static INFO: FxInfo = FxInfo {
    name: "Ray-Traced Room Reverb",
    keyed: false,
    reductions: 0,
    params: PARAMS,
    presets: &[
        ("Rehearsal Room", &[]),
        ("Drum Booth", &[
            ("room.length", 4.0), ("room.width", 3.2), ("room.height", 2.6), ("surfaces.walls", 4.0), ("surfaces.floor", 6.0),
            ("source.spread", 1.5), ("surfaces.scatter", 0.5),
        ]),
        ("Tiled Bathroom", &[
            ("room.length", 3.5), ("room.width", 2.4), ("room.height", 2.5), ("surfaces.walls", 2.0), ("surfaces.floor", 2.0),
            ("source.spread", 1.0), ("surfaces.scatter", 0.2), ("output.mix", 0.25),
        ]),
        ("Concert Hall", &[
            ("room.shape", 2.0), ("room.length", 38.0), ("room.width", 26.0), ("room.height", 16.0), ("surfaces.floor", 9.0),
            ("surfaces.walls", 5.0), ("surfaces.scatter", 0.6), ("source.spread", 8.0), ("source.source_x", 0.12),
            ("microphones.mic_x", 0.5), ("microphones.setup", 1.0), ("microphones.spacing", 2.0),
        ]),
        ("Village Church", &[
            ("room.shape", 1.0), ("room.length", 26.0), ("room.width", 11.0), ("room.height", 13.0), ("surfaces.walls", 1.0),
            ("surfaces.floor", 2.0), ("surfaces.ceiling", 4.0), ("source.source_x", 0.12), ("source.spread", 4.0),
        ]),
        ("Under the Dome", &[
            ("room.shape", 4.0), ("room.length", 32.0), ("room.width", 32.0), ("room.height", 28.0), ("surfaces.walls", 2.0),
            ("surfaces.floor", 2.0), ("microphones.pattern", 4.0), ("microphones.setup", 1.0),
        ]),
        ("Parking Deck", &[
            ("room.length", 60.0), ("room.width", 32.0), ("room.height", 2.8), ("surfaces.walls", 0.0), ("surfaces.floor", 0.0),
            ("surfaces.ceiling", 0.0),
        ]),
        ("Courtyard", &[
            ("room.shape", 3.0), ("room.length", 22.0), ("room.width", 18.0), ("room.height", 9.0), ("surfaces.walls", 1.0),
            ("surfaces.floor", 0.0), ("surfaces.ceiling", 11.0),
        ]),
    ],
    graphs: crate::graphs::room_reverb::GRAPHS,
    make: |sr| Box::new(RoomReverb::new(sr)),
};

fn settings(v: &[f32; ROOM]) -> Settings {
    Settings {
        shape: v[0] as usize,
        size: [v[1], v[2], v[3]],
        materials: [v[4] as usize, v[5] as usize, v[6] as usize],
        scatter: v[7],
        source: (v[8], v[9]),
        spread: v[10],
        mic: (v[11], v[12]),
        setup: v[13] as usize,
        pattern: v[14] as usize,
        angle: v[15],
        spacing: v[16],
        direct: v[17],
    }
}

/// The frames of a part.
const BLOCK: usize = 512;
/// The frequencies of the spectrum of two blocks, from 0 to half of the sample rate.
const BINS: usize = BLOCK + 1;
/// The numbers in the spectra of the left and right side, real and imaginary.
const PAIR: usize = BINS * 4;

/// The spectra of two real signals from one transform. The signals are overwritten.
fn spectra(fft: &Fft, l: &mut [f32], r: &mut [f32], out: &mut [f32]) {
    fft.run(l, r);
    let (left, right) = out.split_at_mut(BINS * 2);
    for k in 0..BINS {
        let m = (BLOCK * 2 - k) % (BLOCK * 2);
        left[k] = (l[k] + l[m]) * 0.5;
        left[BINS + k] = (r[k] - r[m]) * 0.5;
        right[k] = (r[k] + r[m]) * 0.5;
        right[BINS + k] = (l[m] - l[k]) * 0.5;
    }
}

/// The two real signals of [`spectra`], times the length of the transform.
fn signals(fft: &Fft, x: &[f32], l: &mut [f32], r: &mut [f32]) {
    let (left, right) = x.split_at(BINS * 2);
    for k in 0..BINS {
        let m = (BLOCK * 2 - k) % (BLOCK * 2);
        (l[m], r[m]) = (left[k] + right[BINS + k], right[k] - left[BINS + k]);
        (l[k], r[k]) = (left[k] - right[BINS + k], left[BINS + k] + right[k]);
    }
    fft.run(r, l);
}

/// Four responses, prepared for the convolution.
struct Kernel {
    /// The first block of each response, from the last sample to the first.
    head: [Vec<f32>; 4],
    /// The number of the following blocks.
    parts: usize,
    /// For each of them, the spectra from the left and from the right source.
    spectra: Vec<f32>,
}

impl Kernel {
    fn new(x: &Responses, fft: &Fft) -> Box<Self> {
        let len = x[0].len();
        let head = x.each_ref().map(|x| (0..BLOCK).rev().map(|i| x.get(i).copied().unwrap_or(0.0)).collect());
        let parts = len.saturating_sub(BLOCK).div_ceil(BLOCK);
        let mut out = vec![0.0; parts * PAIR * 2];
        // The transforms are not normalised, which is corrected here.
        let scale = 0.5 / BLOCK as f32;
        for (i, out) in out.chunks_exact_mut(PAIR).enumerate() {
            let (part, source) = (i / 2 + 1, i % 2);
            let piece = |x: &[f32]| {
                let mut a = [0.0; BLOCK * 2];
                let from = part * BLOCK;
                a.iter_mut().zip(&x[from..(from + BLOCK).min(len)]).for_each(|(a, x)| *a = x * scale);
                a
            };
            let (mut l, mut r) = (piece(&x[source * 2]), piece(&x[source * 2 + 1]));
            spectra(fft, &mut l, &mut r, out);
        }
        Box::new(Self { head, parts, spectra: out })
    }
}

/// The number of parts for a time.
fn most_parts(sr: f32, secs: f32) -> usize {
    (sr * secs) as usize / BLOCK + 1
}

/// Adds the product of the input spectra and a part of the kernel.
fn multiply(sum: &mut [f32], input: &[f32], part: &[f32]) {
    let (from_l, from_r) = part.split_at(PAIR);
    let (in_l, in_r) = input.split_at(BINS * 2);
    for (x, h) in [(in_l, from_l), (in_r, from_r)] {
        let (xr, xi) = x.split_at(BINS);
        for (sum, h) in sum.chunks_exact_mut(BINS * 2).zip(h.chunks_exact(BINS * 2)) {
            let ((sr, si), (hr, hi)) = (sum.split_at_mut(BINS), h.split_at(BINS));
            // Equal lengths are made visible to the compiler.
            let (xr, xi, hr, hi) = (&xr[..BINS], &xi[..BINS], &hr[..BINS], &hi[..BINS]);
            let (sr, si) = (&mut sr[..BINS], &mut si[..BINS]);
            for k in 0..BINS {
                sr[k] += xr[k] * hr[k] - xi[k] * hi[k];
                si[k] += xr[k] * hi[k] + xi[k] * hr[k];
            }
        }
    }
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut sum = [0.0; 8];
    for (a, b) in a.chunks_exact(8).zip(b.chunks_exact(8)) {
        for i in 0..8 {
            sum[i] += a[i] * b[i];
        }
    }
    sum.iter().sum()
}

/// The spectra of the latest blocks of the input.
struct History {
    /// Two blocks of each side: the previous one and the present one.
    window: [[f32; BLOCK * 2]; 2],
    spectra: Vec<f32>,
    /// The position of the latest block, and the number of blocks that are not silent before it.
    at: usize,
    filled: usize,
    /// The number of silent blocks up to now.
    silent: usize,
}

impl History {
    fn max(&self) -> usize {
        self.spectra.len() / PAIR
    }

    /// Stores the present block, which is complete.
    fn push(&mut self, fft: &Fft) {
        let loud = self.window.iter().flatten().any(|x| x.abs() > 1e-9);
        self.silent = if loud { 0 } else { self.silent + 1 };
        if self.silent > self.max() {
            self.filled = 0;
        }
        if loud || self.filled > 0 {
            self.at = (self.at + 1) % self.max();
            self.filled = (self.filled + 1).min(self.max());
            let out = &mut self.spectra[self.at * PAIR..][..PAIR];
            if loud {
                let [mut l, mut r] = self.window;
                spectra(fft, &mut l, &mut r, out);
            } else {
                out.fill(0.0);
            }
        }
        self.window.iter_mut().for_each(|w| w.copy_within(BLOCK.., 0));
    }

    /// The spectra of the block that was stored `ago` blocks before the latest one.
    fn get(&self, ago: usize) -> Option<&[f32]> {
        let i = (ago < self.filled).then(|| (self.at + self.max() - ago) % self.max())?;
        Some(&self.spectra[i * PAIR..][..PAIR])
    }
}

/// A kernel and its output.
struct Voice {
    kernel: Option<Box<Kernel>>,
    /// The spectra of the next block of the output, to which `done` parts are added.
    sum: Vec<f32>,
    done: usize,
    /// The present block, without the head.
    out: [[f32; BLOCK * 2]; 2],
}

impl Voice {
    fn new() -> Self {
        Self { kernel: None, sum: vec![0.0; PAIR], done: 0, out: [[0.0; BLOCK * 2]; 2] }
    }

    fn start(&mut self) {
        self.sum.fill(0.0);
        self.done = 0;
    }

    /// Adds the parts from the second on, up to the share for `pos` frames of the block.
    fn work(&mut self, input: &History, pos: usize) {
        let Some(k) = &self.kernel else { return };
        let goal = k.parts.saturating_sub(1) * pos / BLOCK;
        while self.done < goal {
            if let Some(x) = input.get(self.done) {
                multiply(&mut self.sum, x, &k.spectra[(self.done + 1) * PAIR * 2..][..PAIR * 2]);
            }
            self.done += 1;
        }
    }

    /// Adds the first part, for which the latest block is needed, and makes the output.
    fn finish(&mut self, input: &History, fft: &Fft) {
        let [l, r] = &mut self.out;
        let Some(k) = self.kernel.as_ref().filter(|k| k.parts > 0 && input.filled > 0) else {
            return self.out = [[0.0; BLOCK * 2]; 2];
        };
        if let Some(x) = input.get(0) {
            multiply(&mut self.sum, x, &k.spectra[..PAIR * 2]);
        }
        signals(fft, &self.sum, l, r);
    }

    /// The output at a frame of the block.
    fn at(&self, window: &[[f32; BLOCK * 2]; 2], pos: usize) -> (f32, f32) {
        let Some(k) = &self.kernel else { return (0.0, 0.0) };
        let [l, r] = window.each_ref().map(|w| &w[pos + 1..][..BLOCK]);
        // The first half of the result is not valid, since the spectra are those of two blocks.
        (
            self.out[0][BLOCK + pos] + dot(l, &k.head[0]) + dot(r, &k.head[2]),
            self.out[1][BLOCK + pos] + dot(l, &k.head[1]) + dot(r, &k.head[3]),
        )
    }
}

struct RoomReverb {
    sr: f32,
    ctl: Control,
    fft: Fft,
    /// The settings that were computed or sent last, and the ones that are wanted.
    asked: [f32; ROOM],
    wanted: [f32; ROOM],
    requests: Producer<[f32; ROOM]>,
    kernels: Consumer<Box<Kernel>>,
    /// Old kernels, which are freed by the other thread.
    trash: Producer<Box<Kernel>>,
    pre: [Ring; 2],
    input: History,
    pos: usize,
    now: Voice,
    /// The kernel that comes next. It is prepared during one block, followed by the crossfade.
    next: Voice,
    fading: bool,
    low: [OnePole; 2],
    high: [OnePole; 2],
}

impl RoomReverb {
    fn new(sr: f32) -> Self {
        let (requests, asked) = RingBuffer::new(4);
        let (ready, kernels) = RingBuffer::new(2);
        let (trash, old) = RingBuffer::new(4);
        // Without the thread, the room stays as it is.
        std::thread::Builder::new().spawn(move || serve(sr, asked, ready, old)).ok();
        Self {
            sr,
            ctl: Control::new(PARAMS),
            fft: Fft::new(BLOCK * 2),
            asked: [f32::NAN; ROOM],
            wanted: [f32::NAN; ROOM],
            requests,
            kernels,
            trash,
            pre: [(); 2].map(|_| Ring::new((sr * 0.21) as usize)),
            input: History {
                window: [[0.0; BLOCK * 2]; 2],
                spectra: vec![0.0; most_parts(sr, LONGEST) * PAIR],
                at: 0,
                filled: 0,
                silent: 0,
            },
            pos: 0,
            now: Voice::new(),
            next: Voice::new(),
            fading: false,
            low: Default::default(),
            high: Default::default(),
        }
    }

    fn ask(&mut self) {
        if self.asked != self.wanted && self.requests.push(self.wanted).is_ok() {
            self.asked = self.wanted;
        }
    }

    /// The end of a block.
    fn turn(&mut self) {
        self.pos = 0;
        self.input.push(&self.fft);
        if self.fading {
            self.fading = false;
            std::mem::swap(&mut self.now, &mut self.next);
            // There is always space, see below.
            self.next.kernel.take().map(|k| self.trash.push(k));
        }
        self.now.finish(&self.input, &self.fft);
        self.now.start();
        if self.next.kernel.is_some() {
            self.next.finish(&self.input, &self.fft);
            self.next.start();
            self.fading = true;
        } else if self.trash.slots() > 0
            && let Ok(k) = self.kernels.pop()
        {
            self.next.kernel = Some(k);
            self.next.start();
        }
        self.ask();
    }
}

/// Computes kernels until the effect is dropped. The other side cannot wake a thread, so new
/// requests are looked for regularly.
fn serve(sr: f32, mut asked: Consumer<[f32; ROOM]>, mut ready: Producer<Box<Kernel>>, mut old: Consumer<Box<Kernel>>) {
    let fft = Fft::new(BLOCK * 2);
    while !asked.is_abandoned() {
        while old.pop().is_ok() {}
        // Only the latest request is of interest.
        let mut last = None;
        while ready.slots() > 0
            && let Ok(v) = asked.pop()
        {
            last = Some(v);
        }
        if let Some(v) = last {
            ready.push(Kernel::new(&simulate(&settings(&v), sr), &fft)).ok();
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

impl Effect for RoomReverb {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.ctl.par.set(v, jump);
        self.wanted.copy_from_slice(&v[..ROOM]);
        if jump {
            self.asked = self.wanted;
            self.now.kernel = Some(Kernel::new(&simulate(&settings(&self.wanted), self.sr), &self.fft));
        }
        self.ask();
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], _: &Ctx) {
        let mut at = 0;
        while at < l.len() {
            let n = self.ctl.advance((l.len() - at).min(BLOCK - self.pos));
            let v = &self.ctl.par.now;
            let (pre, mix) = ((v[18] * self.sr) as usize, v[21]);
            let (low, high) = (OnePole::coef(v[19], self.sr), OnePole::coef(v[20], self.sr));
            for (l, r) in l[at..at + n].iter_mut().zip(&mut r[at..at + n]) {
                for (i, x) in [*l, *r].into_iter().enumerate() {
                    self.pre[i].push(x);
                    self.input.window[i][BLOCK + self.pos] = self.pre[i].tap(pre);
                }
                let mut wet = self.now.at(&self.input.window, self.pos);
                if self.fading {
                    let new = self.next.at(&self.input.window, self.pos);
                    let k = (self.pos + 1) as f32 / BLOCK as f32;
                    wet = (wet.0 + (new.0 - wet.0) * k, wet.1 + (new.1 - wet.1) * k);
                }
                let mut filter = |i: usize, x: f32| {
                    let x = self.low[i].hp(x, low);
                    self.high[i].lp(x, high)
                };
                *l += (filter(0, wet.0) - *l) * mix;
                *r += (filter(1, wet.1) - *r) * mix;
                self.pos += 1;
            }
            // The old kernel is not needed after the crossfade.
            if !self.fading {
                self.now.work(&self.input, self.pos);
            }
            self.next.work(&self.input, self.pos);
            if self.pos == BLOCK {
                self.turn();
            }
            at += n;
        }
    }

    fn reset(&mut self) {
        self.pre.iter_mut().for_each(Ring::clear);
        self.input.window = [[0.0; BLOCK * 2]; 2];
        self.input.filled = 0;
        for v in [&mut self.now, &mut self.next] {
            v.sum.fill(0.0);
            v.out = [[0.0; BLOCK * 2]; 2];
        }
        self.low = Default::default();
        self.high = Default::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::Rng;
    use crate::fx::{FxKind, Slot};

    fn plain(sr: f32) -> RoomReverb {
        let mut e = RoomReverb::new(sr);
        let s = Slot::new(1, FxKind::RoomReverb, 1).with("output.mix", 1.0);
        e.set_params(&s.values, true);
        e
    }

    /// The output is that of a direct convolution, also after the first block.
    #[test]
    fn the_convolution_is_exact() {
        let mut e = plain(48000.0);
        let mut rng = Rng::new(4);
        let x: Responses = std::array::from_fn(|_| (0..1900).map(|_| rng.bi()).collect());
        e.now.kernel = Some(Kernel::new(&x, &e.fft));
        let input: [Vec<f32>; 2] = std::array::from_fn(|_| (0..4000).map(|_| rng.bi()).collect());
        for i in 0..4000 {
            e.input.window[0][BLOCK + e.pos] = input[0][i];
            e.input.window[1][BLOCK + e.pos] = input[1][i];
            let got = e.now.at(&e.input.window, e.pos);
            let want = |mic: usize| -> f32 {
                (0..1900.min(i + 1)).map(|k| input[0][i - k] * x[mic][k] + input[1][i - k] * x[2 + mic][k]).sum()
            };
            assert!((got.0 - want(0)).abs() < 2e-3 && (got.1 - want(1)).abs() < 2e-3, "{i}: {got:?} {}", want(0));
            e.pos += 1;
            e.now.work(&e.input, e.pos);
            if e.pos == BLOCK {
                e.turn();
            }
        }
    }

    /// A change of the room arrives from the other thread, without a jump in the output.
    #[test]
    fn a_new_room_is_faded_in() {
        let mut e = plain(48000.0);
        let other = Slot::new(1, FxKind::RoomReverb, 4).with("output.mix", 1.0);
        let tone = |i: usize| crate::dsp::sin1(i as f32 / 480.0) * 0.3;
        let (mut last, mut step, mut i) = (0.0f32, 0.0f32, 0);
        let mut run = |e: &mut RoomReverb, blocks: usize| {
            for _ in 0..blocks {
                let mut l: [f32; 64] = std::array::from_fn(|k| tone(i + k));
                let mut r = l;
                e.process(&mut l, &mut r, &Ctx::new(120.0));
                for x in l {
                    step = if i > 4800 { step.max((x - last).abs()) } else { 0.0 };
                    (last, i) = (x, i + 1);
                }
            }
            step
        };
        run(&mut e, 200);
        let head = e.now.kernel.as_ref().unwrap().head[0].clone();
        e.set_params(&other.values, false);
        let start = std::time::Instant::now();
        while e.now.kernel.as_ref().unwrap().head[0] == head {
            assert!(start.elapsed() < Duration::from_secs(20), "no new kernel");
            run(&mut e, 8);
            std::thread::sleep(Duration::from_millis(2));
        }
        let step = run(&mut e, 400);
        // A tone of 100 Hz at the level 1 changes by 0.013 per sample.
        assert!(step < 0.03, "{step}");
    }
}
