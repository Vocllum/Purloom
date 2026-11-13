use std::sync::{Arc, Mutex, PoisonError};

use purloom_engine::{open_with_default_fallback, Choice, Pump};

use super::backend::{BackendError, RunningStream};

type Parked<T> = Arc<Mutex<Option<T>>>;

/// A value handed to a driver callback; dropping it parks the value for its `Claim` instead of destroying it.
pub struct Lent<T> {
    value: Option<T>,
    parked: Parked<T>,
}

pub struct Claim<T> {
    parked: Parked<T>,
}

pub fn lend<T>(value: T) -> (Lent<T>, Claim<T>) {
    let parked = Arc::new(Mutex::new(None));
    let lent = Lent {
        value: Some(value),
        parked: Arc::clone(&parked),
    };
    (lent, Claim { parked })
}

impl<T> Lent<T> {
    pub fn get_mut(&mut self) -> Option<&mut T> {
        self.value.as_mut()
    }
}

impl<T> Drop for Lent<T> {
    fn drop(&mut self) {
        if let Some(value) = self.value.take() {
            *self.parked.lock().unwrap_or_else(PoisonError::into_inner) = Some(value);
        }
    }
}

impl<T> Claim<T> {
    pub fn is_parked(&self) -> bool {
        self.parked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    pub fn take(&self) -> Option<T> {
        self.parked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

/// A started driver stream; the stream field comes first so that it is dropped before the pump is freed.
pub struct Running<S> {
    stream: S,
    claim: Claim<Pump>,
}

impl<S> Running<S> {
    pub fn stream(&self) -> &S {
        &self.stream
    }
}

impl<S: Send> RunningStream for Running<S> {
    fn released(&self) -> bool {
        self.claim.is_parked()
    }
}

/// Builds a stream around `pump`, once for `choice` and once more with the default buffer when a fixed one is refused.
pub fn open_stream<S>(
    choice: &Choice,
    pump: Pump,
    mut build: impl FnMut(&Choice, Lent<Pump>) -> Result<S, BackendError>,
) -> Result<Running<S>, BackendError> {
    let mut idle = Some(pump);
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
