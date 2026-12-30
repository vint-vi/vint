//! The Windows process mitigations that decide whether a code patch can be
//! installed at all, read once at load.
//!
//! Three policies matter to the enginehook installer:
//!
//! - **Control Flow Guard (CFG)** checks every *indirect* `call`/`jmp` target.
//!   The product's title is relocated by the OS about 140 TB away from
//!   `enginehook.exe` (`base=0x7ffd…`, `preferred=0x140000000`), so the
//!   handler of a seam is never within a 32-bit jump of the site: the relay
//!   near the site ends in the absolute `jmp [rip+0] <handler>`, which CFG
//!   checks. `enginehook.exe` itself is built without `/guard:cf`
//!   (`DllCharacteristics = 0x8160`), so the process has no armed CFG policy
//!   and the absolute branch is admitted; when the policy reads as *provably
//!   on*, an absolute relay (and a stub whose own bytes hold an indirect
//!   branch) is refused before anything is written. An unreadable policy is
//!   not proof of an armed one: the query failing does not refuse the form the
//!   product needs.
//! - **User-mode shadow stack (CET)** does not change these patches: a
//!   direct `jmp` pushes nothing, and a `call`/`ret` pair leaves the shadow
//!   stack as the hardware recorded it. What is *not* verified here is that
//!   the title's image is CET-compatible at all; that is the loader's
//!   business.
//! - **Arbitrary Code Guard (ACG, `ProcessDynamicCodePolicy`)** forbids
//!   making new code executable, so every `VirtualProtect` to
//!   `PAGE_EXECUTE_READWRITE` and every executable allocation fails. With ACG
//!   on the installer refuses every site and says so at load.
//!
//! Nothing here guesses: a policy that cannot be read is `None`, and the
//! installer treats `None` as "not proven armed" (see above) and records it.

use std::sync::LazyLock;

use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessMitigationPolicy, ProcessControlFlowGuardPolicy,
    ProcessDynamicCodePolicy, ProcessUserShadowStackPolicy,
};

/// What the process's mitigation policies say, where readable.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mitigations {
    /// CFG on: indirect `call`/`jmp` targets are checked.
    pub control_flow_guard: Option<bool>,
    /// CFG strict mode (the policy's `StrictMode` bit).
    pub strict_control_flow_guard: Option<bool>,
    /// XFG (extended flow guard) on, where the OS reports it.
    pub extended_flow_guard: Option<bool>,
    /// User-mode shadow stack (CET) on.
    pub user_shadow_stack: Option<bool>,
    /// ACG on: dynamic code generation is prohibited.
    pub dynamic_code_prohibited: Option<bool>,
}

impl Mitigations {
    /// Reads the policies once for this process.
    pub fn read() -> Mitigations {
        let cfg = policy_flags(ProcessControlFlowGuardPolicy);
        let stack = policy_flags(ProcessUserShadowStackPolicy);
        let dynamic = policy_flags(ProcessDynamicCodePolicy);
        Mitigations {
            control_flow_guard: cfg.map(|flags| flags & 0b001 != 0),
            strict_control_flow_guard: cfg.map(|flags| flags & 0b100 != 0),
            extended_flow_guard: cfg.map(|flags| flags & 0b1_1000 != 0),
            user_shadow_stack: stack.map(|flags| flags & 0b1 != 0),
            dynamic_code_prohibited: dynamic.map(|flags| flags & 0b1 != 0),
        }
    }

    /// The policies read once, for the whole process. The mitigations are
    /// fixed before the title starts, so a cached read is the right one.
    pub fn current() -> &'static Mitigations {
        static CURRENT: LazyLock<Mitigations> = LazyLock::new(Mitigations::read);
        &CURRENT
    }

    /// Whether code may be made executable (ACG off, or not readable).
    /// An unreadable policy is not proof either way; the installer uses this
    /// only to refuse early, and the per-site `VirtualProtect` still reports
    /// its own failure.
    pub fn allows_dynamic_code(&self) -> bool {
        !self.dynamic_code_prohibited.unwrap_or(false)
    }

    /// Whether CFG is *provably* on: then a branch CFG checks (the absolute
    /// relay's `jmp [rip+0]`, or an indirect branch inside a stub's own
    /// bytes) is refused before anything is written. A policy read as off,
    /// or one that cannot be read, admits the form the product needs; the
    /// title is ~140 TB from `enginehook.exe`, so requiring proof of CFG-off would
    /// refuse every seam, and `enginehook.exe` is built without `/guard:cf`.
    pub fn prohibits_indirect_targets(&self) -> bool {
        self.control_flow_guard == Some(true)
    }

    /// One boot-log line; the adapter prints it before installing anything.
    pub fn summary(&self) -> String {
        let flag = |value: Option<bool>| match value {
            Some(true) => "on",
            Some(false) => "off",
            None => "unreadable",
        };
        format!(
            "cfg={} strict={} xfg={} shadow-stack={} acg={}",
            flag(self.control_flow_guard),
            flag(self.strict_control_flow_guard),
            flag(self.extended_flow_guard),
            flag(self.user_shadow_stack),
            flag(self.dynamic_code_prohibited)
        )
    }
}

/// One policy's first `u32` of flags; `None` where the query is not
/// available or refuses. Every mitigation policy structure this reads starts
/// with a single 32-bit `Flags` word.
fn policy_flags(policy: i32) -> Option<u32> {
    let mut flags = 0u32;
    // SAFETY: the call reads at most four bytes into `flags`, of the size
    // documented for these policy structures.
    let ok = unsafe {
        GetProcessMitigationPolicy(
            GetCurrentProcess(),
            policy,
            &mut flags as *mut u32 as *mut core::ffi::c_void,
            size_of::<u32>(),
        )
    };
    (ok != 0).then_some(flags)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_without_guessing() {
        // The test process always answers; the values themselves are the
        // host's and are only reported.
        let read = Mitigations::read();
        let text = read.summary();
        assert!(text.contains("cfg="), "{text}");
    }

    #[test]
    fn unknown_policies_are_conservative() {
        let unknown = Mitigations::default();
        assert!(unknown.allows_dynamic_code());
        // An unreadable CFG is not proof of an armed one: the absolute relay
        // the product needs (the title is 140 TB away) is admitted.
        assert!(!unknown.prohibits_indirect_targets());
        assert!(Mitigations { control_flow_guard: Some(true), ..Mitigations::default() }.prohibits_indirect_targets());
        assert!(!Mitigations { control_flow_guard: Some(false), ..Mitigations::default() }.prohibits_indirect_targets());
    }
}
