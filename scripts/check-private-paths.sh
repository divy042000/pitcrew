#!/usr/bin/env sh
# Fails if anything that must stay private is tracked by git.
set -eu
tracked=$(git ls-files -- internal)
if [ -n "$tracked" ]; then
    echo "error: files under internal/ must never be committed:" >&2
    echo "$tracked" >&2
    exit 1
fi
echo "ok: no private files are tracked"
