+++
title = "Ingress"
weight = 20
path = "/docs/deployment/kubernetes/ingress/"
[extra]
icon = "route"
description = "Put an application behind KSBH with an Ingress, its annotations and backends"
+++

# Ingress

KSBH serves every `Ingress` with `ingressClassName: ksbh`.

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

- [gRPC](https://grpc.io/) clients connect to KSBH over TLS. Plaintext h2c from clients is not supported, and neither is gRPC-Web translation.
- A stream to these backends can stay silent for as long as it likes. It counts towards the 256 open requests per client until the backend starts to answer.
- When KSBH or a module answers a gRPC request itself, the client gets a gRPC status: `UNAVAILABLE` for 429, 502 and 503, `DEADLINE_EXCEEDED` for 504, `UNAUTHENTICATED` for 401, `PERMISSION_DENIED` for 403. Access logs and metrics show the status from before the translation, such as `429`, not the `200` the client received.
- Modules that read the request body wait for the whole body, so they do not work on routes with client or bidirectional streams.
- Connections go to the Service's cluster IP, so [Kubernetes](https://kubernetes.io/) picks the pod per connection to the backend.
