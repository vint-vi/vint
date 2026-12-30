//! The facts that several rows of the texture sites give together.

use super::super::producer::ProducerFacts;
use super::super::query_records::QueryFacts;
use super::super::slot_clear::ClearFacts;
use super::super::slot_readback::SlotFacts;
use super::{Form, Row};

/// The slot readback facts, from its rows: one create callee, one gate,
/// write ends that agree with each other and with the gate's state offset.
pub(in crate::texture) fn slot_facts(rows: &[Row<'_>]) -> Option<SlotFacts> {
    let mut creates = rows.iter().filter_map(|row| match row.form {
        Form::SlotReadbackCreate { callee_rva } => Some(callee_rva),
        _ => None,
    });
    let create = creates.next()?;
    let mut ends = rows.iter().filter_map(|row| match row.form {
        Form::SlotWriteEnd { state, detail, context_device, context_kind, context_list, context_list_kind0, .. } => {
            Some((state, detail, context_device, context_kind, context_list, context_list_kind0))
        }
        _ => None,
    });
    let end = ends.next()?;
    let gate = rows.iter().find_map(|row| match row.form {
        Form::SlotGate { callee_rva, index, slots, read_ahead, state, objects, strides, groups } => {
            Some((callee_rva, index, slots, read_ahead, state, objects, strides, groups))
        }
        _ => None,
    })?;
    let (advance, index, slots, read_ahead, state, objects, strides, groups) = gate;
    // The detail object lies inside the entry, between the object and the
    // state dword.
    if creates.any(|c| c != create) || ends.any(|e| e != end) || end.0 != state || end.1 == 0 || end.1 >= state {
        return None;
    }
    Some(SlotFacts {
        create,
        advance,
        index,
        slots,
        read_ahead,
        state,
        objects,
        strides,
        groups,
        detail: end.1,
        context_device: end.2,
        context_kind: end.3,
        context_list: end.4,
        context_list_kind0: end.5,
    })
}

/// The mode-0 clear rows' facts: every row names the same callee and
/// context offsets.
pub(in crate::texture) fn clear_facts(rows: &[Row<'_>]) -> Option<ClearFacts> {
    let mut all = rows.iter().filter_map(|row| match row.form {
        Form::SlotClearEnd { callee_rva, context_kind, context_list, context_tracking } => {
            Some(ClearFacts { callee: callee_rva, context_kind, context_list, context_tracking })
        }
        _ => None,
    });
    let first = all.next()?;
    all.all(|f| f == first).then_some(first)
}

/// The producer rows' facts: the writer rows name one callee, and one
/// group Dispatch row.
pub(in crate::texture) fn producer_facts(rows: &[Row<'_>]) -> Option<ProducerFacts> {
    let mut writers = rows.iter().filter_map(|row| match row.form {
        Form::WriterEnd { callee_rva } => Some(callee_rva),
        _ => None,
    });
    let writer = writers.next()?;
    let group_dispatch = rows.iter().find_map(|row| match row.form {
        Form::GroupDispatchEnd { callee_rva } => Some(callee_rva),
        _ => None,
    })?;
    writers.all(|w| w == writer).then_some(ProducerFacts { writer, group_dispatch })
}

/// The query records' facts, from their three rows (all or none: the shape
/// check counts one of each).
pub(in crate::texture) fn query_facts(rows: &[Row<'_>]) -> Option<QueryFacts> {
    let mut create = None;
    let mut write = None;
    let mut reader = None;
    for row in rows {
        match row.form {
            Form::QueryRecordCreate { callee_rva, format } => create = Some((callee_rva, format)),
            Form::QueryRecordWriteEnd { callee_rva, state, texture, context_device, context_list } => {
                write = Some((callee_rva, state, texture, context_device, context_list))
            }
            Form::QueryRecordReader { computer, computer_pitch, .. } => reader = Some((computer, computer_pitch)),
            _ => {}
        }
    }
    let ((create, format), (write_end, state, texture, context_device, context_list), (computer, computer_pitch)) =
        (create?, write?, reader?);
    Some(QueryFacts { create, format, write_end, state, texture, context_device, context_list, computer, computer_pitch })
}
