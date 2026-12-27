//! The event log of the option `--log <file>`, for finding problems afterwards.
//!
//! Every line has the seconds since the start, an [`Area`], an event and its values:
//!
//! ```text
//!     3.204518 key    press name="space" kind=Press
//!     3.204530 act    run act=Play
//!     3.209112 engine play at=0.0
//! ```
//!
//! Lines are written with the macro [`log!`](crate::log!), so that all of them have this form:
//!
//! ```ignore
//! log!(File, "save", path = p, tracks = song.tracks.len());
//! ```
//!
//! ## Rules
//!
//! - An event is one or two lower-case words, the verb first and in its basic form: "save",
//!   "open", "add track". A failure is the same event with a value `error`.
//! - Values are named with one lower-case word. The same thing has the same name everywhere:
//!   `track` (index), `id` (of a track, which stays the same when tracks are moved), `clip`, `pitch`, `vel`, `at` (ticks), `len`, `path`, `name`,
//!   `kind`, `from`, `to`, `count`, `error`.
//! - Values are printed with `Debug`. They are only computed when the log is on, so they must not
//!   have side effects.
//! - What happens in every frame is not logged, only what changes. For drags that is their start
//!   and end.
//! - A line is written once, where the thing is done and not also where it is requested.
//! - **The macro must not be used on the audio thread**, since it allocates and writes. This
//!   includes all of `engine.rs` below `Engine`, `dsp.rs` and the devices. There, [`trace`] is used.

use std::fmt::Write as _;
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Instant;

/// The part of the program that a line is about.
#[derive(Clone, Copy, Debug)]
pub enum Area {
    /// Keys as they arrive from the terminal, and the terminal itself.
    Key,
    /// Mouse buttons and what is hit by them. Movements are not logged.
    Mouse,
    /// Commands from the table of key bindings.
    Act,
    /// State of the interface: panes, menus, modes, messages.
    App,
    /// Transport requests, and notes that are played or recorded by the user.
    Play,
    /// Changes of the song: tracks, clips, notes, devices, parameters, undo.
    Song,
    /// Songs, exports, settings and the file browser.
    File,
    /// Output devices and streams.
    Audio,
    /// Events on the audio thread.
    Engine,
}

static ON: AtomicBool = AtomicBool::new(false);
static OUT: Mutex<Option<(Instant, File)>> = Mutex::new(None);

/// Whether a log is written.
#[inline]
pub fn on() -> bool {
    ON.load(Relaxed)
}

pub fn start(path: &Path) -> std::io::Result<()> {
    let file = File::create(path)?;
    *OUT.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), file));
    ON.store(true, Relaxed);
    Ok(())
}

/// Writes a line. It is not buffered, so that nothing is missing after a crash.
pub fn write(when: Instant, area: Area, event: &str, values: &[(&str, &dyn std::fmt::Debug)]) {
    // A panic can occur while the lock is held; the log is still usable then.
    let mut out = OUT.lock().unwrap_or_else(|e| e.into_inner());
    let Some((start, file)) = &mut *out else { return };
    let _ = file.write_all(line(when.saturating_duration_since(*start).as_secs_f64(), area, event, values).as_bytes());
}

fn line(secs: f64, area: Area, event: &str, values: &[(&str, &dyn std::fmt::Debug)]) -> String {
    let mut s = format!("{secs:12.6} {:6} {event}", format!("{area:?}").to_lowercase());
    for (name, value) in values {
        let _ = write!(s, " {name}={value:?}");
    }
    s.push('\n');
    s
}

/// Writes a line to the event log, when it is on. See the [module](crate::log) for the rules.
#[macro_export]
macro_rules! log {
    ($area:ident, $event:literal $(, $name:ident = $value:expr)* $(,)?) => {
        if $crate::log::on() {
            $crate::log::write(
                std::time::Instant::now(),
                $crate::log::Area::$area,
                $event,
                &[$((stringify!($name), &$value as &dyn std::fmt::Debug)),*],
            );
        }
    };
}

/// An event on the audio thread. It is written later by the UI thread.
pub struct Trace {
    pub when: Instant,
    pub event: &'static str,
    /// The song position in ticks.
    pub at: f64,
    /// The id of a track, or 0.
    pub id: u32,
    pub pitch: Option<u8>,
}

impl Trace {
    pub fn write(&self) {
        let mut values: Vec<(&str, &dyn std::fmt::Debug)> = vec![("at", &self.at)];
        if self.id != 0 {
            values.push(("id", &self.id));
        }
        if let Some(p) = &self.pitch {
            values.push(("pitch", p));
        }
        write(self.when, Area::Engine, self.event, &values);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_have_one_form() {
        let s = line(3.2045, Area::Key, "press", &[("name", &"space"), ("count", &2)]);
        assert_eq!(s, "    3.204500 key    press name=\"space\" count=2\n");
    }
}
