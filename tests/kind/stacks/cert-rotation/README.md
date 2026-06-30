# S7 — TLS cert rotation

Reusable kind/e2e stack exercising TLS termination and Secret rotation. A
single Ingress references a TLS Secret; the test rotates that Secret and
asserts the rotated cert is served.

## Files (apply in this order)

| Prefix | File                    | Purpose |
| ------ | ----------------------- | ------- |
| 00     | `00-cert-rotation-ingress.yaml`    | `cert-rotation-ingress` for `s7.test.local` → `e2e-httpbin`, with `spec.tls` referencing `cert-rotation-tls-cert`. |
| 10     | `10-cert-rotation-tls-secret.yaml` | `cert-rotation-tls-cert` Secret, `type: kubernetes.io/tls`. Stub values; the test overwrites via `TestStack::upsert_tls_secret` before asserting. |

## Pre-existing backends

This stack does NOT bring its own backends. Routing goes to the shared
`e2e-httpbin` Service (port 80) provisioned by the parent e2e fixture;
apply S7 on top of an already-bootstrapped kind cluster.

## Placeholder Secret caveat

`10-cert-rotation-tls-secret.yaml` ships with empty `tls.crt` / `tls.key`. The
Ingress will fail to reconcile until the test calls
`stack.upsert_tls_secret("cert-rotation-tls-cert", cert_pem, key_pem)` to populate
the Secret. Apply stack → upsert TLS → then assert the cert is served.

## Cleanup

All resources carry `test=s7`:

```sh
kubectl delete -n ksbh -l test=s7 all,secret,moduleconfiguration,ingress
```
