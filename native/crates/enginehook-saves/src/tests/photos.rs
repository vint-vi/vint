use super::import::{blobs_of, ours, versioned};
use crate::photos;
use crate::title_rules::{TYPE_PHOTO, TYPE_STORY, made_up};

/// A photo save as the title lays it out: the picture's length at 0x188, the
/// picture from 0x18c in a buffer larger than it.
fn photo(name: &str, saved_at: u64, jpeg: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut body = vec![0u8; 0x18];
    body.extend_from_slice(&(jpeg.len() as u32 + 16).to_le_bytes());
    body.extend_from_slice(jpeg);
    body.extend_from_slice(&[0; 16]);
    body.extend_from_slice(b"{\"uid\":1}");
    made_up(name, TYPE_PHOTO, "Photo", saved_at, &body)
}

#[test]
fn photos_are_written_out_once_as_the_title_encoded_them() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, tree) = ours(tmp.path());
    let folder = tmp.path().join("photos");
    let jpeg = [0xff, 0xd8, 0xff, 0xe0, 1, 2, 3, 0xff, 0xd9];
    let (header, data) = photo("GA001_77", 1_798_798_830, &jpeg);
    assert_eq!(photos::picture(&data), Ok(&jpeg[..]));
    versioned(&tree, "GA001_77", 1, &header, &data, &[]);
    let (sh, sd) = made_up("SARC0000", TYPE_STORY, "Story", 5, &[0xff, 0xd8, 0xff, 0xd9]);
    versioned(&tree, "SARC0000", 1, &sh, &sd, &[]);

    assert_eq!(photos::bring_out(&tree, &folder).unwrap(), 1);
    assert_eq!(std::fs::read(folder.join("photo-20270101-102030.jpg")).unwrap(), jpeg);
    assert_eq!(photos::bring_out(&tree, &folder).unwrap(), 0, "once");
    // Deleted by the player in our folder: it does not come back.
    std::fs::remove_file(folder.join("photo-20270101-102030.jpg")).unwrap();
    assert_eq!(photos::bring_out(&tree, &folder).unwrap(), 0);
    // Another photo of the same second, and one without a picture.
    let (h2, d2) = photo("GA002_78", 1_798_798_830, &jpeg);
    versioned(&tree, "GA002_78", 1, &h2, &d2, &[]);
    let (h3, d3) = photo("GA003_79", 1_798_798_831, b"not a picture");
    versioned(&tree, "GA003_79", 1, &h3, &d3, &[]);
    assert_eq!(photos::picture(&d3), Err(photos::Refused::NotJpeg));
    assert_eq!(photos::picture(&d3[..0x18a]), Err(photos::Refused::Layout));
    assert_eq!(photos::bring_out(&tree, &folder).unwrap(), 1);
    assert!(folder.join("photo-20270101-102030.jpg").is_file());
    let files = std::fs::read_dir(&folder).unwrap().count();
    assert_eq!(files, 2, "the picture and the list");
    // The title's own saves are untouched.
    assert_eq!(blobs_of(&tree, "GA001_77"), (1, header, data));
}

#[test]
fn a_name_used_again_is_another_photo_and_the_first_list_form_is_still_read() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, tree) = ours(tmp.path());
    let folder = tmp.path().join("photos");
    let jpeg = [0xff, 0xd8, 0xff, 0xe0, 9, 0xff, 0xd9];
    let (header, data) = photo("GA400_5", 1_798_798_830, &jpeg);
    let dir = versioned(&tree, "GA400_5", 1, &header, &data, &[]);
    assert_eq!(photos::bring_out(&tree, &folder).unwrap(), 1);
    let list = std::fs::read_to_string(folder.join("exported.txt")).unwrap();
    let line = list.strip_prefix("GA400_5 v1 t1798798830 photo-20270101-102030.jpg 7 ").expect("the list says which file it became, and its size");
    assert!(line.len() == 33 && line.ends_with('\n') && line.trim_end().bytes().all(|b| b.is_ascii_hexdigit()), "and its hash: {line:?}");
    // The title deletes the container and later saves another photo under the same name.
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(photos::bring_out(&tree, &folder).unwrap(), 0);
    assert!(folder.join("photo-20270101-102030.jpg").is_file(), "a container that is gone takes no picture with it");
    let (header, data) = photo("GA400_5", 1_798_799_459, &jpeg);
    versioned(&tree, "GA400_5", 1, &header, &data, &[]);
    assert_eq!(photos::bring_out(&tree, &folder).unwrap(), 1, "the same name and version, another time: a new photo");
    assert_eq!(photos::bring_out(&tree, &folder).unwrap(), 0);

    // A list of the first form: container and version only.
    let (h2, d2) = photo("GA401_6", 1_798_799_460, &jpeg);
    versioned(&tree, "GA401_6", 1, &h2, &d2, &[]);
    let mut list = std::fs::read_to_string(folder.join("exported.txt")).unwrap();
    list.push_str("GA401_6 v1\n");
    std::fs::write(folder.join("exported.txt"), list).unwrap();
    assert_eq!(photos::bring_out(&tree, &folder).unwrap(), 0, "written before, by the first form of the list");
}

/// A bin for the tests: the file goes into `bin`, beside the photos folder.
fn bin_in(bin: &std::path::Path) -> impl Fn(&std::path::Path) -> Result<(), String> + '_ {
    move |path| {
        std::fs::create_dir_all(bin).map_err(|e| e.to_string())?;
        std::fs::rename(path, bin.join(path.file_name().unwrap())).map_err(|e| e.to_string())
    }
}

#[test]
fn a_photo_the_player_deletes_takes_only_its_own_unchanged_picture_to_the_bin() {
    use photos::Taken;
    let tmp = tempfile::tempdir().unwrap();
    let (_, tree) = ours(tmp.path());
    let (folder, bin) = (tmp.path().join("photos"), tmp.path().join("bin"));
    let jpeg = |n: u8| [0xff, 0xd8, 0xff, 0xe0, n, 0xff, 0xd9];
    // The two saves of one photo (the number 9, the kinds 0x400 and 0xc00), and another photo.
    assert_eq!((photos::container_name(9, 0x400), photos::container_name(9, 0xc00)), ("GA400_9".to_owned(), "GAc00_9".to_owned()));
    let saves = [("GA400_9", 1_798_798_830, 1), ("GAc00_9", 1_798_798_831, 2), ("GA400_10", 1_798_798_832, 3)];
    let mut kept = Vec::new();
    for (name, time, n) in saves {
        let (header, data) = photo(name, time, &jpeg(n));
        versioned(&tree, name, 1, &header, &data, &[]);
        kept.push((name, header, data));
    }
    assert_eq!(photos::bring_out(&tree, &folder).unwrap(), 3);
    let (first, second, other) = ("photo-20270101-102030.jpg", "photo-20270101-102031.jpg", "photo-20270101-102032.jpg");

    // One save of the pair: its file only, and the list no longer names it.
    assert_eq!(photos::take_away(&tree, &folder, "GA400_9", &bin_in(&bin)).unwrap(), Taken::Binned(first.to_owned()));
    assert_eq!(std::fs::read(bin.join(first)).unwrap(), jpeg(1));
    assert!(!folder.join(first).exists() && folder.join(second).is_file() && folder.join(other).is_file());
    assert_eq!(photos::take_away(&tree, &folder, "GA400_9", &bin_in(&bin)).unwrap(), Taken::Stays("no picture of it is here"), "once");
    assert_eq!(photos::bring_out(&tree, &folder).unwrap(), 0, "and it is not written out again");

    // A bin that refuses: the file and its line stay, and a later deletion finds them.
    let refuses = |_: &std::path::Path| Err("no room".to_owned());
    assert_eq!(photos::take_away(&tree, &folder, "GAc00_9", &refuses).unwrap(), Taken::Stays("the recycle bin did not take it"));
    assert!(folder.join(second).is_file());
    // A picture the player changed is theirs.
    std::fs::write(folder.join(second), [0xff, 0xd8, 0xff, 0xe0, 2, 2, 0xff, 0xd9]).unwrap();
    assert_eq!(photos::take_away(&tree, &folder, "GAc00_9", &bin_in(&bin)).unwrap(), Taken::Stays("the file was changed since it was written"));
    // So is one they renamed: nothing else takes its place.
    std::fs::rename(folder.join(other), folder.join("holiday.jpg")).unwrap();
    assert_eq!(photos::take_away(&tree, &folder, "GA400_10", &bin_in(&bin)).unwrap(), Taken::Stays("the file is no longer there under its name"));
    assert!(folder.join("holiday.jpg").is_file() && folder.join(second).is_file());
    assert_eq!(std::fs::read_dir(&bin).unwrap().count(), 1);
    // The title's saves are as they were.
    for (name, header, data) in kept {
        assert_eq!(blobs_of(&tree, name), (1, header, data));
    }
}

#[test]
fn only_the_line_of_the_save_that_is_there_now_is_followed() {
    use photos::Taken;
    let tmp = tempfile::tempdir().unwrap();
    let (_, tree) = ours(tmp.path());
    let (folder, bin) = (tmp.path().join("photos"), tmp.path().join("bin"));
    let jpeg = [0xff, 0xd8, 0xff, 0xe0, 7, 0xff, 0xd9];
    let (header, data) = photo("GA400_5", 1_798_798_830, &jpeg);
    let dir = versioned(&tree, "GA400_5", 1, &header, &data, &[]);
    assert_eq!(photos::bring_out(&tree, &folder).unwrap(), 1);
    let old = folder.join("photo-20270101-102030.jpg");

    // The container is gone (the game dropped it, a restore, a new game): no line is followed.
    std::fs::remove_dir_all(&dir).unwrap();
    let stays = photos::take_away(&tree, &folder, "GA400_5", &bin_in(&bin)).unwrap();
    assert!(matches!(stays, Taken::Stays(_)) && old.is_file(), "{stays:?}");
    // The name comes again with a new photo, deleted before the photo thread wrote it out: the
    // older picture of that name is not its file, and the new one is never made.
    let (header, data) = photo("GA400_5", 1_798_799_459, &jpeg);
    versioned(&tree, "GA400_5", 1, &header, &data, &[]);
    assert_eq!(photos::take_away(&tree, &folder, "GA400_5", &bin_in(&bin)).unwrap(), Taken::NeverWritten);
    assert_eq!(photos::bring_out(&tree, &folder).unwrap(), 0);
    assert!(old.is_file() && !bin.exists());

    // Lines of the earlier forms name no size and hash: their pictures stay.
    for (name, line) in [("GA401_6", "GA401_6 v1 t1798799460 photo-20270101-103100.jpg\n"), ("GA402_7", "GA402_7 v1\n")] {
        let (header, data) = photo(name, 1_798_799_460, &jpeg);
        versioned(&tree, name, 1, &header, &data, &[]);
        let mut list = std::fs::read_to_string(folder.join("exported.txt")).unwrap();
        list.push_str(line);
        std::fs::write(folder.join("exported.txt"), list).unwrap();
    }
    std::fs::write(folder.join("photo-20270101-103100.jpg"), jpeg).unwrap();
    for name in ["GA401_6", "GA402_7"] {
        let stays = photos::take_away(&tree, &folder, name, &bin_in(&bin)).unwrap();
        assert!(matches!(stays, Taken::Stays(_)), "{name}: {stays:?}");
    }
    assert!(folder.join("photo-20270101-103100.jpg").is_file() && !bin.exists());
    // A line that names a file elsewhere is not one of ours.
    let (header, data) = photo("GA403_8", 1_798_799_461, &jpeg);
    versioned(&tree, "GA403_8", 1, &header, &data, &[]);
    let mut list = std::fs::read_to_string(folder.join("exported.txt")).unwrap();
    list.push_str("GA403_8 v1 t1798799461 ..\\elsewhere.jpg 7 00\n");
    std::fs::write(folder.join("exported.txt"), list).unwrap();
    assert_eq!(photos::take_away(&tree, &folder, "GA403_8", &bin_in(&bin)).unwrap(), Taken::Stays("the list's line is not one of ours"));
}

/// The real bin of this user: run by hand, it leaves one small file in it.
#[cfg(windows)]
#[test]
#[ignore = "puts a file in the user's recycle bin"]
fn the_recycle_bin_takes_a_file_without_a_window() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("photo-test.jpg");
    std::fs::write(&file, [0xff, 0xd8, 0xff, 0xd9]).unwrap();
    assert_eq!(photos::recycle(&file), Ok(()));
    assert!(!file.exists());
    assert!(photos::recycle(&tmp.path().join("absent.jpg")).is_err(), "nothing to move is a refusal");
}
