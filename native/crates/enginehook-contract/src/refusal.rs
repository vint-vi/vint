//! The only failure: a named refusal, and the strict stop it leads to.
//!
//! There is no fallback, no original replay and no "decline": a seam either
//! handles the request or refuses it by name, and the product stops there.
//!
//! A stop carries its context as typed fields ([`stop_with`]): the slot, the
//! code, the host's `HRESULT`, the object. The fields are plain values built
//! at the stop's call site, which is cold; nothing is formatted or allocated
//! until the stop runs. The line is written synchronously through
//! [`crate::sink`] (stderr and the run log, flushed) before the panic the
//! process hook turns into an abort, so it can never be lost in a queue.

use std::fmt;

/// A named reason a request cannot be handled. The name is kebab-case and
/// stable (logs and docs grep for it).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Refusal(&'static str);

impl Refusal {
    pub const fn new(name: &'static str) -> Self {
        Self(name)
    }

    pub const fn name(self) -> &'static str {
        self.0
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Refusal {}

/// One typed detail of a stop. Built only where the stop is raised.
#[derive(Clone, Copy)]
pub enum Value<'a> {
    /// An unsigned count, size or index, in decimal.
    U(u64),
    /// A signed value, in decimal.
    I(i64),
    /// An offset, address, flag word or format code, in hex.
    Hex(u64),
    /// A host status code: hex and its name (`0x80070057:E_INVALIDARG`).
    Hr(i32),
    /// A stable name.
    Name(&'static str),
    /// Free text (an error's own `Display`), quoted.
    Show(&'a dyn fmt::Display),
    /// A yes/no fact.
    Bool(bool),
}

/// A stop's field: a stable key and its value.
pub type Field<'a> = (&'static str, Value<'a>);

/// An offset, address or code shown in hex.
pub fn hex(value: impl Into<u64>) -> Value<'static> {
    Value::Hex(value.into())
}

/// A host `HRESULT` (its raw 32-bit value).
pub const fn hresult(code: i32) -> Value<'static> {
    Value::Hr(code)
}

impl From<u64> for Value<'_> {
    fn from(v: u64) -> Self {
        Value::U(v)
    }
}
impl From<u32> for Value<'_> {
    fn from(v: u32) -> Self {
        Value::U(v.into())
    }
}
impl From<usize> for Value<'_> {
    fn from(v: usize) -> Self {
        Value::U(v as u64)
    }
}
impl From<i64> for Value<'_> {
    fn from(v: i64) -> Self {
        Value::I(v)
    }
}
impl From<i32> for Value<'_> {
    fn from(v: i32) -> Self {
        Value::I(v.into())
    }
}
impl From<bool> for Value<'_> {
    fn from(v: bool) -> Self {
        Value::Bool(v)
    }
}
impl From<&'static str> for Value<'_> {
    fn from(v: &'static str) -> Self {
        Value::Name(v)
    }
}
impl<'a> From<&'a dyn fmt::Display> for Value<'a> {
    fn from(v: &'a dyn fmt::Display) -> Self {
        Value::Show(v)
    }
}

impl fmt::Display for Value<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Value::U(v) => write!(f, "{v}"),
            Value::I(v) => write!(f, "{v}"),
            Value::Hex(v) => write!(f, "{v:#x}"),
            Value::Hr(code) => write!(f, "{:#010x}:{}", code as u32, hresult_name(code)),
            Value::Name(v) => f.write_str(v),
            Value::Show(v) => write!(f, "\"{}\"", v.to_string().replace('"', "'")),
            Value::Bool(v) => write!(f, "{v}"),
        }
    }
}

/// The symbolic name of the host codes a graphics stop can carry. A code not
/// listed is `unnamed`: the hex beside it is still exact.
pub const fn hresult_name(code: i32) -> &'static str {
    match code as u32 {
        0x0000_0000 => "S_OK",
        0x0000_0001 => "S_FALSE",
        0x8000_4001 => "E_NOTIMPL",
        0x8000_4002 => "E_NOINTERFACE",
        0x8000_4003 => "E_POINTER",
        0x8000_4004 => "E_ABORT",
        0x8000_4005 => "E_FAIL",
        0x8000_FFFF => "E_UNEXPECTED",
        0x8007_0005 => "E_ACCESSDENIED",
        0x8007_0006 => "E_HANDLE",
        0x8007_000E => "E_OUTOFMEMORY",
        0x8007_0057 => "E_INVALIDARG",
        0x887A_0001 => "DXGI_ERROR_INVALID_CALL",
        0x887A_0002 => "DXGI_ERROR_NOT_FOUND",
        0x887A_0003 => "DXGI_ERROR_MORE_DATA",
        0x887A_0004 => "DXGI_ERROR_UNSUPPORTED",
        0x887A_0005 => "DXGI_ERROR_DEVICE_REMOVED",
        0x887A_0006 => "DXGI_ERROR_DEVICE_HUNG",
        0x887A_0007 => "DXGI_ERROR_DEVICE_RESET",
        0x887A_000A => "DXGI_ERROR_WAS_STILL_DRAWING",
        0x887A_0020 => "DXGI_ERROR_DRIVER_INTERNAL_ERROR",
        0x887A_0022 => "DXGI_ERROR_NOT_CURRENTLY_AVAILABLE",
        0x887A_0026 => "DXGI_ERROR_ACCESS_LOST",
        0x887A_002D => "DXGI_ERROR_SDK_COMPONENT_MISSING",
        0x887E_0001 => "D3D12_ERROR_ADAPTER_NOT_FOUND",
        0x887E_0002 => "D3D12_ERROR_DRIVER_VERSION_MISMATCH",
        0x887E_0003 => "D3D12_ERROR_INVALID_REDIST",
        _ => "unnamed",
    }
}

/// The stop line, pure so the format is testable:
/// `STRICT STOP seam=<seam> refusal=<name> <key>=<value>... at=<file:line>`.
pub fn line(seam: &str, refusal: Refusal, fields: &[Field<'_>], at: &std::panic::Location<'_>) -> String {
    use fmt::Write;
    let mut line = format!("STRICT STOP seam={seam} refusal={refusal}");
    for (key, value) in fields {
        let _ = write!(line, " {key}={value}");
    }
    let _ = write!(line, " at={}:{}", at.file(), at.line());
    line
}

/// The hex fields of a stop that can be addresses (at least 64 KiB), at
/// most [`ADDRESSES_MOST`]: what the memory report looks up.
pub fn addresses<'a>(fields: &[Field<'a>]) -> Vec<(&'static str, u64)> {
    fields
        .iter()
        .filter_map(|(key, value)| match value {
            Value::Hex(v) if *v >= 0x1_0000 => Some((*key, *v)),
            _ => None,
        })
        .take(ADDRESSES_MOST)
        .collect()
}

/// The most stop fields the memory report looks up.
pub const ADDRESSES_MOST: usize = 16;

/// Stops the product at `seam` with `refusal`. Never returns.
#[cold]
#[inline(never)]
#[track_caller]
pub fn stop(seam: &str, refusal: Refusal) -> ! {
    stop_with(seam, refusal, &[])
}

/// Stops the product at `seam` with `refusal` and the context that explains
/// it. The line is written and flushed before the panic; the process hook
/// aborts on it (a unit test reads the line through `catch_unwind`).
#[cold]
#[inline(never)]
#[track_caller]
pub fn stop_with(seam: &str, refusal: Refusal, fields: &[Field<'_>]) -> ! {
    let line = line(seam, refusal, fields, std::panic::Location::caller());
    crate::sink::urgent_stop_naming(&line, &addresses(fields));
    panic!("{line}");
}

/// [`stop_with`] for a stop with a long report: the line is written and
/// flushed alone first, then `report` runs, then the stop's context is
/// written. Whatever `report` does, the stop is already named; a panic in it
/// is caught and the stop goes on.
#[cold]
#[inline(never)]
#[track_caller]
pub fn stop_reporting(seam: &str, refusal: Refusal, fields: &[Field<'_>], report: impl FnOnce()) -> ! {
    let line = line(seam, refusal, fields, std::panic::Location::caller());
    crate::sink::urgent_stop_line(&line);
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(report));
    crate::sink::urgent_stop_context(&addresses(fields));
    panic!("{line}");
}

#[cfg(test)]
#[path = "refusal_tests.rs"]
mod tests;
