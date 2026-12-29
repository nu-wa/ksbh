+++
title = "Kubernetes"
weight = 50
path = "/docs/deployment/kubernetes/"
[extra]
description = "Run KSBH as an Ingress and Gateway API controller"
icon = "container"
+++

# Kubernetes

KSBH runs in a cluster as an Ingress controller and, when the [Gateway API](/docs/deployment/kubernetes/gateway-api) CRDs are installed, as a Gateway API controller. It watches the cluster for routes, certificates and modules, and applies changes without a restart.

<img class="ksbh-figure is-dark" src="/img/kubernetes-dark.svg" width="800" height="360" alt="Ingress, Gateway API and ModuleConfiguration resources are watched by KSBH, which sends client traffic to your Services."><img class="ksbh-figure is-light" src="/img/kubernetes-light.svg" width="800" height="360" alt="">

Install the chart first, then route traffic with Ingress or the Gateway API. Both can run side by side. Read [Production considerations](/docs/deployment/production/) before real use.
