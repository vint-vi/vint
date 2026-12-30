//! The measuring build's arena census (`arena_census.rs`): its sums.

use enginehook_d3d12::descriptor::arena::Region;
use enginehook_d3d12::descriptor::arena_census::{Kind, Note};

use super::arena_census::{Blocks, Pools, Row, WIDE, covered, hash, render, repeat_rows, used, view_rows};

fn note(kind: Kind, offset: u32, bytes: u32) -> Note {
    Note { kind, offset, bytes }
}

fn row(row: &str, place: &'static str, views: u64, bytes: u64, distinct: u64) -> Row {
    Row { row: row.to_owned(), place, views, bytes, distinct }
}

fn place(offset: u32) -> &'static str {
    if offset < 0x1000 { "r3" } else { "pool1" }
}

#[test]
fn a_pool_gives_out_from_both_ends() {
    assert_eq!(used(0x1000 << 32, 0x1000), 0);
    assert_eq!(used(0xC00 << 32 | 0x200, 0x1000), 0x600);
    // Before the title sets its cursors, and cursors that crossed.
    assert_eq!(used(0, 0), 0);
    assert_eq!(used(0x100 << 32 | 0xF80, 0x1000), 0x1000);
}

#[test]
fn a_place_is_a_pool_buffer_or_the_rest_of_its_region() {
    let mut pools = Pools::default();
    pools.sizes[1] = 0x100;
    pools.starts[1] = [0x5000, 0x5100, 0];
    assert_eq!(pools.place(0x5180, Some(Region::R5)), "pool1");
    assert_eq!(pools.place(0x5200, Some(Region::R5)), "r5-rest");
    // An unused turn is no buffer at address 0.
    assert_eq!(pools.place(0x10, Some(Region::R3)), "r3");
    assert_eq!(pools.place(0x10, Some(Region::Card)), "constants-pool");
    assert_eq!(pools.place(0x10, None), "unknown");
}

#[test]
fn overlapping_views_cover_their_bytes_once() {
    assert_eq!(covered(vec![(0x100, 0x100), (0, 0x100), (0x180, 0x100), (0x190, 0x10)]), 0x280);
    assert_eq!(covered(Vec::new()), 0);
}

#[test]
fn views_are_summed_by_kind_and_place_and_the_whole_arena_apart() {
    let frame = [
        note(Kind::Constants, 0, 256),
        note(Kind::Constants, 0, 256),
        note(Kind::List, 0x2000, 64),
        note(Kind::List, 0, WIDE),
    ];
    assert_eq!(
        view_rows(&frame, place),
        [row("constants", "r3", 2, 512, 256), row("list", "pool1", 1, 64, 64), row("wide", "r3", 1, u64::from(WIDE), u64::from(WIDE))]
    );
}

#[test]
fn a_block_is_kept_written_again_or_new() {
    let c = Kind::Constants;
    let before: Blocks = [((c, 0, 256), 1), ((c, 256, 256), 2), ((c, 512, 256), 3)].into();
    let now: Blocks = [
        ((c, 0, 256), 1),      // same place, same bytes
        ((c, 256, 256), 3),    // the bytes another block had
        ((c, 0x1000, 256), 3), // the same bytes twice in this frame
        ((c, 0x1100, 512), 3), // another size is another block
    ]
    .into();
    let rows = repeat_rows(&before, &now, |_| "r3");
    assert_eq!(
        rows,
        [
            row("constants-again", "r3", 2, 512, 512),
            row("constants-kept", "r3", 1, 256, 256),
            row("constants-new", "r3", 1, 512, 512),
            row("constants-twin", "r3", 1, 256, 256),
        ]
    );
    assert_eq!(render(7, 1, &rows[1..2]), "7\t1\tconstants-kept\tr3\t1\t256\t256\n");
}

#[test]
fn a_hash_sees_the_order_of_its_words() {
    assert_ne!(hash([1, 2].into_iter()), hash([2, 1].into_iter()));
    assert_ne!(hash([0].into_iter()), hash([0, 0].into_iter()));
}
