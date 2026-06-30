//! Placeholder for stage 2 (the EndpointSlice watcher and the
//! `KsbhServiceDiscovery` impl that pushes updates into a `Pool`).
//!
//! For stage 1 we use `pingora::load_balancing::discovery::Static` directly
//! from inside `Pool::new`. This file exists so the module tree is in place;
//! the trait impl lands in stage 2 alongside the k8s provider's
//! EndpointSlice controller.

#[cfg(test)]
mod tests {}