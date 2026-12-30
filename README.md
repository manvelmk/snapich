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

Captures are copied to the clipboard and saved in `Pictures\Snapich`. Right click the tray icon
for the library and settings.

- **Library:** thumbnails of every capture, with search, copy, rename and delete (to the Recycle Bin).
- **Settings:** hotkeys, including one for full screen, the folder, PNG or JPEG, and starting with Windows.

Video, audio and webcam recording are planned.

## Privacy

Snapich never connects to the internet. Captures stay in your folder as ordinary image files.

## Building

Build on Windows with `cargo build --release`, or from Linux with
`cargo build --release --target x86_64-pc-windows-gnu` and MinGW installed.
Run the tests with `cargo test`. `installer/package.sh` makes the installer and the portable zip.

## License

MIT. `THIRD-PARTY.txt` lists the components it is built with.
