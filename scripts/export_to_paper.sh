#!/usr/bin/env bash
# Copy the generated plot data (and, with --figures, the figure sources) into the paper's plots/.
#
#   scripts/export_to_paper.sh ../proof-of-person-paper              # data only
#   scripts/export_to_paper.sh --figures ../proof-of-person-paper    # also figure/table .tex, plotstyle.tex
#
# Data: every file in scripts/plots/data/ goes to <paper>/plots/data/, so after a run of the
# artifact (scripts/run_all.sh, or make data) the paper's figures pick up the new numbers, and
# so does its text (data/eval-numbers.tex, the macros the text uses for its numbers).
# Figure and table sources the paper does not have yet are copied as well; ones it has are only
# replaced with --figures, so edits made to them in the paper are not lost by accident.
set -euo pipefail

figures=0
if [ "${1:-}" = "--figures" ]; then figures=1; shift; fi
[ $# -eq 1 ] || { sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'; exit 2; }

SRC="$(cd "$(dirname "$0")/plots" && pwd)"
DEST="$(cd "$1" && pwd)/plots"
[ -d "$DEST" ] || { echo "no plots/ directory in $1" >&2; exit 1; }
mkdir -p "$DEST/data"

copy() {  # copy <file> <dir> <shown as>, saying whether it changed
  if [ ! -f "$2/$(basename "$1")" ]; then echo "  new      $3"
  elif ! cmp -s "$1" "$2/$(basename "$1")"; then echo "  updated  $3"
  else return 0; fi
  cp "$1" "$2/"
}

echo "from $SRC"
echo "to   $DEST"
for f in "$SRC"/data/*; do copy "$f" "$DEST/data" "plots/data/$(basename "$f")"; done
# What went into the paper is also what make compare puts on the left (scripts/plots/data-paper/).
mkdir -p "$SRC/data-paper" && cp "$SRC"/data/* "$SRC/data-paper/"
for f in "$SRC"/plotstyle.tex "$SRC"/figure-*.tex "$SRC"/table-*.tex; do
  name="$(basename "$f")"
  if [ "$figures" = 1 ] || [ ! -f "$DEST/$name" ]; then
    copy "$f" "$DEST" "plots/$name"
  elif ! cmp -s "$f" "$DEST/$name"; then
    echo "  differs  plots/$name (kept; pass --figures to replace it)"
  fi
done
