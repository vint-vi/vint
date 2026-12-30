//! Measuring build, trial `rt-buffer-readers`: the buffers behind what the
//! programs of the work about to be recorded read, asked of
//! [`crate::measure::buffer_readers`]. Off, a draw costs one test.

use super::super::carry::Bound;
use super::super::quad_mask::PixelDraw;
use crate::descriptor::seen_buffers;
use crate::measure::buffer_readers::{self, How};
use crate::pipeline::{Read, RootSignatureObject};

/// Bytes of a table's word for one view (`descriptor/heaps.rs`).
const VIEW: u32 = 32;

#[inline]
pub(super) fn check(draw: &PixelDraw, bound: &Bound, signature: &RootSignatureObject, compute: bool) {
    if buffer_readers::asks() {
        ask(draw, bound, signature, compute);
    }
}

#[cold]
#[inline(never)]
fn ask(draw: &PixelDraw, bound: &Bound, signature: &RootSignatureObject, compute: bool) {
    let reads = draw.reads().and_then(|reads| reads.reads(signature.host()));
    let programs = draw.programs();
    buffer_readers::work(programs, reads.is_some());
    let args = if compute { &bound.compute } else { &bound.graphics };
    for read in reads.unwrap_or_default() {
        match *read {
            Read::View { table, entry } => {
                let view = args.first_word(table).and_then(|word| seen_buffers::view(word / VIEW + entry));
                if let Some(span) = view {
                    buffer_readers::reads(programs, How::Register, span);
                }
            }
            Read::Indexed { table } => {
                if let Some(word) = args.first_word(table) {
                    seen_buffers::table(word / VIEW).for_each(|span| buffer_readers::reads(programs, How::Index, span));
                }
            }
            Read::Root { param } => {
                if let Some(at) = args.srv(param) {
                    buffer_readers::reads(programs, How::Root, (at, at + 1));
                }
            }
        }
    }
}
