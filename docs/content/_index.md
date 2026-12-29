+++
title = "KSBH"
[extra]
description = "A reverse proxy in Rust with modules, configured from a file or from Kubernetes"
+++

```rust
fn handle(call: Call) -> Result<Outcome, ModuleError> {
    let request = &request_call(&call).request;

    if client::signal(Scope::Address, "bad-token") > 10.0 {
        return Ok(respond!(403));
    }
    if header(request, "x-api-token").is_some_and(|t| !looks_valid(t)) {
        client::add(Scope::Address, "bad-token", 1.0);
        return Ok(respond!(401));
    }
    Ok(continue_request())
}
```

```yaml
# provider.yaml
modules:
  - name: pow
    type: proof-of-work
    weight: 20
    capabilities: [storage, client, clock, logging]
    config:
      secret:
        file: /run/secrets/ksbh-pow
      difficulty:
        literal: "4"

ingresses:
  - name: app
    host: app.example.com
    modules: [pow]
    paths:
      - path: /
        type: prefix
        target:
          service:
            host: 127.0.0.1
            port: 3000
```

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
