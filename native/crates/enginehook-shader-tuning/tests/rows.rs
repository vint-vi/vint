//! Every row finds its form in each program it is for, as `read` and `improve`
//! make it now, and its container is the one of its line in `containers.rs`. To run
//! after a change of any of them.
//!
//! The programs are title data: `ENGINEHOOK_CONTAINER_DIR` names a folder of
//! containers, by any names.
//! `cargo test --release -p enginehook-shader-tuning --test rows -- --ignored`

use enginehook_decompiler::clean::check::check;
use enginehook_decompiler::{improve::improve, read};
use enginehook_shader_tuning::{Tuned, containers, programs, tune};

/// Every tuning runs, those that are off until asked for too.
const ALL: enginehook_shader_tuning::Asked<'static> = &|_| Some(true);
use std::io::Read;

#[test]
#[ignore = "needs the title's shader containers"]
fn every_row_fits_the_titles_programs() {
    let dir = std::env::var_os("ENGINEHOOK_CONTAINER_DIR").expect("ENGINEHOOK_CONTAINER_DIR: a folder of title containers");
    let mut left: Vec<_> = programs().collect();
    let mut wrong = Vec::new();
    for file in std::fs::read_dir(dir).expect("the folder of containers").flatten().map(|f| f.path()) {
        if left.is_empty() {
            break;
        }
        // The digest first: a folder may hold all the title's programs.
        let mut head = [0; 20];
        let read = std::fs::File::open(&file).and_then(|mut f| f.read_exact(&mut head));
        if read.is_err() || !left.iter().any(|(_, digest)| head[4..] == digest[..]) {
            continue;
        }
        let name = file.file_stem().unwrap_or_default().to_string_lossy();
        let container = std::fs::read(&file).unwrap();
        let line = containers().iter().find(|(digest, _)| head[4..] == digest[..]).map(|(_, whole)| *whole);
        let whole = *blake3::hash(&container).as_bytes();
        if line != Some(whole) {
            wrong.push(format!("the line of {name} in containers.rs has to be {}", hex(&whole)));
        }
        let mut p = read::program(&container).unwrap_or_else(|e| panic!("{name}: {e}"));
        improve(&mut p).unwrap();
        // A correction that does not find its form stops the program.
        let said = tune(&container, &mut p, ALL).unwrap_or_else(|e| {
            wrong.push(format!("{e}, in {name}"));
            left.retain(|(_, digest)| head[4..] != digest[..]);
            Tuned::default()
        });
        left.retain(|(row, digest)| head[4..] != digest[..] || !(said.done.contains(row) || said.missed.contains(row)));
        wrong.extend(said.missed.iter().map(|row| format!("{row} does not find its form in {name}")));
        wrong.extend(check(&p).err().map(|e| format!("{:?} break {name}: {e}", said.done)));
    }
    wrong.extend(left.iter().map(|(row, d)| format!("{row}: no container with the digest {}", hex(d))));
    assert!(wrong.is_empty(), "{wrong:#?}");
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
