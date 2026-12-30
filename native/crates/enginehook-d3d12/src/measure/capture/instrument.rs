//! The access record: a program's DXIL with one extra UAV in which every
//! descriptor it reads through is marked.
//!
//! A translated stage indexes the shader-visible heaps directly, with indices
//! it computes or loads, so no reflection bounds what it can reach. The
//! program itself knows: before each access through a handle, the edited
//! program sets one bit per descriptor slot (views and samplers) or per root
//! binding in a raw buffer. What the program computes is unchanged: the edit
//! only adds instructions whose results nothing reads.
//!
//! A bit already set is read, not written again, so a full-screen program
//! does not queue every thread of the card on a few words.
//!
//! The edit is on the LLVM text of the finished stage, outside the
//! translator, so the shader store the product fills stays valid.
//!
//! Refused by name, never guessed: a handle that is chosen at run time by a
//! `phi`, a `select` or memory; a ray query (its acceleration structure names
//! memory no descriptor bounds); an indexed range of root bindings.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

/// The register space of the record UAV (`u0`), used by nothing else.
pub const RECORD_SPACE: u32 = 0x7FFF_0CA9;
/// View slots a record covers: every slot the translated programs address.
/// The title's own heap is larger than the million of the lower binding
/// tiers, and its dynamic tables sit at the top of it.
pub const VIEW_SLOTS: u32 = enginehook_decompiler::engine::layout::VIEW_WORD_SLOTS;
/// Sampler slots a record covers.
pub const SAMPLER_SLOTS: u32 = 2048;
/// Root bindings a pipeline can have here. A view at a fixed entry of a table
/// is a binding of its own, so the 64 DWORDs of a root signature do not bound
/// them: a large compute program has about a hundred.
pub const BINDINGS: usize = 1024;
const VIEW_BYTES: u32 = VIEW_SLOTS.div_ceil(32) * 4;
const SAMPLER_AT: u32 = VIEW_BYTES;
const BINDING_AT: u32 = SAMPLER_AT + SAMPLER_SLOTS / 8;
const ODD_AT: u32 = BINDING_AT + BINDINGS as u32 / 8;
/// Heap handles that keep their own out-of-range index; the rest share the last.
const SITES: u32 = 4096;
/// Bytes of the record buffer.
pub const RECORD_BYTES: u32 = ODD_AT + SITES * 4;

/// The program traces rays inline.
pub const RAY_QUERY: &str = "capture-ray-query-unported";
/// A handle is chosen at run time by something other than its index.
pub const HANDLE_FLOW: &str = "capture-handle-not-direct";
/// The program indexes a range of root bindings.
pub const BINDING_ARRAY: &str = "capture-binding-array";
/// More root bindings than the record has bits for.
pub const BINDING_COUNT: &str = "capture-binding-count";
/// The text has no single `main` this edit understands.
pub const TEXT_SHAPE: &str = "capture-dxil-text-shape";

/// One root binding a program declares.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Binding {
    /// 0 SRV, 1 UAV, 2 CBV, 3 sampler.
    pub class: u8,
    pub register: u32,
    pub space: u32,
}


/// What one run of an instrumented program read through.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Touched {
    pub views: Vec<u32>,
    pub samplers: Vec<u32>,
    /// Positions in the binding list [`instrument`] fills.
    pub bindings: Vec<u32>,
    /// Handles used with an index past every heap: the site (position in the
    /// list [`instrument`] fills) and the largest such index. The program's
    /// inputs are not known then.
    pub odd: Vec<(u32, u32)>,
}

/// One heap handle of an instrumented program, for people.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Site {
    /// The handle, its index operand and what the program reads it as.
    pub text: String,
    pub sampler: bool,
}

/// What the record's bits stand for. The stages of one pipeline share it, as
/// they share the record.
#[derive(Clone, Debug)]
pub struct Legend {
    /// Slots of the view and sampler heap the program runs with: an index
    /// past them is kept by site, never marked.
    pub heaps: (u32, u32),
    /// Root bindings, by record bit.
    pub bindings: Vec<Binding>,
    /// Heap handles, by out-of-range word.
    pub sites: Vec<Site>,
}

impl Legend {
    /// For heaps of `views` and `samplers` slots.
    pub fn new(views: u32, samplers: u32) -> Self {
        Self { heaps: (views.min(VIEW_SLOTS), samplers.min(SAMPLER_SLOTS)), bindings: Vec::new(), sites: Vec::new() }
    }
}

impl Touched {
    /// Whether the program used the binding at `bit` of the list.
    pub fn bound(&self, bit: usize) -> bool {
        u32::try_from(bit).is_ok_and(|bit| self.bindings.binary_search(&bit).is_ok())
    }

    /// Reads a record buffer.
    pub fn read(record: &[u8]) -> Self {
        let word = |at: u32| {
            let at = at as usize;
            record.get(at..at + 4).and_then(|b| b.try_into().ok()).map_or(0, u32::from_le_bytes)
        };
        let bits = |from: u32, bytes: u32| {
            let mut out = Vec::new();
            for index in 0..bytes / 4 {
                let mut rest = word(from + index * 4);
                while rest != 0 {
                    out.push(index * 32 + rest.trailing_zeros());
                    rest &= rest - 1;
                }
            }
            out
        };
        Self {
            views: bits(0, VIEW_BYTES),
            samplers: bits(SAMPLER_AT, BINDING_AT - SAMPLER_AT),
            bindings: bits(BINDING_AT, ODD_AT - BINDING_AT),
            odd: (0..SITES).map(|site| (site, word(ODD_AT + site * 4))).filter(|(_, index)| *index != 0).collect(),
        }
    }
}

#[derive(Clone)]
enum Handle {
    /// A heap descriptor: its index operand, whether it is a sampler, its site.
    Heap(String, bool, u32),
    /// A root binding's record bit.
    Root(usize),
    /// The driver-extension UAV: no memory behind it.
    Extension,
}

/// The operands of the call on `line`, split at top-level commas.
fn operands(line: &str) -> Vec<&str> {
    let Some(at) = line.find("@dx.op.") else { return Vec::new() };
    let Some(open) = line[at..].find('(').map(|i| at + i + 1) else { return Vec::new() };
    let mut out = Vec::new();
    let (mut depth, mut start) = (0usize, open);
    for (index, c) in line[open..].char_indices() {
        let index = open + index;
        match c {
            '(' | '{' | '[' => depth += 1,
            '}' | ']' => depth = depth.saturating_sub(1),
            ')' if depth == 0 => {
                out.push(line[start..index].trim());
                break;
            }
            ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(line[start..index].trim());
                start = index + 1;
            }
            _ => {}
        }
    }
    out
}

fn result(line: &str) -> Option<&str> {
    let line = line.trim_start();
    line.starts_with('%').then(|| line.split_once(" = ").map(|(name, _)| name)).flatten()
}

/// `%dx.types.ResBind { i32 L, i32 U, i32 S, i8 C }` or its zero form.
fn binding(operand: &str) -> Option<(u32, u32, Binding)> {
    let body = operand.strip_prefix("%dx.types.ResBind")?.trim();
    if body == "zeroinitializer" {
        return Some((0, 0, Binding { class: 0, register: 0, space: 0 }));
    }
    let fields: Vec<i64> =
        body.trim_matches(['{', '}', ' ']).split(',').filter_map(|f| f.trim().split_once(' ')?.1.trim().parse().ok()).collect();
    let &[lower, upper, space, class] = fields.as_slice() else { return None };
    let class = u8::try_from(class).ok()?;
    Some((lower as u32, upper as u32, Binding { class, register: lower as u32, space: space as u32 }))
}

fn handle_uses(line: &str) -> impl Iterator<Item = &str> {
    line.match_indices("%dx.types.Handle %").map(|(at, found)| {
        let rest = &line[at + found.len() - 1..];
        let end = rest.find([',', ')', ' ', ']']).unwrap_or(rest.len());
        &rest[..end]
    })
}

const CREATE_HEAP: &str = "@dx.op.createHandleFromHeap(";
const CREATE_BINDING: &str = "@dx.op.createHandleFromBinding(";
const ANNOTATE: &str = "@dx.op.annotateHandle(";
const ATOMIC: &str = "@dx.op.atomicBinOp.i32(";
const LOAD: &str = "@dx.op.rawBufferLoad.i32(";

/// The label a line opens a basic block with (`; <label>:18  ; preds = ..` or
/// `name:`).
fn label(line: &str) -> Option<&str> {
    if let Some(rest) = line.strip_prefix("; <label>:") {
        return rest.split([' ', '\t']).next();
    }
    let name = line.split([' ', ';']).next()?;
    name.strip_suffix(':').filter(|_| !line.starts_with(' '))
}

/// Marks bit `mask` of the word at `at` (operands), once: the words before it
/// in the same block come first, and the block goes on at `cap.<serial>.go`.
fn mark(out: &mut String, serial: u32, at: &str, mask: &str) {
    let _ = write!(
        out,
        "  %cap.{serial}.l = call %dx.types.ResRet.i32 @dx.op.rawBufferLoad.i32(i32 139, %dx.types.Handle %cap.rec, i32 {at}, i32 undef, i8 1, i32 4)\n  \
         %cap.{serial}.v = extractvalue %dx.types.ResRet.i32 %cap.{serial}.l, 0\n  \
         %cap.{serial}.x = and i32 %cap.{serial}.v, {mask}\n  \
         %cap.{serial}.z = icmp eq i32 %cap.{serial}.x, 0\n  \
         br i1 %cap.{serial}.z, label %cap.{serial}.do, label %cap.{serial}.go\n\n\
         cap.{serial}.do:\n  \
         %cap.{serial}.r = call i32 @dx.op.atomicBinOp.i32(i32 78, %dx.types.Handle %cap.rec, i32 2, i32 {at}, i32 undef, i32 undef, i32 {mask})\n  \
         br label %cap.{serial}.go\n\n\
         cap.{serial}.go:\n"
    );
}

/// `line` with the incoming blocks of a `phi` under the labels they end with.
fn successor(line: &str, ends: &HashMap<String, String>) -> String {
    if !line.contains(" = phi ") {
        return line.to_owned();
    }
    let mut out = String::with_capacity(line.len() + 32);
    for (index, piece) in line.split(" ]").enumerate() {
        if index > 0 {
            out.push_str(" ]");
        }
        match piece.rsplit_once(", %") {
            Some((head, name)) if ends.contains_key(name) => {
                let _ = write!(out, "{head}, %{}", ends[name]);
            }
            _ => out.push_str(piece),
        }
    }
    out
}

/// The driver-extension binding, when `text` declares it: it reads no memory
/// and has no record bit, but the root signature must still name it.
pub fn extension(text: &str) -> Option<Binding> {
    let space = crate::pipeline::AMD_EXT_SPACE;
    text.contains(&format!("i32 {space}, i8 1 }}")).then_some(Binding { class: 1, register: 0, space })
}

/// Edits `text` (a whole program as [`super::dxc::Dxc::disassemble`] prints
/// it) and adds what its record bits stand for to `legend`.
pub fn instrument(text: &str, legend: &mut Legend) -> Result<String, String> {
    let Legend { heaps, bindings, sites } = legend;
    if text.contains("@dx.op.rayQuery") || text.contains("@dx.op.allocateRayQuery") || text.contains("@dx.op.traceRay") {
        return Err(RAY_QUERY.to_owned());
    }
    let shape = |what: &str| format!("{TEXT_SHAPE}: {what}");
    if text.lines().filter(|l| l.starts_with("define ")).count() != 1 {
        return Err(shape("functions"));
    }
    let mut handles: HashMap<&str, Handle> = HashMap::new();
    // Handles may be used before their line in the text (blocks are not in
    // dominance order), so they are all known first.
    for line in text.lines().filter(|l| l.starts_with(' ')) {
        let code = line.split(" ; ").next().unwrap_or(line);
        if code.contains(CREATE_HEAP) {
            let args = operands(code);
            let (Some(name), Some(index), Some(sampler)) = (result(code), args.get(1), args.get(2)) else {
                return Err(shape("heap handle"));
            };
            let index = index.strip_prefix("i32 ").ok_or_else(|| shape("heap index"))?;
            let sampler = *sampler == "i1 true";
            sites.push(Site { text: format!("{name} index {index}"), sampler });
            handles.insert(name, Handle::Heap(index.to_owned(), sampler, sites.len() as u32 - 1));
        } else if code.contains(CREATE_BINDING) {
            let args = operands(code);
            let (Some(name), Some((lower, upper, bind))) = (result(code), args.get(1).and_then(|b| binding(b))) else {
                return Err(shape("binding"));
            };
            if bind.space == crate::pipeline::AMD_EXT_SPACE {
                handles.insert(name, Handle::Extension);
                continue;
            }
            if lower != upper {
                return Err(BINDING_ARRAY.to_owned());
            }
            let bit = bindings.iter().position(|b| *b == bind).unwrap_or_else(|| {
                bindings.push(bind);
                bindings.len() - 1
            });
            if bit >= BINDINGS {
                return Err(BINDING_COUNT.to_owned());
            }
            handles.insert(name, Handle::Root(bit));
        } else if code.contains("%dx.types.Handle") && !code.contains("@dx.op.") {
            return Err(format!("{HANDLE_FLOW}: {}", code.trim()));
        }
    }
    for line in text.lines().filter(|l| l.contains(ANNOTATE) && l.starts_with(' ')) {
        let source = handle_uses(line).next().ok_or_else(|| shape("annotation"))?;
        let from = handles.get(source).cloned().ok_or_else(|| shape("annotated handle"))?;
        if let (Handle::Heap(_, _, site), Some((_, kind))) = (&from, line.split_once("resource: ")) {
            sites[*site as usize].text = format!("{} as {}", sites[*site as usize].text, kind.trim());
        }
        handles.insert(result(line).ok_or_else(|| shape("annotation"))?, from);
    }

    let mut out = String::with_capacity(text.len() * 5 / 4);
    let mut marked: HashSet<&str> = HashSet::new();
    let (mut serial, mut inside) = (0u32, false);
    // A split block ends under another label: its successors' `phi`s name it.
    let mut ends: HashMap<String, String> = HashMap::new();
    let mut block = String::from("0");
    for line in text.lines() {
        if line.starts_with("define ") {
            inside = true;
            marked.clear();
            out.push_str(line);
            let _ = write!(
                out,
                "\n  %cap.raw = call %dx.types.Handle @dx.op.createHandleFromBinding(i32 217, %dx.types.ResBind {{ i32 0, i32 0, i32 {RECORD_SPACE}, i8 1 }}, i32 0, i1 false)\
                 \n  %cap.rec = call %dx.types.Handle @dx.op.annotateHandle(i32 216, %dx.types.Handle %cap.raw, %dx.types.ResourceProperties {{ i32 4107, i32 0 }})\n"
            );
            continue;
        }
        if line == "}" {
            inside = false;
        }
        if inside && let Some(name) = label(line) {
            marked.clear();
            name.clone_into(&mut block);
        }
        let code = line.split(" ; ").next().unwrap_or(line);
        if inside && code.contains("@dx.op.") && !code.contains(ANNOTATE) {
            for name in handle_uses(code) {
                if !marked.insert(name) {
                    continue;
                }
                match handles.get(name).ok_or_else(|| shape("used handle"))? {
                    Handle::Extension => {}
                    Handle::Root(bit) => {
                        let at = BINDING_AT + (*bit as u32 / 32) * 4;
                        mark(&mut out, serial, &at.to_string(), &((1u32 << (bit % 32)) as i32).to_string());
                        ends.insert(block.clone(), format!("cap.{serial}.go"));
                    }
                    Handle::Heap(index, sampler, site) => {
                        let (limit, base) = if *sampler { (heaps.1, SAMPLER_AT) } else { (heaps.0, 0) };
                        let _ = writeln!(
                            out,
                            "  %cap.{serial}.ok = icmp ult i32 {index}, {limit}\n  \
                             br i1 %cap.{serial}.ok, label %cap.{serial}.in, label %cap.{serial}.odd\n\n\
                             cap.{serial}.odd:\n  \
                             %cap.{serial}.u = call i32 @dx.op.atomicBinOp.i32(i32 78, %dx.types.Handle %cap.rec, i32 7, i32 {}, i32 undef, i32 undef, i32 {index})\n  \
                             br label %cap.{serial}.go\n\n\
                             cap.{serial}.in:\n  \
                             %cap.{serial}.w = lshr i32 {index}, 5\n  %cap.{serial}.o = shl i32 %cap.{serial}.w, 2\n  \
                             %cap.{serial}.t = add i32 %cap.{serial}.o, {base}\n  \
                             %cap.{serial}.b = and i32 {index}, 31\n  %cap.{serial}.m = shl i32 1, %cap.{serial}.b",
                            ODD_AT + site.min(&(SITES - 1)) * 4
                        );
                        mark(&mut out, serial, &format!("%cap.{serial}.t"), &format!("%cap.{serial}.m"));
                        ends.insert(block.clone(), format!("cap.{serial}.go"));
                    }
                }
                serial += 1;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    let out: String = out.lines().map(|line| successor(line, &ends) + "\n").collect();
    declare(&out).map_err(shape)
}

/// Adds the record UAV's types, declarations, resource row and shader flags.
fn declare(text: &str) -> Result<String, &'static str> {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let mut ids = lines.iter().filter_map(|l| l.strip_prefix('!')?.split_once(" = ")?.0.parse::<u32>().ok()).max().ok_or("metadata")? + 1;
    let mut fresh = Vec::new();
    let mut node = |body: String| {
        fresh.push(format!("!{ids} = {body}"));
        ids += 1;
        ids - 1
    };
    let row = |lines: &[String], id: &str| lines.iter().position(|l| l.strip_prefix(id).is_some_and(|r| r.starts_with(" = !{")));
    let fields = |line: &str| -> Option<Vec<String>> {
        let body = line.split_once(" = !{")?.1.strip_suffix('}')?;
        // Only names hold quotes, and a resource or entry name never holds a
        // comma; nested parentheses are the entry's own type.
        Some(body.split(", ").map(str::to_owned).collect())
    };
    let uav = |id: usize| {
        format!(
            "!{{i32 {id}, %struct.RWByteAddressBuffer* undef, !\"\", i32 {RECORD_SPACE}, i32 0, i32 1, i32 11, i1 false, i1 false, i1 false, null}}"
        )
    };

    let entry_ref = lines.iter().find_map(|l| l.strip_prefix("!dx.entryPoints = !{")?.strip_suffix('}').map(str::to_owned)).ok_or("entry")?;
    let entry_at = row(&lines, &entry_ref).ok_or("entry")?;
    let mut entry = fields(&lines[entry_at]).ok_or("entry")?;
    if entry.len() != 5 {
        return Err("entry");
    }
    // The resource lists.
    if entry[3] == "null" {
        let record = node(uav(0));
        let list = node(format!("!{{!{record}}}"));
        let resources = node(format!("!{{null, !{list}, null, null}}"));
        entry[3] = format!("!{resources}");
        lines.push(format!("!dx.resources = !{{!{resources}}}"));
    } else {
        let at = row(&lines, &entry[3]).ok_or("resources")?;
        let mut resources = fields(&lines[at]).ok_or("resources")?;
        if resources.len() != 4 {
            return Err("resources");
        }
        if resources[1] == "null" {
            let record = node(uav(0));
            resources[1] = format!("!{}", node(format!("!{{!{record}}}")));
        } else {
            let at = row(&lines, &resources[1]).ok_or("uavs")?;
            let mut uavs = fields(&lines[at]).ok_or("uavs")?;
            let record = node(uav(uavs.len()));
            uavs.push(format!("!{record}"));
            lines[at] = format!("{} = !{{{}}}", resources[1], uavs.join(", "));
        }
        lines[at] = format!("{} = !{{{}}}", entry[3], resources.join(", "));
    }
    // The shader flags: raw buffers, and UAVs outside pixel and compute.
    let kind = lines
        .iter()
        .find_map(|l| l.strip_prefix("!dx.shaderModel = !{")?.strip_suffix('}').map(str::to_owned))
        .and_then(|id| fields(&lines[row(&lines, &id)?]))
        .ok_or("shader model")?;
    let flags = 0x10u64 | if kind[0].contains("cs") || kind[0].contains("ps") { 0 } else { 0x1_0000 };
    if entry[4] == "null" {
        entry[4] = format!("!{}", node(format!("!{{i32 0, i64 {flags}}}")));
    } else {
        let at = row(&lines, &entry[4]).ok_or("properties")?;
        let mut properties = fields(&lines[at]).ok_or("properties")?;
        match properties.chunks(2).position(|pair| pair[0] == "i32 0") {
            Some(pair) => {
                let slot = properties.get_mut(pair * 2 + 1).ok_or("properties")?;
                let old: i64 = slot.strip_prefix("i64 ").and_then(|v| v.parse().ok()).ok_or("flags")?;
                *slot = format!("i64 {}", (old as u64 | flags) as i64);
            }
            None => properties.splice(0..0, ["i32 0".to_owned(), format!("i64 {flags}")]).for_each(drop),
        }
        lines[at] = format!("{} = !{{{}}}", entry[4], properties.join(", "));
    }
    lines[entry_at] = format!("{entry_ref} = !{{{}}}", entry.join(", "));
    lines.append(&mut fresh);

    // Types go before the function, declarations after it.
    let function = lines.iter().position(|l| l.starts_with("define ")).ok_or("function")?;
    let types: Vec<String> = [
        ("%dx.types.Handle = ", "type { i8* }"),
        ("%dx.types.ResBind = ", "type { i32, i32, i32, i8 }"),
        ("%dx.types.ResourceProperties = ", "type { i32, i32 }"),
        ("%dx.types.ResRet.i32 = ", "type { i32, i32, i32, i32, i32 }"),
        ("%struct.RWByteAddressBuffer = ", "type { i32 }"),
    ]
    .iter()
    .filter(|(name, _)| !lines.iter().any(|l| l.starts_with(name)))
    .map(|(name, body)| format!("{name}{body}"))
    .collect();
    let missing = |call: &str| !lines.iter().any(|l| l.starts_with("declare ") && l.contains(call));
    let declares: Vec<String> = [
        (CREATE_BINDING, "declare %dx.types.Handle @dx.op.createHandleFromBinding(i32, %dx.types.ResBind, i32, i1) #990"),
        (ANNOTATE, "declare %dx.types.Handle @dx.op.annotateHandle(i32, %dx.types.Handle, %dx.types.ResourceProperties) #990"),
        (LOAD, "declare %dx.types.ResRet.i32 @dx.op.rawBufferLoad.i32(i32, %dx.types.Handle, i32, i32, i8, i32) #992"),
        (ATOMIC, "declare i32 @dx.op.atomicBinOp.i32(i32, %dx.types.Handle, i32, i32, i32, i32, i32) #991"),
    ]
    .iter()
    .filter(|(call, _)| missing(call))
    .map(|(_, line)| (*line).to_owned())
    .collect();
    if !declares.is_empty() {
        lines.extend(declares);
        lines.push("attributes #990 = { nounwind readnone }".to_owned());
        lines.push("attributes #991 = { nounwind }".to_owned());
        lines.push("attributes #992 = { nounwind readonly }".to_owned());
    }
    lines.splice(function..function, types);
    let mut out = lines.join("\n");
    out.push('\n');
    Ok(out)
}
