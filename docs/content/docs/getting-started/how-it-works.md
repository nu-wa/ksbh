+++
title = "How a request is handled"
weight = 30
[extra]
icon = "route"
description = "What KSBH does with a request, from route to your app"
+++

<img class="ksbh-figure is-dark" src="/img/request-flow-dark.svg" width="800" height="228" alt="A request goes from the client to the route, then the global modules, then the route modules, and then your app. A module can answer the client instead."><img class="ksbh-figure is-light" src="/img/request-flow-light.svg" width="800" height="228" alt="">

1. **Route.** KSBH picks the route from the host and the path. A request no route matches gets your [not found page](/docs/configuration/not-found/).
2. **Global modules.** Modules marked `global` run first, in order of `weight`.
3. **Route modules.** Then the modules the route names, in the same order.
4. **Your app.** If no module answered, the request goes to your app.

The first module that answers ends the chain, and the client gets that answer. See [Modules](/docs/modules/) for what they can do.
