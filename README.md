# sgtune

A music workstation for the terminal: arrangement, piano roll, mixer and built-in synthesizers,
in one executable with no data files.

```sh
cargo run --release -- --demo
```

`space` plays, `?` shows all keys, `ctrl+p` finds any command, and the mouse works everywhere.

## Making something

1. `sgtune` starts with four empty tracks. `1`–`4` switch between song, notes, sound and mixer.
2. In the notes pane, `enter` or a click adds a note. Drag to move it, drag its end to resize it,
   right-click to erase. Clips are created and extended as needed.
3. `c` changes the chord stamp, so one key press adds a chord in the song's scale.
4. `g` fills the clip with an idea. Ideas on all tracks follow one chord progression; `V` picks
   a new one and `G` tries again.
5. `k` turns the computer keyboard into a piano, and `r` records. With playback stopped, notes
   are entered step by step.
6. In the song pane, `d` duplicates a clip and `.` repeats its pattern.
7. `ctrl+e` exports a 24-bit WAV.

In terminals with the kitty keyboard protocol (kitty, foot, ghostty, WezTerm, Alacritty), notes
last as long as the key is held. In others, a played note has a fixed length.

## Instruments

| | |
|---|---|
| **Analog Subtractive** | Two oscillators with unison, multimode filter, two envelopes, LFO |
| **4-Op FM** | Four operators, six routings |
| **KS Plucked String** | Karplus-Strong strings with a resonant body |
| **Analog Drum Kit** | Twelve synthesized pads |
| **Layered Drum Synth Kit** | Sixteen pads, each with tone, noise and click layers, and curves edited with the mouse |
| **Chip Pulse Synth** | 8-bit console pulses, triangle, noise and arpeggios |
| **Phase Distortion Synth** | Bent cosine lines with resonant waves |
| **Acid Bass Line** | Monophonic ladder filter bass with accent and slide |
| **Drawbar Tonewheel Organ** | Nine drawbars, percussion, scanner and rotary speaker |
| **String Machine Ensemble** | 1970s strings with ensemble chorus and phaser |
| **Wavetable Morph Synth** | Two morphing wavetable oscillators with warp modes |
| **Modal Mallet Percussion** | Struck bars, bowls, plates, drums and bells |
| **Formant Vocal Synth** | Sung vowels, from a solo voice to a choir |
| **Granular Cloud Synth** | Clouds of grains from six built-in sources |
| **Blown Pipe Waveguide** | Physical model of flutes, clarinets and reeds |

Adding one: [docs/INSTRUMENTS.md](docs/INSTRUMENTS.md).

## Effects

Every track, and the master, has a chain of up to eight effects. In the sound pane, `a` adds one,
`,` and `.` move between devices, `alt` with the arrows reorders, `B` bypasses and `x` removes.

| | |
|---|---|
| Level | Stereo Compressor, 3-Band Compressor, Noise Gate, Tremolo Auto-Panner |
| Tone | 3-Band EQ, Resonant Sweep Filter, Waveshaper Drive, Bit Crusher, Ring Modulator |
| Movement and pitch | Stereo Chorus, Allpass Phaser, Granular Pitch Shifter |
| Space | Ping-Pong Delay, Worn Tape Echo, FDN Reverb, Shimmer Reverb, Stereo Width Shaper |

A delay and a reverb are also shared by all tracks as sends in the mixer.

Adding one: [docs/EFFECTS.md](docs/EFFECTS.md).

## Tracks and devices

A track is moved by dragging its name, in the song pane or in the mixer. Effects are reordered by
dragging them in the sound pane. A right-click on a track or a device, or a click on `≡`, opens a
menu to swap, move, duplicate or delete it; `\` opens the same menu. A double-click on a device
swaps it for another one.

### Graphs

Most sounds and effects are drawn as curves: envelopes, filters, echoes, drawbars, partials. The
points on them can be dragged with the mouse; `ctrl` gives fine steps, and a double-click resets
them. The sliders below show the same settings.

### The drum editor

In the Layered Drum Synth Kit, a click on a pad plays it and shows its settings. A right-click
on a pad, or `P`, puts a sound from any kit on it; `{` and `}` go to the next pad, `y` and `p`
copy and paste a pad, and `g` makes a random variation of it.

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

## Building

On Linux the ALSA headers are needed (`alsa-lib-devel` or `libasound2-dev`), and at run time the
system's `libasound.so.2`.

`scripts/release.py` builds the release archives for Linux, Windows, macOS and Android, each for
x64 and ARM, on one Linux machine. The tools for it are listed at the top of the script. Build
paths and timestamps are removed, and the script fails if any paths are left.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
