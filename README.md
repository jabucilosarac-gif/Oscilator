# Oscilator

A small live music tool written in Rust. Six oscillator channels, each with its own rhythm and
instrument, play together, and you can change everything while they do.

![The Oscilator window](docs/screenshot.png)

## Features

- **Six channels** with on/off, solo and volume
- **Waveforms:** sine, square, saw, triangle, organ, bell and plucked string
- **18 synthesized instruments,** including guitar, bass, trumpet, violin, flute, organ,
  electric piano and drums
- **Stays in key:** notes snap to the key and scale you choose
- **Easy rhythms:** 16 steps per channel, ready-made patterns, evenly spread hits, swing and
  tap tempo
- **Held notes:** join neighbouring notes into one long tone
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
| 1 to 6 | Turn a channel on or off |
| Click an empty step | Add a note |
| Click a note | Choose its tone from a list, or join it to the next note |
| Drag a note up or down | Change its tone |
| Right-click a note | Remove it |
| Ctrl+click or Shift+click steps | Select several, to change them together |
| Esc | Clear the selection |

Open **Sound settings** under a channel to shape its attack, decay, sustain, release, tone,
vibrato and note length.

## Exporting

Click **Export WAV…**, tick the channels you want, set the number of bars and choose **Save as…**.
Files are 48 kHz, 16-bit mono. Songs can't be saved and reopened yet, so export anything you want
to keep.

## Development

Run the tests with `cargo test`. The code structure, design decisions and known issues are
described in [CLAUDE.md](CLAUDE.md).
