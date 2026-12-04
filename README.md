# Drumforge

An eight-voice **synthesized drum machine** for the desktop. Every sound is generated from oscillators, noise and filters (no samples). Audio runs on **Soniclaw**, the interface is built with **crug**.

![Drumforge](docs/drumforge.png)

## Features

- **8 pads, 8 synthesis models.** Each pad can be any of KICK, SNARE, CLAP, HAT, TOM, BELL, RIM or FM. They share eight macro knobs (Tune, Decay, two model-specific macros, Tone, Noise, Snap, Drive), and the captions change with the model. For example, a KICK shows *Sweep / Sweep time / Shape / Noise / Click* and an FM pad shows *Index / Ratio / Index decay / Noise / Sweep*.
- **16-step sequencer** clocked on the audio thread (sample-accurate) with per-step velocity, swing and tempo. Click a step to toggle it, drag to paint, and scroll over a lit step to change its velocity.
- **Per-pad mixer**: level, pan, reverb send, mute and solo. **Choke groups** let an open hat be cut off by a closed hat.
- **Bus effects**: drive and compressor (Soniclaw `AutomatedEffect`s) and an FDN reverb on a send.
- **One-shot export.** Save the selected hit, or all eight, as 48 kHz WAV files normalised to -0.3 dBFS. You can also **export a 4-bar loop** of the pattern through the full mix.
- **Kits.** 8 factory kits: Analog Classic, Tight House, Lo-Fi Dusty, Trap Boom, Industrial, Electro Zap, Minimal Clicks and Init. You can save your own kits to `~/.drumforge/kits/*.json`.
- **Waveform view** of the current hit, re-rendered as you turn the knobs. Click it to audition.
- **MIDI input** using the General MIDI drum map, on any channel:

  | Pad | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 |
  |---|---|---|---|---|---|---|---|---|
  | Note | 36 | 38 | 39 | 42 | 46 | 45 | 50 | 56 |

- **Keys**: `1`–`8` hit the pads and `Space` plays or stops.

## Layout

This project sits next to its dependencies:

```
projects/
├── Soniclaw/            audio framework
├── crug/                UI widgets
└── drum-synth-native/   this app
```

## Build and run

Soniclaw needs Rust 1.100 or newer.

```sh
cargo run --release
cargo run --release -- --kit "Tight House" --play   # start with a kit, playing
cargo run --release -- --list-devices               # audio outputs and MIDI ports
cargo run --release -- --device 1 --midi 0          # pick them by index
cargo run --release -- --render loop.wav --kit "Trap Boom" --bars 4   # offline, no audio device
cargo test --release
```

If no audio output can be opened, the app runs in **preview mode**. The engine keeps running, so the playhead, pad lights and meters still work, but you won't hear anything.

Other flags: `--no-audio`, `--pad N` (select a pad at start-up), and `--screenshot out.ppm` (save one frame and quit).

## Code map

| File | What |
|---|---|
| `src/dsp/voice.rs` | The drum voice: all eight models, TPT state-variable filters, envelopes, drive. Allocation-free |
| `src/dsp/kit.rs` | Pads (two voices each, for click-free re-triggers), sequencer clock, choke, mixer, reverb send |
| `src/dsp/mod.rs` | Engine graph: `Kit → Drive → Compressor → Master` |
| `src/dsp/shared.rs` | Lock-free pattern, playhead, pad levels and peaks shared between the UI and the audio thread |
| `src/params.rs` | Every control as a Soniclaw `Parameter`. Model list and per-model knob captions |
| `src/kits.rs` | Factory kits, plus saving and loading kits as JSON |
| `src/render.rs` | Offline rendering of hits and loops to WAV |
| `src/audio.rs` | Device output, MIDI input, preview-mode fallback |
| `src/ui/` | The crug interface |

### Adding a model

1. Add its name to `MODELS` and its five knob captions to `MODEL_LABELS` in `params.rs`.
2. Add a `match` arm in `DrumVoice::trigger` (filter set-up and envelope times) and in `DrumVoice::tick` (the per-sample sound).
3. Add the envelopes that keep it alive to the `tail` match at the end of `tick`.

The `every_model_sounds_ends_and_stays_bounded` test then checks that the new model makes a sound, stops, and stays within a sane level.
