//! What makes two messages of the debug layer the same, what is counted, and what the log is told.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_LAYOUT_COPY_SOURCE, D3D12_BARRIER_LAYOUT_SHADER_RESOURCE, D3D12_MESSAGE_SEVERITY_ERROR,
    D3D12_TEXTURE_BARRIER_FLAG_NONE,
};

use super::*;

const ERROR: D3D12_MESSAGE_SEVERITY = D3D12_MESSAGE_SEVERITY_ERROR;

#[test]
fn addresses_and_creation_numbers_do_not_tell_messages_apart_but_names_do() {
    let heap = |at: &str, n: u32| format!("range [{at}, {at}] on a Heap ({at}:'heap Default Buffers 0x10000000 #{n}').");
    assert_eq!(shape(&heap("0x00000001F3A00000", 14)), "range [0x*, 0x*] on a Heap (0x*:'heap Default Buffers 0x* #*').");
    assert_eq!(shape(&heap("0x00000001F3A00000", 14)), shape(&heap("0x000000020B000000", 77281)));
    let placed = "'placed Written dim=3 1706x960x1 mips=1 fmt=19 flags=0x2 at 0x29df84df6e0+0x1000 #189', subresource = [1]";
    assert_eq!(shape(placed), "'placed Written dim=3 1706x960x1 mips=1 fmt=19 flags=0x2 at 0x*+0x* #*', subresource = [1]");
    assert_eq!(shape("state 0x800: è 0x"), "state 0x800: è 0x");
    assert_eq!(shape("0x12345"), "0x*");
    assert_eq!(shape(""), "");
}

#[test]
fn the_callers_are_ours_and_the_title_s() {
    let who = |frames: &[&str]| who(frames.iter().map(|&frame| frame.to_owned()));
    let system = "ntdll.dll+0x238f0";
    assert_eq!(who(&["DXGIDebug.dll+0x1", "D3D12Core.dll+0x2", "enginehook.exe+0x3", "title+0x4", system]), "enginehook.exe+0x3 < title+0x4 < ntdll.dll+0x238f0");
    assert_eq!(who(&["DXGIDebug.dll+0x1", system, "KERNEL32.DLL+0x5", system]), "a thread of the runtime");
    assert_eq!(who(&[]), "a thread of the runtime");
}

#[test]
fn a_message_is_new_once_and_counted_from_then_on() {
    let mut book = Book::default();
    assert_eq!(book.note(ERROR, 1334, "a #1", 0), First::New(1));
    assert_eq!(book.note(ERROR, 1334, "a #2", 12), First::Known);
    assert_eq!(book.note(ERROR, 1334, "b #2", 0), First::New(2));
    assert_eq!(book.note(ERROR, 538, "a #1", 0), First::New(3));
    let start = Instant::now();
    assert!(book.due(start).is_empty(), "the first call only sets the clock");
    assert!(book.due(start + TELL_EVERY / 2).is_empty());
    let told = book.due(start + TELL_EVERY);
    assert_eq!(told.len(), 3);
    assert_eq!(told[0], "n=1 severity=error id=1334 count=2 new=2 draw_lists={12}");
    assert!(book.due(start + TELL_EVERY * 2).is_empty(), "nothing moved");
    book.note(ERROR, 538, "a #9", 0);
    assert_eq!(book.due(start + TELL_EVERY * 3), ["n=3 severity=error id=538 count=2 new=1"]);
    assert_eq!(book.lines(true).len(), 3, "a stop has them all");
}

#[test]
fn an_id_with_too_many_texts_hides_no_other_and_says_so() {
    let mut book = Book::default();
    for i in 0..TEXTS_MOST {
        assert_eq!(book.note(ERROR, 926, &format!("heap {i}"), 0), First::New(i + 1));
    }
    assert_eq!(book.note(ERROR, 926, "one more", 0), First::Full);
    assert_eq!(book.note(ERROR, 926, "and another", 0), First::Known);
    assert_eq!(book.note(ERROR, 926, "heap 3", 0), First::Known, "a kept text is still counted as itself");
    assert_eq!(book.note(ERROR, 1366, "rare", 0), First::New(TEXTS_MOST + 1));
    let lines = book.lines(false);
    assert_eq!(lines.last().unwrap(), "id=926 count=2 new=2 with texts beyond the 64 kept of this id");
    assert!(lines.iter().any(|line| line.contains("n=4 ") && line.contains("count=2")));
}

/// Two depth textures of one shape, each with two wrong barriers.
#[test]
#[ignore = "makes its own device factory with the debug layer: run alone"]
fn the_layer_brings_every_message_and_two_like_textures_are_one() {
    use crate::resource::tests::bound_uploader;
    use crate::texture::{create_texture, layout, tests_cpu::allocator_on, tests_first_use};

    let (device, info) = tests_first_use::debug_warp();
    listen(&info).unwrap();
    let (allocator, up) = (allocator_on(&device), bound_uploader(&device));
    let hosts = [(); 2].map(|()| create_texture(&allocator, &tests_first_use::depth()).unwrap());
    for host in &hosts {
        // Whatever layout the depth target was made in, it is not both of these.
        for before in [D3D12_BARRIER_LAYOUT_SHADER_RESOURCE, D3D12_BARRIER_LAYOUT_COPY_SOURCE] {
            let lease = up.lease_for(host.resource(), crate::resource::upload::Region::WHOLE, crate::resource::upload::Class::Visible);
            let wrong = layout::barrier(host.resource(), before, before, layout::ALL, D3D12_TEXTURE_BARRIER_FLAG_NONE);
            let _ = up.record(lease, |list| {
                layout::record(&list.raw().cast().unwrap(), &[wrong]);
                Ok(None)
            });
        }
    }
    let mut out = String::new();
    report(&mut out);
    let wrong: Vec<&str> = out.lines().filter(|line| line.contains(" id=1334 ")).collect();
    assert!(!wrong.is_empty(), "{out}");
    assert!(wrong.iter().all(|line| !line.contains(" count=1 ")), "both textures under one line: {out}");
}
