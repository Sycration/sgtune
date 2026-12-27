//! # Routing
//!
//! The signal of every track and bus is sent to one **output**, the master or a [`Bus`], and in
//! addition to any number of **sends**, which are copies with their own level. An effect can also
//! have **keys**: signals by which it is controlled instead of by its own input, as in a sidechain
//! compressor. Several keys are added together.
//!
//! ```text
//!  track ─▶ effects ─┬─▶ strip ─┬─▶ output: master or bus
//!                    │          └─▶ sends:  buses
//!                    └─▶ keys of effects on other tracks, on buses and on the master
//! ```
//!
//! - Sends are taken after the strip, so they follow its level and mute.
//! - Keys are taken before the strip. A muted track can therefore control a compressor.
//! - A bus is used like a track without an instrument: it has effects, a strip, an output and
//!   sends. Groups and shared effects are both made with buses.
//!
//! Tracks and buses are referred to by their ids, which are unique among both and are written to
//! song files. **There are never loops**: links are only made if [`Song::can_link`] is true, and
//! [`Song::repair_links`] removes any others from a file. All signals are therefore available in
//! the same block, without any added delay.

use crate::fx::{FxKind, Slot};
use crate::music::{MIX, Song, mix, mix_serde};
use crate::params::{self, Curve, ParamDef, Unit, p};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// The most buses in a song.
pub const MAX_BUSES: usize = 8;

/// The level of a send. The amplitude is the square of the value.
pub static SEND: ParamDef = p("Send", "Level", 0.0, 1.0, 0.0, Curve::Lin, Unit::Pct);

/// A copy of a signal that is sent to a bus.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Send {
    pub to: u32,
    pub level: f32,
}

/// Where the signal of a track or bus goes.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
pub struct Route {
    /// The id of a bus, or `None` for the master.
    #[serde(default)]
    pub out: Option<u32>,
    #[serde(default)]
    pub sends: Vec<Send>,
}

impl Route {
    /// The level of the send to a bus; 0 if there is none.
    pub fn level(&self, to: u32) -> f32 {
        self.sends.iter().find(|s| s.to == to).map_or(0.0, |s| s.level)
    }
    /// Sets the level of the send to a bus. The send is added or removed as needed.
    pub fn set_level(&mut self, to: u32, level: f32) {
        self.sends.retain(|s| s.to != to);
        if level > 0.0 {
            self.sends.push(Send { to, level });
        }
    }
}

/// A place where signals are added together, with its own effects and strip.
#[derive(Clone, Serialize, Deserialize)]
pub struct Bus {
    #[serde(default)]
    pub id: u32,
    pub name: String,
    pub color: u8,
    /// The strip, with the parameters of a track.
    #[serde(with = "mix_serde")]
    pub mix: Vec<f32>,
    #[serde(default)]
    pub fx: Vec<Slot>,
    #[serde(default)]
    pub route: Route,
    pub mute: bool,
    pub solo: bool,
}

impl Bus {
    pub fn new(id: u32, name: &str, color: u8) -> Self {
        let mut mix = params::defaults(MIX);
        mix[mix::LEVEL] = 0.0;
        Self { id, name: name.into(), color, mix, fx: vec![], route: Route::default(), mute: false, solo: false }
    }
}

/// The two buses of a new song: a delay and a reverb without a dry part. A part of the echoes is
/// sent on to the reverb, which places both in one space.
pub fn default_buses(ids: [u32; 2]) -> Vec<Bus> {
    let mut delay = Bus::new(ids[0], "Delay", 5);
    delay.fx = vec![Slot::new(0, FxKind::Delay, 0).with("echo.mix", 1.0)];
    delay.route.set_level(ids[1], 0.387);
    let mut reverb = Bus::new(ids[1], "Reverb", 6);
    reverb.fx = vec![Slot::new(0, FxKind::Reverb, 0).with("room.mix", 1.0)];
    vec![delay, reverb]
}

impl Song {
    /// The ids of all tracks, followed by those of all buses. The positions in this list are the
    /// ones in [`order`](Self::order).
    pub fn sources(&self) -> Vec<u32> {
        self.tracks.iter().map(|t| t.id).chain(self.buses.iter().map(|b| b.id)).collect()
    }
    pub fn bus(&self, id: u32) -> Option<&Bus> {
        self.buses.iter().find(|b| b.id == id)
    }
    pub fn bus_with(&self, kind: FxKind) -> Option<u32> {
        self.buses.iter().find(|b| b.fx.first().is_some_and(|f| f.kind == kind)).map(|b| b.id)
    }
    /// The name of a track or bus.
    pub fn source_name(&self, id: u32) -> &str {
        let track = self.tracks.iter().find(|t| t.id == id).map(|t| &t.name);
        track.or(self.bus(id).map(|b| &b.name)).map_or("", |n| n)
    }
    fn routes_mut(&mut self) -> impl Iterator<Item = (u32, &mut Route)> {
        let tracks = self.tracks.iter_mut().map(|t| (t.id, &mut t.route));
        tracks.chain(self.buses.iter_mut().map(|b| (b.id, &mut b.route)))
    }

    /// The outputs and sends between tracks and buses, as pairs of ids. Links to the master are
    /// not listed.
    pub fn signals(&self) -> Vec<(u32, u32)> {
        let tracks = self.tracks.iter().map(|t| (t.id, &t.route));
        let all = tracks.chain(self.buses.iter().map(|b| (b.id, &b.route)));
        all.flat_map(|(id, r)| r.out.into_iter().chain(r.sends.iter().map(|s| s.to)).map(move |to| (id, to))).collect()
    }

    /// The signals and the keys: the first of each pair has to be processed before the second.
    /// Keys on the master are not listed, as it is always the last.
    fn links(&self) -> Vec<(u32, u32)> {
        let chains = self.tracks.iter().map(|t| (t.id, &t.fx)).chain(self.buses.iter().map(|b| (b.id, &b.fx)));
        let keys = chains.flat_map(|(id, fx)| fx.iter().flat_map(move |s| s.keys.iter().map(move |k| (*k, id))));
        let mut v = self.signals();
        v.extend(keys);
        v
    }

    /// Whether `to` can receive a signal or key from `from` without a loop. For the master, `to`
    /// is `None`.
    pub fn can_link(&self, from: u32, to: Option<u32>) -> bool {
        let Some(to) = to else { return true };
        let links = self.links();
        // Everything that depends on `to`.
        let mut later = vec![to];
        let mut i = 0;
        while i < later.len() {
            let source = later[i];
            for l in links.iter().filter(|l| l.0 == source) {
                if !later.contains(&l.1) {
                    later.push(l.1);
                }
            }
            i += 1;
        }
        !later.contains(&from)
    }

    /// The order in which tracks and buses are processed, as positions in
    /// [`sources`](Self::sources): each one comes after all signals and keys that it receives.
    pub fn order(&self) -> Vec<usize> {
        let ids = self.sources();
        let links = self.links();
        let mut left: Vec<usize> = (0..ids.len()).collect();
        let mut done = Vec::with_capacity(ids.len());
        while !left.is_empty() {
            let early = |i: usize| links.iter().any(|l| l.1 == ids[i] && left.iter().any(|k| ids[*k] == l.0));
            // Without loops there is always one for which all sources are done.
            let k = left.iter().position(|i| !early(*i)).unwrap_or(0);
            done.push(left.remove(k));
        }
        done
    }

    /// Adds an empty bus and returns its position.
    pub fn add_bus(&mut self) -> usize {
        let id = self.new_id();
        let free = |n: &usize| self.buses.iter().all(|b| b.name != format!("Bus {n}"));
        let name = format!("Bus {}", (1..).find(free).unwrap_or(1));
        let color = (0..8).min_by_key(|c| self.buses.iter().filter(|b| b.color == *c).count()).unwrap_or(0);
        self.buses.push(Bus::new(id, &name, color));
        self.buses.len() - 1
    }

    /// Removes a bus. What was sent to it by an output now goes to the output of the bus.
    pub fn remove_bus(&mut self, i: usize) -> Bus {
        let b = self.buses.remove(i);
        for (_, r) in self.routes_mut().filter(|(_, r)| r.out == Some(b.id)) {
            r.out = b.route.out;
        }
        self.repair_links();
        b
    }

    /// Removes links to tracks and buses that do not exist, keys of effects that have none, and
    /// the links by which loops would be made.
    pub fn repair_links(&mut self) {
        let buses: HashSet<u32> = self.buses.iter().map(|b| b.id).collect();
        let all: HashSet<u32> = self.sources().into_iter().collect();
        // All links are taken out and put back one at a time.
        let routes: Vec<(u32, Route)> = self.routes_mut().map(|(id, r)| (id, std::mem::take(r))).collect();
        let keys: Vec<Vec<u32>> = self.slots_mut().map(|s| std::mem::take(&mut s.keys)).collect();
        for (i, (id, route)) in routes.into_iter().enumerate() {
            let out = route.out.filter(|o| buses.contains(o) && self.can_link(id, Some(*o)));
            self.routes_mut().nth(i).into_iter().for_each(|(_, r)| r.out = out);
            for s in route.sends {
                if buses.contains(&s.to) && s.level.is_finite() && out != Some(s.to) && self.can_link(id, Some(s.to)) {
                    self.routes_mut().nth(i).into_iter().for_each(|(_, r)| r.set_level(s.to, s.level.clamp(0.0, 1.0)));
                }
            }
        }
        let owners: Vec<Option<u32>> = {
            let tracks = self.tracks.iter().flat_map(|t| t.fx.iter().map(|_| Some(t.id)));
            let buses = self.buses.iter().flat_map(|b| b.fx.iter().map(|_| Some(b.id)));
            // In the order of `slots_mut`.
            tracks.chain(buses).chain(self.fx.iter().map(|_| None)).collect()
        };
        for (i, (keys, owner)) in keys.into_iter().zip(owners).enumerate() {
            for key in keys {
                let ok = all.contains(&key) && self.can_link(key, owner);
                if let Some(s) = self.slots_mut().nth(i).filter(|s| ok && s.kind.info().keyed && !s.keys.contains(&key)) {
                    s.keys.push(key);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::Kind;

    fn song() -> Song {
        let mut s = Song::empty();
        s.buses.clear();
        for _ in 0..3 {
            s.add_track(Kind::ALL[0], 0);
            s.add_bus();
        }
        s
    }

    #[test]
    fn loops_are_refused() {
        let mut s = song();
        let (t, b) = (s.tracks[0].id, s.buses.iter().map(|b| b.id).collect::<Vec<_>>());
        s.tracks[0].route.out = Some(b[2]);
        s.buses[2].route.out = Some(b[0]);
        s.buses[0].route.set_level(b[1], 0.5);
        assert!(!s.can_link(b[1], Some(b[2])) && !s.can_link(b[0], Some(b[0])) && !s.can_link(b[1], Some(t)));
        assert!(s.can_link(b[1], None) && s.can_link(t, Some(b[1])));
        // A key has to be available before the effect, like any other signal.
        s.tracks[1].fx.push(Slot { keys: vec![b[1]], ..Slot::new(9, FxKind::Compressor, 0) });
        let other = s.tracks[1].id;
        assert!(!s.can_link(other, Some(b[0])) && s.can_link(other, None));
        let ids = s.sources();
        let order: Vec<u32> = s.order().into_iter().map(|i| ids[i]).collect();
        let at = |id: u32| order.iter().position(|o| *o == id).unwrap();
        assert!(at(t) < at(b[2]) && at(b[2]) < at(b[0]) && at(b[0]) < at(b[1]) && at(b[1]) < at(other));
        // In a file, only the link that makes the loop is removed.
        s.buses[1].route.out = Some(b[2]);
        s.tracks[2].route.out = Some(12345);
        s.repair_links();
        assert_eq!(s.links().len(), 4);
        assert_eq!((s.buses[1].route.out, s.tracks[2].route.out, s.buses[2].route.out), (Some(b[2]), None, None));
    }

    #[test]
    fn removed_buses_are_bypassed() {
        let mut s = song();
        let (a, b) = (s.buses[0].id, s.buses[1].id);
        s.tracks[0].route.out = Some(a);
        s.tracks[1].route.set_level(a, 0.5);
        s.buses[0].route.out = Some(b);
        s.fx = vec![Slot { keys: vec![a, a], ..Slot::new(9, FxKind::Compressor, 0) }];
        s.remove_bus(0);
        assert_eq!(s.tracks[0].route.out, Some(b));
        assert!(s.tracks[1].route.sends.is_empty() && s.fx[0].keys.is_empty());
    }
}
