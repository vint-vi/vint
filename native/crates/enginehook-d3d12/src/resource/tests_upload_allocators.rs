//! Allocator reuse with a fake maker that knows what the card still reads.

use std::cell::{Cell, RefCell};

use super::*;

/// Allocator `n` is number `n`; `busy[n]` is the newest value with lists on it.
#[derive(Default)]
struct Card {
    completed: Cell<u64>,
    busy: RefCell<Vec<u64>>,
    resets: Cell<u32>,
}

impl MakeAllocator<usize> for Card {
    fn allocator(&self, _engine: Engine) -> Result<usize, Refusal> {
        self.busy.borrow_mut().push(0);
        Ok(self.busy.borrow().len() - 1)
    }

    fn reset(&self, allocator: &usize) -> Result<(), Refusal> {
        assert!(self.busy.borrow()[*allocator] <= self.completed.get(), "reset before the fence");
        self.resets.set(self.resets.get() + 1);
        Ok(())
    }
}

impl Card {
    /// One value of one list; `false`: no submit takes it yet.
    fn value(&self, on: &mut Allocators<usize>, value: u64, submit: bool) -> usize {
        let at = on.open(self, Engine::Copy, self.completed.get()).unwrap();
        let allocator = *on.list_on(at).unwrap();
        self.busy.borrow_mut()[allocator] = value;
        if submit {
            on.taken(at, value);
        }
        at
    }
}

#[test]
fn a_card_that_keeps_up_needs_one_allocator() {
    let (card, mut on) = (Card::default(), Allocators::default());
    for value in 1..=100 {
        card.value(&mut on, value, true);
        card.completed.set(value);
    }
    assert_eq!(card.busy.borrow().len(), 1);
    assert_eq!(card.resets.get(), 99);
}

#[test]
fn any_depth_in_flight_takes_two_and_both_come_back() {
    for depth in [2, 3, 10, 500] {
        let (card, mut on) = (Card::default(), Allocators::default());
        for value in 1..=5_000u64 {
            card.value(&mut on, value, true);
            card.completed.set(value.saturating_sub(depth));
            let most = on.slots.iter().flatten().map(|s| s.lists).max().unwrap();
            assert!(u64::from(most) <= depth.max(u64::from(SHARE)) + 2, "depth {depth}: {most} lists on one allocator");
        }
        assert!(card.busy.borrow().len() <= ALLOCATORS);
        assert!(card.resets.get() > 1, "depth {depth}");
    }
}

#[test]
fn an_allocator_with_an_unsubmitted_list_is_not_reset() {
    let (card, mut on) = (Card::default(), Allocators::default());
    let first = card.value(&mut on, 1, false);
    card.completed.set(u64::MAX - 1);
    // Whatever completed, value 1 has not even been submitted.
    assert_eq!(card.value(&mut on, 2, true), first);
    assert_eq!(card.resets.get(), 0);
    on.taken(first, 2);
    card.value(&mut on, 3, true);
    assert_eq!(card.resets.get(), 1);
}

#[test]
fn a_card_that_stands_still_reaches_the_bound_by_name() {
    let (card, mut on) = (Card::default(), Allocators::default());
    let mut value = 0;
    let stop = loop {
        value += 1;
        let at = on.open(&card, Engine::Copy, 0).unwrap();
        if let Err(why) = on.list_on(at) {
            break why;
        }
        on.taken(at, value);
    };
    assert_eq!(stop, ALLOCATOR_BOUND);
    assert_eq!(value, u64::from(SHARE + MAX_LISTS) + 1);
    assert_eq!(card.busy.borrow().len(), ALLOCATORS);
    assert_eq!(card.resets.get(), 0);
}
