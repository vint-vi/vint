//! Rate limits for diagnostics on hot paths, available in every build.
//!
//! A warning inside a per-draw or per-resource path must not format a string
//! thousands of times a second. `once!` runs its body the first time the call
//! site is reached; `every!(n, ..)` runs it on the 1st, (n+1)th, ... time.
//! The cost when the body is skipped is one relaxed atomic.

/// Runs the body only the first time this call site is reached.
#[macro_export]
macro_rules! once {
    ($($body:tt)*) => {{
        static DONE: ::std::sync::atomic::AtomicBool = ::std::sync::atomic::AtomicBool::new(false);
        if !DONE.load(::std::sync::atomic::Ordering::Relaxed)
            && !DONE.swap(true, ::std::sync::atomic::Ordering::Relaxed)
        {
            $($body)*
        }
    }};
}

/// Runs the body on the 1st, (n+1)th, (2n+1)th ... time this call site is reached.
#[macro_export]
macro_rules! every {
    ($n:expr, $($body:tt)*) => {{
        static HITS: ::std::sync::atomic::AtomicU64 = ::std::sync::atomic::AtomicU64::new(0);
        let n: u64 = $n;
        if HITS.fetch_add(1, ::std::sync::atomic::Ordering::Relaxed) % n.max(1) == 0 {
            $($body)*
        }
    }};
}

#[cfg(test)]
mod tests {
    #[test]
    fn once_and_every_limit_the_body() {
        let mut ones = 0;
        let mut evens = 0;
        for _ in 0..10 {
            crate::once! { ones += 1; }
            crate::every!(4, { evens += 1; });
        }
        assert_eq!(ones, 1);
        assert_eq!(evens, 3); // hits 0, 4, 8
    }
}
