"""Collects the licences of everything compiled into snapich.exe. Prints THIRD-PARTY.txt."""
import json, pathlib, subprocess, sys

root = pathlib.Path(__file__).resolve().parent.parent
meta = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--format-version", "1", "--filter-platform", "x86_64-pc-windows-gnu"], cwd=root))
tree = subprocess.check_output(
    ["cargo", "tree", "--target", "x86_64-pc-windows-gnu", "--edges", "normal,no-proc-macro",
     "--prefix", "none", "--format", "{p}"], cwd=root, text=True)
used = {tuple(line.split()[:2]) for line in tree.splitlines() if line}  # (name, "v" + version)

texts, missing = {}, []
for p in sorted((p for p in meta["packages"] if (p["name"], "v" + p["version"]) in used and p["source"]), key=lambda p: p["name"]):
    folder = pathlib.Path(p["manifest_path"]).parent
    files = sorted(f for f in folder.iterdir() if f.is_file() and f.name.lower().startswith(("licen", "copying", "notice")))
    # Where there is a choice, use MIT, but keep any notices.
    if any("mit" in f.name.lower() for f in files):
        files = [f for f in files if "apache" not in f.name.lower()]
    label = f'{p["name"]} {p["version"]} ({p["license"]})'
    if not files:
        missing.append(label)
    for f in files:
        texts.setdefault(f.read_text(encoding="utf-8", errors="replace").strip(), []).append(label)

print("Snapich includes these open source components, and the Rust standard library (MIT OR Apache-2.0).\n")
for text, users in texts.items():
    print("=" * 78 + "\n" + "\n".join(users) + "\n" + "-" * 78 + "\n" + text + "\n")
if missing:
    print("no licence file: " + ", ".join(missing), file=sys.stderr)
