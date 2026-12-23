use ::std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use pingora::server::{ShutdownSignal, ShutdownSignalWatch};
use tokio::sync::oneshot;

/// Raises the fatal-runtime signal. Only the first call takes effect. Clones
/// share the same signal, so background supervisors can raise it too.
#[derive(Clone)]
pub struct FatalSignal {
    sender: Arc<::std::sync::Mutex<Option<oneshot::Sender<()>>>>,
    failed: Arc<AtomicBool>,
}

/// Lets Pingora stop on OS signals or on a fatal runtime error.
pub struct ShutdownSignals {
    fatal: tokio::sync::Mutex<oneshot::Receiver<()>>,
}

impl FatalSignal {
    pub fn new(failed: Arc<AtomicBool>) -> (Self, ShutdownSignals) {
        let (sender, receiver) = oneshot::channel();

        (
            Self {
                sender: Arc::new(::std::sync::Mutex::new(Some(sender))),
                failed,
            },
            ShutdownSignals {
                fatal: tokio::sync::Mutex::new(receiver),
            },
        )
    }

    /// Logs the error and maps it to Pingora `FastShutdown`.
    pub fn raise(&self, error: &str) {
        tracing::error!("fatal runtime error: {error}");

        self.failed.store(true, Ordering::SeqCst);

        let sender = self
            .sender
            .lock()
            .unwrap_or_else(::std::sync::PoisonError::into_inner)
            .take();
        if let Some(sender) = sender {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "a closed receiver means shutdown already started"
            )]
            let _ = sender.send(());
        }
    }
}

#[async_trait::async_trait]
impl ShutdownSignalWatch for ShutdownSignals {
    async fn recv(&self) -> ShutdownSignal {
        use tokio::signal::unix::{SignalKind, signal};

        let mut terminate = match signal(SignalKind::terminate()) {
            Ok(stream) => stream,
            Err(error) => {
                tracing::error!("cannot listen for SIGTERM: {error}");
                return ShutdownSignal::FastShutdown;
            }
        };
        let mut interrupt = match signal(SignalKind::interrupt()) {
            Ok(stream) => stream,
            Err(error) => {
                tracing::error!("cannot listen for SIGINT: {error}");
                return ShutdownSignal::FastShutdown;
            }
        };
        let mut quit = match signal(SignalKind::quit()) {
            Ok(stream) => stream,
            Err(error) => {
                tracing::error!("cannot listen for SIGQUIT: {error}");
                return ShutdownSignal::FastShutdown;
            }
        };

        let mut fatal = self.fatal.lock().await;

        tokio::select! {
            _ = terminate.recv() => ShutdownSignal::GracefulTerminate,
            _ = interrupt.recv() => ShutdownSignal::FastShutdown,
            _ = quit.recv() => ShutdownSignal::GracefulUpgrade,
            // A dropped sender also counts as fatal: the runtime cannot report anymore.
            _ = &mut *fatal => ShutdownSignal::FastShutdown,
        }
    }
}
