//! The walk's order from what the store's index knows, and its times.

use windows::Win32::Graphics::Direct3D12::D3D12_PIPELINE_STATE_FLAG_NONE;

use super::super::list::{Compute, Graphics, Mesh, MeshSource};
use super::*;
use crate::pipeline::make::mesh_stream::MeshState;

fn compute(n: u8) -> Record {
    Record::Compute(Compute { name: n.into(), root: 9, cs: [n; 32], node_mask: 0, flags: D3D12_PIPELINE_STATE_FLAG_NONE })
}

/// A graphics entry with pixel stage `ps`, a masked variant when `masked`.
fn graphics(name: u8, ps: u8, masked: bool) -> Record {
    let desc = windows::Win32::Graphics::Direct3D12::D3D12_GRAPHICS_PIPELINE_STATE_DESC::default();
    let base = super::super::graphics_fields(name.into(), 9, &desc, &Default::default()).unwrap();
    Record::Graphics(Box::new(Graphics { ps: Some([ps; 32]), masked, ..base }))
}

/// Stage `n` is `n` KB; 7 and 8 are the same bytes under two keys; 99 is not
/// stored.
fn stage(key: &StageKey) -> Option<(u64, u32)> {
    match key[0] {
        99 => None,
        7 | 8 => Some((7, 7 << 10)),
        n => Some((n.into(), u32::from(n) << 10)),
    }
}

fn order(entries: &[Record], used: impl Fn(&Record) -> bool) -> Vec<(u128, bool)> {
    costly_first(entries.iter().collect(), stage, used).into_iter().map(|p| (p.record.name(), p.leads)).collect()
}

#[test]
fn the_costliest_new_stage_starts_first_and_known_stages_last() {
    let entries = [compute(1), compute(99), compute(3), compute(2), compute(8), compute(7)];
    assert_eq!(order(&entries, |_| false), [(8, true), (3, true), (2, true), (1, true), (99, false), (7, false)]);
    // Compute costs more per byte than a pixel stage of the same size.
    assert_eq!(order(&[graphics(1, 5, false), compute(4)], |_| false), [(4, true), (1, true)]);
}

#[test]
fn a_variant_no_draw_used_waits_for_the_titles_own() {
    let entries = [graphics(20, 50, true), graphics(21, 40, true), graphics(1, 3, false), graphics(2, 3, false)];
    assert_eq!(order(&entries, |_| false), [(1, true), (2, false), (20, true), (21, true)]);
    assert_eq!(order(&entries, |record| record.name() == 21), [(21, true), (1, true), (2, false), (20, true)]);
}

#[test]
fn each_kind_is_told_apart_and_the_tail_is_what_the_last_worker_ran_alone() {
    let mesh = |form, limit| {
        let state = MeshState::default();
        let source = Some(MeshSource { mesh: [1; 32], pixel: None, form, mask_early: false, limit });
        Record::Mesh(Box::new(Mesh { name: 0, root: 9, ms: [1; 32], ps: None, state, source }))
    };
    let records = [
        graphics(1, 1, false),
        graphics(1, 1, true),
        compute(1),
        mesh([true, false], false),
        mesh([false, true], false),
        mesh([false, false], true),
        mesh([false, true], true),
    ];
    let times = Times::default();
    for record in &records {
        times.add(Planned { record, leads: true }, Duration::from_millis(2));
    }
    let expected = [(Kind::Graphics, 1), (Kind::Mesh, 1), (Kind::Compute, 1), (Kind::Masked, 2), (Kind::Limited, 1), (Kind::LimitedMasked, 1)];
    assert_eq!(times.entries(), expected.into());

    assert_eq!(times.tail(), Default::default());
    let now = Instant::now();
    *times.ends.lock().unwrap() = vec![now, now + Duration::from_secs(9), now + Duration::from_secs(1)];
    assert_eq!(times.tail(), (Duration::from_secs(9), Duration::from_secs(17)));
    assert_eq!(times.tail(), Default::default(), "taken");
}

#[test]
fn the_newest_listed_come_first_and_the_roots_are_apart() {
    let root = |key| Record::Root(crate::pipeline::prepare::precreate::list::Root { key, node_mask: 0, blob: vec![1] });
    let compute = |name| Record::Compute(Compute { name, root: 9, cs: [name as u8; 32], node_mask: 0, flags: D3D12_PIPELINE_STATE_FLAG_NONE });
    let records = [root(9), compute(10), compute(11), root(8), compute(12)];
    let names: Vec<u128> = newest_first(&records).into_iter().map(Record::name).collect();
    assert_eq!(names, [12, 11, 10]);
    assert!(newest_first(&records[..1]).is_empty());
}
