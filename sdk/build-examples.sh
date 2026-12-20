#!/bin/sh
# Builds the example plugins for WebAssembly and puts each one, ready to use, in ../dist/plugins/<id>/.
# Needs the wasm32 target: `rustup target add wasm32-unknown-unknown` (or your distribution's package).
set -e
cd "$(dirname "$0")"
cargo build --release --target wasm32-unknown-unknown
out=../dist/plugins
for p in warm-tint number-layers star-ring; do
  mkdir -p "$out/$p"
  cp "target/wasm32-unknown-unknown/release/$(echo "$p" | tr - _).wasm" "$out/$p/"
  cp "examples/$p/manifest.json" "$out/$p/"
done
echo "Copy the folders in $out into your plugin folder and press Reload plugins."
