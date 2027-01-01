#!/usr/bin/env bash
# Build seatwise from source and install it as `seat` (into ~/.cargo/bin, as `cargo install` does). It changes no seat:
# `seat doctor --fix` updates the skills nobody edited.
#
#   scripts/install.sh            the latest release (the highest vX.Y.Z tag on origin)
#   scripts/install.sh 0.16.1     that release (v0.16.1 works too)
#   scripts/install.sh main       origin's main as it is now, unreleased changes included
#   scripts/install.sh .          this checkout as it is, uncommitted changes included (works offline)
#   scripts/install.sh --list     the releases on origin
#
# A release or main is built in a temporary worktree, so this checkout is left as it is.
set -euo pipefail
self="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"
cd "$(dirname "$self")/.."

remote="${REMOTE:-origin}"
want="${1:-latest}"

# Asked from the remote itself: a local tag that was never pushed is not a release.
releases() {
    git ls-remote --tags --refs --sort=-v:refname "$remote" 'v[0-9]*.[0-9]*.[0-9]*' | sed 's|.*refs/tags/||'
}

case "$want" in
    -h | --help)
        sed -n '2,11p' "$self" | sed 's/^# \{0,1\}//'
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
                # Not a prerelease such as v1.0.0-rc.1: that one is installed by its name.
                tags="$(releases | grep -Ex 'v[0-9]+\.[0-9]+\.[0-9]+(\+.*)?' || true)"
                ref="${tags%%$'\n'*}"
                [ -n "$ref" ] || { echo "no release tags found on $remote" >&2; exit 1; }
                git fetch --quiet --tags "$remote"
                what="the latest release, $ref"
                ;;
            main)
                git fetch --quiet "$remote" main
                ref="$remote/main"
                what="$remote/main ($(git rev-parse --short "$ref"))"
                ;;
            *)
                ref="v${want#v}"
                git fetch --quiet --tags "$remote"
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
first="$(command -v seat || true)"
now="$([ -n "$first" ] && "$first" --version 2>/dev/null || echo 'nothing')"
new="${CARGO_INSTALL_ROOT:-${CARGO_HOME:-$HOME/.cargo}}/bin/seat"
echo "installed: seat $version (was: $before)"
# Another build can have the same version, so the file counts. Cargo's own settings can put it elsewhere: then the version.
if [ -e "$new" ] && ! [ "$first" -ef "$new" ]; then
    echo "warning: \`seat\` on your PATH is ${first:-not there} ($now), not $new, which was just installed" >&2
elif [ "$now" != "seat $version" ]; then
    echo "warning: \`seat\` on your PATH is ${first:-not there} ($now), not the $version just installed" >&2
fi
echo "next: \`seat doctor --upgrade\` says what the update changed here; \`seat doctor --fix\` updates the seats' skills and leaves those you edited; \`seat skills install --replace-edited\` replaces them all"
