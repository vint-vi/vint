//! `create/streamed-geometry-reads`: the engine code that reads vertices,
//! indices and meshlets on the CPU, given an address it can read when the
//! content lies in video memory.
//!
//! Every reader takes the address from the content pointer (`+0x18`) of the
//! engine's buffer record. The instructions that load it are replaced by a
//! call of a stub of ours, one per shape ([`install::Form`]): the title's
//! registers in a [`Frame`], a function that writes the ones the replaced
//! instructions wrote, the registers back. A whole buffer is
//! [`cpu_copy::address`]; the first word of a meshlet buffer is
//! [`first_word`](crate::buffer::first_word), taken where the engine
//! constructs that buffer ([`construct_meshlets`]).

mod install;
#[cfg(test)]
mod tests;

use enginehook_contract::refusal::{Refusal, hex, stop_with};

use crate::buffer::record::off;
use crate::buffer::{DEVICE_MISSING, cpu_copy};
#[cfg(not(test))]
use crate::device::owner;
use crate::device::DeviceOwner;
pub use install::{audit, install, install_table};
#[cfg(test)]
use tests::owner;

pub const SEAM: &str = "create/streamed-geometry-reads";

/// The first word of a buffer in video memory whose construct took none.
pub const WORD_NOT_TAKEN: Refusal = Refusal::new("geometry-reads-word-not-taken");

/// The title's registers at a replaced instruction, as a stub pushed them.
#[repr(C)]
pub struct Frame {
    rax: u64,
    rcx: u64,
    rdx: u64,
    rbx: u64,
    rsi: u64,
    r8: u64,
    r9: u64,
    r10: u64,
    r11: u64,
    r14: u64,
    /// The stub's return address.
    back: u64,
    /// The title's stack, from its `rsp` up.
    stack: [u64; 7],
}

#[cold]
#[inline(never)]
fn refused(refusal: Refusal, record: u64) -> ! {
    stop_with(SEAM, refusal, &[("record", hex(record))])
}

fn answer<T>(record: u64, read: impl FnOnce(&DeviceOwner) -> Result<T, Refusal>) -> T {
    owner().ok_or(DEVICE_MISSING).and_then(read).unwrap_or_else(|why| refused(why, record))
}

/// Where the CPU reads the content of the buffer `record`.
///
/// # Safety
/// A live buffer record of the engine.
unsafe fn content(record: u64) -> u64 {
    // SAFETY: by this function's contract.
    answer(record, |owner| unsafe { cpu_copy::address(owner, record as *const u8) }) as u64
}

/// The first word of the content of the buffer `record`.
///
/// # Safety
/// As [`content`].
unsafe fn word(record: u64) -> u32 {
    answer(record, |owner| {
        // SAFETY: by this function's contract.
        unsafe {
            let content = (record as *const u8).add(off::BACKING).cast::<u64>().read_unaligned() as usize;
            owner.first_words().read(owner, content)?.ok_or(WORD_NOT_TAKEN)
        }
    })
}

/// `mov rax,[rdx+18h]; mov rcx,rsi`: the vertex reader.
unsafe extern "system" fn vertices(f: &mut Frame) {
    // SAFETY: the record the title is about to read (stub's contract).
    f.rax = unsafe { content(f.rdx) };
    f.rcx = f.rsi;
}

/// `mov rbx,[rcx+18h]; mov eax,eax`: the indices of a triangle walker.
unsafe extern "system" fn indices(f: &mut Frame) {
    // SAFETY: as in `vertices`.
    f.rbx = unsafe { content(f.rcx) };
    f.rax &= 0xFFFF_FFFF;
}

/// `mov r8,[rdx+18h]; mov rdx,[rsp+30h]`: the meshlets of a triangle walker.
unsafe extern "system" fn meshlets(f: &mut Frame) {
    // SAFETY: as in `vertices`.
    f.r8 = unsafe { content(f.rdx) };
    f.rdx = f.stack[6];
}

/// `mov rax,[rax+18h]; movzx ecx,word ptr [rax+rcx*2]`: the triangle iterator
/// of a geometry without meshlets, once per triangle.
unsafe extern "system" fn index(f: &mut Frame) {
    // SAFETY: as in `vertices`; `rcx` is an index of that buffer.
    unsafe {
        f.rax = content(f.rax);
        f.rcx = (f.rax as *const u16).add(f.rcx as usize).read_unaligned().into();
    }
}

/// `mov rax,[rax+18h]; shl ecx,4`: the meshlets of the triangle iterator,
/// `ecx` being how many they are.
unsafe extern "system" fn meshlets_shl(f: &mut Frame) {
    // SAFETY: as in `vertices`.
    f.rax = unsafe { content(f.rax) };
    f.rcx = u64::from((f.rcx as u32) << 4);
}

/// `mov rax,[rax+18h]; mov eax,[rax]`.
unsafe extern "system" fn first_word(f: &mut Frame) {
    // SAFETY: as in `vertices`.
    f.rax = u64::from(unsafe { word(f.rax) });
}

/// `mov rax,[rax+18h]; mov al,[rax+3]`: only `al` is read after it.
unsafe extern "system" fn first_flags(f: &mut Frame) {
    // SAFETY: as in `vertices`.
    f.rax = u64::from(unsafe { word(f.rax) } >> 24);
}

/// The first meshlet's page number: bits 17 to 29, as the title's `bextr`
/// with 0xD11 takes them.
fn page(word: u32) -> u64 {
    u64::from(word >> 17 & 0x1FFF)
}

/// `mov rax,[rax+18h]; bextr ebx,[rax],ecx`, `ecx` = 0xD11.
unsafe extern "system" fn first_page_rbx(f: &mut Frame) {
    // SAFETY: as in `vertices`.
    f.rbx = page(unsafe { word(f.rax) });
}

/// `mov rax,[rax+18h]; bextr r14d,[rax],ecx`, `ecx` = 0xD11.
unsafe extern "system" fn first_page_r14(f: &mut Frame) {
    // SAFETY: as in `vertices`.
    f.r14 = page(unsafe { word(f.rax) });
}

/// A stub that hands the title's registers to `$host` and takes them back.
/// Entered by the call that replaced the instructions, on the title's stack
/// aligned to 16 before it. The flags do not survive: no replaced shape is
/// followed by a use of them.
macro_rules! stub {
    ($($name:ident => $host:ident),+ $(,)?) => {$(
        #[unsafe(naked)]
        pub(crate) extern "system" fn $name() {
            core::arch::naked_asm!(
                "push r14",
                "push r11",
                "push r10",
                "push r9",
                "push r8",
                "push rsi",
                "push rbx",
                "push rdx",
                "push rcx",
                "push rax",
                "mov rcx, rsp",
                "sub rsp, 0x88",
                "movdqu [rsp+0x20], xmm0",
                "movdqu [rsp+0x30], xmm1",
                "movdqu [rsp+0x40], xmm2",
                "movdqu [rsp+0x50], xmm3",
                "movdqu [rsp+0x60], xmm4",
                "movdqu [rsp+0x70], xmm5",
                "call {host}",
                "movdqu xmm0, [rsp+0x20]",
                "movdqu xmm1, [rsp+0x30]",
                "movdqu xmm2, [rsp+0x40]",
                "movdqu xmm3, [rsp+0x50]",
                "movdqu xmm4, [rsp+0x60]",
                "movdqu xmm5, [rsp+0x70]",
                "add rsp, 0x88",
                "pop rax",
                "pop rcx",
                "pop rdx",
                "pop rbx",
                "pop rsi",
                "pop r8",
                "pop r9",
                "pop r10",
                "pop r11",
                "pop r14",
                "ret",
                host = sym $host,
            )
        }
    )+};
}

stub! {
    vertices_entry => vertices,
    indices_entry => indices,
    meshlets_entry => meshlets,
    index_entry => index,
    meshlets_shl_entry => meshlets_shl,
    first_word_entry => first_word,
    first_flags_entry => first_flags,
    first_page_rbx_entry => first_page_rbx,
    first_page_r14_entry => first_page_r14,
}

type Construct = unsafe extern "system" fn(*mut u8, usize) -> usize;

static CONSTRUCT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The call: `rcx` is the meshlet buffer's record, `rdx` the resource's map,
/// `r14` the geometry's meshlet part.
#[unsafe(naked)]
pub(crate) extern "system" fn construct_meshlets_entry() {
    core::arch::naked_asm!("mov r8, r14", "jmp {host}", host = sym construct_meshlets)
}

/// Constructs the buffer, then keeps its first word for the CPU when the
/// readers ask it: they all test the sign of the part's `+0x08` first.
///
/// # Safety
/// The title's call.
unsafe extern "system" fn construct_meshlets(record: *mut u8, map: usize, part: *const u8) -> usize {
    // SAFETY: the function the verified call reached, with its arguments; the
    // part is readable through `+0x10`; the record was just constructed on
    // this thread.
    unsafe {
        let construct: Construct = std::mem::transmute(CONSTRUCT.load(std::sync::atomic::Ordering::Relaxed));
        let made = construct(record, map);
        if part.add(8).cast::<i64>().read_unaligned() < 0 {
            answer(record as u64, |owner| owner.first_words().take(owner, record));
        }
        made
    }
}
