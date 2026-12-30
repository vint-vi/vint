//! The programs of the screen effects: kept, settled and prepared alone.

use super::*;

const DOF: Effects = Effects { depth_of_field: true, ..Effects::NONE };

/// A container without a program: the translator's refusal is stored under its
/// key as a stage would be. `n` makes it one no other test has.
fn container(n: u8) -> Vec<u8> {
    let mut bytes = b"DXBC".to_vec();
    bytes.extend_from_slice(&[n; 16]);
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(&32u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes
}

fn unwatched() -> Watch<'static> {
    Watch { cancel: &NEVER, progress: &|_, _, _| {} }
}

#[test]
fn the_kept_programs_read_back_and_a_damaged_file_is_none() {
    let programs = vec![
        EffectProgram { strips: DOF, container: container(1) },
        EffectProgram { strips: Effects::ALL, container: vec![7] },
    ];
    let bytes = encode(&programs);
    assert_eq!(decode(&bytes), Some(programs));
    assert_eq!(decode(&encode(&[])), Some(Vec::new()));
    assert!(decode(&bytes[..bytes.len() - 1]).is_none() && decode(&[bytes, vec![0]].concat()).is_none());
}

#[test]
fn a_changed_effect_prepares_its_own_programs_only_and_the_whole_forms_stay() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let store = disk::open_shaders(root).unwrap();
    let (theirs, other) = (container(0xE1), container(0xE2));
    let programs = [EffectProgram { strips: DOF, container: theirs.clone() }, EffectProgram { strips: Effects { vignette: true, ..Effects::NONE }, container: other.clone() }];
    let forced = |bytes: &[u8]| stage_key::stage_key(bytes, forms::FORCED);
    let holds = |key: &StageKey| store.holds(key);

    // The container pass, before anything is settled.
    let whole = [stage_key::stage_key(&theirs, PixelForm::PLAIN), stage_key::stage_key(&other, PixelForm::PLAIN)];
    let items = [Some(theirs.clone()), Some(other.clone())];
    precompile_into(&store, "title", &items, |i| i.as_ref().map_or(0, Vec::len), |i| i.as_deref().map(Cow::Borrowed), 1).unwrap();
    assert!(whole.iter().all(holds));

    let contents: Vec<_> = programs.iter().map(|p| (*blake3::hash(&p.container).as_bytes(), p.strips)).collect();
    assert!(stage_key::leave_out(DOF, &contents));
    let (now, now_forced) = (stage_key::stage_key(&theirs, PixelForm::PLAIN), forced(&theirs));
    assert!(now != whole[0] && stage_key::stage_key(&other, PixelForm::PLAIN) == whole[1]);
    assert_eq!(pending(root, &store, &programs), HashSet::from([now]), "the program whose effect is off, nothing else");

    // The changed program in the default form and in a listed one.
    build(&store, HashSet::from([now, now_forced]), &programs, 1, unwatched()).unwrap();
    assert!(holds(&now) && holds(&now_forced) && holds(&whole[0]), "the whole form stays for the way back");
    assert!(pending(root, &store, &programs).is_empty());
}

#[test]
fn a_title_without_such_programs_answers_none_and_a_stopped_search_keeps_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let store = disk::open_shaders(dir.path()).unwrap();
    let items = [Some(container(3)), None];
    fn unpack(i: &Option<Vec<u8>>) -> Option<Cow<'_, [u8]>> {
        i.as_deref().map(Cow::Borrowed)
    }
    assert_eq!(find(&store, &items, |_| 0, &unpack, 1, unwatched()).unwrap(), []);
    let stopped = std::sync::atomic::AtomicBool::new(true);
    let refusal = find(&store, &items, |_| 0, &unpack, 1, Watch { cancel: &stopped, progress: &|_, _, _| {} }).unwrap_err();
    assert!(matches!(refusal, Error::Unsupported { shape: PRECOMPILE_CANCELLED, .. }));
}
