//! Non-blocking log sink (BL-006).
//!
//! `tracing` events are formatted on the calling thread, which may be a Tokio
//! executor thread. Writing them straight to stderr blocks that thread whenever
//! the stderr reader stalls (a full pipe, a stopped terminal). This sink hands
//! each formatted line to a dedicated writer thread through a bounded channel
//! and never waits: when the channel is full the line is dropped and counted,
//! and the next line that gets through reports how many were lost.

use std::{
    io::{self, Write},
    mem,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, SyncSender, TrySendError},
    },
    thread,
    time::{Duration, Instant},
};

/// Lines buffered between the logging threads and the writer thread.
pub const CAPACITY: usize = 1024;
/// Longest line kept; longer lines are truncated so the buffer stays bounded.
pub const MAX_LINE: usize = 16 * 1024;

enum Message {
    Line(Vec<u8>),
    Flush(SyncSender<()>),
}

/// A `MakeWriter` whose writers never block on the underlying sink.
#[derive(Clone)]
pub struct NonBlocking {
    sender: SyncSender<Message>,
    dropped: Arc<AtomicU64>,
}

impl NonBlocking {
    /// Starts the writer thread that owns `sink`.
    pub fn spawn<W: Write + Send + 'static>(mut sink: W, capacity: usize) -> io::Result<Self> {
        let (sender, receiver) = mpsc::sync_channel::<Message>(capacity);
        thread::Builder::new()
            .name("devdeck-log".into())
            .spawn(move || {
                for message in receiver {
                    match message {
                        Message::Line(line) => {
                            // A failing sink must not stop the thread; there is nowhere to report it.
                            let _ = sink.write_all(&line);
                            let _ = sink.flush();
                        }
                        Message::Flush(done) => {
                            let _ = sink.flush();
                            let _ = done.send(());
                        }
                    }
                }
            })?;
        Ok(Self {
            sender,
            dropped: Arc::default(),
        })
    }

    /// Lines dropped since the last line that was accepted.
    #[cfg(test)]
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Waits at most `timeout` for every line accepted so far to be written.
    /// Returns false when the sink did not drain in time; it never blocks longer.
    pub fn flush(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let (done, written) = mpsc::sync_channel(1);
        let mut message = Message::Flush(done);
        loop {
            match self.sender.try_send(message) {
                Ok(()) => break,
                Err(TrySendError::Disconnected(_)) => return false,
                Err(TrySendError::Full(returned)) => {
                    if Instant::now() >= deadline {
                        return false;
                    }
                    message = returned;
                    thread::sleep(Duration::from_millis(5));
                }
            }
        }
        written
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .is_ok()
    }

    fn send(&self, mut line: Vec<u8>) {
        if line.len() > MAX_LINE {
            line.truncate(MAX_LINE);
            line.extend_from_slice(b"... [truncated]\n");
        }
        let lost = self.dropped.swap(0, Ordering::Relaxed);
        if lost > 0 {
            let mut note =
                format!("devdeck: {lost} log lines dropped (log output stalled)\n").into_bytes();
            note.append(&mut line);
            line = note;
        }
        if self.sender.try_send(Message::Line(line)).is_err() {
            self.dropped.fetch_add(1 + lost, Ordering::Relaxed);
        }
    }
}

/// Collects one formatted event and hands it over when dropped.
pub struct Line {
    sink: NonBlocking,
    buffer: Vec<u8>,
}

impl Write for Line {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let room = (MAX_LINE + 1).saturating_sub(self.buffer.len());
        self.buffer
            .extend_from_slice(&bytes[..bytes.len().min(room)]);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        if !self.buffer.is_empty() {
            self.sink.send(mem::take(&mut self.buffer));
        }
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for NonBlocking {
    type Writer = Line;

    fn make_writer(&'a self) -> Line {
        Line {
            sink: self.clone(),
            buffer: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Condvar, Mutex};

    /// A sink that blocks every write until released, like a stalled stderr pipe.
    #[derive(Clone, Default)]
    struct Stalled {
        state: Arc<StalledState>,
    }

    /// (released, bytes written) plus the wake-up for writers waiting on release.
    type StalledState = (Mutex<(bool, Vec<u8>)>, Condvar);

    impl Stalled {
        fn release(&self) {
            let (lock, wake) = &*self.state;
            lock.lock().unwrap().0 = true;
            wake.notify_all();
        }

        fn written(&self) -> String {
            String::from_utf8(self.state.0.lock().unwrap().1.clone()).unwrap()
        }
    }

    impl Write for Stalled {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let (lock, wake) = &*self.state;
            let mut state = wake
                .wait_while(lock.lock().unwrap(), |state| !state.0)
                .unwrap();
            state.1.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn log(sink: &NonBlocking, text: &str) {
        use tracing_subscriber::fmt::MakeWriter;
        let mut line = sink.make_writer();
        line.write_all(text.as_bytes()).unwrap();
    }

    #[test]
    fn logging_never_blocks_when_the_sink_stalls() {
        let stalled = Stalled::default();
        let sink = NonBlocking::spawn(stalled.clone(), 4).unwrap();
        let started = Instant::now();
        // Far more lines than the channel holds: a blocking writer would hang here forever.
        for index in 0..1000 {
            log(&sink, &format!("line {index}\n"));
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "logging blocked on a stalled sink"
        );
        assert!(
            sink.dropped() > 0,
            "a full channel must drop lines, not queue them"
        );
        assert!(
            !sink.flush(Duration::from_millis(50)),
            "flush must give up on a stalled sink"
        );
        stalled.release();
    }

    #[test]
    fn dropped_lines_are_reported_once_the_sink_recovers() {
        let stalled = Stalled::default();
        let sink = NonBlocking::spawn(stalled.clone(), 1).unwrap();
        for index in 0..50 {
            log(&sink, &format!("early {index}\n"));
        }
        let lost = sink.dropped();
        assert!(lost > 0);
        stalled.release();
        assert!(sink.flush(Duration::from_secs(5)));
        log(&sink, "after recovery\n");
        assert!(sink.flush(Duration::from_secs(5)));
        let written = stalled.written();
        assert!(written.contains("log lines dropped"), "{written}");
        assert!(written.ends_with("after recovery\n"), "{written}");
        assert_eq!(sink.dropped(), 0);
    }

    #[test]
    fn lines_are_written_in_order_and_long_lines_truncated() {
        let stalled = Stalled::default();
        stalled.release();
        let sink = NonBlocking::spawn(stalled.clone(), CAPACITY).unwrap();
        log(&sink, "first\n");
        log(&sink, &"x".repeat(MAX_LINE * 2));
        log(&sink, "last\n");
        assert!(sink.flush(Duration::from_secs(5)));
        let written = stalled.written();
        assert!(written.starts_with("first\n"));
        assert!(written.contains("... [truncated]\n"));
        assert!(written.ends_with("last\n"));
        assert!(written.len() < MAX_LINE + 100);
    }
}
