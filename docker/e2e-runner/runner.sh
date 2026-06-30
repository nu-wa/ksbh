#!/usr/bin/env bash
# Runner entrypoint for the ksbh e2e test suite.
# Invoked by the orchestrator's batch/v1 Job with the test binary name as $1.
# Env vars (set by the orchestrator on the Job spec):
#   KSBH_E2E_TEST_NAME         — the test binary basename (e.g. k8s_baseline_e2e)
#   KSBH_E2E_HTTP_ADDR         — Service DNS URL for ksbh's HTTP listener
#   KSBH_E2E_HTTPS_ADDR        — Service DNS URL for ksbh's HTTPS listener
#   KSBH_E2E_TRUSTED_HTTP_ADDR  — Service DNS URL for the trusted-proxy ksbh (g4 only)
#   KSBH_E2E_TRUSTED_HTTPS_ADDR — Service DNS URL for the trusted-proxy ksbh (g4 only)
#   KSBH_E2E_METRICS_ADDR      — Service DNS URL for ksbh's prometheus listener
#   KSBH_E2E_PROFILING_ADDR    — Service DNS URL for ksbh's profiling listener
#   KSBH_E2E_NAMESPACE         — the group's namespace (e.g. e2e-g1-7h3a)
#
# TestStack-based tests need KSBH_E2E_NAMESPACE_SHARED=1 so they use the base
# namespace (== group namespace) instead of creating a unique per-stack namespace.
# We set it here unconditionally; non-TestStack tests ignore the var.

set -Eeuo pipefail

mkdir -p /results

test_name="${KSBH_E2E_TEST_NAME:-${1:-}}"
if [ -z "${test_name}" ]; then
    echo "runner.sh: KSBH_E2E_TEST_NAME (or positional $1) is required" >&2
    echo '{"exit_code":127,"test":"unknown"}' > /results/result.json
    exit 127
fi

binary="/usr/local/bin/tests/${test_name}"
if [ ! -x "${binary}" ]; then
    echo "runner.sh: test binary not found or not executable: ${binary}" >&2
    echo "runner.sh: contents of /usr/local/bin/tests/:" >&2
    ls -la /usr/local/bin/tests/ >&2
    echo "{\"exit_code\":127,\"test\":\"${test_name}\"}" > /results/result.json
    exit 127
fi

# Wait for ksbh to be ready in-cluster (via the metrics endpoint). This
# covers both CoreDNS propagation of the Service DNS record AND the ksbh
# pod's readiness. Timeout: 300s. On failure, dump diagnostics to /results/diag.log.
metrics_url="${KSBH_E2E_METRICS_ADDR:-}/metrics"
deadline=$(( $(date +%s) + 300 ))
ready=false
while [ "$(date +%s)" -lt "${deadline}" ]; do
    if curl --silent --show-error --max-time 5 --fail "${metrics_url}" >/dev/null 2>&1; then
        ready=true
        break
    fi
    sleep 2
done

if [ "${ready}" != "true" ]; then
    {
        echo "runner.sh: ksbh metrics endpoint not ready after 300s: ${metrics_url}"
        echo "--- namespace ${KSBH_E2E_NAMESPACE:-unknown} ---"
        kubectl get all -n "${KSBH_E2E_NAMESPACE:-default}" 2>&1 || true
        echo "--- ksbh pod describe ---"
        kubectl describe deploy/ksbh -n "${KSBH_E2E_NAMESPACE:-default}" 2>&1 || true
        echo "--- ksbh pod logs (last 100 lines) ---"
        kubectl logs -n "${KSBH_E2E_NAMESPACE:-default}" --tail=100 -l app.kubernetes.io/name=ksbh 2>&1 || true
    } > /results/diag.log
    echo '{"exit_code":1,"test":"'"${test_name}"'","reason":"ksbh_not_ready"}' > /results/result.json
    exit 1
fi

# Run the test binary. Output goes to the pod's stdout (which the
# orchestrator captures via `kubectl logs -f job/runner -n <ns>`).
echo "runner.sh: starting ${binary} --ignored --nocapture --test-threads=1"
set +e
"${binary}" --ignored --nocapture --test-threads=1
rc=$?
set -e

echo "{\"exit_code\":${rc},\"test\":\"${test_name}\"}" > /results/result.json
exit "${rc}"
