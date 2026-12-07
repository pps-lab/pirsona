#!/usr/bin/env bash
# Run the benchmarks of this repository, one part after another, and regenerate the tables.
#
#   scripts/run_all.sh                       # everything (server: AVX512, 512 GB RAM, ~8 hours)
#   scripts/run_all.sh --laptop              # the parts that need no server: vega, e2e, user-study, tables
#   scripts/run_all.sh --heights "20 22"     # PIR and Zcash sweeps on smaller trees
#   scripts/run_all.sh --only e2e,tables     # chosen parts
#   scripts/run_all.sh --skip zcash          # all but some parts
#
# Parts:
#   pir         cargo bench full_protocol and database                  (AVX512; RAM grows with height)
#   zcash       cargo bench in zcash-pir                                (AVX512)
#   vega        native Vega proofs -> results/native_vega_results.json
#   e2e         end to end, constrained link, Oblivious HTTP -> e2e/results/  (Chrome, wasm-pack)
#   user-study  recompute the constrained-link figures of the user study and compare
#   tables      LaTeX tables and plot CSVs from whatever results exist; with PIR results
#               present this also runs the Noir proof benchmark (needs nargo)
#
# Options:
#   --heights "H ..."   tree heights for pir, zcash and vega (default: each benchmark's own sweep)
#   --threads N         RAYON_NUM_THREADS for pir, zcash and vega, and --cores for the tables
#   --runs N            presence checks per end-to-end configuration (default 10)
#   --vega-runs N       timed runs per Vega operation (default 10)
#   --no-build          e2e: skip npm install and the wasm/widget build
#   --dry-run           print the commands without running them
#
# The parts overwrite the result files that are checked in (results/native_vega_results.json,
# e2e/results/*.json, scripts/plots/data/*.csv); `git diff` then shows how a run differs.

set -euo pipefail

ALL_PARTS="pir zcash vega e2e user-study tables"
LAPTOP_PARTS="vega e2e user-study tables"

parts="$ALL_PARTS"
skip=""
heights=""
threads=""
runs=10
vega_runs=10
build=1
dry=0

usage() { sed -n '2,/^$/p' "$0" | sed 's/^# \{0,1\}//'; }

while [ $# -gt 0 ]; do
  case "$1" in
    --laptop) parts="$LAPTOP_PARTS" ;;
    --only) parts="${2//,/ }"; shift ;;
    --skip) skip="${2//,/ }"; shift ;;
    --heights) heights="$2"; shift ;;
    --threads) threads="$2"; shift ;;
    --runs) runs="$2"; shift ;;
    --vega-runs) vega_runs="$2"; shift ;;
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

need() {
  [ "$dry" = 1 ] && return 0
  command -v "$1" >/dev/null 2>&1 || { echo "$2 needs '$1' on the PATH" >&2; exit 1; }
}

section() { printf '\n=== %s ===\n' "$1"; }

rayon=()
[ -n "$threads" ] && rayon=("RAYON_NUM_THREADS=$threads")
cores="${threads:-$(getconf _NPROCESSORS_ONLN)}"
done_parts=()

if wanted pir; then
  section "pir: full protocol and database"
  need cargo pir
  env_heights=()
  if [ -n "$heights" ]; then
    # Rescaling builds two databases per height; the sweep given here replaces both of its
    # groups, so no height beyond the ones asked for is built.
    env_heights=("PIR_BENCH_HEIGHTS=$heights" "PIR_MUTATION_HEIGHTS=$heights" "PIR_REMOVAL_HEIGHTS=$heights"
                 "PIR_RESCALING_HEIGHTS_SMALL=$heights" "PIR_RESCALING_HEIGHTS_LARGE=")
  fi
  run "RUSTFLAGS=-C target-cpu=native" ${rayon[@]+"${rayon[@]}"} ${env_heights[@]+"${env_heights[@]}"} \
    cargo bench --package zk-passkeys --features parallel-query --bench full_protocol
  run "RUSTFLAGS=-C target-cpu=native" ${rayon[@]+"${rayon[@]}"} ${env_heights[@]+"${env_heights[@]}"} \
    cargo bench --package zk-passkeys --features parallel-query --bench database
  done_parts+=(pir)
fi

if wanted zcash; then
  section "zcash: nullifier-PIR baseline"
  need cargo zcash
  env_heights=()
  [ -n "$heights" ] && env_heights=("ZCASH_PIR_HEIGHTS=$heights")
  run -C "$ROOT/zcash-pir" "RUSTFLAGS=-C target-cpu=native" ${rayon[@]+"${rayon[@]}"} ${env_heights[@]+"${env_heights[@]}"} \
    cargo bench --package zcash-pir
  done_parts+=(zcash)
fi

if wanted vega; then
  section "vega: native proofs"
  need cargo vega
  [ -f vega/core/Cargo.toml ] || [ "$dry" = 1 ] || { echo "vega/ is empty: git submodule update --init" >&2; exit 1; }
  out="$ROOT/results/native_vega_results.json"
  # shellcheck disable=SC2086  # $heights is a list of depths
  printf '+ (/vega/core) cargo run --release --example bench_split -- %s %s > results/native_vega_results.json\n' "$vega_runs" "$heights"
  if [ "$dry" = 0 ]; then
    # Written to a temporary file first, so a failed run leaves the stored results alone.
    (cd vega/core && env ${rayon[@]+"${rayon[@]}"} cargo run --release --example bench_split -- "$vega_runs" $heights) > "$out.tmp"
    mv "$out.tmp" "$out"
  fi
  done_parts+=(vega)
fi

if wanted e2e; then
  section "e2e: end to end, constrained link, Oblivious HTTP"
  need node e2e
  if [ "$build" = 1 ]; then
    need wasm-pack e2e
    need cargo e2e
    run -C "$ROOT/e2e" npm install
    run -C "$ROOT/e2e" npm run build
  fi
  for transport in direct relay; do
    for profile in unshaped rebuttal; do
      run -C "$ROOT/e2e" node scripts/bench.js --runs "$runs" --transport "$transport" --profile "$profile"
    done
  done
  done_parts+=(e2e)
fi

if wanted user-study; then
  section "user-study: constrained-link figures"
  need node user-study
  run node results/user-study/slow-network-latency.mjs --check
  done_parts+=(user-study)
fi

if wanted tables; then
  section "tables: LaTeX tables and plot data"
  need python3 tables
  py=python3
  if [ "$dry" = 0 ] && ! python3 -c 'import matplotlib' 2>/dev/null; then
    # The figures are drawn with matplotlib (scripts/plotstyle.py).
    [ -d venv ] || run python3 -m venv venv
    run venv/bin/pip install --quiet -r scripts/requirements.txt
    py="$ROOT/venv/bin/python3"
  fi

  if [ -d target/criterion ] || [ "$dry" = 1 ]; then
    # Reads the PIR results and runs the Noir proof benchmark (benchmarks/zk-proof.mjs).
    need nargo tables
    need node tables
    run -C "$ROOT/benchmarks" npm ci
    run "$py" scripts/full_protocol_to_latex.py --cores "$cores"
  else
    echo "no PIR results in target/criterion: skipping scripts/full_protocol_to_latex.py"
  fi

  if [ -d zcash-pir/target/criterion ] || [ "$dry" = 1 ]; then
    zcash_heights=()
    # shellcheck disable=SC2206
    [ -n "$heights" ] && zcash_heights=(--heights $heights)
    run "$py" zcash-pir/scripts/zcash_pir_to_latex.py ${zcash_heights[@]+"${zcash_heights[@]}"}
  else
    echo "no Zcash results in zcash-pir/target/criterion: skipping zcash_pir_to_latex.py"
  fi

  if [ -f scripts/latency.tex ] || [ "$dry" = 1 ]; then
    run "$py" scripts/plots/gen_plot_data.py
  else
    echo "no scripts/latency.tex: skipping scripts/plots/gen_plot_data.py"
  fi

  run "$py" scripts/e2e_to_csv.py
  done_parts+=(tables)
fi

printf '\nDone: %s\n' "${done_parts[*]:-nothing}"
