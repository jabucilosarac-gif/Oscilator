# Oscilator

A small live music tool in Rust: up to 16 oscillator channels, each with its own rhythm of 1 to 64 steps,
mixed together and editable while they play, plus a piano keyboard to play along.

The original request: an audio oscillator in Rust with sine, square, saw and triangle waveforms,
frequency control, easy rhythm, a console to play several at once, help with staying in key and
in time, a simple GUI, and live changes during playback.

This file is the project's memory. Claude Code loads it automatically, so work can continue on
another computer. **Update it whenever a feature, decision or known issue changes.**

## Where we left off

Read this first when continuing on another computer, and keep it current at the end of each session.
Last updated 2026-12-25.

- **Released:** v0.7.1 (four fixes, see History). Nothing on `master` is waiting for a release.
- **Waiting for the user:** how the sequencer sounds, above all the change from one part to the
  next, and changing repeats while it plays. Also moving swing during a sequence and changing the
  delay time while notes play, both fixed in v0.7.1.
- **Nothing is half done.** New requests come from the user; see also "Ideas for next".

To continue: `git clone https://github.com/jabucilosarac-gif/Oscilator.git`, or `git pull` in an
existing copy, before changing anything. Start Claude Code in that folder.

## Working agreements

- The user may write in Serbian. Reply in English, and keep the app, code and comments in English.
- Keep the GUI simple. Every setting must take effect live, during playback.
- Claude cannot hear the output. Check sound with tests, and ask the user to judge how it sounds.
- Don't run `cargo fmt`. The code is not in rustfmt's default style (there is no `rustfmt.toml`),
  so it would rewrite every file. Format by hand and keep lines within 100 characters.

## Setting up on a new computer

1. Install Rust from https://rustup.rs (last used: 1.100.1; the project uses edition 2024).
   On Windows, also install the Visual Studio C++ Build Tools.
2. Copy or clone this folder. `target/` is not needed; it is rebuilt.
3. Run the commands below.

| Command | What it does |
|---|---|
| `cargo run` | Start the app. Already optimized (`opt-level = 2` in the dev profile) |
| `cargo test` | Run all tests; takes under a second once compiled |
| `cargo test speed -- --ignored --nocapture` | Measure engine speed |
| `cargo test sound_card -- --ignored --nocapture` | Play and record a second on the real sound card |
| `cargo clippy --all-targets` | Linter; currently no warnings |

The app has only been run on Windows 11.

## Publishing a new version

Raise `version` in `Cargo.toml`, commit and push, then push a matching tag (`v0.2.0`) **on its own**.
`.github/workflows/release.yml` tests and builds the app on GitHub and publishes `Oscilator.exe`; it
takes about 6 minutes. The README link always points to the latest release. The first tag was pushed
together with the workflow file, and GitHub did not start a build until it was pushed again.

The GitHub CLI is installed (`C:\Program Files\GitHub CLI\gh.exe`, 2026-12-22) but not logged in.
Deleting old releases was considered at v0.5.0 and dropped; all releases stay.

## Code map

| File | Responsibility |
|---|---|
| `src/main.rs` | GUI (egui/eframe), keyboard shortcuts, export menu, GUI tests |
| `src/engine.rs` | `Song` (all settings, with the `Sequence`) and `Engine` (turns a song into samples) |
| `src/sound.rs` | Waveforms, `Sound` settings, instrument `PRESETS`, plucked string |
| `src/effects.rs` | `Effects` settings and `EffectChain`: distortion, wah, chorus, delay, reverb |
| `src/music.rs` | Notes, scales, evenly spread rhythms, random numbers |
| `src/audio.rs` | Sound card output (cpal) |
| `src/record.rs` | Live recording |
| `src/wav.rs` | WAV files and export |

How it fits together:

- The GUI owns a `Song` and copies it into `Shared.song` on every frame. The audio callback takes
  a copy with `try_lock`, so it never waits for the GUI. `Song` is `Copy`, so nothing is allocated.
- `Engine::set_song` returns early if nothing changed. Otherwise `apply_song` recalculates the
  frequencies and envelope rates, which keeps `next_sample` cheap.
- WAV export uses the same `Engine`, so a file sounds the same as live playback.
- A `Step` stores a pitch as scale degrees from the channel's base note, not as a fixed note.
  That is why changing the key or scale moves the whole song and keeps it in tune.

Common changes:

- **New instrument:** add a row to `PRESETS` in `sound.rs` and update the array length. The tuning
  and loudness test covers it automatically.
- **New scale:** add a row to `SCALES` in `music.rs` and update the array length.
- **New rhythm:** add a row to `RHYTHMS` in `main.rs` and update the array length.
- **New per-channel setting:** add it to `Channel` or `Sound` in the engine, then to the GUI.
- **New effect:** add its settings to `Effects` and a stage to `EffectChain::process` in
  `effects.rs`, a pedal in `pedals` in `main.rs`, and it to `each_effect` in the effects tests.

## Features

- Starts with 2 channels; "+ Add channel" and "Remove…" change that, from 1 to 16. Each has on/off,
  solo, volume, instrument and waveform. Keys: Space = play/stop, 1-9 = channels.
- Piano keyboard of 23 keys at the bottom: two octaves from C, without the top B, so it ends on
  A#. It has its own instrument, waveform, volume and sound settings. Played with the mouse or the
  keys A S D F G H J K L ; ' \ (white) and W E T Y U O P ] (black), Shift = an octave higher.
  Several at once, also while the rhythm is stopped. Octave buttons, "Hold notes", can be hidden.
- "Record" captures everything heard (rhythm, keyboard, live changes) until stopped, then asks where
  to save the WAV. An unsaved recording stays until it is saved or discarded.
- Waveforms: Sine, Square, Saw, Triangle, Organ, Bell, Pluck. 18 instrument presets,
  four of them drums.
- Base note by slider, +/- buttons or list. "Stay in key" snaps to one of 7 scales in any key.
- Steps: click an empty one to add a note, click a note for the tone list, drag to change pitch,
  right-click to remove. Ctrl+click, Shift+click or "Select all" selects several in one channel;
  picking a tone, dragging, joining or removing then applies to all of them (dragging moves only
  the steps that have a note). Esc deselects.
- Each channel has its own pattern length, "Steps", 1 to 64 (16 to begin with), in one row.
  A bar fits the window; longer patterns scroll sideways (scroll bar below, or Shift+mouse wheel).
- Rhythm presets (repeated every bar), evenly spread hits, swing, tap tempo, random melody.
- Held tones: "Join same notes", "Join with next note" on a step, or "Continuous tone".
- WAV export (48 kHz, 16-bit, mono) of the selected channels, 1-64 bars, last notes ring out.
  While a sequence is in use, it exports the whole sequence once instead of a number of bars.
- Optional sequencer in a window of its own ("Sequencer", left of "Effects"): up to 32 parts played
  in turn, each with any channels and 1-64 repeats. Parts can be moved and removed; none picked is
  a pause. It starts over at the end or stops. "Use the sequence" turns it off.
- Effects for each channel and for the keyboard, in a window of their own (the big "Effects"
  button at the top right): Distortion (Overdrive, Crunch, Fuzz, Bitcrusher), Wah (Auto or
  Touch), Chorus, Delay (in steps, so it follows the tempo) and Reverb (Freeverb-style).

## Decisions worth knowing

- **Recording copies what goes to the sound card,** at its sample rate. The audio thread writes into a
  ring buffer without locks, and a separate thread empties it, so a minimized window doesn't matter.
  Reconnecting audio ends the recording, because the sample rate may change.
- **Channels live in a fixed array** (`MAX_CHANNELS`, the first `count` in use), so `Song` stays
  `Copy`. Removing one shifts the rest; `Channel::id` lets voices, colors and open menus follow
  their channel.
- **The keyboard counts presses** (`Keyboard::strikes`) besides storing which keys are held, so a tap
  shorter than one audio block still sounds.
- **The keyboard plays exactly the key pressed,** even with "Stay in key"; green dots mark the notes
  in key. It is not part of the WAV export, but it is recorded.
- **Piano keys go by position, not letter,** so they work on QWERTZ and Cyrillic layouts. The labels
  are the English ones (Y and Z are swapped on QWERTZ).
- **Drum, Snare and HiHat waveforms have no buttons;** they are chosen as instruments, to keep the
  channel row short.
- **Plucked instruments, drums and Bell sounds fade even when held,** and are struck again at the
  start of their pattern. Otherwise a held one would go silent for good.
- **"Join same notes" does not join across the end of the pattern** unless all of its steps are the
  same note.
- **The engine counts steps since playing started** (`Engine::position`, never wrapped); a channel
  plays step `count % length`. A voice remembers that count, not the place in the pattern, so a
  one-step pattern is still struck on every step.
- **Steps past a channel's length keep their notes,** so shortening and lengthening it again brings
  them back. `Channel::steps` always holds `MAX_STEPS`; `STEPS` (16) is the length of a bar, used
  by WAV export, the rhythm presets and the step width in the GUI.
- **Only the rows of steps scroll sideways, all channels together** (`App::steps_scroll`), so a
  channel's controls stay in view and step 20 of one channel stays above step 20 of the next.
  Every row is padded to the width of the longest pattern, so they all scroll the same distance.
- **The scroll bar of the steps is egui's solid kind,** which takes up room below them. The default
  one floats over the content and covered the notes.
- **Changing rhythm, hits or melody clears joins,** so old joins don't reappear unexpectedly.
- **The tone filter never closes completely.** When it did, low electric piano notes drifted about
  6 cents flat.
- **Each channel has its own `EffectChain`,** after its voice; the keyboard has one for all its
  keys. Chains move with their channel like voices. With every effect off and silent, a chain passes
  the sound straight through: the output is exactly the same as without effects, and the engine
  is only 10-20% slower. Everything on, on all 16 channels, still runs about 10x real time.
- **Delay and reverb tails ring out when turned off;** only new sound stops going in. They stop
  working once input and output have been silent longer than their longest loop. A WAV export
  rings out for at most 10 seconds and then fades, because strong echoes last half a minute.
- **The sequencer is optional** (the user's wish): closed at the start, and without parts everything
  plays as before. The first part added turns it on. Closing the window doesn't turn it off, so its
  button stays lit while the sequence is in use.
- **A part refers to live channels, by `Channel::id`,** not to copies of them, so edits are heard in
  every part. Removing a channel takes it out of all parts, because its id is used again.
- **One repeat of a part is its longest pattern** (a bar if it has only continuous tones or nothing).
  Patterns start over with each part, but not with each repeat, so shorter ones still drift.
- **The engine moves from part to part itself** (`Engine::next_part`), so the timing is exact. It
  can't stop playback, which the GUI owns: it falls silent and sets `Shared.finished`.
- **More swing never moves playback out of the current part** (`Engine::step`). It can lead
  back into the step before, which belongs to the previous part if this one starts on an odd step.
- **The delay forgets its stored sound once its echoes are over,** so that a longer time set later
  doesn't reach back to it.
- **The effects and sequencer windows are separate native windows** (`own_window`, an egui "immediate
  viewport"). In the tests, which have no windows, egui draws them inside the main one instead.
- **GUI tests run without a window** (see `Gui` in `main.rs`) and find things by visible text.
  Sending clicks to the real window was unreliable, because the user's mouse interferes.

## Known issues and limits

- `cargo build --release` failed on the first computer (2026-12-21) with "Access is denied": the
  `cpal` build script's `.exe` vanished right after it was built. The antivirus on that
  computer is the suspected cause, not confirmed. Not retried since; releases are
  built on GitHub instead. Don't try to get
  around the antivirus; the user or their administrator has to allow it. `cargo run` works.
- The published `.exe` is not signed, so Windows may warn about an unknown publisher.
- A removed channel cannot be brought back.
- Shortening a pattern in the middle of a joined note makes its new last step join to the first
  one, if that has a note. "Separate" undoes it.
- A recording is kept in memory (about 6 MB a minute) and is lost if the app closes before saving.
- Songs cannot be saved or loaded; everything is lost when the app closes.
- A sequence is exported only if it takes at most an hour.
- Closing the effects or sequencer window (its X, or its button again) has no automatic test, and
  neither does how they look as separate windows.
- The file name window has no automatic test. Opening and cancelling it was checked by hand
  (2026-12-21); saving through it was not.

## History

All on 2026-12-21:

1. **First version:** engine, 4 waveforms, 6 channels, 16 steps, scales, rhythms, live GUI
   (in Serbian).
2. **Instruments and export:** everything translated to English, tone lists, 14 presets, sound
   settings, Organ/Bell/Pluck waveforms, WAV export.
3. **Held tones and channel export:** joining notes, choosing which channels go into the WAV.
4. **Review:** fixed held-down keys toggling repeatedly; made the engine faster (from about 105x to
   140-200x real time with all channels sounding) with the same sound; removed duplicate code and
   linter warnings; wrote this file.
5. **Published** on GitHub; added `README.md` (for visitors; keep it in step with the features)
   and release v0.1.0.
6. **Drums and selecting several steps** (release v0.2.0). Channel 4 now starts as a kick drum.
7. **Adding and removing channels, the piano keyboard, and live recording**
   (release v0.3.0).
8. **Second review:** silent voices are skipped (two channels: from 141x to about 315x real time) and a
   change recalculates only the channels it affects (a key press: from 12 to 1 microsecond). The very
   first note no longer fades in, which made the first hit of every export slightly soft. Otherwise
   the sound is the same: compared over a minute of random changes.

On 2026-12-22:

9. **Piano keys and a tidy-up** (release v0.4.0): `;` `'` `]` `\` play E, F, F# and G of the
   upper octave, and the piano lost its top key (B), so it ends on A#. Switching a held tone to a
   plucked instrument or a drum now strikes it at once (it used to be silent until the next bar).
   Long lines shortened.
10. **Effects** (release v0.5.0): distortion, wah, chorus, delay and reverb for each channel and
    the keyboard, in a window of their own.
11. **Pattern length for each channel** (release v0.6.0): 1 to 64 steps, in one row that
    scrolls sideways.

On 2026-12-23:

12. **Scroll bar below the notes** (release v0.6.0) and a third review: changing a selection
    now reaches past step 16 (it silently skipped the rest), slow scrolling isn't lost, the outline
    of a selected first step isn't cut off, and the `'` piano key no longer says "Quote".
    New README screenshot.
13. **Optional sequencer** (release v0.7.0): parts with their own channels and number of repeats, in a
    window of their own.

On 2026-12-25:

14. **Fixes from an outside review** (release v0.7.1): raising swing during a sequence could
    crash the sound or skip a part; a longer delay could bring back old sound; dragging a selection
    changed its empty steps unseen; a recording too long for a WAV file (4 GB) now gives an error.

## Ideas for next

Suggestions, not requested by the user yet:

- Save and load songs.
- Record the keyboard into a channel's steps.
- One WAV file per channel in a single export.
