//! Parameter descriptions shared by synths, channel strips and the master section.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq)]
pub enum Curve {
    Lin,
    Exp,
    /// Cubic taper, for times and depths that include zero.
    Cube,
    Int,
    Choice(&'static [&'static str]),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Unit {
    None,
    /// Degrees.
    Deg,
    Pct,
    Hz,
    Sec,
    /// Metres.
    Meter,
    Db,
    Semi,
    Cent,
    Pan,
    /// A MIDI pitch, shown as the name of the note.
    Pitch,
    /// A part of a drawn curve or of a connection. These have no slider, and are only stored in songs
    /// when they differ from the default.
    Data,
}

#[derive(Clone, Copy)]
pub struct ParamDef {
    pub group: &'static str,
    pub name: &'static str,
    pub min: f32,
    pub max: f32,
    pub def: f32,
    pub curve: Curve,
    pub unit: Unit,
}

pub const fn p(
    group: &'static str,
    name: &'static str,
    min: f32,
    max: f32,
    def: f32,
    curve: Curve,
    unit: Unit,
) -> ParamDef {
    ParamDef { group, name, min, max, def, curve, unit }
}

pub const fn pct(group: &'static str, name: &'static str, def: f32) -> ParamDef {
    p(group, name, 0.0, 1.0, def, Curve::Lin, Unit::Pct)
}

pub const fn choice(
    group: &'static str,
    name: &'static str,
    items: &'static [&'static str],
    def: usize,
) -> ParamDef {
    p(group, name, 0.0, (items.len() - 1) as f32, def as f32, Curve::Choice(items), Unit::None)
}

pub const fn secs(group: &'static str, name: &'static str, min: f32, max: f32, def: f32) -> ParamDef {
    p(group, name, min, max, def, Curve::Exp, Unit::Sec)
}

impl ParamDef {
    pub fn id(&self) -> String {
        format!("{}.{}", self.group, self.name).to_lowercase().replace(' ', "_")
    }

    /// Whether this is the id of the parameter, without making a string.
    pub fn is(&self, id: &str) -> bool {
        let name = self.group.bytes().chain([b'.']).chain(self.name.bytes());
        name.map(|c| if c == b' ' { b'_' } else { c.to_ascii_lowercase() }).eq(id.bytes())
    }

    pub fn stepped(&self) -> bool {
        matches!(self.curve, Curve::Int | Curve::Choice(_))
    }

    pub fn clamp(&self, v: f32) -> f32 {
        if !v.is_finite() {
            return self.def;
        }
        let v = v.clamp(self.min, self.max);
        if self.stepped() { v.round() } else { v }
    }

    pub fn norm(&self, v: f32) -> f32 {
        let lin = (v - self.min) / (self.max - self.min);
        match self.curve {
            Curve::Exp => (v / self.min).ln() / (self.max / self.min).ln(),
            Curve::Cube => lin.max(0.0).cbrt(),
            _ => lin,
        }
        .clamp(0.0, 1.0)
    }

    pub fn denorm(&self, n: f32) -> f32 {
        let n = n.clamp(0.0, 1.0);
        self.clamp(match self.curve {
            Curve::Exp => self.min * (self.max / self.min).powf(n),
            Curve::Cube => self.min + n * n * n * (self.max - self.min),
            _ => self.min + n * (self.max - self.min),
        })
    }

    /// The value after `steps` nudges; one nudge is one detent or 1/`res` of the range.
    pub fn nudge(&self, v: f32, steps: f32, res: f32) -> f32 {
        if self.stepped() {
            // Large steps are an octave where the range allows it, and one entry otherwise.
            let big = steps.abs() >= 10.0 && self.max - self.min >= 24.0;
            self.clamp(v + steps.signum() * if big { 12.0 } else { 1.0 })
        } else {
            self.denorm(self.norm(v) + steps / res)
        }
    }

    /// Whether the range is centred on zero, so that a bar is drawn from the middle.
    pub fn bipolar(&self) -> bool {
        self.min < 0.0 && self.max == -self.min && self.curve != Curve::Exp
    }

    pub fn show(&self, v: f32) -> String {
        if let Curve::Choice(items) = self.curve {
            return items[(v as usize).min(items.len() - 1)].to_string();
        }
        match self.unit {
            Unit::Pitch => crate::music::pitch_name(v as u8),
            Unit::None if self.curve == Curve::Int => format!("{v:.0}"),
            Unit::None | Unit::Data => format!("{v:.2}"),
            Unit::Deg => format!("{v:.0}°"),
            Unit::Pct => format!("{:.0}%", v * 100.0),
            Unit::Hz if v >= 10_000.0 => format!("{:.1}k", v / 1000.0),
            Unit::Hz if v >= 1000.0 => format!("{:.2}k", v / 1000.0),
            Unit::Hz if v < 20.0 => format!("{v:.2}Hz"),
            Unit::Hz => format!("{v:.0}Hz"),
            Unit::Sec if v < 0.01 => format!("{:.1}ms", v * 1000.0),
            Unit::Sec if v < 1.0 => format!("{:.0}ms", v * 1000.0),
            Unit::Sec => format!("{v:.2}s"),
            Unit::Meter => format!("{v:.1}m"),
            Unit::Db if self.min == -60.0 && v <= self.min => "-inf".into(),
            Unit::Db => format!("{v:+.1}"),
            Unit::Semi => format!("{v:+.0}st"),
            Unit::Cent => format!("{v:+.0}ct"),
            Unit::Pan if v.abs() < 0.005 => "C".into(),
            Unit::Pan if v < 0.0 => format!("L{:.0}", -v * 100.0),
            Unit::Pan => format!("R{:.0}", v * 100.0),
        }
    }

    /// Typed text to a value. Percentages and `k`/`ms` suffixes are accepted.
    pub fn parse(&self, text: &str) -> Option<f32> {
        let t = text.trim().to_lowercase();
        if let Curve::Choice(items) = self.curve
            && let Some(i) = items.iter().position(|c| c.to_lowercase().starts_with(&t))
        {
            return Some(i as f32);
        }
        let digits: String =
            t.chars().take_while(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+')).collect();
        let v: f32 = digits.parse().ok()?;
        let suffix = t[digits.len()..].trim();
        let v = match (self.unit, suffix) {
            (Unit::Pct | Unit::Pan, _) => v / 100.0,
            (Unit::Sec, "ms") => v / 1000.0,
            (Unit::Hz, "k" | "khz") => v * 1000.0,
            _ => v,
        };
        Some(self.clamp(v))
    }
}

pub type Defs = &'static [ParamDef];

pub fn defaults(defs: Defs) -> Vec<f32> {
    defs.iter().map(|d| d.def).collect()
}

type Presets = &'static [(&'static str, &'static [(&'static str, f32)])];

/// The complete values of all presets of a device. They are kept, since they are needed for
/// every drawn frame.
pub fn expanded(defs: Defs, presets: Presets) -> Rc<Vec<Vec<f32>>> {
    thread_local! {
        static KEPT: RefCell<HashMap<usize, Rc<Vec<Vec<f32>>>>> = RefCell::default();
    }
    let make = || Rc::new(presets.iter().map(|p| with_changes(defs, p.1)).collect());
    KEPT.with_borrow_mut(|k| k.entry(presets.as_ptr() as usize).or_insert_with(make).clone())
}

/// The defaults with a preset's changes applied.
pub fn with_changes(defs: Defs, changes: &[(&str, f32)]) -> Vec<f32> {
    let mut v = defaults(defs);
    for (id, x) in changes {
        if let Some(i) = defs.iter().position(|d| d.is(id)) {
            v[i] = defs[i].clamp(*x);
        }
    }
    v
}

pub fn to_map(defs: Defs, v: &[f32]) -> BTreeMap<String, f32> {
    let stored = defs.iter().zip(v).filter(|(d, v)| d.unit != Unit::Data || **v != d.def);
    stored.map(|(d, v)| (d.id(), *v)).collect()
}

/// Missing entries take the default, so files from other versions can be loaded.
pub fn from_map(defs: Defs, map: &BTreeMap<String, f32>) -> Vec<f32> {
    for id in map.keys().filter(|k| crate::log::on() && !defs.iter().any(|d| d.id() == **k)) {
        log!(Song, "read", name = id, error = "unknown parameter");
    }
    defs.iter().map(|d| d.clamp(map.get(&d.id()).copied().unwrap_or(d.def))).collect()
}

/// Parameter values with smoothing at control rate, for use on the audio thread.
pub struct Smooth {
    defs: Defs,
    target: Vec<f32>,
    pub now: Vec<f32>,
}

impl Smooth {
    pub fn new(defs: Defs) -> Self {
        Self { defs, target: defaults(defs), now: defaults(defs) }
    }

    pub fn set(&mut self, v: &[f32], jump: bool) {
        for (t, v) in self.target.iter_mut().zip(v) {
            *t = *v;
        }
        if jump {
            self.now.copy_from_slice(&self.target);
        }
    }

    pub fn step(&mut self) {
        for ((n, t), d) in self.now.iter_mut().zip(&self.target).zip(self.defs) {
            if d.stepped() || (*n - *t).abs() < 1e-5 * (d.max - d.min) {
                *n = *t;
            } else {
                *n += (*t - *n) * 0.12;
            }
        }
    }
}

/// Test support: panics if a parameter table or one of its presets is not valid.
#[cfg(test)]
pub fn check_table(name: &str, defs: Defs, presets: &[(&str, &[(&str, f32)])]) {
    let ids: std::collections::HashSet<_> = defs.iter().map(ParamDef::id).collect();
    assert_eq!(ids.len(), defs.len(), "{name}: duplicate parameter id");
    for d in defs {
        assert!(d.min < d.max && d.def >= d.min && d.def <= d.max, "{name}: {}", d.id());
        assert!(d.curve != Curve::Exp || d.min > 0.0, "{name}: {}", d.id());
    }
    assert!(!presets.is_empty(), "{name}: no presets");
    for (preset, changes) in presets {
        for (id, v) in *changes {
            let d = defs.iter().find(|d| d.is(id));
            let d = d.unwrap_or_else(|| panic!("{name}/{preset}: no parameter {id}"));
            assert_eq!(d.clamp(*v), *v, "{name}/{preset}: {id} is out of range");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn norm_and_denorm_are_inverse() {
        for d in [
            p("a", "b", 20.0, 18000.0, 400.0, Curve::Exp, Unit::Hz),
            p("a", "b", 0.0, 2.0, 0.5, Curve::Cube, Unit::Sec),
            p("a", "b", -1.0, 1.0, 0.0, Curve::Lin, Unit::Pan),
        ] {
            for n in [0.0, 0.1, 0.5, 0.93, 1.0] {
                assert!((d.norm(d.denorm(n)) - n).abs() < 1e-3);
            }
        }
    }

    #[test]
    fn typed_values() {
        let hz = p("a", "b", 20.0, 18000.0, 400.0, Curve::Exp, Unit::Hz);
        assert_eq!(hz.parse("1.5k"), Some(1500.0));
        assert_eq!(secs("a", "b", 0.001, 5.0, 0.1).parse("20ms"), Some(0.02));
        assert_eq!(choice("a", "b", &["Saw", "Square"], 0).parse("sq"), Some(1.0));
        assert_eq!(hz.parse("abc"), None);
    }
}
