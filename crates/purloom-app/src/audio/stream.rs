use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use purloom_engine::{open_with_default_fallback, Choice, Pump};

use super::backend::{BackendError, RunningStream};

type Parked<T> = Arc<Mutex<Option<T>>>;

/// A value handed to a driver callback; dropping it parks the value for its `Claim` instead of destroying it.
pub struct Lent<T> {
    value: Option<T>,
    parked: Parked<T>,
    parked_flag: Arc<AtomicBool>,
}

pub struct Claim<T> {
    parked: Parked<T>,
    parked_flag: Arc<AtomicBool>,
}

pub fn lend<T>(value: T) -> (Lent<T>, Claim<T>) {
    let parked = Arc::new(Mutex::new(None));
    let parked_flag = Arc::new(AtomicBool::new(false));
    let lent = Lent {
        value: Some(value),
        parked: Arc::clone(&parked),
        parked_flag: Arc::clone(&parked_flag),
    };
    (
        lent,
        Claim {
            parked,
            parked_flag,
        },
    )
}

impl<T> Lent<T> {
    pub fn get_mut(&mut self) -> Option<&mut T> {
        self.value.as_mut()
    }
}

impl<T> Drop for Lent<T> {
    fn drop(&mut self) {
        if let Some(value) = self.value.take() {
            let mut guard = self.parked.lock().unwrap_or_else(PoisonError::into_inner);
            *guard = Some(value);
            self.parked_flag.store(true, Ordering::Release);
        }
    }
}

impl<T> Claim<T> {
    pub fn is_parked(&self) -> bool {
        self.parked_flag.load(Ordering::Acquire)
    }

    pub fn take(&self) -> Option<T> {
        let mut guard = self.parked.lock().unwrap_or_else(PoisonError::into_inner);
        let value = guard.take();
        if value.is_some() {
            self.parked_flag.store(false, Ordering::Release);
        }
        value
    }
}

/// Drops the driver stream before freeing the lent callback state.
pub struct Running<S, T = Pump> {
    stream: S,
    claim: Claim<T>,
}

impl<S, T> Running<S, T> {
    pub fn stream(&self) -> &S {
        &self.stream
    }
}

impl<S: Send, T: Send> RunningStream for Running<S, T> {
    fn released(&self) -> bool {
        self.claim.is_parked()
    }
}

/// Builds a stream around `pump`, once for `choice` and once more with the default buffer when a fixed one is refused.
pub fn open_stream<S>(
    choice: &Choice,
    pump: Pump,
    build: impl FnMut(&Choice, Lent<Pump>) -> Result<S, BackendError>,
) -> Result<Running<S>, BackendError> {
    open_with_lent(choice, pump, build)
}

pub(super) fn open_with_lent<S, T>(
    choice: &Choice,
    callback: T,
    mut build: impl FnMut(&Choice, Lent<T>) -> Result<S, BackendError>,
) -> Result<Running<S, T>, BackendError> {
    let mut idle = Some(callback);
    let (stream, claim) = open_with_default_fallback(
        choice,
        |attempt| {
            let owned = idle.take().ok_or(BackendError::UnsupportedConfig)?;
            let (lent, claim) = lend(owned);
            match build(attempt, lent) {
                Ok(stream) => Ok((stream, claim)),
                Err(error) => {
                    idle = claim.take();
                    Err(error)
                }
            }
        },
        |error| *error == BackendError::UnsupportedConfig,
    )?;
    Ok(Running { stream, claim })
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    #[test]
    fn claim_parked_detection_is_lock_free_and_tracks_drop_across_threads() {
        let (lent, claim) = lend(42_u64);
        assert!(!claim.is_parked());
        let worker = thread::spawn(move || {
            let mut lent = lent;
            assert_eq!(lent.get_mut(), Some(&mut 42_u64));
            drop(lent);
        });
        worker.join().unwrap();
        assert!(claim.is_parked());
        assert_eq!(claim.take(), Some(42));
        assert!(!claim.is_parked());
        assert_eq!(claim.take(), None);
    }

    #[test]
    fn concurrent_lent_drop_and_claim_take_never_leaves_is_parked_stuck_true() {
        for iter in 0..4_000_usize {
            let (lent, claim) = lend(iter);
            let worker = thread::spawn(move || {
                drop(lent);
            });
            let mut taken = None;
            while taken.is_none() {
                if let Some(val) = claim.take() {
                    taken = Some(val);
                    break;
                }
                thread::yield_now();
            }
            worker.join().unwrap();
            assert_eq!(taken, Some(iter));
            assert!(
                !claim.is_parked(),
                "is_parked() stayed true after take() returned Some({iter})"
            );
            assert_eq!(claim.take(), None);
        }
    }
}
