#!/usr/bin/env bash

require_cmd() {
  local cmd="$1"
  if ! command -v "${cmd}" >/dev/null 2>&1; then
    echo "${cmd} is not installed or not in PATH" >&2
    exit 1
  fi
}

require_docker() {
  if ! command -v docker >/dev/null 2>&1; then
    echo "docker is not installed or not in PATH" >&2
    exit 1
  fi

  if ! docker info >/dev/null 2>&1; then
    echo "docker daemon is not available" >&2
    exit 1
  fi
}


require_kind() {
  if ! command -v kind >/dev/null 2>&1; then
    echo "kind is not installed or not in PATH" >&2
    exit 1
  fi
}

require_helm() {
  if ! command -v helm >/dev/null 2>&1; then
    echo "helm is not installed or not in PATH" >&2
    exit 1
  fi
}

require_kubectl() {
  if ! command -v kubectl >/dev/null 2>&1; then
    echo "kubectl is not installed or not in PATH" >&2
    exit 1
  fi
}

require_curl() {
  if ! command -v curl >/dev/null 2>&1; then
    echo "curl is not installed or not in PATH" >&2
    exit 1
  fi
}

kind_cluster_name() {
  printf '%s\n' "${KIND_CLUSTER_NAME:-ksbh-local-cluster}"
}

kind_cluster_config() {
  printf '%s\n' "${KIND_CLUSTER_CONFIG:-tests/kind/cluster-ci.yaml}"
}

kind_control_plane_container_name() {
  printf '%s-control-plane\n' "$(kind_cluster_name)"
}

kind_control_plane_is_running() {
  local container_name
  container_name="$(kind_control_plane_container_name)"
  local state
  state="$(
    docker inspect --format '{{.State.Status}}' "${container_name}" 2>/dev/null || true
  )"
  [ "${state}" = "running" ]
}

dump_kind_control_plane_diagnostics() {
  local container_name
  container_name="$(kind_control_plane_container_name)"

  echo "kind control-plane container status (${container_name}):" >&2
  docker ps -a --filter "name=^/${container_name}$" >&2 || true

  if docker inspect "${container_name}" >/dev/null 2>&1; then
    echo "kind control-plane inspect (${container_name}):" >&2
    docker inspect \
      --format 'status={{.State.Status}} exit={{.State.ExitCode}} oom_killed={{.State.OOMKilled}} error={{.State.Error}} started_at={{.State.StartedAt}} finished_at={{.State.FinishedAt}}' \
      "${container_name}" >&2 || true
    echo "kind control-plane logs (${container_name}, tail=200):" >&2
    docker logs --tail 200 "${container_name}" >&2 || true
  fi
}

ensure_kind_cluster() {
  local cluster_name
  local cluster_config
  cluster_name="$(kind_cluster_name)"
  cluster_config="$(kind_cluster_config)"

  if kind get clusters | grep -Fxq "${cluster_name}"; then
    echo "kind cluster '${cluster_name}' already exists"
    if ! kind_control_plane_is_running; then
      echo "kind cluster '${cluster_name}' exists but its control-plane container is not running" >&2
      dump_kind_control_plane_diagnostics
      return 1
    fi
    return 0
  fi

  kind create cluster --name "${cluster_name}" --config "${cluster_config}"

  if ! kind_control_plane_is_running; then
    echo "kind cluster '${cluster_name}' was created but its control-plane container is not running" >&2
    dump_kind_control_plane_diagnostics
    return 1
  fi
}

delete_kind_cluster() {
  local cluster_name
  cluster_name="$(kind_cluster_name)"

  if ! kind get clusters | grep -Fxq "${cluster_name}"; then
    echo "kind cluster '${cluster_name}' does not exist"
    return 0
  fi

  kind delete cluster --name "${cluster_name}"
}

release_image_name() {
  printf '%s\n' "${KSBH_RELEASE_IMAGE:-ksbh:release}"
}

release_image_repository() {
  printf '%s\n' "${KSBH_RELEASE_IMAGE_REPOSITORY:-ksbh}"
}

release_image_tag() {
  printf '%s\n' "${KSBH_RELEASE_IMAGE_TAG:-release}"
}

e2e_namespace() {
  printf '%s\n' "${KSBH_E2E_NAMESPACE:-ksbh}"
}

e2e_release_name() {
  printf '%s\n' "${KSBH_E2E_RELEASE_NAME:-ksbh}"
}

resolve_test_binary() {
  local deps_dir="$1"
  local prefix="$2"

  # Cargo emits three artefact families in deps/ with hashed suffixes:
  #   <name>-<hash>              → the executable (no extension)
  #   <name>-<hash>.d            → depfile
  #   <name>-<hash>.<rng>.rcgu.o → codegen unit
  # We only want the executable. The previous glob (excluding only .d/.rlib/.rmeta)
  # returned the alphabetically first .rcgu.o on macOS, which then failed
  # `chmod +x`/`exec` further down. Match exactly: name + dash + hex hash and
  # nothing else after it.
  #
  # We use a `for` loop instead of `find -regex` because BSD find's regex
  # semantics vary across macOS versions and the simple character class
  # approach broke silently (returned nothing). A case test in pure shell
  # is unambiguous.
  #
  # Return the most recently modified executable that matches. The
  # alphabetical-first behaviour that previously lived here picked a stale
  # binary from an earlier build when the deps/ directory accumulated
  # multiple `name-<hash>` executables, which silently ran the wrong code
  # (this is how the double-suffix bug survived a refactor that fixed it).
  local candidate
  local best=""
  local best_mtime=0
  for candidate in "${deps_dir}/${prefix}"-*; do
    if [ -f "${candidate}" ] && [[ "${candidate##*/}" =~ ^${prefix}-[0-9a-f]+$ ]]; then
      local mtime
      mtime="$(stat -f '%m' "${candidate}" 2>/dev/null || echo 0)"
      if [ "${mtime}" -gt "${best_mtime}" ]; then
        best="${candidate}"
        best_mtime="${mtime}"
      fi
    fi
  done
  if [ -n "${best}" ]; then
    printf '%s\n' "${best}"
    return 0
  fi
  return 1
}

wait_for_http_status() {
  local url="$1"
  local expected_status="$2"
  local timeout_secs="${3:-60}"
  local host_header="${4:-}"
  local start_ts
  local now_ts
  local status
  local curl_exit
  local body_file
  local err_file

  start_ts="$(date +%s)"
  body_file="/tmp/ksbh-curl-body.$$"
  err_file="/tmp/ksbh-curl-err.$$"

  while true; do
    curl_exit=0
    if [ -n "${host_header}" ]; then
      status="$(
        curl -k -sS \
          --connect-timeout 2 \
          --max-time 5 \
          -o "${body_file}" \
          -w '%{http_code}' \
          -H "Host: ${host_header}" \
          "${url}" \
          2>"${err_file}"
      )" || curl_exit=$?
    else
      status="$(
        curl -k -sS \
          --connect-timeout 2 \
          --max-time 5 \
          -o "${body_file}" \
          -w '%{http_code}' \
          "${url}" \
          2>"${err_file}"
      )" || curl_exit=$?
    fi

    if [ "${curl_exit}" -eq 0 ] && [ "${status}" = "${expected_status}" ]; then
      rm -f "${body_file}" "${err_file}"
      return 0
    fi

    now_ts="$(date +%s)"
    if [ $((now_ts - start_ts)) -ge "${timeout_secs}" ]; then
      echo "timed out waiting for ${url} to return ${expected_status}, last status was ${status}, curl exit was ${curl_exit}" >&2
      if [ -f "${err_file}" ]; then
        echo "last curl stderr:" >&2
        cat "${err_file}" >&2 || true
      fi
      if [ -f "${body_file}" ]; then
        echo "last response body:" >&2
        cat "${body_file}" >&2 || true
      fi
      rm -f "${body_file}" "${err_file}"
      return 1
    fi

    sleep 1
  done
}

# Resolve the ksbh-bench binary: honour an explicit override, then PATH,
# then the workspace debug build. Echoes the absolute path. Exits 3 on miss.
resolve_bench_bin() {
  if [[ -n "${KSBH_BENCH_BIN:-}" ]]; then
    if [[ ! -x "${KSBH_BENCH_BIN}" ]]; then
      echo "error: KSBH_BENCH_BIN points to a non-executable: ${KSBH_BENCH_BIN}" >&2
      exit 3
    fi
    printf '%s\n' "${KSBH_BENCH_BIN}"
    return 0
  fi
  if command -v ksbh-bench >/dev/null 2>&1; then
    command -v ksbh-bench
    return 0
  fi
  if [[ -x "crates/target/debug/ksbh-bench" ]]; then
    printf '%s\n' "crates/target/debug/ksbh-bench"
    return 0
  fi
  echo "error: ksbh-bench not found. Run 'mise run build-rust', install on PATH, or set KSBH_BENCH_BIN." >&2
  exit 3
}
