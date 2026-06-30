# syntax=docker/dockerfile:1.7
#
# e2e-runner: in-cluster test runner for ksbh e2e tests.
#
# This image must compile Linux test binaries in Docker. Host-built macOS
# binaries are not usable inside the in-cluster Linux runner.

ARG E2E_RUNNER_BUILDER_IMAGE=rust:1.92.0-bookworm
ARG CARGO_CHEF_VERSION=0.1.77

FROM ${E2E_RUNNER_BUILDER_IMAGE} AS chef

WORKDIR /build
ARG CARGO_CHEF_VERSION=0.1.77
RUN cargo install cargo-chef --version ${CARGO_CHEF_VERSION} --locked

FROM chef AS planner

WORKDIR /build/crates
COPY crates /build/crates
RUN cargo chef prepare --recipe-path /build/crates/recipe.json

FROM chef AS builder

RUN apt-get update -y \
    && apt-get install -y --no-install-recommends \
         cmake build-essential pkg-config libssl-dev curl \
    && rm -rf /var/lib/apt/lists/*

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

RUN set -eux; \
    case "$(dpkg --print-architecture)" in \
      amd64) rustup default 1.92.0-x86_64-unknown-linux-gnu ;; \
      arm64) rustup default 1.92.0-aarch64-unknown-linux-gnu ;; \
      *) echo "unsupported arch: $(dpkg --print-architecture)" >&2; exit 1 ;; \
    esac; \
    rustc --version

WORKDIR /build
COPY --from=planner /build/crates/recipe.json /build/crates/recipe.json
COPY crates /build/crates

WORKDIR /build/crates
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/build/target,id=ksbh-e2e-runner-target,sharing=locked \
    --mount=type=cache,target=/root/.cache/sccache,id=ksbh-e2e-runner-sccache,sharing=locked \
    --mount=type=secret,id=sccache_env,required=false \
    bash -c 'set -eu; \
      export CARGO_TARGET_DIR=/build/target; \
      if [ -f /run/secrets/sccache_env ]; then set -a; . /run/secrets/sccache_env; set +a; \
        export RUSTC_WRAPPER="$(command -v sccache)"; \
      elif [ -d /root/.cache/sccache ] && command -v sccache >/dev/null 2>&1; then \
        export RUSTC_WRAPPER="$(command -v sccache)"; export SCCACHE_DIR=/root/.cache/sccache; \
      fi; \
      cargo chef cook --manifest-path /build/crates/Cargo.toml \
        --recipe-path /build/crates/recipe.json \
        -p tests --tests'

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/build/target,id=ksbh-e2e-runner-target,sharing=locked \
    --mount=type=cache,target=/root/.cache/sccache,id=ksbh-e2e-runner-sccache,sharing=locked \
    --mount=type=secret,id=sccache_env,required=false \
    bash -c 'set -eu; \
      export CARGO_TARGET_DIR=/build/target; \
      if [ -f /run/secrets/sccache_env ]; then set -a; . /run/secrets/sccache_env; set +a; \
        export RUSTC_WRAPPER="$(command -v sccache)"; \
      elif [ -d /root/.cache/sccache ] && command -v sccache >/dev/null 2>&1; then \
        export RUSTC_WRAPPER="$(command -v sccache)"; export SCCACHE_DIR=/root/.cache/sccache; \
      fi; \
      cargo test -p tests --no-run \
        --test multiservice_e2e \
        --test config_reload_e2e \
        --test k8s_baseline_e2e \
        --test k8s_ingress_lifecycle_e2e \
        --test k8s_http_to_https_e2e \
        --test k8s_pow_http_e2e \
        --test k8s_robots_txt_e2e \
        --test k8s_static_content_e2e \
        --test k8s_trusted_proxies_e2e \
        --test k8s_websocket_e2e \
        --test two_hosts_isolated_e2e \
        --test cert_rotation_e2e'

RUN --mount=type=cache,target=/build/target,id=ksbh-e2e-runner-target,sharing=locked \
    mkdir -p /out/tests \
    && find /build/target/debug/deps -maxdepth 1 -type f -executable \
         \( -name 'multiservice_e2e-*' \
         -o -name 'config_reload_e2e-*' \
         -o -name 'k8s_baseline_e2e-*' \
         -o -name 'k8s_ingress_lifecycle_e2e-*' \
         -o -name 'k8s_http_to_https_e2e-*' \
         -o -name 'k8s_pow_http_e2e-*' \
         -o -name 'k8s_robots_txt_e2e-*' \
         -o -name 'k8s_static_content_e2e-*' \
         -o -name 'k8s_trusted_proxies_e2e-*' \
         -o -name 'k8s_websocket_e2e-*' \
         -o -name 'two_hosts_isolated_e2e-*' \
         -o -name 'cert_rotation_e2e-*' \) \
         -exec cp {} /out/tests/ \;

FROM debian:bookworm-slim AS runtime

ARG TARGETARCH
ARG KUBECTL_VERSION=1.33.1
ARG HELM_VERSION=3.18.4

RUN set -eux \
    && apt-get update \
    && apt-get install -y --no-install-recommends \
         bash ca-certificates curl openssl jq tini \
    && rm -rf /var/lib/apt/lists/* \
    && case "${TARGETARCH}" in \
         amd64) karch=linux-amd64; kkubectl=linux/amd64 ;; \
         arm64) karch=linux-arm64; kkubectl=linux/arm64 ;; \
         *) echo "unsupported TARGETARCH: ${TARGETARCH}" >&2; exit 1 ;; \
       esac \
    && curl -fsSLo /usr/local/bin/kubectl \
         https://dl.k8s.io/release/v${KUBECTL_VERSION}/bin/${kkubectl}/kubectl \
    && chmod +x /usr/local/bin/kubectl \
    && curl -fsSLo /tmp/helm.tgz \
         https://get.helm.sh/helm-v${HELM_VERSION}-${karch}.tar.gz \
    && tar -xzf /tmp/helm.tgz -C /tmp \
    && mv /tmp/${karch}/helm /usr/local/bin/helm \
    && chmod +x /usr/local/bin/helm

COPY --from=builder /out/tests/ /usr/local/bin/tests/
COPY docker/e2e-runner/runner.sh /usr/local/bin/runner.sh
RUN chmod -R +rx /usr/local/bin/tests \
    && chmod +x /usr/local/bin/runner.sh \
    && useradd -r -u 1000 -m -d /home/ksbh -s /bin/bash ksbh

USER ksbh
WORKDIR /home/ksbh
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/runner.sh"]
