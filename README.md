# Snapich

Fast, lightweight screen capture for Windows, written in Rust. The whole program is
about 1 MB and uses no processor time while it waits.

Capture an area, a window or a whole screen, as a picture or as a video with sound and your webcam. Then edit the
picture or cut the video, without another program.

## Download

Get it from the [latest release](https://github.com/manvelmk/snapich/releases/latest). The setup file installs it without
administrator rights; the portable zip runs from any folder. The files are not code signed, so Windows may show a
warning the first time. `SHA256SUMS.txt` lets you check your download.

Built for Windows 11. It is written to work on Windows 10 too, but has not been tested there yet. Reports are welcome.

## Capturing

Press `Ctrl+Alt+S`, or right click the tray icon and choose Capture area or window. The screen freezes, and then:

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

Your webcam can be part of the video too: press `C` before recording, or use the switch on the bar. It appears in a
circle that you can drag anywhere in the recorded area. Drag its edge or turn the mouse wheel to resize it, and double
click it to see the whole picture of the camera. Snapich only uses the camera while you record or choose what to record.

If the computer or Snapich stops suddenly, the recording is saved at the next start.

## Editing

Click the notification that appears after a capture. You can also press `E` before you capture, double
click a picture in the library, or choose Edit last capture in the tray menu.

- Crop, rotate and flip.
- Add text, text bubbles, arrows, lines, boxes, ellipses, drawings, highlights, blur and numbers.
- Each of these is a layer. Click it to move, resize, turn, recolor, hide or delete it, also after saving.
- Turn a layer with the round blue handle. It turns around the red dot, which you can drag anywhere.
  Hold Shift for steps of 15 degrees.
- For a bubble, drag from what it should point at to where the bubble goes, and type.

Saving writes an ordinary picture, so what you blurred or cropped is not in the file you share. The original
and the layers are kept next to it, in the folder `Editable originals`. Delete that folder if you do not want
to keep them; your pictures stay as they are.

## Cutting videos

Click the notification that appears after a recording, or double click a video in the library.

- Drag the blue ends of the timeline to trim the video.
- Press `S` to cut at the red line, as often as you like. Click a piece and press Delete to remove it, or drag its ends.
  Two cuts and Delete take out what is between them.
- `Space` plays the result without the removed parts. The arrow keys move the red line by one picture, with Shift by a second.
- `I` and `O` move the start or end of a piece to the red line. Turn the mouse wheel to zoom into the timeline.
- `Ctrl+Z` undoes, and `Ctrl+S` saves the pieces as a new video. The original stays as it is.

## Library and settings

Captures are copied to the clipboard and saved in `Pictures\Snapich`. A capture of a window, or of a part
of it, is named after the window. Click the tray icon for the library, or right click it for the settings.

- **Library:** thumbnails of every capture, with search, edit, copy, rename and delete (to the Recycle Bin). Double click opens a capture in the editor, and a right click offers other apps.
- **Settings:** hotkeys, including one for full screen, the folder, PNG or JPEG, 30 or 60 frames per second, sound and webcam for video, and starting with Windows.

## Privacy

Snapich never connects to the internet. Captures stay in your folder as ordinary image and video files.

## Building

Build on Windows with `cargo build --release`, or from Linux with
`cargo build --release --target x86_64-pc-windows-gnu` and MinGW installed.
Run the tests with `cargo test`. `installer/package.sh` makes the installer and the portable zip.

## Contributors

- [@manvelmk](https://github.com/manvelmk): idea, product decisions and testing
- [Claude](https://github.com/claude), an AI by Anthropic: code and automated tests

Bug reports and ideas are welcome in the [issues](https://github.com/manvelmk/snapich/issues), above all from Windows 10.

## License

MIT. `THIRD-PARTY.txt` lists the components it is built with.
