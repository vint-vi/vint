//! The book: one answer per key, one object per description, and what a create
//! that fails leaves behind.

use std::sync::Barrier;
use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_core::pipelines::RecipeWriter;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CACHED_PIPELINE_STATE, D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_PIPELINE_STATE_FLAG_NONE, D3D12_SHADER_BYTECODE,
};

use crate::pipeline::{RootSignature, RootSignaturePlan};
use super::*;
use crate::error::Step;

// A layout of this file's own: the runtime hands out one root signature object
// per layout on a device, and the object carries its blob key.
const CS_SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=2, b0), UAV(u0)"
cbuffer C : register(b0) { uint v; };
RWByteAddressBuffer o : register(u0);
[RootSignature(RS)]
[numthreads(1, 1, 1)]
void main(uint3 i : SV_DispatchThreadID) { o.Store(i.x * 4, v + 3); }
"#;

fn device() -> ID3D12Device {
    enginehook_contract::test_card::warp().device()
}

/// Makes the test's one pipeline, a new object each time.
struct Maker {
    device: ID3D12Device,
    cs: Vec<u8>,
    root: RootSignature,
}

// SAFETY: D3D12 devices and root signatures are free-threaded.
unsafe impl Sync for Maker {}

impl Maker {
    fn new() -> Self {
        let device = device();
        let cs = crate::test_process::compiler::compile_hlsl(CS_SOURCE, "book-test", "main", "cs_5_1", "test-compiler", "test-compile")
            .expect("the test compute shader compiles");
        let plan = RootSignaturePlan::from_serialized(&cs).expect("the blob carries RTS0");
        let root = RootSignature::create(&device, &plan).expect("the root signature");
        Self { device, cs, root }
    }

    fn make(&self) -> ID3D12PipelineState {
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            // SAFETY: the root signature outlives the description.
            pRootSignature: unsafe { std::mem::transmute_copy(self.root.raw()) },
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: self.cs.as_ptr().cast(), BytecodeLength: self.cs.len() },
            NodeMask: 0,
            CachedPSO: D3D12_CACHED_PIPELINE_STATE::default(),
            Flags: D3D12_PIPELINE_STATE_FLAG_NONE,
        };
        // SAFETY: the description and everything it points at outlive the call.
        unsafe { self.device.CreateComputePipelineState(&desc) }.expect("the compute PSO compiles")
    }
}

fn name(n: u32) -> Name {
    let mut w = RecipeWriter::new(9, 1);
    w.number(n);
    Name::new(w.finish(), Form::Base)
}

fn refused(shape: &'static str) -> Error {
    Error::Unsupported { step: Step::Pipeline, shape }
}

#[test]
fn a_key_is_made_once_whoever_asks() {
    let maker = Maker::new();
    let book = PipelineBook::new(&maker.device);
    let (compiles, gate) = (AtomicUsize::new(0), Barrier::new(8));
    let raws: Vec<usize> = std::thread::scope(|scope| {
        let ask = || {
            gate.wait();
            let make = || {
                compiles.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(30));
                Ok(Built::from(maker.make()))
            };
            book.pipeline(&name(1), make).expect("made").as_raw() as usize
        };
        let threads: Vec<_> = (0..8).map(|_| scope.spawn(ask)).collect();
        threads.into_iter().map(|thread| thread.join().unwrap()).collect()
    });
    assert_eq!(compiles.load(Ordering::SeqCst), 1);
    assert!(raws.windows(2).all(|two| two[0] == two[1]), "every caller gets the one object");
    let again = book.pipeline(&name(1), || panic!("held: nothing is made")).expect("held");
    assert_eq!(again.as_raw() as usize, raws[0]);
}

#[test]
fn two_recipes_of_one_description_share_one_object() {
    let maker = Maker::new();
    let book = PipelineBook::new(&maker.device);
    let compiles = AtomicUsize::new(0);
    let ask = |recipe: u32, content: u128| {
        book.pipeline(&name(recipe), || {
            let make = || {
                compiles.fetch_add(1, Ordering::SeqCst);
                Ok(maker.make())
            };
            book.object(DriverKey(content), make).map(Built::from)
        })
        .expect("made")
        .as_raw()
    };
    let (one, two, three) = (ask(1, 100), ask(2, 100), ask(3, 101));
    assert_eq!(one, two, "one description");
    assert_ne!(one, three, "another description");
    assert_eq!(compiles.load(Ordering::SeqCst), 2);
    assert_eq!(book.census(), Census { keys: 3, objects: 2, only_here: 2 });
}

#[test]
fn the_census_counts_objects_the_title_let_go() {
    let maker = Maker::new();
    let book = PipelineBook::new(&maker.device);
    let ask = |n: u32| {
        book.pipeline(&name(n), || book.object(DriverKey(u128::from(n)), || Ok(maker.make())).map(Built::from)).expect("made")
    };
    let title = ask(1);
    drop(ask(2));
    assert_eq!(book.census(), Census { keys: 2, objects: 2, only_here: 1 });
    drop(title);
    assert_eq!(book.census(), Census { keys: 2, objects: 2, only_here: 2 });
}

#[test]
fn a_refusal_keeps_its_name_and_a_failure_of_the_moment_does_not() {
    let maker = Maker::new();
    let book = PipelineBook::new(&maker.device);
    let first = book.pipeline(&name(1), || Err(refused("shape-of-the-test"))).unwrap_err();
    let again = book.pipeline(&name(1), || panic!("refused for good")).unwrap_err();
    for error in [first, again] {
        assert!(matches!(error, Error::Unsupported { shape: "shape-of-the-test", .. }), "{error}");
    }
    let memory = Error::Hr { step: Step::Pipeline, code: windows::Win32::Foundation::E_OUTOFMEMORY };
    assert!(book.pipeline(&name(2), || Err(memory)).is_err());
    book.pipeline(&name(2), || Ok(maker.make().into())).expect("asked again");
    assert_eq!(book.census().keys, 1, "a refusal is no pipeline");
}

#[test]
fn a_leader_that_ends_without_an_answer_lets_a_waiter_lead() {
    let slots = Slots::<u32>::default();
    let Claim::Lead(lead) = slots.claim(5) else { panic!("the first leads") };
    std::thread::scope(|scope| {
        let waiter = scope.spawn(|| match slots.claim(5) {
            Claim::Lead(lead) => {
                lead.finish(7);
                true
            }
            Claim::Done(_) => false,
        });
        std::thread::sleep(std::time::Duration::from_millis(20));
        drop(lead);
        assert!(waiter.join().unwrap());
    });
    assert_eq!(slots.get(5), Some(7));
    // Keys that differ in their high half only are apart.
    assert_eq!(slots.get(5 | 1 << 100), None);
}

#[test]
fn a_base_answers_its_recipe_and_its_links() {
    let maker = Maker::new();
    let book = PipelineBook::new(&maker.device);
    let base = name(1);
    assert!(book.base(base.key).is_none());
    let mut links = Links::default();
    links.set(Form::Limited, 42);
    book.pipeline(&base, || Ok(Built { pso: maker.make(), links })).expect("made");
    let (named, found) = book.base(base.key).expect("known");
    assert_eq!(found.get(Form::Limited), Some(42));
    assert_eq!(found.get(Form::Masked), None);
    assert_eq!(named.of(Form::Masked).key, base.recipe.key(Form::Masked));
}

/// Two requests under one key: the check the book makes before it answers.
#[test]
fn another_request_under_a_key_is_seen() {
    let (one, two) = (name(1), name(2));
    let entry = |name: &Name| Entry { recipe: name.recipe.clone(), form: name.form, links: Links::default(), made: Err(refused("x")) };
    assert!(is_of(&entry(&one), &one));
    assert!(!is_of(&entry(&two), &one));
    assert!(!is_of(&entry(&one.of(Form::Masked)), &one));
}
