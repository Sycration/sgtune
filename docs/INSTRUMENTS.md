# Writing an instrument

Every sound in sgtune is made by a built-in instrument. An instrument is one Rust file in
`src/synth/` plus one entry in the list of kinds. The parameter editor, the presets, the song
file format, the patch graphs, the piano roll and the conformance tests all use the static
description in that file, so nothing else has to be changed.

The reference for each item is the rustdoc in [`src/synth/mod.rs`](../src/synth/mod.rs)
(`cargo doc --document-private-items --open`). This page is the guide.

## Overview

```
 UI thread                                   audio thread
 ─────────                                   ────────────
 Info::make(sample_rate)      allocation
 Synth::set_params(v, true)   first values
            ───────── instance is moved ─────────▶
                                             set_params(v, false)   after each edit
                                             note_on / note_off     at exact frames
                                             render(l, r)           1 to 64 frames
            ◀──────── instance is moved ──────────
 drop                         deallocation
```

| Type | Purpose | Required |
|---|---|---|
| `Synth` | Audio-thread interface | yes |
| `Info` | Name, parameters, presets, pads, constructor | yes |
| `Kind` | Registration | yes |
| `Voice`, `Poly<V>` | Polyphony, stealing, mono and legato | no |
| `params::Smooth` | Parameter smoothing | no |
| `dsp::*` | Oscillators, envelopes, filters, delay lines, noise | no |

## The contract of `Synth`

| Method | Called | Must hold |
|---|---|---|
| `set_params(v, jump)` | Once before the first block with `jump = true`, then after any edit of the song | `v` has one in-range value per table entry. Often called without a change, so it must be cheap and must not disturb sounding notes |
| `note_on(pitch, vel)` | Between blocks, at the exact frame | Never refused. The same pitch can come twice without a `note_off` |
| `note_off(pitch)` | Between blocks | Unknown pitches are ignored. Drums can ignore all calls |
| `render(l, r)` | All the time, also in silence | `l` and `r` are **overwritten**. Equal lengths, from 1 to `MAX_BLOCK` (64) frames |

Units: pitch is a MIDI number (69 is A4, 440 Hz), velocity is 0 to 1, and times are in seconds.
One note at full velocity should peak between about 0.3 and 0.5.

### Real-time rules

The audio callback has a deadline of a few milliseconds. In all `Synth` methods:

- nothing is allocated or freed (`Vec::push` past the capacity, `Box`, `String`, `format!`);
- no locks, files, printing or other system calls are used;
- nothing can panic;
- the work per frame has a fixed upper bound. Idle voices are skipped.

All buffers are allocated in `make`, for the given sample rate and the lowest pitch.

### Block length

Blocks are split at notes and at the loop end, so any length from 1 to 64 occurs. Work that is
not done for every frame (filter coefficients, modulation, smoothing) needs a frame counter that
is kept between calls. The `tick` field in the example shows this. The test
`block_size_has_no_effect` fails if the output depends on the block length.

Parts that follow the tempo, such as a synchronized LFO, can store it in the optional method
`set_tempo(bpm)`, which is called before each block. Until the first call, 120 is assumed.

## Steps

### 1. Choose a name

The name states the synthesis method and the kind of sound, and can be a little longer for it:
**KS Plucked String**, **4-Op FM**, **Analog Drum Kit**. Invented or poetic names are for presets.

The name is written to song files. It must not be changed after a release.

### 2. Write the file

`src/synth/example.rs` is a complete polyphonic instrument in about 100 lines, and is compiled
with the tests. It is the best starting point. Its parts are:

**The parameter table.** Entries with the same group in a row become one card in the editor.

```rust
const PARAMS: Defs = &[
    pct("Tone", "Octave", 0.4),                    // 0..1, shown in percent
    secs("Env", "Attack", 0.001, 4.0, 0.01),       // min, max, default; exponential
    choice("Osc", "Wave", &["Saw", "Pulse"], 0),   // the value is the index
    p("Filter", "Cutoff", 30.0, 18000.0, 2400.0, Curve::Exp, Unit::Hz),
];
```

| Curve | For |
|---|---|
| `Lin` | Levels, amounts |
| `Exp` | Frequencies and times; the minimum must be above 0 |
| `Cube` | Times and depths that can be 0 |
| `Int` | Counts and semitones |
| `Choice` | Named options; use the `choice` helper |

The id of a parameter is `group.name` in lower case, with `_` for spaces. Song files and presets
use the id, so entries can be reordered and added at any time. After a rename, the default value
is used for that parameter in older songs. A range from `-x` to `x` is drawn from the middle.

**The description.**

```rust
pub static INFO: Info = Info {
    name: "Sine Organ",
    params: PARAMS,
    presets: &[("Plain", &[]), ("Slow", &[("env.attack", 0.8)])],
    pads: &[],
    tabs: &[],
    mods: None,
    shapes: &[],
    home: 60,
    graphs: &[],
    make: |sr| Box::new(SineOrgan::new(sr)),
};
```

A preset lists only the values that differ from the defaults. The first one is used for new
tracks. `home` is the pitch at which the piano roll is centred.

With many parameters, `tabs` divides them into parts of which one is shown at a time. Each has a
name and a list of groups; groups in no tab are always shown. `fm4.rs` has one for each operator.
The cursor stays at the same place when another tab is opened, so similar tabs should have the same
order of parameters.

**Connections and drawn curves.** `mods` lists the sources and targets of connections, which are
made by the user in the sound pane, and `shapes` the curves that are drawn there. Both are stored in
ordinary parameters: `modulation::slot` and `modulation::shape` give those of one connection and one
curve for the table. The instrument reads them in `set_params`, with `Points::read` for a curve, and
adds the connections itself. `modulation.rs` also has the envelope `Ahdsr`, with a hold time and bent
parts. A source or target is stored as its position in the list, so new ones are only added at the end.
The page of a source is the tab with its `tab` name, and all connections are shown in a tab named
`Connections`. From `modulation::PLACES` on, `live` reports the position of the target of each
connection in its range. `wavetable.rs` is the example.

**The voices.** `Poly<V>` handles note assignment for any type that implements `Voice`. The
rendering loop belongs to the instrument, over `poly.voices`. In `Voice::start`, envelopes must
continue from their current level, since the voice can still be sounding. `Env` does this.

`Poly::mode` can be set to `Mono` or `Legato` in `set_params`. Held keys are remembered, so
releasing a key returns to the one held before.

**Parameters in the audio loop.** `Smooth::step` is called every 16 to 32 frames, and values are
read from `Smooth::now`. Stepped parameters are changed at once, all others glide.

### 3. Register it

In `src/synth/mod.rs`:

```rust
pub mod sine_organ;

pub enum Kind { /* ... */ SineOrgan }

impl Kind {
    pub const ALL: [Kind; 5] = [/* ... */ Kind::SineOrgan];
    pub const GROUPS: &[(&str, &[Kind])] = &[/* ... */ ("Keyboards", &[/* ... */ Kind::SineOrgan])];
    pub fn info(self) -> &'static Info {
        match self { /* ... */ Kind::SineOrgan => &sine_organ::INFO }
    }
}
```

`GROUPS` is the order of the menus, by function. Every device has to be in one group, which is tested.

### 4. Test it

```sh
cargo test conformance                       # all checks, for every instrument and preset
cargo test levels -- --ignored --nocapture   # tables of CPU load, peak and loudness per preset
DEVICE=organ cargo test conformance          # only devices with "organ" in the name
```

| Conformance test | Checks |
|---|---|
| `tables_are_valid` | Unique ids, valid ranges, presets refer to existing parameters |
| `graphs_are_valid` | Handles refer to existing parameters; curves are finite for all values |
| `handles_follow_the_pointer` | In all presets, dragged handles stay below the pointer and do not cover each other |
| `silent_at_rest` | No output before the first note |
| `loudness_is_sane_and_notes_end` | Peak of every preset, and silence after the release |
| `extreme_values_stay_finite` | All parameters at both ends of their ranges |
| `block_size_has_no_effect` | Blocks of 64 and of 7 frames give the same result |
| `no_note_is_left_after_a_mode_change` | Only for instruments with `Voice` / `Mode` |
| `stray_note_offs_and_stealing` | Unknown note-offs, and more notes than voices |
| `melodic_instruments_are_in_tune` | Within 6 cents over the keyboard, with detune off |

The tuning test sets every parameter whose name contains "Detune", or is "Fine", to 0. These
names should be used for parameters that move the pitch by default.

## Graphs with handles

Sliders are made from the parameter table without further code. An instrument or effect can also
have drawings that are edited with the mouse, such as an envelope or a filter response. They are
declared in `src/graphs/<device>.rs`, apart from the audio code, and are referred to by the
`graphs` field of `Info` or `FxInfo`:

```rust
pub const GRAPHS: &[Graph] = &[
    adsr_graph!("Amp env", 0, "Attack", "Decay", "Sustain", "Release"),
    Graph::new("Env", |v, x| (-6.9 * x * 2.0 / v.get("Decay")).exp() * v.get("Level"), &[
        Handle::new(Some("Decay"), Some("Level"), |v| (v.norm("Decay"), v.get("Level"))),
    ]),
];
```

- **Place.** The first argument is the parameter group above whose sliders the graph is placed. With
  `""`, the graph is placed at the top of the pane and has access to all parameters, by id
  (`v.get("filter.cutoff")`). In a group, parameters are found by name. `get` is the value and `norm`
  the position on the slider. Several graphs of one group are side by side.
- **Curve.** It returns the height at a horizontal position, both from 0 to 1. It must agree with
  the sound. `.look(Look::Area)`, `Look::Wave`,
  `Look::Mirror` and `Look::Bars(n)` give other styles than a line.
- **Handles.** A handle changes one or two parameters. `at` is its position. During a drag, the
  values are searched for which `at` is below the pointer, so that any scale can be used.
  `.span(x, y)` is the approximate part of the graph that is crossed when a parameter goes through
  its whole range; it is only needed to choose between several values with the same position, and
  is negative when the handle moves to the left or down. Ctrl gives fine steps, and a double-click
  or a right-click resets both parameters.
- **Activity.** `.now(|v, live, line| …)` draws a vertical line at each position that is given to
  `line`, such as the present time in an envelope. See [Activity in graphs](#activity-in-graphs).
- **Room.** Graphs are only shown when all sliders still fit.

`src/graph.rs` contains helpers for envelopes, filters, waves and frequency axes. `eq.rs` and
`subtractive.rs` in `src/graphs/` are complete examples.

### Activity in graphs

A device reports what it does at present in the optional method `live`, with up to 48 numbers
whose meaning is defined by the device. It is called on the audio thread after a block, but only
while the device is shown. Values that do not exist at present are left at NaN.

```rust
fn live(&self, out: &mut Report) {
    out[1] = self.lfo; // a phase from 0 to 1
    if let Some(vo) = self.poly.latest() {
        out[0] = vo.amp.at(self.par.now[SUSTAIN]);
    }
}
```

`Poly::latest` is the sounding voice with the latest note, and `Env::at` the position in the course
of an envelope. The graphs refer to the position of a value in the report:

| Graph | Line |
|---|---|
| `adsr_graph!("Amp env", 0, "Attack", …)` | At the present position of the envelope in value 0 |
| `lfo_graph!("LFO", 1, "Rate", height, ["Depth"], sine)` | At the present phase, from value 1 |
| `.now(\|_, live, line\| live.get(2).into_iter().for_each(\|hz\| line(hz_pos(hz))))` | At a frequency |
| `.now(\|_, live, line\| live.cycle(1, 2.0).into_iter().for_each(line))` | In a graph with 2 cycles |

The test `lines_are_shown` fails if a graph with a line never shows it during a note.

## Drum instruments

With entries in `Info::pads`, the piano roll has one named row per pad and key and scale have no
effect. Pads are listed from the bottom row to the top. The General MIDI pitches are used where
one exists. The engine treats pitch 36 of any drum instrument as the kick: it triggers the
`Duck` control of the mixer.

### Pads with their own parameters

When a group is named after a pad, as "Kick Tone" is for the pad "Kick", it belongs to that pad.
The sound pane then shows the pads as a grid, with the parameters of only the selected one. Groups
without the name of a pad are shared by the kit and always shown. If all pads have the same
parameters in the same order, sounds can be copied from pad to pad and picked from other presets
(see `layered_drum_kit.rs`, in which the table is built from one row of defaults per pad).
A parameter with the name `Pan` or `Choke` is kept when the sound of a pad is replaced.
