# Writing a MIDI effect

A MIDI effect changes the notes of a track before they are sent to the instrument. It is one Rust
file in `src/midi/` plus one entry in the list of kinds, like the
[instruments](INSTRUMENTS.md) and [audio effects](EFFECTS.md). The device chain, the picker, the
editor, the picture of the notes, presets, song files, live playing, realizing and the conformance
tests all use the static description in that file.

The reference for each item is the rustdoc in [`src/midi/mod.rs`](../src/midi/mod.rs).

## Signal flow

```
 clips, repeats written out ─┐
                             ├─▶ MIDI effect → MIDI effect → … ─▶ swing ─▶ instrument → effects → strip
 held keys ──────────────────┘                                 │
                                                               └─▶ clips   ("Realize")
```

There is no separate version for live notes. A held key is a note whose end is far away, and the
chain is applied again after each press and release. Everything runs on the UI thread; only the
finished list of notes is sent to the audio thread.

## The contract of `apply`

```rust
fn apply(notes: &[Note], v: &View, ctx: &Ctx, out: &mut Vec<Note>)
```

| Argument | Contents |
|---|---|
| `notes` | The notes in ticks of the song (`PPQ` = 480 per beat), sorted by start and pitch, without overlaps in a pitch |
| `v` | The parameters, read by id: `v.get("arp.rate")` |
| `ctx` | Tempo, beats per bar, `ctx.key` with the root and scale of the song, and `ctx.clips`, see [Own notes](#own-notes) |
| `out` | Empty. All notes that are to be heard are added, in any order. Overlaps in a pitch are removed afterwards |

- **The same input always gives the same output.** There is no state between calls. Random
  decisions use `ctx.chance(start, pitch, seed)`, a number from 0 to 1 that is fixed for a note, so
  that playback, export and realizing agree. A `Seed` parameter gives other selections.
- **Nothing depends on the future.** Which notes start before a time must not depend on notes that
  start after it, nor on the end of a note that is still held. Notes can be delayed, but never moved
  to an earlier time. Only the *end* of a note can depend on anything.
- **The number of notes is bounded.** A held key can last for many bars.
- Allocation is allowed, since this is not the audio thread.

Helpers:

| Helper | Result |
|---|---|
| `note.shifted(semis)` | The note in another pitch, or `None` outside of the MIDI range |
| `note.scaled(x)` | The note with its velocity times `x`, from 1 to 127 |
| `ctx.key.degree(pitch, n)` | The pitch `n` scale steps higher |
| `ctx.key.contains(pitch)` | Whether a pitch is in the scale |
| `ctx.ticks(secs)` | Seconds as ticks |
| `RATES`, `rate(v)` | Choices for note values, and their length in ticks |

## A complete example

A transposer that also leaves out some notes, `src/midi/sparse_octave.rs`:

```rust
//! Sparse Octave Doubler: adds the octave to some of the notes.

use super::{Ctx, MidiInfo};
use crate::graph::View;
use crate::music::Note;
use crate::params::{Curve::*, Defs, Unit, p, pct};

const PARAMS: Defs = &[
    p("Octave", "Distance", -3.0, 3.0, 1.0, Int, Unit::None),
    pct("Octave", "Chance", 0.5),
    pct("Octave", "Velocity", 0.7),
];

pub static INFO: MidiInfo = MidiInfo {
    name: "Sparse Octave Doubler",
    params: PARAMS,
    presets: &[("Sparkle", &[]), ("Sub", &[("octave.distance", -1.0), ("octave.chance", 1.0)])],
    graphs: &[],
    apply,
};

fn apply(notes: &[Note], v: &View, ctx: &Ctx, out: &mut Vec<Note>) {
    let distance = v.get("octave.distance") as i32 * 12;
    for n in notes {
        out.push(n.clone());
        if ctx.chance(n.start, n.pitch, 0) < v.get("octave.chance") {
            out.extend(n.shifted(distance).map(|n| n.scaled(v.get("octave.velocity"))));
        }
    }
}
```

Registration in `src/midi/mod.rs`:

```rust
pub mod sparse_octave;

pub enum MidiKind { /* ... */ SparseOctave }

impl MidiKind {
    pub const ALL: [MidiKind; 13] = [/* ... */ MidiKind::SparseOctave];
    pub const GROUPS: &[(&str, &[MidiKind])] = &[/* ... */ ("Chords & pitch", &[/* ... */ MidiKind::SparseOctave])];
    pub fn info(self) -> &'static MidiInfo {
        match self { /* ... */ MidiKind::SparseOctave => &sparse_octave::INFO }
    }
}
```

`GROUPS` is the order of the menus, by function. Every device has to be in one group, which is tested.

Parameter tables, curves, ids and presets are described in
[Writing an instrument](INSTRUMENTS.md#2-write-the-file). Names follow the same rule: they state
what the effect is, such as **Step Arpeggiator** or **Note Echo**, and are fixed after a release.
The notes before and after the effect are drawn without any further code; `graphs` is only needed
for curves with handles, as in `velocity.rs`.

## Own notes

An effect can ignore its input and make notes of its own, such as the Bouncing Ball Sequencer in
`src/midi/bouncing_balls.rs`. They are made only inside of the clips of the track, whose starts and
ends are in `ctx.clips`. For live keys this list is empty, and the keys are passed on.

Results that take long to compute can be kept between calls, as long as the notes are the same
without that.

## Realizing

`midi::realize(track, count, ctx)` writes the result of the first `count` effects to the clips and
removes those that are on. Effects need no code for it.

- The pattern of a repeated clip is kept if all repeats have the same result. Otherwise the repeats
  are written out.
- Notes after the end of a clip, such as echoes, are placed in the next clip if they are inside of
  it. In a gap, the clip is made longer by whole bars.
- A note that is longer than its clip is cut at the end of the clip.

## Tests

`cargo test midi::conformance` runs these checks for every preset and for 30 random settings of
each effect. With `DEVICE=echo` in the environment, only effects with that text in the name are
tested.

| Test | Checks |
|---|---|
| `tables_are_valid` | Unique ids, valid ranges, presets and graphs refer to existing parameters |
| `output_is_bounded_and_repeatable` | Valid notes, the same result twice, no notes without input or clips, and a limit for held chords |
| `the_future_is_not_known` | A phrase that is played live gives the same notes as the finished phrase |
| `realizing_does_not_change_the_notes` | The clips sound the same after realizing, also with repeats and gaps |
