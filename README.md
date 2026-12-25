# WSS (Windows Screen Recorder)

Free screen recorder, live streamer and audio recorder for Windows, styled like Windows 11 Settings. The look comes from WGL.

## What it does

- **Record** a screen, part of one, or a window, with a live preview, pause, and up to 120 fps. The graphics card does the encoding (NVIDIA, AMD or Intel); without one that can, the processor does.
- **Stream** to Twitch, YouTube, Facebook and any other RTMP service (such as Kick), several at once, while recording too. Switch the screen or window while live, hide everything from viewers with one shortcut, and reconnect by itself after a drop.
- **Webcam and image** in a corner of recordings and streams.
- **Sound** from the PC and the microphone, each with its own device, volume, mute and level meter. Both are mixed, and also kept as tracks of their own to edit apart. Steady microphone noise can be taken out.
- **Audio recorder** for sound alone, as WAV, FLAC or MP3.
- **Instant replay** saves the last 15 seconds to 10 minutes.
- **Recordings** to play, trim without losing quality, rename, find or delete (to the Recycle Bin).
- **Shortcuts** that work inside games: Ctrl + Alt + R starts and stops, E pauses, S saves a replay, M mutes the microphone, H hides the stream from viewers. All can be changed.
- A crash or power cut costs about the last second: WSS finishes the recording the next time it opens.

## Good to know

- Needs 64-bit Windows 11, or a recent Windows 10, and [FFmpeg](https://ffmpeg.org) 8 or later: `winget install Gyan.FFmpeg.Essentials`. An `ffmpeg.exe` and `ffprobe.exe` beside `wss.exe` are used first.
- Stream keys are kept in Windows Credential Manager, not in a file. While you're live, other programs running as you can read the key from FFmpeg's command line.
- It has no scenes to switch between, stream chat, plugins, or separate sound per app.
- Settings and logs are in `%LOCALAPPDATA%\WSS`. Unfinished recordings are in `.wss-unfinished` in the recordings folder.

## Building

Needs [Rust](https://rustup.rs) and [Node.js](https://nodejs.org).

```powershell
npm install
npx tauri build
```

Tests: `npm test`, and `cargo test` in `src-tauri`. `cargo test --test real -- --ignored` also records this PC's real screen and sound for a few minutes.

## Licence

GPL-3.0-or-later, see [LICENSE](LICENSE).
