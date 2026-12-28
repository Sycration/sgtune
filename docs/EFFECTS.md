# Writing an effect

Effects are built like [instruments](INSTRUMENTS.md): one Rust file in `src/fx/` plus one entry in
the list of kinds. The device chain, the picker, the editor, the graphs, presets, song files and
the conformance tests all use the static description in that file.

The reference for each item is the rustdoc in [`src/fx/mod.rs`](../src/fx/mod.rs).

## Signal flow

```
 track:  instrument → effect → effect → … ─┬→ strip ─┬→ output ─▶ master or bus
                                           │         └→ sends ──▶ buses
                                           └→ keys of other effects

 bus:    + → effect → … ─┬→ strip ──▶ output, sends
                         └→ keys of other effects

 master: + → effect → … → level → limiter (fixed)
```

Buses are described in [`src/routing.rs`](../src/routing.rs). An effect on a bus that only receives
sends has its `Mix` at 100%, which is set by the app. The limiter is not in the effect list; it
is always last, so the output cannot clip.

## The contract of `Effect`

| Method | Called | Must hold |
|---|---|---|
| `set_params(v, jump)` | Once before the first block with `jump = true`, then after any edit of the song | One in-range value per table entry. Cheap, and without a break in the sound |
| `process(l, r, ctx)` | For each block of 1 to 64 frames | The signal is changed in place. `ctx` has the tempo and the key input |
| `reset()` | After a bypass | All signal memory is cleared, parameters are kept |

All methods are called on the audio thread, so the real-time rules for instruments apply: no
allocation, locks, system calls, panics or unbounded loops. `reset` can overwrite buffers.

- Silence at the input leads to silence at the output, after the tail.
- The dry signal must not be delayed, since latency is not compensated.
- Bypass is done by the engine with a crossfade of 10 ms. It needs no parameter.
- A dry/wet balance is a parameter with the name `Mix`. At 0 the signal is unchanged.

## Key inputs

An effect with `keyed: true` can be controlled by other tracks and buses, as in sidechain
compression. The control signal, the sum of all that are connected, is read with `ctx.key(i, own)`, where `i` is the frame within the
block and `own` is the input at that frame, which is returned while nothing is connected:

```rust
for (i, (l, r)) in l[at..at + n].iter_mut().zip(&mut r[at..at + n]).enumerate() {
    let key = ctx.key(at + i, (*l, *r));
    let level = key.0.abs().max(key.1.abs());
    // …
}
```

The control signal can be filtered before its level is measured, with `Low Cut` and `High Cut`, as in
the compressor and the limiter. `fx::detector` has the parameters, which are placed at the end of
the table, and the filter. The graph is `graphs::detector::GRAPH`:

```rust
self.detector.set(v[6], v[7]);
// for each frame:
let level = self.detector.level(ctx.key(at + i, (*l, *r)));
```

The rest is done by the app: the button in the device chain, the column in the routing pane, the
order of processing and the song file. The use of the key has to match `keyed`, which is tested.

## Long computations

What takes longer than a block is not done on the audio thread. In
[`src/fx/room_reverb.rs`](../src/fx/room_reverb.rs), the impulse responses of the room are computed

- in `set_params` with `jump = true`, which is called on the UI thread, so an export has the right
  room from the first sample;
- on a thread of the instance after later changes. The settings, the results and the old buffers
  are passed through lock-free queues, and the thread ends when the instance is dropped.

## Displays

The Oscilloscope / Vectorscope and the Spectrum Analyzer do not change the signal. They are drawn in
[`src/ui/scope.rs`](../src/ui/scope.rs) and [`src/ui/spectrum.rs`](../src/ui/spectrum.rs) with the
samples at their place in the chain, which are recorded by the engine while the effect is shown.

## Activity and meters

As for instruments, the optional method `live` reports values for
[lines in the graphs](INSTRUMENTS.md#activity-in-graphs).

A graph of the output over the input can be filled where the effect is active. `rest` is the curve
of an unchanged signal, and `span` the part of the horizontal axis that is filled:

```rust
.act(|v, x| rest(v, x), |v, live| Some((0.0, 1.0 - live.key() / LOW)))
```

`live.input()` is the level at the input in dB, `live.side()` that of the key input if one is
connected, and `live.key()` the one of both by which the effect is controlled.

With `reductions` above 0 in `FxInfo`, meters for the input, the key input, the output and the gain
reduction are shown. The first `reductions` values of the report are the present reductions in dB,
one per band, as positive numbers. The levels are measured by the engine. A graph of the last seconds
is shown in place of the pictures of the sound.

## A complete example

A tremolo, `src/fx/tremolo.rs`:

```rust
//! Sine Tremolo: periodic level changes.

use super::{Control, Ctx, Effect, FxInfo};
use crate::dsp::sin1;
use crate::params::{Curve::*, Defs, Unit, p, pct};

const PARAMS: Defs = &[
    p("Tremolo", "Rate", 0.1, 20.0, 5.0, Exp, Unit::Hz),
    pct("Tremolo", "Depth", 0.5),
];

pub static INFO: FxInfo = FxInfo {
    name: "Sine Tremolo",
    keyed: false,
    reductions: 0,
    params: PARAMS,
    presets: &[("Slow", &[("tremolo.rate", 2.0)]), ("Fast", &[("tremolo.rate", 9.0)])],
    graphs: &[],
    make: |sr| Box::new(Tremolo { sr, ctl: Control::new(PARAMS), phase: 0.0 }),
};

struct Tremolo {
    sr: f32,
    ctl: Control,
    phase: f32,
}

impl Effect for Tremolo {
    fn set_params(&mut self, v: &[f32], jump: bool) {
        self.ctl.par.set(v, jump);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], _: &Ctx) {
        let mut at = 0;
        while at < l.len() {
            // `advance` updates the smoothed parameters every 16 frames, whatever the block
            // length is, and returns how many frames the values are valid for.
            let n = self.ctl.advance(l.len() - at);
            let v = &self.ctl.par.now;
            for (l, r) in l[at..at + n].iter_mut().zip(&mut r[at..at + n]) {
                self.phase = (self.phase + v[0] / self.sr).fract();
                let gain = 1.0 - v[1] * (0.5 + 0.5 * sin1(self.phase));
                *l *= gain;
                *r *= gain;
            }
            at += n;
        }
    }

    fn reset(&mut self) {
        self.phase = 0.0;
    }
}
```

Registration in `src/fx/mod.rs`:

```rust
pub mod tremolo;

pub enum FxKind { /* ... */ Tremolo }

impl FxKind {
    pub const ALL: [FxKind; 8] = [/* ... */ FxKind::Tremolo];
    pub const GROUPS: &[(&str, &[FxKind])] = &[/* ... */ ("Modulation", &[/* ... */ FxKind::Tremolo])];
    pub fn info(self) -> &'static FxInfo {
        match self { /* ... */ FxKind::Tremolo => &tremolo::INFO }
    }
}
```

`GROUPS` is the order of the menus, by function. Every device has to be in one group, which is tested.

Parameter tables, curves, ids and presets are described in
[Writing an instrument](INSTRUMENTS.md#2-write-the-file). Names follow the same rule: they state
what the effect is, such as **Ping-Pong Delay** or **3-Band EQ**, and are fixed after a release.

## Tests

`cargo test fx::conformance` runs these checks for every effect and preset. With
`DEVICE=reverb` in the environment, only effects with that text in the name are tested.

| Test | Checks |
|---|---|
| `tables_are_valid` | Unique ids, valid ranges, presets and graphs refer to existing parameters |
| `silence_stays_silent` | No output without input |
| `level_is_sane_and_tails_end` | Output level at a usual input, and silence within 30 seconds |
| `extreme_values_stay_finite` | All parameters at both ends of their ranges |
| `block_size_has_no_effect` | Blocks of 64 and of 7 frames give the same result |
| `mix_at_zero_is_transparent` | Only for effects with `Mix` |
| `reset_ends_the_tail` | Nothing is left after `reset` |
