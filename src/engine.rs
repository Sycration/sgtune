//! The real-time engine: sequencer, mixer and master chain.
//!
//! The song is compiled on the UI thread to a [`Plan`] and sent over a lock-free queue. Plans
//! that are no longer in use are sent back, so that nothing is freed on the audio thread.

use crate::dsp::{OnePole, db, sin1};
use crate::fx::limiter::Limiter;
use crate::fx::{Ctx, Effect, FxKind, Slot};
use crate::live::{self, LIVE, Report};
use crate::log::{self, Trace};
use crate::midi;
use crate::music::{MASTER, MAX_TRACKS, MIX, Note, PPQ, Song, mix};
use crate::params::Smooth;
use crate::routing::MAX_BUSES;
use crate::synth::{Kind, MAX_BLOCK, Synth};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

pub const SCOPE: usize = 8192;

/// Length of the stereo ring for the effect that is watched, in frames.
const WATCH: usize = 1 << 17;

/// Peak meters: the tracks, the two channels of the master, and the buses.
pub const METERS: usize = BUS_METER + MAX_BUSES;
pub const BUS_METER: usize = MAX_TRACKS + 2;

/// State written by the audio thread and read by the UI.
pub struct Shared {
    pos: AtomicU64,
    clock: AtomicU64,
    /// The clock minus the position.
    offset: AtomicU64,
    pub playing: AtomicBool,
    /// Set by a jump from the loop end to its start, cleared when playback is started.
    pub wrapped: AtomicBool,
    meters: Vec<AtomicU32>,
    scope: Vec<AtomicU32>,
    scope_at: AtomicUsize,
    /// The id of the device that is shown, a track or a slot; 0 for none. The input of an effect
    /// is recorded.
    watch: AtomicU32,
    watched: [Vec<AtomicU32>; 2],
    /// Frames since the slot has been watched.
    watched_n: AtomicU64,
    /// The values of the device that is shown, see [`crate::live`], and its highest levels.
    report: [AtomicU32; LIVE],
    levels: [AtomicU32; live::LEVELS],
    /// The number of blocks whose levels were measured.
    levels_n: AtomicU32,
    load: AtomicU32,
    reduction: AtomicU32,
    /// Output latency in microseconds, from the stream timestamps.
    pub latency_us: AtomicU32,
    pub xruns: AtomicU32,
    /// Set when the stream has failed and must be opened again.
    pub lost: AtomicBool,
}

impl Shared {
    fn new() -> Self {
        let zeros = |n: usize| (0..n).map(|_| AtomicU32::new(0)).collect();
        Self {
            pos: AtomicU64::new(0),
            clock: AtomicU64::new(0),
            offset: AtomicU64::new(0),
            playing: AtomicBool::new(false),
            wrapped: AtomicBool::new(false),
            meters: zeros(METERS),
            scope: zeros(SCOPE),
            scope_at: AtomicUsize::new(0),
            watch: AtomicU32::new(0),
            watched: [zeros(WATCH), zeros(WATCH)],
            watched_n: AtomicU64::new(0),
            report: [const { AtomicU32::new(f32::NAN.to_bits()) }; LIVE],
            levels: [const { AtomicU32::new(0) }; live::LEVELS],
            levels_n: AtomicU32::new(0),
            load: AtomicU32::new(0),
            reduction: AtomicU32::new(1f32.to_bits()),
            latency_us: AtomicU32::new(0),
            xruns: AtomicU32::new(0),
            lost: AtomicBool::new(false),
        }
    }
    pub fn pos(&self) -> f64 {
        f64::from_bits(self.pos.load(Relaxed))
    }
    /// Ticks since the engine was started. Unlike the position, it always runs, also when
    /// stopped, and without jumps.
    pub fn clock(&self) -> f64 {
        f64::from_bits(self.clock.load(Relaxed))
    }
    /// The clock at position 0 of the song, for the current pass of a loop.
    pub fn offset(&self) -> f64 {
        f64::from_bits(self.offset.load(Relaxed))
    }
    /// Peak since the previous call. The two entries after the tracks are the master channels.
    pub fn take_peak(&self, i: usize) -> f32 {
        f32::from_bits(self.meters[i].swap(0, Relaxed))
    }
    fn peak(&self, i: usize, v: f32) {
        // Bit patterns of non-negative floats are ordered like the floats.
        self.meters[i].fetch_max(v.abs().to_bits(), Relaxed);
    }
    /// The latest `n` samples of the mono output, oldest first.
    pub fn scope(&self, n: usize) -> Vec<f32> {
        let at = self.scope_at.load(Relaxed);
        (0..n).map(|i| f32::from_bits(self.scope[(at + SCOPE - n + i) % SCOPE].load(Relaxed))).collect()
    }
    /// The latest values of the device that is shown.
    pub fn report(&self) -> Report {
        std::array::from_fn(|i| f32::from_bits(self.report[i].load(Relaxed)))
    }
    fn set_report(&self, v: &Report) {
        self.report.iter().zip(v).for_each(|(a, v)| a.store(v.to_bits(), Relaxed));
    }
    /// The highest level since the previous call: an amplitude, or a reduction in dB.
    pub fn take_level(&self, i: usize) -> f32 {
        f32::from_bits(self.levels[i].swap(0, Relaxed))
    }
    pub fn levels_n(&self) -> u32 {
        self.levels_n.load(Relaxed)
    }
    fn level(&self, i: usize, v: f32) {
        if v.is_finite() {
            self.levels[i].fetch_max(v.abs().to_bits(), Relaxed);
        }
    }
    fn stereo_level(&self, i: usize, l: &[f32], r: &[f32]) {
        for (i, x) in [(i, l), (i + 1, r)] {
            self.level(i, x.iter().fold(0.0, |a, b| a.max(b.abs())));
        }
    }
    /// Selects the device that is shown, by the id of its track or slot. The input of an effect
    /// can then be read with [`watched`](Self::watched). This is set again for every frame that is drawn.
    pub fn watch(&self, id: u32) {
        self.watch.store(id, Relaxed);
    }
    /// The latest `n` frames of the watched effect, oldest first. What is not recorded yet is 0.
    pub fn watched(&self, n: usize) -> [Vec<f32>; 2] {
        let end = self.watched_n.load(Relaxed) as usize;
        let at = |side: &[AtomicU32], i: usize| match (end + i).checked_sub(n) {
            Some(k) if n - i <= WATCH => f32::from_bits(side[k % WATCH].load(Relaxed)),
            _ => 0.0,
        };
        [0, 1].map(|s| (0..n).map(|i| at(&self.watched[s], i)).collect())
    }
    fn record(&self, l: &[f32], r: &[f32]) {
        let at = self.watched_n.load(Relaxed) as usize;
        for (i, (l, r)) in l.iter().zip(r).enumerate() {
            self.watched[0][(at + i) % WATCH].store(l.to_bits(), Relaxed);
            self.watched[1][(at + i) % WATCH].store(r.to_bits(), Relaxed);
        }
        self.watched_n.store((at + l.len()) as u64, Relaxed);
    }
    pub fn load(&self) -> f32 {
        f32::from_bits(self.load.load(Relaxed))
    }
    pub fn set_load(&self, v: f32) {
        self.load.store((self.load() * 0.95 + v * 0.05).to_bits(), Relaxed);
    }
    pub fn reduction(&self) -> f32 {
        f32::from_bits(self.reduction.load(Relaxed))
    }
}

pub enum Cmd {
    Plan(Box<Plan>),
    /// Starts from a tick. Negative positions give a count-in.
    Play(f64),
    Stop,
    Seek(f64),
    /// A live note. With `frames` 0 it is held until `NoteOff`.
    NoteOn { track: u32, pitch: u8, vel: f32, frames: u32 },
    NoteOff { track: u32, pitch: u8 },
    /// Live notes that have passed through MIDI effects, in ticks of [`Shared::clock`] and sorted
    /// by start. They replace those of the previous call: sounding notes that are also in the new
    /// list go on, others end, and notes that should already sound are started at once.
    Phrase { track: u32, events: Vec<Event> },
}

/// What is sent back to be freed on the UI thread. The contents are never read.
enum Trash {
    Plan { _p: Box<Plan> },
    Phrase { _p: Vec<Event> },
}

#[derive(Clone, Copy)]
pub struct Event {
    pub at: i64,
    end: i64,
    pitch: u8,
    vel: f32,
}

impl Event {
    /// The event of a note, with swing and shifted by some ticks.
    pub fn new(n: &Note, swing: f32, shift: i64) -> Self {
        let (at, end) = (swung(n.start, swing) + shift, swung(n.end(), swing) + shift);
        Self { at, end: end.max(at + 1), pitch: n.pitch, vel: n.vel as f32 / 127.0 }
    }
}

#[derive(Clone, Copy)]
enum Until {
    Tick(f64),
    /// An event of the phrase: its start and end in ticks of the clock.
    Clock { at: i64, end: i64 },
    Frames(u32),
    Key,
}

struct Live {
    pitch: u8,
    until: Until,
}

const MAX_LIVE: usize = 128;

/// The audio-thread state of a track. It is moved from each plan to the next.
pub struct Channel {
    synth: Box<dyn Synth>,
    live: Vec<Live>,
    phrase: Vec<Event>,
}

/// The audio-thread state of the strip of a track or bus. It is moved from plan to plan.
struct Strip {
    mix: Smooth,
    gain: [f32; 2],
    tilt: [OnePole; 2],
}

/// The connection of a strip to a bus or to the master.
struct Wire {
    /// The id of the bus, 0 for the master, and the position of the bus in the plan.
    to: u32,
    bus: Option<usize>,
    /// The amplitude, and the one that is reached at present, as changes are faded.
    goal: f32,
    now: f32,
}

/// A strip and its connections.
struct Desk {
    id: u32,
    strip: Option<Box<Strip>>,
    mix: Vec<f32>,
    mute: bool,
    wires: Vec<Wire>,
}

impl Desk {
    /// Whether anything of this strip is heard.
    fn audible(&self) -> bool {
        !self.mute && self.wires.iter().any(|w| w.goal > 0.0)
    }

    /// Takes over the state of the previous plan.
    fn follow(&mut self, old: Option<&mut Desk>) {
        let fresh = self.strip.is_some();
        if !fresh && let Some(old) = old {
            self.strip = old.strip.take();
            for w in &mut self.wires {
                w.now = old.wires.iter().find(|o| o.to == w.to).map_or(0.0, |o| o.now);
            }
        }
        if let Some(s) = &mut self.strip {
            s.mix.set(&self.mix, fresh);
        }
    }

    /// Applies the strip to a block and adds the result to the buses and the master. The result
    /// is the peak.
    fn run(&mut self, l: &[f32], r: &[f32], duck: &Buf, tilt_k: f32, sums: &mut [[Buf; 2]], master: [&mut Buf; 2]) -> f32 {
        let Some(s) = &mut self.strip else { return 0.0 };
        s.mix.step();
        let m = &s.mix.now;
        let g = if self.mute { 0.0 } else { db(m[mix::LEVEL]) };
        // Constant-power pan with unity gain at the centre.
        let a = (m[mix::PAN] + 1.0) * std::f32::consts::FRAC_PI_4;
        let goal = [g * a.cos() * std::f32::consts::SQRT_2, g * a.sin() * std::f32::consts::SQRT_2];
        let (lo, hi) = (db(-m[mix::TONE] * 9.0), db(m[mix::TONE] * 9.0));
        let depth = m[mix::DUCK];
        let (mut x, mut y) = ([0.0; MAX_BLOCK], [0.0; MAX_BLOCK]);
        let mut peak = 0.0f32;
        for i in 0..l.len() {
            for (g, t) in s.gain.iter_mut().zip(goal) {
                *g += (t - *g) * 0.004;
            }
            let d = 1.0 - depth * duck[i];
            let low = s.tilt[0].lp(l[i], tilt_k);
            x[i] = (low * lo + (l[i] - low) * hi) * s.gain[0] * d;
            let low = s.tilt[1].lp(r[i], tilt_k);
            y[i] = (low * lo + (r[i] - low) * hi) * s.gain[1] * d;
            peak = peak.max(x[i].abs()).max(y[i].abs());
        }
        let [ml, mr] = master;
        for w in self.wires.iter_mut().filter(|w| w.goal > 0.0 || w.now > 0.0) {
            let (tl, tr): (&mut Buf, &mut Buf) = match w.bus {
                Some(b) => {
                    let [l, r] = &mut sums[b];
                    (l, r)
                }
                None => (&mut *ml, &mut *mr),
            };
            for i in 0..l.len() {
                w.now += (w.goal - w.now) * 0.004;
                tl[i] += x[i] * w.now;
                tr[i] += y[i] * w.now;
            }
            if (w.goal - w.now).abs() < 1e-5 {
                w.now = w.goal;
            }
        }
        if self.wires.iter().any(|w| w.goal > 0.0) { peak } else { 0.0 }
    }
}

impl Channel {
    pub fn new(synth: Box<dyn Synth>) -> Box<Self> {
        Box::new(Self {
            synth,
            live: Vec::with_capacity(MAX_LIVE),
            phrase: vec![],
        })
    }
    fn note_on(&mut self, pitch: u8, vel: f32, until: Until) {
        self.live.retain(|l| l.pitch != pitch);
        if self.live.len() == MAX_LIVE {
            let old = self.live.remove(0);
            self.synth.note_off(old.pitch);
        }
        self.live.push(Live { pitch, until });
        self.synth.note_on(pitch, vel);
    }
    /// Replaces the live phrase and returns the old one. The result is whether a kick was started.
    fn set_phrase(&mut self, new: Vec<Event>, clock: f64) -> (Vec<Event>, bool) {
        let old = std::mem::replace(&mut self.phrase, new);
        let (synth, phrase) = (&mut self.synth, &self.phrase);
        self.live.retain_mut(|l| {
            let Until::Clock { at, end } = &mut l.until else { return true };
            // Events are sorted by start.
            let from = phrase.partition_point(|e| e.at < *at);
            let same = phrase[from..].iter().take_while(|e| e.at == *at).find(|e| e.pitch == l.pitch);
            match same {
                Some(e) => *end = e.end,
                None => synth.note_off(l.pitch),
            }
            same.is_some()
        });
        let mut kick = false;
        for i in 0..self.phrase.partition_point(|e| (e.at as f64) < clock) {
            let e = self.phrase[i];
            let from = old.partition_point(|o| o.at < e.at);
            let known = old[from..].iter().take_while(|o| o.at == e.at).any(|o| o.pitch == e.pitch);
            // A short note is not lost when it arrives a little late.
            let late = clock as i64 - e.at;
            let end = if e.end as f64 > clock { e.end } else if late < PPQ / 8 { e.end + late } else { continue };
            if !known {
                self.note_on(e.pitch, e.vel, Until::Clock { at: e.at, end });
                kick |= e.pitch == 36;
            }
        }
        (old, kick)
    }

    /// Ends all sequenced notes. Keys held by the player are kept.
    fn release_sequenced(&mut self) {
        let synth = &mut self.synth;
        self.live.retain(|l| {
            let keep = !matches!(l.until, Until::Tick(_));
            if !keep {
                synth.note_off(l.pitch);
            }
            keep
        });
    }
}

/// An effect instance with its bypass fade. Like a channel, it is moved from plan to plan.
pub struct Unit {
    effect: Box<dyn Effect>,
    /// 1 when the effect is on, 0 when it is bypassed.
    wet: f32,
}

struct Stage {
    id: u32,
    kind: FxKind,
    on: bool,
    values: Vec<f32>,
    /// The positions of the sources of the key in `Engine::taps`.
    keys: Vec<usize>,
    unit: Option<Unit>,
}

impl Stage {
    fn new(s: &Slot, known: &Known, sr: f32, sources: &[u32]) -> Self {
        let unit = (!known.fx.contains(&(s.id, s.kind)))
            .then(|| Unit { effect: s.build(sr), wet: s.on as u8 as f32 });
        let keys = s.keys.iter().filter_map(|k| sources.iter().position(|i| i == k)).collect();
        Self { id: s.id, kind: s.kind, on: s.on, values: s.values.clone(), keys, unit }
    }

    /// Processes a block in place. While bypassed, the input is passed on.
    fn run(&mut self, l: &mut [f32], r: &mut [f32], bpm: f32, taps: &[[Buf; 2]], step: f32, shared: &Shared) {
        let shown = self.id == shared.watch.load(Relaxed);
        if shown {
            shared.stereo_level(live::IN, l, r);
            if self.on {
                shared.record(l, r);
            }
        }
        let mut sum = [[0.0; MAX_BLOCK]; 2];
        let side = match self.keys[..] {
            [] => None,
            [k] => Some(&taps[k]),
            _ => {
                for k in &self.keys {
                    for (sum, x) in sum.iter_mut().flatten().zip(taps[*k].iter().flatten()) {
                        *sum += x;
                    }
                }
                Some(&sum)
            }
        };
        let ctx = &Ctx { bpm, side: side.map(|s| (&s[0][..l.len()], &s[1][..l.len()])) };
        let Some(u) = &mut self.unit else { return };
        u.run(self.on, l, r, ctx, step);
        if shown {
            if let Some((l, r)) = ctx.side {
                shared.stereo_level(live::SIDE, l, r);
            }
            shared.stereo_level(live::OUT, l, r);
            let mut v = [f32::NAN; LIVE];
            if self.on {
                u.effect.live(&mut v);
            }
            v[..self.kind.info().reductions].iter().enumerate().for_each(|(i, v)| shared.level(live::REDUCTION + i, *v));
            shared.set_report(&v);
            shared.levels_n.fetch_add(1, Relaxed);
        }
    }
}

impl Unit {
    fn run(&mut self, on: bool, l: &mut [f32], r: &mut [f32], ctx: &Ctx, step: f32) {
        let u = self;
        if on && u.wet == 1.0 {
            return u.effect.process(l, r, ctx);
        }
        let n = l.len();
        if !on && u.wet == 0.0 {
            return;
        }
        let (mut a, mut b) = ([0.0; MAX_BLOCK], [0.0; MAX_BLOCK]);
        a[..n].copy_from_slice(l);
        b[..n].copy_from_slice(r);
        u.effect.process(l, r, ctx);
        for i in 0..n {
            u.wet = (u.wet + if on { step } else { -step }).clamp(0.0, 1.0);
            l[i] = l[i] * u.wet + a[i] * (1.0 - u.wet);
            r[i] = r[i] * u.wet + b[i] * (1.0 - u.wet);
        }
        if u.wet == 0.0 {
            u.effect.reset();
        }
    }
}

/// The instances that the engine already has.
#[derive(Default)]
pub struct Known {
    lanes: Vec<(u32, Kind)>,
    /// The strips of tracks and buses.
    strips: Vec<u32>,
    fx: Vec<(u32, FxKind)>,
}

struct Lane {
    id: u32,
    kind: Kind,
    channel: Option<Box<Channel>>,
    fx: Vec<Stage>,
    values: Vec<f32>,
    desk: Desk,
    audible: bool,
    /// Sorted by start time, with repeats unrolled.
    events: Vec<Event>,
}

struct BusLane {
    fx: Vec<Stage>,
    desk: Desk,
}

/// A song in the form used by the audio thread.
pub struct Plan {
    lanes: Vec<Lane>,
    buses: Vec<BusLane>,
    /// All lanes and buses, each after those from which it receives signals. The numbers of buses
    /// follow those of the lanes.
    order: Vec<usize>,
    /// Whether the signal of a lane or bus is the key of an effect.
    tapped: Vec<bool>,
    fx: Vec<Stage>,
    bpm: f64,
    beats: i64,
    master: Vec<f32>,
    range: Option<(f64, f64)>,
    click: bool,
}

/// The time before swing was applied, for a time at which something was heard.
pub fn unswung(t: i64, swing: f32) -> i64 {
    let s16 = PPQ / 4;
    let r = t.rem_euclid(s16 * 2);
    let push = (s16 as f32 * swing) as i64;
    t - r + if r < s16 + push { r * s16 / (s16 + push) } else { s16 + (r - s16 - push) * s16 / (s16 - push) }
}

/// Moves every second sixteenth later by up to a sixteenth.
fn swung(t: i64, swing: f32) -> i64 {
    let s16 = PPQ / 4;
    let r = t.rem_euclid(s16 * 2);
    let push = (s16 as f32 * swing) as i64;
    t - r + if r < s16 { r * (s16 + push) / s16 } else { s16 + push + (r - s16) * (s16 - push) / s16 }
}

/// The strips of all tracks and buses with their connections.
fn desks(song: &Song, known: &Known) -> Vec<Desk> {
    let ids = song.sources();
    let order = song.order();
    let place = |id: u32| order.iter().position(|i| ids[*i] == id).unwrap_or(0);
    let signals = song.signals();
    let solos: Vec<u32> = {
        let tracks = song.tracks.iter().filter(|t| t.solo).map(|t| t.id);
        tracks.chain(song.buses.iter().filter(|b| b.solo).map(|b| b.id)).collect()
    };
    // The soloed ones with everything that they feed, and with everything by which they are fed.
    let spread = |next: &dyn Fn(u32) -> Vec<u32>| {
        let mut all = solos.clone();
        let mut i = 0;
        while i < all.len() {
            for n in next(all[i]) {
                if !all.contains(&n) {
                    all.push(n);
                }
            }
            i += 1;
        }
        all
    };
    let after = spread(&|id| signals.iter().filter(|s| s.0 == id).map(|s| s.1).collect());
    let before = spread(&|id| signals.iter().filter(|s| s.1 == id).map(|s| s.0).collect());
    // With a solo, only the connections on a path through a soloed strip are heard.
    let open = |from: u32, to: u32| solos.is_empty() || after.contains(&from) || before.contains(&to);
    let tracks = song.tracks.iter().map(|t| (t.id, &t.mix, t.mute, &t.route));
    let all = tracks.chain(song.buses.iter().map(|b| (b.id, &b.mix, b.mute, &b.route)));
    all.map(|(id, mix, mute, route)| {
        let fresh = !known.strips.contains(&id);
        // Unused connections are listed as well, as they can still be fading out.
        let buses = song.buses.iter().enumerate().filter(|(_, b)| place(b.id) > place(id));
        let mut wires: Vec<Wire> = buses
            .map(|(i, b)| {
                let level = if route.out == Some(b.id) { 1.0 } else { route.level(b.id).powi(2) };
                Wire { to: b.id, bus: Some(i), goal: if open(id, b.id) { level } else { 0.0 }, now: 0.0 }
            })
            .collect();
        let goal = (route.out.is_none() && open(id, 0)) as u8 as f32;
        wires.push(Wire { to: 0, bus: None, goal, now: 0.0 });
        if fresh {
            wires.iter_mut().for_each(|w| w.now = w.goal);
        }
        let strip = fresh.then(|| Box::new(Strip { mix: Smooth::new(MIX), gain: [0.0; 2], tilt: Default::default() }));
        Desk { id, strip, mix: mix.clone(), mute, wires }
    })
    .collect()
}

impl Plan {
    /// Compiles a song. The synths and effects that are not in `known` are created here.
    pub fn new(song: &Song, known: &Known, sr: f32, click: bool) -> Box<Plan> {
        let ids = song.sources();
        let mut desks = desks(song, known).into_iter();
        let stages = |fx: &[Slot]| -> Vec<Stage> { fx.iter().map(|s| Stage::new(s, known, sr, &ids)).collect() };
        let lanes = song.tracks.iter().zip(&mut desks).map(|(t, desk)| {
            let notes = midi::run(&t.midi, t.notes(), &midi::Ctx::of(song, t));
            let mut events: Vec<Event> = notes.iter().map(|n| Event::new(n, song.swing, 0)).collect();
            events.sort_by_key(|e| e.at);
            let channel = (!known.lanes.contains(&(t.id, t.patch.kind)))
                .then(|| Channel::new(t.patch.build(sr)));
            Lane {
                id: t.id,
                kind: t.patch.kind,
                channel,
                fx: stages(&t.fx),
                values: t.patch.values.clone(),
                audible: desk.audible(),
                desk,
                events,
            }
        });
        let lanes: Vec<Lane> = lanes.collect();
        let mut plan = Plan {
            lanes,
            buses: song.buses.iter().zip(desks).map(|(b, desk)| BusLane { fx: stages(&b.fx), desk }).collect(),
            order: song.order(),
            tapped: vec![false; ids.len()],
            fx: stages(&song.fx),
            bpm: song.bpm as f64,
            beats: song.beats as i64,
            master: song.master.clone(),
            range: song.loop_on.then_some((song.loop_start as f64, song.loop_end as f64)),
            click,
        };
        let keys: Vec<usize> = plan.stages().flat_map(|s| s.keys.clone()).collect();
        keys.into_iter().for_each(|k| plan.tapped[k] = true);
        Box::new(plan)
    }

    /// The end of the last audible note in ticks. Echoes can be later than the last clip.
    pub fn end(&self) -> i64 {
        self.lanes.iter().filter(|l| l.audible).flat_map(|l| &l.events).map(|e| e.end).max().unwrap_or(0)
    }

    pub fn known(song: &Song) -> Known {
        let tracks = || song.tracks.iter().take(MAX_TRACKS);
        let slots = song.buses.iter().flat_map(|b| &b.fx).chain(&song.fx).chain(tracks().flat_map(|t| &t.fx));
        Known {
            lanes: tracks().map(|t| (t.id, t.patch.kind)).collect(),
            strips: song.sources(),
            fx: slots.map(|s| (s.id, s.kind)).collect(),
        }
    }

    fn stages(&mut self) -> impl Iterator<Item = &mut Stage> {
        let lanes = self.lanes.iter_mut().flat_map(|l| &mut l.fx);
        self.buses.iter_mut().flat_map(|b| &mut b.fx).chain(&mut self.fx).chain(lanes)
    }
}

type Buf = [f32; MAX_BLOCK];

pub struct Engine {
    sr: f32,
    cmds: Consumer<Cmd>,
    trash: Producer<Trash>,
    traces: Producer<Trace>,
    pub shared: Arc<Shared>,
    plan: Box<Plan>,
    pos: f64,
    /// See [`Shared::clock`].
    clock: f64,
    playing: bool,
    /// Whether the loop end applies: false when playback was started after it.
    looping: bool,
    limiter: Limiter,
    /// The slot that was watched in the previous block.
    watching: u32,
    master: Smooth,
    duck: f32,
    click: (f32, f32),
    /// The inputs of the buses.
    sums: Box<[[Buf; 2]]>,
    /// The signals before the strips, for the keys of effects.
    taps: Box<[[Buf; 2]]>,
    l: Buf,
    r: Buf,
}

/// The UI side of the queues.
pub struct Link {
    pub cmds: Producer<Cmd>,
    trash: Consumer<Trash>,
    traces: Consumer<Trace>,
    pub shared: Arc<Shared>,
}

impl Link {
    /// Drops the plans, and with them the synths, that the engine has returned, and writes its
    /// events to the log.
    pub fn collect(&mut self) {
        while let Ok(t) = self.traces.pop() {
            t.write();
        }
        while self.trash.pop().is_ok() {}
    }
}

pub fn pair(sr: f32) -> (Engine, Link) {
    let (tx, cmds) = RingBuffer::new(256);
    let (trash, rx) = RingBuffer::new(256);
    let (traces, traced) = RingBuffer::new(if log::on() { 4096 } else { 1 });
    let shared = Arc::new(Shared::new());
    let engine = Engine {
        sr,
        cmds,
        trash,
        traces,
        shared: shared.clone(),
        plan: Plan::new(&Song::empty(), &Known::default(), sr, false),
        pos: 0.0,
        clock: 0.0,
        playing: false,
        looping: false,
        limiter: Limiter::new(sr),
        watching: 0,
        master: Smooth::new(MASTER),
        duck: 1.0,
        click: (0.0, 0.0),
        sums: vec![[[0.0; MAX_BLOCK]; 2]; MAX_BUSES].into(),
        taps: vec![[[0.0; MAX_BLOCK]; 2]; MAX_TRACKS + MAX_BUSES].into(),
        l: [0.0; MAX_BLOCK],
        r: [0.0; MAX_BLOCK],
    };
    (engine, Link { cmds: tx, trash: rx, traces: traced, shared })
}

impl Engine {
    pub fn latency(&self) -> usize {
        self.limiter.latency()
    }

    /// Passes an event on to the log, without allocation. When the queue is full it is lost.
    fn trace(&mut self, event: &'static str, id: u32, pitch: Option<u8>) {
        if log::on() {
            let _ = self.traces.push(Trace { when: std::time::Instant::now(), event, at: self.pos, id, pitch });
        }
    }

    /// The keys that are held by the player, for the log.
    fn trace_held(&mut self) {
        if log::on() {
            for l in &self.plan.lanes {
                for v in l.channel.iter().flat_map(|c| &c.live).filter(|v| matches!(v.until, Until::Key)) {
                    let t = Trace { when: std::time::Instant::now(), event: "held", at: self.pos, id: l.id, pitch: Some(v.pitch) };
                    let _ = self.traces.push(t);
                }
            }
        }
    }

    fn discard(&mut self, t: Trash) {
        if let Err(rtrb::PushError::Full(t)) = self.trash.push(t) {
            // A leak is preferred to a free on this thread. The queue is as long as
            // the command queue, so this is only reached if the UI has stalled.
            std::mem::forget(t);
        }
    }

    fn command(&mut self, c: Cmd) {
        match c {
            Cmd::Plan(mut new) => {
                for lane in &mut new.lanes {
                    let fresh = lane.channel.is_some();
                    if !fresh {
                        let old = self.plan.lanes.iter_mut().find(|o| o.id == lane.id && o.kind == lane.kind);
                        lane.channel = old.and_then(|o| o.channel.take());
                    }
                    if let Some(c) = &mut lane.channel {
                        c.synth.set_params(&lane.values, fresh);
                    }
                    lane.desk.follow(self.plan.lanes.iter_mut().map(|o| &mut o.desk).find(|o| o.id == lane.desk.id));
                }
                for bus in &mut new.buses {
                    bus.desk.follow(self.plan.buses.iter_mut().map(|o| &mut o.desk).find(|o| o.id == bus.desk.id));
                }
                for stage in new.stages() {
                    let fresh = stage.unit.is_some();
                    if !fresh {
                        let old = self.plan.stages().find(|o| o.id == stage.id && o.kind == stage.kind);
                        stage.unit = old.and_then(|o| o.unit.take());
                    }
                    if let Some(u) = &mut stage.unit {
                        u.effect.set_params(&stage.values, fresh);
                    }
                }
                self.master.set(&new.master, false);
                let moved = new.range != self.plan.range;
                let old = std::mem::replace(&mut self.plan, new);
                if moved {
                    // A new loop also applies when playback was started without one.
                    self.looping |= self.plan.range.is_some_and(|r| self.pos < r.1);
                    self.trace(if self.plan.range.is_some() { "set loop" } else { "clear loop" }, 0, None);
                }
                self.discard(Trash::Plan { _p: old });
            }
            Cmd::Play(at) => {
                self.release_sequenced();
                self.pos = at;
                self.playing = true;
                self.looping = self.plan.range.is_some_and(|r| at < r.1);
                self.chase();
                self.trace(if self.looping { "play loop" } else { "play" }, 0, None);
            }
            Cmd::Stop => {
                self.trace("stop", 0, None);
                self.trace_held();
                self.playing = false;
                self.release_sequenced();
            }
            Cmd::Seek(at) => {
                self.shared.wrapped.store(false, Relaxed);
                self.release_sequenced();
                self.pos = at;
                self.looping = self.plan.range.is_some_and(|r| at < r.1);
                if self.playing {
                    self.chase();
                }
                self.trace(if self.looping { "seek loop" } else { "seek" }, 0, None);
            }
            Cmd::NoteOn { track, pitch, vel, frames } => {
                self.trace(if frames == 0 { "press" } else { "strike" }, track, Some(pitch));
                let until = if frames == 0 { Until::Key } else { Until::Frames(frames) };
                if let Some(l) = self.plan.lanes.iter_mut().find(|l| l.id == track) {
                    if l.kind.is_drums() && pitch == 36 {
                        self.duck = 0.0;
                    }
                    if let Some(c) = &mut l.channel {
                        c.note_on(pitch, vel, until);
                    }
                }
            }
            Cmd::Phrase { track, events } => {
                self.trace("phrase", track, None);
                let mut old = events;
                if let Some(l) = self.plan.lanes.iter_mut().find(|l| l.id == track)
                    && let Some(c) = &mut l.channel
                {
                    let kick;
                    (old, kick) = c.set_phrase(old, self.clock);
                    if kick && l.kind.is_drums() {
                        self.duck = 0.0;
                    }
                }
                self.discard(Trash::Phrase { _p: old });
            }
            Cmd::NoteOff { track, pitch } => {
                self.trace("release", track, Some(pitch));
                let lane = self.plan.lanes.iter_mut().find(|l| l.id == track);
                if let Some(c) = lane.and_then(|l| l.channel.as_mut()) {
                    c.live.retain(|l| l.pitch != pitch);
                    c.synth.note_off(pitch);
                }
            }
        }
    }

    fn release_sequenced(&mut self) {
        self.plan.lanes.iter_mut().filter_map(|l| l.channel.as_mut()).for_each(|c| c.release_sequenced());
    }

    /// Starts notes that began before the play position and are still sounding there.
    fn chase(&mut self) {
        let pos = self.pos;
        for lane in self.plan.lanes.iter_mut().filter(|l| !l.kind.is_drums()) {
            let Some(c) = &mut lane.channel else { continue };
            for e in lane.events.iter().take_while(|e| (e.at as f64) < pos) {
                if e.end as f64 > pos + 30.0 {
                    c.note_on(e.pitch, e.vel, Until::Tick(e.end as f64));
                }
            }
        }
    }

    /// Fills an interleaved buffer of any length and channel count.
    pub fn process<T>(&mut self, out: &mut [T], channels: usize, conv: impl Fn(f32) -> T) {
        while let Ok(c) = self.cmds.pop() {
            self.command(c);
        }
        for part in out.chunks_mut(MAX_BLOCK * channels) {
            let n = part.len() / channels;
            let mut at = 0;
            while at < n {
                let done = self.block(n - at);
                for (i, f) in part[at * channels..(at + done) * channels].chunks_mut(channels).enumerate() {
                    let (l, r) = (self.l[i], self.r[i]);
                    match f {
                        [m] => *m = conv((l + r) * 0.5),
                        [a, b, rest @ ..] => {
                            *a = conv(l);
                            *b = conv(r);
                            rest.iter_mut().for_each(|x| *x = conv(0.0));
                        }
                        [] => {}
                    }
                }
                at += done;
            }
        }
        self.shared.pos.store(self.pos.to_bits(), Relaxed);
        self.shared.clock.store(self.clock.to_bits(), Relaxed);
        self.shared.offset.store((self.clock - self.pos).to_bits(), Relaxed);
        self.shared.playing.store(self.playing, Relaxed);
    }

    /// Renders up to `want` frames to `self.l` and `self.r` and returns the count. A block ends
    /// early at the loop end, so that the jump falls on a block edge.
    fn block(&mut self, want: usize) -> usize {
        let per = self.plan.bpm * PPQ as f64 / 60.0 / self.sr as f64;
        let mut n = want.min(MAX_BLOCK);
        let mut jump = None;
        if self.playing && self.looping && let Some((a, b)) = self.plan.range {
            if self.pos >= b {
                // The loop end was moved to before the play position.
                self.trace("jump back", 0, None);
                self.pos = a;
                self.release_sequenced();
            }
            let left = ((b - self.pos) / per).ceil().max(1.0) as usize;
            if left <= n {
                n = left;
                jump = Some(a);
            }
        }
        let from = self.pos;
        let to = jump.map_or(from + n as f64 * per, |_| self.plan.range.map_or(0.0, |r| r.1));
        let playing = self.playing;
        let (tick, tock) = (self.clock, self.clock + n as f64 * per);

        // The recording starts again for another effect.
        let watch = self.shared.watch.load(Relaxed);
        if watch != self.watching {
            self.watching = watch;
            self.shared.watched_n.store(0, Relaxed);
            self.shared.set_report(&[f32::NAN; LIVE]);
            self.shared.levels.iter().for_each(|l| l.store(0, Relaxed));
        }
        self.sums.fill([[0.0; MAX_BLOCK]; 2]);
        self.l = [0.0; MAX_BLOCK];
        self.r = [0.0; MAX_BLOCK];
        self.master.step();

        // Kick positions are needed before any other track is mixed.
        let mut kicks = [false; MAX_BLOCK];
        if playing {
            for l in self.plan.lanes.iter().filter(|l| l.kind.is_drums() && l.audible) {
                let i = l.events.partition_point(|e| (e.at as f64) < from);
                for e in l.events[i..].iter().take_while(|e| (e.at as f64) < to) {
                    if e.pitch == 36 {
                        kicks[(((e.at as f64 - from) / per) as usize).min(n - 1)] = true;
                    }
                }
            }
        }
        for l in self.plan.lanes.iter().filter(|l| l.kind.is_drums() && l.audible) {
            let phrase = l.channel.as_ref().map_or(&[][..], |c| &c.phrase);
            let i = phrase.partition_point(|e| (e.at as f64) < tick);
            for e in phrase[i..].iter().take_while(|e| (e.at as f64) < tock).filter(|e| e.pitch == 36) {
                kicks[(((e.at as f64 - tick) / per) as usize).min(n - 1)] = true;
            }
        }
        let mut duck = [1.0; MAX_BLOCK];
        let duck_step = (self.plan.bpm / 60.0 / 0.8) as f32 / self.sr;
        for (d, k) in duck[..n].iter_mut().zip(&kicks) {
            self.duck = if *k { 0.0 } else { (self.duck + duck_step).min(1.0) };
            *d = (1.0 - self.duck) * (1.0 - self.duck);
        }

        let bpm = self.plan.bpm as f32;
        // A bypass fades over 10 ms.
        let fade = 100.0 / self.sr;
        let tilt_k = OnePole::coef(700.0, self.sr);
        for k in 0..self.plan.order.len() {
            let idx = self.plan.order[k];
            let lanes = self.plan.lanes.len();
            let Some(lane) = self.plan.lanes.get_mut(idx) else {
                let b = idx - lanes;
                let bus = &mut self.plan.buses[b];
                let [mut l, mut r] = self.sums[b];
                for stage in &mut bus.fx {
                    stage.run(&mut l[..n], &mut r[..n], bpm, &self.taps, fade, &self.shared);
                }
                if self.plan.tapped[idx] {
                    self.taps[idx] = [l, r];
                }
                let peak = bus.desk.run(&l[..n], &r[..n], &duck, tilt_k, &mut self.sums, [&mut self.l, &mut self.r]);
                self.shared.peak(BUS_METER + b, peak);
                continue;
            };
            let Some(c) = &mut lane.channel else { continue };
            let (mut l, mut r) = ([0.0; MAX_BLOCK], [0.0; MAX_BLOCK]);
            let mut next = if playing {
                lane.events.partition_point(|e| (e.at as f64) < from)
            } else {
                lane.events.len()
            };
            let mut next_live = c.phrase.partition_point(|e| (e.at as f64) < tick);
            c.synth.set_tempo(bpm);
            let mut at = 0;
            while at < n {
                // Ends come before starts at the same frame, so repeated notes are retriggered.
                let mut stop = n;
                let Channel { synth, live, .. } = &mut **c;
                live.retain(|v| {
                    let left = match v.until {
                        Until::Key => return true,
                        Until::Frames(f) => f as usize,
                        Until::Tick(t) if playing => ((t - from) / per).max(0.0) as usize,
                        Until::Tick(_) => 0,
                        Until::Clock { end, .. } => ((end as f64 - tick) / per).max(0.0) as usize,
                    };
                    if left <= at {
                        synth.note_off(v.pitch);
                        return false;
                    }
                    stop = stop.min(left);
                    true
                });
                let frame = |t: i64, from: f64| ((t as f64 - from) / per).max(0.0) as usize;
                loop {
                    let song = lane.events.get(next).filter(|e| (e.at as f64) < to).copied();
                    let live = c.phrase.get(next_live).filter(|e| (e.at as f64) < tock).copied();
                    let song = song.map(|e| (e, frame(e.at, from), frame(e.end, from), Until::Tick(e.end as f64)));
                    let live = live.map(|e| (e, frame(e.at, tick), frame(e.end, tick), Until::Clock { at: e.at, end: e.end }));
                    // The next event of both lists.
                    let first = song.is_some_and(|s| live.is_none_or(|l| s.1 <= l.1));
                    let Some((e, start, end, until)) = (if first { song } else { live }) else { break };
                    let start = start.min(n - 1);
                    if start > at {
                        stop = stop.min(start);
                        break;
                    }
                    c.note_on(e.pitch, e.vel, until);
                    stop = stop.min(end.max(at + 1));
                    *(if first { &mut next } else { &mut next_live }) += 1;
                }
                c.synth.render(&mut l[at..stop], &mut r[at..stop]);
                at = stop;
            }
            if lane.id == watch {
                let mut v = [f32::NAN; LIVE];
                c.synth.live(&mut v);
                self.shared.set_report(&v);
            }
            for v in &mut c.live {
                if let Until::Frames(f) = &mut v.until {
                    *f = f.saturating_sub(n as u32);
                }
            }

            for stage in &mut lane.fx {
                stage.run(&mut l[..n], &mut r[..n], bpm, &self.taps, fade, &self.shared);
            }
            if self.plan.tapped[idx] {
                self.taps[idx] = [l, r];
            }
            let peak = lane.desk.run(&l[..n], &r[..n], &duck, tilt_k, &mut self.sums, [&mut self.l, &mut self.r]);
            self.shared.peak(idx, peak);
        }

        for stage in &mut self.plan.fx {
            stage.run(&mut self.l[..n], &mut self.r[..n], bpm, &self.taps, fade, &self.shared);
        }
        let level = db(self.master.now[0]);
        for i in 0..n {
            self.l[i] *= level;
            self.r[i] *= level;
        }
        self.limiter.run(&mut self.l[..n], &mut self.r[..n]);

        if playing && (self.plan.click || from < 0.0) {
            // The first tick of the block that is on a beat, if any.
            let beat = (from / PPQ as f64).ceil() * PPQ as f64;
            let hit = (beat < to).then(|| (((beat - from) / per) as usize).min(n - 1));
            let accent = (beat / PPQ as f64) as i64 % self.plan.beats == 0;
            for i in 0..n {
                if hit == Some(i) {
                    self.click = (1.0, 0.0);
                }
                let hz = if accent { 1760.0 } else { 1175.0 };
                self.click.1 += hz / self.sr;
                self.click.0 *= 1.0 - 90.0 / self.sr;
                let s = sin1(self.click.1) * self.click.0 * self.click.0 * 0.25;
                self.l[i] = (self.l[i] + s).clamp(-1.0, 1.0);
                self.r[i] = (self.r[i] + s).clamp(-1.0, 1.0);
            }
        }

        let (mut pl, mut pr) = (0.0f32, 0.0f32);
        let at = self.shared.scope_at.load(Relaxed);
        for i in 0..n {
            pl = pl.max(self.l[i].abs());
            pr = pr.max(self.r[i].abs());
            self.shared.scope[(at + i) % SCOPE].store(((self.l[i] + self.r[i]) * 0.5).to_bits(), Relaxed);
        }
        self.shared.scope_at.store((at + n) % SCOPE, Relaxed);
        self.shared.peak(MAX_TRACKS, pl);
        self.shared.peak(MAX_TRACKS + 1, pr);
        self.shared.reduction.store(self.limiter.reduction.to_bits(), Relaxed);

        self.clock = tock;
        if playing {
            self.pos = to;
            if let Some(a) = jump {
                self.trace("jump", 0, None);
                self.trace_held();
                self.pos = a;
                self.shared.wrapped.store(true, Relaxed);
                self.release_sequenced();
            }
        }
        n
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::music::{Clip, Note};

    const SR: f32 = 48000.0;

    fn run(e: &mut Engine, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0; frames * 2];
        out.chunks_mut(1024).for_each(|c| e.process(c, 2, |x| x));
        out.chunks(2).map(|f| f[0]).collect()
    }

    fn one_kick(at: i64) -> Song {
        let mut s = Song::empty();
        s.loop_on = false;
        s.fx.clear();
        s.add_track(Kind::DrumKit, 0);
        let mut c = Clip::new(0, PPQ * 4);
        c.notes.push(Note::new(at, 60, 36, 127));
        s.tracks[0].clips.push(c);
        s
    }

    fn onset(x: &[f32]) -> usize {
        x.iter().position(|v| v.abs() > 0.02).unwrap()
    }

    #[test]
    fn notes_are_placed_to_the_sample() {
        // At 120 bpm a beat is 24000 frames.
        let mut found = vec![];
        for at in [0, PPQ] {
            let (mut e, mut link) = pair(SR);
            link.cmds.push(Cmd::Plan(Plan::new(&one_kick(at), &Known::default(), SR, false))).ok();
            run(&mut e, 4096);
            link.cmds.push(Cmd::Play(0.0)).ok();
            found.push(onset(&run(&mut e, 48000)));
        }
        assert!((found[1] as i64 - found[0] as i64 - 24000).abs() <= 1, "{found:?}");
    }

    #[test]
    fn loop_set_during_playback_applies() {
        let mut s = one_kick(0);
        let (mut e, mut link) = pair(SR);
        link.cmds.push(Cmd::Plan(Plan::new(&s, &Known::default(), SR, false))).ok();
        link.cmds.push(Cmd::Play(0.0)).ok();
        run(&mut e, 4800);
        (s.loop_on, s.loop_end) = (true, PPQ);
        link.cmds.push(Cmd::Plan(Plan::new(&s, &Plan::known(&s), SR, false))).ok();
        run(&mut e, 60000);
        assert!(e.pos < PPQ as f64, "{}", e.pos);
    }

    #[test]
    fn loop_repeats_with_exact_period() {
        let mut s = one_kick(0);
        s.loop_on = true;
        s.loop_end = PPQ;
        let (mut e, mut link) = pair(SR);
        link.cmds.push(Cmd::Plan(Plan::new(&s, &Known::default(), SR, false))).ok();
        link.cmds.push(Cmd::Play(0.0)).ok();
        run(&mut e, 24000);
        let a = run(&mut e, 24000);
        let b = run(&mut e, 24000);
        assert!((onset(&a) as i64 - onset(&b) as i64).abs() <= 1);
        assert!(e.pos < PPQ as f64);
    }

    #[test]
    fn plans_are_returned_and_channels_kept() {
        let mut s = one_kick(0);
        let (mut e, mut link) = pair(SR);
        link.cmds.push(Cmd::Plan(Plan::new(&s, &Known::default(), SR, false))).ok();
        run(&mut e, 64);
        let known = Plan::known(&s);
        s.bpm = 90.0;
        link.cmds.push(Cmd::Plan(Plan::new(&s, &known, SR, false))).ok();
        run(&mut e, 64);
        assert!(e.plan.lanes[0].channel.is_some());
        assert_eq!(link.trash.slots(), 2);
    }

    #[test]
    fn output_is_limited() {
        let mut s = crate::demo::demo();
        s.tracks.iter_mut().for_each(|t| t.mix[mix::LEVEL] = 6.0);
        s.master[0] = 6.0;
        let (mut e, mut link) = pair(SR);
        link.cmds.push(Cmd::Plan(Plan::new(&s, &Known::default(), SR, false))).ok();
        link.cmds.push(Cmd::Play(PPQ as f64 * 32.0)).ok();
        let x = run(&mut e, 48000 * 4);
        assert!(x.iter().all(|v| v.is_finite() && v.abs() <= 0.99));
    }

    #[test]
    fn stop_is_followed_by_silence() {
        let s = crate::demo::demo();
        let (mut e, mut link) = pair(SR);
        link.cmds.push(Cmd::Plan(Plan::new(&s, &Known::default(), SR, false))).ok();
        link.cmds.push(Cmd::Play(PPQ as f64 * 40.0)).ok();
        run(&mut e, 48000);
        link.cmds.push(Cmd::Stop).ok();
        run(&mut e, 48000 * 25);
        assert!(run(&mut e, 4800).iter().all(|v| v.abs() < 0.001));
    }

    #[test]
    fn effects_are_kept_when_moved_and_silent_when_removed() {
        let mut s = one_kick(0);
        let mut slot = Slot::new(s.new_id(), FxKind::Delay, 0).with("echo.mix", 1.0);
        slot.values[1] = 0.9;
        s.tracks[0].fx.push(slot);
        let (mut e, mut link) = pair(SR);
        link.cmds.push(Cmd::Plan(Plan::new(&s, &Known::default(), SR, false))).ok();
        link.cmds.push(Cmd::Play(0.0)).ok();
        run(&mut e, 24000);
        let known = Plan::known(&s);
        // A second effect is put in front. The echoes of the first must go on.
        let eq = Slot::new(s.new_id(), FxKind::Eq, 0);
        s.tracks[0].fx.insert(0, eq);
        link.cmds.push(Cmd::Plan(Plan::new(&s, &known, SR, false))).ok();
        let peak = |x: Vec<f32>| x.iter().fold(0.0f32, |a, b| a.max(b.abs()));
        assert!(peak(run(&mut e, 48000)) > 0.02);
        assert!(e.plan.lanes[0].fx.iter().all(|f| f.unit.is_some()));
        // A bypassed delay lets the dry signal pass, and the echoes end.
        let known = Plan::known(&s);
        s.tracks[0].fx[1].on = false;
        link.cmds.push(Cmd::Plan(Plan::new(&s, &known, SR, false))).ok();
        run(&mut e, 48000 * 4);
        assert!(peak(run(&mut e, 48000)) < 0.002);
        link.cmds.push(Cmd::Play(0.0)).ok();
        assert!(peak(run(&mut e, 12000)) > 0.1);
    }

    #[test]
    fn midi_effects_are_heard_as_realized() {
        let mut s = crate::demo::demo();
        s.swing = 0.3;
        for (i, t) in s.tracks.iter_mut().enumerate() {
            use crate::midi::{MidiKind::*, MidiSlot};
            t.midi = [Echo, Arpeggiator, Humanizer, Strum].map(|k| MidiSlot::new(k, i)).into();
            t.midi[1].on = i % 2 == 0;
        }
        let list = |s: &Song| {
            let plan = Plan::new(s, &Known::default(), SR, false);
            plan.lanes.iter().map(|l| l.events.iter().map(|e| (e.at, e.pitch, e.vel.to_bits())).collect::<Vec<_>>()).collect::<Vec<_>>()
        };
        let before = list(&s);
        let ctx: Vec<_> = s.tracks.iter().map(|t| midi::Ctx::of(&s, t)).collect();
        s.tracks.iter_mut().zip(&ctx).for_each(|(t, ctx)| midi::realize(t, 4, ctx));
        assert!(before.iter().all(|l| !l.is_empty()) && before == list(&s));
    }

    #[test]
    fn live_phrases_are_continued_when_replaced() {
        let mut s = Song::empty();
        s.fx.clear();
        s.add_track(Kind::ALL[0], 0);
        let (mut e, mut link) = pair(SR);
        link.cmds.push(Cmd::Plan(Plan::new(&s, &Known::default(), SR, false))).ok();
        run(&mut e, 4096);
        let track = s.tracks[0].id;
        let now = link.shared.clock() as i64;
        let ev = |at: i64, end: i64, pitch| Event { at: now + at, end: now + end, pitch, vel: 0.8 };
        let live = |e: &Engine| e.plan.lanes[0].channel.as_ref().unwrap().live.iter().map(|l| l.pitch).collect::<Vec<_>>();
        let mut send = |e: &mut Engine, events, frames| {
            link.cmds.push(Cmd::Phrase { track, events }).ok();
            run(e, frames);
            live(e)
        };
        // A beat is 24000 frames. Notes are played while the transport is stopped.
        assert_eq!(send(&mut e, vec![ev(-5, 9000, 60), ev(240, 480, 64)], 1024), [60]);
        // The first note is kept, a second one is added, and the end is moved to the past.
        assert_eq!(send(&mut e, vec![ev(-5, 9000, 60), ev(240, 480, 65)], 12000), [60, 65]);
        assert_eq!(send(&mut e, vec![ev(-5, 10, 60), ev(240, 480, 65)], 64), [65]);
        assert_eq!(send(&mut e, vec![ev(-5, 10, 60), ev(240, 480, 65)], 24000), [0u8; 0]);
        assert_eq!(send(&mut e, vec![], 64), [0u8; 0]);
        // A phrase is kept when the song is edited.
        let now = link.shared.clock() as i64;
        link.cmds.push(Cmd::Phrase { track, events: vec![Event { at: now, end: now + 9000, pitch: 50, vel: 0.5 }] }).ok();
        run(&mut e, 64);
        link.cmds.push(Cmd::Plan(Plan::new(&s, &Plan::known(&s), SR, false))).ok();
        run(&mut e, 64);
        assert_eq!(live(&e), [50]);
    }

    /// The left channel of a song from the start, without the settling of the gains.
    fn listen(s: &Song, frames: usize) -> Vec<f32> {
        let (mut e, mut link) = pair(SR);
        link.cmds.push(Cmd::Plan(Plan::new(s, &Known::default(), SR, false))).ok();
        run(&mut e, 9600);
        link.cmds.push(Cmd::Play(0.0)).ok();
        run(&mut e, frames)
    }
    fn loudest(x: &[f32]) -> f32 {
        x.iter().fold(0.0, |a, b| a.max(b.abs()))
    }

    /// A kick on the first beat and a held organ note, both without sends.
    fn kick_and_organ() -> Song {
        let mut s = one_kick(PPQ);
        s.add_track(Kind::TonewheelOrgan, 0);
        let mut c = Clip::new(0, PPQ * 4);
        c.notes.push(Note::new(0, PPQ * 4, 60, 100));
        s.tracks[1].clips.push(c);
        s.tracks.iter_mut().for_each(|t| t.route.sends.clear());
        s
    }

    #[test]
    fn buses_carry_groups() {
        let mut s = kick_and_organ();
        let direct = listen(&s, 48000);
        let (a, b) = (s.add_bus(), s.add_bus());
        let (a, b) = (s.buses[a].id, s.buses[b].id);
        s.tracks.iter_mut().for_each(|t| t.route.out = Some(b));
        // The later bus goes to the earlier one, so the order is not that of the list.
        s.buses[3].route.out = Some(a);
        let grouped = listen(&s, 48000);
        assert!(direct.iter().zip(&grouped).all(|(a, b)| (a - b).abs() < 1e-4) && loudest(&direct) > 0.1);
        s.buses[2].mute = true;
        assert!(loudest(&listen(&s, 48000)) < 1e-6);
    }

    #[test]
    fn compressors_follow_a_muted_key() {
        let mut s = kick_and_organ();
        s.tracks[0].mute = true;
        let i = FxKind::Compressor.info().presets.iter().position(|p| p.0 == "Sidechain Pump").unwrap();
        s.tracks[1].fx = vec![Slot::new(50, FxKind::Compressor, i).with("dynamics.threshold", -20.0)];
        let free = listen(&s, 40000);
        s.tracks[1].fx[0].keys = vec![s.tracks[0].id];
        let keyed = listen(&s, 40000);
        // The kick is at frame 24000. Before it, the organ is not reduced by its own level.
        let (before, after) = (loudest(&keyed[18000..23000]), loudest(&keyed[25000..28000]));
        assert!(after < before * 0.5, "{before} {after}");
        assert!(loudest(&free[18000..23000]) < before);
        // Several keys are added together, here with an empty track.
        let quiet = s.add_track(Kind::TonewheelOrgan, 0);
        let quiet = s.tracks[quiet].id;
        s.tracks[1].fx[0].keys.push(quiet);
        assert_eq!(listen(&s, 40000), keyed);
        s.tracks[1].fx[0].keys.remove(0);
        let x = listen(&s, 40000);
        assert!(loudest(&x[25000..28000]) > loudest(&x[18000..23000]) * 0.8);
        s.tracks[1].fx[0].keys = vec![s.tracks[0].id];
        // The same with the key on a bus and on the master.
        s.tracks[0].mute = false;
        let slot = std::mem::take(&mut s.tracks[1].fx).remove(0);
        let b = s.add_bus();
        s.tracks[1].route.out = Some(s.buses[b].id);
        s.buses[b].fx = vec![slot.clone()];
        s.tracks[0].mute = true;
        let x = listen(&s, 40000);
        assert!(loudest(&x[25000..28000]) < loudest(&x[18000..23000]) * 0.5);
        s.buses[b].fx.clear();
        s.fx = vec![slot];
        let x = listen(&s, 40000);
        assert!(loudest(&x[25000..28000]) < loudest(&x[18000..23000]) * 0.5);
    }

    #[test]
    fn the_shown_device_is_reported() {
        let mut s = kick_and_organ();
        let limiter = Slot::new(50, FxKind::PeakLimiter, 0).with("limiter.gain", 24.0);
        s.tracks[1].fx = vec![Slot { keys: vec![s.tracks[0].id], ..limiter }];
        let (mut e, mut link) = pair(SR);
        link.cmds.push(Cmd::Plan(Plan::new(&s, &Known::default(), SR, false))).ok();
        link.cmds.push(Cmd::Play(0.0)).ok();
        let shared = link.shared.clone();
        run(&mut e, 4800);
        assert!(shared.report()[0].is_nan() && shared.take_level(live::IN) == 0.0);
        shared.watch(50);
        run(&mut e, 30000);
        let levels: [f32; live::LEVELS] = std::array::from_fn(|i| shared.take_level(i));
        assert!(levels[live::IN] > 0.05 && levels[live::OUT + 1] > levels[live::IN + 1]);
        assert!(levels[live::SIDE] > 0.05 && levels[live::REDUCTION] > 1.0);
        assert!(shared.report()[0] >= 0.0);
        // For a track, the values of its synth are given, and there are no levels.
        shared.watch(s.tracks[1].id);
        run(&mut e, 4800);
        assert!(shared.report()[0].is_nan() || shared.report()[0] <= 1.0);
        assert_eq!(shared.take_level(live::IN), 0.0);
    }

    #[test]
    fn a_watched_effect_is_recorded() {
        let mut s = kick_and_organ();
        // The note is longer than the recording.
        s.tracks[1].clips[0].len = PPQ * 64;
        s.tracks[1].clips[0].span = PPQ * 64;
        s.tracks[1].clips[0].notes[0].len = PPQ * 64;
        s.tracks[1].fx = vec![Slot::new(50, FxKind::Scope, 0), Slot::new(51, FxKind::Scope, 0)];
        let (mut e, mut link) = pair(SR);
        link.cmds.push(Cmd::Plan(Plan::new(&s, &Known::default(), SR, false))).ok();
        link.cmds.push(Cmd::Play(0.0)).ok();
        run(&mut e, 4800);
        assert_eq!(link.shared.watched(3000)[0], vec![0.0; 3000]);
        link.shared.watch(50);
        run(&mut e, 4800);
        let first = link.shared.watched(WATCH + 9);
        assert!(loudest(&first[0]) > 0.05 && loudest(&first[0][..WATCH - 5000]) == 0.0);
        // The ring goes on after its end, and starts empty for another effect.
        run(&mut e, WATCH);
        assert!(link.shared.watched(WATCH)[1].chunks(4800).all(|c| loudest(c) > 0.05));
        link.shared.watch(51);
        run(&mut e, 480);
        assert_eq!(loudest(&link.shared.watched(9600)[0][..9000]), 0.0);
    }

    #[test]
    fn solo_follows_the_signal() {
        let mut s = kick_and_organ();
        let reverb = s.buses[1].id;
        s.tracks[1].route.set_level(reverb, 0.7);
        let b = s.add_bus();
        s.tracks[1].route.out = Some(s.buses[b].id);
        let wires = |s: &Song| {
            let p = Plan::new(s, &Known::default(), SR, false);
            let on = |d: &Desk| d.wires.iter().filter(|w| w.goal > 0.0).map(|w| w.to).collect::<Vec<_>>();
            p.lanes.iter().map(|l| on(&l.desk)).chain(p.buses.iter().map(|b| on(&b.desk))).collect::<Vec<_>>()
        };
        let group = s.buses[b].id;
        // A soloed track is heard with its bus and its reverb.
        s.tracks[1].solo = true;
        assert_eq!(wires(&s)[..2], [vec![], vec![reverb, group]]);
        assert_eq!(wires(&s)[3..], [vec![0], vec![0]]);
        // Of a soloed reverb, the dry signals are not heard.
        s.tracks[1].solo = false;
        s.buses[1].solo = true;
        assert_eq!(wires(&s)[1], [reverb]);
        assert_eq!(wires(&s)[3..], [vec![0], vec![]]);
    }

    #[test]
    fn outputs_are_changed_without_a_click() {
        let mut s = kick_and_organ();
        s.tracks[0].mute = true;
        let step = |x: &[f32]| x.windows(2).fold(0.0f32, |a, w| a.max((w[1] - w[0]).abs()));
        let (mut e, mut link) = pair(SR);
        link.cmds.push(Cmd::Plan(Plan::new(&s, &Known::default(), SR, false))).ok();
        link.cmds.push(Cmd::Play(0.0)).ok();
        run(&mut e, 24000);
        let usual = step(&run(&mut e, 4800));
        s.tracks[1].route.out = Some(s.buses[0].id);
        s.buses[0].mute = true;
        let known = Plan::known(&s);
        link.cmds.push(Cmd::Plan(Plan::new(&s, &known, SR, false))).ok();
        let x = run(&mut e, 9600);
        assert!(step(&x) < usual * 1.5, "{usual} {}", step(&x));
        assert!(loudest(&x[4800..]) < 1e-4);
    }

    #[test]
    fn swing_can_be_removed() {
        for swing in [0.0, 0.33, 0.7] {
            for t in 0..960 {
                assert!((swung(unswung(t, swing), swing) - t).abs() <= 2, "{t} {swing}");
            }
        }
    }

    #[test]
    fn swing_keeps_beats_fixed() {
        assert_eq!(swung(480, 0.5), 480);
        assert_eq!(swung(120, 0.5), 180);
        assert_eq!(swung(240, 0.5), 240);
        assert_eq!(swung(121, 0.0), 121);
    }
}
