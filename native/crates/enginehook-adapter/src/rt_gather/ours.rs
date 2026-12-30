//! Our walk in the title's place: a block of records is looked at (by this
//! thread or by the helper) and at once committed here, in the title's
//! order.

use std::cell::RefCell;

use enginehook_contract::refusal::{hex, stop_with, Refusal};
use enginehook_rt_gather::commit::Walk;
use enginehook_rt_gather::head::head;
use enginehook_rt_gather::mem::Process;
use enginehook_rt_gather::walk::{end, look, look_block, records, Looks};

use super::hand::Hand;
use super::helpers::Help;
use super::{helpers, Asked, Places, BLOCK, PLACES, SEAM};

const NOT_INSTALLED: Refusal = Refusal::new("rt-gather-walk-before-install");

thread_local! {
    /// This thread's looks, kept between walks.
    static LOOKS: RefCell<Looks> = RefCell::new(Looks::default());
}

/// The measuring build's eye on a walk's blocks; the walk itself has none.
pub(super) trait Watch {
    /// A block's turn has come.
    fn begin(&self) {}
    /// Its look is there.
    fn looked(&self) {}
    /// The commit looks at a record again.
    fn again<R>(&self, look: impl FnOnce() -> R) -> R {
        look()
    }
    /// The block of `records` is committed; `here`: this thread looked at it.
    fn committed(&self, _here: bool, _records: u64) {}
}

impl Watch for () {}

/// What the walk's row names; a walk before `install` is a stop by name.
pub(super) fn places(scene: usize) -> &'static Places {
    match PLACES.get() {
        Some(places) => places,
        None => stop_with(SEAM, NOT_INSTALLED, &[("scene", hex(scene as u64))]),
    }
}

/// In place of the title's walk of the scene at `scene`. The title's walk
/// answers nothing.
pub(super) extern "system" fn walk(scene: usize, _: usize, _: usize, _: usize) -> usize {
    run(places(scene), scene, helpers::taken(), &());
    0
}

/// Our walk of the scene at `scene`, on the thread and at the place of the
/// title's; `help`: with the helper, when it is free and the scene has
/// blocks for it.
pub(super) fn run(places: &'static Places, scene: usize, help: Help, watch: &impl Watch) {
    // SAFETY: the walk reads and writes what the title's walk does, on the
    // thread that was about to run it.
    let (m, mut hand) = unsafe { (Process::new(), Hand::new(places)) };
    let s = scene as u64;
    LOOKS.with_borrow_mut(|looks| {
        let (world, asked) = (places.world(&m), Asked(places));
        let seen = head(&m, &asked, &world, s);
        let again = |hand: &Hand, record: u64, fresh: &mut Looks| watch.again(|| look(hand, &asked, &world, &seen, s, record, fresh));
        let size = records(&m, s);
        // With a helper the walk's end is found first, and only the blocks
        // before it are handed out.
        let last = if help == Help::Nothing { size } else { end(&m, s, size) };
        let mut helper = helpers::open(places, s, world, seen, last, help);
        let mut walk = Walk::begin(&mut hand, &world, s);
        #[cfg(feature = "telemetry")]
        {
            walk.composites = help != Help::Unasked;
        }
        let mut from = 0;
        loop {
            let (k, to) = ((from / BLOCK) as usize, last.min(from + BLOCK));
            watch.begin();
            let (rows, on, here): (&Looks, bool, bool) = match &mut helper {
                Some(helper) => {
                    let rows = helper.fetch(k, looks, |k, rows| {
                        rows.clear();
                        let from = k as u32 * BLOCK;
                        look_block(&m, &asked, &world, &seen, s, from, last.min(from + BLOCK), rows);
                    });
                    (rows, true, helper.looked_here(k))
                }
                None => {
                    looks.clear();
                    let on = look_block(&m, &asked, &world, &seen, s, from, to, looks);
                    (&*looks, on, true)
                }
            };
            watch.looked();
            walk.block(&mut hand, &asked, &world, s, rows, again);
            watch.committed(here, rows.entities.len() as u64);
            if !on || to >= last {
                break;
            }
            from = to;
        }
        if let Some(helper) = helper {
            helper.close(walk.late);
        }
        Walk::end(&mut hand, &world, s);
    });
}
