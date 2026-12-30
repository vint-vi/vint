//! The list of pipelines a release brings (`pipelines.list`), made from the lists
//! of our own runs, and what one says.
//! How it is made before a release: `docs/building.md`.
//!
//! Run, with the features of the build that prepared the folders:
//! - `cargo run -p enginehook-d3d12 --features amd --example pipeline_list -- make <title> <out> <cache folder>...`
//! - `cargo run -p enginehook-d3d12 --example pipeline_list -- show <file>`
//!
//! `<title>` is the BLAKE3 of the title's executable (64 hexadecimal digits), a
//! `<cache folder>` is `data/cache/enginehook` of the program or a copy: of it only the
//! device note and the pipeline logs are read, and nothing is written. No device is
//! opened.

use std::path::Path;
use std::process::ExitCode;

use enginehook_d3d12::pipeline::{make_shipped_list, show_shipped_list};

fn run(args: &[&str]) -> Result<String, String> {
    match args {
        ["make", title, out, caches @ ..] if !caches.is_empty() => {
            let title = blake3::Hash::from_hex(title).map_err(|error| format!("<title>: {error}"))?;
            let caches: Vec<&Path> = caches.iter().map(Path::new).collect();
            let made = make_shipped_list(*title.as_bytes(), &caches).map_err(|refusal| refusal.to_string())?;
            std::fs::write(out, &made.file).map_err(|error| format!("{out}: {error}"))?;
            Ok(made.to_string())
        }
        ["show", file] => {
            let bytes = std::fs::read(file).map_err(|error| format!("{file}: {error}"))?;
            show_shipped_list(&bytes).map_err(|refusal| refusal.to_string())
        }
        _ => Err("usage: pipeline_list make <title> <out> <cache folder>... | show <file>".into()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args.iter().map(String::as_str).collect::<Vec<_>>()) {
        Ok(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("Error: {error}");
            ExitCode::FAILURE
        }
    }
}
