//! The `.ttpf` reader: the engine's request split, the RDS5 and ETPF
//! headers, the descriptor and the layout record (pure, no store).

use crate::dstorage::textures::stream::tests::{BC1_1024, BC7_TALL, CUBE_BC7_128, XG_ARRAY, XG_BC7_1024, build};
use super::*;

/// A node: physical offset / 256 in the low bits, type bits, logical page.
fn node(phys: u64, typ: u64, vpage: u64, tail: u64) -> u64 {
    (phys >> 8) | (typ << 26) | (vpage << 30) | (tail << 52)
}

#[test]
fn a_plain_range_is_one_request_per_node_from_the_node_it_starts_in() {
    let nodes = [node(0x100, 0, 0, 0), node(0x3000, 0, 2, 0), node(0, 0, 5, 0)];
    let one = split(&nodes, 0x1000, 0x1000).unwrap();
    assert_eq!(one, vec![Chunk { logical: 0x1000, physical: 0x1100, source_size: 0x1000, destination_size: 0x1000, options: 0 }]);
    let two = split(&nodes, 0x1000, 0x3000).unwrap();
    assert_eq!(two.len(), 2);
    // The engine's chunk is min(remaining, node length) even mid-node.
    assert_eq!((two[0].physical, two[0].destination_size), (0x1100, 0x2000));
    assert_eq!((two[1].logical, two[1].physical, two[1].destination_size), (0x3000, 0x4000, 0x1000));
}

#[test]
fn a_typed_node_is_read_whole_with_its_codec_options() {
    // Type 9 (bit 29 set: zlib) at pages 4..8; the next node of the same type.
    let nodes = [node(0x100, 0, 0, 0), node(0x1000, 9, 4, 0x30), node(0x3000, 9, 8, 0), node(0, 0, 9, 0)];
    let whole = split(&nodes, 0x4000, 0x4000).unwrap();
    assert_eq!(whole, vec![Chunk { logical: 0x4000, physical: 0x1000, source_size: 0x2000 - 0x30, destination_size: 0x4000, options: 0x21 }]);
    assert_eq!(split(&nodes, 0x5000, 0x3000), Err(NODE_SPLIT), "not from its start");
    assert_eq!(split(&nodes, 0x4000, 0x2000), Err(NODE_SPLIT), "not whole");
    assert_eq!(split(&nodes, 0x9000, 0x1000), Err(NODE_SPLIT), "past the sentinel");
    let low = [node(0x100, 3, 0, 0), node(0x2100, 3, 1, 0), node(0, 0, 2, 0)];
    assert_eq!(split(&low, 0, 0x1000).unwrap()[0].options, 6, "types below 8: twice the type");
    assert_eq!(split(&[node(0, 0, 0, 0)], 0, 1), Err(NOT_RDS5));
}

fn rds5(nodes: &[u64]) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&0x3553_4452u32.to_le_bytes());
    b.extend_from_slice(&(nodes.len() as u32).to_le_bytes());
    b.resize(0x10, 0);
    for n in nodes {
        b.extend_from_slice(&n.to_le_bytes());
    }
    b.resize(b.len() + 16, 0);
    b
}

#[test]
fn the_rds5_header_holds_the_node_table() {
    let nodes = [node(0x100, 0, 0, 0), node(0, 0, 3, 0)];
    assert_eq!(super::nodes(&rds5(&nodes)).unwrap(), nodes);
    let mut bad = rds5(&nodes);
    bad[0] = 0;
    assert_eq!(super::nodes(&bad), Err(NOT_RDS5));
    assert_eq!(super::nodes(&rds5(&nodes)[..0x18]), Err(NOT_RDS5), "a cut table");
}

#[test]
fn the_etpf_header_names_its_pairs_after_it() {
    let mut head = [0u8; 16];
    head[..4].copy_from_slice(&0x4650_5445u32.to_le_bytes());
    head[5] = 2;
    head[8] = 2;
    let pairs = [BC1_1024, BC7_TALL];
    let read = |at: u64, out: &mut [u8]| {
        assert_eq!((at, out.len()), (16, 32));
        for (i, (a1, a2)) in pairs.iter().enumerate() {
            out[16 * i..16 * i + 8].copy_from_slice(&a1.to_le_bytes());
            out[16 * i + 8..16 * i + 16].copy_from_slice(&a2.to_le_bytes());
        }
        Ok(())
    };
    let got = pages(&head, read).unwrap();
    assert_eq!(got, pairs.map(|(a1, a2)| Page { a1, a2 }).to_vec());
    assert_eq!(got[0].base(), BC1_1024.1 & 0x1F_FFFF);
    head[5] = 0;
    assert_eq!(pages(&head, |_, _| Ok(())), Err(ETPF_HEADER));
}

#[test]
fn the_descriptor_marks_depth_formats_as_desc_init_does() {
    let with_format = |f: u64| (BC1_1024.0 & !(0x7F << 35)) | (f << 35);
    let colour = descriptor(BC1_1024.0, BC1_1024.1);
    assert_eq!((colour[11], colour[12]), (0, 0x40));
    let d20 = descriptor(with_format(20), BC1_1024.1);
    assert_eq!((d20[11], d20[12] & 1), (1, 1), "format 20: both bytes");
    let d40 = descriptor(with_format(40), BC1_1024.1);
    assert_eq!((d40[11], d40[12] & 1), (1, 0), "format 40: depth only");
    let d118 = descriptor(with_format(118), BC1_1024.1);
    assert_eq!((d118[11], d118[12] & 1), (1, 1));
}

#[test]
fn the_layout_record_is_the_builders_for_shipped_pairs() {
    for (a1, a2) in [BC1_1024, BC7_TALL, CUBE_BC7_128] {
        let mut ours = layout_record(a1, a2).unwrap();
        let theirs = build(a1, a2);
        // The test record leaves the backing bytes of the ordinary branch out.
        ours[0x2C..0x30].fill(0);
        assert_eq!(ours, theirs, "{a1:#x} {a2:#x}");
    }
    for (a1, a2) in [XG_ARRAY, XG_BC7_1024] {
        assert!(xg(a1, a2));
        assert_eq!(layout_record(a1, a2).unwrap(), build(a1, a2), "{a1:#x} {a2:#x}");
    }
}

#[test]
fn a_pair_without_a_stream_table_reads_its_whole_backing() {
    let a2 = BC1_1024.1 & !0x0007_FFFF_FFE0_0000;
    let r = crate::dstorage::textures::stream::LayoutRecord::from_bytes(&layout_record(BC1_1024.0, a2).unwrap());
    let bytes = u64::from(u32::from_le_bytes(layout_record(BC1_1024.0, a2).unwrap()[0x2C..0x30].try_into().unwrap()));
    assert!(bytes > 0);
    assert_eq!((r.count[0], r.count[1]), (bytes.div_ceil(4096) as u16, bytes.div_ceil(4096) as u16));
}
