use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

const LISTED: usize = 7;

pub type Reported = Arc<Mutex<Vec<String>>>;

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) struct PlanDiagnostics {
    reported: Reported,
    lines: Vec<String>,
    pub(crate) retry_after_retirement: bool,
}

impl PlanDiagnostics {
    pub(crate) fn new(reported: Reported, mut lines: Vec<String>) -> Self {
        lines.sort();
        lines.dedup();
        if lines.len() > LISTED + 1 {
            let more = lines.len() - LISTED;
            lines.truncate(LISTED);
            lines.push(format!("{more} more problems are not listed"));
        }
        Self {
            reported,
            lines,
            retry_after_retirement: false,
        }
    }

    pub(super) fn publish(self) {
        *lock(&self.reported) = self.lines;
    }
}

pub(super) fn publish_table_cut(reported: &Reported, line: String) {
    let mut lines = lock(reported);
    if lines.len() <= LISTED && !lines.contains(&line) {
        lines.push(line);
        lines.sort();
    }
}
