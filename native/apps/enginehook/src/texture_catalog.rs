//! `enginehook texture-catalog <exe>`: the catalog of every streamed texture
//! of the title's `.ttpf` stores against the `assets` cache, offline and
//! read-only (no GPU device, nothing written to the cache). It writes
//! `textures.tsv` (one row per texture), `stores.tsv`, `catalog.md` (the
//! aggregate report) and prints the report. See
//! `enginehook_adapter::dstorage::texture_store::catalog_scan` for what is sampled.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result};
use enginehook_adapter::dstorage::texture_store::catalog::{self as model, TSV_HEADER};
use enginehook_adapter::dstorage::texture_store::catalog_scan::{self as scan, Options};

pub(crate) fn run(exe: &Path, out: &Path, threads: usize, percent: u32, assets: Option<PathBuf>, dll_dir: Option<PathBuf>) -> Result<()> {
    let begun = Instant::now();
    let title_dir = exe.parent().context("texture-catalog: the title's folder")?;
    let assets = match assets {
        Some(a) => a,
        None => {
            let cache = enginehook_host::Config::load()?.cache_subdir(enginehook_host::layout::CONVERTED)?;
            enginehook_adapter::dstorage::texture_store::stamp::store_dir(&cache).map_err(|r| anyhow::anyhow!("texture-catalog: {}", r.name()))?
        }
    };
    let dll_dir = match dll_dir {
        Some(d) => d,
        None => std::env::current_exe()?.parent().context("texture-catalog: the product's folder")?.to_path_buf(),
    };
    std::fs::create_dir_all(out).with_context(|| format!("creating {}", out.display()))?;
    let opts = Options { threads, percent, dll_dir };
    let progress = |done: usize, total: usize| println!("texture-catalog  pages {done} / {total}");
    let result = scan::scan(title_dir, &assets, &opts, &progress).map_err(|r| anyhow::anyhow!("texture-catalog: {}", r.name()))?;
    let mut tsv = enginehook_contract::privacy::Lines::new(std::io::BufWriter::new(std::fs::File::create(out.join("textures.tsv"))?));
    writeln!(tsv, "{TSV_HEADER}")?;
    for r in &result.rows {
        writeln!(tsv, "{}", model::tsv_line(r))?;
    }
    tsv.flush()?;
    let mut stores = String::from("store\tpath\n");
    for (i, s) in result.stores.iter().enumerate() {
        stores.push_str(&format!("{i}\t{s}\n"));
    }
    enginehook_contract::privacy::write_file(out.join("stores.tsv"), stores)?;
    let summary = model::summarize(&result.rows);
    let md = model::markdown(&summary, &result.probe, result.stores.len());
    enginehook_contract::privacy::write_file(out.join("catalog.md"), &md)?;
    println!("{md}");
    println!("texture-catalog  done in {:.1} s, written to {}", begun.elapsed().as_secs_f64(), out.display());
    Ok(())
}
