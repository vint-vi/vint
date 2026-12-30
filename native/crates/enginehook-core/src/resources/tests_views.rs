//! Views ([`super::views`]) against the fake backend: a view starts in its
//! source's content state and is booked and refused like any entry. Releases in
//! every order: [`super::tests_views_release`].

use super::tests::{DST, Fake, complete, complete_queue, gpu};
use super::*;

fn book_with_content() -> (ResourceBook<Fake>, Key, u64) {
    let book = ResourceBook::new(Fake::new());
    let (chunk, _) = book.create(gpu()).unwrap();
    let fence = book.upload(chunk, &[1, 2, 3], DST).unwrap();
    (book, chunk, fence)
}

#[test]
fn a_view_starts_with_its_sources_content_fence() {
    let (book, chunk, fence) = book_with_content();
    let (view, published) = book.create_view(chunk, gpu(), 0x100).unwrap();
    assert_ne!(published.resource, 0);
    assert_eq!(book.holders_of(chunk), Ok(1));
    assert_eq!(book.ready(view), Ok(false), "not before the source's fence");
    complete(&book, fence);
    assert_eq!(book.ready(view), Ok(true));
    // A view of a ready source starts ready.
    let (second, _) = book.create_view(chunk, gpu(), 0x200).unwrap();
    assert_eq!(book.ready(second), Ok(true));
}

#[test]
fn a_source_without_content_a_view_of_a_view_and_a_refused_backend_book_nothing() {
    let book = ResourceBook::new(Fake::new());
    let (empty, _) = book.create(gpu()).unwrap();
    assert_eq!(book.create_view(empty, gpu(), 0).map(|_| ()), Err(VIEW_SOURCE_EMPTY));
    book.upload(empty, &[1], DST).unwrap();
    let (view, _) = book.create_view(empty, gpu(), 0).unwrap();
    assert_eq!(book.create_view(view, gpu(), 0).map(|_| ()), Err(VIEW_OF_VIEW));
    let live = book.len();
    assert_eq!(book.create_view(empty, gpu(), u64::MAX).map(|_| ()), Err(Refusal::new("fake-view-refused")));
    assert_eq!(book.len(), live);
    assert_eq!(book.holders_of(empty), Ok(1), "only the booked view counts");
}

#[test]
fn a_retiring_source_takes_no_view() {
    let (book, chunk, _) = book_with_content();
    book.release(chunk, QueueUse::NONE).unwrap();
    assert_eq!(book.create_view(chunk, gpu(), 0).map(|_| ()), Err(RETIRING));
}

#[test]
fn the_view_and_its_source_retire_behind_the_engine_queues_and_the_load() {
    let (book, chunk, fence) = book_with_content();
    let (view, _) = book.create_view(chunk, gpu(), 0).unwrap();
    book.release(view, 7).unwrap();
    book.release(chunk, 9).unwrap();
    complete(&book, fence);
    complete_queue(&book, 7);
    assert_eq!(book.collect(), 1, "the view went at its own last use");
    assert_eq!(book.len(), 1);
    complete_queue(&book, 9);
    assert_eq!(book.collect(), 1);
    assert!(book.is_empty());
    assert_eq!(book.backend().destroyed.lock().unwrap().len(), 2);
}
