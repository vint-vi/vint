//! Something of ours done right after one call in the title's code returns,
//! whatever the function called takes and returns.
//!
//! The call (`E8 rel32`) is aimed at a stub that names the site and jumps
//! to a thunk. The thunk keeps the return address aside, puts its own
//! second half in its place and jumps to the function the title called,
//! which so runs with the argument registers (rcx, rdx, r8, r9, r10, xmm0
//! to xmm3) and the stack exactly as the title set them. When it returns, the thunk calls what was asked for, with the
//! first argument (rcx) the function was called with, and returns to the
//! title with the function's rax and xmm0. While the function runs, a walk
//! of the thread's stack is wrong above it: the address it returns to is
//! no function's.

use std::cell::RefCell;
use std::sync::Mutex;

use crate::detour::{DetourError, call_site};
use crate::thunks::{Allocation, callback_stub};

/// A site: the function its call named, and what runs after it (with the
/// call's rcx and the site's cookie).
#[derive(Clone, Copy)]
struct Site {
    callee: usize,
    after: fn(usize, usize),
    cookie: usize,
}

static SITES: Mutex<Vec<Site>> = Mutex::new(Vec::new());

thread_local! {
    /// The calls under way on this thread: site, return address, rcx.
    static UNDER_WAY: RefCell<Vec<(usize, usize, usize)>> = const { RefCell::new(Vec::new()) };
}

extern "C" fn enter(site: usize, back: usize, first: usize) -> usize {
    UNDER_WAY.with_borrow_mut(|calls| calls.push((site, back, first)));
    SITES.lock().unwrap_or_else(|e| e.into_inner())[site].callee
}

extern "C" fn leave() -> usize {
    let (site, back, first) = UNDER_WAY
        .with_borrow_mut(|calls| calls.pop())
        .expect("a call that was entered");
    let site = SITES.lock().unwrap_or_else(|e| e.into_inner())[site];
    (site.after)(first, site.cookie);
    back
}

unsafe extern "C" {
    fn vint_after_thunk();
}

std::arch::global_asm!(
    "
    .globl vint_after_thunk
    .def vint_after_thunk; .scl 2; .type 32; .endef
vint_after_thunk:
    push rcx
    push rdx
    push r8
    push r9
    sub rsp, 0x68
    movups [rsp + 0x20], xmm0
    movups [rsp + 0x30], xmm1
    movups [rsp + 0x40], xmm2
    movups [rsp + 0x50], xmm3
    mov [rsp + 0x60], r10
    mov r8, rcx
    mov rdx, [rsp + 0x88]
    mov rcx, r11
    call {enter}
    movups xmm0, [rsp + 0x20]
    movups xmm1, [rsp + 0x30]
    movups xmm2, [rsp + 0x40]
    movups xmm3, [rsp + 0x50]
    mov r10, [rsp + 0x60]
    add rsp, 0x68
    pop r9
    pop r8
    pop rdx
    pop rcx
    lea r11, [rip + 2f]
    mov [rsp], r11
    jmp rax
2:
    sub rsp, 0x40
    mov [rsp + 0x20], rax
    movups [rsp + 0x28], xmm0
    call {leave}
    mov r11, rax
    mov rax, [rsp + 0x20]
    movups xmm0, [rsp + 0x28]
    add rsp, 0x40
    jmp r11
    ",
    enter = sym enter,
    leave = sym leave,
);

/// Makes the call at `target` (the bytes `old`, `E8 rel32`) run `after`
/// when the function it names has returned, with the rcx that function
/// was called with and `cookie`.
///
/// # Safety
/// `target` is a call instruction of mapped title code with the bytes
/// `old`; the function it names returns to its caller (no jump out past
/// it, no exception through it); no title code runs yet.
pub unsafe fn call_after(
    target: usize,
    old: &[u8; 5],
    after: fn(usize, usize),
    cookie: usize,
) -> Result<(), DetourError> {
    let callee = (target + 5)
        .wrapping_add_signed(i32::from_le_bytes([old[1], old[2], old[3], old[4]]) as isize);
    // Reserve the index while installing the call. A failed installation
    // must leave neither a dead site nor an executable page behind.
    let mut sites = SITES.lock().unwrap_or_else(|e| e.into_inner());
    let code = callback_stub(sites.len(), vint_after_thunk as *const () as usize);
    let stub = Allocation::new(code.len()).map_err(|_| DetourError::NoRoom(target))?;
    // SAFETY: the fresh allocation is writable and exactly the size of the code.
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), stub.base(), code.len()) };
    stub.seal()
        .map_err(|_| DetourError::Protect(stub.base() as usize))?;
    // SAFETY: the contract excludes concurrent title code. Keep the stub
    // and its site for the lifetime of the installed call.
    unsafe { call_site(target, old, stub.base() as usize) }?;
    stub.publish();
    sites.push(Site {
        callee,
        after,
        cookie,
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_installed_callbacks_get_a_site_and_preserve_the_result() {
        static SEEN: Mutex<Option<(usize, usize)>> = Mutex::new(None);
        fn record(first: usize, cookie: usize) {
            *SEEN.lock().unwrap() = Some((first, cookie));
        }
        // A synthetic Win64 caller followed by a two-argument addition.
        let bytes = [
            0x48, 0x83, 0xec, 0x28, 0xe8, 5, 0, 0, 0, 0x48, 0x83, 0xc4, 0x28, 0xc3, 0x48, 0x8d,
            0x04, 0x11, 0xc3,
        ];
        let page = Allocation::new(bytes.len()).unwrap();
        // SAFETY: our fresh page, not running until the call below.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), page.base(), bytes.len()) };
        page.seal().unwrap();
        let call = page.base() as usize + 4;
        let before = SITES.lock().unwrap().len();
        // SAFETY: a five-byte call inside this test's private page.
        unsafe {
            assert!(call_after(call, &[0xe8, 6, 0, 0, 0], record, 1).is_err());
            assert_eq!(SITES.lock().unwrap().len(), before);
            call_after(call, &[0xe8, 5, 0, 0, 0], record, 7).unwrap();
            let add: extern "C" fn(usize, usize) -> usize = std::mem::transmute(page.base());
            assert_eq!(add(40, 2), 42);
        }
        assert_eq!(*SEEN.lock().unwrap(), Some((40, 7)));
    }
}
