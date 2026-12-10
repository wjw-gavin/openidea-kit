#!/bin/sh
# Builds plugins/<name>/dist/plugin.wasm for the named plugins, or for all of them.
# A linked plugin reloads by itself when its dist/plugin.wasm changes.
#
#   scripts/build.sh                      # every plugin
#   scripts/build.sh npm-version-hover    # one plugin
set -eu
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

if [ $# -eq 0 ]; then
  set -- $(ls plugins)
fi

for name in "$@"; do
  dir="plugins/$name"
  if [ ! -f "$dir/plugin.toml" ]; then
    echo "no plugin at $dir" >&2
    exit 1
  fi
  crate=$(sed -n 's/^name = "\(.*\)"$/\1/p' "$dir/Cargo.toml" | head -n 1)
  cargo build --release --target wasm32-wasip2 -p "$crate"
  mkdir -p "$dir/dist"
  cp "target/wasm32-wasip2/release/$(echo "$crate" | tr - _).wasm" "$dir/dist/plugin.wasm"
  echo "built $dir/dist/plugin.wasm"
done
