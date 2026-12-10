#!/usr/bin/env bash
# Run the benchmarks of this repository, one part after another, and regenerate the tables and
# figures. One mode per place where things run (README.md, "Reproducing the results"):
#
#   scripts/run_all.sh --laptop     # any laptop, about 20 minutes once built: Vega proofs natively
#                                   #   and in Chrome, Noir proofs in Chrome, tests
#   scripts/run_all.sh --server     # x86-64 with AVX512 (the paper: AWS c8i.96xlarge, 768 GB):
#                                   #   the PIR protocol, database maintenance, Zcash comparison
#   scripts/run_all.sh --server --remote ubuntu@<address>
#                                   # the same on that machine, from this checkout over SSH, and then
#                                   #   the end-to-end presence checks: the system on that machine,
#                                   #   headless Chrome on this one (scripts/remote_server.sh)
#
# All end with the tables and figures. The end-to-end series on a phone are a third step with a
# command of its own (make phone, e2e/scripts/suite.js).
#
# Parts, in the order they run:
#   pir         cargo bench full_protocol: the PIR protocol per height        (server)
#   database    cargo bench database: insertion, removal, rescaling           (server)
#   zcash       cargo bench in zcash-pir                                      (server)
#   vega        native Vega proofs -> results/native_vega_results.json        (laptop)
#   proofs      Vega proofs in headless Chrome, 2^20 to 2^28 (e2e/scripts/proofs.js)
#               -> results/laptop-chrome_vega_prove_results.json; the figures then use these
#               proving times instead of the paper's Apple M5 Pro recording        (laptop)
#   noir        the Noir proofs of the appendix in headless Chrome, 2^20 to 2^28 (e2e/scripts/proofs.js
#               --prover noir) -> results/laptop-chrome_noir_prove_results.json         (laptop)
#   test        tests of the PIR crate and of the end-to-end setup            (laptop)
#   e2e         end to end at 2^20, direct and Oblivious HTTP, unshaped and constrained link
#               -> e2e/results/laptop-chrome/. With --server --remote: the system on the server,
#               Chrome here. With --only e2e: both on this machine           (server, with --remote)
#   tables      plot data (scripts/plots/data/) from this checkout's own runs only, of this
#               invocation or earlier ones; outputs whose inputs were not run are skipped. The
#               paper's runs are in results/paper/, its plot data in scripts/plots/data-paper/
#   figures     scripts/plots/build/compare.pdf, each figure from the paper's data next to
#               yours, "not run" where you have none (needs pdflatex; skipped without it)
#
# Every benchmark is timed 20 times (criterion, one iteration per sample).
#
# Options:
#   --only a,b / --skip a,b   chosen parts / all of the mode's parts but these
#   --heights "H ..."   tree heights for pir, database, zcash and vega (default: each benchmark's
#                       own sweep, 20 to 28; "20 22" fits a machine with 32 GB)
#   --threads N         RAYON_NUM_THREADS for pir, database, zcash and vega, and --cores for the tables
#   --runs N            presence checks per end-to-end series (default 10)
#   --vega-runs N       timed runs per Vega operation, natively and in Chrome (default 10)
#   --no-build          e2e and test: skip npm install and the wasm/widget build
#   --fresh             tables: rebuild the PIR and Zcash tables from this checkout's Criterion
#                       output even if those parts did not run in this invocation
#   --dry-run           print the commands without running them
#   --remote HOST       with --server: run on HOST, an Ubuntu machine reachable over SSH
#                       (user@address), and fetch the results here; then the end-to-end series
#                       against HOST, with ports 80 and 443 open (scripts/remote_server.sh).
#                       --skip e2e leaves those out, --skip pir,database,zcash runs only those
#
# Before anything runs, scripts/machine_info.py checks the tools and the machine and writes
# results/machine-info.json. The parts write their results next to the paper's, never over them:
# results/native_vega_results.json, results/<device>_vega_prove_results.json, e2e/results/<device>/,
# scripts/*.tex, zcash-pir/scripts/*.tex and target/criterion/ (all ignored by git).

set -euo pipefail

ALL_PARTS="pir database zcash vega proofs noir test e2e tables figures"
SERVER_PARTS="pir database zcash tables figures"
LAPTOP_PARTS="vega proofs noir test tables figures"

parts=""
skip=""
heights=""
threads=""
runs=10
vega_runs=10
fresh=0
build=1
dry=0
remote=""

usage() { sed -n '2,/^$/p' "$0" | sed 's/^# \{0,1\}//'; }

while [ $# -gt 0 ]; do
  case "$1" in
    --laptop) parts="$LAPTOP_PARTS" ;;
    --server) parts="$SERVER_PARTS" ;;
    --only) parts="${2//,/ }"; shift ;;
    --skip) skip="${2//,/ }"; shift ;;
    --heights) heights="$2"; shift ;;
    --threads) threads="$2"; shift ;;
    --runs) runs="$2"; shift ;;
    --vega-runs) vega_runs="$2"; shift ;;
    --fresh) fresh=1 ;;
    --no-build) build=0 ;;
    --dry-run) dry=1 ;;
    --remote) remote="$2"; shift ;;
    --remote=*) remote="${1#--remote=}" ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
  shift
done

[ -n "$parts" ] || { usage >&2; exit 2; }

if [ -n "$remote" ]; then
  [ "$parts" = "$SERVER_PARTS" ] || { echo "--remote goes with --server" >&2; exit 2; }
  forward=()
  [ -n "$skip" ] && forward+=(--skip "${skip// /,}")
  [ -n "$heights" ] && forward+=(--heights "$heights")
  [ -n "$threads" ] && forward+=(--threads "$threads")
  forward+=(--runs "$runs")
  if [ "$dry" = 1 ]; then echo "+ scripts/remote_server.sh $remote ${forward[*]}"; exit 0; fi
  exec "$(dirname "$0")/remote_server.sh" "$remote" ${forward[@]+"${forward[@]}"}
fi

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
  [ -f vega/core/Cargo.toml ] || run git submodule update --init --recursive
  run -C "$ROOT/vega" sh scripts/fetch-vega-prover.sh
  vega_fetched=1
}

if wanted pir; then
  section "pir: full protocol"
  fetch_vega
  env_heights=()
  [ -n "$heights" ] && env_heights=("PIR_BENCH_HEIGHTS=$heights")
  run "RUSTFLAGS=-C target-cpu=native" ${rayon[@]+"${rayon[@]}"} ${env_heights[@]+"${env_heights[@]}"} \
    cargo bench --package pirsona --features parallel-query --bench full_protocol
  done_parts+=(pir)
fi

if wanted database; then
  section "database: maintenance"
  fetch_vega
  env_heights=()
  if [ -n "$heights" ]; then
    # The sweep given here replaces both rescaling groups, so no height beyond the ones asked
    # for is built.
    env_heights=("PIR_MUTATION_HEIGHTS=$heights" "PIR_REMOVAL_HEIGHTS=$heights"
                 "PIR_RESCALING_HEIGHTS_SMALL=$heights" "PIR_RESCALING_HEIGHTS_LARGE=")
  fi
  run "RUSTFLAGS=-C target-cpu=native" ${rayon[@]+"${rayon[@]}"} ${env_heights[@]+"${env_heights[@]}"} \
    cargo bench --package pirsona --features parallel-query --bench database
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

# The same proofs in the browser, as on a client device: headless Chrome, 8 prover threads.
if wanted proofs; then
  section "proofs: Vega proofs in headless Chrome"
  build_e2e
  proof_heights=()
  # shellcheck disable=SC2086
  [ -n "$heights" ] && proof_heights=(--heights "$(echo $heights | tr ' ' ',')")
  run -C "$ROOT/e2e" node scripts/proofs.js --iterations "$vega_runs" ${proof_heights[@]+"${proof_heights[@]}"}
  done_parts+=(proofs)
fi

# The plot data reads scripts/latency.tex and network.tex; without a server run of this checkout
# they start as copies of the paper's tables, and scripts/.paper-pir-rows marks PIR rows that are
# still the paper's, which the plot data then leaves out.
stored_tables() {
  if [ ! -f scripts/latency.tex ] || [ ! -f scripts/network.tex ]; then
    for f in latency.tex network.tex; do
      run cp "results/paper/server/tables/$f" "scripts/$f"
    done
    run touch scripts/.paper-pir-rows
  fi
}
# The appendix's Noir proofs in the browser, as the Vega proofs above: the compiled circuits in
# e2e/noir/public/circuits/, barretenberg (UltraHonk) in headless Chrome, 8 prover threads.
# (benchmarks/zk-proof.mjs times them in Node instead and needs nargo; no step runs it.)
if wanted noir; then
  section "noir: Noir proofs in headless Chrome"
  build_e2e
  [ "$build" = 1 ] && run -C "$ROOT/e2e" npm run build:noir
  stored_tables
  noir_heights=()
  # shellcheck disable=SC2086
  [ -n "$heights" ] && noir_heights=(--heights "$(echo $heights | tr ' ' ',')")
  run -C "$ROOT/e2e" node scripts/proofs.js --prover noir --iterations "$vega_runs" ${noir_heights[@]+"${noir_heights[@]}"}
  done_parts+=(noir)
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

# Both on this machine. make server REMOTE=... runs these series with the system on the server
# and Chrome on the laptop instead (scripts/remote_server.sh); the paper's are measured that way.
if wanted e2e; then
  section "e2e: end to end, constrained link, Oblivious HTTP (all on this machine)"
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

# ---- tables, figures -------------------------------------------------------------

if wanted tables; then
  section "tables: LaTeX tables and plot data"
  py=python3
  if [ "$dry" = 0 ] && ! python3 -c 'import matplotlib' 2>/dev/null && [ "$fresh_zcash" = 1 ]; then
    # The Zcash script draws its figures with matplotlib (scripts/plotstyle.py).
    [ -d venv ] || run python3 -m venv venv
    run venv/bin/pip install --quiet -r scripts/requirements.txt
    py="$ROOT/venv/bin/python3"
  fi

  # Only this checkout's own runs: whatever the parts wrote, now or in an earlier invocation.
  if [ "$fresh_pir" = 1 ]; then
    # The PIR rows go into a copy of the stored tables, which also hold the Noir rows.
    stored_tables
    run "$py" scripts/full_protocol_to_latex.py --pir-only --cores "$cores"
    run rm -f scripts/.paper-pir-rows
  fi
  if [ "$fresh_zcash" = 1 ]; then
    zcash_heights=()
    # shellcheck disable=SC2206
    [ -n "$heights" ] && zcash_heights=(--heights $heights)
    run "$py" zcash-pir/scripts/zcash_pir_to_latex.py ${zcash_heights[@]+"${zcash_heights[@]}"}
  fi
  run rm -rf scripts/plots/data
  run mkdir -p scripts/plots/data
  run "$py" scripts/plots/gen_plot_data.py
  run "$py" scripts/database_to_csv.py
  run "$py" scripts/e2e_to_csv.py
  run "$py" scripts/numbers_to_tex.py
  done_parts+=(tables)
fi

if wanted figures; then
  section "figures"
  if [ "$dry" = 0 ] && ! command -v pdflatex >/dev/null 2>&1; then
    echo "pdflatex not found: skipping (the plot data is in scripts/plots/data/)"
  else
    run python3 scripts/plots/compare.py
    echo "figures: scripts/plots/build/compare.pdf, yours next to the paper's"
    done_parts+=(figures)
  fi
fi

printf '\nDone: %s\n' "${done_parts[*]:-nothing}"
if [ ${#failed[@]} -gt 0 ]; then
  printf 'Failed: %s\n' "${failed[*]}"
  exit 1
fi
