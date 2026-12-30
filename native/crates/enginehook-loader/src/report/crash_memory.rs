//! The resource book's word on an unhandled exception: which booked resource
//! the faulting address and the registers point into, what is booked, and
//! the last creates (`enginehook_contract::sink::memory_report`; the
//! adapter registers it once the device exists, nothing is written before).
//!
//! Runs inside the unhandled-exception filter, after the crash report: the
//! report never waits for a lock (`book busy`), a panic inside it is caught
//! by the sink, and its output is bounded.

use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, EXCEPTION_BREAKPOINT};
use windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS;

/// Register values below this are counts, flags or null-based fields.
const ADDRESS_LEAST: u64 = 0x1_0000;

/// The title's own hang watchdog crashes on purpose with a write to address 0,
/// at one of these instructions (image RVAs).
///
/// Fact from the old fork's watchdog notes. Used only to name the crash;
/// nothing is patched or handled differently.
pub(crate) const TITLE_HANG_TRAPS: [usize; 3] = [0x2215c35, 0x23cf683, 0x258b000];

/// Whether an access violation is the title's hang watchdog: a write
/// (`ExceptionInformation[0] == 1`) to address 0 from one of
/// [`TITLE_HANG_TRAPS`]. Pure.
pub(crate) fn is_title_hang(code: i32, info: &[usize], rip_rva: Option<usize>) -> bool {
    code == EXCEPTION_ACCESS_VIOLATION
        && info.len() >= 2
        && info[0] == 1
        && info[1] == 0
        && rip_rva.is_some_and(|rva| TITLE_HANG_TRAPS.contains(&rva))
}

/// Names the title's own hang watchdog crash and adds the stall report
/// (progress, our waits, every thread with its CPU time and stack).
///
/// # Safety
/// `info` is the exception filter's live `EXCEPTION_POINTERS`.
pub(crate) unsafe fn title_hang(info: *const EXCEPTION_POINTERS) {
    // SAFETY: by this function's contract.
    let (record, c) = unsafe { (&*(*info).ExceptionRecord, &*(*info).ContextRecord) };
    let n = (record.NumberParameters as usize).min(record.ExceptionInformation.len());
    let rva = enginehook_seam::stack::title_rva(c.Rip as usize).map(|(rva, _)| rva);
    if !is_title_hang(record.ExceptionCode, &record.ExceptionInformation[..n], rva) {
        return;
    }
    let mut text = format!(
        "[crash] STRICT STOP seam=title-watchdog refusal=title-hang-watchdog at={}: the title's own hang watchdog fired (its main loop did not tick within 30 s, or a long task ran past 300 s); ours should have named the stall first\n",
        enginehook_seam::stack::describe(c.Rip as usize)
    );
    text.push_str(&enginehook_contract::watchdog::progress_report("[crash] "));
    text.push_str(&enginehook_contract::watchdog::thread_report("[crash] "));
    enginehook_contract::sink::urgent(&text);
}

/// The engine heap free's trap: `int3` at this image RVA when neither the thread's allocator,
/// any registered allocator nor the resource memory owns the pointer (`rsi`). The usual entry
/// goes through the streamed-chunks seam's stub, which stops by name first; this names the
/// rest. Used only to name the crash.
pub(crate) const TITLE_FREE_TRAP: usize = 0x3bf4;

/// Whether an exception is the engine heap free's trap. Pure.
pub(crate) fn is_title_free_trap(code: i32, rip_rva: Option<usize>) -> bool {
    code == EXCEPTION_BREAKPOINT && rip_rva == Some(TITLE_FREE_TRAP)
}

/// Names the engine heap free's trap with the pointer and the free's caller
/// (`[rsp+0x48]` at the trap: three pushes and `sub rsp,30h`).
///
/// # Safety
/// `info` is the exception filter's live `EXCEPTION_POINTERS`.
pub(crate) unsafe fn title_free_trap(info: *const EXCEPTION_POINTERS) {
    // SAFETY: by this function's contract.
    let (record, c) = unsafe { (&*(*info).ExceptionRecord, &*(*info).ContextRecord) };
    let rva = enginehook_seam::stack::title_rva(c.Rip as usize).map(|(rva, _)| rva);
    if !is_title_free_trap(record.ExceptionCode, rva) {
        return;
    }
    let mut caller = [0u8; 8];
    let caller = if crate::report::crash::read_memory(c.Rsp + 0x48, &mut caller) {
        enginehook_seam::stack::describe(u64::from_le_bytes(caller) as usize)
    } else {
        "unreadable".to_owned()
    };
    enginehook_contract::sink::urgent(&format!(
        "[crash] STRICT STOP seam=title-heap refusal=title-heap-free-unowned-pointer at={} pointer={:#x} caller={}: the engine heap free got a pointer no allocator owns\n",
        enginehook_seam::stack::describe(c.Rip as usize),
        c.Rsi,
        caller
    ));
}

/// The texture release's dictionary guard; `rsi` is the record
/// (`mov rsi, rcx`). The native create publishes `+0x18 = 0`; a trap here is a
/// writer of `+0x18` this port does not own. Used only to name the crash.
pub(crate) const TITLE_TEXTURE_RELEASE_TRAP: usize = 0x4fb0508;

/// The buffered file handle pool's empty guard: `int3` in the handle create
/// (`cmp qword [rip+disp], 0`, `jz` to the trap). The pool record is named by
/// the `lea` after it. Record: `+0x10` storage, `+0x18` capacity 16 (0x100300
/// / 0x10030), `+0x20` free count, `+0x28` element size 0x10030, `+0x30` free
/// head. A handle element holds its device at `+0x10000` and its id at
/// `+0x10008`. Every handle is open at once: a file open found none free.
/// `rbx` = the device, `rdi` = the handle id (`mount << 16 | entry`). The trap
/// and the pool addresses are the row of `sites/title-traps.toml`, read once
/// by [`arm`] against the image identity and the mapped bytes. Used only to
/// name the crash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FileHandlePoolSite {
    pub trap: usize,
    pub pool: usize,
}

const TRAP_ROWS: &str = include_str!("../../sites/title-traps.toml");

/// The pool record's fields (offsets in [`FileHandlePoolSite`]'s doc).
const POOL_STORAGE: usize = 0x10;
const POOL_CAPACITY: usize = 0x18;
const POOL_FREE: usize = 0x20;
const POOL_ELEMENT: usize = 0x28;
const POOL_HEAD: usize = 0x30;
/// A handle element's device and id.
const HANDLE_DEVICE: u64 = 0x10000;
/// Most handles the report lists: the title's pool holds 16.
const POOL_LISTED: u64 = 16;

/// Row name of the file handle pool's empty guard.
pub(crate) const FILE_HANDLE_POOL_ROW: &str = "title-file-handle-pool-empty";

/// Why a trap row is not usable on this image.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SiteMissing {
    Table,
    Image,
    Row,
    Bytes,
}

static FILE_HANDLE_POOL: std::sync::OnceLock<Option<FileHandlePoolSite>> = std::sync::OnceLock::new();

/// Resolves the file handle pool row against `observed` and the image bytes
/// (`read(rva, len)`). Pure apart from `read`.
pub(crate) fn resolve_file_handle_pool(
    rows: &str,
    observed: &enginehook_seam::sitetable::ImageIdentity,
    read: impl Fn(usize, usize) -> Option<Vec<u8>>,
) -> Result<FileHandlePoolSite, SiteMissing> {
    let table = enginehook_seam::sitetable::SiteTable::parse(rows).map_err(|_| SiteMissing::Table)?;
    table.verify_image(observed).map_err(|_| SiteMissing::Image)?;
    let row = table.notify(FILE_HANDLE_POOL_ROW).ok_or(SiteMissing::Row)?;
    row.verify().map_err(|_| SiteMissing::Row)?;
    let trap = row.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(SiteMissing::Row)?;
    let pool = row.field("pool_rva").ok_or(SiteMissing::Row)?;
    if read(trap, row.bytes.len()).as_deref() != Some(row.bytes.as_slice()) {
        return Err(SiteMissing::Bytes);
    }
    Ok(FileHandlePoolSite { trap, pool })
}

/// Arms the crash naming for the mapped title image: once, before the title
/// runs. A row that does not match this image is logged as missing and the
/// crash is reported without its name.
///
/// # Safety
/// `base..base + size` is the mapped title image.
pub(crate) unsafe fn arm(base: usize, size: usize, observed: &enginehook_seam::sitetable::ImageIdentity) {
    let read = |rva: usize, len: usize| {
        let end = rva.checked_add(len)?;
        // SAFETY: by this function's contract the range is inside the mapped image.
        (end <= size).then(|| unsafe { std::slice::from_raw_parts((base + rva) as *const u8, len) }.to_vec())
    };
    let site = resolve_file_handle_pool(TRAP_ROWS, observed, read);
    if let Err(why) = &site {
        tracing::error!(row = FILE_HANDLE_POOL_ROW, ?why, "crash naming: site missing for this image");
    }
    let _ = FILE_HANDLE_POOL.set(site.ok());
}

fn file_handle_pool_site() -> Option<FileHandlePoolSite> {
    FILE_HANDLE_POOL.get().copied().flatten()
}

/// The title `int3` traps this loader names: never stepped over.
pub(crate) fn is_named_title_trap(at: usize) -> bool {
    enginehook_seam::stack::title_rva(at).is_some_and(|(rva, _)| {
        rva == TITLE_FREE_TRAP
            || rva == TITLE_TEXTURE_RELEASE_TRAP
            || file_handle_pool_site().is_some_and(|site| site.trap == rva)
    })
}

/// Whether an exception is the file handle pool's empty guard. Pure.
pub(crate) fn is_title_file_handle_pool_trap(code: i32, rip_rva: Option<usize>, site: Option<FileHandlePoolSite>) -> bool {
    code == EXCEPTION_BREAKPOINT && rip_rva.is_some() && rip_rva == site.map(|site| site.trap)
}

/// Names the file handle pool's empty guard with the pool's counts, the
/// device and handle asked for and the caller.
///
/// # Safety
/// `info` is the exception filter's live `EXCEPTION_POINTERS`.
pub(crate) unsafe fn title_file_handle_pool_trap(info: *const EXCEPTION_POINTERS) {
    // SAFETY: by this function's contract.
    let (record, c) = unsafe { (&*(*info).ExceptionRecord, &*(*info).ContextRecord) };
    let rva = enginehook_seam::stack::title_rva(c.Rip as usize).map(|(rva, _)| rva);
    let site = file_handle_pool_site();
    let Some(site) = site.filter(|_| is_title_file_handle_pool_trap(record.ExceptionCode, rva, site)) else {
        return;
    };
    let pool = c.Rip - site.trap as u64 + site.pool as u64;
    let mut words = [0u8; 0x38];
    let words = crate::report::crash::read_memory(pool, &mut words).then_some(words);
    let word = |off: usize| words.map_or(0, |w| u64::from_le_bytes(w[off..off + 8].try_into().unwrap_or_default()));
    let handles = open_handles(word(POOL_STORAGE), word(POOL_CAPACITY), word(POOL_ELEMENT), |at| {
        let mut pair = [0u8; 16];
        crate::report::crash::read_memory(at, &mut pair).then(|| {
            let half = |i: usize| u64::from_le_bytes(pair[i..i + 8].try_into().unwrap_or_default());
            (half(0), half(8))
        })
    });
    let mut caller = [0u8; 8];
    // `push rsi; push rdi; push rbx; sub rsp, 20h`: the return address is at `rsp + 0x38`.
    let caller = if crate::report::crash::read_memory(c.Rsp + 0x38, &mut caller) {
        enginehook_seam::stack::describe(u64::from_le_bytes(caller) as usize)
    } else {
        "unreadable".to_owned()
    };
    enginehook_contract::sink::urgent(&format!(
        "[crash] STRICT STOP seam=title-files refusal=title-file-handle-pool-empty at={} pool={:#x} pool_readable={} free={} capacity={} element={:#x} head={:#x} device={:#x} handle={:#x} caller={} open=[{}]: every buffered file handle of the title is open (a handle not closed, or more concurrent opens than the pool holds)\n",
        enginehook_seam::stack::describe(c.Rip as usize),
        pool,
        words.is_some(),
        word(POOL_FREE),
        word(POOL_CAPACITY),
        word(POOL_ELEMENT),
        word(POOL_HEAD),
        c.Rbx,
        c.Rdi,
        caller,
        handles
    ));
}

/// The pool's handles as `device/id` pairs (`mount << 16 | entry`), read with
/// `read(at) -> (device, id)` at each element's `+0x10000`. The pool is empty
/// when the guard fires, so every element is an open handle. Pure apart from
/// `read`.
fn open_handles(storage: u64, capacity: u64, element: u64, read: impl Fn(u64) -> Option<(u64, u64)>) -> String {
    if storage == 0 || element <= HANDLE_DEVICE {
        return "unreadable".to_owned();
    }
    (0..capacity.min(POOL_LISTED))
        .map(|i| {
            let at = storage + i * element + HANDLE_DEVICE;
            read(at).map_or_else(|| "?".to_owned(), |(device, id)| format!("{device:#x}/{id:#x}"))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether an exception is the texture release's dictionary guard. Pure.
pub(crate) fn is_title_texture_release_trap(code: i32, rip_rva: Option<usize>) -> bool {
    code == EXCEPTION_BREAKPOINT && rip_rva == Some(TITLE_TEXTURE_RELEASE_TRAP)
}

/// Names the texture release's dictionary guard with the record's fields.
///
/// # Safety
/// `info` is the exception filter's live `EXCEPTION_POINTERS`.
pub(crate) unsafe fn title_texture_release_trap(info: *const EXCEPTION_POINTERS) {
    // SAFETY: by this function's contract.
    let (record, c) = unsafe { (&*(*info).ExceptionRecord, &*(*info).ContextRecord) };
    let rva = enginehook_seam::stack::title_rva(c.Rip as usize).map(|(rva, _)| rva);
    if !is_title_texture_release_trap(record.ExceptionCode, rva) {
        return;
    }
    let mut fields = [0u8; 0x48];
    let fields = crate::report::crash::read_memory(c.Rsi, &mut fields).then_some(fields);
    let word = |off: usize| fields.map_or(0, |f| u64::from_le_bytes(f[off..off + 8].try_into().unwrap_or_default()));
    let mut caller = [0u8; 8];
    // `push rsi; sub rsp, 40h`: the return address is at `rsp + 0x48`.
    let caller = if crate::report::crash::read_memory(c.Rsp + 0x48, &mut caller) {
        enginehook_seam::stack::describe(u64::from_le_bytes(caller) as usize)
    } else {
        "unreadable".to_owned()
    };
    enginehook_contract::sink::urgent(&format!(
        "[crash] STRICT STOP seam=release/texture refusal=title-texture-release-dictionary-backing at={} record={:#x} readable={} flags44={:#x} backing18={:#x} resource20={:#x} caller={}: the engine released a dictionary texture whose +0x18 is still set\n",
        enginehook_seam::stack::describe(c.Rip as usize),
        c.Rsi,
        fields.is_some(),
        fields.map_or(0, |f| f[0x44]),
        word(0x18),
        word(0x20),
        caller
    ));
}

/// Names the title's own traps (hang watchdog, heap free, texture release,
/// file handle pool).
///
/// # Safety
/// `info` is the exception filter's live `EXCEPTION_POINTERS`.
pub(crate) unsafe fn title_traps(info: *const EXCEPTION_POINTERS) {
    // SAFETY: by this function's contract.
    unsafe {
        (title_hang(info), title_free_trap(info), title_texture_release_trap(info), title_file_handle_pool_trap(info))
    };
}

/// The bytes [`objects`] looks at behind a register.
const OBJECT_BYTES: usize = 64;

/// What the objects behind the registers start with: the first word when it
/// names code or data of a module (a C++ object's class), and how many of the
/// first eight words are zero. A destroyed object, one whose memory was
/// cleared and one never built look different here. Never the content: it can
/// hold the player's text.
fn objects(addresses: &[(&str, u64)], read: impl Fn(u64) -> Option<[u8; OBJECT_BYTES]>) -> String {
    let mut text = String::new();
    for (name, at) in addresses {
        let Some(bytes) = read(*at) else { continue };
        let words: Vec<u64> = bytes.chunks_exact(8).map(|w| u64::from_le_bytes(w.try_into().unwrap_or_default())).collect();
        let first = match words[0] {
            0 => "0".to_owned(),
            word => Some(enginehook_seam::stack::describe(word as usize)).filter(|d| !d.starts_with("0x")).unwrap_or_else(|| "data".to_owned()),
        };
        let zero = words.iter().filter(|w| **w == 0).count();
        text.push_str(&format!("  object {name}={at:#x} first={first} zero={zero}/{}\n", words.len()));
    }
    text
}

/// Logs the memory report at error level.
///
/// # Safety
/// `info` is the exception filter's live `EXCEPTION_POINTERS`.
pub(crate) unsafe fn report(info: *const EXCEPTION_POINTERS) {
    // SAFETY: by this function's contract.
    let (record, c) = unsafe { (&*(*info).ExceptionRecord, &*(*info).ContextRecord) };
    let mut addresses: Vec<(&str, u64)> = Vec::with_capacity(18);
    if record.ExceptionCode == EXCEPTION_ACCESS_VIOLATION && record.NumberParameters >= 2 {
        addresses.push(("fault", record.ExceptionInformation[1] as u64));
    }
    let registers = [
        ("rax", c.Rax),
        ("rbx", c.Rbx),
        ("rcx", c.Rcx),
        ("rdx", c.Rdx),
        ("rsi", c.Rsi),
        ("rdi", c.Rdi),
        ("rbp", c.Rbp),
        ("r8", c.R8),
        ("r9", c.R9),
        ("r10", c.R10),
        ("r11", c.R11),
        ("r12", c.R12),
        ("r13", c.R13),
        ("r14", c.R14),
        ("r15", c.R15),
    ];
    addresses.extend(registers.into_iter().filter(|(_, v)| *v >= ADDRESS_LEAST));
    let mut text = String::new();
    enginehook_contract::sink::memory_report("  book ", &addresses, &mut text);
    text.push_str(&objects(&addresses, |at| {
        let mut words = [0u8; OBJECT_BYTES];
        crate::report::crash::read_memory(at, &mut words).then_some(words)
    }));
    if !text.is_empty() {
        tracing::error!("EngineHook: resource book at the crash\n{}", text.trim_end());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_hang_watchdog_is_a_null_write_from_its_sites() {
        let av = EXCEPTION_ACCESS_VIOLATION;
        assert!(is_title_hang(av, &[1, 0], Some(0x2215c35)));
        assert!(is_title_hang(av, &[1, 0], Some(0x23cf683)));
        assert!(is_title_hang(av, &[1, 0], Some(0x258b000)), "the crash callback the watchdog calls first");
        assert!(!is_title_hang(av, &[0, 0], Some(0x2215c35)), "a read is not the trap");
        assert!(!is_title_hang(av, &[1, 8], Some(0x2215c35)), "another address");
        assert!(!is_title_hang(av, &[1, 0], Some(0x1000)), "another site");
        assert!(!is_title_hang(av, &[1, 0], None), "not in the title");
    }

    #[test]
    fn the_objects_behind_the_registers_say_their_class_and_not_their_content() {
        static CLASS: u64 = 0;
        let class = std::ptr::from_ref(&CLASS) as u64;
        let read = |at: u64| {
            let mut bytes = [0u8; OBJECT_BYTES];
            match at {
                0x1_0000 => {}
                0x2_0000 => bytes[..8].copy_from_slice(&class.to_le_bytes()),
                0x3_0000 => bytes.fill(b'a'),
                _ => return None,
            }
            Some(bytes)
        };
        let text = objects(&[("rsi", 0x1_0000), ("rdi", 0x2_0000), ("r8", 0x3_0000), ("r9", 0x4_0000)], read);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "  object rsi=0x10000 first=0 zero=8/8");
        assert!(lines[1].starts_with("  object rdi=0x20000 first=") && lines[1].contains(".exe+0x") && lines[1].ends_with(" zero=7/8"), "{}", lines[1]);
        assert_eq!(lines[2..], ["  object r8=0x30000 first=data zero=0/8"], "no text, and nothing for what cannot be read");
    }

    #[test]
    fn the_title_free_trap_is_the_breakpoint_at_its_one_site() {
        assert!(is_title_free_trap(EXCEPTION_BREAKPOINT, Some(0x3bf4)));
        assert!(!is_title_free_trap(EXCEPTION_BREAKPOINT, Some(0x3bf5)));
        assert!(!is_title_free_trap(EXCEPTION_ACCESS_VIOLATION, Some(0x3bf4)));
        assert!(!is_title_free_trap(EXCEPTION_BREAKPOINT, None));
    }

    #[test]
    fn the_title_texture_release_trap_is_the_breakpoint_at_its_one_site() {
        assert!(is_title_texture_release_trap(EXCEPTION_BREAKPOINT, Some(0x4fb0508)));
        assert!(!is_title_texture_release_trap(EXCEPTION_BREAKPOINT, Some(0x4fb0465)));
        assert!(!is_title_texture_release_trap(EXCEPTION_ACCESS_VIOLATION, Some(0x4fb0508)));
        assert!(!is_title_texture_release_trap(EXCEPTION_BREAKPOINT, None));
    }

    const SITE: FileHandlePoolSite = FileHandlePoolSite { trap: 0x15dbf6a, pool: 0x78f6a10 };

    #[test]
    fn the_title_file_handle_pool_trap_is_the_breakpoint_at_its_one_site() {
        let site = Some(SITE);
        assert!(is_title_file_handle_pool_trap(EXCEPTION_BREAKPOINT, Some(0x15dbf6a), site));
        assert!(!is_title_file_handle_pool_trap(EXCEPTION_BREAKPOINT, Some(0x15dbec1), site));
        assert!(!is_title_file_handle_pool_trap(EXCEPTION_ACCESS_VIOLATION, Some(0x15dbf6a), site));
        assert!(!is_title_file_handle_pool_trap(EXCEPTION_BREAKPOINT, None, site));
        assert!(!is_title_file_handle_pool_trap(EXCEPTION_BREAKPOINT, Some(0x15dbf6a), None), "site missing: no name");
    }

    fn identity(blake3: &str) -> enginehook_seam::sitetable::ImageIdentity {
        enginehook_seam::sitetable::ImageIdentity { blake3: blake3.to_owned(), sha256: String::new(), size: None }
    }

    const MATCHING: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
    const WINDOW: [u8; 8] = [0xcc, 0x48, 0x8d, 0x0d, 0xde, 0xad, 0x41, 0x06];

    #[test]
    fn the_file_handle_pool_row_resolves_on_the_matching_image() {
        let read = |rva, len| (rva == 0x15dbf6a && len == WINDOW.len()).then(|| WINDOW.to_vec());
        assert_eq!(resolve_file_handle_pool(TRAP_ROWS, &identity(MATCHING), read), Ok(SITE));
    }

    #[test]
    fn the_file_handle_pool_row_is_missing_on_another_image_or_other_bytes() {
        let read = |_, _| Some(WINDOW.to_vec());
        let other = identity(&"0".repeat(64));
        assert_eq!(resolve_file_handle_pool(TRAP_ROWS, &other, read), Err(SiteMissing::Image));
        let changed = |_, _| Some(vec![0x90; 8]);
        assert_eq!(resolve_file_handle_pool(TRAP_ROWS, &identity(MATCHING), changed), Err(SiteMissing::Bytes));
        let unreadable = |_, _| None;
        assert_eq!(resolve_file_handle_pool(TRAP_ROWS, &identity(MATCHING), unreadable), Err(SiteMissing::Bytes));
        assert_eq!(resolve_file_handle_pool("format = 9", &identity(MATCHING), read), Err(SiteMissing::Table));
    }

    /// The pool row is the record the handle create addresses.
    #[test]
    fn the_file_handle_pool_row_is_the_record_the_handle_create_addresses() {
        let lea: [u8; 7] = [0x48, 0x8d, 0x0d, 0x42, 0xab, 0x31, 0x06];
        let disp = i32::from_le_bytes([lea[3], lea[4], lea[5], lea[6]]);
        let target = (0x15dbec7 + lea.len() as i64 + i64::from(disp)) as usize;
        assert_eq!(target, SITE.pool);
        let read = |rva, len| (rva == 0x15dbf6a && len == WINDOW.len()).then(|| WINDOW.to_vec());
        assert_eq!(resolve_file_handle_pool(TRAP_ROWS, &identity(MATCHING), read).map(|site| site.pool), Ok(target));
    }

    #[test]
    fn the_open_handles_are_read_at_each_element_of_the_pool() {
        let storage = 0x1000;
        let read = |at: u64| Some((0xd0, (at - storage - HANDLE_DEVICE) / 0x10030));
        assert_eq!(open_handles(storage, 3, 0x10030, read), "0xd0/0x0 0xd0/0x1 0xd0/0x2");
        assert_eq!(open_handles(storage, 1000, 0x10030, |_| Some((1, 2))).split(' ').count(), POOL_LISTED as usize);
        assert_eq!(open_handles(storage, 2, 0x10030, |_| None), "? ?");
        assert_eq!(open_handles(0, 16, 0x10030, read), "unreadable");
        assert_eq!(open_handles(storage, 16, 0x10, read), "unreadable", "a header read at the wrong place");
    }
}
