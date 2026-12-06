# obs-rust development container (E17S3 / P0-12.3): a reproducible shell for
# the Rust workspace and the conformance suite (test/conformance/run.sh).
#
# Distro + apt set: the CI conformance job (.github/workflows/rust.yml runs on
# ubuntu-latest = Ubuntu 26.04) plus the base tools the CI runner image already
# has (docs/rust-rewrite/BUILDING.md, "Conformance subset"). This is NOT a full
# OBS build environment: no FFmpeg/x264/Qt6 — see the doc's optional full-build
# section.
FROM ubuntu:26.04

ENV DEBIAN_FRONTEND=noninteractive

# Conformance apt set: the CI job's list, byte-identical, plus the base tools
# (build-essential, git, python3) the CI runner image ships; curl +
# ca-certificates install rustup below.
RUN apt-get update \
    && apt-get install -y \
        build-essential cmake pkg-config python3 git \
        uthash-dev uuid-dev zlib1g-dev \
        libcurl4-openssl-dev libglib2.0-dev libpulse-dev \
        ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*

# simde (pinned): the same commit the CI conformance job checks out.
RUN git clone -q https://github.com/simd-everywhere/simde.git /opt/simde \
    && cd /opt/simde && git checkout -q 24fa5420cd413621648063f04a09fa35c7afacf7

# jansson 2.15.1 (pinned): built from source exactly as CI — the spec (S-014
# §6.2) pins jansson 2.15.1 semantics (shortest round-trip reals), which distro
# packages do not provide.
RUN git clone -q --depth 1 --branch v2.15.1 https://github.com/akheron/jansson.git /tmp/jansson \
    && cmake -S /tmp/jansson -B /tmp/jansson/build -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_INSTALL_PREFIX=/opt/jansson \
    && cmake --build /tmp/jansson/build -j"$(nproc)" \
    && cmake --install /tmp/jansson/build \
    && rm -rf /tmp/jansson

# CONFORMANCE_EXTRA_CFLAGS for the run.sh check/swap steps (the CI equivalent).
# The glib include paths are computed at build time (architecture-dependent).
RUN set -eux; \
    glib_cflags="$(pkg-config --cflags glib-2.0 gio-2.0)"; \
    printf 'export CONFORMANCE_EXTRA_CFLAGS="-I/opt/simde -I/opt/jansson/include -L/opt/jansson/lib %s"\n' \
        "$glib_cflags" > /etc/profile.d/conformance.sh

# Non-root user; uid 1000 = the dev host uid, so the bind-mounted workspace
# files are owned by the container user.
RUN useradd -m -u 1000 -s /bin/bash dev

# rustup + the rust-toolchain.toml toolchain (channel "stable", rustfmt +
# clippy) preinstalled, so the first `cargo test` does not download a
# toolchain.
COPY rust-toolchain.toml /tmp/toolchain/rust-toolchain.toml
RUN env HOME=/home/dev sh -c \
        'curl --proto "=https" --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable' \
    && env HOME=/home/dev sh -c '. "$HOME/.cargo/env" && cd /tmp/toolchain && cargo --version' \
    && rm -rf /tmp/toolchain

ENV PATH="/home/dev/.cargo/bin:${PATH}"

WORKDIR /workspace
RUN chown -R dev:dev /workspace

USER dev
