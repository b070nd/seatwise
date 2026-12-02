#!/usr/bin/env bash
# Rewrite catalog/claude-code-keys.txt, the list of every setting and environment variable Claude Code documents.
# `cargo test` then fails for each listed key that catalog/claude-code.toml lacks. Run it from time to time, add the
# missing entries after reading their sections in the docs, and bump CHECKED in src/catalog.rs.
set -euo pipefail
cd "$(dirname "$0")/.."
docs=https://code.claude.com/docs/en
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
curl -fsSL "$docs/settings-reference.md" -o "$tmp/settings.md"
curl -fsSL "$docs/env-vars.md" -o "$tmp/env.md"

# The settings reference opens with an index table: | [`key`](#anchor) | description | topic | scope |
sed -n 's/^| \[`\([^`]*\)`\](#.*/setting \1/p' "$tmp/settings.md" | LC_ALL=C sort -u >"$tmp/settings.keys"
# The env-var page lists variables in its "## Variables" table only; other tables hold examples.
awk '/^## /{on = ($0 == "## Variables")} on' "$tmp/env.md" |
  sed -n 's/^| `\([A-Z][A-Z0-9_]*\)`.*/env \1/p' | LC_ALL=C sort -u >"$tmp/env.keys"

# A page that changed its layout must not quietly empty the list.
for f in settings env; do
  n=$(wc -l <"$tmp/$f.keys")
  if [ "$n" -lt 200 ]; then
    echo "only $n $f keys found; has the page changed?" >&2
    exit 1
  fi
done

{
  echo "# Keys Claude Code documents, read $(date -u +%Y-%m-%d) by scripts/refresh-catalog-keys.sh. Do not edit by hand."
  cat "$tmp/settings.keys" "$tmp/env.keys"
} >catalog/claude-code-keys.txt
echo "$(wc -l <"$tmp/settings.keys") settings, $(wc -l <"$tmp/env.keys") environment variables"
