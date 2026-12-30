//! Raises of one slot that overtake each other (`residency`, "Raises that
//! overtake each other"), on the software adapter with a disk that lands when
//! the test says: what the view goes on, and what lives until when. Nothing here
//! could end if a view waited for the disk: the same thread lands it afterwards.

use enginehook_d3d12::texture::Resident;
use enginehook_d3d12::texture::residency::{Side, copy_mips};

use super::*;
use crate::dstorage::textures::finalise::{View, close};
use crate::dstorage::textures::residency::{publish_new, showable};
use crate::dstorage::textures::slot_view::{NOT_RESIDENT, write};

const ALL: u16 = MIPS as u16;

/// A slot at state 1 (levels 2 on) and the whole texture its levels are read from.
struct Slot {
    e: Engine,
    record: Record,
    whole: Current,
    now: Current,
}

impl Slot {
    fn new() -> Self {
        let mut e = Engine::new();
        let (record, whole) = e.lowered(0, 1);
        let made = e.shrink()[0].1;
        e.copies_done();
        assert_eq!(e.exchange(), Ok(1));
        assert_eq!(deferred(), [whole.raw]);
        Self { e, record, whole, now: Current { raw: made.raw, key: made.key, top: 2 } }
    }

    fn rec(&mut self) -> *mut u8 {
        self.record.words.as_mut_ptr().cast()
    }

    /// The block of a raise to the levels from `top` on: the ones the slot has are
    /// copied, the others read. Answers the job entry's second word.
    fn raise(&mut self, from: Option<Current>, top: u32) -> u64 {
        let keep = from.map_or(MIPS, |from| from.top);
        let rec = self.rec();
        let owner = self.e.owner();
        let (key, raw) = book_chain(owner, &plan(), top).unwrap();
        // SAFETY: the slot's record.
        let word = unsafe { publish_new(owner, rec, from, (key, raw, top), keep, MIPS) }.unwrap();
        let new = Current { raw, key, top };
        owner
            .book()
            .with_copied(self.whole.key, key, |source, dest| {
                let (HostResource::Texture(s), HostResource::Texture(d)) = (source, dest) else { panic!("textures") };
                let count = keep - top;
                let value = copy_mips(owner.backend().uploader(), Side { host: s, top: 0 }, Side { host: d, top }, top, count).unwrap();
                d.resident().mark(Resident::mask(top, count), Proof::upload(value));
                Ok::<_, Refusal>(std::num::NonZeroU64::new(value))
            })
            .unwrap()
            .unwrap();
        self.now = new;
        word
    }

    /// The end of a raise whose finalise names the levels from `mip` on.
    fn close(&mut self, view: View, word: u64) -> Result<(), &'static str> {
        let rec = self.rec();
        // SAFETY: the slot's record and view; one thread.
        unsafe { close(self.e.owner(), replace, rec, view, word) }.map_err(|why| why.name())
    }

    /// The flush's view, or any other.
    fn view(&mut self, mip: u32) -> Result<(), Refusal> {
        let rec = self.rec();
        // SAFETY: as in `close`.
        unsafe { write(self.e.owner(), rec, mip) }
    }

    /// The texture a view of the levels from `mip` on goes on.
    fn shown(&self, mip: u32) -> Option<Current> {
        showable(self.e.owner(), self.now, ALL, mip).unwrap()
    }

    /// The levels of `now` are those of the whole texture, and nothing but `now`
    /// lives once the engine let the others go.
    fn ends(self, gone: &[Current]) {
        let Slot { e, whole, now, .. } = self;
        e.copies_done();
        assert_eq!(e.read(now.raw, now.top, now.top), e.read(whole.raw, 0, now.top));
        for texture in gone.iter().chain([&whole]) {
            e.release(texture.raw);
        }
        e.owner().book().bound_retained(0).unwrap();
        assert_eq!(e.alive(), 1, "the slot's texture only");
        e.release(now.raw);
        e.owner().book().bound_retained(0).unwrap();
    }
}

/// `1 -> 2` ended on the card, `2 -> 3` waits for the disk: the first one's
/// finalise shows its own texture and lets the oldest go.
#[test]
fn a_finalise_shows_its_levels_while_the_next_raise_loads() {
    let mut s = Slot::new();
    let old = s.now;
    let first = s.raise(Some(old), 1);
    let middle = s.now;
    s.e.copies_done();
    assert_eq!(s.shown(1), Some(middle));
    let landing = Landing::into(&s.e, middle);
    let second = s.raise(Some(middle), 0);
    let new = s.now;
    assert_eq!(named(&s.record), new.raw, "the record names the newest");
    assert_eq!((s.shown(1), s.shown(0)), (Some(middle), None));
    s.close(View::Write(1), first).unwrap();
    assert_eq!(deferred(), [old.raw]);
    // A lowering flushed now names levels the same texture has.
    s.view(2).unwrap();
    assert_eq!(s.shown(2), Some(middle));
    assert_eq!(s.view(0), Err(NOT_RESIDENT), "no view names a level that is not there");
    landing.lands();
    s.e.copies_done();
    assert_eq!(s.shown(0), Some(new));
    s.close(View::Write(0), second).unwrap();
    assert_eq!(deferred(), [middle.raw]);
    s.ends(&[old, middle]);
}

/// Neither raise landed: a lowering is shown on the texture before both, which
/// goes only once no view can be written on it any more.
#[test]
fn a_lowering_is_shown_on_the_texture_before_two_raises() {
    let mut s = Slot::new();
    let old = s.now;
    let landing = Landing::into(&s.e, old);
    let first = s.raise(Some(old), 1);
    let middle = s.now;
    let second = s.raise(Some(middle), 0);
    s.view(2).unwrap();
    assert_eq!((s.shown(2), s.shown(1)), (Some(old), None));
    landing.lands();
    s.e.copies_done();
    s.close(View::Write(1), first).unwrap();
    s.close(View::Write(0), second).unwrap();
    assert_eq!(deferred(), [old.raw, middle.raw]);
    s.ends(&[old, middle]);
}

/// Emptied and asked again before the raise before it ended: what the record
/// names is on its way, and the view stays the null descriptor.
#[test]
fn a_finalise_after_an_eviction_and_a_new_ask_leaves_the_null_view() {
    let mut s = Slot::new();
    let old = s.now;
    let first = s.raise(Some(old), 1);
    let middle = s.now;
    s.e.copies_done();
    let slot = (&raw mut s.e.slots[0]).cast::<u8>();
    // SAFETY: the slot and its record; one thread.
    unsafe { evict(s.e.owner(), replace, slot) }.unwrap();
    assert_eq!((named(&s.record), deferred()), (0, vec![middle.raw]));
    let landing = Landing::into(&s.e, s.whole);
    let again = s.raise(None, 2);
    assert_eq!(again, 0, "it replaced nothing");
    assert_eq!(s.close(View::Write(1), 0), Err("texture-residency-not-resident"));
    s.close(View::LastIfHeld, first).unwrap();
    assert_eq!(deferred(), [old.raw]);
    assert_eq!(s.shown(MIPS - 1), None);
    landing.lands();
    s.e.copies_done();
    s.close(View::Write(2), again).unwrap();
    assert_eq!(deferred(), [] as [usize; 0]);
    s.ends(&[old, middle]);
}

/// The disk lands on another thread while the title writes views: each one finds
/// its levels, first on the older texture and then, for good, on the newer.
#[test]
fn views_written_while_the_load_lands_always_find_their_levels() {
    let mut s = Slot::new();
    let old = s.now;
    let landing = Landing::into(&s.e, old);
    let word = s.raise(Some(old), 0);
    let new = s.now;
    s.view(2).unwrap();
    assert_eq!(s.shown(2), Some(old));
    let disk = landing.0.clone();
    let lands = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(5));
        // SAFETY: a live fence, signalled once.
        unsafe { disk.Signal(1) }.unwrap();
    });
    let start = std::time::Instant::now();
    let mut newer = false;
    while s.shown(0).is_none() {
        s.view(2).unwrap();
        let shown = s.shown(2).unwrap();
        assert!(shown == new || (shown == old && !newer), "it does not go back");
        newer |= shown == new;
        assert!(start.elapsed().as_secs() < 5, "whoever asks sends the held copies");
    }
    lands.join().unwrap();
    s.close(View::Write(0), word).unwrap();
    assert_eq!(deferred(), [old.raw]);
    s.ends(&[old]);
}
