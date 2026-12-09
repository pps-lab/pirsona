#!/usr/bin/env bash
# Run the benchmarks of this repository, one part after another, regenerate the tables and
# figures, and check the results against the numbers in the paper.
#
# Three ways to evaluate the artifact (see README.md, "Evaluating the artifact"):
#
#   scripts/run_all.sh --quick      # ~15 min, any laptop: build, tests, 2 end-to-end runs per
#                                   #   configuration, native Vega proofs, tables, claims, figures
#   scripts/run_all.sh --reduced    # AVX512 machine with 32 GB: everything but the database
#                                   #   maintenance and Zcash comparison, at tree heights 20 and 22
#   scripts/run_all.sh              # c8i.96xlarge (512 GB): everything but the database
#                                   #   maintenance and Zcash comparison, all heights
#   scripts/run_all.sh --protocol   # protocol evaluation: the database maintenance and the Zcash
#                                   #   comparison (AVX512), then the tables, the check and the figures
#
# Other selections:
#
#   scripts/run_all.sh --laptop              # the parts that need no server, with full run counts
#   scripts/run_all.sh --heights "20 22 24"  # PIR, Zcash and Vega sweeps on chosen tree heights
#   scripts/run_all.sh --only e2e,tables     # chosen parts
#   scripts/run_all.sh --skip zcash          # all but some parts
#
# Parts, in the order they run:
#   pir         cargo bench full_protocol: the PIR protocol per height  (AVX512; RAM grows with height)
#   database    cargo bench database: insertion, removal, rescaling     (AVX512; only with --protocol)
#   zcash       cargo bench in zcash-pir                                (AVX512; only with --protocol)
#   vega        native Vega proofs -> results/native_vega_results.json
#   test        tests of the end-to-end setup and its PIR service
#   e2e         end to end, constrained link, Oblivious HTTP -> e2e/results/laptop-chrome/  (Chrome, wasm-pack)
#   tables      LaTeX tables and plot data (scripts/plots/data/). PIR, database and Zcash numbers
#               come from this run if those parts ran (or with --fresh), otherwise from the
#               stored runs in results/server/
#
# Every benchmark is timed 20 times (criterion, one iteration per sample).
#   check       scripts/check_claims.py: every number the paper states, against the data
#   figures     scripts/plots/build/figures.pdf (needs latexmk; skipped without it)
#
# Options:
#   --heights "H ..."   tree heights for pir, zcash and vega (default: each benchmark's own sweep)
#   --threads N         RAYON_NUM_THREADS for pir, zcash and vega, and --cores for the tables
#   --runs N            presence checks per end-to-end configuration (default 10)
#   --vega-runs N       timed runs per Vega operation (default 10)
#   --tolerance X       slack for timing claims in the check (default 0.25; 0 is strict)
#   --fresh             tables: read this checkout's Criterion output even if pir and zcash
#                       did not run in this invocation
#   --skip-noir         tables: keep the stored Noir proof times instead of re-measuring them
#                       (the Noir benchmark needs nargo 1.0.0-beta.5)
#   --no-build          e2e and test: skip npm install and the wasm/widget build
#   --dry-run           print the commands without running them
#
# Before anything runs, scripts/machine_info.py checks the tools and the machine and writes
# results/machine-info.json. The parts overwrite the result files that are checked in
# (results/native_vega_results.json, e2e/results/laptop-chrome/*.json, scripts/plots/data/*); `git diff`
# then shows how a run differs.

set -euo pipefail

ALL_PARTS="pir database zcash vega test e2e tables check figures"
FULL_PARTS="pir vega test e2e tables check figures"
PROTOCOL_PARTS="database zcash tables check figures"
LAPTOP_PARTS="vega test e2e tables check figures"

parts="$FULL_PARTS"
skip=""
heights=""
threads=""
runs=10
vega_runs=10
tolerance=0.25
fresh=0
noir=1
build=1
dry=0

usage() { sed -n '2,/^$/p' "$0" | sed 's/^# \{0,1\}//'; }

while [ $# -gt 0 ]; do
  case "$1" in
    --quick) parts="$LAPTOP_PARTS"; runs=2; vega_runs=2 ;;
    --laptop) parts="$LAPTOP_PARTS" ;;
    --reduced) parts="$FULL_PARTS"; [ -n "$heights" ] || heights="20 22" ;;
    --protocol) parts="$PROTOCOL_PARTS" ;;
    --only) parts="${2//,/ }"; shift ;;
    --skip) skip="${2//,/ }"; shift ;;
    --heights) heights="$2"; shift ;;
    --threads) threads="$2"; shift ;;
    --runs) runs="$2"; shift ;;
    --vega-runs) vega_runs="$2"; shift ;;
    --tolerance) tolerance="$2"; shift ;;
    --fresh) fresh=1 ;;
    --skip-noir) noir=0 ;;
    --no-build) build=0 ;;
    --dry-run) dry=1 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
  shift
done

for p in $parts $skip; do
  case " $ALL_PARTS " in
    *" $p "*) ;;
    *) echo "unknown part: $p (parts: $ALL_PARTS)" >&2; exit 2 ;;
  esac
done

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

wanted() {
  case " $skip " in *" $1 "*) return 1 ;; esac
  case " $parts " in *" $1 "*) return 0 ;; esac
  return 1
}

# run [-C dir] [VAR=value ...] command...
run() {
  local dir="$ROOT"
  if [ "$1" = "-C" ]; then dir="$2"; shift 2; fi
  local where="${dir#"$ROOT"}"
  printf '+ (%s) %s\n' "${where:-/}" "$*"
  [ "$dry" = 1 ] && return 0
  (cd "$dir" && env "$@")
}

section() { printf '\n=== %s ===\n' "$1"; }

rayon=()
[ -n "$threads" ] && rayon=("RAYON_NUM_THREADS=$threads")
cores="${threads:-$(getconf _NPROCESSORS_ONLN)}"
done_parts=()
failed=()

# The PIR and Zcash tables are regenerated from this checkout's Criterion output when those
# benchmarks ran now (or --fresh says an earlier run should be used).
fresh_pir=$fresh; wanted pir && fresh_pir=1
fresh_database=$fresh; wanted database && fresh_database=1
fresh_zcash=$fresh; wanted zcash && fresh_zcash=1

# ---- preflight --------------------------------------------------------------------------

section "preflight"
selected=()
for p in $ALL_PARTS; do wanted "$p" && selected+=("$p"); done
[ ${#selected[@]} -gt 0 ] || { echo "no parts selected" >&2; exit 2; }
command -v python3 >/dev/null 2>&1 || { echo "python3 is needed" >&2; exit 1; }
preflight=(env ${rayon[@]+"${rayon[@]}"} python3 scripts/machine_info.py --out results/machine-info.json --check "${selected[@]}")
# shellcheck disable=SC2206  # $heights is a list
[ -n "$heights" ] && preflight+=(--heights $heights)
[ "$fresh_pir" = 1 ] && [ "$noir" = 1 ] && preflight+=(--fresh-tables)
if ! "${preflight[@]}"; then
  [ "$dry" = 1 ] || { echo "preflight failed: install what is missing, or leave those parts out with --skip" >&2; exit 1; }
fi

# npm install and the wasm, PIR service and widget builds of e2e/, once.
built=0
build_e2e() {
  [ "$build" = 1 ] && [ "$built" = 0 ] || return 0
  run -C "$ROOT/e2e" npm install
  run -C "$ROOT/e2e" npm run build
  built=1
}

# ---- benchmarks -------------------------------------------------------------------------

# The PIR crate's Merkle tree hashes with Vega's Poseidon, so it builds against vega/core.
vega_fetched=0
fetch_vega() {
  [ "$vega_fetched" = 0 ] || return 0
  [ -f vega/core/Cargo.toml ] || [ "$dry" = 1 ] || { echo "vega/ is empty: git submodule update --init" >&2; exit 1; }
  run -C "$ROOT/vega" sh scripts/fetch-vega-prover.sh
  vega_fetched=1
}

if wanted pir; then
  section "pir: full protocol"
  fetch_vega
  env_heights=()
  [ -n "$heights" ] && env_heights=("PIR_BENCH_HEIGHTS=$heights")
  run "RUSTFLAGS=-C target-cpu=native" ${rayon[@]+"${rayon[@]}"} ${env_heights[@]+"${env_heights[@]}"} \
    cargo bench --package zk-passkeys --features parallel-query --bench full_protocol
  done_parts+=(pir)
fi

if wanted database; then
  section "database: maintenance"
  fetch_vega
  env_heights=()
  if [ -n "$heights" ]; then
    # Rescaling builds two databases per height; the sweep given here replaces both of its
    # groups, so no height beyond the ones asked for is built.
    env_heights=("PIR_MUTATION_HEIGHTS=$heights" "PIR_REMOVAL_HEIGHTS=$heights"
                 "PIR_RESCALING_HEIGHTS_SMALL=$heights" "PIR_RESCALING_HEIGHTS_LARGE=")
  fi
  run "RUSTFLAGS=-C target-cpu=native" ${rayon[@]+"${rayon[@]}"} ${env_heights[@]+"${env_heights[@]}"} \
    cargo bench --package zk-passkeys --features parallel-query --bench database
  done_parts+=(database)
fi

if wanted zcash; then
  section "zcash: nullifier-PIR baseline"
  env_heights=()
  [ -n "$heights" ] && env_heights=("ZCASH_PIR_HEIGHTS=$heights")
  run -C "$ROOT/zcash-pir" "RUSTFLAGS=-C target-cpu=native" ${rayon[@]+"${rayon[@]}"} ${env_heights[@]+"${env_heights[@]}"} \
    cargo bench --package zcash-pir
  done_parts+=(zcash)
fi

if wanted vega; then
  section "vega: native proofs"
  fetch_vega
  out="$ROOT/results/native_vega_results.json"
  printf '+ (/vega/core) cargo run --release --example bench_split -- %s %s > results/native_vega_results.json\n' "$vega_runs" "$heights"
  if [ "$dry" = 0 ]; then
    # Written to a temporary file first, so a failed run leaves the stored results alone.
    # shellcheck disable=SC2086  # $heights is a list of depths
    (cd vega/core && env ${rayon[@]+"${rayon[@]}"} cargo run --release --example bench_split -- "$vega_runs" $heights) > "$out.tmp"
    mv "$out.tmp" "$out"
  fi
  done_parts+=(vega)
fi

if wanted test; then
  section "test: end-to-end setup"
  build_e2e
  for t in bhttp ohttp pir-sync vega; do
    run -C "$ROOT/e2e" npm run --silent "test:$t"
  done
  # Starts the PIR service and the server, registers a credential and verifies a proof.
  run -C "$ROOT/e2e" PIR_E2E=1 npm run --silent test:pir
  run cargo test --release
  run -C "$ROOT/e2e/pir" cargo test --release --workspace
  done_parts+=(test)
fi

if wanted e2e; then
  section "e2e: end to end, constrained link, Oblivious HTTP"
  build_e2e
  # E2E_HEIGHTS="20 22 24" adds larger credential trees (2^24 needs about 20 GB of memory).
  for height in ${E2E_HEIGHTS:-20}; do
    for transport in direct relay; do
      for profile in unshaped constrained; do
        run -C "$ROOT/e2e" node scripts/bench.js --runs "$runs" --height "$height" --transport "$transport" --profile "$profile"
      done
    done
  done
  done_parts+=(e2e)
fi

# ---- tables, check, figures -------------------------------------------------------------

if wanted tables; then
  section "tables: LaTeX tables and plot data"
  py=python3
  if [ "$dry" = 0 ] && ! python3 -c 'import matplotlib' 2>/dev/null && [ "$fresh_zcash" = 1 ]; then
    # The Zcash script draws its figures with matplotlib (scripts/plotstyle.py).
    [ -d venv ] || run python3 -m venv venv
    run venv/bin/pip install --quiet -r scripts/requirements.txt
    py="$ROOT/venv/bin/python3"
  fi

  tables="results/server/tables"
  zcash_tables="results/server/tables"
  database=()

  if [ "$fresh_pir" = 1 ]; then
    if [ "$noir" = 1 ]; then
      # Reads the PIR results and runs the Noir proof benchmark (benchmarks/zk-proof.mjs).
      run -C "$ROOT/benchmarks" npm ci
      run "$py" scripts/full_protocol_to_latex.py --cores "$cores"
    else
      # Start from the stored tables and replace only their PIR rows.
      for f in latency.tex network.tex; do
        [ -f "scripts/$f" ] || run cp "results/server/tables/$f" "scripts/$f"
      done
      run "$py" scripts/full_protocol_to_latex.py --pir-only --cores "$cores"
    fi
    tables="scripts"
  else
    echo "PIR numbers: stored run in results/server/ (run the pir part, or pass --fresh, to use this machine's)"
  fi
  if [ "$fresh_database" = 1 ]; then
    database=(--criterion-dir target/criterion)
  else
    echo "Database maintenance numbers: stored run in results/server/ (scripts/run_all.sh --protocol measures them)"
  fi

  if [ "$fresh_zcash" = 1 ]; then
    zcash_heights=()
    # shellcheck disable=SC2206
    [ -n "$heights" ] && zcash_heights=(--heights $heights)
    run "$py" zcash-pir/scripts/zcash_pir_to_latex.py ${zcash_heights[@]+"${zcash_heights[@]}"}
    zcash_tables="zcash-pir/scripts"
  else
    echo "Zcash numbers: stored run in results/server/ (scripts/run_all.sh --protocol measures them)"
  fi

  run "$py" scripts/plots/gen_plot_data.py --benchmarks "$tables" --zcash-tables "$zcash_tables"
  run "$py" scripts/database_to_csv.py ${database[@]+"${database[@]}"}
  run "$py" scripts/e2e_to_csv.py
  done_parts+=(tables)
fi

if wanted check; then
  section "check: the paper's numbers"
  check=(python3 scripts/check_claims.py --tolerance "$tolerance")
  # shellcheck disable=SC2206
  [ -n "$heights" ] && [ "$fresh_pir" = 1 ] && check+=(--heights $heights)
  if run "${check[@]}"; then done_parts+=(check); else failed+=(check); fi
fi

if wanted figures; then
  section "figures"
  if [ "$dry" = 0 ] && ! command -v latexmk >/dev/null 2>&1; then
    echo "latexmk not found: skipping (the plot data is in scripts/plots/data/)"
  else
    run -C "$ROOT/scripts" latexmk -pdf -quiet -interaction=nonstopmode -halt-on-error -outdir=plots/build plots/figures.tex
    echo "figures: scripts/plots/build/figures.pdf"
    done_parts+=(figures)
  fi
fi

printf '\nDone: %s\n' "${done_parts[*]:-nothing}"
if [ ${#failed[@]} -gt 0 ]; then
  printf 'Failed: %s\n' "${failed[*]}"
  exit 1
fi
