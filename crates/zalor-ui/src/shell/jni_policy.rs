//! What a native method does with its failures. The jni crate's own logging policies print the
//! error, which can quote a Java exception's message, and the panic's words; neither goes
//! through `zalo_redact`. So every native method resolves with [`Quiet`].

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};

use jni::Env;
use jni::errors::ErrorPolicy;

/// Logs that a native method failed, never with what, and returns the default value. A panic has
/// already been reported, scrubbed, by the process's panic hook.
pub struct Quiet;

impl<T: Default, E: std::error::Error> ErrorPolicy<T, E> for Quiet {
    type Captures<'unowned: 'method, 'method> = ();

    fn on_error<'unowned: 'method, 'method>(
        _env: &mut Env<'unowned>,
        _captures: &mut Self::Captures<'unowned, 'method>,
        _error: E,
    ) -> jni::errors::Result<T> {
        log::error!("a native method failed");
        Ok(T::default())
    }

    fn on_panic<'unowned: 'method, 'method>(
        _env: &mut Env<'unowned>,
        _captures: &mut Self::Captures<'unowned, 'method>,
        payload: Box<dyn Any + Send + 'static>,
    ) -> jni::errors::Result<T> {
        // A payload whose drop panics must not take the process with it.
        if let Err(again) = catch_unwind(AssertUnwindSafe(|| drop(payload))) {
            std::mem::forget(again);
        }
        Ok(T::default())
    }
}
