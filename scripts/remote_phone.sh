#!/usr/bin/env bash
# Step 3 (the phone) with the system on a remote Ubuntu machine, from your own checkout:
#
#   scripts/remote_phone.sh ubuntu@203.0.113.7 [suite.js options]     # or: make phone REMOTE=...
#
# Over SSH it checks that the machine runs Ubuntu, copies this repository there (the commit
# checked out here, sent over SSH; it need not be pushed), installs the tools (scripts/setup-ubuntu.sh),
# builds e2e/ and starts the phone suite (e2e/scripts/suite.js --external) in tmux on it, so it
# survives a dropped connection. It prints the address to open on the phone and follows the suite's
# log; when the last series has ended it fetches the results into this checkout and builds
# compare.pdf:
#
#   e2e/results/<device>/h<height>-constrained-<transport>.json   the presence checks
#   results/<device>_vega_prove_results.json                      the Vega proofs alone
#   results/<device>_noir_prove_results.json                      the Noir proofs alone (appendix)
#   results/phone-run.log, results/phone-machine-info.json        the suite's log and the server
#
# The machine needs a public address with ports 80 and 443 open to the internet (HTTPS for the
# phone, certificates from Let's Encrypt). Its name is <address with dashes>.sslip.io, from the
# address its own network reports; PUBLIC_HOST=<name> sets another.
#
# Started again while the suite is going, it follows it again instead of starting another one;
# --fetch-only fetches what has been measured so far (also while the suite runs). Options after the
# host go to suite.js: --heights 20,22,24 on a small server, --skip-existing after an interruption, --from 26 to start further down the list,
# --series 28:relay,28:direct for exactly these. DEVICE=<name> (default iphone17pro-safari) names
# the phone. SSH_OPTS="-i key.pem" passes options to ssh; REMOTE_DIR (default pirsona, in the
# remote home) is where the clone goes.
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
dir="${REMOTE_DIR:-pirsona}"
device="${DEVICE:-iphone17pro-safari}"
read -r -a ssh_opts <<< "${SSH_OPTS:-}"
ssh_cmd=(ssh -o ServerAliveInterval=30 -o ServerAliveCountMax=6 ${ssh_opts[@]+"${ssh_opts[@]}"})
remote() { "${ssh_cmd[@]}" "$host" "$@"; }
say() { printf '\n=== %s ===\n' "$1"; }

# The remote job: its log, and its exit status once it has ended.
job="\$HOME/.pirsona-phone"
session=pirsona-phone

fetch() {
  say "fetching the results from $host"
  mkdir -p e2e/results results
  # tar over ssh: no rsync is needed on either side. Nothing measured yet: nothing to unpack.
  if remote "cd $dir && ls -d e2e/results/$device results/${device}_vega_prove_results.json results/${device}_noir_prove_results.json 2>/dev/null | tar cf - -T -" \
      > "$ROOT/results/.phone-results.tar" && tar tf results/.phone-results.tar | grep -q .; then
    tar xf results/.phone-results.tar
    tar tf results/.phone-results.tar | grep -v '/$' | sed 's/^/  /'
  else
    echo "  no results on $host yet"
  fi
  rm -f results/.phone-results.tar
  remote "cat $dir/results/machine-info.json" > results/phone-machine-info.json 2>/dev/null || rm -f results/phone-machine-info.json
  remote "cat $job/log" > results/phone-run.log 2>/dev/null || true
  say "plot data and comparison"
  make data
  if command -v pdflatex >/dev/null 2>&1; then python3 scripts/plots/compare.py; else echo "pdflatex not found: skipping compare.pdf"; fi
}

follow() {
  say "following the suite on $host (Ctrl-C stops following; the suite goes on, run this again to follow it)"
  local shown=0 lines status
  while :; do
    # A dropped connection is retried; the suite itself is in tmux on the server.
    if lines=$(remote "wc -l < $job/log 2>/dev/null || echo 0") 2>/dev/null; then
      lines=${lines//[^0-9]/}
      if [ "${lines:-0}" -gt "$shown" ]; then
        remote "sed -n '$((shown + 1)),${lines}p' $job/log" 2>/dev/null && shown=$lines
      fi
      status=$(remote "cat $job/status 2>/dev/null || true" 2>/dev/null || true)
      if [ -n "$status" ] && ! remote "tmux has-session -t $session 2>/dev/null"; then
        remote "sed -n '$((shown + 1)),\$p' $job/log" 2>/dev/null || true
        [ "$status" = 0 ] || { echo "the suite on $host failed (exit $status); its log: $host:.pirsona-phone/log" >&2; return 1; }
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
  *) echo "$host runs '$os'; the setup needs Ubuntu (24.04: scripts/setup-ubuntu.sh)" >&2; exit 1 ;;
esac

if remote "tmux has-session -t $session 2>/dev/null"; then
  echo "a suite is already going on $host; the address for the phone is in its log below"
  follow && fetch
  exit
fi
if remote "tmux has-session -t pirsona-server 2>/dev/null"; then
  echo "the server step (make server) is still running on $host: the two would share its cores and memory. Wait for it to end." >&2
  exit 1
fi
if remote "tmux has-session -t pirsona-e2e 2>/dev/null || tmux has-session -t pirsona-caddy 2>/dev/null"; then
  echo "the end-to-end part of make server is running on $host and holds ports 80 and 443. Wait for it to end." >&2
  exit 1
fi

# The phone needs HTTPS, and so a name: the machine's public address with dashes, under sslip.io.
public_host="${PUBLIC_HOST:-}"
if [ -z "$public_host" ]; then
  address=$(remote "curl -fsS --max-time 10 https://checkip.amazonaws.com" | tr -d '[:space:]')
  case "$address" in
    *.*.*.*) public_host="${address//./-}.sslip.io" ;;
    *) echo "could not find the public address of $host (got '$address'): pass PUBLIC_HOST=<address with dashes>.sslip.io" >&2; exit 1 ;;
  esac
fi
echo "public name: $public_host (ports 80 and 443 must be open to the internet)"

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
  scripts/setup-ubuntu.sh
  . \$HOME/.cargo/env
  mkdir -p results && python3 scripts/machine_info.py --out results/machine-info.json > /dev/null 2>&1 || true
  cd e2e && npm install && npm run build && npm run build:noir"

say "starting the phone suite on $host"
# Without options there is nothing to quote (printf would still print one empty argument, '').
quoted=""
[ ${#args[@]} -eq 0 ] || quoted=$(printf ' %q' "${args[@]}")
remote "set -e
  mkdir -p $job && rm -f $job/status && : > $job/log
  cat > $job/run.sh <<EOF
cd \$HOME/$dir/e2e && . \$HOME/.cargo/env
node scripts/suite.js --external --public-host $public_host --device $device$quoted > $job/log 2>&1
echo \\\$? > $job/status
EOF
  tmux new-session -d -s $session bash $job/run.sh"

printf '\nOn the phone, open  https://suite.%s  and press Start.\n' "$public_host"
follow && fetch
