"""Finds the flashes and beeps in a video and compares their times.

sound.py beep FILE           writes two minutes with a beep at the start of every second
sound.py VIDEO [RULE ...]    beeps=N: at least N beeps; sync: each beep belongs to a flash;
                             quiet-after=S: nothing can be heard from S seconds on
"""
import array, math, subprocess, sys, wave

if sys.argv[1] == "beep":
    with wave.open(sys.argv[2], "wb") as f:
        f.setparams((1, 2, 48000, 0, "NONE", None))
        f.writeframes(array.array("h", [int(16000 * math.sin(i * math.tau * 1000 / 48000)) for i in range(9600)] + [0] * 38400).tobytes() * 120)
    sys.exit()

import imageio_ffmpeg

def decode(*args):
    command = [imageio_ffmpeg.get_ffmpeg_exe(), "-loglevel", "error", "-i", sys.argv[1], *args, "-"]
    return subprocess.run(command, capture_output=True, check=True).stdout

def begins(loud, rate, gap):
    """Times at which something begins after at least `gap` seconds of nothing."""
    times, last = [], -10**9
    for i, on in enumerate(loud):
        if on:
            if i - last > gap * rate:
                times.append(i / rate)
            last = i
    return times

picture = decode("-map", "0:v", "-vf", "fps=100:start_time=0,crop=iw/2:ih/2,scale=1:1,format=gray", "-f", "rawvideo")
sound = array.array("h", decode("-map", "0:a", "-af", "aresample=async=1:first_pts=0", "-ac", "1", "-ar", "48000", "-f", "s16le"))
flashes = begins([b > 128 for b in picture], 100, 0.3)
beeps = begins([abs(v) > 800 for v in sound], 48000, 0.3)
show = lambda times: " ".join(f"{t:.2f}" for t in times)
print(f"  picture {len(picture) / 100:.2f} s, sound {len(sound) / 48000:.2f} s, loudest {max(map(abs, sound), default=0)}")
print(f"  flashes: {show(flashes)}\n  beeps:   {show(beeps)}")
wrong = []
if abs(len(picture) / 100 - len(sound) / 48000) > 0.1:
    wrong.append("picture and sound have different lengths")
for rule in sys.argv[2:]:
    name, _, value = rule.partition("=")
    if name == "beeps" and len(beeps) < int(value):
        wrong.append(f"{len(beeps)} beeps, wanted {value}")
    if name == "quiet-after" and any(abs(v) > 100 for v in sound[int(float(value) * 48000):]):
        wrong.append(f"sound after {value} s")
    if name == "sync":
        # Whole beeps only: a pause can cut one, and the sound may already be on at the start.
        # The flash and the beep start some constant time apart, which has to stay the same.
        whole = [b for a, b in zip([-9] + beeps, beeps) if b - a > 0.98 and b > 0.5]
        apart = [min((b - f for f in flashes if f <= b), default=9) * 1000 for b in whole]
        print("  sound after picture, in ms: " + " ".join(f"{d:.0f}" for d in apart))
        print("  between beeps, in ms: " + " ".join(f"{(b - a) * 1000:.1f}" for a, b in zip(beeps, beeps[1:])))
        if len(whole) < 3 or max(apart) - min(apart) > 70:
            wrong.append("sound and picture do not stay together")
    if name == "echo":
        # Twice the same beep, once from each source: how far apart do they begin?
        start = int((next(b for b in beeps if b > 0.5) - 0.02) * 48000)
        level = [max(map(abs, sound[start + i * 240:start + i * 240 + 240])) for i in range(80)]
        print("  loudness every 5 ms: " + " ".join(f"{v // 1000}" for v in level))
for w in wrong:
    print("  WRONG: " + w)
sys.exit(bool(wrong))
