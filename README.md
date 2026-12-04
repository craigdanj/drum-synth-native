# Drumforge

An eight-pad **synthesized drum machine and groovebox** for the desktop. Audio runs on **Soniclaw** and the interface is built with **crug**. Every sound is generated from oscillators, noise and filters, and you can add your own samples underneath.

![Pattern page](docs/drumforge.png)

## Sound design

Each pad is built from up to three sources and then shaped by a processing chain.

- **Two synthesis layers (A and B).** Each layer can be any of KICK, SNARE, CLAP, HAT, TOM, BELL, RIM or FM. Each has eight macro knobs whose captions change with the model, plus its own level. Layer B starts silent; raise its level to stack, say, a clap on a snare or a click on an 808.
- **Sample layer.** Load a WAV file onto a pad. It plays underneath the synth layers and goes through the same envelopes and inserts. Its tune knob and pitch locks transpose it.
- **Envelopes.** An **amp envelope** (attack, decay, sustain, release) shapes the whole pad, and a **pitch envelope** sweeps all the layers by up to ±48 semitones. You edit both by dragging the curves.
- **Filter.** High-pass and low-pass with resonance. Drag either side of the curve.
- **Crush.** Bit depth and sample-rate reduction.
- **Velocity → tone.** Harder hits get brighter, not just louder.
- **Inserts.** Each pad has a three-band EQ (drag the points), a transient shaper (attack and sustain) and distortion (soft, hard or fold).
- **Sound tools.** RANDOMISE rolls a new sound for the model. VARY nudges every knob a little. EXPORT WAV saves the hit as a one-shot.
- **Sound library.** SAVE SOUND stores a pad's sound in `~/.drumforge/sounds/`. LIBRARY lets you browse your sounds plus all 56 factory pad sounds and load any of them onto any pad.

## Sequencing

- **Four patterns (A–D)**, each 1–32 steps long, with a page switch for steps 17–32. A pattern you pick while playing takes over at the end of the bar.
- **Song mode.** Patterns play in a chain of up to 16 entries. Click a slot to change its pattern and right-click to remove it.
- **Copy and paste** whole patterns or single tracks.
- **Per-track length.** Each track can have its own length, which gives you polyrhythms (try a 12-step hat against a 16-step kick).
- **Step length.** Choose 1/16, 1/16T, 1/8 or 1/32. Swing works at every step length.
- **Edit modes** on the grid:
  - **VELOCITY.** Click toggles a step, dragging paints steps, and scrolling sets velocity. A dot marks a step that has extra settings.
  - **CHANCE.** Click to cycle 75/50/25 %, FILL and !FILL; scroll to fine-tune the percentage. FILL steps play only while FILL is held, and !FILL steps play only when it isn't.
  - **RATCHET.** 1–4 hits per step.
  - **PITCH / DECAY / CUTOFF / LEVEL.** Per-step locks: scroll over a step to lock a value on it, and click to clear the lock.
- **Live record.** Arm REC, play pads (on screen, keys 1–8 or MIDI) while the sequencer runs, and the hits are quantised into the pattern. The R chips choose which pads record.

## Mixer and effects

- **Channel strips** for each pad: level (up to +6 dB), pan, mute, solo, record arm, send A and send B, and stereo meters.
- **Send A: reverb** (FDN).
- **Send B: delay.** It is synced to the tempo (1/32 to 1/4 dotted) and has feedback, a tone filter and ping-pong.
- **Sidechain.** Pick a source pad (usually the kick), and the pads marked "ducked" dip on each of its hits. You set the amount and release, and a meter shows the gain reduction.
- **Bus.** Drive and compressor, then the master level.

## Workflow

- **Undo and redo** for everything (Ctrl/Cmd+Z, Ctrl/Cmd+Shift+Z): knobs, steps, live recording, kit loads.
- **Kit morph.** Pick another kit and slide between the two. Every sound, mixer and effect setting blends; switches flip at the halfway point. Patterns stay as they are.
- **Kits.** 8 factory kits come with patterns A/B and a chain. Saved kits keep the patterns, the chain and the paths of loaded samples (`~/.drumforge/kits/`). Kits from the first version still load.
- **MIDI.**
  - **Input.** The pads answer the General MIDI drum notes 36 38 39 42 46 45 50 56 on any channel.
  - **MIDI learn.** Right-click any knob, choose *MIDI learn* and move a control on your device. Mappings are saved.
  - **Clock sync.** Optionally follow incoming MIDI clock for tempo, start and stop.
  - **Output.** The sequencer's hits are sent on channel 10, so Drumforge can drive other gear.
- **Export** (EXPORT button):
  - a loop through the full mix, as a stereo WAV
  - **stems**, one WAV per pad
  - a **MIDI file** (GM drums, with ratchets and swing)
  - all eight hits as one-shots
  
  Exports cover the current pattern, or the chain in song mode.
- **Keys:** `1`–`8` pads · `Space` play/stop · `R` record · hold `F` fill · `Tab` switches between the pattern and mixer pages.

![Mixer page](docs/mixer.png)

## CLAP plugin

`plugin/` builds Drumforge as a **CLAP instrument** with the same engine and interface. Its differences from the desktop app:

- **Transport.** While the host plays, the sequencer follows the host's tempo and song position, including jumps and loops. When the host is stopped, the editor's play button previews patterns at the kit's own tempo.
- **Notes and MIDI.** Host notes (GM drum map) hit the pads. MIDI CCs drive knobs mapped with MIDI learn.
- **Automation.** All 470 parameters can be automated and have readable names ("Pad 1 Layer A Tune", "Delay Feedback").
- **Saved state.** The project saves the whole kit: sounds, mixer, effects, patterns A–D, the chain, pad names and sample paths.
- **No device settings.** Audio and MIDI ports belong to the host, and the plugin has no MIDI output. The settings window offers interface sizes instead.

```sh
./plugin/bundle.sh                 # build + install (~/Library/Audio/Plug-Ins/CLAP or ~/.clap)
cargo test --release -p drumforge-clap                         # drives the plugin through the CLAP ABI
cargo run --release -p drumforge-clap --example host_check -- --gui shot.png   # + opens the editor (X11)
```

![The editor inside a CLAP host](docs/plugin.png)

## Layout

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
cargo run --release -- --render loop.wav --kit "Trap Boom" --bars 4 --song   # offline, no audio device
cargo run --release -- --render beat.mid --kit "Trap Boom" --bars 4         # MIDI file
cargo test --release
```

If no audio output can be opened, the app runs in **preview mode**. The engine keeps running, so the playhead, pad lights and meters still work, but you won't hear anything.

Other flags: `--no-audio`, `--pad N`, `--view mixer|layer-b|env|filter|sample|inserts|chance|ratchet|locks`, and `--screenshot out.ppm`.

## Code map

| File | What |
|---|---|
| `src/dsp/voice.rs` | One synthesis layer: the eight models, state-variable filters, envelopes and drive |
| `src/dsp/pad.rs` | A pad: two layers, the sample, amp and pitch envelopes and per-step locks, then the insert chain (filter, crush, distortion, EQ, transient shaper) |
| `src/dsp/kit.rs` | Audio thread: the sequencer (patterns, chain, conditions, ratchets, locks, live record), choke, sidechain, mixer, sends, MIDI out, MIDI learn |
| `src/dsp/delay.rs` | Tempo-synced ping-pong delay |
| `src/dsp/shared.rs` | Lock-free patterns (packed 64-bit steps), the chain, telemetry, sample slots and CC mappings |
| `src/dsp/mod.rs` | Engine graph: `Kit → Drive → Compressor → Master` |
| `src/params.rs` | Every control as a Soniclaw `Parameter` |
| `src/kits.rs` | Kits, the sound library, factory content and loading of version-1 kits |
| `src/render.rs` | Offline hits, loops and stems to WAV, and patterns to MIDI files |
| `src/audio.rs` | Device output, MIDI in (with clock), MIDI out, preview fallback |
| `src/ui/` | The crug interface: `voice.rs`, `seq.rs`, `mixer.rs`, `controls.rs` (MIDI-learnable knobs) and `settings.rs`. A small `Host` trait lets the same interface run in the app (`standalone.rs`) and in the plugin |
| `plugin/` | The CLAP plugin: `lib.rs` (the ABI: params, state, ports, processing), `gui.rs` (the editor in the host's window), `editor/` (egui-on-baseview glue, ported from egui-baseview) and `examples/host_check.rs` (a test host) |

The audio thread never allocates, locks or frees. Samples swap through a `try_lock`, and replaced samples are kept alive on the UI side so a hit that is still playing never frees memory.

### Adding a model

1. Add its name to `MODELS` and its five knob captions to `MODEL_LABELS` in `params.rs`.
2. Add a `match` arm in `DrumVoice::trigger` (filter set-up and envelope times) and in `DrumVoice::tick` (the per-sample sound).
3. Add the envelopes that keep it alive to the `tail` match at the end of `tick`.

The `every_model_sounds_ends_and_stays_bounded` test checks that the new model makes a sound, stops, and stays within a sane level.
