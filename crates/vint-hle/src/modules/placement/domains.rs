//! Scheduling policy for two identical eight-core L3 domains.
//! Preserve the title's separation of job and recording processors without
//! limiting the eight recorders to the five virtual processor numbers.
use super::{
    CACHE, GroupAffinity, Mode, RECORDING_PROCESSORS, bound_to, classed_cores, described, host,
    listed, mode, single_ccd_on, word,
};
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Copy)]
struct Domains {
    jobs: u64,
    recorders: u64,
    primary: u64,
}

impl Domains {
    /// Only restrict recorders. A shared pool leaves placement within it
    /// to the OS and makes no assumptions about thread IDs or SMT numbering.
    fn recording_pool(mut self, one_per_core: bool) -> Self {
        if one_per_core {
            self.recorders &= self.primary;
        }
        self
    }

    fn pick(self, group: u16, mask: u64) -> Option<u64> {
        if mask == 0 || group != 0 {
            return None;
        }
        if mask & !RECORDING_PROCESSORS == 0 {
            Some(self.recorders)
        } else if mask & !0xff == 0 {
            Some(self.jobs)
        } else {
            None
        }
    }
}

fn choose(cores: &[(u8, u64)], caches: &[(u64, u64)], allowed: u64) -> Option<Domains> {
    let &[(size, a), (other, b)] = caches else {
        return None;
    };
    if size == 0
        || size != other
        || a & b != 0
        || a | b != allowed
        || a.count_ones() != b.count_ones()
        || cores.len() != 16
    {
        return None;
    }
    let mut seen = 0;
    let mut primary = 0;
    let mut under_a = 0;
    for &(class, mask) in cores {
        if class != cores[0].0
            || mask == 0
            || mask & seen != 0
            || mask.count_ones() != cores[0].1.count_ones()
        {
            return None;
        }
        seen |= mask;
        primary |= mask & mask.wrapping_neg();
        if mask & a == mask {
            under_a += 1;
        } else if mask & b != mask {
            return None;
        }
    }
    if seen != allowed || under_a != 8 {
        return None;
    }
    let (jobs, recorders) = if a.trailing_zeros() < b.trailing_zeros() {
        (a, b)
    } else {
        (b, a)
    };
    Some(Domains {
        jobs,
        recorders,
        primary,
    })
}

fn system_domains() -> Option<Domains> {
    let process = host!("kernel32.dll", "GetCurrentProcess": extern "system" fn() -> *mut c_void)();
    let get = host!("kernel32.dll", "GetProcessAffinityMask": extern "system" fn(*mut c_void, *mut usize, *mut usize) -> i32);
    let (mut allowed, mut system) = (0usize, 0usize);
    if get(process, &mut allowed, &mut system) == 0 || allowed != system {
        return None;
    }
    let cores = classed_cores().ok()?;
    let mut caches = Vec::new();
    for item in described(CACHE)? {
        if item.len() < 56 || word(&item, 48, 2) != 0 {
            return None;
        }
        if item[8] == 3 {
            caches.push((word(&item, 12, 4), word(&item, 40, 8)));
        }
    }
    choose(&cores, &caches, allowed as u64)
}

fn enabled(value: Option<std::ffi::OsString>) -> bool {
    value.is_none_or(|v| v == "1")
}

/// Called from the existing title placement API. Only a successful placement
/// consumes the request. The default path still returns the previous mask.
pub(super) fn split(
    thread: *mut c_void,
    asked: GroupAffinity,
    previous: *mut GroupAffinity,
) -> bool {
    static SPLIT: OnceLock<Option<Domains>> = OnceLock::new();
    let Some(layout) = SPLIT.get_or_init(|| {
        if !enabled(std::env::var_os("VINT_SPLIT_RECORDERS")) {
            return None;
        }
        if mode() != Mode::Fast || single_ccd_on() || bound_to().is_some() {
            tracing::warn!("Vint recorder split conflicts with another placement policy");
            return None;
        }
        let single = enabled(std::env::var_os("VINT_PRIMARY_RECORDERS"));
        let selected = system_domains().map(|d| d.recording_pool(single));
        if let Some(d) = selected {
            tracing::info!(
                jobs = listed(d.jobs),
                recorders = listed(d.recorders),
                "Vint recorder split across L3 domains"
            );
        } else {
            tracing::warn!("Vint recorder split has no matching unrestricted dual L3 topology");
        }
        selected
    }) else {
        return false;
    };
    let Some(mask) = layout.pick(asked.group, asked.mask as u64) else {
        return false;
    };
    let set = host!("kernel32.dll", "SetThreadGroupAffinity": extern "system" fn(*mut c_void, *const GroupAffinity, *mut GroupAffinity) -> i32);
    let affinity = GroupAffinity {
        mask: mask as usize,
        ..asked
    };
    if set(thread, &affinity, previous) == 0 {
        tracing::warn!(error = %std::io::Error::last_os_error(), "Vint recorder split declined");
        return false;
    }
    static SEEN: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !seen.contains(&asked.mask) {
        seen.push(asked.mask);
        tracing::info!(
            console = listed(asked.mask as u64),
            processors = listed(mask),
            "Vint recorder split applied"
        );
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    const L3: [(u64, u64); 2] = [(32 << 20, 0xffff_0000), (32 << 20, 0xffff)];

    fn cores() -> Vec<(u8, u64)> {
        (0..16).map(|k| (0, 3 << (2 * k))).collect()
    }

    #[test]
    fn recorder_defaults_and_explicit_opt_out() {
        assert!(enabled(None));
        assert!(enabled(Some("1".into())));
        assert!(!enabled(Some("0".into())));
        assert!(!enabled(Some("".into())));
    }

    #[test]
    fn symmetric_domains_require_two_complete_eight_core_caches() {
        let all = 0xffff_ffff;
        let c = cores();
        let d = choose(&c, &L3, all).unwrap();
        assert_eq!((d.jobs, d.recorders), (0xffff, 0xffff_0000));
        assert!(choose(&c, &L3[..1], all).is_none());
        assert!(choose(&c, &[(32, 0xffff), (16, 0xffff_0000)], all).is_none());
        assert!(choose(&c, &[(32, 0xffff), (32, 0xffff_0001)], all).is_none());
        assert!(choose(&c, &[(32, 0xfffe), (32, 0xffff_0001)], all).is_none());
        assert!(choose(&c, &L3, all ^ 1).is_none());
        assert!(choose(&c[..14], &L3, all).is_none());
        let mut asymmetric = c;
        asymmetric[1].0 = 1;
        assert!(choose(&asymmetric, &L3, all).is_none());
        asymmetric[1] = asymmetric[0];
        assert!(choose(&asymmetric, &L3, all).is_none());
    }

    #[test]
    fn only_known_unmixed_console_placements_select_a_domain() {
        let d = choose(&cores(), &L3, 0xffff_ffff).unwrap();
        for mask in [1, 0x80, 0xff] {
            assert_eq!(d.pick(0, mask), Some(0xffff));
        }
        for mask in [0x100, 0x1000, 0x1f00] {
            assert_eq!(d.pick(0, mask), Some(0xffff_0000));
        }
        for mask in [0, 0x101, 0x2000, 0x3fff, u64::MAX] {
            assert_eq!(d.pick(0, mask), None);
        }
        assert_eq!(d.pick(1, 0x1f00), None);
    }

    #[test]
    fn one_sibling_per_recording_core_never_changes_the_job_group() {
        // The first logical processor in each physical core need not be even.
        let cpus: Vec<_> = (0..8)
            .flat_map(|i| [(0, 0x0101u64 << i), (0, 0x0101u64 << (16 + i))])
            .collect();
        for (maps, expected) in [(cores(), 0x5555_0000), (cpus, 0x00ff_0000)] {
            let d = choose(&maps, &L3, 0xffff_ffff).unwrap();
            let limited = d.recording_pool(true);
            assert_eq!(limited.jobs, 0xffff);
            assert_eq!(limited.recorders, expected);
            assert_eq!(limited.pick(0, 0x1f00), Some(expected));
            assert_eq!(d.recording_pool(false).recorders, 0xffff_0000);
            for (_, mask) in maps {
                if mask & d.recorders != 0 {
                    assert_eq!((mask & limited.recorders).count_ones(), 1);
                }
            }
        }
    }

    #[test]
    fn single_threaded_cores_keep_their_original_recording_mask() {
        let cpus: Vec<_> = (0..16).map(|i| (0, 1 << i)).collect();
        let d = choose(&cpus, &[(32, 0xff), (32, 0xff00)], 0xffff).unwrap();
        assert_eq!(d.recording_pool(true).recorders, d.recorders);
    }

    #[test]
    #[ignore = "requires an unrestricted symmetric dual eight-core host"]
    fn validate_domains_on_local_host() {
        let d = system_domains().expect("two symmetric eight-core L3 domains");
        assert_eq!(d.jobs & d.recorders, 0);
        let pool = d.recording_pool(true);
        assert_eq!(pool.recorders.count_ones(), 8);
        assert_eq!(pool.jobs, d.jobs);
        println!("one sibling per core {}", listed(pool.recorders));
        println!(
            "job processors {} recording processors {}",
            listed(d.jobs),
            listed(d.recorders)
        );
    }
}
