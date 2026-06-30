# S2 — two hosts isolated

Reusable kind/e2e stack exercising two Ingresses on two distinct hosts
(`app.s2.test.local`, `admin.s2.test.local`) routed to a shared backend
through ksbh, with one module per host and no global module.

## Files (apply in this order)

| Prefix | File                          | Purpose |
| ------ | ----------------------------- | ------- |
| 00     | `00-two-hosts-modules.yaml`          | `two-hosts-app-pow` (`proof-of-work`, ingress-scoped, secret-backed) + `two-hosts-admin-http-to-https` (`http-to-https`, ingress-scoped). |
| 10     | `10-two-hosts-app-pow-secret.yaml`   | `two-hosts-app-pow-secret` Secret with `secret` + `difficulty: "1"`. |
| 20     | `20-two-hosts-app-ingress.yaml`      | `two-hosts-app-ingress` for `app.s2.test.local` → `e2e-httpbin`. |
| 30     | `30-two-hosts-admin-ingress.yaml`    | `two-hosts-admin-ingress` for `admin.s2.test.local` → `e2e-httpbin`. |

## Pre-existing backends

This stack does NOT bring its own backends. Both hosts route to the shared
`e2e-httpbin` Service (port 80) provisioned by
`mise-tasks/e2e-kubernetes-provider`; apply S2 on top of an
already-bootstrapped kind cluster.

## Module chain

- `ksbh.rs/modules: two-hosts-app-pow` on `two-hosts-app-ingress` — `proof-of-work` runs on the app
  host only.
- `ksbh.rs/modules: two-hosts-admin-http-to-https` on `two-hosts-admin-ingress` —
  `http-to-https` runs on the admin host only. There is no `global: true`
  module in S2.

## Cleanup

All resources carry `test=s2`:

```sh
kubectl delete -n ksbh -l test=s2 all,secret,moduleconfiguration,ingress
```
