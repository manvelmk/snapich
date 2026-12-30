# Snapich

Fast, lightweight screen capture for Windows, written in Rust. Early prototype.

- `Ctrl+Alt+S` or a click on the tray icon freezes the screen. Drag to select an area.
- The area is copied to the clipboard and saved as a PNG in `Pictures\Snapich`.
- `Esc` or a right click cancels.
- Right click the tray icon for the captures folder, a speed report, and Quit.

Build on Windows with `cargo build --release`, or from Linux with
`cargo build --release --target x86_64-pc-windows-gnu` and MinGW installed.
Run the tests with `cargo test`.
