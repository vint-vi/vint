//! Tests only: the events this thread handed to D3D12, by list, and the
//! switch and the title's draw list as this thread's test sets them.

use std::cell::{Cell, RefCell};

use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList;
use windows::core::Interface;

use super::{HEAD, Name};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Call {
    Begin(String),
    End,
    Mark(String),
}

thread_local! {
    static CALLS: RefCell<Vec<(usize, Call)>> = const { RefCell::new(Vec::new()) };
    static OPEN: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    static ON: Cell<Option<bool>> = const { Cell::new(None) };
    static LIST: Cell<Option<u32>> = const { Cell::new(None) };
}

impl Name {
    /// The text, read back as the public decoder reads it: from the word after
    /// the string information to the byte that ends it.
    pub(crate) fn text(&self) -> String {
        let bytes: Vec<u8> = self.words[HEAD..self.bytes as usize / 8].iter().flat_map(|w| w.to_le_bytes()).collect();
        let end = bytes.iter().position(|&b| b == 0).expect("the text is ended inside the blob");
        String::from_utf8(bytes[..end].to_vec()).unwrap()
    }
}

pub(super) fn call(list: &ID3D12GraphicsCommandList, call: Call) {
    let list_id = list.as_raw() as usize;
    OPEN.with_borrow_mut(|open| match call {
        Call::Begin(_) => open.push(list_id),
        Call::End => {
            let at = open.iter().rposition(|&l| l == list_id).expect("an event closed that was not open");
            open.remove(at);
        }
        Call::Mark(_) => {}
    });
    CALLS.with_borrow_mut(|calls| calls.push((list.as_raw() as usize, call)));
}

/// `list` is about to close: every event of it must be closed.
pub(crate) fn closing(list: &ID3D12GraphicsCommandList) {
    let open = OPEN.with_borrow(|open| open.iter().filter(|&&l| l == list.as_raw() as usize).count());
    assert_eq!(open, 0, "events open at the list's close");
}

/// Takes the calls so far, in order, with their list.
pub(crate) fn take() -> Vec<(usize, Call)> {
    CALLS.take()
}

pub(super) fn forced() -> Option<bool> {
    ON.get()
}

pub(crate) fn force(on: bool) {
    ON.set(Some(on));
}

pub(super) fn draw_list() -> Option<u32> {
    LIST.get()
}

pub(crate) fn enter_draw_list(index: u32) {
    LIST.set(Some(index));
}

/// `calls` of one list as nested text, `a(b()!c)`: `!` before a point's name.
/// Fails when an event is closed that was not open, or left open.
pub(crate) fn nested(calls: &[Call]) -> String {
    let (mut out, mut depth) = (String::new(), 0u32);
    for call in calls {
        match call {
            Call::Begin(text) => {
                out += text;
                out.push('(');
                depth += 1;
            }
            Call::End => {
                depth = depth.checked_sub(1).expect("an event closed that was not open");
                out.push(')');
            }
            Call::Mark(text) => {
                out.push('!');
                out += text;
            }
        }
    }
    assert_eq!(depth, 0, "left open: {out}");
    out
}
