# sgtune

A music workstation for the terminal: arrangement, piano roll, mixer and built-in synthesizers,
in one executable with no data files.

```sh
cargo run --release -- --demo
```

`space` plays, `?` shows all keys, `ctrl+p` finds any command, and the mouse works everywhere.

## Making something

1. `sgtune` starts with four empty tracks. `1`–`5` switch between song, notes, sound, mixer and
   routing.
2. In the notes pane, `enter` or a double-click adds a note. Clips are created and extended as
   needed.
3. `c` changes the chord stamp, so one key press adds a chord in the song's scale.
4. `g` fills the clip with an idea. Ideas on all tracks follow one chord progression; `V` picks
   a new one and `G` tries again.
5. `k` turns the computer keyboard into a piano, with `z` and `x` for an octave down and up, and
   `r` records. With playback stopped, notes are entered step by step.
6. In the song pane, `d` duplicates a clip and `.` repeats its pattern.
7. `ctrl+e` exports a 24-bit WAV.
8. `ctrl+g` shows a sea goat in the song pane that dances to the beat.

In terminals with the kitty keyboard protocol (kitty, foot, ghostty, WezTerm, Alacritty), notes
last as long as the key is held. In others, a played note has a fixed length.

If notes in kitty on Wayland do not end when the key is released, an input method (for example the
on-screen keyboard of KDE Plasma) is in between, and releases of letters are lost. The line
`wayland_enable_ime no` in `kitty.conf` turns that off for kitty, along with input methods for
languages such as Chinese and Japanese.

## Instruments

### Synthesizers

| | |
|---|---|
| **Analog Subtractive** | Two oscillators with unison, multimode filter, two envelopes, LFO |
| **4-Op FM** | Four operators in the manner of the DX11 and TX81Z: their waves, ratios and algorithms, an envelope with two decays for each, a filter, two LFOs and four modulation slots |
| **Phase Distortion Synth** | Bent cosine lines with resonant waves |
| **Wavetable Morph Synth** | Two wavetable oscillators with 23 warps and up to 16 voices of unison each, a sub oscillator, noise, 72 filter types, four envelopes, eight drawn LFOs, four macros and 32 connections |
| **Granular Cloud Synth** | Clouds of grains from six built-in sources |
| **Chip Pulse Synth** | 8-bit console pulses, triangle, noise and arpeggios |
| **Acid Bass Line** | Monophonic ladder filter bass with accent and slide |

### Keyboards

| | |
|---|---|
| **Drawbar Tonewheel Organ** | Nine drawbars, percussion, scanner and rotary speaker |
| **String Machine Ensemble** | 1970s strings with ensemble chorus and phaser |

### Acoustic & voice

| | |
|---|---|
| **KS Plucked String** | Karplus-Strong strings with a resonant body |
| **Modal Mallet Percussion** | Struck bars, bowls, plates, drums and bells |
| **Blown Pipe Waveguide** | Physical model of flutes, reeds and brass |
| **Formant Vocal Synth** | Sung vowels, from a solo voice to a choir |

### Drums

| | |
|---|---|
| **Analog Drum Kit** | Twelve synthesized pads |
| **Layered Drum Synth Kit** | Sixteen pads, each with tone, noise and click layers, and curves edited with the mouse |

Adding one: [docs/INSTRUMENTS.md](docs/INSTRUMENTS.md).

## MIDI effects

The notes of a track can be changed before they are sent to the instrument. In the sound pane, `n`
or the `+` at the left of the chain adds a MIDI effect. The picture shows the notes of the clip
before and after it. The effects are also applied to notes that are played live.

| MIDI effect | |
|---|---|
| Step Arpeggiator | up, down, both, as played, random or whole chords, over up to 4 octaves |
| Chord Stacker | up to four more notes, in steps of the scale or in semitones |
| Chord Strummer | the notes of a chord shortly after each other |
| Note Echo | repeats that can climb or fall through the scale |
| Note Ratchet | rolls and stutters while a note is held |
| Scale Quantizer | moves notes into the scale of the song or another one, or removes them |
| Pitch Transposer | octaves, semitones and scale steps |
| Velocity Shaper | range, curve and random changes |
| Note Length Shaper | relative or fixed lengths |
| Timing & Velocity Humanizer | small differences between notes |
| Note Chance Gate | leaves out some notes |
| Bouncing Ball Sequencer | replaces the notes in the clips by those of balls that bounce on a piano keyboard |

`R` realizes them: the result is written into the clips of the track as ordinary notes, and the
effects are removed. In the sound pane, only the selected MIDI effect and those before it are
realized. `u` brings them back.

The Bouncing Ball Sequencer only plays where the track has a clip, which can be empty. The balls are
thrown at the start of each clip and are shown at the position of the song in the sound pane. With
`Restart`, they are thrown again after some bars; another `Seed` gives another throw.
With `Gravity` at 0, keys are only struck if `Direction` is `Random`.

Adding one: [docs/MIDI_EFFECTS.md](docs/MIDI_EFFECTS.md).

## Effects

Every track, every bus and the master has a chain of up to eight effects. In the sound pane, `a` adds one,
`,` and `.` move between devices, `alt` with the arrows reorders, `B` bypasses and `x` removes.

| | |
|---|---|
| Dynamics | Stereo Compressor, 3-Band Compressor, Peak Limiter, Noise Gate |
| EQ & filter | 3-Band EQ, 8-Band Parametric EQ, Resonant Sweep Filter |
| Distortion | Waveshaper Drive, Bit Crusher |
| Modulation | Stereo Chorus, Stereo Flanger, Allpass Phaser, Tremolo Auto-Panner, Ring Modulator |
| Delay | Ping-Pong Delay, Worn Tape Echo |
| Reverb | FDN Reverb, Ray-Traced Room Reverb, Shimmer Reverb |
| Pitch & voice | Granular Pitch Shifter, Channel Vocoder |
| Stereo | Stereo Width Shaper |
| Analysis | Oscilloscope / Vectorscope, Spectrum Analyzer |

In the menus, a device is found by typing a part of its name or of the name of its group.

The Ray-Traced Room Reverb simulates a room from its shape, size and materials, with two sources and
a pair of microphones that can be moved in the floor plan. It is most realistic with `Mix` at 100% and
some `Direct`, and as an addition to the dry sound without `Direct`.

Adding one: [docs/EFFECTS.md](docs/EFFECTS.md).

## Routing

A bus is a strip in which signals are added together, with its own effects. `N` adds one. A new
song has two: a delay and a reverb, which are shared by all tracks through sends.

- **Several instruments in one effect:** set the output of the tracks to a bus with `O`, or with
  `▸` at the end of the chain in the sound pane and below the faders in the mixer.
- **A copy to a shared effect:** raise the send to its bus, in the mixer or the routing pane.
- **Sidechain:** the compressors, the limiter, the gate, the sweep filter, the ring modulator and
  the vocoder have a key input for the signal of other tracks or buses. It is set with `c` or `◂`
  next to the effect, and can have several sources, which are added together. The presets
  `Sidechain Pump` of the Stereo Compressor and `Sidechain Duck` of the Peak Limiter are made for
  it. The key is taken before the fader, so it also works with a muted track.
- **Detector:** in the Stereo Compressor and the Peak Limiter, the signal that is measured can be
  filtered with `Low Cut` and `High Cut`: the key input if one is connected, otherwise the own
  signal. What is heard is not filtered. At the end of its range, each is off. In the limiter
  without a key input, the ceiling can be exceeded by what is filtered out.
- **Meters:** the compressors, the limiter and the gate have meters for the input, the key input,
  the output and the gain reduction, and a graph of them over the last 4 seconds. A click on the
  meters resets the peaks.
- **Vocoder:** the Channel Vocoder is placed on the track with the synthesizer, and the key input
  is the voice, for example a track with the Formant Vocal Synth, or drums. `Carrier` exchanges the
  two.

The routing pane (`5`) has all connections in one table, with sources in rows and destinations in
columns: `●` is an output, a bar is a send and `◆` is a key input. The master and the buses
come first, followed by the key inputs, which are marked with `◂`.

| | |
|---|---|
| Click, or `enter` | Connect or disconnect the output or key input |
| Drag up or down, wheel, or `-` and `=` | Level of the send |
| Right-click, or `backspace` | Disconnect |

Feedback loops are not possible. With a solo, the buses after the soloed track are still heard.

## Tracks and devices

A track is moved by dragging its name, in the song pane or in the mixer. Effects are reordered by
dragging them in the sound pane. A right-click on a track or a device, or a click on `≡`, opens a
menu to swap, move, duplicate or delete it; `\` opens the same menu. A double-click on a device
swaps it for another one.

### Notes with the mouse

| | |
|---|---|
| Double-click | Add a note, or delete one. Dragging on from the second click sets its length |
| Drag a note | Move it, along with all selected ones |
| Drag its start or end | Resize |
| Drag from an empty cell | Select |
| `ctrl` and click | Add a note to the selection, or remove it |
| `ctrl` and drag | Copy |
| `alt` while dragging | Ignore the grid |
| Right-drag | Erase |
| Middle-drag | Move the view |
| Wheel | Scroll; with `ctrl` zoom, with `alt` scroll in time |

`B` turns on drawing: a click adds a note, or erases one, and a drag along a row of a drum kit
fills it. `esc` during a drag reverts it. In the velocity lane, the bars of selected notes are moved
together, and `ctrl` gives fine steps.

`ctrl+c`, `ctrl+x` and `ctrl+v` copy, cut and paste notes, clips, drum pads and text.

### Connections and drawn LFOs

In the Wavetable Morph Synth, nearly every parameter can be modulated. The second row of the sound
pane has the sources: envelopes, LFOs, macros, velocity, key, random and chaos.

| | |
|---|---|
| Drag a source onto a slider, or `M` on the slider | Connect them. Over the name of a page, that page is opened during the drag |
| `>` | Send the source of this page to a parameter |
| Click on a source | Its settings, and all parameters to which it is sent |
| `├` `┼` `┤` on a connection, or `v` | Put the bottom, the middle or the top of the range at the value of the slider |
| Right-click or `M` on a connection | The same, a second source that scales it, curve, on and off |
| `x` on a connection | Remove it |
| `f` | Find a parameter |

A connection is a slider of its own, directly below the parameter. The dashed part of a slider is
the range over which it is moved, the sign on it is the value without modulation, and the dot is its
present position. *Connections* has all of them.

The shape of an LFO is drawn on its page, as is the phase curve of an oscillator with a *Remap* warp:

| | |
|---|---|
| Click, and drag on | Add a point |
| Drag a point, or the small circle between two | Move it, or bend the curve. `alt` ignores the grid |
| Right-click a point | Remove it |
| Right-drag | Draw steps |
| Right-click elsewhere | Standard shapes |
| `E` | Draw with the keys: arrows, `enter`, `x`, `,` `.` to bend, `[` `]` for the grid, `p` for shapes |

Songs with the older version of the synth are converted when they are opened.

### Graphs

Most sounds and effects are drawn as curves: envelopes, filters, echoes, drawbars, partials. The
points on them can be dragged with the mouse; `ctrl` gives fine steps, and a double-click resets
them. The sliders below show the same settings.

### The drum editor

In the Layered Drum Synth Kit, a click on a pad plays it and shows its settings. A right-click
on a pad, or `P`, puts a sound from any kit on it; `{` and `}` go to the next pad, or to the next operator of the 4-Op FM, `ctrl+c`
and `ctrl+v` copy and paste a pad, and `g` makes a random variation of it.

## Files

`ctrl+o` opens a song, `ctrl+s` saves it and `ctrl+e` exports a 24-bit WAV file. In the file
browser, typing filters the list or sets the name, and a path such as `~/Downloads/` can be typed
or pasted. `tab` goes to the next place, `left` and `right` leave and enter folders, and `ctrl+n`
makes a new folder.

## Command line

```
sgtune [--demo] [--device <name>] [--buffer <frames>] [--silent] [song.sgtune]
sgtune render <song.sgtune> <out.wav>
sgtune --devices
```

On Linux and Android, a PulseAudio or PipeWire server is used if the audio system cannot be opened
directly. That is always so in Termux, where `pkg install pulseaudio` is needed once; the server is
started by sgtune. Another server can be given with `PULSE_SERVER`.

## Finding problems

`sgtune --log events.txt` writes every key, command and change to a file, with the time. Text that
is typed in sgtune and the paths of opened files are included. The format and the rules for new
lines are described in `src/log.rs`.

## Building

On Linux the ALSA headers are needed (`alsa-lib-devel` or `libasound2-dev`), and at run time the
system's `libasound.so.2`.

`scripts/release.py` builds the release archives for Linux, Windows, macOS and Android, each for
x64 and ARM, on one Linux machine. The tools for it are listed at the top of the script. Build
paths and timestamps are removed, and the script fails if any paths are left.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).

The room simulation in `src/fx/room_reverb/simulation.rs` is based on the Room Builder of
[LSP Plugins](https://lsp-plug.in/), (C) Linux Studio Plugins Project and Vladimir Sadovnikov,
LGPL-3.0-or-later.
