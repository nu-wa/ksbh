use ::std::{
    cell::Cell,
    future::Future,
    pin::pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::Poll,
    time::Duration,
};

use async_trait::async_trait;
use pingora::{
    apps::{HttpServerApp, HttpServerOptions, ReusedHttpStream, ServerApp},
    protocols::{
        Stream,
        http::{ServerSession, v2::server::H2Options},
    },
    proxy::HttpProxy,
    server::ShutdownWatch,
};

use ksbh_core::proxy::{
    ProxyService,
    service::{BODY_WAIT, HEADERS_READ},
};

/// How long an HTTP/1 connection has to deliver a complete set of request headers, counted from
/// when KSBH starts waiting for the request. It also bounds how long a keep-alive connection idles.
const HEADER_DEADLINE: Duration = Duration::from_secs(75);

/// How long an HTTP/2 connection has to produce its first request, the HTTP/2 preface included.
/// Later idle time is bounded by Pingora's `h2_idle_timeout`.
const FIRST_REQUEST_DEADLINE: Duration = Duration::from_secs(60);

/// How long an HTTP/2 request may go without sending body bytes it owes, before a response has
/// started. Pingora has no body read timeout on HTTP/2.
const BODY_IDLE_DEADLINE: Duration = Duration::from_secs(60);

/// Pingora only times out each read on HTTP/1, and nothing before the first stream on HTTP/2, so
/// without these deadlines a client could keep its connection forever.
pub struct ConnectionDeadline {
    pub inner: Arc<HttpProxy<ProxyService>>,
}

/// Made for each connection, so `request_seen` is about that connection.
struct HeaderDeadline {
    inner: Arc<HttpProxy<ProxyService>>,
    request_seen: AtomicBool,
}

#[async_trait]
impl ServerApp for ConnectionDeadline {
    async fn process_new(
        self: &Arc<Self>,
        stream: Stream,
        shutdown: &ShutdownWatch,
    ) -> Option<Stream> {
        let app = Arc::new(HeaderDeadline {
            inner: Arc::clone(&self.inner),
            request_seen: AtomicBool::new(false),
        });
        let mut connection = pin!(app.process_new(stream, shutdown));
        let mut deadline = pin!(tokio::time::sleep(FIRST_REQUEST_DEADLINE));
        let mut waiting = true;
        ::std::future::poll_fn(|context| {
            if let Poll::Ready(reused) = connection.as_mut().poll(context) {
                return Poll::Ready(reused);
            }
            if waiting && deadline.as_mut().poll(context).is_ready() {
                if !app.request_seen.load(Ordering::Relaxed) {
                    // Dropping the connection future closes the connection.
                    return Poll::Ready(None);
                }
                waiting = false;
            }
            Poll::Pending
        })
        .await
    }

    async fn cleanup(&self) {
        self.inner.http_cleanup().await;
    }
}

#[async_trait]
impl HttpServerApp for HeaderDeadline {
    async fn process_new_http(
        self: &Arc<Self>,
        mut session: ServerSession,
        shutdown: &ShutdownWatch,
    ) -> Option<ReusedHttpStream> {
        // On HTTP/1 this is called before the headers are read, which have their own deadline.
        self.request_seen.store(true, Ordering::Relaxed);

        // HTTP/2 hands over a stream whose headers are already complete.
        if session.is_http2() {
            if session.is_body_done() {
                return self.inner.process_new_http(session, shutdown).await;
            }

            return BODY_WAIT
                .scope(Cell::new(Some(tokio::time::Instant::now())), async {
                    let mut request = pin!(self.inner.process_new_http(session, shutdown));
                    let mut deadline = pin!(tokio::time::sleep(BODY_IDLE_DEADLINE));
                    ::std::future::poll_fn(|context| {
                        if let Poll::Ready(reused) = request.as_mut().poll(context) {
                            return Poll::Ready(reused);
                        }
                        while let Some(last) = BODY_WAIT.with(Cell::get) {
                            if deadline.as_mut().poll(context).is_pending() {
                                break;
                            }
                            if last.elapsed() >= BODY_IDLE_DEADLINE {
                                // Dropping the request future resets the stream.
                                return Poll::Ready(None);
                            }
                            deadline.as_mut().reset(last + BODY_IDLE_DEADLINE);
                        }
                        Poll::Pending
                    })
                    .await
                })
                .await;
        }

        HEADERS_READ
            .scope(Cell::new(false), async {
                let mut request = pin!(self.inner.process_new_http(session, shutdown));
                let mut deadline = pin!(tokio::time::sleep(HEADER_DEADLINE));
                ::std::future::poll_fn(|context| {
                    if let Poll::Ready(reused) = request.as_mut().poll(context) {
                        return Poll::Ready(reused);
                    }
                    if HEADERS_READ.with(Cell::get) {
                        return Poll::Pending;
                    }
                    // Dropping the request future closes the connection.
                    deadline.as_mut().poll(context).map(|()| None)
                })
                .await
            })
            .await
    }

    fn h2_options(&self) -> Option<H2Options> {
        self.inner.h2_options()
    }

    fn server_options(&self) -> Option<&HttpServerOptions> {
        self.inner.server_options()
    }

    async fn http_cleanup(&self) {
        self.inner.http_cleanup().await;
    }
}
