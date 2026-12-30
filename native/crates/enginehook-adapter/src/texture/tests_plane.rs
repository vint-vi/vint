//! The Bink planes: the caller-stated plane decode, its refusals, and the
//! ready call's read of the player.

use enginehook_contract::plan::Purpose;

use super::decode::{Content, decode};
use super::plane::{READY_SET, ReadyFacts, ready_planes};
use super::record::{Record, Request, TAG_TEXTURE, WindowRole};

/// The live plane: R8 3840x2160, 2D, one mip, bind 0x108, class 1, selector 0.
fn luma() -> Record {
    Record {
        bind: 0x108,
        flags: TAG_TEXTURE << 7 | 1 << 3,
        width: 3840,
        height: 2160,
        depth_or_array: 1,
        kind: 1,
        format: 61,
        mips: 1,
        ..Default::default()
    }
}

fn stated() -> Request {
    Request { window: 0x1b3_cf66_0000, window_len: 3840 * 2160, window_role: WindowRole::PlaneMemory, ..Default::default() }
}

#[test]
fn a_stated_plane_is_a_gpu_texture_with_a_persistent_cpu_plane() {
    let d = decode(&luma(), Some(&stated())).expect("a plane");
    assert_eq!(d.plan.purpose, Purpose::Upload { persistent_map: true });
    assert_eq!(d.content, Content::None, "the engine's console memory is not read");
    let chroma = Record { width: 1920, height: 1080, ..luma() };
    assert!(decode(&chroma, Some(&stated())).is_ok());
    // Unstated, the same request is engine memory the CPU writes: a named stop.
    let unstated = Request { window_role: WindowRole::Content, ..stated() };
    assert_eq!(decode(&luma(), Some(&unstated)).unwrap_err().name(), "texture-cpu-write-engine-memory-unported");
    // Every other shape under the statement is refused by name.
    for other in [
        Record { mips: 2, ..luma() },
        Record { depth_or_array: 2, ..luma() },
        Record { bind: 0x128, ..luma() },
        Record { flags: TAG_TEXTURE << 7, ..luma() },
        Record { kind: 2, ..luma() },
    ] {
        assert_eq!(decode(&other, Some(&stated())).unwrap_err().name(), "texture-plane-shape", "{other:?}");
    }
    assert_eq!(decode(&luma(), Some(&Request { src: 0x1000, ..stated() })).unwrap_err().name(), "texture-plane-shape");
    // An empty engine memory handle gives a null window: the same plane.
    let empty = decode(&luma(), Some(&Request { window: 0, window_len: 0, ..stated() })).expect("a plane");
    assert_eq!((empty.plan, empty.content), (d.plan, Content::None));
}

const FACTS: ReadyFacts = ReadyFacts {
    busy: 0x198,
    state: 0x1c4,
    ready_state: 9,
    sets: 0x58,
    frame: 0x6c,
    present: 0x78,
    set_stride: 0x50,
    plane_stride: 0x10,
    records: 0x160,
    planes: 5,
    handle: 0x50,
};

#[test]
fn the_ready_call_reads_the_present_planes_of_the_decoded_set() {
    let records: Vec<usize> = (0..10).map(|i| 0x1000 + i).collect();
    let mut player = vec![0u8; 0x200];
    let put = |p: &mut Vec<u8>, off: usize, v: &[u8]| p[off..off + v.len()].copy_from_slice(v);
    put(&mut player, 0x1c4, &[9]);
    put(&mut player, 0x58, &2i32.to_le_bytes());
    put(&mut player, 0x6c, &1i32.to_le_bytes());
    put(&mut player, 0x160, &(records.as_ptr() as usize).to_le_bytes());
    // Set 1: Y, cR, cB present; A and H absent.
    for plane in 0..3 {
        put(&mut player, 0x78 + 0x50 + plane * 0x10, &1u32.to_le_bytes());
    }
    // SAFETY: a test player covering every offset.
    put(&mut player, 0x50, &0xB1u64.to_le_bytes());
    // SAFETY: a local player buffer covering every offset the facts name.
    let ready = unsafe { ready_planes(player.as_ptr(), &FACTS) }.unwrap().expect("a ready set");
    assert_eq!((ready.set, ready.handle), (1, 0xB1));
    assert_eq!(ready.planes, [(true, 0x1005), (true, 0x1006), (true, 0x1007), (false, 0), (false, 0)]);
    // The engine's predicate: busy or another state is no frame.
    put(&mut player, 0x198, &[1]);
    // SAFETY: the same player buffer.
    assert_eq!(unsafe { ready_planes(player.as_ptr(), &FACTS) }.unwrap(), None);
    put(&mut player, 0x198, &[0]);
    // A set index outside the sets is a named stop.
    put(&mut player, 0x6c, &2i32.to_le_bytes());
    // SAFETY: the same player buffer.
    assert_eq!(unsafe { ready_planes(player.as_ptr(), &FACTS) }.unwrap_err(), READY_SET);
}

/// The engine's 4K render target (live: format 29, bind 0x28, class 0, arm
/// Placed, memory the same function just allocated): unstated it is a target
/// with content; stated by its row it is backing only.
#[test]
fn a_target_on_fresh_memory_is_backing_only_when_its_caller_says_so() {
    let target = Record { bind: 0x28, flags: TAG_TEXTURE << 7 | 1, format: 29, ..luma() };
    let request = Request { window: 0x2c5_d914_0000, window_len: 3840 * 2160 * 4, ..Default::default() };
    assert_eq!(decode(&target, Some(&request)).unwrap_err().name(), "texture-target-with-content");
    let stated = Request { window_role: WindowRole::Backing, ..request };
    let d = decode(&target, Some(&stated)).expect("backing only");
    assert_eq!(d.content, Content::None);
    assert_eq!(d.plan.purpose, Purpose::GpuOnly);
    assert!(d.plan.flags.render_target);
}

#[test]
fn the_gate_books_each_ready_and_names_the_distance_to_the_previous_one() {
    use super::plane_gate::{GATE_SETS, MAX_SETS, note_ready, newest_copy, readies_since};
    let h = 0xD00D_0001;
    assert_eq!(newest_copy(h), 0, "no copy, no wait");
    note_ready(h, 0, 10, 0).unwrap();
    note_ready(h, 1, 12, 0).unwrap();
    assert_eq!(newest_copy(h), 12);
    assert_eq!(readies_since(h, 0), Some(1));
    assert_eq!(readies_since(h, 2), None);
    note_ready(h, 0, 14, 0).unwrap();
    assert_eq!(readies_since(h, 0), Some(0));
    assert_eq!(readies_since(h, 1), Some(1));
    assert_eq!(newest_copy(h), 14);
    assert_eq!(note_ready(h, MAX_SETS, 15, 0).unwrap_err(), GATE_SETS);
}

#[test]
fn a_ninth_player_with_copies_in_flight_gets_its_own_entry() {
    use super::plane_gate::{newest_copy, note_ready};
    let first = 0xD00D_1000u64;
    for i in 0..12 {
        note_ready(first + i, 0, 100 + i, 0).unwrap();
    }
    for i in 0..12 {
        assert_eq!(newest_copy(first + i), 100 + i, "no player lost its copy value");
    }
}

#[test]
fn a_set_with_no_decode_since_its_copy_is_not_copied_again() {
    use super::plane_gate::{GATE_SETS, MAX_SETS, note_decode, note_ready, set_changed};
    let h = 0xD00D_0002;
    assert!(set_changed(h, 0).unwrap(), "never copied: copy");
    note_decode(h, 0);
    assert!(set_changed(h, 0).unwrap());
    note_ready(h, 0, 20, 0).unwrap();
    assert!(!set_changed(h, 0).unwrap(), "re-ready with no decode: same bytes");
    note_ready(h, 0, 0, 0).unwrap();
    assert!(!set_changed(h, 0).unwrap(), "an unchanged ready keeps the copy mark");
    assert!(set_changed(h, 1).unwrap(), "another set never copied");
    note_decode(h, 0);
    assert!(set_changed(h, 0).unwrap(), "a decode may have written the set");
    assert_eq!(set_changed(h, MAX_SETS).unwrap_err(), GATE_SETS);
}

/// A movie on the cutscene clock (the title cards): two sets in turn, one
/// decode per new frame, ready marks in between. Every decoded frame is
/// copied once, long after each set had its first copy.
#[test]
fn every_decoded_frame_of_a_two_set_movie_is_copied_once() {
    use super::plane_gate::{note_decode, note_ready, set_changed};
    let h = 0xD00D_0003;
    let mut copies = 0;
    for frame in 0..127u64 {
        note_decode(h, frame);
        let set = (frame % 2) as usize;
        for _ in 0..3 {
            let copy = set_changed(h, set).unwrap();
            copies += u64::from(copy);
            note_ready(h, set, if copy { 1 + frame } else { 0 }, frame).unwrap();
        }
    }
    assert_eq!(copies, 127);
}
