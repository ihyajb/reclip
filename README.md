<div align="center">

<img src="assets/windows/reclip.svg" width="96" alt="Reclip logo">

# Reclip

**Press F8 to keep the last 30 seconds of your game.**

A small, private clip recorder and editor for Windows 11.<br>
Free and open source. No account, no ads, no tracking.

[**Download**](https://github.com/ihyajb/reclip/releases/latest/download/Reclip-Setup.exe) · [What's new](https://github.com/ihyajb/reclip/releases/latest) · [Guide](docs/guide.md) · [Report a problem](https://github.com/ihyajb/reclip/issues/new/choose)

</div>

![The Reclip gallery with gameplay clips grouped by day](docs/gallery.png)

## Why Reclip

- **Lightweight.** An 8 MB download written in Rust. It sits in the tray with about 20 MB of memory when it isn't recording, and your graphics card does the video work when you play.
- **Private.** Reclip doesn't track anything you do, and your clips never leave your PC unless you share them. It only goes online to get updates from GitHub, and you can turn the daily check off.
- **Whole sessions too.** Press Alt+F8 to [record everything](docs/guide.md#full-recordings) and F8 to bookmark the good parts.
- **Automatic.** It recognizes [over 300 games](docs/games.md) and starts when you do. You can add any other game or window.
- **Only the sound you want.** Record the game, your mic and [apps like Discord](docs/guide.md#add-discord-music-or-another-app), each with its own volume.
- **Quick to share.** Trim the clip, fit it under 10 or 20 MB and paste it straight into a chat.

![The Reclip editor with a trimmed clip, timeline pictures and an audio waveform](docs/editor.png)

## Get started

1. [Download the setup](https://github.com/ihyajb/reclip/releases/latest/download/Reclip-Setup.exe) and run it. Reclip isn't code signed yet, so Windows may warn you.
2. Play a game and press **F8** when something good happens.
3. Open the clip, drag the handles to trim it and press **Ctrl+Shift+E**. Then paste it anywhere.

**Your mic is on by default.** Click it at the top of the window to turn it off.

Reclip needs 64-bit Windows 11. There's also a [portable ZIP](https://github.com/ihyajb/reclip/releases/latest/download/reclip-windows-x64.zip) that you don't have to install. For everything else, see the [guide](docs/guide.md) and [troubleshooting](docs/guide.md#limitations-and-troubleshooting).

## For developers

[Build and test Reclip](docs/testing.md#build-from-source-on-windows) · [Performance research](docs/research.md) · [MIT license](LICENSE) · [Third-party notices](packaging/THIRD-PARTY-NOTICES.txt)
