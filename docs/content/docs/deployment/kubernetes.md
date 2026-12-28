+++
title = "Kubernetes Deployment"
weight = 32
path = "/docs/deployment/kubernetes/"
[extra]
description = "Run KSBH as an Ingress controller with the Helm chart"
+++

# Kubernetes Deployment

```sh
helm install ksbh ./charts/ksbh --namespace ksbh --create-namespace
```

KSBH then serves every `Ingress` with `ingressClassName: ksbh`, using the Services and TLS Secrets those Ingresses name, and runs the modules defined by `ModuleConfiguration` resources. When the Gateway API CRDs are installed, it also serves Gateways and HTTPRoutes: see [Gateway API](/docs/deployment/gateway-api/).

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

`app.postgresUrl` also works. The chart writes it into a Secret, but the value is then in your Helm values.

A module can only get a capability that is listed in `app.wasm.allowedCapabilities`. The default is enough for every built-in module except these:

- OIDC also needs `outbound-http` and `secure-random`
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

## An application behind KSBH

```yaml
# ingress.yaml
apiVersion: networking.k8s.io/v1
kind: Ingress
metadata:
  name: app
  annotations:
    ksbh.rs/modules: "pow"
spec:
  ingressClassName: ksbh
  tls:
    - hosts: [app.example.com]
      secretName: app-tls
  rules:
    - host: app.example.com
      http:
        paths:
          - path: /
            pathType: Prefix
            backend:
              service:
                name: app
                port:
                  number: 80
```

## Annotations

| Annotation | Value |
|---|---|
| `ksbh.rs/modules` | Comma-separated modules to run on this Ingress |
| `ksbh.rs/excluded-modules` | Comma-separated global modules to skip. `https-redirect` turns the [HTTP to HTTPS redirect](/docs/configuration/https-redirect/) off for this Ingress, and `compression` turns [compression](/docs/configuration/compression/) off |
| `ksbh.rs/upstream-tls` | `"true"` to talk TLS to the Service |
| `ksbh.rs/upstream-tls-sni` | SNI to send to the Service |
| `ksbh.rs/upstream-tls-verify-certificate` | `"false"` to skip verifying the Service's certificate |
| `ksbh.rs/upstream-tls-alternative-name` | Name to verify the Service's certificate against |

## What is supported as a backend

Single-stack `ClusterIP`, `NodePort` and `LoadBalancer` Services. Traffic goes to the Service's cluster IP. A headless Service is reached by its DNS name, on the `targetPort` (a number, not a port name). `ExternalName` and dual-stack Services answer `503`, as does an Ingress whose Service does not exist yet.

## gRPC and other HTTP/2 backends

KSBH talks HTTP/1.1 to a Service unless the Service port says otherwise. Set `appProtocol` on the port to get HTTP/2:

```yaml
# service.yaml
apiVersion: v1
kind: Service
metadata:
  name: api
spec:
  selector:
    app: api
  ports:
    - port: 9000
      appProtocol: kubernetes.io/h2c   # or `h2`, together with ksbh.rs/upstream-tls: "true"
```

`kubernetes.io/h2c` is plaintext unless `ksbh.rs/upstream-tls` is set. `h2` is HTTP/2 over TLS and needs that annotation. Without it KSBH answers `503` and does not connect in plaintext. If a backend marked this way does not speak HTTP/2, the answer is `502`.

- gRPC clients connect to KSBH over TLS. Plaintext h2c from clients is not supported, and neither is gRPC-Web translation.
- A stream to these backends can stay silent for as long as it likes. It counts towards the 256 open requests per client until the backend starts to answer.
- When KSBH or a module answers a gRPC request itself, the client gets a gRPC status: `UNAVAILABLE` for 429, 502 and 503, `DEADLINE_EXCEEDED` for 504, `UNAUTHENTICATED` for 401, `PERMISSION_DENIED` for 403. Access logs and metrics show the status from before the translation, such as `429`, not the `200` the client received.
- Modules that read the request body wait for the whole body, so they do not work on routes with client or bidirectional streams.
- Connections go to the Service's cluster IP, so Kubernetes picks the pod per connection to the backend.

## Testing changes to the chart

`cargo xtask e2e kind` builds the image, installs the chart in a kind cluster and runs the Kubernetes tests, once with Postgres and once without. It uses its own kubeconfig file and does not touch your current context.
