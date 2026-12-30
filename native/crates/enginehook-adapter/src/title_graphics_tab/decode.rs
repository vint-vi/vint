//! The seam's rows decoded once into its plan, and what the hooks decide: which
//! setting a row is, which choice a change means, and what a request of the
//! title's own may carry.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::call_target;
use enginehook_seam::sitetable::SiteEntry;
use enginehook_settings::knobs::{KNOBS, Kind};

use super::{BAD_ROW, SEAM};

/// Which engine call a redirect stands in for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Call {
    AddTab,
    Text,
    Changed,
    Restore,
}

/// The tab, and the texts beside the rows' own that the title does not have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tab {
    pub id: u32,
    pub name: u32,
    pub title: u32,
    pub advanced_section: u32,
    pub video_section: u32,
    pub ultra: u32,
    pub custom: u32,
    pub special: u32,
}

/// Where a row of the screen keeps what the hook reads and writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowLayout {
    pub title: usize,
    pub description: usize,
    pub state: usize,
    pub member: usize,
    pub member_data: usize,
    pub name_hash: usize,
    pub value: usize,
}

/// The open screen: its two wrappers and its "refresh the rows" byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenLayout {
    pub working: usize,
    pub opened_with: usize,
    pub refresh: usize,
    pub collection: usize,
    pub wrapper_len: usize,
}

/// The settings manager's wrappers and the flags of the two that may wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ManagerLayout {
    pub current: usize,
    pub queued: usize,
    pub queued_flag: usize,
    pub parked: usize,
    pub parked_flag: usize,
}

/// One decoded row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Redirect { call: Call, callee: usize, tab: Option<Tab> },
    RowState(RowLayout),
    RequestThunk { request: usize, manager: ManagerLayout },
    Screen { global: usize, layout: ScreenLayout },
}

pub struct Row<'a> {
    pub rva: usize,
    pub bytes: &'a [u8],
    pub what: What,
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    if entry.seam != SEAM {
        return Err(BAD_ROW);
    }
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let text = |key: &str| entry.fields.get(key).and_then(|f| f.as_str());
    let int = |key: &str| {
        entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)
    };
    let key = |name: &str| int(name).and_then(|v| u32::try_from(v).map_err(|_| BAD_ROW));
    let bytes = &entry.bytes[..];
    let what = match text("form") {
        Some("call-redirect") => {
            let callee = int("callee_rva")?;
            if bytes.len() != 5 || call_target(rva, bytes) != Some(callee) {
                return Err(BAD_ROW);
            }
            let call = match text("call") {
                Some("add-tab") => Call::AddTab,
                Some("text") => Call::Text,
                Some("changed") => Call::Changed,
                Some("restore") => Call::Restore,
                _ => return Err(BAD_ROW),
            };
            let tab = match call {
                Call::AddTab => Some(Tab {
                    id: key("tab")?,
                    name: key("tab_name")?,
                    title: key("tab_title")?,
                    advanced_section: key("advanced_section")?,
                    video_section: key("video_section")?,
                    ultra: key("ultra")?,
                    custom: key("custom")?,
                    special: key("special")?,
                }),
                _ => None,
            };
            What::Redirect { call, callee, tab }
        }
        Some("row-detour") => What::RowState(RowLayout {
            title: int("title")?,
            description: int("description")?,
            state: int("state")?,
            member: int("member")?,
            member_data: int("member_data")?,
            name_hash: int("name_hash")?,
            value: int("value")?,
        }),
        Some("request-thunk") => {
            let request = int("request_rva")?;
            if bytes.first() != Some(&0xE9) || bytes.len() != 5 || relative(rva, bytes) != Some(request) {
                return Err(BAD_ROW);
            }
            let manager = ManagerLayout {
                current: int("current")?,
                queued: int("queued")?,
                queued_flag: int("queued_flag")?,
                parked: int("parked")?,
                parked_flag: int("parked_flag")?,
            };
            What::RequestThunk { request, manager }
        }
        Some("screen-global") => {
            let global = int("screen_rva")?;
            // `mov [rip+disp32], rsi`.
            if bytes.len() != 7 || !bytes.starts_with(&[0x48, 0x89, 0x35]) || relative(rva, bytes) != Some(global) {
                return Err(BAD_ROW);
            }
            let layout = ScreenLayout {
                working: int("working")?,
                opened_with: int("opened_with")?,
                refresh: int("refresh")?,
                collection: int("collection")?,
                wrapper_len: int("wrapper_len")?,
            };
            let end = KNOBS.iter().filter_map(|knob| Some(knob.span()?.end)).max().unwrap_or(0);
            if layout.collection + end > layout.wrapper_len {
                return Err(BAD_ROW);
            }
            What::Screen { global, layout }
        }
        _ => return Err(BAD_ROW),
    };
    Ok(Row { rva, bytes, what })
}

/// The address the 32-bit displacement at the end of the instruction names.
fn relative(rva: usize, bytes: &[u8]) -> Option<usize> {
    let disp = i32::from_le_bytes(*bytes.last_chunk::<4>()?);
    rva.checked_add(bytes.len())?.checked_add_signed(isize::try_from(disp).ok()?)
}

/// The contract's rows, no more and no fewer.
pub fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let of = |wanted: fn(&What) -> bool| rows.iter().filter(|row| wanted(&row.what)).count();
    let calls = |wanted: Call| rows.iter().filter(|row| matches!(row.what, What::Redirect { call, .. } if call == wanted)).count();
    let counts = [
        calls(Call::AddTab),
        calls(Call::Text),
        calls(Call::Changed),
        calls(Call::Restore),
        of(|what| matches!(what, What::RowState(_))),
        of(|what| matches!(what, What::RequestThunk { .. })),
        of(|what| matches!(what, What::Screen { .. })),
    ];
    if counts == [1, 2, 1, 2, 1, 1, 1] && one_callee(rows, Call::Text) && one_callee(rows, Call::Restore) {
        Ok(())
    } else {
        Err(BAD_ROW)
    }
}

/// The calls of one kind reach the same function.
fn one_callee(rows: &[Row<'_>], wanted: Call) -> bool {
    let mut callees = rows.iter().filter_map(|row| match row.what {
        What::Redirect { call, callee, .. } if call == wanted => Some(callee),
        _ => None,
    });
    let first = callees.next();
    callees.all(|callee| Some(callee) == first)
}

/// The settings the title's hidden menu has, by table index.
pub fn members() -> impl Iterator<Item = usize> {
    (0..KNOBS.len()).filter(|&index| KNOBS[index].section().is_some() && KNOBS[index].span().is_some())
}

/// The setting at `offset` of the collection.
pub fn at_offset(offset: usize) -> Option<usize> {
    members().find(|&index| KNOBS[index].offset as usize == offset)
}

/// The value of setting `index` in the collection at `collection` of `wrapper`.
pub fn read(wrapper: &[u8], collection: usize, index: usize) -> Option<u32> {
    let span = KNOBS[index].span()?;
    let bytes = wrapper.get(collection + span.start..collection + span.end)?;
    let mut value = [0; 4];
    value[..bytes.len()].copy_from_slice(bytes);
    Some(u32::from_le_bytes(value))
}

/// Writes setting `index`; the bytes beside it stay.
pub fn write(wrapper: &mut [u8], collection: usize, index: usize, value: u32) {
    if let Some(span) = KNOBS[index].span()
        && let Some(bytes) = wrapper.get_mut(collection + span.start..collection + span.end)
    {
        let len = bytes.len();
        bytes.copy_from_slice(&value.to_le_bytes()[..len]);
    }
}

/// A member's value as a number. The table keeps whole numbers and `f32` bits
/// alike; its whole numbers are small, which no `f32` but 0 is.
fn number(kind: Kind, bits: u32) -> f64 {
    let real = matches!(kind, Kind::Choices(list) if list.iter().any(|choice| choice.bits > 0xFFFF));
    if real { f64::from(f32::from_bits(bits)) } else { f64::from(bits.cast_signed()) }
}

/// The choice a change of a row from `from` to `to` means: `to` where it is
/// one, else the nearest to it beyond `from`. `None`: nothing lies that way.
pub fn step(kind: Kind, from: u32, to: u32) -> Option<u8> {
    if let Some(choice) = kind.choice_of_bits(to) {
        return Some(choice);
    }
    let (from, to) = (number(kind, from), number(kind, to));
    (0..kind.count() as u8)
        .filter_map(|choice| Some((choice, number(kind, kind.bits(choice)?))))
        .filter(|&(_, value)| if to > from { value > from } else { value < from && to < from })
        .min_by(|a, b| (a.1 - to).abs().total_cmp(&(b.1 - to).abs()))
        .map(|(choice, _)| choice)
}

/// Gives the tab's members of `asked` the values the manager already has: the
/// parked copy's where it differs from the current one, else the queued one's,
/// else the current one's.
pub fn keep_ours(asked: &mut [u8], current: &[u8], queued: Option<&[u8]>, parked: Option<&[u8]>, collection: usize) {
    for index in members() {
        let now = read(current, collection, index);
        let waiting = |copy: Option<&[u8]>| copy.and_then(|copy| read(copy, collection, index)).filter(|value| Some(*value) != now);
        if let Some(value) = waiting(parked).or_else(|| waiting(queued)).or(now) {
            write(asked, collection, index, value);
        }
    }
}
