//! What the title offers the player on the screen: the controls of its
//! prompts, with the pad button of each. A control that is on is not enough,
//! since the title keeps those of its interactions on wherever the player
//! walks: only the prompt says that pressing it does something.
//!
//! The prompts are read where the title goes through those it shows, once a
//! frame, and each frame's are kept as that round ends. The names are looked
//! up at the control update, under the lock that needs.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use enginehook_contract::refusal::stop;

use super::{ControlId, PAD_SOURCES, SEAM, UNRESOLVED, pad_button};

/// Most controls [`look_for`] takes.
pub const MOST_OFFERED: usize = 16;

/// Most controls of one frame's prompts; more are left out.
const MOST_SHOWN: usize = 32;
/// A prompt's controls: up to four of them, then how many.
const PROMPT_CONTROLS: usize = 48;
const PROMPT_COUNT: usize = 64;
const MOST_IN_A_PROMPT: usize = 4;
/// So many control updates without a round of the prompts and there are none.
const STALE: u32 = 30;

static NAMES: [AtomicU32; MOST_OFFERED] = [const { AtomicU32::new(0) }; MOST_OFFERED];

/// Looks for these controls among the prompts, by the hash of their name.
pub fn look_for(names: &[u32]) {
    assert!(names.len() <= MOST_OFFERED, "{} controls looked for", names.len());
    for (i, to) in NAMES.iter().enumerate() {
        to.store(names.get(i).copied().unwrap_or(0), Ordering::Release);
    }
}

/// What the prompts on the screen offer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Offered {
    /// The title's code (`0x3000..`) of the pad button of each control looked
    /// for; 0: no prompt shows it.
    pub named: [u32; MOST_OFFERED],
    /// The buttons of all prompts, a bit for each code from `0x3000` on.
    pub buttons: u32,
}

static OFFERED: Mutex<Offered> = Mutex::new(Offered { named: [0; MOST_OFFERED], buttons: 0 });

/// As it was in the last frame.
pub fn offered() -> Offered {
    *OFFERED.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Copy)]
struct Ids {
    all: [ControlId; MOST_SHOWN],
    count: usize,
}

impl Ids {
    const NONE: Ids = Ids { all: [ControlId { index: 0, generation: 0, zero: 0 }; MOST_SHOWN], count: 0 };

    fn add(&mut self, id: ControlId) {
        if id.index != 0 && self.count < MOST_SHOWN && !self.as_slice().contains(&id) {
            self.all[self.count] = id;
            self.count += 1;
        }
    }

    fn as_slice(&self) -> &[ControlId] {
        &self.all[..self.count]
    }
}

struct Prompts {
    /// Of the round that goes on.
    coming: Ids,
    /// Of the last whole one.
    shown: Ids,
    /// Control updates since then.
    age: u32,
}

impl Prompts {
    const NONE: Prompts = Prompts { coming: Ids::NONE, shown: Ids::NONE, age: 0 };

    fn round_ends(&mut self) {
        self.shown = std::mem::replace(&mut self.coming, Ids::NONE);
        self.age = 0;
    }

    /// For one control update.
    fn now(&mut self) -> Ids {
        self.age = self.age.saturating_add(1);
        if self.age > STALE { Ids::NONE } else { self.shown }
    }
}

static PROMPTS: Mutex<Prompts> = Mutex::new(Prompts::NONE);

pub(super) static SHOWN: AtomicUsize = AtomicUsize::new(0);
pub(super) static ROUND_END: AtomicUsize = AtomicUsize::new(0);

/// The hook at the call for one shown prompt.
pub(super) extern "system" fn prompt_shown(prompts: usize, prompt: usize) {
    let own = SHOWN.load(Ordering::Acquire);
    if own == 0 {
        stop(SEAM, UNRESOLVED);
    }
    {
        let mut all = PROMPTS.lock().unwrap_or_else(PoisonError::into_inner);
        // SAFETY: the engine's own prompt, which it reads here too, under the
        // lock of its prompts.
        unsafe { controls_of(prompt) }.for_each(|id| all.coming.add(id));
    }
    // SAFETY: `install` decoded the address from the verified row of this call.
    let own = unsafe { std::mem::transmute::<usize, extern "system" fn(usize, usize)>(own) };
    own(prompts, prompt);
}

/// The hook at the call after the last prompt. The answer is the engine's.
pub(super) extern "system" fn round_end(prompts: usize) -> u32 {
    let own = ROUND_END.load(Ordering::Acquire);
    if own == 0 {
        stop(SEAM, UNRESOLVED);
    }
    PROMPTS.lock().unwrap_or_else(PoisonError::into_inner).round_ends();
    // SAFETY: as above.
    let own = unsafe { std::mem::transmute::<usize, extern "system" fn(usize) -> u32>(own) };
    own(prompts)
}

/// # Safety
/// `prompt` is a prompt of the title, or a copy of its shape.
unsafe fn controls_of(prompt: usize) -> impl Iterator<Item = ControlId> {
    // SAFETY: the caller's; no more than the four places are read.
    let count = unsafe { *((prompt + PROMPT_COUNT) as *const i32) };
    let count = usize::try_from(count).unwrap_or(0).min(MOST_IN_A_PROMPT);
    (0..count).map(move |i| unsafe { *((prompt + PROMPT_CONTROLS + i * size_of::<ControlId>()) as *const ControlId) })
}

/// # Safety
/// As [`super::on::read`].
pub(super) unsafe fn read(manager: usize, id: impl Fn(u32) -> ControlId) {
    let shown = PROMPTS.lock().unwrap_or_else(PoisonError::into_inner).now();
    // SAFETY: the caller's.
    let now = unsafe { told(manager, shown.as_slice(), id) };
    let before = std::mem::replace(&mut *OFFERED.lock().unwrap_or_else(PoisonError::into_inner), now);
    if before.named != now.named {
        for (i, name) in NAMES.iter().enumerate().filter(|&(i, _)| before.named[i] != now.named[i]) {
            let (name, code) = (name.load(Ordering::Acquire), now.named[i]);
            tracing::debug!(name = format_args!("{name:#010x}"), code = format_args!("{code:#x}"), "title-controls: a prompt came or went");
        }
    }
}

/// # Safety
/// As [`super::on::read`].
unsafe fn told(manager: usize, shown: &[ControlId], id: impl Fn(u32) -> ControlId) -> Offered {
    let mut now = Offered::default();
    if shown.is_empty() {
        return now;
    }
    let names: [ControlId; MOST_OFFERED] = std::array::from_fn(|i| match NAMES[i].load(Ordering::Acquire) {
        0 => ControlId::default(),
        name => id(name),
    });
    for &control in shown {
        // SAFETY: the caller's.
        let Some(code) = (unsafe { pad_button(manager, control) }) else { continue };
        now.buttons |= 1 << (code - PAD_SOURCES.start);
        for (named, _) in now.named.iter_mut().zip(names).filter(|&(_, name)| name == control) {
            *named = code;
        }
    }
    now
}

#[cfg(test)]
mod tests {
    use super::super::tests::{manager_of, source};
    use super::*;

    const fn id(index: u16) -> ControlId {
        ControlId { index, generation: 2, zero: 0 }
    }

    fn prompt(controls: &[ControlId], count: i32) -> Vec<u32> {
        let mut prompt = vec![0_u32; 0x60 / 4];
        for (to, id) in prompt[PROMPT_CONTROLS / 4..].iter_mut().zip(controls) {
            *to = u32::from(id.index) | u32::from(id.generation) << 16;
        }
        prompt[PROMPT_COUNT / 4] = count as u32;
        prompt
    }

    #[test]
    fn a_prompt_has_at_most_four_controls() {
        let all: Vec<_> = (1..=4).map(id).collect();
        for (count, wanted) in [(0, 0), (1, 1), (3, 3), (4, 4), (9, 4), (-1, 0)] {
            let prompt = prompt(&all, count);
            // SAFETY: a copy of the engine's shape.
            let read: Vec<_> = unsafe { controls_of(prompt.as_ptr() as usize) }.collect();
            assert_eq!(read, all[..wanted], "{count}");
        }
    }

    #[test]
    fn a_whole_round_is_told_until_the_next_one_or_until_it_is_old() {
        let mut prompts = Prompts::NONE;
        prompts.coming.add(id(4));
        prompts.coming.add(id(4));
        prompts.coming.add(id(0));
        assert!(prompts.now().as_slice().is_empty(), "the round goes on");
        prompts.round_ends();
        assert_eq!(prompts.now().as_slice(), [id(4)]);
        prompts.round_ends();
        assert!(prompts.now().as_slice().is_empty(), "none in the next one");
        prompts.coming.add(id(5));
        prompts.round_ends();
        assert!((0..STALE).all(|_| prompts.now().as_slice() == [id(5)]));
        assert!(prompts.now().as_slice().is_empty(), "no round any more");
    }

    #[test]
    fn more_prompts_than_places_are_left_out() {
        let mut ids = Ids::NONE;
        (1..100).for_each(|i| ids.add(id(i)));
        assert_eq!(ids.as_slice().len(), MOST_SHOWN);
    }

    #[test]
    fn a_shown_control_is_told_with_its_button() {
        let (x, y) = (source(0x3007), source(0x3004));
        let controls = manager_of(&[&x, &y, &x]);
        look_for(&[0x33, 0x11, 0x22]);
        let find = |name: u32| if name == 0x33 { ControlId::default() } else { id(name as u16 & 0xF) };
        // SAFETY: a copy of the engine's shape.
        let told = |shown: &[ControlId]| unsafe { told(controls.at(), shown, find) };
        assert_eq!(told(&[]), Offered::default());
        let both = told(&[id(1), id(2)]);
        assert_eq!((both.named[..4].to_vec(), both.buttons), (vec![0, 0x3007, 0x3004, 0], 1 << 7 | 1 << 4));
        // Not looked for: only its button is told.
        let other = told(&[id(3)]);
        assert_eq!((other.named, other.buttons), ([0; MOST_OFFERED], 1 << 7));
        // Of an older table of controls.
        assert_eq!(told(&[ControlId { generation: 1, ..id(1) }]).named, [0; MOST_OFFERED]);
    }
}
