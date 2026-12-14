#!/usr/bin/env bash
# Step 2 (the server) on a remote Ubuntu machine, from your own checkout:
#
#   scripts/remote_server.sh ubuntu@203.0.113.7 [run_all.sh options]     # or: make server REMOTE=...
#
# Over SSH it checks that the machine runs Ubuntu, copies this repository there (the commit
# checked out here, sent over SSH; it need not be pushed) and installs the tools
# (scripts/setup-ubuntu.sh). Then, one after the other:
#
# 1. The server benchmarks: `scripts/run_all.sh --server [options]` in tmux on the server, so the
#    run survives a dropped connection. This follows the run's log and, when it ends, fetches:
#
#      scripts/latency.tex, network.tex, mutations.tex   the PIR tables
#      target/criterion/full_protocol_*                  the PIR benchmark's estimates
#      zcash-pir/scripts/*.tex                           the Zcash comparison
#      target/criterion/database*                        the database maintenance benchmark
#      results/server-run.log                            the run's log
#
# 2. The end-to-end presence checks: the system runs on the server, the browser here. For each
#    series the server starts the deployment (PIR service, app server, Oblivious HTTP relay, the
#    shaped link; e2e/scripts/run-local.js) behind Caddy for HTTPS, at
#    <address with dashes>.sslip.io, and e2e/scripts/bench.js here drives headless Chrome against
#    it -> e2e/results/laptop-chrome/h<height>-<profile>-<transport>.json. One series per height
#    through the relay on the constrained link, 2^20 to 2^28 (the appendix's laptop figure;
#    the heights of --heights, or E2E_HEIGHTS="20 22"), and at 2^20 also direct and unshaped. Needs ports 80 and 443
#    of the server open to the internet, and Node and Chrome here.
#
# Both end with results/server-machine-info.json (the server), the plot data and compare.pdf.
# --skip e2e leaves out the second; --skip pir,database,zcash runs only the second.
#
# Started again while the benchmarks run, it follows them again instead of starting another run;
# --fetch-only fetches the results of a finished run. SSH_OPTS="-i key.pem" passes options to ssh;
# REMOTE_DIR (default pirsona, in the remote home) is where the clone goes.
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

# What runs: the parts of run_all.sh --server that are not skipped, and the end-to-end series
# (this script's own part, e2e). --runs is the number of presence checks per series.
skipped=" "
runs=10
e2e_heights="20 22 24 26 28" # the end-to-end series' heights: those of --heights, else all
for ((i = 0; i < ${#args[@]}; i++)); do
  case "${args[$i]}" in
    --skip) skipped+="${args[$((i + 1))]//,/ } " ;;
    --skip=*) v="${args[$i]#--skip=}"; skipped+="${v//,/ } " ;;
    --runs) runs="${args[$((i + 1))]}" ;;
    --heights) e2e_heights="${args[$((i + 1))]}" ;;
  esac
done
benchmarks=0
for p in pir database zcash; do case "$skipped" in *" $p "*) ;; *) benchmarks=1 ;; esac; done
e2e_wanted=1
case "$skipped" in *" e2e "*) e2e_wanted=0 ;; esac
# The remote run_all.sh knows no e2e part in --server (it is this script's); drop it from --skip.
remote_args=()
for ((i = 0; i < ${#args[@]}; i++)); do
  case "${args[$i]}" in
    --skip|--skip=*)
      if [ "${args[$i]}" = --skip ]; then v="${args[$((i + 1))]}"; i=$((i + 1)); else v="${args[$i]#--skip=}"; fi
      v=$(printf '%s' ",$v," | sed 's/,e2e,/,/g; s/^,//; s/,$//')
      [ -z "$v" ] || remote_args+=(--skip "$v") ;;
    *) remote_args+=("${args[$i]}") ;;
  esac
done

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
dir="${REMOTE_DIR:-pirsona}"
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
  remote "cd $dir && ls -d scripts/latency.tex scripts/network.tex scripts/mutations.tex zcash-pir/scripts/*.tex \
      target/criterion/full_protocol_h_*/*/new/estimates.json 'target/criterion/database '* 2>/dev/null | tar cf - -T -" \
    > "$ROOT/target/.server-results.tar"
  tar xf target/.server-results.tar
  tar tf target/.server-results.tar | sed 's/^/  /' | grep -v '^  target/criterion/database [^/]*/.' || true
  rm -f target/.server-results.tar
  remote "cat $dir/results/machine-info.json" > results/server-machine-info.json 2>/dev/null || rm -f results/server-machine-info.json
  remote "cat $job/log" > results/server-run.log 2>/dev/null || true
}

plots() {
  say "plot data and comparison"
  make data
  if command -v pdflatex >/dev/null 2>&1; then python3 scripts/plots/compare.py; else echo "pdflatex not found: skipping compare.pdf"; fi
}

# ---- end to end: the deployment on $host, headless Chrome here ----
e2e_job="\$HOME/.pirsona-e2e"
e2e_session=pirsona-e2e
caddy_session=pirsona-caddy

# Stops this part's deployment and Caddy on $host. run-local.js stops its three services on
# Ctrl-C; what is left after that (a dropped session) is killed.
e2e_stop() {
  local caddy=""
  [ "${1:-}" != all ] || caddy="tmux kill-session -t $caddy_session 2>/dev/null || true"
  remote "tmux send-keys -t $e2e_session C-c 2>/dev/null || true
    for i in \$(seq 20); do tmux has-session -t $e2e_session 2>/dev/null || break; sleep 0.5; done
    tmux kill-session -t $e2e_session 2>/dev/null || true
    pkill -x pir-server 2>/dev/null || true
    pkill -f 'scripts/(run-local|dev-ohttp-relay)[.]js' 2>/dev/null || true
    pkill -f 'node server[.]js' 2>/dev/null || true
    $caddy" >/dev/null 2>&1 || true
}

e2e() {
  say "end to end: the system on $host, headless Chrome here"
  if remote "tmux has-session -t pirsona-phone 2>/dev/null"; then
    echo "the phone suite (make phone) is running on $host and holds ports 80 and 443: wait for it to end" >&2
    return 1
  fi
  local address public_host
  address=$(remote "curl -fsS --max-time 10 https://checkip.amazonaws.com" | tr -d '[:space:]')
  case "$address" in
    *.*.*.*) public_host="${PUBLIC_HOST:-${address//./-}.sslip.io}" ;;
    *) [ -n "${PUBLIC_HOST:-}" ] || { echo "could not find the public address of $host (got '$address'): pass PUBLIC_HOST=<address with dashes>.sslip.io" >&2; return 1; }
       public_host="$PUBLIC_HOST" ;;
  esac
  echo "public name: $public_host (ports 80 and 443 must be open to the internet)"

  say "building the system on $host"
  remote "set -e; cd $dir && . \$HOME/.cargo/env
    mkdir -p results && python3 scripts/machine_info.py --out results/machine-info.json > /dev/null 2>&1 || true
    cd e2e && npm install --no-audit --no-fund && npm run build"

  trap 'e2e_stop all' EXIT
  e2e_stop all
  local failed=() height transport profile
  for height in ${E2E_HEIGHTS:-$e2e_heights}; do
    for transport in direct relay; do
      for profile in unshaped constrained; do
        # Above 2^20 only the figure's series: through the relay, on the constrained link.
        if [ "$height" != 20 ] && [ "$transport-$profile" != relay-constrained ]; then continue; fi
        say "2^$height, $transport, $profile: starting the deployment on $host"
        remote "mkdir -p $e2e_job && : > $e2e_job/deploy.log
          tmux new-session -d -s $e2e_session 'cd \$HOME/$dir/e2e && exec node scripts/run-local.js --height $height --profile $profile --public-host $public_host > \$HOME/.pirsona-e2e/deploy.log 2>&1'"
        # Ready once the services are up and the PIR service has the credential set (minutes at 2^24).
        until remote "grep -q '^Ready[.]' $e2e_job/deploy.log"; do
          if ! remote "tmux has-session -t $e2e_session 2>/dev/null"; then
            remote "tail -30 $e2e_job/deploy.log" >&2 || true
            echo "the deployment on $host stopped while starting" >&2
            return 1
          fi
          sleep 5
        done
        # Caddy, once: the Caddyfile (written by run-local.js) is the same for every series.
        if ! remote "tmux has-session -t $caddy_session 2>/dev/null"; then
          remote "tmux new-session -d -s $caddy_session 'cd \$HOME/$dir/e2e && exec caddy run --config Caddyfile.local --adapter caddyfile > \$HOME/.pirsona-e2e/caddy.log 2>&1'"
        fi
        # HTTPS answers from here once Caddy has the certificates (the first time, up to a minute).
        local tries=0
        until curl -fsS --max-time 10 -o /dev/null "https://$public_host/v1/merkle-root" \
            && curl -sS --max-time 10 -o /dev/null "https://relay.$public_host/"; do
          tries=$((tries + 1))
          if [ "$tries" -gt 60 ]; then
            remote "tail -20 $e2e_job/caddy.log" >&2 || true
            echo "https://$public_host does not answer from here: are ports 80 and 443 open to the internet?" >&2
            return 1
          fi
          sleep 5
        done
        say "2^$height, $transport, $profile: presence checks in headless Chrome here"
        (cd e2e && node scripts/bench.js --url "https://$public_host" --height "$height" --transport "$transport" \
           --profile "$profile" --runs "$runs" --device laptop-chrome) || failed+=("2^$height $transport $profile")
        e2e_stop
      done
    done
  done
  e2e_stop all
  trap - EXIT
  remote "cat $dir/results/machine-info.json" > results/server-machine-info.json 2>/dev/null || rm -f results/server-machine-info.json
  if [ ${#failed[@]} -gt 0 ]; then
    echo "end-to-end series with failed runs: ${failed[*]} (the results files list each run's error)" >&2
    return 1
  fi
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

if [ "$fetch_only" = 1 ]; then fetch; plots; exit 0; fi

# The end-to-end part drives this machine's Chrome, after the benchmarks (hours): check it first.
if [ "$e2e_wanted" = 1 ]; then
  command -v node >/dev/null 2>&1 || { echo "the end-to-end part needs Node here (bench.js drives this machine's Chrome); install it, or SKIP=e2e" >&2; exit 1; }
  python3 -c 'import sys; sys.path.insert(0, "scripts"); import machine_info; sys.exit(0 if machine_info.find_chrome() else 1)' \
    || { echo "the end-to-end part needs Chrome here (CHROME_PATH=... if it is elsewhere); install it, or SKIP=e2e" >&2; exit 1; }
fi

say "checking $host"
os=$(remote '. /etc/os-release && echo "$ID $VERSION_ID"')
case "$os" in
  ubuntu\ *) echo "$host runs Ubuntu ${os#ubuntu }" ;;
  *) echo "$host runs '$os'; the server step needs Ubuntu (24.04: scripts/setup-ubuntu.sh)" >&2; exit 1 ;;
esac

status=0
if remote "tmux has-session -t $session 2>/dev/null"; then
  echo "a run is already going on $host"
  follow && fetch || status=$?
  [ "$status" != 0 ] || [ "$e2e_wanted" = 0 ] || e2e || status=$?
  plots
  exit "$status"
fi

# The server runs the commit checked out here. It goes there over SSH as a git bundle, so the
# commit need not be pushed and the server needs no access to the repository; the vega submodule
# is fetched from its public repository.
if [ -e "$ROOT/.git" ]; then
  commit=$(git rev-parse HEAD)
  git diff --quiet HEAD || echo "note: uncommitted changes here are not part of the run on $host"

  say "setting up $host at $(git rev-parse --short HEAD)"
  git bundle create -q "$ROOT/.git/pirsona-commit.bundle" HEAD
  remote "cat > .pirsona-commit.bundle" < "$ROOT/.git/pirsona-commit.bundle"
  rm -f "$ROOT/.git/pirsona-commit.bundle"
  get_code="command -v git >/dev/null || { sudo apt-get update && sudo apt-get install -y git; }
  [ -d $dir/.git ] || git init -q $dir
  cd $dir
  git fetch -q \$HOME/.pirsona-commit.bundle HEAD
  # Fails, and with it the run, if files changed on the server stand in the way.
  git checkout -q --detach $commit
  git submodule update --init --recursive"
else
  # Without a checkout (the archive from Zenodo) there is no commit: the files here go as they
  # are, vega/ included, without what was built or installed here.
  say "setting up $host from the files here"
  COPYFILE_DISABLE=1 tar -czf - --exclude ./target --exclude ./vega/target --exclude ./vega/third_party \
      --exclude node_modules --exclude ./venv . \
    | remote "mkdir -p $dir && tar -xzf - -C $dir"
  get_code="cd $dir"
fi
# -t: setup-ubuntu.sh uses sudo, which may ask for a password.
"${ssh_cmd[@]}" -t "$host" "set -e
  $get_code
  scripts/setup-ubuntu.sh"

if [ "$benchmarks" = 1 ]; then
  say "starting scripts/run_all.sh --server ${remote_args[*]:-} on $host"
  # Without options there is nothing to quote (printf would still print one empty argument, '').
  quoted=""
  [ ${#remote_args[@]} -eq 0 ] || quoted=$(printf ' %q' "${remote_args[@]}")
  remote "set -e
    mkdir -p $job && rm -f $job/status && : > $job/log
    cat > $job/run.sh <<EOF
cd \$HOME/$dir && . \$HOME/.cargo/env
scripts/run_all.sh --server$quoted > $job/log 2>&1
echo \\\$? > $job/status
EOF
    tmux new-session -d -s $session bash $job/run.sh"
  follow && fetch || status=$?
fi
[ "$status" != 0 ] || [ "$e2e_wanted" = 0 ] || e2e || status=$?
plots
exit "$status"
