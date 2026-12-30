//! A panic inside the shader translator, reported with the shader it was
//! working on.
//!
//! The translator refuses a program it does not know by a named
//! [`Stopped`]. Its own internal checks are `panic!`s: without this scope
//! such a panic ended the process with a backtrace that did not say which
//! shader caused it. [`scope`] runs one translator call; a panic becomes the
//! refusal [`PANICKED_SHAPE`] and one log line with the shader's key, the kind of
//! work and the panic's text. The create then stops by that name, as for any
//! other refusal: nothing is drawn in the shader's place.
//!
//! **The thread is spent.** What a thread keeps between two translations was
//! left half done by a panic. So a thread whose translation panicked never runs
//! the translator again: [`scope`] refuses there without calling it, and the
//! precompile's workers look at [`spent`] after each item and go on with the
//! next one on a new thread (`precompile::Shared::on_workers`). A create the title
//! asked for stops the product by the refusal, on whatever thread it runs
//! (the title's own, the masked variant's pool job). The pre-create walk
//! translates nothing.

use std::cell::Cell;

use super::translator::Stopped;

thread_local! {
    static SPENT: Cell<bool> = const { Cell::new(false) };
}

/// Whether a translation on this thread panicked (module doc).
pub(in crate::pipeline) fn spent() -> bool {
    SPENT.get()
}

/// The refusal of a translator call that panicked.
pub(in crate::pipeline) const PANICKED_SHAPE: &str = "shader-translate-panicked";

/// True for the error [`scope`] makes of a panic.
pub(in crate::pipeline) fn is_panic(error: &Stopped) -> bool {
    error.name == PANICKED_SHAPE
}

/// Runs `run`, the translator call `work` for the container of `bytes` bytes
/// whose translation key is `key`.
pub(in crate::pipeline) fn scope<T>(
    work: &'static str,
    key: &[u8; 32],
    bytes: usize,
    run: impl FnOnce() -> Result<T, Stopped>,
) -> Result<T, Stopped> {
    if spent() {
        return Err(Stopped { name: PANICKED_SHAPE, why: "an earlier translation of this thread panicked".into() });
    }
    #[cfg(test)]
    let run = || {
        injected::translating(key);
        run()
    };
    // Unwind safe: a translator call builds its result from the container;
    // the claims and gates around it release themselves on an unwind. The
    // scopes of the stage keys do not: the thread is spent.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).unwrap_or_else(|payload| {
        SPENT.set(true);
        // A named stop (it panics only in a test, the product ends the
        // process in its panic hook) stays what it is.
        let text = text(payload.as_ref());
        if text.starts_with("STRICT STOP") {
            std::panic::resume_unwind(payload);
        }
        tracing::error!(target: "enginehook::pipeline", "pipeline: {}", line(work, key, bytes, text));
        Err(Stopped { name: PANICKED_SHAPE, why: text.into() })
    })
}

fn text(payload: &(dyn std::any::Any + Send)) -> &str {
    payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&'static str>().copied())
        .unwrap_or("<no text>")
}

/// The report: the refusal, the key in hex (as the stage store and the shader
/// catalog name it), the work and the panic's own text.
fn line(work: &str, key: &[u8; 32], bytes: usize, panic: &str) -> String {
    let key: String = key.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{PANICKED_SHAPE} shader_key={key} work={work:?} container_bytes={bytes} panic={panic:?}")
}

/// Tests only: programs whose translation panics, and the thread each
/// watched program was translated on.
#[cfg(test)]
pub(in crate::pipeline) mod injected {
    use std::sync::{Mutex, PoisonError};
    use std::thread::ThreadId;

    struct Watched {
        key: [u8; 32],
        panics: bool,
        ran: Vec<ThreadId>,
    }

    static WATCHED: Mutex<Vec<Watched>> = Mutex::new(Vec::new());

    /// Watches the program of `key`; its translation panics when `panics`.
    pub(in crate::pipeline) fn watch(key: [u8; 32], panics: bool) {
        WATCHED.lock().unwrap_or_else(PoisonError::into_inner).push(Watched { key, panics, ran: Vec::new() });
    }

    /// The threads that translated `key`, in order.
    pub(in crate::pipeline) fn threads(key: &[u8; 32]) -> Vec<ThreadId> {
        let watched = WATCHED.lock().unwrap_or_else(PoisonError::into_inner);
        watched.iter().find(|w| w.key == *key).map(|w| w.ran.clone()).unwrap_or_default()
    }

    pub(super) fn translating(key: &[u8; 32]) {
        let panics = {
            let mut watched = WATCHED.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(at) = watched.iter_mut().find(|w| w.key == *key) else { return };
            at.ran.push(std::thread::current().id());
            at.panics
        };
        assert!(!panics, "an injected translator panic");
    }
}

#[cfg(test)]
#[path = "tests/emit_panic.rs"]
mod tests;
