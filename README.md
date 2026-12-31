# RASTER

Image effects on a live spectrogram. RASTER turns the incoming sound into a scrolling picture (time left to
right, pitch up the side, brightness = level), runs it through four image effects, and rebuilds the sound from
the edited picture.

A VST3 / CLAP / AU effect by SpaceKidLabs, written in Rust with nih-plug.

![RASTER](docs/raster-editor.png)

**Download for macOS:** [the latest release](https://github.com/SpacekidLabs/raster/releases/latest) (macOS 11 or later, Apple Silicon and
Intel). More on [spacekidlabs.com/tools/raster](https://spacekidlabs.com/tools/raster), with a
[manual](https://spacekidlabs.com/tools/raster/manual).

The window shows the same moment of the sound five times, left to right: first what goes in, then what each of
the four slots makes of it. **Ink** was already there, **pink** is what the slot added, **grey** is what it took
away. The pictures show the left channel; the sound is stereo.

- Each picture has handles that show what the effect does and turn its knobs (Mirror's line, Shear's slant, the
  length of a Mask).
- Below each picture: the slot's name (click for all 15 effects, each with a picture of what it does to the sound
  playing now), its on square, and bars for its two knobs and its Mix.
- Right: Mix all, Output, and what the limiter does. Left: Fast or Sharp.
- Double-click resets a control, Shift is fine, scroll nudges.
- Drag the corner to resize. A new RASTER opens at the size you last used.

## Effects

| Effect | First knob | Second knob |
|---|---|---|
| Blur | time smear (up to 3 s) | pitch smear (up to 24 st) |
| Sharpen | amount | radius |
| Edge | gain | direction (onsets ↔ partial outlines) |
| Shift | pitch ±24 st | Hz ±2000 (inharmonic) |
| Shear | slant (highs or lows arrive later) | curve |
| Rotate | angle ±45° | zoom |
| Mirror | pivot frequency | how much of the part below is mirrored too |
| Pixel Sort | threshold | longest run |
| Shuffle | block length | chance a band jumps to another moment |
| Posterize | steps | gate |
| Mask | loop length (1/4 … 4 bars) | filter ↔ add |
| Swirl | twist ±360° | centre pitch |
| Grow | dilate ↔ erode | shape (tall, round, wide) |
| Feedback | delay (1/16 … 1 bar) | repeats (up to 95%) |
| Datamosh | key length (1/16 … 2 bars) | strength |

**Mask** plays a painted stamp (frequency up, time across) in step with the song. Press *Paint* on its picture for
the canvas, start from a pattern (sweep, rise, gate, stripes, blocks), or load a picture: bright = open. On macOS
and Windows you can also drop a picture on the window. Stamps are saved with the project. Set to *add*, it paints its stamp as
sound, but only while something is playing.

**Feedback** sends its slot's output back into slot 1, so the slots before it edit every repeat again: Shift
before it makes echoes that climb, Blur echoes that wash out. Slots after it hear each repeat once.

**Datamosh** records the pitch motion at the start of each key and keeps pushing the sound after it with that
motion until the next key. The **Mosh** parameter (and the *Mosh* button on its picture) takes a fresh key on
demand.

## Presets

27 factory presets, starting with an empty Init, each levelled to sit close to the dry signal. The floppy saves
your own, with their stamps:

- macOS: `~/Library/Application Support/SpaceKidLabs/RASTER/Presets`
- Windows: `%APPDATA%\SpaceKidLabs\RASTER\Presets`
- Linux: `~/.local/share/SpaceKidLabs/RASTER/Presets`

A `*` after the name means the knobs have moved since it was loaded. The die sets a random effect chain.

## How the sound comes back

The phase of the input is never kept: every column gets a fresh phase from its magnitudes alone with real-time
Phase Gradient Heap Integration (Průša & Holighaus, 2017). That is what lets the picture be moved, turned and
sorted freely, and it gives RASTER its slightly spectral character even with every slot off.

- **Fast** uses a 1024-point picture (about 47 ms late at 48 kHz), **Sharp** a 2048-point one (about 92 ms). The
  delay is reported to the DAW, and the dry signal is delayed to match.
- The edited picture may not carry more than 6 dB more energy than the recent input.
- A look-ahead limiter keeps the output under −0.3 dBFS, whatever the slots do.

## Build

```sh
cargo xtask bundle raster --release && scripts/bundle-au.py   # VST3, CLAP and AU in target/bundled
cargo test --release
scripts/make-pkg.sh                                           # the macOS installer
```

`cargo run --release --features demo --bin raster-demo -- --backend dummy` opens the window as an app that plays
a test signal to itself (`RASTER_DEMO_DB=-30` plays it quieter).

`examples/speed_bench.rs` measures the CPU use of every effect and preset. `examples/fingerprint.rs` prints a hash
of the sound and the pictures for many cases, to check that a change leaves both exactly as they were.

## License

GPL-3.0-or-later. Third-party parts: see [THIRD_PARTY.md](THIRD_PARTY.md).
