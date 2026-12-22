//! Writes log lines to stdout from a dedicated thread. Request logs may be needed as evidence, so
//! no line is dropped: a full queue makes the sender wait, a failed write is retried, and shutdown
//! waits for the queue to be written out. The queue is limited in bytes, so lines cannot fill
//! memory while stdout is not being read.

use ::std::{
    io::{self, Write},
    sync::{
        Arc, Condvar, Mutex,
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use tracing_subscriber::fmt::MakeWriter;

/// Stop collecting lines for one write once the batch is this large.
const BATCH_BYTES: usize = 256 * 1024;

enum Message {
    Line(Vec<u8>),
    Shutdown,
}

/// Bytes queued or being written, and whether the writer thread is gone.
#[derive(Default)]
struct Queued {
    bytes: usize,
    closed: bool,
}

struct Budget {
    queued: Mutex<Queued>,
    changed: Condvar,
    max_bytes: usize,
}

#[derive(Clone)]
pub struct LogWriter {
    sender: Sender<Message>,
    budget: Arc<Budget>,
}

/// Writes out every queued line when dropped. Keep it alive until the process is done logging.
pub struct LogGuard {
    sender: Sender<Message>,
    worker: Option<JoinHandle<()>>,
}

impl LogWriter {
    /// Starts the writer thread. Senders block once `queued_bytes` bytes are waiting. The queue
    /// itself grows with what is waiting: a bounded channel would reserve and touch its whole
    /// capacity up front. A line larger than `queued_bytes` is accepted when nothing else is waiting.
    pub fn start(
        mut output: impl Write + Send + 'static,
        queued_bytes: usize,
    ) -> io::Result<(Self, LogGuard)> {
        let (sender, receiver) = mpsc::channel();
        let budget = Arc::new(Budget {
            queued: Mutex::new(Queued::default()),
            changed: Condvar::new(),
            max_bytes: queued_bytes,
        });
        let worker_budget = Arc::clone(&budget);

        let worker = thread::Builder::new()
            .name("ksbh-log".to_string())
            .spawn(move || {
                let mut batch = Vec::with_capacity(BATCH_BYTES);
                let mut running = true;

                while running {
                    let Ok(mut message) = receiver.recv() else {
                        break;
                    };
                    loop {
                        match message {
                            Message::Line(line) => batch.extend_from_slice(&line),
                            Message::Shutdown => {
                                running = false;
                                break;
                            }
                        }
                        if batch.len() >= BATCH_BYTES {
                            break;
                        }
                        let Ok(next) = receiver.try_recv() else {
                            break;
                        };
                        message = next;
                    }

                    let mut written = 0;
                    let mut reported = false;
                    while written < batch.len() {
                        #[expect(
                            clippy::indexing_slicing,
                            reason = "the loop condition keeps written below the batch length"
                        )]
                        let error = match output.write(&batch[written..]) {
                            Ok(0) => io::Error::from(io::ErrorKind::WriteZero),
                            Ok(count) => {
                                written += count;
                                continue;
                            }
                            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                            Err(error) => error,
                        };
                        if !reported {
                            // Not `eprintln!`, which panics when stderr is gone too.
                            #[expect(
                                clippy::let_underscore_must_use,
                                reason = "nowhere left to report a stderr failure"
                            )]
                            let _ = writeln!(io::stderr(), "log write failed, retrying: {error}");
                            reported = true;
                        }
                        thread::sleep(Duration::from_millis(100));
                    }
                    if let Err(error) = output.flush() {
                        #[expect(
                            clippy::let_underscore_must_use,
                            reason = "nowhere left to report a stderr failure"
                        )]
                        let _ = writeln!(io::stderr(), "log flush failed: {error}");
                    }
                    if let Ok(mut queued) = worker_budget.queued.lock() {
                        queued.bytes = queued.bytes.saturating_sub(batch.len());
                    }
                    worker_budget.changed.notify_all();
                    batch.clear();
                }
                if let Ok(mut queued) = worker_budget.queued.lock() {
                    queued.closed = true;
                }
                worker_budget.changed.notify_all();
            })?;

        Ok((
            Self {
                sender: sender.clone(),
                budget,
            },
            LogGuard {
                sender,
                worker: Some(worker),
            },
        ))
    }
}

impl Write for LogWriter {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        let broken = || io::Error::from(io::ErrorKind::BrokenPipe);
        let mut queued = self.budget.queued.lock().map_err(|_error| broken())?;
        while queued.bytes != 0 && queued.bytes.saturating_add(line.len()) > self.budget.max_bytes {
            if queued.closed {
                return Err(broken());
            }
            queued = self
                .budget
                .changed
                .wait(queued)
                .map_err(|_error| broken())?;
        }
        queued.bytes = queued.bytes.saturating_add(line.len());
        drop(queued);

        if self.sender.send(Message::Line(line.to_vec())).is_err() {
            if let Ok(mut queued) = self.budget.queued.lock() {
                queued.bytes = queued.bytes.saturating_sub(line.len());
            }
            return Err(broken());
        }
        Ok(line.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for LogWriter {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

impl Drop for LogGuard {
    fn drop(&mut self) {
        if self.sender.send(Message::Shutdown).is_err() {
            return;
        }
        if let Some(worker) = self.worker.take() {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "a panicked writer thread has nothing left to flush"
            )]
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::panic_in_result_fn,
        reason = "tests return Result for setup and assert on behavior"
    )]

    use ::std::sync::{Arc, Mutex};

    use super::*;

    /// An output that is slow, and fails its first `failures` writes.
    struct TestOutput {
        written: Arc<Mutex<Vec<u8>>>,
        failures: usize,
        delay: Duration,
    }

    impl Write for TestOutput {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            thread::sleep(self.delay);
            if self.failures > 0 {
                self.failures -= 1;
                return Err(io::Error::other("disk full"));
            }
            let Ok(mut written) = self.written.lock() else {
                return Err(io::Error::other("poisoned"));
            };
            written.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn every_line_is_written_in_order_when_the_output_is_slower_than_the_senders()
    -> Result<(), Box<dyn ::std::error::Error>> {
        let written = Arc::new(Mutex::new(Vec::new()));
        let output = TestOutput {
            written: written.clone(),
            failures: 0,
            delay: Duration::from_millis(5),
        };
        let (mut writer, guard) = LogWriter::start(output, 1 << 20)?;

        let mut expected = Vec::new();
        for n in 0..2000 {
            let line = format!("line {n}\n");
            writer.write_all(line.as_bytes())?;
            expected.extend_from_slice(line.as_bytes());
        }
        drop(guard);

        let written = written.lock().map_err(|_error| "poisoned")?;
        assert_eq!(*written, expected);
        Ok(())
    }

    #[test]
    fn lines_are_kept_while_the_output_is_failing() -> Result<(), Box<dyn ::std::error::Error>> {
        let written = Arc::new(Mutex::new(Vec::new()));
        let output = TestOutput {
            written: written.clone(),
            failures: 3,
            delay: Duration::ZERO,
        };
        let (mut writer, guard) = LogWriter::start(output, 1 << 20)?;

        writer.write_all(b"first\n")?;
        writer.write_all(b"second\n")?;
        drop(guard);

        let written = written.lock().map_err(|_error| "poisoned")?;
        assert_eq!(*written, b"first\nsecond\n");
        Ok(())
    }

    #[test]
    fn senders_wait_when_the_queued_bytes_are_over_the_limit()
    -> Result<(), Box<dyn ::std::error::Error>> {
        /// Does not accept a write until the gate is dropped.
        struct Gated(mpsc::Receiver<()>, Arc<Mutex<usize>>);

        impl Write for Gated {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.recv().unwrap_or_default();
                if let Ok(mut total) = self.1.lock() {
                    *total += bytes.len();
                }
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let (gate, closed) = mpsc::channel();
        let total = Arc::new(Mutex::new(0));
        let (mut writer, guard) = LogWriter::start(Gated(closed, total.clone()), 10 * 1024)?;
        let sent = Arc::new(Mutex::new(0usize));
        let sender = {
            let sent = sent.clone();
            thread::spawn(move || {
                for _ in 0..100 {
                    if writer.write_all(&[b'x'; 1024]).is_err() {
                        return;
                    }
                    if let Ok(mut sent) = sent.lock() {
                        *sent += 1;
                    }
                }
            })
        };

        thread::sleep(Duration::from_millis(300));
        let waiting = *sent.lock().map_err(|_error| "poisoned")?;
        drop(gate);
        sender.join().map_err(|_error| "sender panicked")?;
        drop(guard);

        assert_eq!(waiting, 10, "lines sent while nothing was being written");
        assert_eq!(*total.lock().map_err(|_error| "poisoned")?, 100 * 1024);
        Ok(())
    }
}
