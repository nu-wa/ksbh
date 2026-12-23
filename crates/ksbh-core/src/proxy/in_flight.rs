use ::std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

/// Counts live request contexts. Shutdown waits for the count to reach zero.
#[derive(Clone, Default)]
pub struct InFlightRequests {
    count: Arc<AtomicUsize>,
}

/// Holds one in-flight slot. The slot is released when the guard drops.
pub struct InFlightGuard {
    count: Arc<AtomicUsize>,
}

impl InFlightRequests {
    pub fn enter(&self) -> InFlightGuard {
        self.count.fetch_add(1, Ordering::SeqCst);
        InFlightGuard {
            count: self.count.clone(),
        }
    }

    pub fn current(&self) -> usize {
        self.count.load(Ordering::SeqCst)
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.count.fetch_sub(1, Ordering::SeqCst);
    }
}
