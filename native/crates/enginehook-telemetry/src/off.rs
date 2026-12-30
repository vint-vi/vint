//! The compiled-out build: the same names, no state and no work.

/// Zero-sized: a declared counter costs nothing when telemetry is off.
pub struct Counter;

/// Nothing to register.
#[inline(always)]
pub fn register(_counters: &[&'static Counter]) {}

/// Nothing to open.
#[inline(always)]
pub fn frame_begin() {}

/// Nothing to count.
#[inline(always)]
pub fn executed(_lists: usize) {}

/// Nothing to time.
#[inline(always)]
pub fn present_begin() {}

/// Nothing to time.
#[inline(always)]
pub fn paced() {}

/// Nothing to close.
#[inline(always)]
pub fn frame_end() {}

#[cfg(test)]
mod tests {
    crate::counters! {
        A = "test/a";
    }

    #[test]
    fn off_build_has_no_state_and_skips_the_arguments() {
        assert_eq!(std::mem::size_of::<super::Counter>(), 0);
        assert!(COUNTERS.is_empty());
        let mut evaluated = false;
        crate::count!(A, {
            evaluated = true;
            1
        });
        crate::count_hot!(A, {
            evaluated = true;
            1
        });
        crate::timed!(A);
        crate::sampled!(A);
        crate::by_role!(FenceWait);
        crate::executed(1);
        crate::frame_begin();
        let v = crate::timed!(A, 7);
        assert!(!evaluated);
        assert_eq!(v, 7);
        crate::present_begin();
        crate::frame_end();
        crate::paced();
    }
}
