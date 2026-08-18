pub const INGRESS_CLASS_NAME: &str = "ksbh";

pub const KSBH_SERVICE_RESSOURCE_KIND_STATIC: &str = "static";
pub const KSBH_FINALIZER: &str = "ksbh.app/finalizer";

pub const KSBH_ANNOTATION_KEY_MODULES: &str = "ksbh.rs/modules";
pub const KSBH_ANNOTATION_KEY_MTLS: &str = "ksbh.rs/mtls";
pub const KSBH_ANNOTATION_KEY_MTLS_CERT_SNI: &str = "ksbh.rs/mtls-sni";
pub const KSBH_ANNOTATION_KEY_MTLS_SKIP_CHECK_CERT: &str = "ksbh.rs/mtls-verify-cert";
pub const KSBH_ANNOTATION_KEY_MTLS_CERT_ALTERNATIVE_NAMES: &str = "ksbh.rs/mtls-alternative-names";
pub const KSBH_ANNOTATION_KEY_EXCLUDED_MODULES: &str = "ksbh.rs/excluded-modules";
pub const KSBH_K8S_SERVICE_RESSOURCE_API_GROUP: &str = "service-resource.ksbh.rs";

pub const HEADER_X_FORWARDED_PROTO: &str = "X-Forwarded-Proto";
pub const HEADER_X_FORWARDED_SSL: &str = "X-Forwarded-Ssl";
pub const HEADER_X_FORWARDED_FOR: &str = "X-Forwarded-For";
pub const HEADER_X_FORWARDED_HOST: &str = "X-Forwarded-Host";
pub const HEADER_X_FORWARDED_PORT: &str = "X-Forwarded-Port";
pub const HEADER_X_REAL_IP: &str = "X-Real-IP";
pub const HEADER_FORWARDED: &str = "Forwarded";

pub const KSBH_INTERNAL_MODULE_URL: &str = "/__ksbh_modules_internal_url__";
pub const KSBH_PROXY_HEADER_VALUE: &str = "ksbh";

pub const KSBH_PROXY_HEADER_NAME: &str = "Server";

pub const KSBH_DEFAULT_CONFIG_PATH: &str = "ksbh.yaml";

pub const KSBH_DEFAULT_CONFIG_KEY: &str = "KSBH_CONFIG_FILE";

pub const KSBH_COOKIE_NAME: &str = "ksbh";

pub const KSBH_INGRESS_CLASS: &str = "ksbh";
