#!/usr/bin/env bash
# Installs what the server and phone steps need on a fresh Ubuntu 24.04 machine (for example an
# AWS instance), at the versions the Dockerfile pins. Run it from the repository, as a user with sudo:
#
#   scripts/setup-ubuntu.sh           # build tools, Rust, Node, wasm-pack, Caddy
#   scripts/setup-ubuntu.sh --tex     # also TeX, to build the figures on the server
#
# Afterwards: source ~/.cargo/env (or log in again), then make server or make phone.
set -euo pipefail

NODE_VERSION=24.15.0
WASM_PACK_VERSION=0.15.0
tex=0
[ "${1:-}" = "--tex" ] && tex=1

cd "$(dirname "$0")/.."

sudo apt-get update
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
  ca-certificates curl git xz-utils build-essential pkg-config libssl-dev clang cmake \
  python3 python3-venv python3-matplotlib tmux rsync caddy libcap2-bin
if [ "$tex" = 1 ]; then
  sudo DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    latexmk texlive-latex-base texlive-latex-recommended texlive-latex-extra texlive-pictures \
    texlive-science texlive-fonts-recommended
fi

# Caddy is started by the phone suite (e2e/scripts/suite.js) and by the end-to-end part of
# scripts/remote_server.sh, as this user: stop the
# system service the package starts and let the binary bind ports 80 and 443.
sudo systemctl disable --now caddy 2>/dev/null || true
sudo setcap cap_net_bind_service=+ep "$(readlink -f "$(command -v caddy)")"

# Node
if ! command -v node >/dev/null 2>&1 || [ "$(node -p 'process.versions.node.split(".")[0]')" -lt 22 ]; then
  case "$(dpkg --print-architecture)" in amd64) n=x64 ;; arm64) n=arm64 ;; *) echo "unsupported architecture" >&2; exit 1 ;; esac
  curl -fsSL "https://nodejs.org/dist/v${NODE_VERSION}/node-v${NODE_VERSION}-linux-${n}.tar.xz" | sudo tar -xJ -C /usr/local --strip-components=1
fi

# Rust, at the version of rust-toolchain.toml with the wasm target, and the nightly the
# multithreaded browser prover is built with (e2e: npm run build:vega-mt).
if ! command -v rustup >/dev/null 2>&1 && [ ! -x "$HOME/.cargo/bin/rustup" ]; then
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --default-toolchain none --profile minimal
fi
# shellcheck disable=SC1091
. "$HOME/.cargo/env"
rustup show active-toolchain || rustup toolchain install
rustup toolchain install nightly-2026-10-01 --profile minimal --component rust-src --target wasm32-unknown-unknown
command -v wasm-pack >/dev/null 2>&1 || cargo install wasm-pack --version "$WASM_PACK_VERSION" --locked

# The archive from Zenodo is no checkout, and has vega/ in it.
[ ! -e .git ] || git submodule update --init --recursive

echo
echo "Done. Run: source ~/.cargo/env   then   make server   or   make phone HOST=<ip-with-dashes>.sslip.io"
