//! The tiled lighting's depth: a depth target whose one UAV pass overwrites
//! every texel, stated by its create call.
//!
//! Two targets have the same record (D32S8, bind 0x1C8, render-sized): the
//! tiled lighting's depth, which one compute fills whole, and the mirror
//! reflection's depth (the same call), into which a draw list writes only the
//! texels the mirror covers. The record cannot tell them apart, so the decode
//! gives both the kind that keeps the old content (`UavCompanion::Depth`) and
//! the row's hook states the exception for the one create under the tiled
//! lighting's call.
//!
//! The same create makes the tiled lighting's class target. Nothing writes
//! that one but its two plane UAVs, so its call states that the companions
//! hold the content at every enter (`UavCompanion::DepthStencilHeld`; "The
//! class target").
//!
//! It makes the output-size depth too. With an upscaler the title's depth
//! upscale fills it whole through its one UAV; at native resolution the title
//! gives it no UAV and copies the scene depth, so the call states nothing then
//! ("The output-size depth").

use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::plan::{TexturePlan, UavCompanion};
use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::count;

use super::{NOT_INSTALLED, WHOLE_WRITE_NESTED, WHOLE_WRITE_NO_CREATE, WHOLE_WRITE_SHAPE};

pub const CALLEE: usize = 0x1d9_62a0;

/// What a create call states of its target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Statement {
    /// The one UAV pass overwrites every texel.
    Overwritten,
    /// Nothing but the target's UAVs ever writes it.
    Held,
    /// The output-size depth: its one UAV pass overwrites every texel, when it
    /// has a UAV at all.
    Output,
}

thread_local! {
    /// The armed statement, and whether a create took it.
    static STATED: Cell<Option<(Statement, bool)>> = const { Cell::new(None) };
}

static CREATE: AtomicUsize = AtomicUsize::new(0);

/// Publishes the engine's create (the row's verified callee).
pub(super) fn set_callee(address: usize) {
    CREATE.store(address, Ordering::Release);
}

/// The statement of the create running now on this thread. Taken once.
pub fn take() -> Option<Statement> {
    STATED.with(|stated| match stated.get() {
        Some((statement, false)) => {
            stated.set(Some((statement, true)));
            Some(statement)
        }
        _ => None,
    })
}

/// The host format of the output-size depth, with a UAV or without.
const OUTPUT_FORMAT: Option<u32> = UavCompanion::Depth32.target_format();

/// The stated create's plan: its companions take nothing in at an enter.
/// Refuses any target but the one each statement is proven for.
pub(crate) fn state(plan: &mut TexturePlan, statement: Statement) -> Result<(), Refusal> {
    plan.flags.uav_companion = match (statement, plan.flags.uav_companion) {
        (Statement::Overwritten, UavCompanion::Depth) => UavCompanion::DepthOverwritten,
        (Statement::Held, UavCompanion::DepthStencil) => UavCompanion::DepthStencilHeld,
        (Statement::Output, UavCompanion::Depth32) => UavCompanion::Depth32Overwritten,
        // Output size = render size: the same create without the UAV bind.
        (Statement::Output, UavCompanion::None) if plan.flags.depth_stencil && Some(plan.format) == OUTPUT_FORMAT => {
            UavCompanion::None
        }
        _ => return Err(WHOLE_WRITE_SHAPE),
    };
    count!(super::WHOLE_WRITE_APPLIED);
    Ok(())
}

/// Runs `body` with the statement armed for the one create under it.
pub(crate) fn under_statement<R>(statement: Statement, body: impl FnOnce() -> R) -> Result<R, Refusal> {
    if STATED.with(|stated| stated.get()).is_some() {
        return Err(WHOLE_WRITE_NESTED);
    }
    STATED.with(|stated| stated.set(Some((statement, false))));
    let out = body();
    let taken = STATED.with(|stated| stated.replace(None)) == Some((statement, true));
    if taken { Ok(out) } else { Err(WHOLE_WRITE_NO_CREATE) }
}

type NamedCreate = extern "system" fn(u64, u64, u64, u64, u64, u64) -> u64;

/// The call-site hook of the engine's call: same six arguments, same return
/// (the engine's record or 0).
pub extern "system" fn whole_write_create(a1: u64, a2: u64, a3: u64, a4: u64, a5: u64, a6: u64) -> u64 {
    create_under(Statement::Overwritten, [a1, a2, a3, a4, a5, a6])
}

/// The same hook at the engine's call of it, the class target's.
pub extern "system" fn held_create(a1: u64, a2: u64, a3: u64, a4: u64, a5: u64, a6: u64) -> u64 {
    create_under(Statement::Held, [a1, a2, a3, a4, a5, a6])
}

/// The same hook at the engine's call of it, the output-size depth's.
pub extern "system" fn output_create(a1: u64, a2: u64, a3: u64, a4: u64, a5: u64, a6: u64) -> u64 {
    create_under(Statement::Output, [a1, a2, a3, a4, a5, a6])
}

fn create_under(statement: Statement, [a1, a2, a3, a4, a5, a6]: [u64; 6]) -> u64 {
    count!(super::WHOLE_WRITE_CALLS);
    let create = CREATE.load(Ordering::Acquire);
    if create == 0 {
        super::call_sites::stop_located(NOT_INSTALLED, &[]);
    }
    // SAFETY: the engine function the row's rel32 named, verified before any
    // byte was patched; same signature.
    let engine: NamedCreate = unsafe { std::mem::transmute::<usize, NamedCreate>(create) };
    match under_statement(statement, || engine(a1, a2, a3, a4, a5, a6)) {
        Ok(record) => record,
        Err(refusal) => super::call_sites::stop_located(refusal, &[]),
    }
}
