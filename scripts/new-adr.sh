#!/usr/bin/env bash
# Create the next numbered ADR from docs/adr/template.md.
# Usage: scripts/new-adr.sh "Short title of the decision"
set -euo pipefail

if [ $# -lt 1 ] || [ -z "$1" ]; then
  echo "usage: $0 \"Short title of the decision\"" >&2
  exit 1
fi

title="$1"
adr_dir="$(cd "$(dirname "$0")/.." && pwd)/docs/adr"

last=$(ls "$adr_dir" | grep -E '^[0-9]{4}-' | sort | tail -n 1 | cut -c1-4 || true)
next=$(printf '%04d' $((10#${last:-0} + 1)))
slug=$(printf '%s' "$title" | tr '[:upper:]' '[:lower:]' | sed -E 's/[^a-z0-9]+/-/g; s/^-+//; s/-+$//')
file="$adr_dir/$next-$slug.md"
title_escaped=$(printf '%s' "$title" | sed 's/[\/&]/\\&/g')

sed -e "s/^# NNNN\. Title$/# $next. $title_escaped/" \
    -e "s/YYYY-MM-DD/$(date +%Y-%m-%d)/" \
    "$adr_dir/template.md" > "$file"

echo "Created ${file#"$(pwd)/"}"
echo "Remember to add it to the index in docs/adr/README.md."
