# Oscilator

A small live music tool written in Rust. Oscillator channels, each with its own rhythm and
instrument, play together, and you can change everything while they do.

![The Oscilator window](docs/screenshot.png)

## Features

- **Up to 16 channels** with on/off, solo and volume; add and remove them as you go
- **Two-octave piano keyboard** with its own instrument, played with the mouse or the computer keys
- **Waveforms:** sine, square, saw, triangle, organ, bell and plucked string
- **18 synthesized instruments,** including guitar, bass, trumpet, violin, flute, organ,
  electric piano and drums
- **Stays in key:** notes snap to the key and scale you choose
- **Easy rhythms:** ready-made patterns, evenly spread hits, swing and tap tempo
- **Any pattern length:** each channel repeats its own number of steps, from 1 to 64; channels
  of different lengths drift against each other and meet again. Long patterns scroll sideways,
  all channels together, with a scroll bar below the notes
- **Optional sequencer:** play channels one after another, each part with its own number of
  repeats
- **Held notes:** join neighbouring notes into one long tone
- **Effects for each channel and the keyboard:** distortion (overdrive, crunch, fuzz,
  bitcrusher), wah, chorus, delay in time with the tempo, and reverb
- **Live recording** of everything you play and change, saved as WAV
- **WAV export** of the channels you select

## Download

**[Download Oscilator.exe](https://github.com/jabucilosarac-gif/Oscilator/releases/latest/download/Oscilator.exe)**
for 64-bit Windows, and run it. There is nothing to install.

Windows may warn about an unknown publisher, because the file isn't signed. All versions are on the
[releases page](https://github.com/jabucilosarac-gif/Oscilator/releases).

## Building it yourself

You need [Rust](https://rustup.rs). On Windows, also install the Visual Studio C++ Build Tools.

```
git clone https://github.com/jabucilosarac-gif/Oscilator.git
cd Oscilator
cargo run
```

The first build takes a few minutes. The app has only been tested on Windows 11.

## Controls

| Action | Result |
|---|---|
| Space | Play or stop |
| 1 to 9 | Turn a channel on or off |
| A S D F G H J K L ; ' \ | Play the white piano keys |
| W E T Y U O P ] | Play the black piano keys |
| Shift with those keys | Play an octave higher |
| Click an empty step | Add a note |
| Click a note | Choose its tone from a list, or join it to the next note |
| Drag a note up or down | Change its tone |
| Right-click a note | Remove it |
| Ctrl+click or Shift+click steps | Select several, to change them together |
| Shift+mouse wheel, or the bar below the steps | Scroll through a long pattern |
| Esc | Clear the selection |

Open **Sound settings** under a channel to shape its attack, decay, sustain, release, tone,
vibrato and note length.

## Effects

Click **Effects** at the top right to open the effects window. Pick a channel or the piano keyboard
at the top, then turn effects on with their buttons. Each channel has its own settings. The sound
goes through them from left to right: distortion, wah, chorus, delay and reverb. When you turn off
the delay or reverb, their echoes ring out instead of stopping at once. Effects are included in
recordings and exports.

## Sequencer

The sequencer is optional: until you use it, all channels play together. Click **Sequencer** at the
top right, then **+ Add part** for each part of your song. In every part, click the channels that
play in it and set how many times it repeats; one repeat is as long as the longest pattern in the
part. A part without channels is a pause.

Parts play from top to bottom, then start over, or stop if you untick **Start over at the end**.
They use the channels as they are, so any change to a channel is heard in all of its parts. Untick
**Use the sequence** to hear all channels together again. While the sequence is in use, WAV export
writes all of it, once.

## Recording

Click **Record**, play, and click **Stop recording** to save the result. The recording contains
everything you hear: the rhythm, the piano keyboard and every change you make along the way. It is
lost if you close the app before saving it.

## Exporting

Click **Export WAV…**, tick the channels you want, set the number of bars and choose **Save as…**.
Notes played on the piano keyboard are not included; use **Record** for those.
Echoes ring out at the end for up to 10 seconds. Files are 48 kHz, 16-bit mono. Songs can't be
saved and reopened yet, so export anything you want to keep.

## Development

Run the tests with `cargo test`. The code structure, design decisions and known issues are
described in [CLAUDE.md](CLAUDE.md).
