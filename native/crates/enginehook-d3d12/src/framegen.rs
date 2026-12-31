// VINT, 2026-12-30. Generate paced FSR 2x pictures on the native direct queue.
//! FSR 2x frame generation. Associate private motion and depth with *submitted*
//! direct lists and then with the title token being flipped. Recording order
//! alone is insufficient when the title builds several lists in parallel.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandList, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::core::Interface;

mod ffx;
mod generator;
mod provider;
pub(crate) use generator::{Generator, Output};

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub matrix: [[f32; 4]; 4],
    pub near: f32,
    pub far: f32,
    pub fov_degrees: f32,
    pub aspect: f32,
}

/// A private snapshot in NON_PIXEL_SHADER_RESOURCE. The producer may
/// recycle its allocation only once it again has sole ownership.
pub struct Inputs {
    pub depth: ID3D12Resource,
    pub vectors: ID3D12Resource,
    pub render: [u32; 2],
    pub output: [u32; 2],
    pub jitter: [f32; 2],
    pub vectors_scale: [f32; 2],
    pub planes: [f32; 2],
    pub fov: f32,
    pub frame_ms: f32,
    pub reset: bool,
    pub camera: Option<Camera>,
}

// SAFETY: D3D12 resources are free-threaded. These two stay read-only
// until the producer is the last Arc owner, after both queue proofs.
unsafe impl Send for Inputs {}
unsafe impl Sync for Inputs {}

static ENABLED: AtomicBool = AtomicBool::new(false);
static ACTIVE: AtomicBool = AtomicBool::new(false);
// Published only on context creation. The HUD reads this on its worker
// while generated frames are actually being presented.
static PROVIDER: RwLock<Option<Arc<str>>> = RwLock::new(None);
static SHOWN: AtomicU64 = AtomicU64::new(0);
static EPOCH: AtomicU64 = AtomicU64::new(1);
static CAMERA: OnceLock<fn() -> Option<Camera>> = OnceLock::new();

pub fn enable() {
    ENABLED.store(true, Ordering::Release);
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

pub fn set_camera_source(source: fn() -> Option<Camera>) {
    let _ = CAMERA.set(source);
}

pub fn current_camera() -> Option<Camera> {
    CAMERA.get().and_then(|read| read())
}

pub fn invalidate() {
    EPOCH.fetch_add(1, Ordering::AcqRel);
    ACTIVE.store(false, Ordering::Release);
}

/// True while the last presented title frame actually had a generated flip.
pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

pub fn generated_count() -> u64 {
    SHOWN.load(Ordering::Relaxed)
}

pub(crate) fn active_provider() -> Option<Arc<str>> {
    if !active() {
        return None;
    }
    PROVIDER.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
}

pub(crate) fn inactive() {
    ACTIVE.store(false, Ordering::Release);
}

pub(crate) fn shown() {
    SHOWN.fetch_add(1, Ordering::Relaxed);
    ACTIVE.store(true, Ordering::Release);
}

struct Capture<T> {
    list: usize,
    epoch: u64,
    token: u64,
    after: u64,
    data: T,
}

// Do not release a recorded texture on invalidation. Even a rejected
// image may still have pending writes in the producer's direct list.
static CAPTURES: Mutex<Vec<Capture<Arc<Inputs>>>> = Mutex::new(Vec::new());
static RECORDING: AtomicBool = AtomicBool::new(false);

pub fn publish(list: &ID3D12GraphicsCommandList, inputs: Arc<Inputs>) {
    let mut captures = CAPTURES.lock().unwrap();
    captures.push(Capture {
        list: list.as_raw() as usize,
        epoch: EPOCH.load(Ordering::Acquire),
        token: 0,
        after: 0,
        data: inputs,
    });
    RECORDING.store(true, Ordering::Release);
}

fn attach<T>(captures: &mut [Capture<T>], list: usize, token: u64, after: u64) {
    for c in captures {
        if c.after == 0 && c.list == list {
            c.token = token;
            c.after = after;
        }
    }
}

pub(crate) fn submitted(token: u64, lists: &[Option<ID3D12CommandList>], value: u64) {
    if !RECORDING.load(Ordering::Acquire) {
        return;
    }
    let mut captures = CAPTURES.lock().unwrap();
    for list in lists.iter().flatten() {
        attach(&mut captures, list.as_raw() as usize, token, value);
    }
    RECORDING.store(captures.iter().any(|c| c.after == 0), Ordering::Release);
}

fn select<T: Clone>(
    captures: &mut Vec<Capture<T>>,
    token: u64,
    epoch: u64,
    completed: u64,
) -> Option<T> {
    let mut selected = None;
    let mut ambiguous = false;
    captures.retain_mut(|c| {
        if c.after == 0 {
            return true;
        }
        if c.epoch == epoch && c.token == token {
            ambiguous |= selected.replace(c.data.clone()).is_some();
        }
        if c.epoch != epoch || c.token <= token {
            c.token = 0; // consumed, but producer may still have GPU writes
            return c.after > completed;
        }
        true
    });
    // Multiple temporal views in one title frame have no proved mapping.
    if ambiguous { None } else { selected }
}

pub(crate) fn take(token: u64, completed: u64) -> (u64, Option<Arc<Inputs>>) {
    let mut captures = CAPTURES.lock().unwrap();
    let epoch = EPOCH.load(Ordering::Acquire);
    let inputs = select(&mut captures, token, epoch, completed);
    (epoch, inputs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recorded(list: usize, epoch: u64, data: u8) -> Capture<u8> {
        Capture { list, epoch, token: 0, after: 0, data }
    }

    #[test]
    fn match_the_submitted_list_and_title_token_not_recording_order() {
        let mut captures = vec![recorded(7, 2, 41), recorded(5, 2, 42)];
        attach(&mut captures, 5, 32, 50);
        attach(&mut captures, 7, 31, 51);
        assert_eq!(select(&mut captures, 31, 2, 1), Some(41));
        assert_eq!(select(&mut captures, 31, 2, 2), None, "already consumed");
        assert_eq!(captures.len(), 2, "producer may still write");
        assert_eq!(select(&mut captures, 32, 2, 50), Some(42));
        assert_eq!(captures.len(), 1, "only the first capture is still busy");
        assert_eq!(select(&mut captures, 33, 2, 51), None);
        assert!(captures.is_empty());
    }

    #[test]
    fn multiple_views_or_invalidated_recordings_never_reach_a_pair() {
        let mut captures = vec![recorded(1, 1, 0), recorded(1, 1, 1), recorded(2, 1, 2)];
        attach(&mut captures, 1, 3, 19);
        assert_eq!(select(&mut captures, 3, 1, 19), None);
        assert_eq!(captures.len(), 1, "unsubmitted input kept until a queue proof");
        attach(&mut captures, 2, 4, 20);
        assert_eq!(select(&mut captures, 4, 2, 19), None);
        assert_eq!(captures.len(), 1, "reset does not retire a pending write");
        select(&mut captures, 5, 2, 20);
        assert!(captures.is_empty());
    }

    #[test]
    fn recycled_list_cannot_retag_a_submitted_capture() {
        let mut captures = vec![recorded(1, 1, 1)];
        attach(&mut captures, 1, 7, 11);
        captures.push(recorded(1, 1, 2));
        attach(&mut captures, 1, 8, 12);
        assert_eq!(select(&mut captures, 7, 1, 12), Some(1));
        assert_eq!(select(&mut captures, 8, 1, 12), Some(2));
    }
}
