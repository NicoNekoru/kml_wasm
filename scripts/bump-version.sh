#!/usr/bin/env bash
set -euo pipefail

usage() {
  echo "Usage: $(basename "$0") --major | --minor | --patch" >&2
  exit 1
}

[[ $# -eq 1 ]] || usage

case "$1" in
  --major) part=major ;;
  --minor) part=minor ;;
  --patch) part=patch ;;
  -h|--help) usage ;;
  *) echo "Unknown argument: $1" >&2; usage ;;
esac

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
cargo_toml="$repo_root/Cargo.toml"

if [[ ! -f "$cargo_toml" ]]; then
  echo "Cargo.toml not found at $cargo_toml" >&2
  exit 1
fi

current="$(awk '
  /^\[package\]/ { in_pkg=1; next }
  /^\[/         { in_pkg=0 }
  in_pkg && /^version[[:space:]]*=/ {
    match($0, /"[0-9]+\.[0-9]+\.[0-9]+"/)
    print substr($0, RSTART+1, RLENGTH-2)
    exit
  }
' "$cargo_toml")"

if [[ -z "$current" ]]; then
  echo "Could not find [package] version in $cargo_toml" >&2
  exit 1
fi

IFS=. read -r major minor patch <<< "$current"

case "$part" in
  major) major=$((major+1)); minor=0; patch=0 ;;
  minor) minor=$((minor+1)); patch=0 ;;
  patch) patch=$((patch+1)) ;;
esac

new="$major.$minor.$patch"
echo "Bumping kml_wasm: $current -> $new"

tmp="$(mktemp)"
awk -v new="$new" '
  /^\[package\]/      { in_pkg=1; print; next }
  /^\[/               { in_pkg=0 }
  in_pkg && !done && /^version[[:space:]]*=[[:space:]]*"[0-9]+\.[0-9]+\.[0-9]+"/ {
    sub(/"[0-9]+\.[0-9]+\.[0-9]+"/, "\"" new "\"")
    done=1
  }
  { print }
' "$cargo_toml" > "$tmp" && mv "$tmp" "$cargo_toml"

if command -v cargo >/dev/null 2>&1; then
  (cd "$repo_root" && cargo check --quiet >/dev/null 2>&1) || true
fi

echo "Updated $cargo_toml. Run 'wasm-pack build' to regenerate pkg/."
