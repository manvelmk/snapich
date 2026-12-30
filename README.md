# Snapich

Fast, lightweight screen capture for Windows, written in Rust. The whole program is
under 1 MB and uses no processor time while it waits.

Built for Windows 11. It is written to work on Windows 10 too, but has not been tested there yet.

Press `Ctrl+Alt+S` or click the tray icon. The screen freezes, and then:

| To capture | Do this |
|---|---|
| An area | Drag |
| A window | Click it |
| Part of a window | Hold Shift and drag; the selection stays inside the window |
| The screen the mouse is on | Press Enter, or click the desktop |
| All screens | Press Ctrl+A |
| Nothing | Press Esc or right click |

To record video, press `V` on that screen first, or choose Record video in the tray menu. A small
bar shows the time, with buttons to pause and stop; the capture hotkey and the tray icon stop too.
The bar is not in the recording. Videos are MP4 files (H.264) and cover at most one screen.

Recordings have the computer's sound. The microphone starts off: press `M` before recording, or use
the switches on the bar at any time. Snapich remembers both.
If the computer or Snapich stops suddenly, the recording is saved at the next start.

Captures are copied to the clipboard and saved in `Pictures\Snapich`. Right click the tray icon
for the library and settings.

- **Library:** thumbnails of every capture, with search, copy, rename and delete (to the Recycle Bin).
- **Settings:** hotkeys, including one for full screen, the folder, PNG or JPEG, 30 or 60 frames per second and sound for video, and starting with Windows.

Playback in the library and a webcam picture are planned.

## Privacy

Snapich never connects to the internet. Captures stay in your folder as ordinary image and video files.

## Building

Build on Windows with `cargo build --release`, or from Linux with
`cargo build --release --target x86_64-pc-windows-gnu` and MinGW installed.
Run the tests with `cargo test`. `installer/package.sh` makes the installer and the portable zip.

## License

MIT. `THIRD-PARTY.txt` lists the components it is built with.
