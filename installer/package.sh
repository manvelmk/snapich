#!/bin/sh
# Builds the installer and the portable zip from Linux: installer/package.sh <output folder>
# Needs the x86_64-pc-windows-gnu Rust target, MinGW, NSIS, Python and zip.
set -eu
cd "$(dirname "$0")/.."
out=$(mkdir -p "$1" && cd "$1" && pwd)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
cargo build --release --locked --target x86_64-pc-windows-gnu --target-dir target/win
exe="$PWD/target/win/x86_64-pc-windows-gnu/release/snapich.exe"
python3 installer/third-party.py > THIRD-PARTY.txt
(cd installer && makensis -V2 -DVERSION="$version" -DEXE="$exe" -DOUT="$out/snapich-$version-setup.exe" snapich.nsi)
work=$(mktemp -d)
mkdir "$work/Snapich"
cp "$exe" THIRD-PARTY.txt "$work/Snapich/"
cp LICENSE "$work/Snapich/LICENSE.txt"
(cd "$work" && zip -qr - Snapich) > "$out/snapich-$version-portable.zip"
(cd "$out" && sha256sum "snapich-$version-setup.exe" "snapich-$version-portable.zip" > SHA256SUMS.txt)
rm -r "$work"
