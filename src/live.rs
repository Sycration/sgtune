//! What the selected device does at present, for the lines and meters on its graphs.
//!
//! A device reports a few numbers after each block, such as the course of an envelope or the phase
//! of an LFO, in [`Synth::live`](crate::synth::Synth::live) or
//! [`Effect::live`](crate::fx::Effect::live). The meaning of each position is defined by the device
//! and is only used by its own graphs in `src/graphs/`. Only the device that is shown is asked.
//!
//! The levels before and after an effect are measured by the engine.

use crate::engine::Shared;
use crate::fx::MAX_REDUCTIONS;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// The most values of a device.
pub const LIVE: usize = 48;

/// The values of a device. NaN stands for a value that does not exist at present, such as the
/// course of an envelope without a note.
pub type Report = [f32; LIVE];

/// The positions of the levels in [`Live::meters`]: left and right each, then the reductions.
pub const IN: usize = 0;
pub const SIDE: usize = 2;
pub const OUT: usize = 4;
pub const REDUCTION: usize = 6;
pub const LEVELS: usize = REDUCTION + MAX_REDUCTIONS;

/// The lowest level in dB.
const FLOOR: f32 = -120.0;

/// A level in dB, or a gain reduction as a positive number of dB.
#[derive(Clone, Copy)]
pub struct Meter {
    /// Falls slowly, for bars.
    pub now: f32,
    /// Falls quickly, for the position on a curve.
    pub fast: f32,
    /// The highest value since the start of the playback.
    pub max: f32,
}

/// The time that is covered by [`Live::history`].
pub const HISTORY: Duration = Duration::from_secs(4);

/// The highest levels in dB from the previous moment up to this one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment {
    /// The time since the start of the program.
    pub at: Duration,
    pub input: f32,
    pub output: f32,
    /// The largest reduction of all bands, from 0 up.
    pub reduction: f32,
}

/// The UI side of the reports.
pub struct Live {
    id: u32,
    values: Report,
    /// How often each value has become smaller, which is the number of cycles for a phase.
    turns: [u32; LIVE],
    pub meters: [Meter; LEVELS],
    /// Whether the key input of the effect is connected.
    pub keyed: bool,
    /// The position of the selected pad of a drum kit.
    pub pad: usize,
    playing: bool,
    at: Instant,
    start: Instant,
    /// The last few seconds, from old to new.
    pub history: VecDeque<Moment>,
    /// The number of measured blocks at the last moment.
    blocks: u32,
}

impl Default for Live {
    fn default() -> Self {
        let mut new = Self {
            id: 0,
            values: [f32::NAN; LIVE],
            turns: [0; LIVE],
            meters: [Meter { now: 0.0, fast: 0.0, max: 0.0 }; LEVELS],
            keyed: false,
            pad: 0,
            playing: false,
            at: Instant::now(),
            start: Instant::now(),
            history: VecDeque::new(),
            blocks: 0,
        };
        new.clear();
        new
    }
}

impl Live {
    fn clear(&mut self) {
        self.values = [f32::NAN; LIVE];
        self.turns = [0; LIVE];
        self.history.clear();
        for (i, m) in self.meters.iter_mut().enumerate() {
            let v = if i < REDUCTION { FLOOR } else { 0.0 };
            *m = Meter { now: v, fast: v, max: v };
        }
    }

    /// Reads the values of the device `id`. This is called once per frame.
    pub fn update(&mut self, shared: &Shared, id: u32) {
        let secs = self.at.elapsed().as_secs_f32();
        self.at = Instant::now();
        let peaks: [f32; LEVELS] = std::array::from_fn(|i| shared.take_level(i));
        if id != self.id {
            // The values can still be those of the previous device.
            self.id = id;
            return self.clear();
        }
        let playing = shared.playing.load(std::sync::atomic::Ordering::Relaxed);
        if playing && !self.playing {
            self.reset();
        }
        self.playing = playing;
        self.set(shared.report());
        // With large audio buffers there are frames without a new block. These are left out, since
        // they are not silent.
        let blocks = shared.levels_n();
        if blocks != self.blocks {
            self.blocks = blocks;
            let level = |i: usize| (20.0 * peaks[i].max(peaks[i + 1]).max(1e-6).log10()).max(FLOOR);
            let reduction = peaks[REDUCTION..].iter().fold(0.0, |a: f32, b| a.max(*b));
            self.remember(Moment { at: self.start.elapsed(), input: level(IN), output: level(OUT), reduction });
        }
        for (i, (m, p)) in self.meters.iter_mut().zip(peaks).enumerate() {
            let (new, low) = if i < REDUCTION { (20.0 * p.max(1e-6).log10(), FLOOR) } else { (p, 0.0) };
            m.now = new.max(m.now - 30.0 * secs).max(low);
            m.fast = new.max(m.fast - 120.0 * secs).max(low);
            m.max = m.max.max(new);
        }
    }

    pub fn remember(&mut self, new: Moment) {
        // A little more is kept, since the picture ends before the latest moment.
        while self.history.front().is_some_and(|m| m.at + HISTORY + Duration::from_secs(1) < new.at) {
            self.history.pop_front();
        }
        self.history.push_back(new);
    }

    pub fn set(&mut self, new: Report) {
        for i in 0..LIVE {
            self.turns[i] += (new[i] < self.values[i]) as u32;
        }
        self.values = new;
    }

    /// Forgets the highest levels.
    pub fn reset(&mut self) {
        self.meters.iter_mut().for_each(|m| m.max = m.now);
    }

    pub fn get(&self, i: usize) -> Option<f32> {
        Some(self.values[i]).filter(|v| v.is_finite())
    }

    /// The position in a graph that shows `shown` cycles of an LFO, whose phase is value `i`. All
    /// whole cycles are passed one after the other.
    pub fn cycle(&self, i: usize, shown: f32) -> Option<f32> {
        let phase = self.get(i)?;
        let whole = shown.max(1.0) as u32;
        Some(((self.turns[i] % whole) as f32 + phase) / shown)
    }

    fn louder(&self, at: usize) -> f32 {
        self.meters[at].fast.max(self.meters[at + 1].fast)
    }
    /// The level at the input in dB.
    pub fn input(&self) -> f32 {
        self.louder(IN)
    }
    /// The level of the key input in dB, if it is connected.
    pub fn side(&self) -> Option<f32> {
        self.keyed.then(|| self.louder(SIDE))
    }
    /// The level by which the effect is controlled.
    pub fn key(&self) -> f32 {
        self.side().unwrap_or(self.input())
    }
}

#[test]
fn cycles_are_counted() {
    let mut l = Live::default();
    assert!(l.cycle(0, 2.0).is_none());
    let mut at = |v: f32| {
        l.set([v; LIVE]);
        l.cycle(0, 2.5).unwrap()
    };
    let x: Vec<f32> = [0.0, 0.5, 0.25, 0.75, 0.0].map(&mut at).to_vec();
    assert_eq!(x, [0.0, 0.2, 0.5, 0.7, 0.0]);
}
