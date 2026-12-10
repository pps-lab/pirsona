#!/usr/bin/env bash
# Step 2 (the server) on a remote Ubuntu machine, from your own checkout:
#
#   scripts/remote_server.sh ubuntu@203.0.113.7 [run_all.sh options]     # or: make server REMOTE=...
#
# Over SSH it checks that the machine runs Ubuntu, copies this repository there (the commit
# checked out here, sent over SSH; it need not be pushed), installs the tools (scripts/setup-ubuntu.sh)
# and starts `scripts/run_all.sh --server [options]` in tmux on it, so the run survives a dropped
# connection. It then follows the run's log; when the run ends it fetches the results into this
# checkout and builds compare.pdf:
#
#   scripts/latency.tex, network.tex, mutations.tex   the PIR tables
#   zcash-pir/scripts/*.tex                           the Zcash comparison
#   target/criterion/database*                        the database maintenance benchmark
#   results/server-run.log, results/server-machine-info.json   the run's log and machine
#
# Started again while the run is going, it follows it again instead of starting another one;
# --fetch-only fetches the results of a finished run. SSH_OPTS="-i key.pem" passes options to ssh
# and rsync; REMOTE_DIR (default zk-passkeys, in the remote home) is where the clone goes.
set -euo pipefail

usage() { sed -n '2,/^set -euo/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'; }

host=""
fetch_only=0
args=()
while [ $# -gt 0 ]; do
  case "$1" in
    --fetch-only) fetch_only=1 ;;
    -h|--help) usage; exit 0 ;;
    *) if [ -z "$host" ]; then host="$1"; else args+=("$1"); fi ;;
  esac
  shift
done
[ -n "$host" ] || { usage >&2; exit 2; }

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
dir="${REMOTE_DIR:-zk-passkeys}"
read -r -a ssh_opts <<< "${SSH_OPTS:-}"
ssh_cmd=(ssh -o ServerAliveInterval=30 -o ServerAliveCountMax=6 ${ssh_opts[@]+"${ssh_opts[@]}"})
remote() { "${ssh_cmd[@]}" "$host" "$@"; }
say() { printf '\n=== %s ===\n' "$1"; }

# The remote job: its log, the commit it runs, and its exit status once it has ended.
job="\$HOME/.pirsona-server"
session=pirsona-server

fetch() {
  say "fetching the results from $host"
  mkdir -p target/criterion
  # tar over ssh: Criterion's directory names have spaces, and no rsync is needed on either side.
  remote "cd $dir && ls -d scripts/latency.tex scripts/network.tex scripts/mutations.tex scripts/.paper-pir-rows \
      zcash-pir/scripts/*.tex 'target/criterion/database '* 2>/dev/null | tar cf - -T -" \
    > "$ROOT/target/.server-results.tar"
  # PIR rows that are still the paper's (a run without the pir part) stay marked as such.
  tar tf target/.server-results.tar | grep -q '^scripts/latency.tex$' && rm -f scripts/.paper-pir-rows
  tar xf target/.server-results.tar
  tar tf target/.server-results.tar | sed 's/^/  /' | grep -v '^  target/criterion/database [^/]*/.' || true
  rm -f target/.server-results.tar
  remote "cat $dir/results/machine-info.json" > results/server-machine-info.json 2>/dev/null || rm -f results/server-machine-info.json
  remote "cat $job/log" > results/server-run.log 2>/dev/null || true
  say "plot data and comparison"
  make data
  if command -v pdflatex >/dev/null 2>&1; then python3 scripts/plots/compare.py; else echo "pdflatex not found: skipping compare.pdf"; fi
}

follow() {
  say "following the run on $host (Ctrl-C stops following; the run goes on, run this again to follow it)"
  local shown=0 lines status
  while :; do
    # A dropped connection is retried; the run itself is in tmux on the server.
    if lines=$(remote "wc -l < $job/log 2>/dev/null || echo 0") 2>/dev/null; then
      lines=${lines//[^0-9]/}
      if [ "${lines:-0}" -gt "$shown" ]; then
        remote "sed -n '$((shown + 1)),${lines}p' $job/log" 2>/dev/null && shown=$lines
      fi
      status=$(remote "cat $job/status 2>/dev/null || true" 2>/dev/null || true)
      if [ -n "$status" ] && ! remote "tmux has-session -t $session 2>/dev/null"; then
        remote "sed -n '$((shown + 1)),\$p' $job/log" 2>/dev/null || true
        [ "$status" = 0 ] || { echo "the run on $host failed (exit $status); its log: $host:.pirsona-server/log" >&2; return 1; }
        return 0
      fi
    fi
    sleep 30
  done
}

if [ "$fetch_only" = 1 ]; then fetch; exit 0; fi

say "checking $host"
os=$(remote '. /etc/os-release && echo "$ID $VERSION_ID"')
case "$os" in
  ubuntu\ *) echo "$host runs Ubuntu ${os#ubuntu }" ;;
  *) echo "$host runs '$os'; the server step needs Ubuntu (24.04: scripts/setup-ubuntu.sh)" >&2; exit 1 ;;
esac

if remote "tmux has-session -t $session 2>/dev/null"; then
  echo "a run is already going on $host"
  follow && fetch
  exit
fi

# The server runs the commit checked out here. It goes there over SSH as a git bundle, so the
# commit need not be pushed and the server needs no access to the repository; the vega submodule
# is fetched from its public repository.
commit=$(git rev-parse HEAD)
git diff --quiet HEAD || echo "note: uncommitted changes here are not part of the run on $host"

say "setting up $host at $(git rev-parse --short HEAD)"
git bundle create -q "$ROOT/.git/pirsona-commit.bundle" HEAD
remote "cat > .pirsona-commit.bundle" < "$ROOT/.git/pirsona-commit.bundle"
rm -f "$ROOT/.git/pirsona-commit.bundle"
# -t: setup-ubuntu.sh uses sudo, which may ask for a password.
"${ssh_cmd[@]}" -t "$host" "set -e
  command -v git >/dev/null || { sudo apt-get update && sudo apt-get install -y git; }
  [ -d $dir/.git ] || git init -q $dir
  cd $dir && git fetch -q \$HOME/.pirsona-commit.bundle HEAD && git checkout -q --detach $commit && git submodule update --init --recursive
  scripts/setup-ubuntu.sh"

say "starting scripts/run_all.sh --server ${args[*]:-} on $host"
# Without options there is nothing to quote (printf would still print one empty argument, '').
quoted=""
[ ${#args[@]} -eq 0 ] || quoted=$(printf ' %q' "${args[@]}")
remote "set -e
  mkdir -p $job && rm -f $job/status && : > $job/log
  cat > $job/run.sh <<EOF
cd \$HOME/$dir && . \$HOME/.cargo/env
scripts/run_all.sh --server$quoted > $job/log 2>&1
echo \\\$? > $job/status
EOF
  tmux new-session -d -s $session bash $job/run.sh"
follow && fetch
