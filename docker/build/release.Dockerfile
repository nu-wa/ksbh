#
# syntax=docker/dockerfile:1.7
#
ARG RELEASE_BUILDER_IMAGE=rust:1.92.0-slim-bookworm
ARG CARGO_CHEF_VERSION=0.1.77
FROM ${RELEASE_BUILDER_IMAGE} AS chef
WORKDIR /build
ARG CARGO_CHEF_VERSION=0.1.77
RUN cargo install cargo-chef --version ${CARGO_CHEF_VERSION} --locked

FROM chef AS planner
WORKDIR /build/crates
COPY ./crates /build/crates
RUN cargo chef prepare --recipe-path /build/crates/recipe.json

FROM chef AS builder

WORKDIR /build

RUN apt-get update -y && apt-get install -y --no-install-recommends \
    pkg-config \
    libssl-dev \
    build-essential \
    cmake \
    curl \
  && rm -rf /var/lib/apt/lists/*

# Install sccache from prebuilt GitHub release so the buildx cache mount
# at /root/.cache/sccache (id=ksbh-sccache) can be used by the elif branch
# below. Version pinned to match the local-dev setup; bump both together.
# Per-arch SHA256s from https://github.com/mozilla/sccache/releases/tag/v0.15.0
# (the .sha256 asset shipped alongside each tarball).
ARG SCCACHE_VERSION=0.15.0
ARG SCCACHE_SHA256_X86_64=782d2b5dd7ae0a55ebe368ab258114d0928d019ac2d949ab85d5d02f3926709e
ARG SCCACHE_SHA256_AARCH64=3a6a3712b49da3d263bf2d30d702de4302793016019e800bfb81c0c69401d8f8
RUN set -eux; \
    case "$(dpkg --print-architecture)" in \
      amd64) SCCACHE_ARCH=x86_64-unknown-linux-musl; SCCACHE_SHA256="${SCCACHE_SHA256_X86_64}" ;; \
      arm64) SCCACHE_ARCH=aarch64-unknown-linux-musl; SCCACHE_SHA256="${SCCACHE_SHA256_AARCH64}" ;; \
      *) echo "unsupported arch: $(dpkg --print-architecture)" >&2; exit 1 ;; \
    esac; \
    curl -fsSL "https://github.com/mozilla/sccache/releases/download/v${SCCACHE_VERSION}/sccache-v${SCCACHE_VERSION}-${SCCACHE_ARCH}.tar.gz" \
      -o /tmp/sccache.tar.gz; \
    echo "${SCCACHE_SHA256}  /tmp/sccache.tar.gz" | sha256sum -c -; \
    tar -xzf /tmp/sccache.tar.gz -C /tmp; \
    install -m 0755 "/tmp/sccache-v${SCCACHE_VERSION}-${SCCACHE_ARCH}/sccache" /usr/local/bin/sccache; \
    rm -rf /tmp/sccache.tar.gz "/tmp/sccache-v${SCCACHE_VERSION}-${SCCACHE_ARCH}"; \
    sccache --version

# Pin the rustup default toolchain to the container's actual arch.
# The base image's rustup default may be misconfigured (e.g. inherited
# from a previous build environment on a different arch), which would
# cause cargo to cross-compile via the wrong rustc. Forcing the default
# to the host arch makes cargo build natively with no --target needed.
# This must run AFTER the sccache install (which uses rustc) and BEFORE
# the cook step (which also uses rustc).
RUN set -eux; \
    case "$(dpkg --print-architecture)" in \
      amd64) rustup default 1.92.0-x86_64-unknown-linux-gnu ;; \
      arm64) rustup default 1.92.0-aarch64-unknown-linux-gnu ;; \
      *) echo "unsupported arch: $(dpkg --print-architecture)" >&2; exit 1 ;; \
    esac; \
    rustc --version

COPY --from=planner /build/crates/recipe.json /build/crates/recipe.json
COPY ./crates /build/crates
ARG CARGO_CHEF_VERSION=0.1.77
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/build/target,id=ksbh-target,sharing=locked \
    --mount=type=cache,target=/root/.cache/sccache,id=ksbh-sccache,sharing=locked \
    --mount=type=secret,id=sccache_env,required=false \
    bash -c 'set -eu; \
      export CARGO_TARGET_DIR=/build/target; \
      if [ -f /run/secrets/sccache_env ]; then set -a; . /run/secrets/sccache_env; set +a; \
        export RUSTC_WRAPPER="$(command -v sccache)"; \
      elif [ -d /root/.cache/sccache ] && command -v sccache >/dev/null 2>&1; then \
        export RUSTC_WRAPPER="$(command -v sccache)"; export SCCACHE_DIR=/root/.cache/sccache; \
      fi; \
      cargo chef cook --release --manifest-path /build/crates/Cargo.toml \
      --recipe-path /build/crates/recipe.json \
      -p ksbh -p http_to_https -p proof-of-work -p rate-limit -p robots-txt -p oidc'
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/build/target,id=ksbh-target,sharing=locked \
    --mount=type=cache,target=/root/.cache/sccache,id=ksbh-sccache,sharing=locked \
    --mount=type=secret,id=sccache_env,required=false \
      bash -c 'set -eu; \
        export CARGO_TARGET_DIR=/build/target; \
        if [ -f /run/secrets/sccache_env ]; then set -a; . /run/secrets/sccache_env; set +a; \
          export RUSTC_WRAPPER="$(command -v sccache)"; \
        elif [ -d /root/.cache/sccache ] && command -v sccache >/dev/null 2>&1; then \
          export RUSTC_WRAPPER="$(command -v sccache)"; export SCCACHE_DIR=/root/.cache/sccache; \
        fi; \
        cargo build --release --manifest-path /build/crates/Cargo.toml -p ksbh -p http_to_https -p proof-of-work -p rate-limit -p robots-txt -p oidc; \
        mkdir -p /build/artifacts/modules; \
        cp /build/target/release/ksbh /build/artifacts/ksbh; \
        cp /build/target/release/*.so /build/artifacts/modules/'

FROM ubuntu:24.04

WORKDIR /app

RUN apt-get update -y && apt-get install -y --no-install-recommends ca-certificates libssl3t64 openssl && rm -rf /var/lib/apt/lists/*

RUN mkdir -p /app/modules /usr/lib/ksbh/modules /app/config

COPY --from=builder /build/artifacts/ksbh /app/ksbh
COPY --from=builder /build/artifacts/modules/*.so /usr/lib/ksbh/modules/
RUN echo "ksbh release image: /usr/lib/ksbh/modules/ contents:" && ls -la /usr/lib/ksbh/modules/ || (echo "ksbh release image: ERROR: /usr/lib/ksbh/modules/ is empty or missing" && exit 1)
COPY ./docker/build/release-entrypoint.sh /app/release-entrypoint.sh

RUN chmod +x /app/ksbh /app/release-entrypoint.sh

ENTRYPOINT ["/app/release-entrypoint.sh"]
