# syntax=docker/dockerfile:1.7
#
# Build context is the repository root. The workspace manifest and lock file live there.
# Stages: chef (toolchain + cargo-chef), planner (recipe), builder (cook deps, then build),
# runtime (non-root ksbh on debian).
ARG RELEASE_BUILDER_IMAGE=rust:1.100.1-slim-trixie
ARG CARGO_CHEF_VERSION=0.1.78
FROM ${RELEASE_BUILDER_IMAGE} AS chef
WORKDIR /build
ARG CARGO_CHEF_VERSION=0.1.78
RUN cargo install cargo-chef --version ${CARGO_CHEF_VERSION} --locked

FROM chef AS planner
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder

RUN apt-get update -y && apt-get install -y --no-install-recommends \
    pkg-config \
    libssl-dev \
    build-essential \
    cmake \
    curl \
  && rm -rf /var/lib/apt/lists/*

# Install sccache from prebuilt GitHub release. It wraps every rustc call. Version pinned; bump together with the SHA256s.
# Per-arch SHA256s from https://github.com/mozilla/sccache/releases/tag/v0.21.0
# (the .sha256 asset shipped alongside each tarball).
ARG SCCACHE_VERSION=0.21.0
ARG SCCACHE_SHA256_X86_64=178e37c0b0d48f8f95f72b6ea9e1f2c1327be93822dc98de36d25c851dc65c80
ARG SCCACHE_SHA256_AARCH64=3665b29aa28a6bf40eb13cbc559a0597822d3cf6c868015de1dacd8372266918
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

# Pin the rustup default toolchain to the container's actual arch, so cargo never
# cross-compiles through a misconfigured default.
RUN set -eux; \
    case "$(dpkg --print-architecture)" in \
      amd64) rustup default 1.100.1-x86_64-unknown-linux-gnu ;; \
      arm64) rustup default 1.100.1-aarch64-unknown-linux-gnu ;; \
      *) echo "unsupported arch: $(dpkg --print-architecture)" >&2; exit 1 ;; \
    esac; \
    rustc --version

# Module components are wasm32-wasip2 components, loaded by ksbh from /app/modules.
RUN rustup target add wasm32-wasip2

COPY --from=planner /build/recipe.json /build/recipe.json
# The patched Pingora crates named in `[patch.crates-io]` must exist for cook.
COPY ./vendor /build/vendor

# Every rustc call goes through sccache; its cache lives in a BuildKit cache mount, so it
# survives rebuilds on the same builder. Cargo's target dir is cached the same way.
ENV RUSTC_WRAPPER=sccache \
    SCCACHE_DIR=/root/.cache/sccache \
    CARGO_TARGET_DIR=/build/target

# Published images use `release`. CI tests with `fast`, which has no LTO and builds in much less time.
# sccache cannot cache incremental builds, and `fast` turns them on.
ARG PROFILE=release
# Cargo features of the ksbh binary, separated by commas. The `dev` betas set `profiling-pyroscope,profiling-heap`.
ARG FEATURES=
ENV CARGO_INCREMENTAL=0

# Cook the dependency graph first. This layer is reused until the recipe changes.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/build/target,id=ksbh-target,sharing=locked \
    --mount=type=cache,target=/root/.cache/sccache,id=ksbh-sccache,sharing=locked \
    cargo chef cook --profile ${PROFILE} ${FEATURES:+--features ${FEATURES}} --recipe-path /build/recipe.json -p ksbh

# The real sources come after cook: cook writes placeholder sources for the workspace members.
COPY ./Cargo.toml ./Cargo.lock /build/
COPY ./.cargo /build/.cargo
COPY ./crates /build/crates

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/build/target,id=ksbh-target,sharing=locked \
    --mount=type=cache,target=/root/.cache/sccache,id=ksbh-sccache,sharing=locked \
    set -eux; \
    cargo build --profile ${PROFILE} ${FEATURES:+--features ${FEATURES}} -p ksbh; \
    cargo build --release --target wasm32-wasip2 -p ban-list -p ip-filter -p oidc -p proof-of-work -p rate-limit -p robots-txt -p scanner; \
    mkdir -p /build/artifacts/modules; \
    cp /build/target/${PROFILE}/ksbh /build/artifacts/ksbh; \
    cp /build/target/wasm32-wasip2/release/ban_list.wasm \
       /build/target/wasm32-wasip2/release/ip_filter.wasm \
       /build/target/wasm32-wasip2/release/rate_limit.wasm \
       /build/target/wasm32-wasip2/release/robots_txt.wasm \
       /build/target/wasm32-wasip2/release/scanner.wasm \
       /build/target/wasm32-wasip2/release/oidc.wasm \
       /build/target/wasm32-wasip2/release/proof_of_work.wasm \
       /build/artifacts/modules/ && \
    sccache --show-stats

# The same Debian release as the builder, so the binary meets the libraries it was linked with.
FROM debian:trixie-slim

RUN apt-get update -y && apt-get install -y --no-install-recommends ca-certificates libssl3t64 && rm -rf /var/lib/apt/lists/*

# Unprivileged runtime user. ksbh needs no root: it listens on ports above 1024.
RUN groupadd --system --gid 10001 ksbh \
 && useradd --system --uid 10001 --gid ksbh --create-home --shell /usr/sbin/nologin ksbh

WORKDIR /app

# ksbh validates these paths at startup and refuses to start when they are missing.
RUN mkdir -p /app/modules /app/config /app/data/static \
 && chown -R ksbh:ksbh /app/config /app/data

COPY --from=builder /build/artifacts/ksbh /app/ksbh
COPY --from=builder /build/artifacts/modules/*.wasm /app/modules/

RUN chmod 0755 /app/ksbh && chmod 0644 /app/modules/*.wasm

USER 10001:10001

# The chart mounts ksbh.yaml and sets KSBH_CONFIG_FILE; no entrypoint script is needed.
ENTRYPOINT ["/app/ksbh"]
