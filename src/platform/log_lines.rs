//! Incremental reading of the readiness line from a log that a launched process still appends to.

use std::fs::File;
use std::io::Read;

use crate::extensions::{HelperErrorCode, HelperFailure, parse_wait_mode_line};

#[derive(Default)]
pub(super) struct LogLines {
    pending: Vec<u8>,
    /// Names the log in a read failure; `None` is the Wine helper log.
    log_name: Option<&'static str>,
    read_failed: bool,
}

impl LogLines {
    pub(super) fn named(log_name: &'static str) -> Self {
        Self {
            log_name: Some(log_name),
            ..Self::default()
        }
    }

    /// True once a scan failed because the log could not be read, not on a written line.
    pub(super) fn read_failed(&self) -> bool {
        self.read_failed
    }

    /// Return the first `SUCCESS` or `ERROR` line. A line counts only once its terminator has
    /// arrived, except on the final scan after the writer exited.
    pub(super) fn scan(
        &mut self,
        log: &mut File,
        final_scan: bool,
    ) -> Option<Result<u32, HelperFailure>> {
        if let Err(error) = log.read_to_end(&mut self.pending) {
            self.read_failed = true;
            let name = self.log_name.unwrap_or("helper");
            return Some(Err(HelperFailure {
                code: HelperErrorCode::Unknown,
                detail: format!("reading the {name} log: {error}"),
            }));
        }
        while let Some(end) = self.pending.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=end).collect();
            if let Some(result) = parse_wait_mode_line(&String::from_utf8_lossy(&line)) {
                return Some(result);
            }
        }
        if final_scan && !self.pending.is_empty() {
            let line = std::mem::take(&mut self.pending);
            return parse_wait_mode_line(&String::from_utf8_lossy(&line));
        }
        None
    }
}
