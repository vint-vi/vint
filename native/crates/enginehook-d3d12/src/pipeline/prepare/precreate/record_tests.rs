//! What the list's thread gives to the logs. No device.

use std::sync::{Arc, Mutex};

use super::*;
use crate::pipeline::stage::stage_key::host_key;
use windows::Win32::Graphics::Direct3D12::D3D12_PIPELINE_STATE_FLAG_NONE;

type Given = Arc<Mutex<Vec<(Id, Vec<u8>)>>>;

fn compute(n: u8) -> Record {
    Record::Compute(Compute { name: u128::from(n), root: 9, cs: [n; 32], node_mask: 0, flags: D3D12_PIPELINE_STATE_FLAG_NONE })
}

/// [`compute`] as a create sends it: on this host's stage key.
fn created(n: u8) -> Record {
    list::rekey(&compute(n), |key| Some(host_key(key))).unwrap()
}

fn started(seen: Seen) -> (Recorder, Given) {
    let given = Given::default();
    let to = Arc::clone(&given);
    (Recorder::start(seen, move |id, bytes| to.lock().unwrap().push((id, bytes)), |_, _| {}).unwrap(), given)
}

fn given(of: &Given) -> Vec<(Id, Vec<u8>)> {
    of.lock().unwrap().clone()
}

#[test]
fn a_new_pipeline_is_given_on_once_under_its_source() {
    let (recorder, log) = started([(created(1).id(), Some(compute(1).id().key()))].into_iter().collect());
    let root = Record::Root(Root { key: 9, node_mask: 0, blob: vec![4] });
    for _ in 0..3 {
        send_to(&recorder, root.clone(), false);
        send_to(&recorder, created(1), true);
        send_to(&recorder, created(2), false);
    }
    recorder.flush();
    // The host's stage key is not in what is kept, nor in its name.
    assert_eq!(given(&log), [(Id::Root(9), list::encode(&root)), (compute(2).id(), list::encode(&compute(2)))]);
}

#[test]
fn a_variant_a_draw_asked_for_is_told_by_its_recipe() {
    let told = Arc::new(Mutex::new(Vec::new()));
    let to = Arc::clone(&told);
    let seen = [(created(1).id(), Some(compute(1).id().key()))].into_iter().collect();
    let recorder = Recorder::start(seen, |_, _| {}, move |recipe, form| to.lock().unwrap().push((recipe, form))).unwrap();
    let own = |n| created(n).id().key();
    assert_ne!(own(1), compute(1).id().key());
    send_to(&recorder, created(2), true);
    recorder.used(own(1), Form::Masked);
    recorder.used(own(2), Form::Limited);
    recorder.used(own(3), Form::Limited);
    recorder.flush();
    let recipe = |n| compute(n).id().key();
    assert_eq!(*told.lock().unwrap(), [(recipe(1), Form::Masked), (recipe(2), Form::Limited)], "3 is not listed");
}

#[test]
fn a_stage_without_a_source_is_not_listed() {
    let (recorder, log) = started(Seen::default());
    send_to(&recorder, Record::Compute(Compute { name: 1, root: 9, cs: [0xEE; 32], node_mask: 0, flags: D3D12_PIPELINE_STATE_FLAG_NONE }), true);
    recorder.flush();
    assert_eq!(given(&log), []);
}
