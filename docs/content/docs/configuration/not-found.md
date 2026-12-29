+++
title = "Not Found Page"
weight = 32
[extra]
icon = "file"
description = "Serve one of your own pages, with status 404, for requests no route matches"
+++

# Not Found Page

By default, KSBH answers a request that matches no route with its own 404 page. If you serve several domains, you can use one of your own pages for all of them instead:

```yaml
# ksbh.yaml
proxy:
  not_found:
    host: example.org
    path: /404
```

A request that matches no route, on any host, then gets what `example.org/404` answers, with status `404`. That covers unknown hosts and paths no route covers on known hosts. The address in the browser stays the same: `example.fr/something` shows the page but keeps its URL.

The [environment variables](/docs/configuration/env-variables) are `KSBH__PROXY__NOT_FOUND__HOST` and `KSBH__PROXY__NOT_FOUND__PATH`. With [Helm](https://helm.sh/), set `app.proxy.notFound`.

## Rules

- Only `GET` and `HEAD` requests get the page. Other methods get KSBH's own 404 page.
- The page must be routed to a backend: a Service, or a `service` target with the file provider. If it is a static target, or no route matches it, KSBH uses its own 404 page.
- The modules of the page's route run, not those of the requested address.
- A fallback route wins: an Ingress `defaultBackend`, or `fallback` in the file provider, still gets the request.
- The [HTTP to HTTPS redirect](/docs/configuration/https-redirect/) happens first, so an unrouted plain HTTP request is redirected before it gets the page.
