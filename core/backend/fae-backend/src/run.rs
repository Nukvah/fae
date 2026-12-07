//! Cancelling encodes: the encoded compare's requests (a newer one cancels the older ones) and Process
//! (`process_cancel` ends the batch after the image it's on).

use crate::{Error, ErrorKind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// The encoded compare's requests: `latest` is the newest request id; older ones stop.
/// `stopped`: Process was cancelled (process_cancel); it stops until the next Process begins.
#[derive(Default)]
pub struct Runner {
    latest: Mutex<i64>,
    stopped: AtomicBool,
}

pub fn cancelled() -> Error {
    Error::new(ErrorKind::Cancelled, "cancelled")
}

impl Runner {
    pub fn new() -> Runner {
        Runner { latest: Mutex::new(-1), stopped: AtomicBool::new(false) }
    }

    /// A Process batch begins: an earlier cancel no longer applies.
    pub fn begin_process(&self) {
        self.stopped.store(false, Ordering::SeqCst);
    }

    /// Cancel the running Process batch (process_cancel): the batch ends after the image it's on.
    pub fn stop_process(&self) {
        self.stopped.store(true, Ordering::SeqCst);
    }

    /// A new encoded-compare request: older requests are cancelled.
    pub fn begin(&self, req: i64) {
        let mut l = self.latest.lock().unwrap();
        if req > *l {
            *l = req;
        }
    }

    pub fn latest(&self) -> i64 {
        *self.latest.lock().unwrap()
    }

    /// Err(Cancelled) when `req` (an encoded-compare request) was replaced, or (None: Process) when
    /// Process was cancelled.
    pub fn check(&self, req: Option<i64>) -> Result<(), Error> {
        match req {
            Some(r) if r < self.latest() => Err(cancelled()),
            None if self.stopped.load(Ordering::SeqCst) => Err(cancelled()),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancels() {
        let r = Runner::new();
        assert!(r.check(Some(0)).is_ok() && r.check(None).is_ok());
        r.begin(5);
        assert_eq!(r.check(Some(4)).unwrap_err().kind, ErrorKind::Cancelled);
        assert!(r.check(Some(5)).is_ok());
        r.begin(3); // an older request doesn't go back
        assert_eq!(r.latest(), 5);
        // Process: stop_process stops it until the next batch; the encoded compare isn't stopped by it
        r.stop_process();
        assert_eq!(r.check(None).unwrap_err().kind, ErrorKind::Cancelled);
        assert!(r.check(Some(5)).is_ok());
        r.begin_process();
        assert!(r.check(None).is_ok());
    }
}
