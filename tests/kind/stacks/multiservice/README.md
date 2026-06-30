# S1 — multi-service single host

Reusable kind/e2e stack exercising a single Ingress whose host
(`s1.test.local`) serves three backends behind one ksbh instance, with one
ingress-scoped module (`proof-of-work`) and one global module (`robots-dot-txt`).

## Files (apply in this order)

| Prefix | File                    | Purpose |
| ------ | ----------------------- | ------- |
| 00     | `00-multiservice-web.yaml`        | `e2e-multiservice-web` Deployment + Service (httpbin on :8080, `-use-real-hostname`). |
| 00     | `00-multiservice-api.yaml`        | `e2e-multiservice-api` Deployment + Service (httpbin on :8080, `-use-real-hostname`). |
| 05     | `05-multiservice-robots-secret.yaml` | `multiservice-robots-secret` Secret with `content` for the global robots module. |
| 10     | `10-multiservice-pow-secret.yaml` | `multiservice-pow-secret` Secret with `secret` + `difficulty: "1"`. |
| 20     | `20-multiservice-modules.yaml`    | `multiservice-pow` (`proof-of-work`, ingress-scoped) + `multiservice-robots` (`robots-dot-txt`, global, secret-backed). |
| 30     | `30-multiservice-ingress.yaml`    | `multiservice-ingress` for `s1.test.local` → `/hostname` (Exact) + `/ws` (Prefix) + `/` (Prefix). |

## Pre-existing backends

`/ws` reuses the inline `e2e-websocket-probe` Deployment + Service
provisioned by `mise-tasks/e2e-kubernetes-provider`; apply S1 on top of an
already-bootstrapped kind cluster.

## Module chain

- `ksbh.rs/modules: multiservice-pow` on the Ingress — `proof-of-work` runs on this Ingress only.
- `multiservice-robots` is `global: true`, so `robots-dot-txt` attaches to every host; no
  annotation needed on the Ingress. Its `content` is sourced from
  `multiservice-robots-secret` via `secretRef`.

## Path semantics

The ingress uses httpbin-compatible paths so tests can observe per-pod
responses:

- `Exact /hostname` → `e2e-multiservice-api` (httpbin `/hostname` returns the pod
  hostname; with `-use-real-hostname` the value contains `e2e-multiservice-api`).
- `Prefix /` → `e2e-multiservice-web` (catch-all; httpbin responds on `/`, `/get`,
  `/post`, `/status/200`, etc.).
- `Prefix /ws` → `e2e-websocket-probe` (echoes text frames).

## Cleanup

All resources carry `test=s1`:

```sh
kubectl delete -n ksbh -l test=s1 all,secret,moduleconfiguration,ingress
```
