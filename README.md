# Snapich

Fast, lightweight screen capture for Windows 10 and 11, written in Rust. Early beta.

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
for settings: hotkeys (including one for full screen), folder, and PNG or JPEG.

Build on Windows with `cargo build --release`, or from Linux with
`cargo build --release --target x86_64-pc-windows-gnu` and MinGW installed.
Run the tests with `cargo test`.
