//! The real-time engine: sequencer, mixer and master chain.
//!
//! The song is compiled on the UI thread to a [`Plan`] and sent over a lock-free queue. Plans
//! that are no longer in use are sent back, so that nothing is freed on the audio thread.

use crate::dsp::{OnePole, db, sin1};
use crate::fx::limiter::Limiter;
use crate::fx::{Ctx, Effect, FxKind, Slot};
use crate::music::{MASTER, MAX_TRACKS, MIX, PPQ, Song, mix};
use crate::params::Smooth;
use crate::synth::{Kind, MAX_BLOCK, Synth};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

pub const SCOPE: usize = 8192;

/// State written by the audio thread and read by the UI.
pub struct Shared {
    pos: AtomicU64,
    pub playing: AtomicBool,
    /// Set by a jump from the loop end to its start, cleared when playback is started.
    pub wrapped: AtomicBool,
    meters: Vec<AtomicU32>,
    scope: Vec<AtomicU32>,
    scope_at: AtomicUsize,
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
        let zeros = |n| (0..n).map(|_| AtomicU32::new(0)).collect();
        Self {
            pos: AtomicU64::new(0),
            playing: AtomicBool::new(false),
            wrapped: AtomicBool::new(false),
            meters: zeros(MAX_TRACKS + 2),
            scope: zeros(SCOPE),
            scope_at: AtomicUsize::new(0),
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
}

#[derive(Clone, Copy)]
struct Event {
    at: i64,
    end: i64,
    pitch: u8,
    vel: f32,
}

#[derive(Clone, Copy)]
enum Until {
    Tick(f64),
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
    mix: Smooth,
    gain: [f32; 2],
    tilt: [OnePole; 2],
}

impl Channel {
    pub fn new(synth: Box<dyn Synth>) -> Box<Self> {
        Box::new(Self {
            synth,
            live: Vec::with_capacity(MAX_LIVE),
            mix: Smooth::new(MIX),
            gain: [0.0; 2],
            tilt: Default::default(),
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
    unit: Option<Unit>,
}

impl Stage {
    fn new(s: &Slot, known: &Known, sr: f32) -> Self {
        let unit = (!known.fx.contains(&(s.id, s.kind)))
            .then(|| Unit { effect: s.build(sr), wet: s.on as u8 as f32 });
        Self { id: s.id, kind: s.kind, on: s.on, values: s.values.clone(), unit }
    }

    /// Processes a block in place. While bypassed, the input is passed on times `dry`: 1 for
    /// effects in a chain and 0 for sends.
    fn run(&mut self, l: &mut [f32], r: &mut [f32], ctx: &Ctx, dry: f32, step: f32) {
        let on = self.on;
        let Some(u) = &mut self.unit else { return };
        if on && u.wet == 1.0 {
            return u.effect.process(l, r, ctx);
        }
        let n = l.len();
        if !on && u.wet == 0.0 {
            l.iter_mut().chain(r).for_each(|x| *x *= dry);
            return;
        }
        let (mut a, mut b) = ([0.0; MAX_BLOCK], [0.0; MAX_BLOCK]);
        a[..n].copy_from_slice(l);
        b[..n].copy_from_slice(r);
        u.effect.process(l, r, ctx);
        for i in 0..n {
            u.wet = (u.wet + if on { step } else { -step }).clamp(0.0, 1.0);
            l[i] = l[i] * u.wet + a[i] * dry * (1.0 - u.wet);
            r[i] = r[i] * u.wet + b[i] * dry * (1.0 - u.wet);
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
    fx: Vec<(u32, FxKind)>,
}

struct Lane {
    id: u32,
    kind: Kind,
    channel: Option<Box<Channel>>,
    fx: Vec<Stage>,
    values: Vec<f32>,
    mix: Vec<f32>,
    audible: bool,
    /// Sorted by start time, with repeats unrolled.
    events: Vec<Event>,
}

/// A song in the form used by the audio thread.
pub struct Plan {
    lanes: Vec<Lane>,
    sends: Vec<Stage>,
    fx: Vec<Stage>,
    bpm: f64,
    beats: i64,
    master: Vec<f32>,
    range: Option<(f64, f64)>,
    click: bool,
}

/// Moves every second sixteenth later by up to a sixteenth.
fn swung(t: i64, swing: f32) -> i64 {
    let s16 = PPQ / 4;
    let r = t.rem_euclid(s16 * 2);
    let push = (s16 as f32 * swing) as i64;
    t - r + if r < s16 { r * (s16 + push) / s16 } else { s16 + push + (r - s16) * (s16 - push) / s16 }
}

impl Plan {
    /// Compiles a song. The synths and effects that are not in `known` are created here.
    pub fn new(song: &Song, known: &Known, sr: f32, click: bool) -> Box<Plan> {
        let solo = song.tracks.iter().any(|t| t.solo);
        let lanes = song.tracks.iter().take(MAX_TRACKS).map(|t| {
            let mut events = vec![];
            for c in &t.clips {
                let mut base = c.start;
                while base < c.end() {
                    for n in &c.notes {
                        let at = base + n.start;
                        if n.start >= c.len || at >= c.end() {
                            continue;
                        }
                        let end = (at + n.len).min(base + c.len).min(c.end());
                        let vel = n.vel as f32 / 127.0;
                        let (at, end) = (swung(at, song.swing), swung(end, song.swing));
                        events.push(Event { at, end: end.max(at + 1), pitch: n.pitch, vel });
                    }
                    base += c.len;
                }
            }
            events.sort_by_key(|e| e.at);
            let channel = (!known.lanes.contains(&(t.id, t.patch.kind)))
                .then(|| Channel::new(t.patch.build(sr)));
            Lane {
                id: t.id,
                kind: t.patch.kind,
                channel,
                fx: t.fx.iter().map(|s| Stage::new(s, known, sr)).collect(),
                values: t.patch.values.clone(),
                mix: t.mix.clone(),
                audible: !t.mute && (!solo || t.solo),
                events,
            }
        });
        Box::new(Plan {
            lanes: lanes.collect(),
            sends: song.sends.iter().map(|s| Stage::new(s, known, sr)).collect(),
            fx: song.fx.iter().map(|s| Stage::new(s, known, sr)).collect(),
            bpm: song.bpm as f64,
            beats: song.beats as i64,
            master: song.master.clone(),
            range: song.loop_on.then_some((song.loop_start as f64, song.loop_end as f64)),
            click,
        })
    }

    pub fn known(song: &Song) -> Known {
        let tracks = || song.tracks.iter().take(MAX_TRACKS);
        let slots = song.sends.iter().chain(&song.fx).chain(tracks().flat_map(|t| &t.fx));
        Known {
            lanes: tracks().map(|t| (t.id, t.patch.kind)).collect(),
            fx: slots.map(|s| (s.id, s.kind)).collect(),
        }
    }

    fn stages(&mut self) -> impl Iterator<Item = &mut Stage> {
        let lanes = self.lanes.iter_mut().flat_map(|l| &mut l.fx);
        self.sends.iter_mut().chain(&mut self.fx).chain(lanes)
    }
}

type Buf = [f32; MAX_BLOCK];

pub struct Engine {
    sr: f32,
    cmds: Consumer<Cmd>,
    trash: Producer<Box<Plan>>,
    pub shared: Arc<Shared>,
    plan: Box<Plan>,
    pos: f64,
    playing: bool,
    /// Whether the loop end applies: false when playback was started after it.
    looping: bool,
    limiter: Limiter,
    master: Smooth,
    duck: f32,
    click: (f32, f32),
    l: Buf,
    r: Buf,
}

/// The UI side of the queues.
pub struct Link {
    pub cmds: Producer<Cmd>,
    trash: Consumer<Box<Plan>>,
    pub shared: Arc<Shared>,
}

impl Link {
    /// Drops the plans, and with them the synths, that the engine has returned.
    pub fn collect(&mut self) {
        while self.trash.pop().is_ok() {}
    }
}

pub fn pair(sr: f32) -> (Engine, Link) {
    let (tx, cmds) = RingBuffer::new(256);
    let (trash, rx) = RingBuffer::new(256);
    let shared = Arc::new(Shared::new());
    let engine = Engine {
        sr,
        cmds,
        trash,
        shared: shared.clone(),
        plan: Plan::new(&Song::empty(), &Known::default(), sr, false),
        pos: 0.0,
        playing: false,
        looping: false,
        limiter: Limiter::new(sr),
        master: Smooth::new(MASTER),
        duck: 1.0,
        click: (0.0, 0.0),
        l: [0.0; MAX_BLOCK],
        r: [0.0; MAX_BLOCK],
    };
    (engine, Link { cmds: tx, trash: rx, shared })
}

impl Engine {
    pub fn latency(&self) -> usize {
        self.limiter.latency()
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
                        c.mix.set(&lane.mix, fresh);
                    }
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
                let old = std::mem::replace(&mut self.plan, new);
                if let Err(rtrb::PushError::Full(p)) = self.trash.push(old) {
                    // A leak is preferred to a free on this thread. The queue is as long as
                    // the command queue, so this is only reached if the UI has stalled.
                    std::mem::forget(p);
                }
            }
            Cmd::Play(at) => {
                self.release_sequenced();
                self.pos = at;
                self.playing = true;
                self.looping = self.plan.range.is_some_and(|r| at < r.1);
                self.chase();
            }
            Cmd::Stop => {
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
            }
            Cmd::NoteOn { track, pitch, vel, frames } => {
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
            Cmd::NoteOff { track, pitch } => {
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

        let (mut dl, mut dr, mut rl, mut rr) =
            ([0.0; MAX_BLOCK], [0.0; MAX_BLOCK], [0.0; MAX_BLOCK], [0.0; MAX_BLOCK]);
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
        let mut duck = [1.0; MAX_BLOCK];
        let duck_step = (self.plan.bpm / 60.0 / 0.8) as f32 / self.sr;
        for (d, k) in duck[..n].iter_mut().zip(&kicks) {
            self.duck = if *k { 0.0 } else { (self.duck + duck_step).min(1.0) };
            *d = (1.0 - self.duck) * (1.0 - self.duck);
        }

        let ctx = Ctx { bpm: self.plan.bpm as f32 };
        // A bypass fades over 10 ms.
        let fade = 100.0 / self.sr;
        let tilt_k = OnePole::coef(700.0, self.sr);
        for (idx, lane) in self.plan.lanes.iter_mut().enumerate() {
            let Some(c) = &mut lane.channel else { continue };
            let (mut l, mut r) = ([0.0; MAX_BLOCK], [0.0; MAX_BLOCK]);
            let mut next = if playing {
                lane.events.partition_point(|e| (e.at as f64) < from)
            } else {
                lane.events.len()
            };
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
                    };
                    if left <= at {
                        synth.note_off(v.pitch);
                        return false;
                    }
                    stop = stop.min(left);
                    true
                });
                while let Some(e) = lane.events.get(next).filter(|e| (e.at as f64) < to) {
                    let offset = (((e.at as f64 - from) / per) as usize).min(n - 1);
                    if offset > at {
                        stop = stop.min(offset);
                        break;
                    }
                    c.note_on(e.pitch, e.vel, Until::Tick(e.end as f64));
                    let end = ((e.end as f64 - from) / per) as usize;
                    stop = stop.min(end.max(at + 1));
                    next += 1;
                }
                c.synth.render(&mut l[at..stop], &mut r[at..stop]);
                at = stop;
            }
            for v in &mut c.live {
                if let Until::Frames(f) = &mut v.until {
                    *f = f.saturating_sub(n as u32);
                }
            }

            for stage in &mut lane.fx {
                stage.run(&mut l[..n], &mut r[..n], &ctx, 1.0, fade);
            }

            c.mix.step();
            let m = &c.mix.now;
            let g = if lane.audible { db(m[mix::LEVEL]) } else { 0.0 };
            // Constant-power pan with unity gain at the centre.
            let a = (m[mix::PAN] + 1.0) * std::f32::consts::FRAC_PI_4;
            let goal = [g * a.cos() * std::f32::consts::SQRT_2, g * a.sin() * std::f32::consts::SQRT_2];
            let (lo, hi) = (db(-m[mix::TONE] * 9.0), db(m[mix::TONE] * 9.0));
            let (ds, rs) = (m[mix::DELAY] * m[mix::DELAY], m[mix::REVERB] * m[mix::REVERB]);
            let depth = m[mix::DUCK];
            let mut peak = 0.0f32;
            for i in 0..n {
                for (g, t) in c.gain.iter_mut().zip(goal) {
                    *g += (t - *g) * 0.004;
                }
                let d = 1.0 - depth * duck[i];
                let low = c.tilt[0].lp(l[i], tilt_k);
                let x = (low * lo + (l[i] - low) * hi) * c.gain[0] * d;
                let low = c.tilt[1].lp(r[i], tilt_k);
                let y = (low * lo + (r[i] - low) * hi) * c.gain[1] * d;
                self.l[i] += x;
                self.r[i] += y;
                dl[i] += x * ds;
                dr[i] += y * ds;
                rl[i] += x * rs;
                rr[i] += y * rs;
                peak = peak.max(x.abs()).max(y.abs());
            }
            self.shared.peak(idx, peak);
        }

        if let [delay, reverb] = &mut self.plan.sends[..] {
            delay.run(&mut dl[..n], &mut dr[..n], &ctx, 0.0, fade);
            for i in 0..n {
                // A part of the echo is sent on to the reverb, which places both in one space.
                rl[i] += dl[i] * 0.15;
                rr[i] += dr[i] * 0.15;
            }
            reverb.run(&mut rl[..n], &mut rr[..n], &ctx, 0.0, fade);
        }
        for i in 0..n {
            self.l[i] += dl[i] + rl[i];
            self.r[i] += dr[i] + rr[i];
        }
        for stage in &mut self.plan.fx {
            stage.run(&mut self.l[..n], &mut self.r[..n], &ctx, 1.0, fade);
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

        if playing {
            self.pos = to;
            if let Some(a) = jump {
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
    fn swing_keeps_beats_fixed() {
        assert_eq!(swung(480, 0.5), 480);
        assert_eq!(swung(120, 0.5), 180);
        assert_eq!(swung(240, 0.5), 240);
        assert_eq!(swung(121, 0.0), 121);
    }
}
