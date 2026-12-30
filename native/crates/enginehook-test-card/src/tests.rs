//! The rule, and the barrier in real test programs: each case that must end
//! its program runs in a program of its own. A program that would ask for the
//! card first proves the barrier stands, so no case here can reach an adapter.

use std::path::Path;
use std::process::{Command, Output};

use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D12::{CLSID_D3D12SDKConfiguration, D3D12CreateDevice, D3D12GetInterface, ID3D12Device, ID3D12SDKConfiguration1};
use windows::core::IUnknown;

use crate::permission::{Program, decide, program};

const TEST: &str = "a::b::c";

fn args(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

#[test]
fn only_the_named_test_started_alone_is_allowed() {
    let ask = |line: &str, named| decide(&Program::Test, &args(line), named);
    assert_eq!(ask("--exact --ignored a::b::c", Some(TEST)).as_deref(), Ok(TEST));
    assert_eq!(ask("a::b::c --include-ignored --exact --test-threads 1 --nocapture", Some(TEST)).as_deref(), Ok(TEST));
    for (line, named) in [
        ("--exact --ignored a::b::c", None),
        ("--exact --ignored a::b::c", Some("")),
        ("--exact --ignored a::b::c", Some("1")),
        ("--exact --ignored a::b::d", Some(TEST)),
        ("--exact --ignored a::b::c a::b::d", Some(TEST)),
        ("--ignored a::b::c", Some(TEST)),
        ("--exact a::b::c", Some(TEST)),
        ("--exact --ignored", Some(TEST)),
        ("--exact --ignored --skip a::b::c", Some(TEST)),
        ("", Some(TEST)),
    ] {
        assert!(ask(line, named).is_err(), "{line} {named:?}");
    }
}

#[test]
fn an_example_needs_its_own_name_and_a_test_build_of_the_product_never_gets_the_card() {
    let kind = |path: &str| program(Path::new(path));
    assert_eq!(kind("t/debug/deps/enginehook_d3d12-0131624a58cad832.exe"), Program::Test);
    assert_eq!(kind("t/debug/build/x/0131624a58cad832/out/load_probe-0131624a58cad832.exe"), Program::Test);
    assert_eq!(kind("t/release/examples/cull_bench.exe"), Program::Example("cull_bench".into()));
    assert_eq!(kind("t/debug/enginehook.exe"), Program::Other("enginehook".into()));
    let example = Program::Example("cull_bench".into());
    assert!(decide(&example, &[], Some("cull_bench")).is_ok());
    assert!(decide(&example, &[], Some("mesh_bench")).is_err());
    assert!(decide(&example, &[], None).is_err());
    let said = decide(&Program::Other("enginehook".into()), &[], Some("enginehook")).unwrap_err();
    assert!(said.contains("cargo build"), "{said}");
}

#[test]
fn the_barrier_stands_before_the_first_test() {
    assert!(crate::barrier::installed());
}

#[test]
fn our_own_device_opening_and_the_card_helper_panic_by_name() {
    for ask in [|| crate::before_hardware("device::open"), || _ = crate::card(), || crate::require("x::a::b::c", "a reason")] {
        let said = *std::panic::catch_unwind(ask).expect_err("refused").downcast::<String>().expect("a text");
        assert!(said.starts_with("needs the card: "), "{said}");
    }
}

/// Starts this test program again for one ignored test, with `permission`.
fn alone(test: &str, permission: Option<&str>) -> Output {
    let mut run = Command::new(std::env::current_exe().unwrap());
    run.args(["--exact", "--include-ignored", test]).env_remove(crate::PERMISSION).env("ENGINEHOOK_WARP", "0");
    if let Some(name) = permission {
        run.env(crate::PERMISSION, name);
    }
    run.output().unwrap()
}

#[test]
fn whoever_asks_for_the_card_the_program_ends_by_name() {
    for (case, call) in [
        ("tests::case_the_default_adapter", "D3D12CreateDevice"),
        ("tests::case_a_library_that_looks_the_function_up", "D3D12CreateDevice"),
        ("tests::case_a_device_factory", "D3D12GetInterface"),
        ("tests::case_no_device_is_taken_for_nothing_to_test", "D3D12CreateDevice"),
    ] {
        for permission in [None, Some("1"), Some("another::test")] {
            let run = alone(case, permission);
            let said = String::from_utf8_lossy(&run.stderr);
            assert_eq!(run.status.code(), Some(101), "{case}: {said}");
            assert!(said.contains(&format!("ENDED needs the card: {call}")) && said.contains(case), "{case}: {said}");
        }
    }
}

#[test]
fn a_card_test_fails_by_name_without_its_permission() {
    let case = "tests::case_marked";
    let refused = alone(case, None);
    let said = String::from_utf8_lossy(&refused.stdout);
    assert!(!refused.status.success() && said.contains("needs the card: tests::case_marked: the reason"), "{said}");
    // Without `--ignored` it is not run at all, and the list says why.
    let listed = Command::new(std::env::current_exe().unwrap()).args(["--exact", case]).output().unwrap();
    assert!(String::from_utf8_lossy(&listed.stdout).contains("case_marked ... ignored, needs the card"));
}

#[test]
fn the_named_test_is_let_through_and_keeps_the_shader_host_on_the_card() {
    let case = "tests::case_allowed";
    let run = alone(case, Some(case));
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stdout));
    assert!(!alone(case, None).status.success());
}

#[test]
fn the_software_adapter_is_open_to_every_test() {
    let device = crate::warp().device();
    // SAFETY: a query on a live device.
    assert_eq!(unsafe { device.GetNodeCount() }, 1);
    assert_eq!(shader_switch(), "1", "the shader crate's host follows");
}

fn shader_switch() -> String {
    std::env::var("ENGINEHOOK_WARP").unwrap() // legacy-check: allow(test programs only, never in the product)
}

fn default_device() -> Option<ID3D12Device> {
    assert!(crate::barrier::installed() && !crate::granted());
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: a valid out slot; the barrier, just checked, ends the program.
    unsafe { D3D12CreateDevice(None::<&IUnknown>, D3D_FEATURE_LEVEL_11_0, &mut device) }.ok()?;
    device
}

#[test]
#[ignore = "started by whoever_asks_for_the_card_the_program_ends_by_name"]
fn case_the_default_adapter() {
    default_device();
}

/// The shape that used to pass: no device, so nothing to test.
#[test]
#[ignore = "started by whoever_asks_for_the_card_the_program_ends_by_name"]
fn case_no_device_is_taken_for_nothing_to_test() {
    let Some(_device) = std::thread::Builder::new().name("tests::case_no_device_is_taken_for_nothing_to_test, a thread of its own".into()).spawn(default_device).unwrap().join().unwrap() else {
        return;
    };
}

/// What AGS and FidelityFX do.
#[test]
#[ignore = "started by whoever_asks_for_the_card_the_program_ends_by_name"]
fn case_a_library_that_looks_the_function_up() {
    assert!(!crate::granted());
    crate::barrier::looked_up_create();
}

#[test]
#[ignore = "started by whoever_asks_for_the_card_the_program_ends_by_name"]
fn case_a_device_factory() {
    assert!(crate::barrier::installed() && !crate::granted());
    let mut config: Option<ID3D12SDKConfiguration1> = None;
    // SAFETY: a valid out slot; the barrier, just checked, ends the program.
    let _ = unsafe { D3D12GetInterface(&CLSID_D3D12SDKConfiguration, &mut config) };
}

card_test! {
    because "the reason";
    fn case_marked() {
        unreachable!("refused before its body");
    }
}

/// Opens nothing: only what the permission answers.
#[test]
#[ignore = "started by the_named_test_is_let_through_and_keeps_the_shader_host_on_the_card"]
fn case_allowed() {
    assert!(crate::granted() && crate::barrier::installed());
    assert_eq!(shader_switch(), "0", "left as it was");
    crate::require("enginehook_test_card::tests::case_allowed", "a reason");
}
