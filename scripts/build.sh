#!/usr/bin/env bash
# Build seatwise from source and install it as `seat` (into ~/.cargo/bin, as `cargo install` does), then refresh the
# seats' skills.
#
#   scripts/build.sh            the latest release (the highest vX.Y.Z tag on origin)
#   scripts/build.sh 0.16.1     that release (v0.16.1 works too)
#   scripts/build.sh main       origin's main as it is now, unreleased changes included
#   scripts/build.sh .          this checkout as it is, uncommitted changes included
#   scripts/build.sh --list     the releases there are
#
# A release or main is built in a temporary worktree, so this checkout is left as it is.
set -euo pipefail
cd "$(dirname "$0")/.."

remote="${REMOTE:-origin}"
want="${1:-latest}"

releases() {
    git tag --list 'v[0-9]*.[0-9]*.[0-9]*' --sort=-v:refname
}

git fetch --quiet --tags "$remote"

case "$want" in
    -h | --help)
        sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//'
        exit 0
        ;;
    --list)
        releases
        exit 0
        ;;
    .)
        src="$PWD"
        what="this checkout ($(git rev-parse --short HEAD)$(git diff --quiet HEAD -- || echo ', with uncommitted changes'))"
        ;;
    *)
        case "$want" in
            latest)
                ref="$(releases | head -n1)"
                [ -n "$ref" ] || { echo "no release tags found on $remote" >&2; exit 1; }
                what="the latest release, $ref"
                ;;
            main)
                git fetch --quiet "$remote" main
                ref="$remote/main"
                what="$remote/main ($(git rev-parse --short "$ref"))"
                ;;
            *)
                ref="v${want#v}"
                git rev-parse --quiet --verify "refs/tags/$ref" >/dev/null || {
                    echo "no release $ref; these exist (newest first):" >&2
                    releases | head -n 10 >&2
                    exit 1
                }
                what="release $ref"
                ;;
        esac
        src="$(mktemp -d "${TMPDIR:-/tmp}/seatwise-build.XXXXXX")"
        trap 'git worktree remove --force "$src" >/dev/null 2>&1 || rm -rf "$src"' EXIT
        git worktree add --quiet --detach "$src" "$ref"
        ;;
esac

version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$src/Cargo.toml" | head -n1)"
echo "building seatwise $version from $what"
before="$(command -v seat >/dev/null && seat --version 2>/dev/null || echo 'not installed')"

cargo install --locked --force --path "$src"

hash -r
echo "installed: $(seat --version) (was: $before)"
if seat skills install; then
    echo "skills refreshed for every seat"
else
    echo "warning: \`seat skills install\` failed; run it yourself" >&2
fi
