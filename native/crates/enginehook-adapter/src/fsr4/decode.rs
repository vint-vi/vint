//! The title's FidelityFX descriptions, decoded once at the import into the
//! SDK plan; and the code the two answer rows write. Pure: no host call.
//!
//! The title builds the upscale descriptions in the SDK's own layout; only the
//! create chain's backend link is the console's (`0x01000002` = the Xbox
//! backend id, `{device}`).

use enginehook_contract::refusal::Refusal;
use enginehook_d3d12::upscale::ffx::{
    CREATE_UPSCALE, CREATE_UPSCALE_VERSION, CreatePlan, DISPATCH_RESET_AT, DISPATCH_RESOURCES_AT, DISPATCH_UPSCALE,
    DISPATCH_UPSCALE_SIZE, Header, QUERY_GPU_MEMORY, QUERY_JITTER_OFFSET, QUERY_PHASE_COUNT, RESOURCE_SIZE,
};

/// The backend link the title chains.
pub const TITLE_BACKEND: u64 = 0x0100_0002;
/// Links a create chain may carry: upscale, backend, version.
const MAX_LINKS: usize = 3;

/// A header type, a chained link or an allocator the seam does not know.
pub const DESC_UNKNOWN: Refusal = Refusal::new("fsr4-desc-unknown");
/// The create chain has no title backend link or no version link, or the
/// backend names another device than the console device.
pub const BACKEND_UNKNOWN: Refusal = Refusal::new("fsr4-backend-unknown");

/// Where the pick's `cmp byte [rip+d32], imm8` holds its displacement.
pub const PICK_RIP: usize = 6;

/// `mov rax, <address of the scale>; vmovss xmm0, [rax]` and `nop` padding:
/// the taken render scale in `xmm0` as the two `vmovss` it replaces left it.
pub fn scale_code(at: usize, len: usize) -> Vec<u8> {
    let mut code = vec![0x90; len];
    code[..2].copy_from_slice(&[0x48, 0xB8]);
    code[2..10].copy_from_slice(&(at as u64).to_le_bytes());
    code[10..14].copy_from_slice(&[0xC5, 0xFA, 0x10, 0x00]);
    code
}

/// The shape the render-scale row must have: `test al,al; jnz +0A;
/// vmovss xmm0,[rip]; jmp +08; vmovss xmm0,[rip]`.
pub fn is_scale_choice(bytes: &[u8]) -> bool {
    bytes.len() == 22
        && bytes[..4] == [0x84, 0xC0, 0x75, 0x0A]
        && bytes[4..8] == [0xC5, 0xFA, 0x10, 0x05]
        && bytes[12..14] == [0xEB, 0x08]
        && bytes[14..18] == [0xC5, 0xFA, 0x10, 0x05]
}

/// `jnz` of the jitter row, and the `jmp` of the same length it becomes.
const JNZ: u8 = 0x75;
const JMP: u8 = 0xEB;

/// The shape the jitter row must have: `cmp byte [rcx+149h],1;
/// mov eax,[rcx+rbx*4+110h]; jnz +57h`.
pub fn is_sequence_choice(bytes: &[u8]) -> bool {
    bytes == [0x80, 0xB9, 0x49, 0x01, 0, 0, 1, 0x8B, 0x84, 0x99, 0x10, 0x01, 0, 0, JNZ, 0x57]
}

/// The jitter row's code with the arm that asks the SDK always taken.
pub fn sdk_sequence(bytes: &[u8]) -> Vec<u8> {
    let mut code = bytes.to_vec();
    if let [.., jump, _] = &mut code[..] {
        *jump = JMP;
    }
    code
}

/// The RVA a 6-byte `jmp [rip+disp32]` at `rva` reads its target from.
pub fn thunk_slot(rva: usize, bytes: &[u8]) -> Option<usize> {
    let [0xFF, 0x25, disp @ ..] = bytes else { return None };
    let disp: [u8; 4] = disp.try_into().ok()?;
    usize::try_from(rva as i64 + 6 + i64::from(i32::from_le_bytes(disp))).ok()
}

/// Decodes the title's create chain into the SDK plan.
///
/// # Safety
/// `desc` is null or the title's `ffxCreateContextDescUpscale` whose links
/// are live for the call.
pub unsafe fn create_plan(desc: *const Header, console_device: usize) -> Result<CreatePlan, Refusal> {
    if desc.is_null() {
        return Err(DESC_UNKNOWN);
    }
    // SAFETY: by this function's contract (the SDK layout, 0x30 bytes).
    let (head, flags, max, message) = unsafe {
        let at = desc.cast::<u8>();
        (
            desc.read_unaligned(),
            at.add(0x10).cast::<u32>().read_unaligned(),
            at.add(0x14).cast::<[u32; 4]>().read_unaligned(),
            at.add(0x28).cast::<usize>().read_unaligned(),
        )
    };
    if head.kind != CREATE_UPSCALE || message != 0 {
        return Err(DESC_UNKNOWN);
    }
    let (mut backend, mut version) = (false, None);
    let mut link = head.next.cast_const();
    for _ in 0..MAX_LINKS {
        if link.is_null() {
            break;
        }
        // SAFETY: a link of the title's chain (header + one field at +0x10).
        let (next, field) = unsafe { (link.read_unaligned(), link.cast::<u8>().add(0x10)) };
        match next.kind {
            // SAFETY: the backend link's device pointer.
            TITLE_BACKEND if unsafe { field.cast::<usize>().read_unaligned() } == console_device => backend = true,
            // SAFETY: the version link's u32.
            CREATE_UPSCALE_VERSION => version = Some(unsafe { field.cast::<u32>().read_unaligned() }),
            _ => return Err(BACKEND_UNKNOWN),
        }
        link = next.next.cast_const();
    }
    if !link.is_null() {
        return Err(DESC_UNKNOWN);
    }
    let version = version.filter(|_| backend).ok_or(BACKEND_UNKNOWN)?;
    Ok(CreatePlan { flags, max_render: (max[0], max[1]), max_upscale: (max[2], max[3]), version })
}

/// The query types the title asks (`0x10004` phase count, `0x10005` jitter
/// offset, `0x10008` GPU memory), with no chained link.
pub fn query_known(head: &Header) -> Result<(), Refusal> {
    match head.kind {
        QUERY_PHASE_COUNT | QUERY_JITTER_OFFSET | QUERY_GPU_MEMORY if head.next.is_null() => Ok(()),
        _ => Err(DESC_UNKNOWN),
    }
}

/// The dispatch the title asks (`0x10001`), with no chained link.
pub fn dispatch_known(head: &Header) -> Result<(), Refusal> {
    if head.kind == DISPATCH_UPSCALE && head.next.is_null() { Ok(()) } else { Err(DESC_UNKNOWN) }
}

/// The dispatch's seven resources (`color, depth, motionVectors, exposure,
/// reactive, transparencyAndComposition, output`) and whether each is
/// required (`exposure` and the two masks are optional: null = none).
pub const RESOURCES: [(&str, bool); 7] = [
    ("color", true),
    ("depth", true),
    ("motion-vectors", true),
    ("exposure", false),
    ("reactive", false),
    ("transparency", false),
    ("output", true),
];

// VINT, 2026-12-30. The frame generation context takes render-resolution,
// unjittered motion vectors and finite inverted depth.
pub(super) fn frame_inputs_supported(flags: u32) -> bool {
    const DISPLAY_VECTORS: u32 = 1 << 1;
    const JITTERED_VECTORS: u32 = 1 << 2;
    const INVERTED_DEPTH: u32 = 1 << 3;
    const INFINITE_DEPTH: u32 = 1 << 4;
    flags & (DISPLAY_VECTORS | JITTERED_VECTORS | INVERTED_DEPTH | INFINITE_DEPTH) == INVERTED_DEPTH
}

// VINT, 2026-12-30. FfxDispatchDescUpscale::enableSharpening and sharpness.
// The settings file uses whole percentages. RCAS takes a normalised float.
const SHARPEN: usize = 0x188;
const SHARPNESS: usize = 0x18C;

/// Only the private dispatch copy changes. Preserve the title's original
/// values unless the user chose an explicit strength, including Off.
pub(super) fn apply_sharpness(desc: &mut [u8; DISPATCH_UPSCALE_SIZE], percent: Option<u8>) {
    if let Some(value) = percent {
        desc[SHARPEN] = u8::from(value > 0);
        let strength = f32::from(value.min(100)) / 100.0;
        desc[SHARPNESS..SHARPNESS + 4].copy_from_slice(&strength.to_le_bytes());
    }
}

/// The effective dispatch inputs before binding any generated mask textures.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DispatchFacts {
    /// Which of [`RESOURCES`] are given.
    pub given: [bool; 7],
    /// Render pixels.
    pub jitter: [f32; 2],
    /// To render pixels, current frame to previous.
    pub vector_scale: [f32; 2],
    pub render: [u32; 2],
    pub output: [u32; 2],
    /// The sharpening strength, `None` when the pass is off.
    pub sharpness: Option<f32>,
    /// Milliseconds.
    pub frame_time: f32,
    pub pre_exposure: f32,
    pub reset: bool,
    pub near: f32,
    pub far: f32,
    /// Vertical, radians.
    pub fov: f32,
}

impl DispatchFacts {
    /// The names of the optional inputs the title gives.
    pub fn optional_given(&self) -> Vec<&'static str> {
        RESOURCES.iter().zip(self.given).filter(|((_, required), given)| !required && *given).map(|((name, _), _)| *name).collect()
    }
}

/// Reads a dispatch description ([`dispatch_known`] accepted its header).
pub fn dispatch_facts(desc: &[u8; DISPATCH_UPSCALE_SIZE]) -> DispatchFacts {
    let word = |at: usize| u32::from_le_bytes([desc[at], desc[at + 1], desc[at + 2], desc[at + 3]]);
    let float = |at: usize| f32::from_bits(word(at));
    let given = |index: usize| {
        let at = DISPATCH_RESOURCES_AT + index * RESOURCE_SIZE;
        word(at) != 0 || word(at + 4) != 0
    };
    DispatchFacts {
        given: std::array::from_fn(given),
        jitter: [float(0x168), float(0x16C)],
        vector_scale: [float(0x170), float(0x174)],
        render: [word(0x178), word(0x17C)],
        output: [word(0x180), word(0x184)],
        sharpness: (desc[SHARPEN] != 0).then(|| float(SHARPNESS)),
        frame_time: float(0x190),
        pre_exposure: float(0x194),
        reset: desc[DISPATCH_RESET_AT] != 0,
        near: float(0x19C),
        far: float(0x1A0),
        fov: float(0x1A4),
    }
}
