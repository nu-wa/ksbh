pub const HEADER_X_FORWARDED_PROTO: &str = "X-Forwarded-Proto";
pub const HEADER_X_FORWARDED_SSL: &str = "X-Forwarded-Ssl";
pub const HEADER_X_FORWARDED_FOR: &str = "X-Forwarded-For";
pub const HEADER_X_FORWARDED_HOST: &str = "X-Forwarded-Host";
pub const HEADER_X_FORWARDED_PORT: &str = "X-Forwarded-Port";
pub const HEADER_X_REAL_IP: &str = "X-Real-IP";
pub const HEADER_FORWARDED: &str = "Forwarded";

pub const KSBH_DEFAULT_CONFIG_PATH: &str = "ksbh.yaml";

pub const KSBH_DEFAULT_CONFIG_KEY: &str = "KSBH_CONFIG_FILE";

pub const KSBH_COOKIE_NAME: &str = "ksbh";

pub const KSBH_INGRESS_CLASS: &str = "ksbh";

/// The `controllerName` a GatewayClass sets for KSBH to handle its Gateways.
pub const KSBH_GATEWAY_CONTROLLER: &str = "ksbh.rs/gateway-controller";
/// The built-in HTTP to HTTPS redirect. Routes switch it with the module lists, and no module may
/// take the name.
pub const KSBH_HTTPS_REDIRECT: &str = "https-redirect";
/// Name that switches response compression on or off for a route, see `proxy.compression`.
pub const KSBH_COMPRESSION: &str = "compression";
pub const KSBH_ANNOTATION_MODULES: &str = "ksbh.rs/modules";
pub const KSBH_ANNOTATION_EXCLUDED_MODULES: &str = "ksbh.rs/excluded-modules";
pub const KSBH_ANNOTATION_UPSTREAM_TLS: &str = "ksbh.rs/upstream-tls";
pub const KSBH_ANNOTATION_UPSTREAM_TLS_SNI: &str = "ksbh.rs/upstream-tls-sni";
pub const KSBH_ANNOTATION_UPSTREAM_TLS_VERIFY_CERTIFICATE: &str =
    "ksbh.rs/upstream-tls-verify-certificate";
pub const KSBH_ANNOTATION_UPSTREAM_TLS_ALTERNATIVE_NAME: &str =
    "ksbh.rs/upstream-tls-alternative-name";
pub const KSBH_STATIC_API_GROUP: &str = "ksbh.rs";
pub const KSBH_STATIC_KIND: &str = "Static";
pub const KSBH_STATIC_NAME: &str = "default";
