#!/usr/bin/env bash
# Build seatwise and install it as `seat` (into ~/.cargo/bin), then refresh the seats' skills:
#
#   ./build.sh               the latest release (the highest vX.Y.Z tag on origin)
#   ./build.sh 0.18.1        that release (v0.18.1 works too)
#   ./build.sh main          origin's main as it is now
#   ./build.sh .             this checkout, uncommitted changes included
#   ./build.sh --list        the releases on origin
#
# A release or main is built in a temporary worktree (scripts/install.sh does it), so this checkout is left as it is.
# Build without installing:
#
#   ./build.sh dev           ./seat from the working tree (release profile)
#   ./build.sh tag           the tag on HEAD into dist/; refuses a working tree with changes
set -euo pipefail
cd "$(dirname "$0")"

exe=seat
case "$(uname -s)" in MINGW* | MSYS* | CYGWIN*) exe=seat.exe ;; esac

case "${1:-}" in
-h | --help)
  sed -n '2,14p' "$0" | sed 's/^# \{0,1\}//'
  ;;
dev)
  cargo build --release --locked
  cp "target/release/$exe" "./$exe"
  rev=$(git rev-parse --short HEAD 2>/dev/null || echo unknown)
  [ -n "$(git status --porcelain 2>/dev/null)" ] && rev="$rev-dirty"
  echo "built ./$exe ($(./$exe --version), dev-$rev)"
  ;;
tag)
  tag=$(git describe --tags --exact-match HEAD 2>/dev/null) || { echo "HEAD has no tag" >&2; exit 1; }
  [ -z "$(git status --porcelain)" ] || { echo "the working tree has changes; commit or stash them first" >&2; exit 1; }
  version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
  [ "$tag" = "v$version" ] || { echo "tag $tag does not match Cargo.toml version $version" >&2; exit 1; }
  cargo build --release --locked
  mkdir -p dist
  cp "target/release/$exe" "dist/$exe"
  echo "built dist/$exe ($tag)"
  ;;
*)
  exec scripts/install.sh "$@"
  ;;
esac
