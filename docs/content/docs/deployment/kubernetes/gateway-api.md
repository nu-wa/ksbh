+++
title = "Gateway API"
weight = 30
path = "/docs/deployment/kubernetes/gateway-api/"
[extra]
icon = "network"
description = "Serve Gateways and HTTPRoutes next to Ingresses"
+++

# Gateway API

KSBH serves [Gateway API](https://gateway-api.sigs.k8s.io/) resources next to Ingresses. It turns this on by itself when the cluster serves the `gateway.networking.k8s.io/v1` CRDs, and checks again every [`provider.retry_interval`](/docs/configuration/reference#configuration-reference--provider). Install the standard channel CRDs:

```sh
kubectl apply --server-side -f https://github.com/kubernetes-sigs/gateway-api/releases/download/v1.7.0/standard-install.yaml
```

## GatewayClass

KSBH serves the Gateways of every GatewayClass that names its controller, as the Gateway API asks. It marks those classes `Accepted`, even before a Gateway uses them:

```yaml
# gatewayclass.yaml
apiVersion: gateway.networking.k8s.io/v1
kind: GatewayClass
metadata:
  name: ksbh
spec:
  controllerName: ksbh.rs/gateway-controller
```

## Gateway

```yaml
# gateway.yaml
apiVersion: gateway.networking.k8s.io/v1
kind: Gateway
metadata:
  name: web
  namespace: ksbh
spec:
  gatewayClassName: ksbh
  listeners:
    - name: http
      protocol: HTTP
      port: 80
      allowedRoutes:
        namespaces:
          from: All
    - name: https
      protocol: HTTPS
      port: 443
      hostname: "*.example.com"
      tls:
        certificateRefs:
          - name: example-com-tls
      allowedRoutes:
        namespaces:
          from: All
```

KSBH has one HTTP and one HTTPS port, so it matches listeners by protocol: `HTTP` routes serve plain HTTP, `HTTPS` routes serve HTTPS. The `port` of a listener is only used to pick it from a route's `parentRefs`. The Gateway's address is the KSBH Service.

Routes on an HTTP listener answer over plain HTTP: `proxy.https_redirect: on` does not redirect them. To redirect, add a `RequestRedirect` filter with `scheme: https`. With `statusCode: 301` and nothing else set, that is KSBH's [HTTP to HTTPS redirect](/docs/configuration/https-redirect/), which also uses [`proxy.https_redirect_port`](/docs/configuration/reference#configuration-reference--proxy). Only `enforced` redirects every Gateway route.

- An HTTPS listener terminates TLS with Secrets in the Gateway's namespace, or in another namespace that allows it with a [ReferenceGrant](#gateway-api--referencegrant). A listener without a `hostname` serves its certificate for the names the certificate carries.
- A listener's `ResolvedRefs` condition says `InvalidCertificateRef` for a certificate that is missing, not a TLS Secret or not valid, `RefNotPermitted` for one in another namespace without a grant, and `InvalidRouteKinds` when `allowedRoutes.kinds` names a kind other than `HTTPRoute`.
- A wildcard `hostname` such as `*.example.com`, on a listener or a route, covers any number of labels: `a.example.com` and `a.b.example.com`, but not `example.com`. The longest matching wildcard wins. An Ingress wildcard covers one label only.
- `allowedRoutes.namespaces.from` takes `Same` (the default), `All` or `Selector`. A selector is checked against the labels of the route's namespace, and checked again when those labels change.
- Listeners with another protocol, such as `TCP` or `TLS`, are not `Accepted`, with the reason `UnsupportedProtocol`. A Gateway with such listeners stays `Accepted` with the reason `ListenersNotValid`, unless none of its listeners is valid.

## HTTPRoute

```yaml
# httproute.yaml
apiVersion: gateway.networking.k8s.io/v1
kind: HTTPRoute
metadata:
  name: shop
  namespace: apps
spec:
  parentRefs:
    - name: web
      namespace: ksbh
  hostnames: [shop.example.com]
  rules:
    - matches:
        - path: { type: PathPrefix, value: /api }
          method: POST
          headers:
            - { name: x-version, value: "2" }
      backendRefs:
        - { name: shop-api-v2, port: 8080 }
    - matches:
        - path: { type: PathPrefix, value: /api }
      backendRefs:
        - { name: shop-api, port: 8080 }
      filters:
        - type: ExtensionRef
          extensionRef:
            group: modules.ksbh.rs
            kind: ModuleConfiguration
            name: rate-limit
```

What KSBH supports in a rule:

| Feature | Support |
|---|---|
| Path match | `Exact`, `PathPrefix` and `RegularExpression` |
| Header and query parameter match | `Exact` and `RegularExpression` |
| Method match | Yes |
| Backends | `Service`s, in the route's namespace or, with a [ReferenceGrant](#gateway-api--referencegrant), another one. Several share the requests by `weight` (1 when left out); a Service with weight 0 gets none |
| Static files | A backendRef `{group: ksbh.rs, kind: Static, name: default}`: see [Static files](#gateway-api--httproute--static-files) |
| `ExtensionRef` filter | A [`ModuleConfiguration`](/docs/deployment/kubernetes/module-configuration): the module runs on the rule's requests |
| Skipping global modules | The annotation `ksbh.rs/excluded-modules` on the route: see [Skipping global modules](#gateway-api--httproute--skipping-global-modules). It applies to the whole route, not to one rule |
| `RequestRedirect` filter | Yes: scheme, hostname, port, path (`ReplaceFullPath` or `ReplacePrefixMatch`) and status `301`, `302`, `303`, `307` or `308` |
| `RequestHeaderModifier`, `ResponseHeaderModifier` filters | Yes: `set`, `add` and `remove` |
| `URLRewrite` filter | Yes: hostname and path |
| `RequestMirror` filter | Yes, to a `Service`, with `percent` or `fraction` |
| `CORS` filter | Yes: see [CORS](#gateway-api--httproute--cors) |
| Filters on a backendRef | `RequestHeaderModifier` and `URLRewrite`, applied after the rule's own filters |

A regular expression must match the whole value, as if it were written `^(...)$`. It uses the [Rust regex syntax](https://docs.rs/regex/latest/regex/#syntax), which has no look-around and no backreferences. A route with an expression that does not compile is refused. Routes rank by the length of their path, and an expression counts as long as its text, so one ranks above a shorter prefix such as `/`, and an `Exact` path of the same length ranks above it.

When several rules match a request, the most specific wins, as the Gateway API orders them: the longest path, then `Exact` before `PathPrefix`, then a method match, then the most header matches, then the most query matches. If two routes match equally, the older one wins.

KSBH never serves more than a route asks for. When a rule uses something KSBH does not support:

- A match KSBH cannot read, such as a method match with an unknown method, is dropped. The rule's other matches still apply.
- Another filter, a filter with an invalid header or status, a backend that is not a Service, or another filter on a backendRef: the rule keeps its matches and answers `500`, so its requests never reach a different rule.

The route's status says which rules this concerns.

### CORS

A route with a `CORS` filter answers preflight requests itself: an `OPTIONS` request with `Origin` and `Access-Control-Request-Method` never reaches the backend. An allowed origin gets `Access-Control-Allow-Origin` with its own origin, `Access-Control-Allow-Methods`, `Access-Control-Allow-Headers`, `Access-Control-Max-Age` and, when `allowCredentials` is true, `Access-Control-Allow-Credentials`. A `*` in `allowMethods` or `allowHeaders` echoes what the request asked for. An origin that is not allowed gets an answer without CORS headers.

The other responses to an allowed origin carry `Access-Control-Allow-Origin`, `Access-Control-Allow-Credentials` and `Access-Control-Expose-Headers`. An origin like `https://*.example.com` matches any number of labels before `example.com`.

### GRPCRoute

KSBH serves `GRPCRoute`s when their CRD is installed, as it serves HTTPRoutes: the same listeners, hostnames, weights, ReferenceGrants and BackendTLSPolicies. A match on a service and method is the path `/service/method`, and a match on a service alone is the prefix `/service`. A match on a method alone, or with `type: RegularExpression`, is a regular expression over the path. The `RequestHeaderModifier`, `ResponseHeaderModifier`, `RequestMirror` and `ExtensionRef` filters work as they do on an HTTPRoute. Backends are always spoken to in HTTP/2, whatever the Service's `appProtocol` says. Plain-HTTP listeners accept HTTP/2 without TLS, which [gRPC](https://grpc.io/) clients use.

KSBH has one address for all its Gateways, so two Gateways cannot serve different routes for the same request.

### Weighted backends

Each request picks one Service at random, in proportion to the weights. A retry can pick another one. A backendRef whose Service is missing or not allowed keeps its share of the requests, which answer `500`, as the Gateway API asks for an invalid backendRef. When every weight is 0, the rule answers `503`.

### Filters

- A redirect answers before modules run, like the HTTPS redirect. A part it leaves out keeps the request's, and the query is always kept. Without a `port`, a redirect that sets `scheme` uses that scheme's default port, and one that does not keeps the port the client wrote.
- Header modifiers remove first, then set, then add. KSBH sets the `X-Forwarded-*` headers after the request modifier, so it cannot change them.
- `ResponseHeaderModifier` changes responses from the backend, not KSBH's own error pages or redirects.
- `URLRewrite` changes what the backend receives. Modules still see the original request, and `X-Forwarded-Host` keeps the original host.
- `RequestMirror` sends a copy of the request, as the backend gets it, to another Service. Nobody waits for the copy and its answer is dropped, so a slow or failing mirror never changes what the client gets. KSBH copies a request once, not on every retry. It skips a copy when 256 are already on their way, when the request has a body that KSBH did not buffer, or when the mirror Service is missing. Copies go over plain HTTP, with a 5 second timeout; a BackendTLSPolicy does not apply to them. A mirror really gets the requests, writes included, so point it at a backend where that is safe.

### Static files

A rule can serve [static files](/docs/configuration/reference#configuration-reference--static-files) instead of a Service, as an Ingress does with its `Static` resource backend:

```yaml
# docs.yaml
apiVersion: gateway.networking.k8s.io/v1
kind: HTTPRoute
metadata:
  name: docs
  namespace: ksbh
spec:
  parentRefs:
    - name: web
  hostnames: [docs.example.com]
  rules:
    - backendRefs:
        - { group: ksbh.rs, kind: Static, name: default }
```

KSBH serves the files in the folder of the request's host inside `static_files.path`, here `docs.example.com`. The backendRef must be the only one of its rule, and its name must be `default`; a `port` and a `weight` are ignored. Filters on the backendRef are not supported. Anything else keeps the rule's matches and answers `500`, and the route's `ResolvedRefs` condition says `InvalidKind`. The rule's own filters, such as a redirect, a header modifier or a module, work as they do for a Service.

### Skipping global modules

A [global module](/docs/modules/configuration) runs on every route. A route skips some of them with the annotation `ksbh.rs/excluded-modules`, which is the one an [Ingress](/docs/deployment/kubernetes/ingress) uses: comma-separated names, where `https-redirect` and `compression` keep their meaning as built-in features and every other name is a `ModuleConfiguration`. A `GRPCRoute` takes the same annotation.

The default is closed. If you run a global module such as `private-only`, which answers `403` to addresses outside your private networks, every route is subject to it until it names the module. A forgotten annotation closes a site instead of opening it. This route is public:

```yaml
# public.yaml
apiVersion: gateway.networking.k8s.io/v1
kind: HTTPRoute
metadata:
  name: shop
  namespace: apps
  annotations:
    ksbh.rs/excluded-modules: "private-only"
spec:
  parentRefs:
    - name: web
      namespace: ksbh
  hostnames: [shop.example.com]
  rules:
    - backendRefs:
        - { name: shop, port: 8080 }
```

The annotation covers every rule of the route. To serve one path publicly and another privately, use two routes. A module that is both excluded and named by an `ExtensionRef` runs.

Anyone who can create a route can exclude a global module on it, so a module that nobody but you may turn off needs `enforced: true`. KSBH ignores an exclusion of an enforced module.

KSBH never opens a route because of a mistake. A name that is not a `ModuleConfiguration`, such as a typo, excludes nothing. An empty value, or an empty name as in `a,,b`, makes KSBH ignore the whole annotation. Either way the route is served, closed, and nothing else is affected. The route's status says what happened, per parent, in the condition `ksbh.rs/ModulesExcluded`:

| Reason | Status | Meaning |
|---|---|---|
| `Excluded` | `True` | Every name was excluded; the message lists them |
| `PartiallyApplied` | `True` | Some names were excluded, and the message says which ones were ignored and why |
| `Ignored` | `False` | Nothing was excluded, and the message says why |

`kubectl describe httproute shop` shows it. The condition is worked out when KSBH reads the route, so a ModuleConfiguration created or made `enforced` afterwards does not change it, although an enforced module always runs.

## ReferenceGrant

A route can use a Service in another namespace only if a ReferenceGrant in that namespace allows it. Without one, the rule answers `500` and the route's `ResolvedRefs` condition says `RefNotPermitted`.

```yaml
# referencegrant.yaml
apiVersion: gateway.networking.k8s.io/v1beta1
kind: ReferenceGrant
metadata:
  name: shop-to-payments
  namespace: payments
spec:
  from:
    - group: gateway.networking.k8s.io
      kind: HTTPRoute
      namespace: apps
  to:
    - group: ""
      kind: Service
      name: payments   # leave out to allow every Service in the namespace
```

A Gateway's certificates work the same way: a Secret in another namespace needs a grant there `from` the `Gateway` kind and the Gateway's namespace, `to` the `Secret` kind.

With `watch_namespace` set, KSBH only reads that namespace, so routes can only use Services in it, and Gateways only Secrets in it.

## BackendTLSPolicy

A BackendTLSPolicy makes KSBH speak HTTPS to the Services it targets:

```yaml
# backendtlspolicy.yaml
apiVersion: gateway.networking.k8s.io/v1
kind: BackendTLSPolicy
metadata:
  name: payments
  namespace: payments
spec:
  targetRefs:
    - group: ""
      kind: Service
      name: payments
      sectionName: https   # optional: only this port of the Service
  validation:
    hostname: payments.example.com
    wellKnownCACertificates: System   # or: caCertificateRefs: [{group: "", kind: ConfigMap, name: payments-ca}]
```

KSBH sends `hostname` as SNI and checks the Service's certificate against it. It verifies the certificate against the system CAs, or against the `ca.crt` key of the ConfigMaps and Secrets in `caCertificateRefs`. Of a Secret, KSBH reads only `ca.crt`. The ConfigMaps and Secrets sit in the policy's namespace. KSBH follows changes to them, so a rotated CA applies without touching the policy.

With `subjectAltNames`, KSBH still sends `hostname` as SNI, but checks the certificate against those names instead. A `Hostname` matches a DNS name in the certificate, where a wildcard covers one label. A `URI`, such as a SPIFFE ID, must match exactly.

A policy for one port, by `sectionName`, wins over one for the whole Service. Among equals, the oldest wins, and the others are `Conflicted`.

A policy KSBH cannot follow is never replaced by plain HTTP. That covers `options`, a `wellKnownCACertificates` other than `System`, and any CA reference that is missing, of another kind, or without a valid `ca.crt`. As the Gateway API asks, one invalid reference is enough: the backendRefs to that Service answer `500`, even when other references are valid. The routes say so in their `PartiallyInvalid` condition, and the policy in its status. KSBH needs to read ConfigMaps and Secrets for this; the [Helm chart](/docs/deployment/kubernetes/helm-chart) grants it.

### With cert-manager

[cert-manager](https://cert-manager.io/) keeps the CA it issues from in a Secret, with a `ca.crt` key for CA issuers. A policy can name that Secret directly, if it sits in the backend's namespace:

```yaml
  validation:
    hostname: payments.example.com
    caCertificateRefs: [{group: "", kind: Secret, name: payments-ca}]
```

To share one CA with many namespaces, [trust-manager](https://cert-manager.io/docs/trust/trust-manager/) copies it into a ConfigMap in each of them, and keeps it current:

```yaml
apiVersion: trust.cert-manager.io/v1alpha1
kind: Bundle
metadata:
  name: internal-ca          # the name of the ConfigMap it writes
spec:
  sources:
    - secret: {name: internal-ca, key: ca.crt}   # in trust-manager's namespace
  target:
    configMap: {key: ca.crt}
    namespaceSelector:
      matchLabels: {internal-ca: "true"}
```

The policies then name `{group: "", kind: ConfigMap, name: internal-ca}`.

## Status

KSBH writes the status of the GatewayClass, Gateways, HTTPRoutes and BackendTLSPolicies it serves:

- GatewayClass: `Accepted`.
- Gateway: `Accepted` and `Programmed`, and per listener the number of attached routes and whether its references resolve. Its `addresses` are those of KSBH's own Service, named by [`provider.gateway_service`](/docs/configuration/reference#configuration-reference--provider): the load balancer's IPs or hostnames, or the cluster IP while there are none. The Helm chart sets `gateway_service` to the Service it creates. Tools such as external-dns read these addresses.
- HTTPRoute, per parent: `Accepted`, with the reason when the route cannot attach (for example `NotAllowedByListeners` or `NoMatchingListenerHostname`), and `ResolvedRefs`, with the reason a backend is missing or not allowed. A route that excludes global modules also gets `ksbh.rs/ModulesExcluded`: see [Skipping global modules](#gateway-api--httproute--skipping-global-modules).
- BackendTLSPolicy, per Gateway of KSBH that has a route to a Service the policy targets: `Accepted`, which is `False` with `Conflicted` when an older policy targets the same Services, `Invalid` when the policy asks for something KSBH does not support, or `NoValidCACertificate` when none of its CA references is valid; and `ResolvedRefs`, which is `False` with `InvalidKind` or `InvalidCACertificateRef` as soon as one CA reference is invalid. A policy no route of KSBH uses gets no status from KSBH.

If the proxy refuses a route that conflicts with others, the route keeps serving its last valid state and its `Accepted` condition turns `False` with the error.

## Not supported yet

- Filters on a backendRef other than `RequestHeaderModifier` and `URLRewrite`
- Retries, timeouts, and session persistence
- `TLSRoute` and the other route kinds
- BackendTLSPolicy with `options`
