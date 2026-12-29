+++
title = "HTTP to HTTPS Redirect"
weight = 30
[extra]
icon = "lock"
description = "How KSBH redirects plain HTTP requests to HTTPS, and how to turn that off for one route"
+++

# HTTP to HTTPS Redirect

KSBH answers plain HTTP requests with a `301` to the same URL over HTTPS. It is on by default. HTTPS requests and WebSocket upgrades are not redirected. The redirect happens before modules run. Only modules on `on-response` see it.

The redirect keeps the host, path and query. If the client wrote a port, KSBH replaces it with [`proxy.https_redirect_port`](/docs/configuration/reference#configuration-reference--proxy), or with the port of [`listeners.https`](/docs/configuration/reference#configuration-reference--listeners). If the client wrote no port, none is added. Set `https_redirect_port` if clients reach HTTPS on a different port than KSBH listens on. The [Helm chart](/docs/deployment/kubernetes/helm-chart) sets it for you.

## Setting

```yaml
# ksbh.yaml
proxy:
  https_redirect: on   # on, off or enforced
```

| Value | Meaning |
|---|---|
| `on` | Every route redirects. A route can opt out. |
| `off` | No route redirects. A route can opt in. |
| `enforced` | Every route redirects, and none can opt out. Use it when other people deploy Ingresses to your cluster. |

The environment variable is `KSBH__PROXY__HTTPS_REDIRECT`. Requests that match no route follow this setting.

## Per route

You switch it per route with the module lists, using the name `https-redirect`. No module can have that name.

- File provider: `excluded_modules: [https-redirect]` or `modules: [https-redirect]` on an ingress.
- [Kubernetes](https://kubernetes.io/): `ksbh.rs/excluded-modules: "https-redirect"` or `ksbh.rs/modules: "https-redirect"` on an Ingress.
- [Gateway API](/docs/deployment/kubernetes/gateway-api): an HTTPRoute is never redirected by `on`. A `RequestRedirect` filter with `scheme: https` opts a rule in. See [Gateway API](/docs/deployment/kubernetes/gateway-api/).

If a route both enables and excludes it, it is redirected. Exclude it on routes that must answer over plain HTTP, such as ACME HTTP-01 challenges.

## Behind a TLS terminator

If another proxy terminates TLS in front of KSBH, add it to [`proxy.trusted_proxies`](/docs/configuration/reference#configuration-reference--proxy) so that KSBH believes its `X-Forwarded-Proto`. Otherwise every request looks like HTTP and is redirected forever. If you cannot do that, set `https_redirect: off`.
