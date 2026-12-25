# Writing an effect

Effects are built like [instruments](INSTRUMENTS.md): one Rust file in `src/fx/` plus one entry in
the list of kinds. The device chain, the picker, the editor, the graphs, presets, song files and
the conformance tests all use the static description in that file.

The reference for each item is the rustdoc in [`src/fx/mod.rs`](../src/fx/mod.rs).

## Signal flow

```
 track 1:  instrument → effect → effect → … → strip ─┬──────────────▶ + → effect → … → level → limiter
 track 2:  instrument → effect → …          → strip ─┤                ▲   (master chain)       (fixed)
                                                     └ amounts → delay → reverb
                                                                   (sends)
```

The two sends are ordinary effects with `Mix` at 100%. The limiter is not in the effect list; it
is always last, so the output cannot clip.

## The contract of `Effect`

| Method | Called | Must hold |
|---|---|---|
| `set_params(v, jump)` | Once before the first block with `jump = true`, then after any edit of the song | One in-range value per table entry. Cheap, and without a break in the sound |
| `process(l, r, ctx)` | For each block of 1 to 64 frames | The signal is changed in place. `ctx` has the tempo |
| `reset()` | After a bypass | All signal memory is cleared, parameters are kept |

All methods are called on the audio thread, so the real-time rules for instruments apply: no
allocation, locks, system calls, panics or unbounded loops. `reset` can overwrite buffers.

- Silence at the input leads to silence at the output, after the tail.
- The dry signal must not be delayed, since latency is not compensated.
- Bypass is done by the engine with a crossfade of 10 ms. It needs no parameter.
- A dry/wet balance is a parameter with the name `Mix`. At 0 the signal is unchanged.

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
    about: "pulsing level",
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
    pub fn info(self) -> &'static FxInfo {
        match self { /* ... */ FxKind::Tremolo => &tremolo::INFO }
    }
}
```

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
