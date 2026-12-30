"""Makes a video in which every second has its own brightness and tone, and checks parts taken from it.

trim.py make FILE              writes 12 seconds
trim.py VIDEO 1.5-3.2 5-6.5    checks that the video has exactly these parts, one after the other
"""
import array, math, re, subprocess, sys
import imageio_ffmpeg

FFMPEG, RATE, FPS = imageio_ffmpeg.get_ffmpeg_exe(), 48000, 30
light = lambda second: 20 + 18 * second # as stored, where 16 is black and 235 white
seen = lambda second: round((light(second) - 16) * 255 / 219)
tone = lambda second: 400 + 200 * second

if sys.argv[1] == "make":
    gray = "+".join(f"{light(s)}*between(N,{s * FPS},{s * FPS + FPS - 1})" for s in range(12))
    pitch = "+".join(f"{tone(s)}*gte(t,{s})*lt(t,{s + 1})" for s in range(12))
    subprocess.run([
        FFMPEG, "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", f"color=black:s=192x108:r={FPS}:d=12,format=gray,geq=lum='{gray}',scale=1920:1080:flags=neighbor",
        "-f", "lavfi", "-i", f"aevalsrc='0.4*sin(2*PI*t*({pitch}))|0.4*sin(2*PI*t*({pitch}))':s={RATE}:d=12",
        "-pix_fmt", "yuv420p", "-c:v", "libx264", "-g", "75", "-bf", "2", "-c:a", "aac", "-b:a", "192k", sys.argv[2],
    ], check=True)
    sys.exit()

def decode(*args):
    return subprocess.run([FFMPEG, "-loglevel", "error", "-i", sys.argv[1], *args, "-"], capture_output=True, check=True).stdout

parts = [tuple(map(float, p.split("-"))) for p in sys.argv[2:]]
length = sum(b - a for a, b in parts)
info = subprocess.run([FFMPEG, "-hide_banner", "-i", sys.argv[1]], capture_output=True, text=True).stderr
print("\n".join("  " + l.strip() for l in info.splitlines() if re.search("Duration|Stream", l)))
picture = decode("-map", "0:v", "-vf", f"fps={FPS}:start_time=0,crop=iw/2:ih/2,scale=1:1,format=gray", "-f", "rawvideo")
sound = array.array("h", decode("-map", "0:a", "-af", "aresample=async=1:first_pts=0", "-ac", "1", "-ar", str(RATE), "-f", "s16le"))

def source(t):
    """The time in the original of a time in the result."""
    for a, b in parts:
        if t < b - a:
            return a + t
        t -= b - a

def pitch(at):
    """Counts how often the wave goes up through zero in 40 ms, which gives steps of about 25 Hz."""
    s = sound[int(at * RATE):int((at + 0.04) * RATE)]
    ups = [i for i in range(1, len(s)) if s[i - 1] < 0 <= s[i]]
    return RATE * (len(ups) - 1) / (ups[-1] - ups[0]) if len(ups) > 2 and max(s) > 1000 else 0

wrong = []
print(f"  picture {len(picture) / FPS:.2f} s, sound {len(sound) / RATE:.2f} s, wanted {length:.2f} s")
if abs(len(picture) / FPS - length) > 0.05 or abs(len(sound) / RATE - length) > 0.08:
    wrong.append("wrong length")
off = [i for i, v in enumerate(picture[:int(length * FPS)]) if abs(v - seen(int(source((i + 0.5) / FPS)))) > 5]
print(f"  {len(off)} pictures are wrong: {[(i, picture[i], seen(int(source((i + 0.5) / FPS)))) for i in off[:6]]}")
if len(off) > 2:
    wrong.append("wrong pictures")
# Where the tone changes, compared with where it should.
steps = [t / 200 for t in range(int((length - 0.05) * 200))]
heard = [min(range(12), key=lambda s: abs(tone(s) - f)) if (f := pitch(t)) else None for t in steps]
want = [int(source(t + 0.02)) for t in steps]
bad = [t for t, h, w in zip(steps, heard, want) if h != w]
print(f"  tone wrong during {len(bad) * 5} ms: {[f'{t:.2f}' for t in bad[:40]]}")
longest = run = 0
for a, b in zip([-1] + bad, bad):
    run = run + 1 if b - a < 0.006 else 1
    longest = max(longest, run)
if longest * 5 > 70:
    wrong.append(f"the sound is wrong for {longest * 5} ms at once")
for w in wrong:
    print("  WRONG: " + w)
sys.exit(bool(wrong))
