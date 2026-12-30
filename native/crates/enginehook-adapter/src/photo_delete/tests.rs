//! The rows, and who asked, over a made-up TLS block.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::sitetable::{ImageIdentity, SiteTable};

use super::install::{callers, decode, install_table};
use super::*;

const ROWS: &str = include_str!("../../sites/photo-delete.toml");
const WHO: &str = include_str!("../../sites/photo-delete-callers.toml");

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

#[test]
fn the_rows_are_the_two_calls_that_queue_the_request() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let rows: Vec<_> = table.sites.iter().map(|row| decode(row).unwrap()).map(|row| (row.name.to_owned(), row.rva, row.target)).collect();
    assert_eq!(rows, [("first_save".to_owned(), 0x28c_0de2, 0x289_5d00), ("second_save".to_owned(), 0x28c_0e15, 0x289_5d00)]);
    let who = callers(WHO).unwrap();
    assert_eq!((who.entries, who.depth, who.beyond, who.limit), (0xb30, 0xf30, 0xf34, 128));
    assert_eq!(who.player[0], Frame { script: 0x08d1_7348, function: 0x25_6870 });
}

#[test]
fn other_bytes_another_image_and_other_rows_are_refused() {
    let name = |refused: Result<(), Refusal>| refused.unwrap_err().name();
    let table = table();
    let other = ImageIdentity { blake3: "0".repeat(64), ..table.image.clone() };
    assert_eq!(name(install_table(&table, WHO, 0, &other)), "photo-delete-image-mismatch");
    let mut one = SiteTable::parse(ROWS).unwrap();
    one.sites.pop();
    assert_eq!(name(install_table(&one, WHO, 0, &table.image)), "photo-delete-site-row");
    let mut turned = SiteTable::parse(ROWS).unwrap();
    turned.sites.swap(0, 1);
    assert_eq!(name(install_table(&turned, WHO, 0, &table.image)), "photo-delete-site-row");
    let mut moved = SiteTable::parse(ROWS).unwrap();
    moved.sites[1].rva = moved.sites[1].rva.map(|rva| rva + 1);
    assert_eq!(decode(&moved.sites[1]).err().map(|r| r.name()), Some("photo-delete-site-row"), "a call of another function");
    // A list of callers that is not whole, before anything is written.
    let two = WHO.rsplit_once("[[frame]]").unwrap().0;
    assert_eq!(callers(two).err().map(|r| r.name()), Some("photo-delete-callers"));
    assert_eq!(callers(&WHO.replace("limit = 128", "limit = 200")).err().map(|r| r.name()), Some("photo-delete-callers"));
    assert_eq!(callers(&format!("{WHO}\nmore = 1\n")).err().map(|r| r.name()), Some("photo-delete-callers"));
}

/// A title TLS block in host memory, with these script calls, the outermost first.
fn block(who: &Callers, calls: &[Frame], beyond: i32) -> Vec<u64> {
    let mut block = vec![0u64; (who.beyond + 8) / 8 + 1];
    let bytes = block.as_mut_ptr().cast::<u8>();
    for (at, call) in calls.iter().enumerate() {
        // SAFETY: inside the block, as the checks of `callers` say.
        unsafe {
            bytes.add(who.entries + 8 * at).cast::<u32>().write(call.script);
            bytes.add(who.entries + 8 * at + 4).cast::<u32>().write(call.function);
        }
    }
    // SAFETY: as above.
    unsafe {
        bytes.add(who.depth).cast::<i32>().write(calls.len() as i32);
        bytes.add(who.beyond).cast::<i32>().write(beyond);
    }
    block
}

#[test]
fn only_the_gallery_s_own_calls_are_the_player() {
    let who = callers(WHO).unwrap();
    let [delete, remove, confirm] = who.player;
    let outer = Frame { script: 0x1111_1111, function: 0x10 };
    let ask = |calls: &[Frame], beyond: i32| {
        let block = block(&who, calls, beyond);
        // SAFETY: a block laid out as the title's.
        unsafe { asked(block.as_ptr() as usize, &who) }.0
    };
    assert_eq!(ask(&[outer, outer, confirm, remove, delete], 0), Asked::Player);
    assert_eq!(ask(&[confirm, remove, delete], 0), Asked::Player, "nothing outside them is needed");
    // The camera making room: the same command from another function.
    let camera = Frame { script: delete.script, function: 0x28_28bf };
    assert_eq!(ask(&[outer, outer, outer, camera], 0), Asked::Other);
    // The gallery's delete reached by another way than the confirmation.
    assert_eq!(ask(&[outer, outer, remove, delete], 0), Asked::Other);
    assert_eq!(ask(&[outer, confirm, outer, delete], 0), Asked::Other);
    // The same offsets in another program.
    let twin = Frame { script: 0x2222_2222, ..remove };
    assert_eq!(ask(&[outer, confirm, twin, delete], 0), Asked::Other);
    assert_eq!(ask(&[remove, delete], 0), Asked::Short);
    assert_eq!(ask(&[], 0), Asked::Short);
    assert_eq!(ask(&[outer, confirm, remove, delete], 1), Asked::TooDeep, "the innermost calls are not all in the list");
    // A count out of the list is not followed.
    let mut wild = block(&who, &[confirm, remove, delete], 0);
    // SAFETY: inside the block.
    unsafe { wild.as_mut_ptr().cast::<u8>().add(who.depth).cast::<i32>().write(129) };
    // SAFETY: a block laid out as the title's.
    assert_eq!(unsafe { asked(wild.as_ptr() as usize, &who) }.0, Asked::Short);
    // SAFETY: no block.
    assert_eq!(unsafe { asked(0, &who) }.0, Asked::NoTitleThread);
}
