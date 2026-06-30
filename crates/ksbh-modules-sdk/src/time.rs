use ::std::time::Duration;

/// Source of wall-clock / monotonic time for modules.
/// Injected through ModuleContext so tests can control time.
pub trait TimeSource: Send + Sync {
    /// Current time as duration since UNIX epoch.
    fn now_unix(&self) -> Duration;
}

/// Default implementation using std::time::SystemTime.
pub struct SystemTimeSource;

impl TimeSource for SystemTimeSource {
    fn now_unix(&self) -> Duration {
        ::std::time::SystemTime::now()
            .duration_since(::std::time::UNIX_EPOCH)
            .unwrap_or_default()
    }
}

/// Pausable time source for tests.
#[cfg(any(test, feature = "test-utils"))]
pub mod test_util {
    use super::*;
    use ::std::sync::Mutex;

    pub struct PausableTimeSource {
        offset: Mutex<Duration>,
    }

    impl PausableTimeSource {
        pub fn new() -> Self {
            Self {
                offset: Mutex::new(Duration::ZERO),
            }
        }

        pub fn advance(&self, d: Duration) {
            *self.offset.lock().unwrap() += d;
        }

        pub fn set(&self, d: Duration) {
            *self.offset.lock().unwrap() = d;
        }
    }

    impl TimeSource for PausableTimeSource {
        fn now_unix(&self) -> Duration {
            *self.offset.lock().unwrap()
        }
    }
}
