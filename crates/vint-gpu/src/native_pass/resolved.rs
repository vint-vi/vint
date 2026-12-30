//! Fold literal descriptor-list lookups and their immutable view offsets into
//! one compact, retained upload per command. The ordinary bind still stages
//! resources, orders writes and supplies every other argument of the shader.
//! Only a verified companion reads the upload through t253 or an additional
//! read-only b13. The latter leaves the original shift binding untouched.
//! When requested, immutable constant views can use dedicated raw roots.
//! Their bytes stay in the original resources, behind the original waits.

use super::direct::Mode;
use crate::{host::HostList, pipeline::host::Stage};
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use vint_shader::{
    RootType,
    emit::{self, ConstantView, ResolvedOrigin, ResolvedWord},
};
use windows::Win32::Graphics::Direct3D12::ID3D12PipelineState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Work {
    Material,
    Direct([u32; 3]),
    Classified,
    Split,
}

use Work::*;
const SOURCES: [(&str, Work); 14] = [
    (super::light_records::SOURCES[0], Material),
    (super::light_records::SOURCES[1], Material),
    (super::light_records::SOURCES[2], Material),
    (super::light_records::SOURCES[3], Material),
    (super::light_records::SOURCES[4], Material),
    (super::light_records::SOURCES[5], Material),
    (
        "87df99711607dd60614ab7478cb664e8cbf3374d4463de0f241912111d0cdf5b",
        Classified,
    ),
    (
        "915ed81ea580a2760b968029ffeddfce659da0f76489b002c6e21324a37b4d07",
        Classified,
    ),
    (
        "5cf00dc39042edaf0bce079f28f91b11a447b20d418c518b57556963bf92c500",
        Direct([480, 270, 1]),
    ),
    (
        "39f0e9aeb156a61c22b50533c2ddd2dc3267b1a7a5f9c307e94b5d6bcb799c43",
        Direct([8160, 1, 1]),
    ),
    (
        "2dc364df5d3278b8be3e83a0fbf479c65fec1ad08ac12c3e69f20d0ad40d398a",
        Split,
    ),
    (
        "8cb27ccf2d50c6065a1b2a4e8fa7aad2c00128fba90d89688dc501db562c2667",
        Direct([32640, 1, 1]),
    ),
    (
        "f22a76fcb967ee59913034a650e8e9043c8819bbf6345210a57e8a9b14250ad5",
        Split,
    ),
    (
        "660814153af43185df06b9317c830f000ccbcdf2d2ec0b388005bc6faf81dfe1",
        Split,
    ),
];

const LIMIT: usize = 192;
struct Counts {
    used: AtomicU64,
    grouped: AtomicU64,
    grouped_fallback: AtomicU64,
    control: AtomicU64,
    fallback: AtomicU64,
}

static COUNTS: [Counts; SOURCES.len()] = [const {
    Counts {
        used: AtomicU64::new(0),
        grouped: AtomicU64::new(0),
        grouped_fallback: AtomicU64::new(0),
        control: AtomicU64::new(0),
        fallback: AtomicU64::new(0),
    }
}; SOURCES.len()];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Layout {
    Indices,
    Origins,
    Constants,
    Payload,
}

fn parse(s: &str) -> (Mode, Layout) {
    let layout = match s {
        "3" | "4" => Layout::Origins,
        "5" | "6" => Layout::Constants,
        "7" | "8" => Layout::Payload,
        _ => Layout::Indices,
    };
    let mode = match s {
        "3" | "5" | "7" => Mode::Native,
        "4" | "6" | "8" => Mode::parse("2"),
        _ => Mode::parse(s),
    };
    (mode, layout)
}

fn setting() -> (Mode, Layout) {
    if !cfg!(test) {
        return (Mode::Off, Layout::Indices);
    }
    static MODE: OnceLock<(Mode, Layout)> = OnceLock::new();
    *MODE.get_or_init(|| parse(&std::env::var("VINT_NATIVE_RESOLVED").unwrap_or_default()))
}

fn mode() -> Mode {
    setting().0
}

pub(crate) fn wants_payload() -> bool {
    setting().1 == Layout::Payload
}

type Translation = (
    emit::HostShader,
    Vec<ResolvedWord>,
    Vec<ResolvedOrigin>,
    Vec<ConstantView>,
);

fn translate(
    cbv: bool,
    short: u64,
    users: &[emit::UserData],
    f: impl FnOnce() -> Option<emit::HostShader>,
) -> Option<Translation> {
    if cbv && wants_payload() {
        let (result, words, views) = emit::with_constant_views(short, users, f)?;
        Some((result, words, Vec::new(), views))
    } else if cbv {
        let (result, words, offsets) = emit::with_resolved_cbv(short, users, false, f)?;
        Some((result, words, offsets, Vec::new()))
    } else if setting().1 == Layout::Origins {
        let (result, words, offsets) = emit::with_resolved_origins(short, users, f)?;
        Some((result?, words, offsets, Vec::new()))
    } else {
        let (result, words) = emit::with_resolved(short, users, f)?;
        Some((result?, words, Vec::new(), Vec::new()))
    }
}

// The three existing hand-written probe kernels pin their original root.
// Leave their selection and the independent light decoder fully intact.
pub(crate) fn wants_cbv(stages: &[Stage]) -> bool {
    if !enabled() || !matches!(setting().1, Layout::Constants | Layout::Payload) {
        return false;
    }
    let target = match stages {
        [cs] if cs.shader.stage == "compute" => cs,
        [vs, ps]
            if vs.shader.hash == super::light_records::VERTEX
                && ps.shader.stage == "pixel" =>
        {
            ps
        }
        _ => return false,
    };
    let id = target.shader.hash.as_str();
    if matches!(
        id,
        "39f0e9aeb156a61c" | "2dc364df5d3278b8" | "8cb27ccf2d50c606"
    ) || target.quad
        || target.translated().replaced
        || stages.iter().any(|s| {
            s.root_cbvs
                .iter()
                .any(|&(slot, _)| slot == emit::RESOLVED_CBV)
                || (wants_payload()
                    && s.root_srvs.iter().any(|&(slot, _)| {
                        usize::from(slot.wrapping_sub(emit::CONSTANT_SRV)) < emit::CONSTANT_VIEWS
                    }))
        })
    {
        return false;
    }
    SOURCES.iter().any(|&(source, work)| {
        id == &source[..16]
            && (work == Work::Material) == (stages.len() == 2)
            && target.source_digest().to_hex().as_str() == source
    })
}

pub(crate) fn enabled() -> bool {
    mode() != Mode::Off
}

/// Companions can narrow the dynamic address only after both staged
/// descriptors have been reproduced. Each group fits one aligned span.
pub(crate) fn checker_rows() -> bool {
    static REQUESTED: OnceLock<bool> = OnceLock::new();
    cfg!(test)
        && enabled()
        && *REQUESTED
            .get_or_init(|| std::env::var("VINT_NATIVE_CHECKER_ROWS").as_deref() == Ok("1"))
}

fn checker_slots(words: &[ResolvedWord]) -> Option<[usize; 2]> {
    let slot = |dword| {
        let mut matches = words.iter().filter(|w| w.slot == 0 && w.dword == dword);
        let word = matches.next()?;
        (word.needs_bias && matches.next().is_none()).then_some(word.index as usize)
    };
    Some([slot(0)?, slot(216)?])
}

fn checker_bounds(
    data: &[u32],
    slots: [usize; 2],
    mut live: impl FnMut(u32) -> Option<(u32, u32)>,
) -> bool {
    for (at, alignment) in slots.into_iter().zip([8, 16]) {
        let Some(&[index, bias]) = data.get(at..).and_then(|d| d.first_chunk::<2>()) else {
            return false;
        };
        if index >= 999_999 || !matches!(bias, 0 | 4 | 8 | 12) {
            return false;
        }
        let Some((shift, bytes)) = live(index) else {
            return false;
        };
        if shift != bias
            || bytes == 0
            || bytes > emit::CHECKER_REACH
            || !bytes.is_multiple_of(alignment)
        {
            return false;
        }
    }
    true
}

pub(crate) struct Pass {
    index: usize,
    pub(crate) user: u32,
    pub(crate) shifts: u32,
    cbv: Option<u32>,
    pub(crate) lists: u32,
    tables: Vec<(u8, usize)>,
    words: Vec<ResolvedWord>,
    origins: Vec<ResolvedOrigin>,
    views: Vec<ConstantView>,
    pso: ID3D12PipelineState,
    grouped: Option<(usize, ID3D12PipelineState)>,
    checker: Option<([usize; 2], ID3D12PipelineState)>,
}

// The grouped shader replaces only A[27]. Its view and bias must be the
// same ones checked for this command. No packet offsets are hardcoded.
fn light_slot(count: u32, tables: &[(u8, usize)], words: &[ResolvedWord]) -> Option<usize> {
    if count != 12 || !tables.contains(&(0, 8)) || !tables.contains(&(1, 9)) {
        return None;
    }
    let mut records = words.iter().filter(|w| w.slot == 0 && w.dword == 27 * 8);
    let record = records.next()?;
    (record.needs_bias && records.next().is_none()).then_some(record.index as usize)
}

fn supported_origins(words: &[ResolvedWord], origins: &[ResolvedOrigin]) -> bool {
    if !supported(words) || origins.len() > LIMIT / 2 {
        return false;
    }
    let end = words.last().unwrap();
    let len = end.index as usize + 1 + usize::from(end.needs_bias);
    len + 2 * origins.len() <= LIMIT
        && origins
            .iter()
            .all(|o| words.iter().any(|w| w.index == o.index && !w.needs_bias))
}

// Constant views have a zero ordinary bias, independent of the shift
// table. Read only the local packet, never the upload mapping or payload.
fn append_origins(
    data: &mut [u32; LIMIT],
    count: usize,
    origins: &[ResolvedOrigin],
) -> Option<usize> {
    let mut end = count;
    for o in origins {
        let value = *data.get(..count)?.get(o.index as usize)?;
        let pair = o.resolve(value)?;
        data.get_mut(end..end + 2)?.copy_from_slice(&pair);
        end += 2;
    }
    Some(end)
}

// The shader proof bounded every replaced access up to end, including
// vector tails. D3D12 root SRVs do not perform the ordinary bounds check.
// Decline the whole command if even one signed view cannot be reproduced.
pub(super) fn constant_addresses(
    views: &[ConstantView],
    data: &[u32],
    mut window: impl FnMut(u32) -> Option<(u64, u64)>,
) -> Option<[u64; emit::CONSTANT_VIEWS]> {
    let mut roots = [0; emit::CONSTANT_VIEWS];
    for (view, root) in views.iter().zip(roots.get_mut(..views.len())?) {
        let word = *data.get(view.origin.index as usize)?;
        let [slot, offset] = view.origin.resolve(word)?;
        let (base, bytes) = window(slot)?;
        let offset = u64::from(offset);
        let end = offset + u64::from(view.end);
        if base == 0
            || !base.is_multiple_of(16)
            || view.end == 0
            || !view.end.is_multiple_of(4)
            || end > bytes
        {
            return None;
        }
        base.checked_add(end)?;
        *root = base + offset;
    }
    Some(roots)
}

fn supported(words: &[ResolvedWord]) -> bool {
    let mut next = 0;
    for word in words {
        if word.index != next || word.dword % 8 != 0 || next >= LIMIT as u32 {
            return false;
        }
        next += 1 + u32::from(word.needs_bias);
    }
    (1..=LIMIT as u32).contains(&next)
}

fn upload(
    words: &[ResolvedWord],
    tables: &[(u8, usize)],
    user: &[u32],
    made: &[(u8, u32)],
    mut view: impl FnMut(u8, u32) -> Option<u32>,
    mut bias: impl FnMut(u32) -> Option<u32>,
    data: &mut [u32; LIMIT],
) -> Option<usize> {
    for &(slot, i) in tables {
        let base = *user.get(i)?;
        if made.iter().find(|&&(s, _)| s == slot) != Some(&(slot, base)) {
            return None;
        }
    }
    let mut end = 0;
    for w in words {
        let value = view(w.slot, w.dword)?;
        data[end] = value;
        end += 1;
        if w.needs_bias {
            data[end] = bias(value)?;
            end += 1;
        }
    }
    Some(end)
}

/// Exercise the same packer on deterministic replay tables before recording.
#[cfg(all(test, windows))]
pub(super) fn replay_packet(
    words: &[ResolvedWord],
    bases: [u32; 2],
    table: impl FnMut(u8, u32) -> Option<u32>,
    bias: impl FnMut(u32) -> Option<u32>,
) -> Option<Vec<u32>> {
    replay_origins(words, &[], bases, table, bias)
}

#[cfg(all(test, windows))]
pub(super) fn replay_origins(
    words: &[ResolvedWord],
    origins: &[ResolvedOrigin],
    bases: [u32; 2],
    table: impl FnMut(u8, u32) -> Option<u32>,
    bias: impl FnMut(u32) -> Option<u32>,
) -> Option<Vec<u32>> {
    if !supported_origins(words, origins) {
        return None;
    }
    let mut data = [0u32; LIMIT];
    let count = upload(
        words,
        &[(0, 4), (1, 5)],
        &[0, 0, 0, 0, bases[0], bases[1]],
        &[(0, bases[0]), (1, bases[1])],
        table,
        bias,
        &mut data,
    )?;
    let count = append_origins(&mut data, count, origins)?;
    Some(data[..count].to_vec())
}

impl Pass {
    pub(crate) fn prepare(
        stage: &Stage,
        input: &[u8],
        graphics_root: Option<&[u8]>,
        cbv: Option<u32>,
        make: impl Fn(&[u8]) -> Option<ID3D12PipelineState>,
    ) -> Option<Box<Self>> {
        let id = stage.shader.hash.as_str();
        let index = SOURCES.iter().position(|&(s, _)| &s[..16] == id)?;
        let (source, work) = SOURCES[index];
        let translated = stage.translated();
        if stage.quad
            || translated.replaced
            || stage.shader.stage != if work == Material { "pixel" } else { "compute" }
            || blake3::hash(input).to_hex().as_str() != source
        {
            return None;
        }
        let (user, count) = stage.user_data?;
        let param = |slot| {
            stage
                .root_srvs
                .iter()
                .find(|&&(s, _)| s == slot)
                .map(|&(_, p)| p)
        };
        let shifts = param(emit::SLOT_SHIFTS)?;
        let lists = param(emit::SLOT_TABLES)?;
        if shifts == user || shifts == lists {
            return None;
        }
        // Retain the normal binary and binding ABI even if a cached shader
        // was produced under different tuning or a private replacement.
        let mut control = emit::translate(input).ok()?;
        if translated.host != control {
            return None;
        }
        let short = u64::from_str_radix(id, 16).ok()?;
        let (mut candidate, words, origins, views) =
            translate(cbv.is_some(), short, &control.user_data, || {
                emit::translate(input).ok()
            })?;
        if let Some(index) = cbv {
            if [user, shifts, lists].contains(&index)
                || control.root_cbvs.contains(&emit::RESOLVED_CBV)
            {
                return None;
            }
            // Compare all control metadata, allowing only this proven extra parameter.
            control.root_cbvs.push(emit::RESOLVED_CBV);
            if views.len() > emit::CONSTANT_VIEWS
                || views.iter().any(|v| {
                    v.end == 0
                        || !v.end.is_multiple_of(4)
                        || !words
                            .iter()
                            .any(|w| !w.needs_bias && w.index == v.origin.index)
                })
            {
                return None;
            }
            for i in 0..views.len() {
                let slot = emit::CONSTANT_SRV + i as u8;
                if control.root_srvs.contains(&slot) {
                    return None;
                }
                control.root_srvs.push(slot);
            }
        }
        let original = std::mem::take(&mut control.dxil);
        let code = std::mem::take(&mut candidate.dxil);
        if original == code || candidate != control || !supported_origins(&words, &origins) {
            return None;
        }
        let mut tables = Vec::new();
        for w in &words {
            if tables.iter().any(|&(slot, _)| slot == w.slot) {
                continue;
            }
            let mut bases = control
                .user_data
                .iter()
                .filter(|u| u.slot == w.slot && u.root == RootType::Table && u.dword == 0);
            let i = bases.next()?.index as usize;
            if bases.next().is_some() || i >= count as usize {
                return None;
            }
            tables.push((w.slot, i));
        }
        let pso = make(&code)?;
        // Keep the plain resolved pipeline too. Alternating profiles
        // compare against that same packet, and an incomplete last light
        // or unknown view size must never select the wider reads.
        let grouped = graphics_root.and_then(|root| {
            if work != Material || !super::light_records::grouped_layout(root) {
                return None;
            }
            let slot = light_slot(count, &tables, &words)?;
            let (mut combined, layout, extra, combined_views) =
                translate(cbv.is_some(), short, &control.user_data, || {
                    emit::with_light_rows(short, || emit::translate(input))?.ok()
                })?;
            let bytes = std::mem::take(&mut combined.dxil);
            if bytes == original
                || bytes == code
                || combined != control
                || layout != words
                || extra != origins
                || combined_views != views
            {
                return None;
            }
            Some((slot, make(&bytes)?))
        });
        let checker = (|| {
            if !checker_rows()
                || short != 0x5cf0_0dc3_9042_edaf
                || work != Direct([480, 270, 1])
                || !emit::host_is_amd_vendor()
                || cbv.is_some()
                || !origins.is_empty()
                || !views.is_empty()
            {
                return None;
            }
            let slots = checker_slots(&words)?;
            let (mut alt, layout) = emit::with_checker_rows(|| {
                emit::with_resolved(short, &control.user_data, || emit::translate(input).ok())
            })??;
            let mut alt = alt.take()?;
            let bytes = std::mem::take(&mut alt.dxil);
            if alt != control || layout != words || bytes == original || bytes == code {
                return None;
            }
            Some((slots, make(&bytes)?))
        })();
        if super::audit() {
            tracing::info!(shader=id, shifts, lists, ?cbv, entries=words.len(), origins=origins.len(), ?views, grouped=grouped.is_some(), checker=checker.is_some(),
                companion=%blake3::hash(&code), "native resolved views ready");
        }
        Some(Box::new(Self {
            index,
            user,
            shifts,
            cbv,
            lists,
            tables,
            words,
            origins,
            views,
            pso,
            grouped,
            checker,
        }))
    }

    pub(crate) fn missing(&self, reason: &str, key: u32, detail: u32) {
        if super::audit() && COUNTS[self.index].fallback.load(Relaxed) < 4 {
            tracing::info!(
                shader = &SOURCES[self.index].0[..16],
                reason,
                key,
                detail,
                "native unresolved view"
            );
        }
    }

    pub(crate) fn work(&self) -> Work {
        SOURCES[self.index].1
    }

    pub(crate) fn select<'a>(
        &'a self,
        work: Work,
        make: impl FnOnce() -> Option<Binding<'a>>,
    ) -> Option<Binding<'a>> {
        if work != self.work() {
            return None;
        }
        let counts = &COUNTS[self.index];
        if !mode().select() {
            counts.control.fetch_add(1, Relaxed);
            return None;
        }
        let binding = make();
        if binding.is_none() {
            counts.fallback.fetch_add(1, Relaxed);
        }
        binding
    }

    pub(crate) fn bind<'a>(
        &'a self,
        list: &HostList,
        heap: &crate::descriptor::host::HostHeap,
        original: u64,
        user: &[u32],
        made: &[(u8, u32)],
        view: impl FnMut(u8, u32) -> Option<u32>,
        bias: impl FnMut(u32) -> Option<u32>,
    ) -> Option<Binding<'a>> {
        let mut data = [0u32; LIMIT];
        let count = upload(&self.words, &self.tables, user, made, view, bias, &mut data)?;
        let grouped = if let Some((slot, pso)) = &self.grouped {
            let fields = data.get(..count)?.get(*slot..*slot + 2)?;
            match super::light_records::use_grouped(heap, user, made, fields[0], fields[1]) {
                Some(true) => Some(pso),
                Some(false) => None,
                None => {
                    COUNTS[self.index].grouped_fallback.fetch_add(1, Relaxed);
                    None
                }
            }
        } else {
            None
        };
        let grouped = if let Some((slots, pso)) = &self.checker {
            if checker_bounds(&data[..count], *slots, |word| {
                Some((
                    heap.staged_shift(word)?,
                    crate::descriptor::stage::raw_bytes(word)?,
                ))
            }) {
                Some(pso)
            } else {
                COUNTS[self.index].grouped_fallback.fetch_add(1, Relaxed);
                None
            }
        } else {
            grouped
        };
        let roots = constant_addresses(&self.views, &data[..count], |slot| {
            heap.constant_window(slot)
        })
        .or_else(|| {
            self.missing("constant window", self.views.len() as u32, count as u32);
            None
        })?;
        let count = append_origins(&mut data, count, &self.origins)?;
        // CBV rows load four dwords, even at the tail of a packet.
        let count = if self.cbv.is_some() {
            count.next_multiple_of(4)
        } else {
            count
        };
        let (gpu, dst) = list.scratch((count * 4) as u64)?;
        if self.cbv.is_some() && gpu % 256 != 0 {
            return None;
        }
        // SAFETY: this allocation belongs to the recording list through its
        // last execution. Never read from write-combined upload memory.
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr().cast::<u8>(), dst, count * 4) };
        #[cfg(feature = "bench")]
        if self.work() == Work::Material && super::material_audit::enabled() {
            super::material_audit::observe(
                list,
                heap,
                self.index,
                &self.views,
                &data[..count],
                &roots,
            );
        }
        Some(Binding {
            pass: self,
            grouped,
            original,
            gpu,
            roots,
        })
    }
}

pub(crate) struct Binding<'a> {
    pass: &'a Pass,
    grouped: Option<&'a ID3D12PipelineState>,
    original: u64,
    gpu: u64,
    roots: [u64; emit::CONSTANT_VIEWS],
}

impl Binding<'_> {
    fn set(&self, list: &HostList, pso: &ID3D12PipelineState, begin: bool) {
        // SAFETY: both pipelines share the exact stage root. The upload, the
        // original shifts buffer and the two PSOs are retained by the list.
        unsafe {
            list.list.SetPipelineState(pso);
            if let Some(slot) = self.pass.cbv {
                // Only the companion consumes this appended parameter. A
                // new packet is bound on every use. Nothing to restore.
                if begin {
                    if self.pass.work() == Material {
                        list.list.SetGraphicsRootConstantBufferView(slot, self.gpu);
                    } else {
                        list.list.SetComputeRootConstantBufferView(slot, self.gpu);
                    }
                    for (i, &va) in self.roots[..self.pass.views.len()].iter().enumerate() {
                        let parameter = slot + 1 + i as u32;
                        if self.pass.work() == Material {
                            list.list.SetGraphicsRootShaderResourceView(parameter, va);
                        } else {
                            list.list.SetComputeRootShaderResourceView(parameter, va);
                        }
                    }
                }
                return;
            }
            let va = if begin { self.gpu } else { self.original };
            if self.pass.work() == Material {
                list.list
                    .SetGraphicsRootShaderResourceView(self.pass.shifts, va);
            } else {
                list.list
                    .SetComputeRootShaderResourceView(self.pass.shifts, va);
            }
        }
    }

    #[cfg(feature = "bench")]
    pub(crate) fn grouped(&self) -> bool {
        self.grouped.is_some()
    }

    pub(crate) fn begin(&self, list: &HostList) {
        let pso = self.grouped.unwrap_or(&self.pass.pso);
        list.keep(pso);
        self.set(list, pso, true);
        if self.grouped.is_some() {
            COUNTS[self.pass.index].grouped.fetch_add(1, Relaxed);
        }
        COUNTS[self.pass.index].used.fetch_add(1, Relaxed);
    }

    pub(crate) fn end(&self, list: &HostList, original: &ID3D12PipelineState) {
        self.set(list, original, false);
    }
}

pub(super) fn report() {
    if enabled() {
        for (&(source, _), counts) in SOURCES.iter().zip(&COUNTS) {
            tracing::info!(
                shader = &source[..16],
                native = counts.used.load(Relaxed),
                grouped = counts.grouped.load(Relaxed),
                grouped_fallback = counts.grouped_fallback.load(Relaxed),
                control = counts.control.load(Relaxed),
                fallback = counts.fallback.load(Relaxed),
                "native resolved views"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checker_rows_require_current_whole_windows_and_exact_offsets() {
        let mut entries = [
            ResolvedWord {
                index: 0,
                slot: 0,
                dword: 0,
                needs_bias: true,
            },
            ResolvedWord {
                index: 3,
                slot: 0,
                dword: 216,
                needs_bias: true,
            },
        ];
        let slots = checker_slots(&entries).unwrap();
        entries[1].needs_bias = false;
        assert_eq!(checker_slots(&entries), None);
        entries[1] = entries[0];
        assert_eq!(checker_slots(&entries), None);
        for bias in [0, 4, 8, 12] {
            let d = [9, bias, 0, 12, 4];
            let valid = |a: u32, b: u32| {
                checker_bounds(&d, slots, |word| match word {
                    9 => Some((bias, a)),
                    12 => Some((4, b)),
                    _ => None,
                })
            };
            assert!(valid(136, 512));
            assert!(valid(emit::CHECKER_REACH, emit::CHECKER_REACH));
            for (a, b) in [
                (0, 512),
                (132, 512),
                (136, 504),
                (136, 0),
                (emit::CHECKER_REACH + 8, 512),
            ] {
                assert!(!valid(a, b));
            }
            assert!(!checker_bounds(&d, slots, |_| None));
            assert!(!checker_bounds(&d, slots, |_| Some((bias ^ 4, 512))));
            assert!(!checker_bounds(&d[..4], slots, |_| Some((bias, 512))));
        }
        for slot in [999_999, 1_000_000, u32::MAX, 0x8000_0000] {
            assert!(!checker_bounds(&[slot, 0, 0, 12, 0], slots, |_| Some((
                0, 512
            ))));
        }
    }

    #[test]
    fn resolved_modes_do_not_silently_select_a_different_binding_abi() {
        assert_eq!(parse("1"), (Mode::Native, Layout::Indices));
        assert_eq!(parse("3"), (Mode::Native, Layout::Origins));
        assert_eq!(parse("5"), (Mode::Native, Layout::Constants));
        assert_eq!(parse("6"), (Mode::parse("2"), Layout::Constants));
        assert_eq!(parse("7"), (Mode::Native, Layout::Payload));
        assert_eq!(parse("8"), (Mode::parse("2"), Layout::Payload));
        assert_eq!(parse("9").0, Mode::Off);
    }

    #[test]
    fn grouped_reads_require_exact_known_staged_light_layout() {
        let tables = [(1, 9), (0, 8)];
        let mut light = ResolvedWord {
            slot: 0,
            dword: 216,
            index: 17,
            needs_bias: true,
        };
        assert_eq!(light_slot(12, &tables, &[light]), Some(17));
        assert_eq!(light_slot(10, &tables, &[light]), None);
        assert_eq!(light_slot(12, &[(0, 8), (1, 10)], &[light]), None);
        assert_eq!(light_slot(12, &tables, &[light, light]), None);
        light.needs_bias = false;
        assert_eq!(light_slot(12, &tables, &[light]), None);
        light.needs_bias = true;
        light.slot = 1;
        assert_eq!(light_slot(12, &tables, &[light]), None);
    }

    fn entries() -> [ResolvedWord; 3] {
        [
            ResolvedWord {
                slot: 0,
                dword: 16,
                needs_bias: true,
                index: 0,
            },
            ResolvedWord {
                slot: 1,
                dword: 0,
                needs_bias: false,
                index: 2,
            },
            ResolvedWord {
                slot: 1,
                dword: 32,
                needs_bias: true,
                index: 3,
            },
        ]
    }

    #[test]
    fn resolved_origins_use_only_valid_packet_words() {
        let direct = ResolvedOrigin {
            index: 2,
            inline_slot: 512,
            limit: 999,
        };
        let mut source = entries();
        assert!(supported_origins(&source, &[direct]));
        assert!(!supported_origins(
            &source,
            &[ResolvedOrigin { index: 0, ..direct }]
        ));
        assert!(!supported_origins(
            &source,
            &[ResolvedOrigin { index: 1, ..direct }]
        ));
        assert!(!supported_origins(&source, &[direct; LIMIT / 2]));
        let mut data = [0; LIMIT];
        for (word, pair) in [
            (444, [444, 0]),
            (1_001, [999, 0]),
            (0x8000_0040, [512, 1024]),
            (0x87ff_f000, [512, 0x7fff_0000]),
        ] {
            data[2] = word;
            assert_eq!(append_origins(&mut data, 5, &[direct]), Some(7));
            assert_eq!(&data[5..7], &pair);
        }
        assert!(append_origins(&mut data, 2, &[direct]).is_none());
        data[2] = 0x87ff_f001;
        assert!(append_origins(&mut data, 5, &[direct]).is_none());
        source[1].needs_bias = true;
        assert!(!supported_origins(&source, &[direct]));
    }

    #[test]
    fn reject_sparse_misaligned_or_overlong_maps() {
        let mut words = entries();
        assert!(supported(&words));
        assert!(!supported(&[]));
        words[1].index += 1;
        assert!(!supported(&words));
        words[1].index -= 1;
        words[2].dword += 1;
        assert!(!supported(&words));
        let mut large: Vec<_> = (0..LIMIT as u32)
            .map(|index| ResolvedWord {
                slot: 0,
                dword: index * 8,
                needs_bias: false,
                index,
            })
            .collect();
        assert!(supported(&large));
        large.last_mut().unwrap().needs_bias = true;
        assert!(!supported(&large));
    }

    #[test]
    fn upload_requires_current_bases_entries_and_stable_shifts() {
        let mut data = [u32::MAX; LIMIT];
        let mut stage = |bases: &[u32], bias: Option<u32>, last: Option<u32>| {
            upload(
                &entries(),
                &[(0, 4), (1, 5)],
                bases,
                &[(1, 320), (0, 96)],
                |s, dw| match (s, dw) {
                    (0, 16) => Some(190),
                    (1, 0) => Some(123),
                    (1, 32) => last,
                    _ => None,
                },
                |word| match word {
                    190 => bias,
                    0x8000_0007 => Some(112),
                    _ => None,
                },
                &mut data,
            )
        };
        let user = [0, 0, 0, 0, 96, 320];
        assert_eq!(stage(&user[..5], Some(8), Some(0x8000_0007)), None);
        assert_eq!(stage(&[0; 6], Some(8), Some(0x8000_0007)), None);
        assert_eq!(stage(&user, None, Some(0x8000_0007)), None);
        assert_eq!(stage(&user, Some(8), None), None);
        assert_eq!(stage(&user, Some(8), Some(0x8000_0007)), Some(5));
        assert_eq!(&data[..6], &[190, 8, 123, 0x8000_0007, 112, u32::MAX]);
    }
}

/// Both bytecode and access bounds form part of the private fixture.
#[cfg(all(windows, test))]
pub(super) fn checked_payload(
    stem: std::path::PathBuf,
    key: &str,
) -> anyhow::Result<(Vec<u8>, Vec<ConstantView>)> {
    use anyhow::ensure;
    let suffix = |ext: &str| {
        let mut path = stem.as_os_str().to_owned();
        path.push(ext);
        std::path::PathBuf::from(path)
    };
    let bytes = std::fs::read(suffix(".dxil"))?;
    let units = std::fs::read(suffix(".views"))?;
    let actual = blake3::Hasher::new()
        .update(&bytes)
        .update(&units)
        .finalize();
    ensure!(
        actual.to_hex().as_str() == key,
        "mismatched shader or range pin"
    );
    ensure!(units.len() % 16 == 0 && (1..=emit::CONSTANT_VIEWS).contains(&(units.len() / 16)));
    let mut views = Vec::new();
    for row in units.chunks_exact(16) {
        let field = |i: usize| u32::from_le_bytes(row[i..i + 4].try_into().unwrap());
        views.push(ConstantView {
            origin: ResolvedOrigin {
                index: field(0),
                inline_slot: field(4),
                limit: field(8),
            },
            end: field(12),
        });
    }
    Ok((bytes, views))
}

#[test]
fn payload_requires_live_complete_windows_and_checks_the_vector_tail() {
    let view = ConstantView {
        origin: ResolvedOrigin {
            index: 0,
            inline_slot: 10,
            limit: 11,
        },
        end: 48,
    };
    let addresses = |data: &[u32], views: &[ConstantView], window| {
        constant_addresses(views, data, |slot| (slot == 10).then_some(window))
    };
    assert_eq!(addresses(&[10], &[view], (16, 48)).unwrap()[0], 16);
    assert_eq!(addresses(&[0x8000_0001], &[view], (16, 64)).unwrap()[0], 32);
    assert!(addresses(&[0x8000_0001], &[view], (16, 60)).is_none());
    assert!(addresses(&[0x87ff_f001], &[view], (16, u64::MAX)).is_none());
    assert!(addresses(&[10], &[view; emit::CONSTANT_VIEWS + 1], (16, 64)).is_none());
    for data in [vec![9], vec![11], vec![999], vec![]] {
        assert!(addresses(&data, &[view], (16, 64)).is_none());
    }
    for span in [(0, 64), (4, 64), (16, 44), (u64::MAX - 15, 48)] {
        assert!(addresses(&[10], &[view], span).is_none());
    }
    let second = ConstantView {
        origin: ResolvedOrigin {
            index: 1,
            ..view.origin
        },
        ..view
    };
    assert!(addresses(&[10, 11], &[view, second], (16, 48)).is_none());
}
