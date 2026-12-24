#!/usr/bin/env bash
# Check that a built language-check CLI reports a known misspelling.
#
# Usage: check-cli-spelling.sh COMMAND [ARG...]
#
# COMMAND is how the CLI is started: a path to the binary, or something like
# `nix run /path/to/checkout --`. It is run from an empty directory, so the CLI
# reads no project configuration; a relative path in COMMAND would not resolve.
set -euo pipefail

if [ "$#" -eq 0 ]; then
    echo "usage: $0 COMMAND [ARG...]" >&2
    exit 2
fi

workdir=$(mktemp -d)
trap 'rm -rf "$workdir"' EXIT
document="$workdir/misspelled.md"
printf 'This sentence has a mispeled word.\n' >"$document"
cd "$workdir"

report=$("$@" check "$document" --format json)
printf '%s\n' "$report"

if ! grep -q '"unified_id": "spelling\.' <<<"$report"; then
    echo "error: the misspelling in $document was not reported" >&2
    exit 1
fi
