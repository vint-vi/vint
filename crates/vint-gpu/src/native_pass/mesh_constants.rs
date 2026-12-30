//! Per-command raw SRV for literal mesh constants. Reuse the exact buffer
//! and offset staged by the ordinary graphics bind. Keep all visibility,
//! resource transitions, table loads, dynamic indexing and waits in place.

use crate::{
    host::HostList,
    pipeline::host::{HostPipeline, Stage},
};
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use vint_shader::{
    RootType,
    emit::{self, ConstantView, HostShader, ResolvedWord},
};
use windows::Win32::Graphics::Direct3D12::ID3D12PipelineState;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Mode {
    Off,
    Restore,
    Retain,
    Foliage,
}

fn parse(value: &str) -> Mode {
    match value {
        "1" => Mode::Restore,
        "2" => Mode::Retain,
        _ => Mode::Off,
    }
}

fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        if cfg!(test) && let Ok(value) = std::env::var("VINT_NATIVE_MESH_CONSTANTS") {
            return parse(&value);
        }
        if crate::runtime_v6::geometry() || crate::runtime_v7::geometry()
            || crate::runtime_v8::geometry() || crate::runtime_v9::geometry()
        {
            Mode::Retain
        } else if crate::runtime_v5::geometry() {
            Mode::Foliage
        } else {
            Mode::Off
        }
    })
}

pub(crate) fn enabled() -> bool {
    mode() != Mode::Off
}

pub(crate) fn retain() -> bool {
    matches!(mode(), Mode::Retain | Mode::Foliage)
}

pub(crate) fn restore() -> bool {
    mode() == Mode::Restore
}

#[test]
fn retaining_the_active_mesh_pso_requires_its_own_switch() {
    for bad in ["", "0", "true", "3", "2 ", "-1"] {
        assert_eq!(parse(bad), Mode::Off);
    }
    assert_eq!(parse("1"), Mode::Restore);
    assert_eq!(parse("2"), Mode::Retain);
}

pub(crate) const SOURCES: [&str; 8] = [
    "89a622617919c92a6ae19bdc9f706ab1776b62fd02c769fbc73af0c494059da8",
    "903776ba469c8bac34fa591baa8e7449bd8e26f87a9b15a9946658c5821ba1b6",
    "9b330a4c15bc3e9726d335655ee93ce4c9949010ffbe5f57bf69b5886e8752fb",
    "a6a6702e5c2a8ba99defec91e55e45cb72ebd42979e8b3bd8bc7ec8b88e3c83e",
    "adc5c689b0552cc2e68bbcb196db73b24cfdeed06ecdaa221c975f785c7d5356",
    "df4b2c7798c14c908afe11ce97a420c5fe4d4cdd724bb800ab76aee60f602e96",
    "fe660f2d6d57de760fb22830a89de10e62c7db51c618d086d6324214dccf0125",
    "ff2afa5e9a460ff026690a53f3cc1b2127387708ff79867035221e7a8d0256ce",
];

// Use the retained direct constant path only for the profiled wind mesh.
// The full source digest and actual constant window are proved below.
const FOLIAGE: &str = "adc5c689b0552cc2";

fn eligible(mode: Mode, hash: &str) -> bool {
    match mode {
        Mode::Off => false,
        Mode::Foliage => hash == FOLIAGE,
        Mode::Restore | Mode::Retain => true,
    }
}

#[test]
fn runtime_v5_only_extends_the_foliage_root() {
    let selected = SOURCES.iter().filter(|id| eligible(Mode::Foliage, &id[..16]));
    assert_eq!(selected.count(), 1);
    assert!(eligible(Mode::Foliage, FOLIAGE));
    assert!(!eligible(Mode::Foliage, "64ea0f3428db6a24"));
    assert!(!eligible(Mode::Off, FOLIAGE));
    for source in SOURCES {
        assert!(eligible(Mode::Retain, &source[..16]));
        assert!(eligible(Mode::Restore, &source[..16]));
    }
}

#[cfg(test)]
pub(crate) const REPLAYS: [&str; 2] = [
    "cf43bdbfc75c929674ac53dbe91d96e91b440356da4618c10cafa2dc1a69b384",
    "ea2eadde55090b27625596f030fc4a23e702ae945676637efb286efc8fcaf49c",
];

struct Counts {
    used: AtomicU64,
    reused: AtomicU64,
    rejected: [AtomicU64; REASONS.len()],
}
static COUNTS: [Counts; SOURCES.len()] = [const {
    Counts {
        used: AtomicU64::new(0),
        reused: AtomicU64::new(0),
        rejected: [const { AtomicU64::new(0) }; REASONS.len()],
    }
}; SOURCES.len()];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rejection {
    Pipeline,
    User,
    Lists,
    Shifts,
    Heap,
    NoEntry,
    Table,
    Descriptor,
    StagedWindow,
    Window,
    Shift,
    Bounds,
}

use Rejection::*;
const REASONS: &[Rejection] = &[
    Pipeline, User, Lists, Shifts, Heap, NoEntry, Table, Descriptor, StagedWindow, Window, Shift,
    Bounds,
];

pub(crate) struct Pass {
    index: usize,
    pub(crate) user: u32,
    pub(crate) lists: u32,
    pub(crate) shifts: u32,
    pub(crate) word: ResolvedWord,
    table: usize,
    view: ConstantView,
    parameter: u32,
    pso: ID3D12PipelineState,
}

// Also used by the SDK audit before replaying any private pair. The only
// permitted metadata change is the appended t225 raw root.
pub(crate) fn translate(
    input: &[u8],
    source: &str,
    control: &HostShader,
) -> Option<(Vec<u8>, ResolvedWord, ConstantView, usize)> {
    if blake3::hash(input).to_hex().as_str() != source
        || control.stage != vint_shader::HwStage::Ms
        || control.root_srvs.contains(&emit::CONSTANT_SRV)
        || !control.root_srvs.contains(&emit::SLOT_TABLES)
        || !control.root_srvs.contains(&emit::SLOT_SHIFTS)
    {
        return None;
    }
    let hash = u64::from_str_radix(source.get(..16)?, 16).ok()?;
    let mut fresh = emit::translate(input).ok()?;
    if &fresh != control {
        return None;
    }
    let (mut shader, word, view, reads) =
        emit::with_mesh_constants(hash, &control.user_data, || emit::translate(input).ok())?;
    let bytes = std::mem::take(&mut shader.dxil);
    let original = std::mem::take(&mut fresh.dxil);
    fresh.root_srvs.push(emit::CONSTANT_SRV);
    if shader != fresh
        || original == bytes
        || reads == 0
        || word.index != 0
        || !word.needs_bias
        || !word.dword.is_multiple_of(8)
        || view.origin.index != word.index
        || view.end == 0
    {
        return None;
    }
    Some((bytes, word, view, reads))
}

// A root descriptor has no hardware bounds. An inline word selects the
// shared view and a wrapping shift. The ordinary path indexes t253 with
// the *unclamped* descriptor, so never alias a high slot to a valid window.
// The supplied window must also certify a zero ordinary shift.
fn checked_address(
    view: ConstantView,
    value: u32,
    mut window: impl FnMut(u32) -> Option<(u64, u64, u32)>,
) -> Result<u64, Rejection> {
    let slot = if value >> 31 == 0 {
        value
    } else {
        view.origin.inline_slot
    };
    if slot > view.origin.limit || slot >= emit::SLOT_STRIDES_COUNT {
        return Err(Descriptor);
    }
    let (base, bytes, shift) = window(slot).ok_or_else(|| {
        if crate::descriptor::stage::numbered(slot).is_some() {
            StagedWindow
        } else {
            Window
        }
    })?;
    if shift != 0 {
        return Err(Shift);
    }
    let roots = super::resolved::constant_addresses(&[view], &[value], |index| {
        (index == slot).then_some((base, bytes))
    })
    .ok_or(Bounds)?;
    Ok(roots[0])
}

#[cfg(test)]
pub(super) fn address(
    view: ConstantView,
    value: u32,
    window: impl FnMut(u32) -> Option<(u64, u64, u32)>,
) -> Option<u64> {
    checked_address(view, value, window).ok()
}

// A graphics bind reuses its scratch vectors for each stage. Snapshot the
// mesh list while it is still current, before a pixel stage can overwrite
// it. A later dispatch must still have this same t252 and b0 table base.
#[derive(Clone, Copy)]
pub(crate) struct Entry {
    lists: u64,
    base: u32,
    value: u32,
}

impl Entry {
    pub(crate) fn capture(lists: u64, made: &[(u8, u32)], slot: u8, value: u32) -> Option<Self> {
        let mut matches = made.iter().filter(|&&(s, _)| s == slot);
        let &(_, base) = matches.next()?;
        (lists != 0 && matches.next().is_none()).then_some(Self { lists, base, value })
    }

    fn check(self, user: &[u32], table: usize, lists: u64) -> Option<u32> {
        (self.lists == lists && self.base == *user.get(table)?).then_some(self.value)
    }
}

impl Pass {
    pub(crate) fn prepare(
        stage: &Stage,
        input: &[u8],
        parameter: u32,
        make: impl FnOnce(&[u8]) -> Option<ID3D12PipelineState>,
    ) -> Option<Box<Self>> {
        if !eligible(mode(), stage.shader.hash.as_str()) {
            return None;
        }
        let index = SOURCES
            .iter()
            .position(|s| &s[..16] == stage.shader.hash.as_str())?;
        let translated = stage.translated();
        if stage.quad || translated.replaced || stage.shader.stage != "mesh" {
            return None;
        }
        let (user, count) = stage.user_data?;
        let param = |slot| {
            let mut matches = stage.root_srvs.iter().filter(|&&(s, _)| s == slot);
            let &(_, p) = matches.next()?;
            matches.next().is_none().then_some(p)
        };
        let lists = param(emit::SLOT_TABLES)?;
        let shifts = param(emit::SLOT_SHIFTS)?;
        if lists == shifts
            || [lists, shifts].contains(&user)
            || [lists, shifts, user].iter().any(|&p| p >= parameter)
        {
            return None;
        }
        let (bytes, word, view, reads) = translate(input, SOURCES[index], &translated.host)?;
        let mut bases = translated
            .host
            .user_data
            .iter()
            .filter(|u| u.slot == word.slot && u.root == RootType::Table && u.dword == 0);
        let table = bases.next()?.index;
        if bases.next().is_some() || table >= count {
            return None;
        }
        let pso = make(&bytes)?;
        if super::audit() {
            tracing::info!(shader = &SOURCES[index][..16], ?word, ?view, reads, parameter,
                companion = %blake3::hash(&bytes), "native mesh constants ready");
        }
        Some(Box::new(Self {
            index,
            user,
            lists,
            shifts,
            word,
            table: table as usize,
            view,
            parameter,
            pso,
        }))
    }

    pub(crate) fn bind(
        &self,
        user: &[u32],
        lists: u64,
        entry: Entry,
        mut window: impl FnMut(u32) -> Option<(u64, u64, u32)>,
    ) -> Result<u64, Rejection> {
        let value = entry.check(user, self.table, lists).ok_or(Table)?;
        let result = checked_address(self.view, value, &mut window);
        if super::audit()
            && match result {
                Err(reason) => COUNTS[self.index].rejected[reason as usize].load(Relaxed) == 0,
                Ok(_) => COUNTS[self.index].used.load(Relaxed) == 0,
            }
        {
            // Diagnostic only. No GPU address, content or cached sample
            // participates in subsequent command selection.
            let inline = value >> 31 != 0;
            let slot = if inline {
                self.view.origin.inline_slot
            } else {
                value
            };
            let reason = result.err();
            let span = (reason != Some(Descriptor))
                .then(|| window(slot).map(|(_, bytes, shift)| (bytes, shift)))
                .flatten();
            tracing::info!(
                shader = &SOURCES[self.index][..16],
                ?reason, inline, slot,
                required = self.view.end,
                ?span,
                staged_bytes = ?crate::descriptor::stage::raw_bytes(slot),
                "native mesh window audit"
            );
        }
        result
    }

    pub(crate) fn quad_fallback(&self) {
        COUNTS[self.index].rejected[Pipeline as usize].fetch_add(1, Relaxed);
    }

    pub(crate) fn select<'a>(
        &'a self,
        original: &'a HostPipeline,
        resolve: impl FnOnce() -> Result<u64, Rejection>,
    ) -> Option<Binding<'a>> {
        let gpu = match resolve() {
            Ok(gpu) => gpu,
            Err(reason) => {
                COUNTS[self.index].rejected[reason as usize].fetch_add(1, Relaxed);
                return None;
            }
        };
        Some(Binding {
            pass: self,
            original,
            gpu,
        })
    }
}

pub(crate) struct Binding<'a> {
    pass: &'a Pass,
    original: &'a HostPipeline,
    gpu: u64,
}

impl Binding<'_> {
    fn pipeline(&self, list: &HostList, pso: &ID3D12PipelineState) {
        // SetPipelineState resets dynamic depth bias. Both members were
        // made with the original flags, and the caller checks List9.
        // SAFETY: both PSOs share the currently bound signature.
        unsafe {
            list.list.SetPipelineState(pso);
            if let (Some(bias), Some(list9)) = (self.original.depth_bias, list.list9.as_ref()) {
                list9.RSSetDepthBias(bias[0], bias[1], bias[2]);
            }
        }
    }

    pub(crate) fn begin(&self, list: &HostList) {
        list.keep(&self.pass.pso);
        self.pipeline(list, &self.pass.pso);
        self.point(list, false);
    }

    pub(crate) fn pso(&self) -> &ID3D12PipelineState {
        &self.pass.pso
    }

    pub(crate) fn point(&self, list: &HostList, reused: bool) {
        self.record(reused);
        // SAFETY: the binding has been validated against the current list.
        unsafe { list.list.SetGraphicsRootShaderResourceView(self.pass.parameter, self.gpu); }
    }

    pub(crate) fn root(&self) -> (u32, u64) {
        (self.pass.parameter, self.gpu)
    }

    pub(crate) fn record(&self, reused: bool) {
        if reused {
            COUNTS[self.pass.index].reused.fetch_add(1, Relaxed);
        }
        COUNTS[self.pass.index].used.fetch_add(1, Relaxed);
        if crate::runtime_v7::geometry() && crate::play_profile::active() {
            crate::runtime_v7::GEOMETRY_HITS.fetch_add(1, Relaxed);
        }
        if crate::runtime_v6::geometry() && crate::play_profile::active() {
            crate::runtime_v6::GEOMETRY_HITS.fetch_add(1, Relaxed);
        }
        if crate::runtime_v5::geometry()
            && SOURCES[self.pass.index].starts_with(FOLIAGE)
            && crate::play_profile::active()
        {
            crate::runtime_v5::GEOMETRY_HITS.fetch_add(1, Relaxed);
        }
    }

    pub(crate) fn end(&self, list: &HostList) {
        // Only this companion consumes the appended parameter.
        // Every use sets it anew. No ordinary root argument was touched.
        self.pipeline(list, &self.original.pso);
    }
}

pub(super) fn report() {
    if enabled() {
        for (source, counts) in SOURCES.iter().zip(&COUNTS) {
            let mut fallback = 0;
            for &reason in REASONS {
                let rejected = counts.rejected[reason as usize].load(Relaxed);
                if rejected != 0 {
                    fallback += rejected;
                    tracing::info!(
                        shader = &source[..16], ?reason, rejected, "native mesh rejection"
                    );
                }
            }
            tracing::info!(
                shader = &source[..16],
                native = counts.used.load(Relaxed),
                reused = counts.reused.load(Relaxed),
                fallback,
                "native mesh constants"
            );
        }
    }
}

#[test]
fn mesh_stage_entry_survives_pixel_scratch_but_requires_the_same_bound_roots() {
    let mut made = [(0, 32), (1, 128)];
    let entry = Entry::capture(0x1234, &made, 1, 77).unwrap();
    made[1] = (1, 256);
    assert_eq!(entry.check(&[32, 128], 1, 0x1234), Some(77));
    assert_eq!(entry.check(&[32, 256], 1, 0x1234), None);
    assert_eq!(entry.check(&[32, 128], 1, 0x2345), None);
    assert_eq!(entry.check(&[32], 1, 0x1234), None);
    assert!(Entry::capture(0, &made, 1, 77).is_none());
    assert!(Entry::capture(0x1234, &made, 2, 77).is_none());
    made[0] = (1, 32);
    assert!(Entry::capture(0x1234, &made, 1, 77).is_none());
}

#[test]
fn mesh_constants_require_exact_descriptor_identity_and_the_entire_window() {
    let view = ConstantView {
        origin: emit::ResolvedOrigin {
            index: 0,
            inline_slot: 6,
            limit: 12,
        },
        end: 1320,
    };
    let window = |slot| (slot == 6 || slot == 12).then_some((0x1000, 1352, 0));
    assert_eq!(checked_address(view, 13, window), Err(Descriptor));
    assert_eq!(
        checked_address(view, 6, |_| Some((0x1000, 1320, 4))),
        Err(Shift)
    );
    assert_eq!(checked_address(view, 0x8000_0003, window), Err(Bounds));
    assert_eq!(address(view, 12, window), Some(0x1000));
    assert_eq!(address(view, 13, window), None);
    assert_eq!(address(view, 0x8000_0002, window), Some(0x1020));
    assert_eq!(address(view, 0xf000_0002, window), Some(0x1020));
    assert_eq!(address(view, 0x8000_0003, window), None);
    assert_eq!(
        address(view, 0x87ff_ffff, |_| Some((0x1000, u64::MAX, 0))),
        None
    );
    assert_eq!(address(view, 6, |_| None), None);
    assert_eq!(address(view, 6, |_| Some((0x1000, 1319, 0))), None);
    assert_eq!(address(view, 6, |_| Some((0x1004, 1320, 0))), None);
    assert_eq!(address(view, 6, |_| Some((0, 1320, 0))), None);
    assert_eq!(address(view, 6, |_| Some((u64::MAX - 15, 1320, 0))), None);
    for shift in [4, 8, 12, 128, u32::MAX] {
        assert_eq!(address(view, 6, |_| Some((0x1000, 1352, shift))), None);
        assert_eq!(
            address(view, 0x8000_0002, |_| Some((0x1000, 1352, shift))),
            None
        );
    }
    let mut high = view;
    high.origin.inline_slot = 13;
    assert_eq!(address(high, 0x8000_0000, window), None);
    high.origin.limit = emit::SLOT_STRIDES_COUNT;
    assert_eq!(
        address(high, emit::SLOT_STRIDES_COUNT, |_| Some((0x1000, 1320, 0))),
        None
    );
}
