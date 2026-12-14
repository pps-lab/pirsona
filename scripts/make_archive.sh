#!/bin/sh
# Builds the archive to upload to Zenodo: the repository at a commit, with the files of the
# vega submodule at the commit pinned there. `git archive` and GitHub's release archives
# leave submodules out, and nothing builds without vega/.
#
#   scripts/make_archive.sh [REF] [OUTPUT]
#
# REF defaults to HEAD; OUTPUT to pirsona-<REF as git describes it>.tar.gz in the repository
# root. Only committed files are included.
set -eu
cd "$(dirname "$0")/.."

REF=${1:-HEAD}
NAME=pirsona-$(git describe --tags --always "$REF")
OUT=${2:-$NAME.tar.gz}

VEGA_REV=$(git ls-tree "$REF" vega | awk '$2 == "commit" { print $3 }')
if [ -z "$VEGA_REV" ]; then
  echo "error: $REF has no vega submodule" >&2
  exit 1
fi
if ! git -C vega cat-file -e "$VEGA_REV^{commit}" 2>/dev/null; then
  echo "error: vega/ lacks commit $VEGA_REV; run: git submodule update --init --recursive" >&2
  exit 1
fi

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
git archive --prefix="$NAME/" "$REF" | tar -x -C "$TMP"
git -C vega archive --prefix="$NAME/vega/" "$VEGA_REV" | tar -x -C "$TMP"
# COPYFILE_DISABLE keeps macOS tar from adding ._* files.
COPYFILE_DISABLE=1 tar -czf "$OUT" -C "$TMP" "$NAME"

echo "$OUT: $REF ($(git rev-parse --short "$REF")), vega at $(git -C vega rev-parse --short "$VEGA_REV")"
