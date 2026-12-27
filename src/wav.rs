//! Offline rendering to 24-bit WAV.

use crate::engine::{Cmd, Known, Plan, pair};
use crate::music::{PPQ, Song};
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

const RATE: u32 = 48000;

fn header(data: u32) -> Vec<u8> {
    let mut h = Vec::with_capacity(44);
    h.extend(b"RIFF");
    h.extend((36 + data).to_le_bytes());
    h.extend(b"WAVEfmt ");
    h.extend(16u32.to_le_bytes());
    h.extend(1u16.to_le_bytes());
    h.extend(2u16.to_le_bytes());
    h.extend(RATE.to_le_bytes());
    h.extend((RATE * 6).to_le_bytes());
    h.extend(6u16.to_le_bytes());
    h.extend(24u16.to_le_bytes());
    h.extend(b"data");
    h.extend(data.to_le_bytes());
    h
}

/// Renders the whole song and its effect tail. `progress` is set in percent. The file is written
/// under a temporary name, so an existing one is only replaced by a complete export.
pub fn export(song: &Song, path: &Path, progress: &AtomicU32) -> Result<f32, String> {
    let mut song = song.clone();
    song.loop_on = false;
    if song.end() == 0 {
        return Err("the song is empty".into());
    }
    let sr = RATE as f32;
    let (mut engine, mut link) = pair(sr);
    let send = |link: &mut crate::engine::Link, c| link.cmds.push(c).map_err(|_| "queue full".to_string());
    let plan = Plan::new(&song, &Known::default(), sr, false);
    let end = song.end().max(plan.end());
    send(&mut link, Cmd::Plan(plan))?;
    // The gains are settled before the first note, and the limiter delay is removed.
    let mut warm = vec![0.0f32; RATE as usize / 5 * 2];
    engine.process(&mut warm, 2, |x| x);
    send(&mut link, Cmd::Play(0.0))?;
    let mut skip = engine.latency();

    let music = (end as f64 / PPQ as f64 * 60.0 / song.bpm as f64 * sr as f64) as usize;
    let max = music + RATE as usize * 12;
    let io = |e: std::io::Error| e.to_string();
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let mut f = BufWriter::new(File::create(&tmp).map_err(io)?);
    f.write_all(&header(0)).map_err(io)?;
    let mut buf = [0.0f32; 2048];
    let (mut done, mut quiet) = (0usize, 0usize);
    while done < max && (done < music || quiet < RATE as usize / 2) {
        engine.process(&mut buf, 2, |x| x);
        let used = &buf[skip.min(1024) * 2..];
        skip = skip.saturating_sub(1024);
        for x in used {
            let v = (x.clamp(-1.0, 1.0) * 8_388_607.0) as i32;
            f.write_all(&v.to_le_bytes()[..3]).map_err(io)?;
        }
        let peak = used.iter().fold(0.0f32, |a, b| a.max(b.abs()));
        quiet = if peak < 0.0005 { quiet + used.len() / 2 } else { 0 };
        done += used.len() / 2;
        progress.store((done * 100 / max).min(99) as u32, Relaxed);
    }
    f.seek(SeekFrom::Start(0)).map_err(io)?;
    f.write_all(&header((done * 6) as u32)).map_err(io)?;
    f.flush().map_err(io)?;
    drop(f);
    std::fs::rename(&tmp, path).map_err(io)?;
    log!(File, "write", path = path.display().to_string(), size = done * 6, secs = done as f32 / sr);
    progress.store(100, Relaxed);
    Ok(done as f32 / sr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::midi::{MidiKind, MidiSlot};
    use crate::music::{Clip, Note};
    use crate::synth::Kind;

    #[test]
    fn echoes_after_the_last_clip_are_exported() {
        let mut s = Song::empty();
        s.add_track(Kind::ALL[0], 0);
        let mut c = Clip::new(0, 480);
        c.notes = vec![Note::new(0, 60, 60, 100)];
        s.tracks[0].clips = vec![c];
        // One echo after a whole bar, with silence before it.
        let mut echo = MidiSlot::new(MidiKind::Echo, 0);
        (echo.values[0], echo.values[1]) = (0.0, 1.0);
        s.tracks[0].midi = vec![echo];
        let path = std::env::temp_dir().join(format!("sgtune-echo-{}.wav", std::process::id()));
        let secs = export(&s, &path, &AtomicU32::new(0));
        std::fs::remove_file(&path).unwrap();
        assert!(secs.unwrap() > 1980.0 / PPQ as f32 * 60.0 / s.bpm);
    }
}
