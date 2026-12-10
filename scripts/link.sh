#!/bin/sh
# Links plugins into OpenIDEA for development, as `openidea-plugin link` does, so the
# IDE loads them from this folder and reloads them after each build.
#
#   scripts/link.sh npm-version-hover            # link
#   scripts/link.sh --unlink npm-version-hover   # unlink
#
# Then open Settings › Plugins › Installed › "Linked for development" and allow the plugin.
set -eu
cd "$(dirname "$0")/.."

mode=link
if [ "${1:-}" = "--unlink" ]; then
  mode=unlink
  shift
fi
if [ $# -eq 0 ]; then
  echo "usage: scripts/link.sh [--unlink] <plugin>..." >&2
  exit 1
fi

if [ -n "${OPENIDEA_PLUGINS_DIR:-}" ]; then
  plugins_dir=$OPENIDEA_PLUGINS_DIR
elif [ "$(uname)" = "Darwin" ]; then
  plugins_dir="$HOME/Library/Application Support/ai.l0ng.openidea/plugins"
else
  plugins_dir="${XDG_DATA_HOME:-$HOME/.local/share}/ai.l0ng.openidea/plugins"
fi
mkdir -p "$plugins_dir"

for name in "$@"; do
  dir="$(pwd -P)/plugins/$name"
  if [ ! -f "$dir/plugin.toml" ]; then
    echo "no plugin at plugins/$name" >&2
    exit 1
  fi
  python3 - "$plugins_dir/links.json" "$dir" "$mode" <<'EOF'
import json, os, sys

file, path, mode = sys.argv[1:]
links = {"paths": []}
if os.path.exists(file):
    with open(file) as f:
        links = json.load(f)
paths = [p for p in links.get("paths", []) if p != path]
if mode == "link":
    paths.append(path)
links["paths"] = paths
tmp = file + ".tmp"
with open(tmp, "w") as f:
    json.dump(links, f, indent=2)
os.replace(tmp, file)
print(f"{mode}ed {path}")
EOF
done
echo "open Settings › Plugins in OpenIDEA to load the change"
