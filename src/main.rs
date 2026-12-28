//! sgtune: a music workstation for the terminal.

#[macro_use]
mod log;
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
mod live;
mod midi;
mod modulation;
mod music;
mod params;
#[cfg(any(target_os = "linux", target_os = "android"))]
mod pulse;
mod routing;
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
  --log <file>     write a log of all events, for finding problems
  --version        print the version
";

fn main() -> ExitCode {
    match run() {
        Ok(()) => {
            log!(App, "end");
            ExitCode::SUCCESS
        }
        Err(e) => {
            log!(App, "end", error = e);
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
            "--log" => {
                let path = value("a file")?;
                log::start(path.as_ref()).map_err(|e| format!("{path}: {e}"))?;
                let (version, system) = (env!("CARGO_PKG_VERSION"), std::env::consts::OS);
                log!(App, "start log", version = version, system = system);
            }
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
    // One entry is for the whole session and one for the keyboard mode. A surplus one is ignored.
    let _ = execute!(out, PopKeyboardEnhancementFlags);
    let _ = execute!(out, PopKeyboardEnhancementFlags);
    let _ = execute!(out, DisableFocusChange, DisableBracketedPaste, DisableMouseCapture, terminal::LeaveAlternateScreen);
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
        log!(File, "recover", offered = true);
        app.warn("An unsaved song was found: ctrl+p, Recover");
    }
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log!(App, "panic", error = info.to_string());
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
    execute!(out, terminal::EnterAlternateScreen, EnableMouseCapture, EnableBracketedPaste, EnableFocusChange)?;
    let enhanced = matches!(terminal::supports_keyboard_enhancement(), Ok(true));
    let env = |k| std::env::var(k).ok();
    log!(Key, "terminal setup", enhanced = enhanced, term = env("TERM"), program = env("TERM_PROGRAM"));
    let flags = KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
        | KeyboardEnhancementFlags::REPORT_EVENT_TYPES
        | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS;
    if enhanced {
        out.execute(PushKeyboardEnhancementFlags(flags))?;
    }
    // Releases of letters are only reported when all keys are sent as escape codes. Text of input
    // methods and dead keys is lost by that, so it is limited to playing on the keyboard.
    let mut all_keys = false;
    let reduce = !ui::theme::truecolor();
    log!(App, "start", truecolor = !reduce);
    let mut term = ratatui::Terminal::new(ratatui::backend::CrosstermBackend::new(stdout()))?;
    term.clear()?;
    while !app.quit {
        app.tick();
        input::roll::tick(app);
        let want = app.keys && matches!(app.modal, app::Modal::None);
        if want != all_keys {
            log!(Key, "keyboard", from = all_keys, to = want);
            all_keys = want;
            if !want {
                // The releases of these notes would be missed.
                app.finish_held();
            }
            if enhanced && want {
                let all = flags | KeyboardEnhancementFlags::REPORT_ALL_KEYS_AS_ESCAPE_CODES;
                out.execute(PushKeyboardEnhancementFlags(all))?;
            } else if enhanced {
                out.execute(PopKeyboardEnhancementFlags)?;
            }
        }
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
                // Keys that are released in another window are not reported.
                Event::FocusLost => {
                    log!(Key, "focus lost");
                    app.finish_held()
                }
                Event::Paste(s) => input::paste(app, &s),
                Event::Resize(w, h) => log!(Key, "resize", width = w, height = h),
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
