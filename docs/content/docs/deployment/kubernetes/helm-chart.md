+++
title = "Helm Chart"
weight = 10
path = "/docs/deployment/kubernetes/helm-chart/"
[extra]
icon = "anchor"
description = "Install KSBH with the chart and set its values"
+++

# Helm Chart

```sh
helm install ksbh ./charts/ksbh --namespace ksbh --create-namespace
```

KSBH then serves every `Ingress` with `ingressClassName: ksbh`, using the Services and TLS Secrets those Ingresses name, and runs the modules defined by [`ModuleConfiguration`](/docs/deployment/kubernetes/module-configuration) resources. When the [Gateway API](/docs/deployment/kubernetes/gateway-api) CRDs are installed, it also serves Gateways and HTTPRoutes: see [Gateway API](/docs/deployment/kubernetes/gateway-api/).

## Values you will want

```yaml
# values.yaml
image:
  repository: your-registry/ksbh
  tag: "0.2.0-beta.1"

service:
  type: LoadBalancer
  loadBalancerIP: 192.0.2.10   # set this to an address of yours

app:
  proxy:
    # Only your own load balancer or proxy: anything listed here can set the client IP.
    trustedProxies: ["192.0.2.20/32"]
  wasm:
    allowedCapabilities: [logging, client, storage, clock]
  # An existing Secret holding the Postgres URL under the key `postgres-url`.
  postgresUrlSecret:
    name: ksbh-postgres
```

`app.postgresUrl` also works. The chart writes it into a Secret, but the value is then in your [Helm](https://helm.sh/) values.

A module can only get a capability that is listed in `app.wasm.allowedCapabilities`. The default is enough for every built-in module except these:

- [OIDC](/docs/modules/oidc) also needs `outbound-http` and `secure-random`
- ip-filter needs `files`
- ban-list needs `database` and `database-write`

The Service listens on 80 and 443.

The chart only has values for some settings. Set any other key from the [configuration reference](/docs/configuration/reference/) with `configEnv`. Each entry becomes an environment variable:

```yaml
# values.yaml
configEnv:
  KSBH__STORAGE__MEMORY_MAX_BYTES: "536870912"
  KSBH__WASM__FAILURE_POLICY: fail-closed
  KSBH__PROXY__CLIENT_WRITE_TIMEOUT: 120s
```

`env.DEBUG_LEVEL` is the log filter. `app.pyroscopeUrl` needs an image built with the `profiling-pyroscope` feature, which the release image does not have.


## Testing changes to the chart

`cargo xtask e2e kind` builds the image, installs the chart in a kind cluster and runs the [Kubernetes](https://kubernetes.io/) tests, once with [Postgres](https://www.postgresql.org/) and once without. It uses its own kubeconfig file and does not touch your current context.
