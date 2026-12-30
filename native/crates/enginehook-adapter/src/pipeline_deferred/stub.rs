//! The code of the two sites. Both run in the draw setup's frame, whose stack
//! is aligned and has room for a callee's four registers (it calls from there
//! itself), with the draw context in `rdi`.
//!
//! No volatile register lives past either site: both ways on reload `rax` and
//! come to a call of the list, for which they set `rcx` and `rdx` themselves;
//! only the way of a pipeline reads `rdx`, the pipeline.

/// `jmp rel32` to `to`, for the end of `code` at `at`.
fn jump(code: &mut Vec<u8>, at: usize, op: &[u8], to: usize) -> Option<()> {
    let next = at + code.len() + op.len() + 4;
    let rel = i32::try_from(to as i64 - next as i64).ok()?;
    code.extend_from_slice(op);
    code.extend_from_slice(&rel.to_le_bytes());
    Some(())
}

/// `mov rcx, rdi`, then a call of `hook`.
fn call(code: &mut Vec<u8>, hook: usize) {
    // mov rcx, rdi ; call [rip+2] ; jmp +8 ; the address
    code.extend_from_slice(&[0x48, 0x89, 0xF9, 0xFF, 0x15, 2, 0, 0, 0, 0xEB, 8]);
    code.extend_from_slice(&(hook as u64).to_le_bytes());
}

/// In place of `test rdx, rdx ; jz skip`: a pipeline goes on to `bind` at once;
/// without one `hook` is asked, and what it answers decides.
pub(super) fn missing(at: usize, hook: usize, bind: usize, skip: usize) -> Option<Vec<u8>> {
    // test rdx, rdx ; jz over the jump
    let mut code = vec![0x48, 0x85, 0xD2, 0x74, 5];
    jump(&mut code, at, &[0xE9], bind)?;
    call(&mut code, hook);
    // mov rdx, rax ; test rdx, rdx ; jnz bind ; jmp skip
    code.extend_from_slice(&[0x48, 0x89, 0xC2, 0x48, 0x85, 0xD2]);
    jump(&mut code, at, &[0x0F, 0x85], bind)?;
    jump(&mut code, at, &[0xE9], skip)?;
    Some(code)
}

/// In place of `pause` and `test`, the title's compare, whose flags the
/// instruction at `resume` reads: `hook` first, then the compare.
pub(super) fn portrait_wait(at: usize, hook: usize, test: &[u8], resume: usize) -> Option<Vec<u8>> {
    let mut code = Vec::new();
    call(&mut code, hook);
    code.extend_from_slice(test);
    jump(&mut code, at, &[0xE9], resume)?;
    Some(code)
}
