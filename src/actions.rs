//! The table of all commands. Key handling, the command palette and the help screen are
//! generated from it.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pane {
    Song,
    Roll,
    Sound,
    Mix,
    Route,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Act {
    // Transport
    Play, PlayHere, Rec, Loop, LoopHere, Click, Home, Tap, Tempo, Panic,
    // Song
    Undo, Redo, Save, SaveAs, Open, New, Demo, Recover, Export, Scale, Root, Meter, Swing, Vibe,
    // View
    Palette, Help, Quit, Goto(Pane), NextPane, Zoom, Theme, ZoomIn, ZoomOut, Fit, Keys, Dance,
    // Tracks
    PrevTrack, NextTrack, Mute, Solo, AddTrack, DelTrack, DupTrack, Rename, Color, TrackUp, TrackDown,
    Instrument, Presets, Ideas, Again, Menu,
    // Movement and editing; the meaning depends on the pane
    Up, Down, Left, Right, FarUp, FarDown, FarLeft, FarRight, First, Last,
    Enter, Back, Delete, Copy, Cut, Paste, Duplicate,
    MoveUp, MoveDown, MoveLeft, MoveRight, Shorter, Longer,
    // Arrangement
    Split,
    // Piano roll
    Softer, Louder, GridUp, GridDown, Draw, Stamp, Fold, Half, Ghosts, Quantize, Range, All,
    PatShorter, PatLonger, PatDouble,
    // Sound and mixer
    Less, More, MuchLess, MuchMore, Reset, PrevPreset, NextPreset, Mutate,
    PrevPad, NextPad, PadSound, PrevDevice, NextDevice, AddFx, DelFx, FxEarlier, FxLater, Bypass,
    AddMidi, Realize, Modulate, SendTo, Zero, FindParam, Shape,
    // Routing
    AddBus, Output, KeyInput,
}

pub struct Bind {
    pub act: Act,
    pub name: &'static str,
    pub keys: &'static [&'static str],
    /// The pane in which the keys apply; all panes when not set.
    pub pane: Option<Pane>,
    pub section: &'static str,
}

const fn b(
    section: &'static str,
    pane: Option<Pane>,
    act: Act,
    name: &'static str,
    keys: &'static [&'static str],
) -> Bind {
    Bind { act, name, keys, pane, section }
}

use Act::*;
const S: Option<Pane> = Some(Pane::Song);
const R: Option<Pane> = Some(Pane::Roll);
const D: Option<Pane> = Some(Pane::Sound);
const M: Option<Pane> = Some(Pane::Mix);
const P: Option<Pane> = Some(Pane::Route);

pub const BINDS: &[Bind] = &[
    b("Transport", None, Play, "Play / stop", &["space"]),
    b("Transport", None, PlayHere, "Play from cursor", &["o"]),
    b("Transport", None, Home, "Return to start", &["0"]),
    b("Transport", None, Rec, "Record", &["r"]),
    b("Transport", None, Loop, "Loop on / off", &["l"]),
    b("Transport", None, LoopHere, "Loop the current clip", &["L"]),
    b("Transport", None, Click, "Metronome", &["b"]),
    b("Transport", None, Tap, "Tap tempo", &["t"]),
    b("Transport", None, Tempo, "Set tempo", &["T"]),
    b("Transport", None, Panic, "Silence all notes", &["!"]),

    b("General", None, Palette, "Find a command", &["ctrl+p", ":"]),
    b("General", None, Help, "Keys", &["?"]),
    b("General", None, NextPane, "Other pane", &["tab"]),
    b("General", None, Goto(Pane::Song), "Song", &["1", "f1"]),
    b("General", None, Goto(Pane::Roll), "Piano roll", &["2", "f2"]),
    b("General", None, Goto(Pane::Sound), "Sound", &["3", "f3"]),
    b("General", None, Goto(Pane::Mix), "Mixer", &["4", "f4"]),
    b("General", None, Goto(Pane::Route), "Routing", &["5", "f5"]),
    b("General", None, Zoom, "Maximize pane", &["z"]),
    b("General", None, Keys, "Play notes on the keyboard", &["k", "`"]),
    b("General", None, Undo, "Undo", &["u", "ctrl+z"]),
    b("General", None, Redo, "Redo", &["U", "ctrl+y"]),
    b("General", None, Save, "Save", &["ctrl+s"]),
    b("General", None, SaveAs, "Save as", &[]),
    b("General", None, Open, "Open", &["ctrl+o"]),
    b("General", None, New, "New song", &["ctrl+n"]),
    b("General", None, Demo, "Open the demo song", &[]),
    b("General", None, Recover, "Recover unsaved song", &[]),
    b("General", None, Export, "Export WAV", &["ctrl+e"]),
    b("General", None, Theme, "Theme", &[]),
    b("General", None, Dance, "SG Dance", &["ctrl+g"]),
    b("General", None, Quit, "Quit", &["ctrl+q"]),

    b("Harmony", None, Root, "Key", &["K"]),
    b("Harmony", None, Scale, "Scale", &["S"]),
    b("Harmony", None, Meter, "Beats per bar", &[]),
    b("Harmony", None, Swing, "Swing", &["W"]),
    b("Harmony", None, Vibe, "New chord progression for ideas", &["V"]),

    b("Track", None, PrevTrack, "Previous track", &["pageup"]),
    b("Track", None, NextTrack, "Next track", &["pagedown"]),
    b("Track", None, Mute, "Mute", &["m"]),
    b("Track", None, Solo, "Solo", &["s"]),
    b("Track", None, AddTrack, "Add track", &["A"]),
    b("Track", None, DupTrack, "Duplicate track", &["D"]),
    b("Track", None, DelTrack, "Delete track", &["X"]),
    b("Track", None, TrackUp, "Move track up", &["ctrl+up"]),
    b("Track", None, TrackDown, "Move track down", &["ctrl+down"]),
    b("Track", None, Rename, "Rename track", &["e"]),
    b("Track", None, Color, "Change colour", &["C"]),
    b("Track", None, Instrument, "Change instrument or effect", &["I"]),
    b("Track", None, Presets, "Choose preset", &["i"]),
    b("Track", None, Realize, "Realize MIDI effects into the clips", &["R"]),
    b("Track", None, Output, "Set output", &["O"]),
    b("Track", None, AddBus, "Add bus", &["N"]),
    b("Track", None, Menu, "Track or device menu", &["\\"]),

    b("Song", S, Enter, "Edit clip, or make one", &["enter"]),
    b("Song", S, Left, "Back one bar", &["left"]),
    b("Song", S, Right, "Forward one bar", &["right"]),
    b("Song", S, FarLeft, "Previous clip edge", &["shift+left"]),
    b("Song", S, FarRight, "Next clip edge", &["shift+right"]),
    b("Song", S, Up, "Track above", &["up"]),
    b("Song", S, Down, "Track below", &["down"]),
    b("Song", S, First, "Start of song", &["home"]),
    b("Song", S, Last, "End of song", &["end"]),
    b("Song", S, MoveLeft, "Move clip left", &["alt+left"]),
    b("Song", S, MoveRight, "Move clip right", &["alt+right"]),
    b("Song", S, MoveUp, "Move clip to track above", &["alt+up"]),
    b("Song", S, MoveDown, "Move clip to track below", &["alt+down"]),
    b("Song", S, Shorter, "Shorten clip", &[","]),
    b("Song", S, Longer, "Extend clip; the pattern repeats", &["."]),
    b("Song", S, Split, "Split clip at cursor", &["/"]),
    b("Song", S, Duplicate, "Duplicate clip", &["d"]),
    b("Song", S, Copy, "Copy clip", &["ctrl+c"]),
    b("Song", S, Cut, "Cut clip", &["ctrl+x", "x"]),
    b("Song", S, Paste, "Paste clip", &["ctrl+v"]),
    b("Song", S, Delete, "Delete clip", &["delete", "backspace"]),
    b("Song", S, Ideas, "Fill with an idea", &["g"]),
    b("Song", S, Again, "Another take on the last idea", &["G"]),
    b("Song", S, ZoomIn, "Zoom in", &["=", "+"]),
    b("Song", S, ZoomOut, "Zoom out", &["-"]),
    b("Song", S, Fit, "Fit the song", &["F"]),

    b("Piano roll", R, Enter, "Add or remove a note", &["enter", "a"]),
    b("Piano roll", R, Left, "Back one step", &["left"]),
    b("Piano roll", R, Right, "Forward one step", &["right"]),
    b("Piano roll", R, Up, "Pitch up", &["up"]),
    b("Piano roll", R, Down, "Pitch down", &["down"]),
    b("Piano roll", R, FarLeft, "Back one beat", &["shift+left"]),
    b("Piano roll", R, FarRight, "Forward one beat", &["shift+right"]),
    b("Piano roll", R, FarUp, "Octave up", &["shift+up"]),
    b("Piano roll", R, FarDown, "Octave down", &["shift+down"]),
    b("Piano roll", R, First, "Start of clip", &["home"]),
    b("Piano roll", R, Last, "End of clip", &["end"]),
    b("Piano roll", R, MoveLeft, "Move notes left", &["alt+left"]),
    b("Piano roll", R, MoveRight, "Move notes right", &["alt+right"]),
    b("Piano roll", R, MoveUp, "Move notes up", &["alt+up"]),
    b("Piano roll", R, MoveDown, "Move notes down", &["alt+down"]),
    b("Piano roll", R, Shorter, "Shorten notes", &[","]),
    b("Piano roll", R, Longer, "Lengthen notes", &["."]),
    b("Piano roll", R, Softer, "Softer", &["<"]),
    b("Piano roll", R, Louder, "Louder", &[">"]),
    b("Piano roll", R, GridDown, "Finer grid", &["]"]),
    b("Piano roll", R, GridUp, "Coarser grid", &["["]),
    b("Piano roll", R, Draw, "Draw notes with the mouse", &["B"]),
    b("Piano roll", R, Stamp, "Chord stamp", &["c"]),
    b("Piano roll", R, Fold, "Fold to scale", &["f"]),
    b("Piano roll", R, Half, "Half-height rows", &["h"]),
    b("Piano roll", R, Ghosts, "Notes of other tracks", &["n"]),
    b("Piano roll", R, Range, "Select a range", &["v"]),
    b("Piano roll", R, All, "Select all", &["ctrl+a"]),
    b("Piano roll", R, Quantize, "Quantize", &["q"]),
    b("Piano roll", R, Duplicate, "Duplicate notes", &["d"]),
    b("Piano roll", R, Copy, "Copy notes", &["ctrl+c"]),
    b("Piano roll", R, Cut, "Cut notes", &["ctrl+x", "x"]),
    b("Piano roll", R, Paste, "Paste notes", &["ctrl+v"]),
    b("Piano roll", R, Delete, "Delete notes", &["delete", "backspace"]),
    b("Piano roll", R, Back, "Clear selection", &["esc"]),
    b("Piano roll", R, PatShorter, "Pattern shorter by a bar", &["{"]),
    b("Piano roll", R, PatLonger, "Pattern longer by a bar", &["}"]),
    b("Piano roll", R, PatDouble, "Double the pattern", &["M"]),
    b("Piano roll", R, Ideas, "Fill with an idea", &["g"]),
    b("Piano roll", R, Again, "Another take on the last idea", &["G"]),
    b("Piano roll", R, ZoomIn, "Zoom in", &["=", "+"]),
    b("Piano roll", R, ZoomOut, "Zoom out", &["-"]),
    b("Piano roll", R, Fit, "Fit the clip", &["F"]),

    b("Sound", D, Up, "Previous parameter", &["up"]),
    b("Sound", D, Down, "Next parameter", &["down"]),
    b("Sound", D, FarUp, "Previous group", &["shift+up"]),
    b("Sound", D, FarDown, "Next group", &["shift+down"]),
    b("Sound", D, Less, "Decrease", &["left", "-"]),
    b("Sound", D, More, "Increase", &["right", "="]),
    b("Sound", D, MuchLess, "Decrease a lot", &["shift+left", "_"]),
    b("Sound", D, MuchMore, "Increase a lot", &["shift+right", "+"]),
    b("Sound", D, Enter, "Type a value", &["enter"]),
    b("Sound", D, Reset, "Reset", &["backspace"]),
    b("Sound", D, FindParam, "Find a parameter", &["f"]),
    b("Sound", D, Modulate, "Modulate this parameter; connection settings", &["M", "<"]),
    b("Sound", D, Zero, "Unmodulated value at the bottom, middle or top of the range", &["v"]),
    b("Sound", D, SendTo, "Send this source to a parameter", &[">"]),
    b("Sound", D, Shape, "Edit the drawn curve", &["E"]),
    b("Sound", D, PrevDevice, "Previous device", &[","]),
    b("Sound", D, NextDevice, "Next device", &["."]),
    b("Sound", D, AddFx, "Add effect", &["a"]),
    b("Sound", D, AddMidi, "Add MIDI effect", &["n"]),
    b("Sound", D, DelFx, "Remove effect or connection", &["x", "delete"]),
    b("Sound", D, FxEarlier, "Move effect earlier", &["alt+left"]),
    b("Sound", D, FxLater, "Move effect later", &["alt+right"]),
    b("Sound", D, KeyInput, "Set key input (sidechain)", &["c"]),
    b("Sound", D, Bypass, "Effect on / off", &["B"]),
    b("Sound", D, PrevPreset, "Previous preset", &["["]),
    b("Sound", D, NextPreset, "Next preset", &["]"]),
    b("Sound", D, Mutate, "Random settings", &["g"]),
    b("Sound", D, PrevPad, "Previous pad or operator", &["{"]),
    b("Sound", D, NextPad, "Next pad or operator", &["}"]),
    b("Sound", D, PadSound, "Choose a sound for the pad", &["P"]),
    b("Sound", D, Copy, "Copy pad", &["ctrl+c"]),
    b("Sound", D, Paste, "Paste pad", &["ctrl+v"]),

    b("Mixer", M, Left, "Previous channel", &["left"]),
    b("Mixer", M, Right, "Next channel", &["right"]),
    b("Mixer", M, Up, "Previous parameter", &["up"]),
    b("Mixer", M, Down, "Next parameter", &["down"]),
    b("Mixer", M, Less, "Decrease", &["-"]),
    b("Mixer", M, More, "Increase", &["="]),
    b("Mixer", M, MuchLess, "Decrease a lot", &["_"]),
    b("Mixer", M, MuchMore, "Increase a lot", &["+"]),
    b("Mixer", M, Enter, "Type a value", &["enter"]),
    b("Mixer", M, Reset, "Reset", &["backspace", "delete"]),

    b("Routing", P, Up, "Source above", &["up"]),
    b("Routing", P, Down, "Source below", &["down"]),
    b("Routing", P, Left, "Destination to the left", &["left"]),
    b("Routing", P, Right, "Destination to the right", &["right"]),
    b("Routing", P, Enter, "Output or key input on / off", &["enter"]),
    b("Routing", P, Less, "Lower the send", &["-"]),
    b("Routing", P, More, "Raise the send", &["="]),
    b("Routing", P, MuchLess, "Lower the send a lot", &["_"]),
    b("Routing", P, MuchMore, "Raise the send a lot", &["+"]),
    b("Routing", P, Reset, "Disconnect", &["backspace", "delete"]),
];

pub fn lookup(key: &str, pane: Pane) -> Option<Act> {
    let find = |p: Option<Pane>| BINDS.iter().find(|b| b.pane == p && b.keys.contains(&key));
    find(Some(pane)).or_else(|| find(None)).map(|b| b.act)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn keys_are_unique_in_each_pane() {
        for pane in [S, R, D, M, P] {
            let mut seen = HashSet::new();
            for b in BINDS.iter().filter(|b| b.pane == pane || b.pane.is_none()) {
                for k in b.keys {
                    assert!(seen.insert(k), "{k} is bound twice in {pane:?}");
                }
            }
        }
    }
}
