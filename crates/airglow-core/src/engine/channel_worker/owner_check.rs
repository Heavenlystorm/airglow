//! OS process and profile reads can stall independently of the SDK socket.
//! A verifier receives only a copy of the peer. A late reply cannot touch
//! the stream, approve a later request, or hold the hardware thread open.
use super::{Arc, AtomicBool, Ordering, Peer};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

const READ_LIMIT: Duration = Duration::from_millis(300);
const CANCEL_INTERVAL: Duration = Duration::from_millis(4);

#[derive(Clone, Default)]
pub(super) struct Checks {
    reading: Arc<AtomicBool>,
}

struct Lease(Arc<AtomicBool>);

impl Drop for Lease {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Checks {
    pub fn start(&self, peer: Peer) -> Option<Check> {
        self.start_read(move || peer.verify())
    }

    fn start_read(&self, inspect: impl FnOnce() -> bool + Send + 'static) -> Option<Check> {
        // A timeout abandons only the response. A stuck OS call must not
        // accumulate more readers on subsequent reconnects or rescans.
        self.reading
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()?;
        let lease = Lease(self.reading.clone());
        let (send, result) = mpsc::sync_channel(1);
        let deadline = Instant::now() + READ_LIMIT;
        std::thread::Builder::new()
            .name("airglow-sdk-owner".into())
            .spawn(move || {
                let allowed = inspect();
                drop(lease);
                let _ = send.send(allowed);
            })
            .ok()?;
        Some(Check { result, deadline })
    }
}

pub(super) struct Check {
    result: Receiver<bool>,
    deadline: Instant,
}

impl Check {
    /// Nonblocking status publication on the hardware thread.
    pub fn poll(&self) -> Option<bool> {
        if Instant::now() >= self.deadline {
            return Some(false);
        }
        match self.result.try_recv() {
            Ok(allowed) => Some(allowed),
            Err(TryRecvError::Disconnected) => Some(false),
            Err(TryRecvError::Empty) => None,
        }
    }

    /// The sole SDK writer calls this at each authorization point.
    pub fn wait(self, cancelled: &AtomicBool) -> bool {
        while !cancelled.load(Ordering::Acquire) {
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match self.result.recv_timeout(remaining.min(CANCEL_INTERVAL)) {
                Ok(allowed) => {
                    return allowed
                        && Instant::now() < self.deadline
                        && !cancelled.load(Ordering::Acquire);
                }
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_stalled_reader_times_out_and_cannot_authorize_the_next_operation() {
        let checks = Checks::default();
        let (release, stalled) = mpsc::channel();
        let mut read = checks
            .start_read(move || {
                let _ = stalled.recv_timeout(Duration::from_secs(3));
                true
            })
            .unwrap();
        assert_eq!(read.poll(), None);
        read.deadline = Instant::now();
        assert_eq!(read.poll(), Some(false));
        assert!(!read.wait(&AtomicBool::new(false)));
        assert!(checks.start_read(|| true).is_none());
        release.send(()).unwrap();
        let end = Instant::now() + Duration::from_secs(2);
        while checks.reading.load(Ordering::Acquire) {
            assert!(Instant::now() < end);
            std::thread::yield_now();
        }
        let cancelled = AtomicBool::new(false);
        assert!(!checks.start_read(|| false).unwrap().wait(&cancelled));
        assert!(checks.start_read(|| true).unwrap().wait(&cancelled));
    }

    #[test]
    fn cancellation_releases_a_waiting_writer_while_the_owner_read_is_still_blocked() {
        let (release, stalled) = mpsc::channel();
        let checks = Checks::default();
        let mut read = checks
            .start_read(move || {
                let _ = stalled.recv_timeout(Duration::from_secs(4));
                true
            })
            .unwrap();
        // Keep the timeout well beyond our assertion. Only cancellation
        // can release this wait in time.
        read.deadline = Instant::now() + Duration::from_secs(3);
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let (notify, finished) = mpsc::channel();
        let writer = std::thread::spawn(move || notify.send(read.wait(&cancelled)).unwrap());
        stop.store(true, Ordering::Release);
        assert!(!finished.recv_timeout(Duration::from_secs(1)).unwrap());
        writer.join().unwrap();
        assert!(checks.reading.load(Ordering::Acquire));
        release.send(()).unwrap();
    }
}
