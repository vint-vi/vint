//! The PC client the title draws for: one fact shared by the host shell that
//! sizes the title's top-level client and the adapter that answers the
//! engine's output size.
//!
//! 2560x1440 is the size the title's own display-mode table carries and the
//! scene the Series X draws today; the output now equals it, so the scene, the
//! display targets and the swap chain are one size and the present is 1:1.
//!
//! The client is chosen once: it is the window's. The engine output
//! [`output`] starts as the client and changes only inside the title's frame
//! reset ([`set_output`]); the present scales it to the window. FSR 4 scales
//! only the scene inside the title.

/// The default client and output extent in pixels (width, height); a run
/// reads [`client`].
pub const TITLE_CLIENT: (u32, u32) = (2560, 1440);

use std::sync::atomic::{AtomicU64, Ordering};

/// The chosen client, packed `width << 32 | height`; 0 until [`choose_client`].
static CHOSEN: AtomicU64 = AtomicU64::new(0);

/// A second, different choice of the client after it was read or chosen.
pub const CLIENT_CHOSEN_TWICE: crate::refusal::Refusal = crate::refusal::Refusal::new("display-client-chosen-twice");
/// A client with an empty side.
pub const CLIENT_EMPTY: crate::refusal::Refusal = crate::refusal::Refusal::new("display-client-empty");

/// An output with an empty side.
pub const OUTPUT_EMPTY: crate::refusal::Refusal = crate::refusal::Refusal::new("display-output-empty");

/// The taken output, packed as [`CHOSEN`]; 0 until [`set_output`].
static OUTPUT: AtomicU64 = AtomicU64::new(0);

/// Chooses the client (and so the first output) extent for this run: the user's
/// internal-resolution setting, read once at boot before any seam installs.
/// The same value again is accepted; a different one is refused (one source).
pub fn choose_client(size: (u32, u32)) -> Result<(), crate::refusal::Refusal> {
    if size.0 == 0 || size.1 == 0 {
        return Err(CLIENT_EMPTY);
    }
    let packed = (u64::from(size.0) << 32) | u64::from(size.1);
    match CHOSEN.compare_exchange(0, packed, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => Ok(()),
        Err(now) if now == packed => Ok(()),
        Err(_) => Err(CLIENT_CHOSEN_TWICE),
    }
}

/// The window's client extent of this run: the chosen one, else
/// [`TITLE_CLIENT`]. The one source for the host shell.
pub fn client() -> (u32, u32) {
    match CHOSEN.load(Ordering::Acquire) {
        0 => TITLE_CLIENT,
        packed => ((packed >> 32) as u32, packed as u32),
    }
}

/// The engine's output (display) size now: the one taken last, else the
/// client. FSR 4 renders the scene at its own render scale inside the title.
pub fn output() -> (u32, u32) {
    match OUTPUT.load(Ordering::Acquire) {
        0 => client(),
        packed => ((packed >> 32) as u32, packed as u32),
    }
}

/// Makes `size` the output and answers the one before. Called where the
/// title asks every size again: before it starts, and inside its frame reset.
pub fn set_output(size: (u32, u32)) -> Result<(u32, u32), crate::refusal::Refusal> {
    if size.0 == 0 || size.1 == 0 {
        return Err(OUTPUT_EMPTY);
    }
    let before = output();
    OUTPUT.store((u64::from(size.0) << 32) | u64::from(size.1), Ordering::Release);
    Ok(before)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_client_is_chosen_once_and_defaults_to_the_title_client() {
        assert_eq!(client(), TITLE_CLIENT);
        assert_eq!(choose_client((0, 1080)).unwrap_err().name(), "display-client-empty");
        assert_eq!(choose_client((1920, 1080)), Ok(()));
        assert_eq!(choose_client((1920, 1080)), Ok(()), "the same value again");
        assert_eq!(choose_client((3840, 2160)).unwrap_err().name(), "display-client-chosen-twice");
        assert_eq!(client(), (1920, 1080));
        // The output starts as the client and leaves it; the window stays.
        assert_eq!(output(), (1920, 1080));
        assert_eq!(set_output((3840, 0)).unwrap_err().name(), "display-output-empty");
        assert_eq!(output(), (1920, 1080));
        assert_eq!(set_output((3840, 2160)), Ok((1920, 1080)));
        assert_eq!((output(), client()), ((3840, 2160), (1920, 1080)));
        assert_eq!(set_output((1920, 1080)), Ok((3840, 2160)));
    }
}
