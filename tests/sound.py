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
        # Beeps cut by a pause begin in the middle, so a few may have no flash nearby.
        late = [min((b - f for f in flashes), key=abs) for b in beeps if flashes]
        near = sorted(d for d in late if abs(d) < 0.3)
        print("  sound after picture, in ms: " + " ".join(f"{d * 1000:.0f}" for d in late))
        if len(near) < len(beeps) - 1 or not near:
            wrong.append("beeps without a flash")
        elif not -0.03 < near[len(near) // 2] < 0.15 or near[-1] - near[0] > 0.08:
            wrong.append("sound and picture are apart")
        # The beeps are exactly a second apart, so any other distance comes from the recording.
        steps = [(b - a) * 1000 for a, b in zip(beeps, beeps[1:])]
        print("  between beeps, in ms: " + " ".join(f"{s:.1f}" for s in steps))
for w in wrong:
    print("  WRONG: " + w)
sys.exit(bool(wrong))
