# Toolchain for evaluating the artifact, at the versions the stored results were produced with.
# The image holds no code: mount a fresh clone (with its vega submodule) at /artifact.
#
#   docker build -t pirsona-artifact .
#   docker run --rm -v "$PWD":/artifact pirsona-artifact scripts/run_all.sh --laptop
#   docker run --rm -it -v "$PWD":/artifact pirsona-artifact bash
#
# Use a clone that has not been built on the host: node_modules and target/ hold binaries for
# the platform that built them. The PIR benchmarks use the host's CPU features (AVX512) and
# memory as they are; give the container all cores and enough memory for the tree heights you run.
# trixie: the wasm-bindgen binaries wasm-pack downloads on arm64 need glibc 2.38 or newer.
FROM debian:trixie-slim

ARG NODE_VERSION=24.15.0
ARG WASM_PACK_VERSION=0.15.0
ARG NOIR_VERSION=1.0.0-beta.5
# Set to 0 to leave out TeX (about 1 GB); the figures part of run_all.sh is then skipped.
ARG WITH_TEX=1

ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
      ca-certificates curl git xz-utils build-essential pkg-config libssl-dev clang cmake \
      python3 python3-venv python3-matplotlib chromium \
    && if [ "$WITH_TEX" = 1 ]; then apt-get install -y --no-install-recommends \
      latexmk texlive-latex-base texlive-latex-recommended texlive-latex-extra texlive-pictures \
      texlive-science texlive-fonts-recommended poppler-utils; fi \
    && rm -rf /var/lib/apt/lists/*

# Node
RUN arch="$(dpkg --print-architecture)" && case "$arch" in amd64) n=x64 ;; arm64) n=arm64 ;; *) echo "unsupported: $arch" >&2; exit 1 ;; esac \
    && curl -fsSL "https://nodejs.org/dist/v${NODE_VERSION}/node-v${NODE_VERSION}-linux-${n}.tar.xz" | tar -xJ -C /usr/local --strip-components=1

# Rust, at the version of rust-toolchain.toml, with the wasm target
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:/root/.nargo/bin:$PATH
RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --default-toolchain none --profile minimal
WORKDIR /setup
COPY rust-toolchain.toml .
RUN rustup show active-toolchain || rustup toolchain install
# The multithreaded prover (e2e, npm run build:vega-mt) rebuilds the standard library with atomics.
RUN rustup toolchain install nightly-2026-10-01 --profile minimal --component rust-src --target wasm32-unknown-unknown
RUN cargo install wasm-pack --version "${WASM_PACK_VERSION}" --locked

# Noir, with the fix its sha256 library needs at this version (README, "Setup"). The library is
# fetched by the first compile, so compile the circuits once here and patch the cached copy.
RUN curl -L https://raw.githubusercontent.com/noir-lang/noirup/main/install | bash \
    && /root/.nargo/bin/noirup -v "${NOIR_VERSION}"
COPY circuits circuits
COPY accumulator-circuit accumulator-circuit
RUN (cd circuits && nargo check || true) \
    && sed -i 's/let (msg_block) = build_msg_block/let msg_block = build_msg_block/' \
         "$HOME/nargo/github.com/noir-lang/sha256/v0.3.0/src/sha256/tests.nr" \
    && (cd circuits && nargo compile) && (cd accumulator-circuit && nargo compile)

# The mounted checkout belongs to the host's user.
RUN git config --system --add safe.directory '*'

ENV CHROME_PATH=/usr/bin/chromium
WORKDIR /artifact
CMD ["scripts/run_all.sh", "--help"]
