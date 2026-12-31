"""Looks for the test camera in one picture of a video: webcam.py file seconds on|off left top width height"""
import re, subprocess, sys
import imageio_ffmpeg

file, at, want = sys.argv[1], float(sys.argv[2]), sys.argv[3]
left, top, w, h = map(int, sys.argv[4:8])
ffmpeg = imageio_ffmpeg.get_ffmpeg_exe()
info = subprocess.run([ffmpeg, "-hide_banner", "-i", file], capture_output=True, text=True, errors="replace").stderr
length = float(re.search(r"Duration: 00:00:([\d.]+)", info)[1])
wide, high = map(int, re.search(r"Video:.*?, (\d+)x(\d+)", info).groups())
at = at if at >= 0 else length + at
raw = subprocess.run([ffmpeg, "-loglevel", "error", "-ss", str(at), "-i", file, "-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"], capture_output=True).stdout


def color(x, y):
    i = (int(y) * wide + int(x)) * 3
    return tuple(raw[i:i + 3])


def middle(x):
    """The white line that moves through the picture hides at most one of these."""
    return sorted(color(left + w * x, top + h * y) for y in (0.35, 0.5, 0.65))[1]


seen = {"left": middle(0.25), "right": middle(0.75), "corner": color(left + 3, top + 3)}
gray = (90, 90, 90)
wanted = {"left": (200, 30, 30) if want == "on" else gray, "right": (30, 160, 30) if want == "on" else gray, "corner": gray}
good = all(max(abs(a - b) for a, b in zip(seen[k], wanted[k])) <= 14 for k in seen)
print(f"  {at:.2f} of {length:.2f} s, {wide}x{high}, {want}: {seen}{'' if good else ' WRONG'}")
sys.exit(not good)
