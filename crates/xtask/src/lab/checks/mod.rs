mod chaos;
mod forgejo;
mod grpc;
mod httpbin;
mod kubernetes;
mod registry;
mod s3;
mod sso;
mod webdav;
mod websocket;

use super::Check;

pub fn all() -> Vec<Check> {
    let mut checks = kubernetes::checks();
    checks.extend(httpbin::checks());
    checks.extend(websocket::checks());
    checks.extend(forgejo::checks());
    checks.extend(registry::checks());
    checks.extend(s3::checks());
    checks.extend(webdav::checks());
    checks.extend(grpc::checks());
    checks.extend(sso::checks());
    checks.extend(chaos::checks());
    checks
}
