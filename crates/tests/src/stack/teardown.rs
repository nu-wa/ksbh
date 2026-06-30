use k8s_openapi::api::apps::v1::Deployment;
use k8s_openapi::api::core::v1::{Secret, Service};
use k8s_openapi::api::networking::v1::Ingress;
use ksbh_core::modules::ModuleConfiguration;
use kube::api::{DeleteParams, ListParams};

type SharedTeardownFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>>;

/// Return the per-kind `delete_collection` futures the shared-namespace
/// teardown should await, in order. Each closure ignores 404s and panics
/// on any other error.
pub(super) fn shared_teardown_sweep<'a>(
    client: &'a kube::Client,
    namespace: &'a str,
    dp: &'a DeleteParams,
    lp: &'a ListParams,
) -> Vec<SharedTeardownFuture<'a>> {
    vec![
        Box::pin(async move {
            let api = kube::Api::<Deployment>::namespaced(client.clone(), namespace);
            match api.delete_collection(dp, lp).await {
                Ok(_) => {}
                Err(kube::Error::Api(resp)) if resp.code == 404 => {}
                Err(error) => {
                    panic!("delete_collection Deployments in {namespace} failed: {error}");
                }
            }
        }),
        Box::pin(async move {
            let api = kube::Api::<Service>::namespaced(client.clone(), namespace);
            match api.delete_collection(dp, lp).await {
                Ok(_) => {}
                Err(kube::Error::Api(resp)) if resp.code == 404 => {}
                Err(error) => {
                    panic!("delete_collection Services in {namespace} failed: {error}");
                }
            }
        }),
        Box::pin(async move {
            let api = kube::Api::<Secret>::namespaced(client.clone(), namespace);
            match api.delete_collection(dp, lp).await {
                Ok(_) => {}
                Err(kube::Error::Api(resp)) if resp.code == 404 => {}
                Err(error) => {
                    panic!("delete_collection Secrets in {namespace} failed: {error}");
                }
            }
        }),
        Box::pin(async move {
            let api = kube::Api::<Ingress>::namespaced(client.clone(), namespace);
            match api.delete_collection(dp, lp).await {
                Ok(_) => {}
                Err(kube::Error::Api(resp)) if resp.code == 404 => {}
                Err(error) => {
                    panic!("delete_collection Ingresses in {namespace} failed: {error}");
                }
            }
        }),
        Box::pin(async move {
            let api = kube::Api::<ModuleConfiguration>::all(client.clone());
            match api.delete_collection(dp, lp).await {
                Ok(_) => {}
                Err(kube::Error::Api(resp)) if resp.code == 404 => {}
                Err(error) => {
                    panic!("delete_collection ModuleConfigurations (cluster) failed: {error}");
                }
            }
        }),
    ]
}
