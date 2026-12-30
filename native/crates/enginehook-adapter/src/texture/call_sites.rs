//! The stops of the call rows (CPU texel readers, the DirectStorage page-out,
//! the CPU-address readback): each names the texture it was asked about, so
//! the stop is fixable from the log alone.
//!
//! Every such call passes `rcx = [rec+0x18]` and `rdx = [rec+0x20]` (the
//! native `ID3D12Resource*` the create seam published). The stop line carries
//! both as hex fields: the memory report looks them up in the book and prints
//! the entry (kind, format, dims, purpose, state, creator). It also names the
//! row (its name carries the function that holds the call), the call site and
//! the title frame above it.
//!
//! Names are registered at install; the stop path reads them once, cold.

use std::sync::Mutex;

use enginehook_contract::refusal::{Field, Refusal, Value, stop_with};
use enginehook_seam::stack::{describe, title_callers, title_rva};

use super::SEAM_CREATE;

/// `(rva of the call, row name)` of every installed CPU-address row.
static NAMES: Mutex<Vec<(usize, String)>> = Mutex::new(Vec::new());

/// Length of the `call rel32` each row replaces: the return address is the
/// call's RVA plus this.
const CALL_LEN: usize = 5;

/// Registers row `name` at the call `rva` (install time).
pub(super) fn name(rva: usize, name: &str) {
    if let Ok(mut names) = NAMES.lock() {
        names.push((rva, name.to_owned()));
    }
}

/// The row whose call returns to `return_rva`. Pure.
pub(super) fn site_name(names: &[(usize, String)], return_rva: usize) -> Option<&str> {
    let call = return_rva.checked_sub(CALL_LEN)?;
    names.iter().find(|(rva, _)| *rva == call).map(|(_, name)| name.as_str())
}

/// Stops at `create/texture` with `fields` plus the two meaningful title
/// frames above the create funnel (`returns_to`, then `caller`; `-` where
/// there is none): the code that asked for the texture. Every create/texture
/// stop goes through here or adds the same two fields itself.
#[cold]
#[inline(never)]
pub(super) fn stop_located(refusal: Refusal, fields: &[Field<'_>]) -> ! {
    let [call, above] = title_callers();
    let show = |pc: usize| if pc == 0 { "-".to_owned() } else { describe(pc) };
    let (call, above) = (show(call), show(above));
    let mut all: Vec<Field<'_>> = Vec::with_capacity(fields.len() + 2);
    all.extend(fields.iter().map(|(k, v)| (*k, *v)));
    all.push(("returns_to", Value::Show(&call)));
    all.push(("caller", Value::Show(&above)));
    stop_with(SEAM_CREATE, refusal, &all)
}

/// Stops with the texture the call asked about (`source` = `[rec+0x18]`,
/// `resource` = `[rec+0x20]`), the row, the call site and its caller.
#[cold]
#[inline(never)]
pub(super) fn stop_at_call(refusal: Refusal, source: u64, resource: u64) -> ! {
    let [call, above] = title_callers();
    let row = title_rva(call)
        .and_then(|(rva, _)| {
            let names = NAMES.lock().ok()?;
            site_name(&names, rva).map(str::to_owned)
        })
        .unwrap_or_else(|| "-".to_owned());
    let call = if call == 0 { "-".to_owned() } else { describe(call) };
    let above = if above == 0 { "-".to_owned() } else { describe(above) };
    stop_with(
        SEAM_CREATE,
        refusal,
        &[
            ("row", Value::Show(&row)),
            ("resource", Value::Hex(resource)),
            ("source", Value::Hex(source)),
            ("returns_to", Value::Show(&call)),
            ("caller", Value::Show(&above)),
        ],
    )
}
