//! Commands for the connections and the drawn curves of an instrument, see [`crate::modulation`].

use super::*;
use crate::modulation::{AMOUNT, BOTH_WAYS, CURVE, Link, Mods, OFF, POINTS, Point, Points, SCALE, SHAPE, SHAPES, SLOT, SOURCE, Shape, TARGET};

/// A row in the sound pane: a parameter, or the amount of a connection.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Row {
    pub param: usize,
    /// The heading under which it is shown.
    pub group: &'static str,
    /// The connection, and whether the target is shown rather than the source.
    pub link: Option<(Link, bool)>,
}

/// The place of the unmodulated value in the range of a connection.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Zero {
    Bottom,
    Middle,
    Top,
}

impl Zero {
    pub const ALL: [(Zero, &'static str); 3] = [(Zero::Bottom, "├"), (Zero::Middle, "┼"), (Zero::Top, "┤")];
}

/// The numbers of columns by which the grid of a drawn curve can be set.
const GRIDS: [f32; 11] = [2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 12.0, 16.0, 24.0, 32.0];

impl App {
    /// The selected instrument, if it has connections.
    pub fn mods(&self) -> Option<(usize, &'static Mods)> {
        let Some(Device::Synth(t)) = self.current() else { return None };
        self.song.tracks[t].patch.kind.info().mods.map(|m| (t, m))
    }

    pub fn links(&self) -> Vec<Link> {
        let Some((t, m)) = self.mods() else { return vec![] };
        let patch = &self.song.tracks[t].patch;
        m.links(patch.kind.info().params, &patch.values)
    }

    /// The connection whose amount is selected.
    pub fn link_here(&self) -> Option<Link> {
        let (_, m) = self.mods()?;
        let (slot, what) = m.slot_of(self.param)?;
        self.links().into_iter().find(|l| l.slot == slot && what == AMOUNT)
    }

    /// Adds the connections to the rows of a tab: those to a parameter below it, and those from the
    /// sources of the tab at the end. The tab without groups has all of them.
    pub(super) fn with_links(&self, rows: Vec<usize>, tab: usize) -> Vec<Row> {
        let (Some((t, m)), Some((tabs, _))) = (self.mods(), self.tabs()) else { return vec![] };
        let defs = self.song.tracks[t].patch.kind.info().params;
        let links = self.links();
        let mut out: Vec<Row> = vec![];
        for param in rows {
            let group = defs[param].group;
            out.push(Row { param, group, link: None });
            let to = links.iter().filter(|l| l.param == param);
            out.extend(to.map(|l| Row { param: m.at(l.slot, AMOUNT), group, link: Some((*l, false)) }));
        }
        let all = tabs[tab].0 == "Connections";
        for (i, s) in m.sources.iter().enumerate().skip(1).filter(|(_, s)| all || s.tab == tabs[tab].0) {
            for l in links.iter().filter(|l| l.source == i) {
                let param = m.at(l.slot, AMOUNT);
                if !out.iter().any(|r| r.param == param) {
                    out.push(Row { param, group: s.name, link: Some((*l, true)) });
                }
            }
        }
        out
    }

    /// The source that is meant by a command: that of the selected connection or parameter, or that of the tab.
    fn source_here(&self) -> Option<usize> {
        let (t, m) = self.mods()?;
        if let Some(l) = self.link_here() {
            return Some(l.source);
        }
        let name = self.song.tracks[t].patch.kind.info().params.get(self.param).map_or("", |d| d.name);
        if let Some(i) = m.sources.iter().position(|s| s.name == name) {
            return Some(i);
        }
        let (tabs, now) = self.tabs()?;
        let mut own = m.sources.iter().enumerate().filter(|(_, s)| s.tab == tabs[now].0);
        let first = own.next().map(|s| s.0);
        first.filter(|_| own.next().is_none())
    }

    /// Whether the selected row belongs to a source.
    pub fn source_selected(&self, i: usize) -> bool {
        self.source_here() == Some(i)
    }

    /// Opens the settings of a source.
    pub fn open_source(&mut self, i: usize) {
        let (Some((t, m)), Some((tabs, _))) = (self.mods(), self.tabs()) else { return };
        let (Some(s), info) = (m.sources.get(i), self.song.tracks[t].patch.kind.info()) else { return };
        let Some(tab) = tabs.iter().position(|t| t.0 == s.tab) else { return };
        self.open_tab(tab);
        let word = s.name.split(' ').next().unwrap_or(s.name);
        let own = |same: &dyn Fn(&str) -> bool| {
            info.params.iter().position(|d| info.tab_of(d.group) == Some(tab) && same(d.name))
        };
        if let Some(p) = own(&|n| n == s.name).or_else(|| own(&|n| n.starts_with(&word[..3]))).or_else(|| own(&|_| true)) {
            self.param = p;
        }
    }

    /// Connects a source with a parameter, or selects the connection if it exists.
    pub fn connect(&mut self, source: usize, param: usize) {
        let (Some((t, m)), Some((_, tab))) = (self.mods(), self.tabs()) else { return };
        let patch = &self.song.tracks[t].patch;
        let Some(target) = patch.kind.info().params.get(param).and_then(|d| m.target_of(d)) else {
            log!(Song, "connect", error = "no target");
            return self.say("This parameter cannot be modulated");
        };
        self.tab = tab;
        if let Some(l) = self.links().iter().find(|l| l.source == source && l.param == param) {
            self.param = m.at(l.slot, AMOUNT);
            return;
        }
        let Some(slot) = m.free(&patch.values) else {
            log!(Song, "connect", error = "too many connections");
            return self.warn(format!("{} connections at most", m.slots));
        };
        log!(Song, "connect", from = m.sources[source].name, to = param);
        self.mark("");
        let v = &mut self.song.tracks[t].patch.values;
        v[m.at(slot, 0)..m.at(slot, SLOT)].fill(0.0);
        for (what, x) in [
            (SOURCE, source as f32), (TARGET, target as f32), (AMOUNT, 0.25),
            (BOTH_WAYS, m.sources[source].both_ways as u8 as f32),
        ] {
            v[m.at(slot, what)] = x;
        }
        self.param = m.at(slot, AMOUNT);
    }

    /// The present place of the unmodulated value for a connection.
    pub fn zero(&self, l: &Link) -> Zero {
        let Some((t, m)) = self.mods() else { return Zero::Bottom };
        match self.song.tracks[t].patch.values[m.at(l.slot, AMOUNT)] {
            _ if l.both_ways => Zero::Middle,
            a if a < 0.0 => Zero::Top,
            _ => Zero::Bottom,
        }
    }

    /// Moves one end of the range of the selected connection to the unmodulated value, or both ends to the same
    /// distance from it.
    pub fn set_zero(&mut self, z: Zero) {
        let (Some(l), Some((t, m))) = (self.link_here(), self.mods()) else { return };
        if self.zero(&l) == z {
            return;
        }
        log!(Song, "zero", slot = l.slot, place = format!("{z:?}"));
        self.mark("");
        let v = &mut self.song.tracks[t].patch.values;
        let amount = &mut v[m.at(l.slot, AMOUNT)];
        // Without an amount, there is no range to be moved.
        let size = if *amount == 0.0 { 0.25 } else { amount.abs() };
        match z {
            Zero::Bottom => *amount = size,
            Zero::Top => *amount = -size,
            Zero::Middle => {}
        }
        v[m.at(l.slot, BOTH_WAYS)] = (z == Zero::Middle) as u8 as f32;
    }

    /// The next place for the selected connection, or for the only one of the selected parameter.
    pub(super) fn next_zero(&mut self) {
        let here = self.param;
        if self.link_here().is_none() {
            let links: Vec<Link> = self.links().into_iter().filter(|l| l.param == here).collect();
            let (Some((_, m)), [l]) = (self.mods(), &links[..]) else { return self.say("Select a connection first") };
            self.param = m.at(l.slot, AMOUNT);
        }
        if let Some(l) = self.link_here() {
            self.set_zero(match self.zero(&l) {
                Zero::Bottom => Zero::Middle,
                Zero::Middle => Zero::Top,
                Zero::Top => Zero::Bottom,
            });
        }
        self.param = here;
    }

    /// Removes the selected connection. The row above it is selected.
    pub fn disconnect(&mut self) {
        let (Some(l), Some((t, m))) = (self.link_here(), self.mods()) else { return };
        let shown = self.shown_params();
        let at = shown.iter().position(|p| *p == self.param).unwrap_or(0);
        log!(Song, "disconnect", index = l.slot);
        self.mark("");
        self.song.tracks[t].patch.values[m.at(l.slot, 0)..m.at(l.slot, SLOT)].fill(0.0);
        self.param = match at {
            0 => self.shown_params().first().copied().unwrap_or(m.at(0, SOURCE)),
            _ => shown[at - 1],
        };
    }

    /// The list of sources for the selected parameter, or the settings of the selected connection.
    pub(super) fn modulate(&mut self) {
        if self.link_here().is_some() {
            return self.link_menu();
        }
        let Some((t, m)) = self.mods() else { return self.say("This device has no connections") };
        let def = &self.song.tracks[t].patch.kind.info().params[self.param];
        if m.target_of(def).is_none() {
            return self.say("This parameter cannot be modulated");
        }
        let title = format!("{} {}", def.group, def.name);
        let param = self.param;
        let items = self.source_items(|i| Pick::Connect(i, param));
        self.list(&title, items, 0);
    }

    /// The sources with their number of connections.
    fn source_items(&self, pick: impl Fn(usize) -> Pick) -> Vec<Item> {
        let Some((_, m)) = self.mods() else { return vec![] };
        let links = self.links();
        let items = m.sources.iter().enumerate().skip(1).map(|(i, s)| {
            let n = links.iter().filter(|l| l.source == i).count();
            Item { label: s.name.into(), group: "", detail: if n > 0 { n.to_string() } else { String::new() }, pick: pick(i) }
        });
        items.collect()
    }

    /// The list of parameters for the source of this tab.
    pub(super) fn send_to(&mut self) {
        let Some((t, m)) = self.mods() else { return self.say("This device has no connections") };
        let Some(source) = self.source_here() else { return self.say("Select a source first") };
        let defs = self.song.tracks[t].patch.kind.info().params;
        let items = defs.iter().enumerate().filter(|(_, d)| m.target_of(d).is_some());
        let items = items.map(|(i, d)| Item {
            label: format!("{} {}", d.group, d.name),
            group: d.group,
            detail: String::new(),
            pick: Pick::Connect(source, i),
        });
        self.list(m.sources[source].name, items.collect(), 0);
    }

    /// All parameters of the device, for a search.
    pub(super) fn find_param(&mut self) {
        let Some(d) = self.current() else { return };
        let (defs, _, name, values) = self.device_info(d);
        let items = defs.iter().zip(values).enumerate().filter(|(_, (d, _))| d.unit != Unit::Data && self.mods().is_none_or(|(_, m)| m.target_of(d).is_some() || !d.group.starts_with("Mod ")));
        let items = items.map(|(i, (d, v))| Item {
            label: format!("{} {}", d.group, d.name),
            group: d.group,
            detail: d.show(*v),
            pick: Pick::Param(i),
        });
        self.list(name, items.collect(), 0);
    }

    pub fn link_menu(&mut self) {
        let (Some(l), Some((t, m))) = (self.link_here(), self.mods()) else { return };
        let patch = &self.song.tracks[t].patch;
        let def = &patch.kind.info().params[l.param];
        let set = |what, v: f32| Pick::Set(Ref::Patch(t, m.at(l.slot, what)), v);
        let item = |label: String, detail: String, pick| Item { label, group: "", detail, pick };
        let name = m.sources[l.source].name;
        let target = format!("{} {}", def.group, def.name);
        let now = self.zero(&l);
        let zero = |z: Zero, name: &str| {
            let sign = Zero::ALL.iter().find(|a| a.0 == z).map_or("", |a| a.1);
            item(format!("{sign} {name}"), if now == z { "●".into() } else { String::new() }, Pick::Zero(z))
        };
        let on = |b: bool| if b { "on" } else { "off" }.to_string();
        let items = vec![
            zero(Zero::Bottom, "From the value upwards"),
            zero(Zero::Middle, "Both ways from the value"),
            zero(Zero::Top, "From the value downwards"),
            item("Scale by".into(), if l.scale > 0 { m.sources[l.scale].name.into() } else { String::new() }, Pick::ScaleBy),
            item("Curve".into(), format!("{:.0}%", patch.values[m.at(l.slot, CURVE)] * 100.0), Pick::LinkCurve),
            item("Active".into(), on(!l.off), set(OFF, !l.off as u8 as f32)),
            item("Change source".into(), name.into(), Pick::ChangeSource),
            item(format!("Go to {name}"), String::new(), Pick::Source(l.source)),
            item(format!("Go to {target}"), String::new(), Pick::Param(l.param)),
            item("Remove".into(), String::new(), Pick::Disconnect),
        ];
        self.list(&format!("{name} → {target}"), items, 0);
    }

    /// The picks of the menus above.
    pub(super) fn pick_link(&mut self, p: Pick) {
        let slot = self.link_here().map(|l| l.slot);
        let place = |what| self.mods().zip(slot).map(|((t, m), s)| Ref::Patch(t, m.at(s, what)));
        match p {
            Pick::Connect(source, param) => self.connect(source, param),
            Pick::Set(r, v) => self.set(r, v),
            Pick::Param(i) => self.param = i,
            Pick::Source(i) => self.open_source(i),
            Pick::Disconnect => self.disconnect(),
            Pick::Zero(z) => self.set_zero(z),
            Pick::ChangeSource => {
                if let Some(r) = place(SOURCE) {
                    let items = self.source_items(|i| Pick::Set(r, i as f32));
                    self.list("Change source", items, self.get(r) as usize - 1);
                }
            }
            Pick::ScaleBy => {
                if let Some(r) = place(SCALE) {
                    let mut items = self.source_items(|i| Pick::Set(r, i as f32));
                    items.insert(0, Item { label: "Nothing".into(), group: "", detail: String::new(), pick: Pick::Set(r, 0.0) });
                    self.list("Scale by", items, self.get(r) as usize);
                }
            }
            Pick::LinkCurve => {
                if let Some(r) = place(CURVE) {
                    self.ask("Curve %", format!("{:.0}", self.get(r) * 100.0), Ask::Bend(r));
                }
            }
            Pick::Shape(i) => self.set_points(Points::of(SHAPES[i].1), ""),
            _ => {}
        }
    }

    /// A list of the choices of a parameter with many of them.
    pub fn choices(&mut self, r: Ref) -> bool {
        let d = self.def(r);
        let crate::params::Curve::Choice(names) = d.curve else { return false };
        if names.len() <= 6 {
            return false;
        }
        let items = names.iter().enumerate();
        let items = items.map(|(i, n)| Item { label: n.to_string(), group: "", detail: String::new(), pick: Pick::Set(r, i as f32) });
        self.list(d.name, items.collect(), self.get(r) as usize);
        true
    }

    // ---- Drawn curves ----

    /// The curve on the selected tab.
    pub fn shape(&self) -> Option<(usize, &'static Shape)> {
        let Some(Device::Synth(t)) = self.current() else { return None };
        let (tabs, now) = self.tabs()?;
        let s = self.song.tracks[t].patch.kind.info().shapes.iter().find(|s| s.tab == tabs[now].0)?;
        Some((t, s))
    }
    pub fn points(&self) -> Option<Points> {
        self.shape().map(|(t, s)| Points::read(&self.song.tracks[t].patch.values[s.first..]))
    }
    pub fn shape_grid(&self) -> f32 {
        self.shape().map_or(8.0, |(t, s)| self.song.tracks[t].patch.values[s.first + 1])
    }

    /// Replaces the curve. With the tag "drag", there is one undo step for the whole drag.
    pub fn set_points(&mut self, p: Points, tag: &str) {
        let Some((t, s)) = self.shape() else { return };
        if self.points() == Some(p) {
            return;
        }
        if tag == "drag" { self.mark_drag() } else { self.mark(tag) }
        let patch = &mut self.song.tracks[t].patch;
        let defs = patch.kind.info().params;
        // Points that are not in use have their defaults, so that they are not stored in songs.
        for i in s.first + 2..s.first + SHAPE {
            patch.values[i] = defs[i].def;
        }
        patch.values[s.first] = p.n as f32;
        for (i, x) in p.list().iter().flatten().enumerate() {
            patch.values[s.first + 2 + i] = *x;
        }
    }

    pub fn shapes_menu(&mut self) {
        if self.shape().is_none() {
            return;
        }
        let items = SHAPES.iter().enumerate();
        let items = items.map(|(i, s)| Item { label: s.0.into(), group: "", detail: String::new(), pick: Pick::Shape(i) });
        self.list("Shape", items.collect(), 0);
    }

    /// Starts to edit the curve with keys.
    pub(super) fn edit_shape(&mut self) {
        if self.shape().is_some() {
            self.point = Some(0);
        } else {
            self.say("There is no curve on this page");
        }
    }

    /// A key while a curve is edited. The result is false for keys that have no meaning here.
    pub fn shape_key(&mut self, name: &str) -> bool {
        let (Some(i), Some(mut p)) = (self.point, self.points()) else {
            self.point = None;
            return false;
        };
        let i = i.min(p.n - 1);
        let grid = self.shape_grid();
        let mut to = i;
        match name {
            "esc" => {
                self.point = None;
                return true;
            }
            "left" => to = i.saturating_sub(1),
            "right" => to = (i + 1).min(p.n - 1),
            "home" => to = 0,
            "end" => to = p.n - 1,
            "up" | "down" | "shift+up" | "shift+down" | "ctrl+up" | "ctrl+down" => {
                let step = if name.starts_with("shift") { 0.1 } else if name.starts_with("ctrl") { 0.005 } else { 0.02 };
                let y = p.p[i][1] + if name.ends_with("up") { step } else { -step };
                p.p[i][1] = (y * 1000.0).round().clamp(0.0, 1000.0) / 1000.0;
            }
            "shift+left" | "shift+right" => {
                // To the next line of the grid.
                let at = p.p[i][0] * grid;
                let next = if name.ends_with("right") { (at + 1e-3).floor() + 1.0 } else { (at - 1e-3).ceil() - 1.0 };
                p.shift(i, next / grid);
            }
            "ctrl+left" | "ctrl+right" => {
                let d = if name.ends_with("right") { 0.005 } else { -0.005 };
                p.shift(i, p.p[i][0] + d);
            }
            "," | "." => {
                let c = p.p[i][2] + if name == "." { 0.05 } else { -0.05 };
                p.p[i][2] = (c * 100.0).round().clamp(-100.0, 100.0) / 100.0;
            }
            "enter" | "a" => {
                // In the middle of the part to the right, or to the left of the last point.
                let k = i.min(p.n - 2);
                match p.split((p.p[k][0] + p.p[k + 1][0]) * 0.5) {
                    Some(new) => to = new,
                    None => self.warn(format!("{POINTS} points at most")),
                }
            }
            "x" | "backspace" | "delete" => {
                p.remove(i);
                to = i.saturating_sub(1);
            }
            "[" | "]" => {
                let k = GRIDS.iter().position(|g| *g >= grid).unwrap_or(GRIDS.len() - 1);
                let k = if name == "]" { (k + 1).min(GRIDS.len() - 1) } else { k.saturating_sub(1) };
                if let Some((t, s)) = self.shape() {
                    self.set(Ref::Patch(t, s.first + 1), GRIDS[k]);
                }
            }
            "p" => self.shapes_menu(),
            _ => return false,
        }
        self.point = Some(to);
        self.set_points(p, "shape");
        true
    }
}

impl Points {
    /// Moves a point sideways, up to its neighbours. The first and the last one stay in place.
    pub fn shift(&mut self, i: usize, x: f32) {
        if i > 0 && i + 1 < self.n {
            self.p[i][0] = x.clamp(self.p[i - 1][0], self.p[i + 1][0]);
        }
    }

    /// Removes a point. The first and the last one are kept.
    pub fn remove(&mut self, i: usize) {
        if i > 0 && i + 1 < self.n {
            self.p.copy_within(i + 1..self.n, i);
            self.n -= 1;
        }
    }

    /// Adds a point on the curve without changing its course. The result is its position, or that of one
    /// that is there already, and `None` when there are too many.
    pub fn split(&mut self, x: f32) -> Option<usize> {
        if let Some(i) = self.list().iter().position(|p| (p[0] - x).abs() < 1e-4) {
            return Some(i);
        }
        if self.n == POINTS {
            return None;
        }
        let y = self.at(x);
        let i = self.list().iter().rposition(|p| p[0] <= x)?;
        let (a, b) = (self.p[i], self.p[i + 1]);
        let part = (x - a[0]) / (b[0] - a[0]);
        self.p.copy_within(i + 1..self.n, i + 2);
        self.n += 1;
        // A piece of an exponential course is one as well, with a bend in proportion to its length.
        self.p[i][2] = a[2] * part;
        self.p[i + 1] = [x, y, a[2] * (1.0 - part)];
        Some(i + 1)
    }

    /// Makes the curve level from `a` to `b`. The parts next to it are kept. The result is false when there
    /// would be too many points.
    pub fn level(&mut self, a: f32, b: f32, y: f32) -> bool {
        let mut new = *self;
        // In a full curve, points between the two can make room.
        if new.split(a).and_then(|_| new.split(b)).is_none() {
            return false;
        }
        let near = |x: f32| move |p: &Point| (p[0] - x).abs() < 1e-4;
        let list = new.list();
        let (Some(first), Some(last)) = (list.iter().position(near(a)), list.iter().rposition(near(b))) else { return false };
        let mut out = list[..first].to_vec();
        if a > 1e-4 && list[first][1] != y {
            out.push([a, list[first][1], 0.0]);
        }
        out.push([a, y, 0.0]);
        out.push([b, y, 0.0]);
        if b < 1.0 - 1e-4 {
            if list[last][1] == y { out.pop(); }
            out.push(list[last]);
        }
        out.extend_from_slice(&list[last + 1..]);
        // A point in the middle of a level part has no effect.
        let mut i = 1;
        while i + 1 < out.len() {
            if out[i - 1][1] == out[i][1] && out[i][1] == out[i + 1][1] { out.remove(i); } else { i += 1; }
        }
        if out.len() > POINTS {
            return false;
        }
        *self = Points::of(&out);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_parts_are_drawn_into_a_curve() {
        // Sixteen steps of different heights fit exactly.
        let mut p = Points::of(SHAPES[0].1);
        let y = |i: usize| (i * 7 % 16) as f32 / 15.0;
        for i in 0..16 {
            assert!(p.level(i as f32 / 16.0, (i + 1) as f32 / 16.0, y(i)), "{i}: {}", p.n);
        }
        assert_eq!(p.n, 32);
        assert!((0..16).all(|i| (p.at((i as f32 + 0.5) / 16.0) - y(i)).abs() < 1e-5));
        // A step can still be changed, and the parts next to it stay as they are.
        assert!(p.level(0.25, 0.3125, 0.05));
        assert!((p.at(0.28) - 0.05).abs() < 1e-5 && (p.at(0.22) - y(3)).abs() < 1e-5 && (p.at(0.34) - y(5)).abs() < 1e-5);
        // Outside of the part, a curve is not changed.
        let sine = Points::of(SHAPES[1].1);
        let mut p = sine;
        assert!(p.level(0.375, 0.5, 0.0));
        for i in 0..200 {
            let x = i as f32 / 200.0;
            let want = if (0.375..0.5).contains(&x) { 0.0 } else { sine.at(x) };
            assert!((p.at(x) - want).abs() < 1e-3, "{x}");
        }
        assert!(p.list().windows(2).all(|w| w[0][0] <= w[1][0]) && p.p[0][0] == 0.0 && p.p[p.n - 1][0] == 1.0);
    }
}
