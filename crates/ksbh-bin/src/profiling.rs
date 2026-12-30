#[cfg(feature = "profiling-heap")]
pub struct ProfilingHttpApp;

#[cfg(feature = "profiling-pyroscope")]
pub fn create_pyroscope_agent(
    config: &ksbh_core::configuration::Configuration,
) -> Option<pyroscope::pyroscope::PyroscopeAgent<pyroscope::pyroscope::PyroscopeAgentRunning>> {
    let pyroscope = config.observability.pyroscope.as_ref()?;
    // Kubernetes names the host after the pod, so each version's profiles can be told apart.
    let pod = ::std::env::var("HOSTNAME").unwrap_or_default();

    let built_agent =
        match pyroscope::pyroscope::PyroscopeAgentBuilder::new(pyroscope.endpoint.as_str(), "ksbh")
            .tags(vec![("pod", pod.as_str())])
            .backend(pyroscope_pprofrs::pprof_backend(
                pyroscope_pprofrs::PprofConfig::new().sample_rate(pyroscope.sample_rate.get()),
            ))
            .build()
        {
            Ok(built_agent) => built_agent,
            Err(e) => {
                tracing::error!("Failed to build pyroscope agent: {:?}", e);
                return None;
            }
        };

    match built_agent.start() {
        Ok(running_agent) => {
            tracing::info!("Started pyroscope agent: {:?}", running_agent);
            Some(running_agent)
        }
        Err(e) => {
            tracing::error!("Failed to start pyroscope agent: {:?}", e);
            None
        }
    }
}

#[cfg(feature = "profiling-heap")]
fn write_resp(
    body: &[u8],
    status: http::StatusCode,
    content_type: Option<&str>,
    content_encoding: Option<&str>,
) -> http::Response<Vec<u8>> {
    let mut res = http::Response::builder()
        .status(status)
        .header(
            http::header::CONTENT_TYPE,
            content_type.unwrap_or("text/plain"),
        )
        .header(http::header::CONTENT_LENGTH, body.len());

    if let Some(enc) = content_encoding {
        res = res.header(http::header::CONTENT_ENCODING, enc);
    }
    res.body(body.to_vec()).unwrap_or_else(|error| {
        tracing::error!(%error, "failed to build profiling response");
        let mut response = http::Response::new(Vec::new());
        *response.status_mut() = http::StatusCode::INTERNAL_SERVER_ERROR;
        response
    })
}

#[cfg(feature = "profiling-heap")]
#[async_trait::async_trait]
impl pingora::apps::http_app::ServeHttp for ProfilingHttpApp {
    async fn response(
        &self,
        _http_stream: &mut pingora::protocols::http::ServerSession,
    ) -> http::Response<Vec<u8>> {
        let dump = match jemalloc_pprof::PROF_CTL.as_ref() {
            Some(prof_ctl) => match prof_ctl.lock().await.dump_pprof() {
                Err(e) => {
                    tracing::error!("{e}");
                    return write_resp(
                        "Profiling not available".as_bytes(),
                        http::StatusCode::INTERNAL_SERVER_ERROR,
                        None,
                        None,
                    );
                }
                Ok(dump) => dump,
            },
            None => {
                return write_resp(
                    "Profiling not available".as_bytes(),
                    http::StatusCode::INTERNAL_SERVER_ERROR,
                    None,
                    None,
                );
            }
        };

        write_resp(
            &dump,
            http::StatusCode::OK,
            Some("application/octet-stream"),
            None,
        )
    }
}

#[cfg(feature = "profiling-heap")]
pub fn profiling_service()
-> pingora::services::listening::Service<pingora::apps::http_app::HttpServer<ProfilingHttpApp>> {
    let server = pingora::apps::http_app::HttpServer::new_app(ProfilingHttpApp);

    pingora::services::listening::Service::new("profiling_service".to_string(), server)
}
