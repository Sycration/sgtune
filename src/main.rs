//! sgtune: a music workstation for the terminal.

mod actions;
mod app;
mod audio;
mod browse;
mod demo;
mod dsp;
mod engine;
mod files;
mod fx;
mod graph;
mod graphs;
mod input;
mod music;
mod params;
mod synth;
mod ui;
mod wav;

use app::App;
use music::Song;
use ratatui::crossterm::event::{self, *};
use ratatui::crossterm::{ExecutableCommand, execute, queue, terminal};
use std::io::{self, Write, stdout};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

const USAGE: &str = "\
sgtune [options] [song.sgtune]
sgtune render <song.sgtune> <out.wav>

  --demo           open the demo song
  --device <name>  use the output device whose name contains <name>
  --buffer <n>     buffer size in frames (default 512)
  --devices        list output devices
  --silent         run without audio output
  --version        print the version
";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("sgtune: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let mut opts = audio::Options::default();
    let mut path: Option<PathBuf> = None;
    let mut demo = false;
    while let Some(a) = args.next() {
        let mut value = |what: &str| args.next().ok_or(format!("{a} needs {what}"));
        match a.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                return Ok(());
            }
            "--version" => {
                println!("sgtune {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--devices" => {
                audio::devices().iter().for_each(|d| println!("{d}"));
                return Ok(());
            }
            "--demo" => demo = true,
            "--silent" => opts.silent = true,
            "--device" => opts.device = Some(value("a name")?),
            "--buffer" => {
                let n = value("a size")?.parse().ok().filter(|n| (16..=16384).contains(n));
                opts.buffer = Some(n.ok_or("the buffer size must be from 16 to 16384")?);
            }
            "render" if path.is_none() => {
                let (from, to) = (value("a song")?, value("an output file")?);
                let song = if from == "--demo" { demo::demo() } else { files::load(from.as_ref())? };
                let secs = wav::export(&song, to.as_ref(), &Default::default())?;
                println!("{to}: {secs:.1} s");
                return Ok(());
            }
            _ if a.starts_with('-') => return Err(format!("unknown option {a}\n\n{USAGE}")),
            _ => path = Some(a.into()),
        }
    }
    let song = match &path {
        // A path that does not exist yet is the name of a new song.
        Some(p) if p.exists() => {
            let song = files::load(p).map_err(|e| format!("{}: {e}", p.display()))?;
            files::add_recent(p);
            song
        }
        _ if demo => demo::demo(),
        _ => Song::starter(),
    };
    tui(song, path, opts).map_err(|e| e.to_string())
}

/// Messages from system audio libraries would otherwise be printed over the interface.
#[cfg(unix)]
fn mute_stderr() -> Option<i32> {
    use std::os::fd::AsRawFd;
    let null = std::fs::OpenOptions::new().write(true).open("/dev/null").ok()?;
    unsafe {
        let saved = libc::dup(2);
        libc::dup2(null.as_raw_fd(), 2);
        (saved >= 0).then_some(saved)
    }
}
#[cfg(not(unix))]
fn mute_stderr() -> Option<i32> {
    None
}

fn restore(stderr: Option<i32>) {
    let mut out = stdout();
    let _ = execute!(out, PopKeyboardEnhancementFlags);
    let _ = execute!(out, DisableBracketedPaste, DisableMouseCapture, terminal::LeaveAlternateScreen);
    let _ = execute!(out, ratatui::crossterm::cursor::Show);
    let _ = terminal::disable_raw_mode();
    #[cfg(unix)]
    if let Some(fd) = stderr {
        unsafe { libc::dup2(fd, 2) };
    }
    let _ = stderr;
}

fn tui(song: Song, path: Option<PathBuf>, opts: audio::Options) -> io::Result<()> {
    let stderr = mute_stderr();
    let mut app = App::new(song, path, opts);
    if files::recovered().is_some() && app.toast.is_none() {
        app.warn("An unsaved song was found: ctrl+p, Recover");
    }
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore(stderr);
        hook(info);
    }));
    let result = screen(&mut app);
    restore(stderr);
    if app.quit {
        files::clear_autosave();
    } else if app.dirty {
        files::autosave(&app.song);
    }
    result
}

fn screen(app: &mut App) -> io::Result<()> {
    terminal::enable_raw_mode()?;
    let mut out = stdout();
    execute!(out, terminal::EnterAlternateScreen, EnableMouseCapture, EnableBracketedPaste)?;
    if matches!(terminal::supports_keyboard_enhancement(), Ok(true)) {
        // Key releases make it possible to hold notes on the computer keyboard.
        let flags = KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
            | KeyboardEnhancementFlags::REPORT_EVENT_TYPES
            | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS;
        out.execute(PushKeyboardEnhancementFlags(flags))?;
        app.releases = true;
    }
    let reduce = !ui::theme::truecolor();
    let mut term = ratatui::Terminal::new(ratatui::backend::CrosstermBackend::new(stdout()))?;
    term.clear()?;
    while !app.quit {
        app.tick();
        queue!(out, terminal::BeginSynchronizedUpdate)?;
        term.draw(|f| {
            ui::draw(app, f.buffer_mut());
            if reduce {
                ui::theme::reduce(f.buffer_mut());
            }
        })?;
        execute!(out, terminal::EndSynchronizedUpdate)?;
        out.flush()?;
        // About 60 frames per second in playback and 30 otherwise. Input is handled at once.
        let frame = Duration::from_millis(if app.playing() { 16 } else { 33 });
        let due = Instant::now() + frame;
        while event::poll(due.saturating_duration_since(Instant::now()))? {
            match event::read()? {
                Event::Key(k) => input::key(app, k),
                Event::Mouse(m) => input::mouse(app, m),
                Event::Paste(s) => input::paste(app, &s),
                _ => {}
            }
            app.sync();
            if app.quit || !event::poll(Duration::ZERO)? {
                break;
            }
        }
    }
    Ok(())
}
