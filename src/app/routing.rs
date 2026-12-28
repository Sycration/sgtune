//! Commands for buses and for the connections between tracks, buses and effects. The model is
//! described in [`crate::routing`].

use super::*;
use crate::routing::{MAX_BUSES, Route};

/// A column of the routing matrix.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Col {
    Bus(usize),
    /// The key input of an effect.
    Key(Chain, usize),
    Master,
}

/// The contents of a cell of the routing matrix.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Cell {
    Empty,
    Output,
    Send(f32),
    Key,
    /// A connection by which a loop would be made.
    Blocked,
}

const LOOP: &str = "That would be a feedback loop";

impl App {
    /// The selected strip.
    pub fn here(&self) -> Chain {
        match self.place {
            Place::Track => Chain::Track(self.track),
            Place::Bus(b) => Chain::Bus(b),
            Place::Master => Chain::Master,
        }
    }
    pub fn on_track(&self) -> bool {
        self.place == Place::Track
    }

    /// Selects a strip. The first device of a bus or of the master is selected with it.
    pub fn select(&mut self, c: Chain) {
        match c {
            Chain::Track(t) => return self.select_track(t as i32),
            Chain::Bus(b) => self.place = Place::Bus(b),
            Chain::Master => self.place = Place::Master,
        }
        self.device = 0;
        self.param = 0;
        self.clamp();
    }

    /// The strips from left to right in the mixer: tracks, buses, master.
    pub fn strips(&self) -> Vec<Chain> {
        let tracks = (0..self.song.tracks.len()).map(Chain::Track);
        tracks.chain((0..self.song.buses.len()).map(Chain::Bus)).chain([Chain::Master]).collect()
    }

    /// The id of a track or bus; `None` for the master.
    pub fn id_of(&self, c: Chain) -> Option<u32> {
        match c {
            Chain::Track(t) => self.song.tracks.get(t).map(|t| t.id),
            Chain::Bus(b) => self.song.buses.get(b).map(|b| b.id),
            Chain::Master => None,
        }
    }
    pub fn route(&self, c: Chain) -> Option<&Route> {
        match c {
            Chain::Track(t) => self.song.tracks.get(t).map(|t| &t.route),
            Chain::Bus(b) => self.song.buses.get(b).map(|b| &b.route),
            Chain::Master => None,
        }
    }
    pub(super) fn route_mut(&mut self, c: Chain) -> Option<&mut Route> {
        match c {
            Chain::Track(t) => self.song.tracks.get_mut(t).map(|t| &mut t.route),
            Chain::Bus(b) => self.song.buses.get_mut(b).map(|b| &mut b.route),
            Chain::Master => None,
        }
    }
    /// The name and colour of a track or bus.
    pub fn label(&self, c: Chain) -> (&str, Option<u8>) {
        match c {
            Chain::Track(t) => (&self.song.tracks[t].name, Some(self.song.tracks[t].color)),
            Chain::Bus(b) => (&self.song.buses[b].name, Some(self.song.buses[b].color)),
            Chain::Master => ("Master", None),
        }
    }
    /// The name of the output of a strip.
    pub fn output_name(&self, c: Chain) -> &str {
        self.route(c).and_then(|r| r.out).map_or("Master", |o| self.song.source_name(o))
    }

    /// Whether a bus only receives sends. The dry signal is then heard through the outputs, so
    /// effects on this bus should have none in their result.
    pub(super) fn only_sends(&self, c: Chain) -> bool {
        let (Chain::Bus(_), Some(id)) = (c, self.id_of(c)) else { return false };
        let routes = || self.strips().into_iter().filter_map(|c| self.route(c));
        routes().any(|r| r.level(id) > 0.0) && !routes().any(|r| r.out == Some(id))
    }
    /// Sets the balance of an effect on a bus that only receives sends to 100%.
    pub(super) fn remove_dry(&mut self, c: Chain, k: usize) {
        if self.only_sends(c) {
            let s = &mut self.chain_mut(c)[k];
            if let Some(i) = s.kind.info().params.iter().position(|d| d.name == "Mix") {
                s.values[i] = 1.0;
            }
        }
    }

    /// Whether a send can be raised. The reason is shown if it cannot.
    pub(super) fn can_send(&mut self, c: Chain, bus: usize) -> bool {
        let (Some(from), Some(to)) = (self.id_of(c), self.id_of(Chain::Bus(bus))) else { return false };
        let problem = if self.route(c).is_some_and(|r| r.out == Some(to)) {
            "The output already goes to this bus"
        } else if self.song.can_link(from, Some(to)) {
            return true;
        } else {
            LOOP
        };
        log!(Song, "set", name = "send", error = problem);
        self.say(problem);
        false
    }

    /// Sets the output of a track or bus to a bus, or to the master.
    pub fn set_output(&mut self, c: Chain, to: Option<u32>) {
        let Some(from) = self.id_of(c) else { return };
        if self.route(c).is_some_and(|r| r.out == to) {
            return;
        }
        if !self.song.can_link(from, to) {
            log!(Song, "set", name = "output", error = LOOP);
            return self.say(LOOP);
        }
        self.mark("");
        log!(Song, "set", name = "output", of = c, to = to);
        if let Some(r) = self.route_mut(c) {
            r.out = to;
            // The same signal is not sent twice.
            to.into_iter().for_each(|to| r.set_level(to, 0.0));
        }
    }

    /// Connects a source to the key input of an effect, or disconnects it if it is connected.
    /// With `None`, all are disconnected.
    pub fn set_key(&mut self, c: Chain, k: usize, from: Option<u32>) {
        let old = &self.chain(c)[k].keys;
        let keys: Vec<u32> = match from {
            None => vec![],
            Some(f) if old.contains(&f) => old.iter().copied().filter(|o| *o != f).collect(),
            Some(f) => old.iter().copied().chain([f]).collect(),
        };
        if keys == *old {
            return;
        }
        if from.is_some_and(|f| keys.contains(&f) && !self.song.can_link(f, self.id_of(c))) {
            log!(Song, "set", name = "key input", error = LOOP);
            return self.say(LOOP);
        }
        self.mark("");
        log!(Song, "set", name = "key input", chain = c, index = k, to = from);
        self.chain_mut(c)[k].keys = keys;
    }

    /// The first source of the key input of an effect and the number of others.
    pub fn key_name(&self, s: &Slot) -> String {
        let name = s.keys.first().map_or("", |k| self.song.source_name(*k)).chars().take(12).collect();
        if s.keys.len() > 1 { format!("{name} +{}", s.keys.len() - 1) } else { name }
    }

    pub(super) fn new_bus(&mut self) -> Option<usize> {
        if self.song.buses.len() >= MAX_BUSES {
            log!(Song, "add bus", error = "too many buses");
            self.warn(format!("{MAX_BUSES} buses at most"));
            return None;
        }
        self.mark("");
        log!(Song, "add bus", count = self.song.buses.len() + 1);
        Some(self.song.add_bus())
    }
    pub(super) fn add_bus(&mut self) {
        let Some(b) = self.new_bus() else { return };
        if matches!(self.focus, Pane::Song | Pane::Roll) {
            self.act(Act::Goto(Pane::Route));
        }
        self.select(Chain::Bus(b));
        self.cell = (self.song.tracks.len() + b, b + 1);
    }

    /// Opens the list of outputs for the selected strip.
    pub(super) fn pick_output(&mut self) {
        let c = self.here();
        let (Some(from), Some(route)) = (self.id_of(c), self.route(c)) else { return };
        let (now, item) = (route.out, |label: &str, pick| Item { label: label.into(), group: "", detail: String::new(), pick });
        let buses = self.song.buses.iter().filter(|b| self.song.can_link(from, Some(b.id)));
        let ids: Vec<Option<u32>> = [None].into_iter().chain(buses.map(|b| Some(b.id))).collect();
        let mut items: Vec<Item> =
            ids.iter().map(|o| item(o.map_or("Master", |o| self.song.source_name(o)), Pick::Output(*o))).collect();
        items.push(item("New bus", Pick::NewOutput));
        let sel = ids.iter().position(|o| *o == now).unwrap_or(0);
        self.list("Output", items, sel);
    }

    /// Opens the list of key sources for the selected effect.
    pub(super) fn pick_key(&mut self) {
        let Some(Device::Fx(c, k)) = self.current() else { return self.say("Select an effect with a key input") };
        let slot = &self.chain(c)[k];
        if !slot.kind.info().keyed {
            log!(Song, "set", name = "key input", error = "not available");
            return self.say("This effect has no key input");
        }
        let now = slot.keys.clone();
        let to = self.id_of(c);
        let sources = self.song.sources().into_iter().filter(|s| self.song.can_link(*s, to));
        let ids: Vec<Option<u32>> = [None].into_iter().chain(sources.map(Some)).collect();
        let items = ids.iter().map(|s| Item {
            label: s.map_or("Own signal", |s| self.song.source_name(s)).into(),
            group: "",
            detail: if s.map_or(now.is_empty(), |s| now.contains(&s)) { "◆".into() } else { String::new() },
            pick: Pick::Key(*s),
        });
        let sel = ids.iter().position(|s| s.is_some() && *s == now.first().copied()).unwrap_or(0);
        self.list("Key input", items.collect(), sel);
    }

    /// Commands for tracks, applied to the selected bus.
    pub(super) fn act_bus(&mut self, a: Act, b: usize) {
        match a {
            Act::Rename => return self.ask("Rename", self.song.buses[b].name.clone(), Ask::Rename),
            Act::DupTrack => {
                let copy = self.song.buses[b].clone();
                let Some(new) = self.new_bus() else { return };
                let id = self.song.buses[new].id;
                self.song.buses[new] = crate::routing::Bus { id, ..copy };
                self.song.buses[new].fx.iter_mut().for_each(|f| f.id = 0);
                self.song.assign_ids();
                return self.place = Place::Bus(new);
            }
            Act::DelTrack => {
                self.mark("");
                let bus = self.song.remove_bus(b);
                log!(Song, "delete bus", index = b, name = bus.name);
                self.say(format!("Deleted {}", bus.name));
                return self.clamp();
            }
            Act::TrackUp | Act::TrackDown => {
                let to = if a == Act::TrackUp { b.wrapping_sub(1) } else { b + 1 };
                if to < self.song.buses.len() {
                    self.mark("");
                    self.song.buses.swap(b, to);
                    self.place = Place::Bus(to);
                }
                return;
            }
            _ => {}
        }
        self.mark(if a == Act::Color { "color" } else { "" });
        let bus = &mut self.song.buses[b];
        match a {
            Act::Mute => bus.mute = !bus.mute,
            Act::Solo => bus.solo = !bus.solo,
            _ => bus.color = (bus.color + 1) % 8,
        }
        log!(Song, "set", name = a, bus = b, mute = bus.mute, solo = bus.solo);
    }

    // ---- The matrix ----

    /// The rows of the matrix: all tracks and buses.
    pub fn rows_of_matrix(&self) -> Vec<Chain> {
        let mut v = self.strips();
        v.pop();
        v
    }
    /// The places to which signals go, the master and the buses, followed by the key inputs.
    pub fn cols_of_matrix(&self) -> Vec<Col> {
        let keyed = |c: Chain| {
            let slots = self.chain(c).iter().enumerate();
            slots.filter(|(_, s)| s.kind.info().keyed).map(move |(k, _)| Col::Key(c, k))
        };
        let buses = (0..self.song.buses.len()).map(Col::Bus);
        [Col::Master].into_iter().chain(buses).chain(self.strips().into_iter().flat_map(keyed)).collect()
    }
    pub fn cell_at(&self, row: Chain, col: Col) -> Cell {
        let (Some(from), Some(route)) = (self.id_of(row), self.route(row)) else { return Cell::Blocked };
        let to = match col {
            Col::Master if route.out.is_none() => return Cell::Output,
            Col::Master => return Cell::Empty,
            Col::Key(c, k) if self.chain(c)[k].keys.contains(&from) => return Cell::Key,
            Col::Key(c, _) => self.id_of(c),
            Col::Bus(b) => {
                let to = self.song.buses[b].id;
                if route.out == Some(to) {
                    return Cell::Output;
                } else if route.level(to) > 0.0 {
                    return Cell::Send(route.level(to));
                }
                Some(to)
            }
        };
        if self.song.can_link(from, to) { Cell::Empty } else { Cell::Blocked }
    }
    /// The row and column of the cursor.
    pub fn cursor(&self) -> Option<(Chain, Col)> {
        Some((*self.rows_of_matrix().get(self.cell.0)?, *self.cols_of_matrix().get(self.cell.1)?))
    }
    /// The strip of the row is selected with the cell, so commands for tracks apply to it.
    pub fn point_at_cell(&mut self, row: usize, col: usize) {
        let Some(c) = self.rows_of_matrix().get(row).copied() else { return };
        self.cell = (row, col);
        if c != self.here() {
            self.select(c);
        }
    }
    /// The level under the cursor, for a column of a bus.
    pub fn cell_send(&self) -> Option<Ref> {
        match self.cursor()? {
            (row, Col::Bus(b)) => Some(Ref::Send(row, b)),
            _ => None,
        }
    }
    /// Makes the output or key connection under the cursor, or removes it.
    pub fn toggle_cell(&mut self) {
        let Some((row, col)) = self.cursor() else { return };
        let from = self.id_of(row);
        match (col, self.cell_at(row, col)) {
            (Col::Bus(_), Cell::Output) | (Col::Master, _) => self.set_output(row, None),
            (Col::Bus(b), _) => self.set_output(row, self.id_of(Chain::Bus(b))),
            (Col::Key(c, k), _) => self.set_key(c, k, from),
        }
    }
    /// Removes any connection under the cursor.
    pub fn clear_cell(&mut self) {
        let Some((row, col)) = self.cursor() else { return };
        match (self.cell_at(row, col), col) {
            (Cell::Output, Col::Bus(_)) | (Cell::Key, _) => self.toggle_cell(),
            (Cell::Send(_), Col::Bus(b)) => self.set(Ref::Send(row, b), 0.0),
            _ => {}
        }
    }

    /// Puts the cursor on the selected strip.
    pub(super) fn enter_matrix(&mut self) {
        let here = self.here();
        if let Some(i) = self.rows_of_matrix().iter().position(|c| *c == here) {
            self.cell.0 = i;
        }
        self.point_at_cell(self.cell.0, self.cell.1);
    }

    pub(super) fn act_route(&mut self, a: Act) {
        let (rows, cols) = (self.rows_of_matrix().len(), self.cols_of_matrix().len());
        if rows == 0 {
            return;
        }
        let (row, col) = (self.cell.0.min(rows - 1), self.cell.1.min(cols - 1));
        self.cell = (row, col);
        match a {
            Act::Up => self.point_at_cell(row.saturating_sub(1), col),
            Act::Down => self.point_at_cell((row + 1).min(rows - 1), col),
            Act::Left => self.cell.1 = col.saturating_sub(1),
            Act::Right => self.cell.1 = (col + 1).min(cols - 1),
            Act::Enter => self.toggle_cell(),
            Act::Reset => self.clear_cell(),
            Act::Less | Act::More | Act::MuchLess | Act::MuchMore => {
                let Some(r) = self.cell_send() else { return };
                let d = [(Act::Less, -1.0), (Act::More, 1.0), (Act::MuchLess, -10.0)].into_iter().find(|d| d.0 == a);
                self.set(r, self.def(r).nudge(self.get(r), d.map_or(10.0, |d| d.1), 100.0));
            }
            _ => {}
        }
    }
}
